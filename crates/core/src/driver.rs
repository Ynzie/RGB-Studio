//! Runs one of the Python drivers and talks to it: a JSON object per line,
//! commands in, answers out. The process stays up between commands, so that
//! they don't each pay for starting Python and opening the device.
//!
//! A driver that hangs, crashes or can't be started is an error for those who
//! ask it something, and for nobody else.

use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::io::{self, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{broadcast, mpsc, oneshot, watch, Mutex as AsyncMutex};
use tokio::time::{sleep, timeout};

/// Labels for `DriverSpec`, as the drivers are called in messages.
pub const KRAKEN: &str = "Kraken driver";
pub const MOUSE: &str = "Peripheral driver";
pub const KEYBOARD: &str = "keyboard driver";

const CLOSING: &str = "RGB Studio is closing";

/// Far longer than any answer. What is beyond it is dropped.
const MAX_LINE: usize = 4 << 20;
/// How many messages without an answer may wait for a busy driver. More would
/// only be old colors by the time it gets to them.
const MAX_WAITING: usize = 64;
/// How long a driver gets to finish after its farewell.
const GRACE: Duration = Duration::from_millis(400);
/// How long a killed process may take to be gone.
const KILL: Duration = Duration::from_secs(1);
/// How long to look for the last words of a process that has ended.
const LAST_WORDS: Duration = Duration::from_millis(200);

/// Don't flash up a console window.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub struct DriverSpec {
    /// One of the names above.
    pub label: &'static str,
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Requests are numbered and may be answered in any order. Otherwise the
    /// answers come in the order of the requests.
    pub by_rid: bool,
}

type Resolve = Box<dyn Fn() -> Result<DriverSpec, String> + Send + Sync>;
type OnSpawn = Box<dyn Fn(&Child) + Send + Sync>;
type Answer = Result<Value, String>;

/// A handle; clones share one process.
#[derive(Clone)]
pub struct Driver(Arc<Inner>);

struct Inner {
    resolve: Resolve,
    on_spawn: OnSpawn,
    current: Mutex<Current>,
    /// Held while a process is being started.
    starting: Arc<AsyncMutex<()>>,
    events: broadcast::Sender<Value>,
    next_rid: AtomicU64,
}

#[derive(Default)]
struct Current {
    process: Option<Arc<Process>>,
    /// Set for good at shutdown. From then on nothing is started.
    closed: bool,
}

struct Process {
    label: &'static str,
    by_rid: bool,
    lines: mpsc::UnboundedSender<Line>,
    /// How many lines without an answer are not written yet.
    unwritten: AtomicUsize,
    waiting: Mutex<Waiting>,
    farewell: watch::Sender<Option<Vec<Value>>>,
    ended: watch::Sender<bool>,
}

struct Line {
    text: String,
    answered: bool,
}

/// The requests that have no answer yet.
#[derive(Default)]
struct Waiting {
    /// In the order they were sent. One that was given up stays, or its late
    /// answer would go to the next request.
    in_order: VecDeque<Option<oneshot::Sender<Answer>>>,
    by_rid: HashMap<u64, oneshot::Sender<Answer>>,
    /// The last thing the driver said that wasn't an answer: its reason, if it
    /// exits.
    last_text: String,
    /// Why there will be no more answers.
    ended: Option<String>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Driver {
    /// `resolve` finds the program, or says why there is none. It may take its
    /// time, and is asked each time the driver has to be started. `on_spawn`
    /// gets each new process right after it was created.
    pub fn new(resolve: Resolve, on_spawn: OnSpawn) -> Driver {
        Driver(Arc::new(Inner {
            resolve,
            on_spawn,
            current: Mutex::default(),
            starting: Arc::default(),
            events: broadcast::Sender::new(64),
            next_rid: AtomicU64::new(1),
        }))
    }

    /// Sends a command and waits for the answer, first starting the driver if
    /// it isn't running. `limit` counts from when it runs. A request that fails
    /// is not sent again: it may have been carried out.
    pub async fn request(&self, msg: Value, limit: Duration) -> Result<Value, String> {
        let process = self.process().await?;
        let rid = self.0.next_rid.fetch_add(1, Ordering::Relaxed);
        let answer = process.ask(msg, rid)?;
        match timeout(limit, answer).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err(process.exit_text("")),
            Err(_) => {
                lock(&process.waiting).by_rid.remove(&rid);
                Err(process.timeout_text())
            }
        }
    }

    /// Sends a command that gets no answer. Never waits. The message is dropped
    /// if the driver isn't running, or is far behind.
    pub fn send(&self, msg: Value) {
        let process = lock(&self.0.current).process.clone();
        if let Some(process) = process {
            process.tell(&msg);
        }
    }

    /// The driver's "ready" and "error" lines. A process that ends by itself
    /// counts as an "error" too.
    pub fn events(&self) -> broadcast::Receiver<Value> {
        self.0.events.subscribe()
    }

    pub fn running(&self) -> bool {
        lock(&self.0.current).process.is_some()
    }

    /// Ends the driver for good: it gets the farewell and a moment to finish,
    /// then it is killed. A process left behind would keep the device to itself
    /// and lock out the next start.
    pub async fn shutdown(&self, farewell: Vec<Value>) {
        let process = {
            let mut current = lock(&self.0.current);
            current.closed = true;
            current.process.clone()
        };
        let Some(process) = process else { return };
        let mut ended = process.ended.subscribe();
        process.farewell.send_if_modified(|f| {
            let first = f.is_none();
            if first {
                *f = Some(farewell);
            }
            first
        });
        // The process's own task keeps to these times; this is in case it is
        // stuck.
        let limit = GRACE + KILL + LAST_WORDS + Duration::from_secs(1);
        let _ = timeout(limit, ended.wait_for(|ended| *ended)).await;
    }

    /// Starts the driver if it isn't running.
    pub(crate) async fn start(&self) -> Result<(), String> {
        self.process().await.map(|_| ())
    }

    async fn process(&self) -> Result<Arc<Process>, String> {
        if let Some(process) = self.0.current()? {
            return Ok(process);
        }
        let guard = self.0.starting.clone().lock_owned().await;
        if let Some(process) = self.0.current()? {
            return Ok(process);
        }
        let inner = self.0.clone();
        // Takes the guard along: a start goes on when the caller gives up.
        let started = tokio::task::spawn_blocking(move || {
            let _guard = guard;
            inner.spawn()
        });
        started
            .await
            .unwrap_or_else(|e| Err(format!("The driver failed to start: {e}")))
    }
}

impl Inner {
    fn current(&self) -> Result<Option<Arc<Process>>, String> {
        let current = lock(&self.current);
        if current.closed {
            return Err(CLOSING.into());
        }
        Ok(current.process.clone())
    }

    /// Finds the program and starts it. Can take seconds.
    fn spawn(self: Arc<Self>) -> Result<Arc<Process>, String> {
        let spec = (self.resolve)()?;
        self.current()?; // closed meanwhile?
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(CREATE_NO_WINDOW);
        let child = command
            .spawn()
            .map_err(|e| format!("{} failed to start: {e}", spec.label))?;
        (self.on_spawn)(&child);

        let (lines, queue) = mpsc::unbounded_channel();
        let process = Arc::new(Process {
            label: spec.label,
            by_rid: spec.by_rid,
            lines,
            unwritten: AtomicUsize::new(0),
            waiting: Mutex::default(),
            farewell: watch::Sender::new(None),
            ended: watch::Sender::new(false),
        });
        {
            let mut current = lock(&self.current);
            if current.closed {
                return Err(CLOSING.into()); // dropping the child kills it
            }
            current.process = Some(process.clone());
        }
        tokio::spawn(self.look_after(process.clone(), child, queue));
        Ok(process)
    }

    /// Runs as long as the process does.
    async fn look_after(
        self: Arc<Self>,
        process: Arc<Process>,
        mut child: Child,
        queue: mpsc::UnboundedReceiver<Line>,
    ) {
        let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
        // Nobody needs its debug output, but it would stop at a full pipe.
        let mut stderr = child.stderr.take();
        let drain = tokio::spawn(async move {
            if let Some(stderr) = &mut stderr {
                let _ = io::copy(stderr, &mut io::sink()).await;
            }
        });
        let read = process.read(stdout, &self.events);
        tokio::pin!(read);
        let mut reading = true;
        // Without its input or output a driver is of no use, even if it lives.
        tokio::select! {
            _ = child.wait() => {}
            () = &mut read => reading = false,
            () = process.write(stdin, queue) => {}
            () = process.out_of_time() => {}
        }
        let _ = child.start_kill();
        let _ = timeout(KILL, child.wait()).await;
        if reading {
            let _ = timeout(LAST_WORDS, read).await;
        }
        drain.abort();

        // First, so that whoever hears of the end can start it again.
        let closed = {
            let mut current = lock(&self.current);
            current.process = None;
            current.closed
        };
        let why = process.end();
        if !closed {
            let event = json!({"ok": false, "event": "error", "error": why});
            let _ = self.events.send(event); // fails only without listeners
        }
        process.ended.send_replace(true);
    }
}

impl Process {
    fn ask(&self, mut msg: Value, rid: u64) -> Result<oneshot::Receiver<Answer>, String> {
        let (sender, answer) = oneshot::channel();
        let mut waiting = lock(&self.waiting);
        if let Some(why) = &waiting.ended {
            return Err(why.clone());
        }
        if self.by_rid {
            if let Some(msg) = msg.as_object_mut() {
                msg.insert("rid".into(), json!(rid));
            }
            waiting.by_rid.insert(rid, sender);
        } else {
            waiting.in_order.push_back(Some(sender));
        }
        // Still holding the lock, so that both queues have the same order. If
        // nobody writes any more, `end` answers.
        let _ = self.lines.send(Line {
            text: format!("{msg}\n"),
            answered: true,
        });
        Ok(answer)
    }

    fn tell(&self, msg: &Value) {
        if self.unwritten.fetch_add(1, Ordering::Relaxed) >= MAX_WAITING {
            self.unwritten.fetch_sub(1, Ordering::Relaxed);
            return;
        }
        let _ = self.lines.send(Line {
            text: format!("{msg}\n"),
            answered: false,
        });
    }

    /// Hands the driver its lines. Returns when it takes no more.
    async fn write(&self, stdin: Option<ChildStdin>, mut queue: mpsc::UnboundedReceiver<Line>) {
        let Some(mut stdin) = stdin else { return };
        let mut farewell = self.farewell.subscribe();
        loop {
            let line = tokio::select! {
                biased;
                // What is still in the queue would only use up the time.
                () = async { let _ = farewell.wait_for(Option::is_some).await; } => break,
                line = queue.recv() => line,
            };
            let Some(line) = line else { return };
            if !line.answered {
                self.unwritten.fetch_sub(1, Ordering::Relaxed);
            }
            if write_line(&mut stdin, &line.text).await.is_err() {
                return;
            }
        }
        let farewell = farewell.borrow().clone().unwrap_or_default();
        for msg in farewell {
            if write_line(&mut stdin, &format!("{msg}\n")).await.is_err() {
                return;
            }
        }
        drop(stdin); // the end of its input
        std::future::pending().await
    }

    /// Returns when the time after the farewell is up.
    async fn out_of_time(&self) {
        let mut farewell = self.farewell.subscribe();
        let _ = farewell.wait_for(Option::is_some).await;
        sleep(GRACE).await;
    }

    /// Takes in the driver's lines until its output ends.
    async fn read(&self, stdout: Option<ChildStdout>, events: &broadcast::Sender<Value>) {
        let Some(stdout) = stdout else { return };
        let mut stdout = BufReader::new(stdout);
        let mut line = Vec::new();
        let mut cut = false;
        loop {
            let (used, complete) = {
                let data = match stdout.fill_buf().await {
                    Ok(data) if !data.is_empty() => data,
                    _ => break,
                };
                let end = data.iter().position(|b| *b == b'\n');
                let part = &data[..end.unwrap_or(data.len())];
                let kept = part.len().min(MAX_LINE - line.len());
                line.extend_from_slice(&part[..kept]);
                cut |= kept < part.len();
                (end.map_or(data.len(), |end| end + 1), end.is_some())
            };
            stdout.consume(used);
            if complete {
                self.take_in(&line, cut, events);
                line.clear();
                cut = false;
            }
        }
        self.take_in(&line, cut, events);
    }

    fn take_in(&self, line: &[u8], cut: bool, events: &broadcast::Sender<Value>) {
        let line = String::from_utf8_lossy(line);
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        let mut waiting = lock(&self.waiting);
        if cut && line.starts_with('{') && !self.by_rid {
            // An answer all the same: the next one is for the next request.
            waiting.answer_first(Err("The driver's answer was too long.".into()));
            return;
        }
        let Some(msg) = serde_json::from_str(line).ok().filter(Value::is_object) else {
            waiting.note(line);
            return;
        };
        let rid = msg.get("rid").filter(|rid| !rid.is_null());
        if let Some(rid) = rid {
            let asked = rid.as_u64().and_then(|rid| waiting.by_rid.remove(&rid));
            if let Some(asked) = asked {
                let _ = asked.send(self.answer(msg)); // fails if given up
            }
        } else if let Some(event) = msg.get("event") {
            if event == "ready" {
                waiting.last_text.clear();
            } else if let Some(error) = msg.get("error").and_then(Value::as_str) {
                waiting.note(error);
                // The device can't be opened and the driver is about to exit.
                // (One that numbers its answers keeps trying.)
                for place in waiting.in_order.iter_mut() {
                    if let Some(asked) = place.take() {
                        let _ = asked.send(Err(error.into()));
                    }
                }
            }
            let _ = events.send(msg);
        } else if !self.by_rid {
            let answer = self.answer(msg);
            waiting.answer_first(answer);
        }
    }

    fn answer(&self, msg: Value) -> Answer {
        if msg.get("ok") != Some(&Value::Bool(false)) {
            return Ok(msg);
        }
        let error = msg.get("error").and_then(Value::as_str).unwrap_or("");
        Err(match error {
            "" if self.label == KRAKEN => "Kraken driver error",
            "" => "driver error",
            error => error,
        }
        .into())
    }

    /// Fails everything that still waits, and says why.
    fn end(&self) -> String {
        let mut waiting = lock(&self.waiting);
        let why = self.exit_text(&waiting.last_text);
        waiting.ended = Some(why.clone());
        let in_order = std::mem::take(&mut waiting.in_order);
        let by_rid = std::mem::take(&mut waiting.by_rid);
        for asked in in_order.into_iter().flatten().chain(by_rid.into_values()) {
            let _ = asked.send(Err(why.clone()));
        }
        why
    }

    fn exit_text(&self, last_text: &str) -> String {
        let what = if self.label == KRAKEN {
            "process exited"
        } else {
            "stopped"
        };
        let colon = if last_text.is_empty() { "" } else { ": " };
        format!("{} {what}{colon}{last_text}", self.label)
    }

    fn timeout_text(&self) -> String {
        match self.label {
            MOUSE => "The mouse took too long to answer - move it to wake it up.".into(),
            KEYBOARD => "The keyboard took too long to answer.".into(),
            label => format!("The {label} took too long to answer."),
        }
    }
}

impl Waiting {
    fn answer_first(&mut self, answer: Answer) {
        if let Some(Some(asked)) = self.in_order.pop_front() {
            let _ = asked.send(answer); // fails if given up
        }
    }

    fn note(&mut self, text: &str) {
        self.last_text = text.chars().take(200).collect();
    }
}

async fn write_line(stdin: &mut ChildStdin, line: &str) -> io::Result<()> {
    stdin.write_all(line.as_bytes()).await?;
    stdin.flush().await
}
