//! OpenRGB, which does the lighting of everything that has no driver of our
//! own: finds it, starts it hidden, keeps it to this PC, and ends it.

use crate::job::{self, Job};
use crate::paths::Paths;
use rgb_core::engine::Backend;
use rgb_core::settings::Shared;
use rgb_core::store::Store;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::process::Command;
use tokio::sync::watch;
use tokio::time::{sleep, timeout};

/// Where OpenRGB listens.
pub const ADDRESS: &str = "127.0.0.1:6742";

/// The Kraken 2024 Elite's ring freezes when streamed per LED - OpenRGB's way
/// of driving it (its own bug tracker: animates only at ~1 update/s). RGB
/// Studio drives that ring itself, so OpenRGB must leave it alone.
const KRAKEN_DETECTOR: &str = "NZXT Kraken 2024 ELITE Series RGB";

const NEEDS_GUI: &str = "openrgbNeedsGui";

/// If OpenRGB is crashing on some hardware, hammering it with restarts just
/// produces a storm of flicker - better to wait.
const BETWEEN_STARTS: Duration = Duration::from_secs(20);
/// Without its window OpenRGB should last longer than this, or it can't do
/// without.
const QUITS_EARLY: Duration = Duration::from_secs(15);
/// OpenRGB 1.x can take a while to finish device detection on first start.
const UP_WITHIN: u32 = 60;

pub struct OpenRgb(Arc<Inner>);

struct Inner {
    shared: Arc<Shared>,
    paths: Paths,
    job: Job,
    has_kraken: Box<dyn Fn() -> bool + Send + Sync>,
    address: String,
    last_start: Mutex<Option<Instant>>,
    /// Whether the one we started runs.
    running: watch::Sender<bool>,
    stopping: watch::Sender<bool>,
}

impl OpenRgb {
    /// `has_kraken`: whether this PC is known to have a Kraken by now.
    pub fn new(
        shared: Arc<Shared>,
        paths: Paths,
        job: Job,
        has_kraken: Box<dyn Fn() -> bool + Send + Sync>,
        address: String,
    ) -> OpenRgb {
        OpenRgb(Arc::new(Inner {
            shared,
            paths,
            job,
            has_kraken,
            address,
            last_start: Mutex::default(),
            running: watch::Sender::new(false),
            stopping: watch::Sender::new(false),
        }))
    }

    /// Ends OpenRGB for good, if it was us who started it.
    pub async fn stop(&self) {
        self.0.stopping.send_replace(true);
        let mut running = self.0.running.subscribe();
        let _ = timeout(Duration::from_secs(1), running.wait_for(|r| !*r)).await;
    }
}

#[async_trait::async_trait]
impl Backend for OpenRgb {
    async fn ensure_running(&self) -> Result<(), String> {
        if server_up(&self.0.address).await {
            return Ok(());
        }
        let inner = self.0.clone();
        let (exe, args, headless) = tokio::task::spawn_blocking(move || inner.prepare())
            .await
            .map_err(|e| e.to_string())??;
        self.0.start(&exe, &args, headless).await
    }
}

impl Inner {
    fn log(&self, line: &str) {
        self.shared.store.log(line);
    }

    /// All that has to be in place before OpenRGB starts. Reads and writes
    /// files, and can wait for the firewall.
    fn prepare(&self) -> Result<(PathBuf, Vec<String>, bool), String> {
        let exe = find_exe(&self.paths).ok_or(
            "OpenRGB backend not found. Run \"Build RGB Studio.bat\" - it downloads it into the \
             bin folder.",
        )?;
        {
            let last = &mut *self
                .last_start
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if last.is_some_and(|at| at.elapsed() < BETWEEN_STARTS) {
                return Err(
                    "OpenRGB backend not ready yet \u{2014} waiting before restarting it.".into(),
                );
            }
            *last = Some(Instant::now());
        }
        // Pin OpenRGB to a permanent config directory. The portable build
        // otherwise uses a throwaway folder each launch, so its saved zone
        // sizes and the "Do not show again" of its resize dialog never persist.
        let config = self.shared.store.dir.join("openrgb-config");
        let _ = std::fs::create_dir_all(&config);
        if (self.has_kraken)() {
            match switch_detector(&config, KRAKEN_DETECTOR, false) {
                Ok(true) => self.log(&format!("OpenRGB detector \"{KRAKEN_DETECTOR}\" disabled")),
                Ok(false) => {}
                Err(e) => self.log(&format!("could not update OpenRGB detectors: {e}")),
            }
        }
        self.log(&format!("starting OpenRGB: {}", exe.display()));
        #[cfg(windows)]
        self.keep_local(&exe);
        let headless = {
            let settings = self.shared.settings.lock();
            let settings = settings.unwrap_or_else(PoisonError::into_inner);
            settings.get().get(NEEDS_GUI) != Some(&Value::Bool(true))
        };
        Ok((exe, arguments(&config, headless), headless))
    }

    async fn start(
        self: &Arc<Self>,
        exe: &Path,
        args: &[String],
        headless: bool,
    ) -> Result<(), String> {
        let mut stopping = self.stopping.subscribe();
        if *stopping.borrow() {
            return Err("RGB Studio is closing".into());
        }
        // No console: OpenRGB 1.1 prints its log to whatever console it
        // inherits.
        let mut child = Command::from(command(exe, args))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| crashed(&format!("failed to start: {e}")))?;
        self.job.add(&child);
        self.running.send_replace(true);

        // Looked after by a task of its own, as whoever waits here may give up.
        let ended = watch::Sender::new(None);
        let mut end = ended.subscribe();
        let inner = self.clone();
        tokio::spawn(async move {
            let started = Instant::now();
            let stop = async { stopping.wait_for(|stopping| *stopping).await.is_ok() };
            tokio::select! {
                biased;
                _ = stop => {
                    let _ = child.kill().await;
                    inner.running.send_replace(false);
                }
                status = child.wait() => {
                    let code = status.ok().and_then(|s| s.code());
                    let code = code.map_or("unknown".into(), |code| code.to_string());
                    let early = headless && started.elapsed() < QUITS_EARLY;
                    let how = format!("exited with code {code}");
                    inner.running.send_replace(false);
                    ended.send_replace(Some(how.clone()));
                    let noted = tokio::task::spawn_blocking(move || inner.note_exit(&how, early));
                    let _ = noted.await;
                }
            }
        });

        for second in 1..=UP_WITHIN {
            sleep(Duration::from_secs(1)).await;
            if server_up(&self.address).await {
                self.log(&format!("OpenRGB server up after {second} s"));
                return Ok(());
            }
            if let Some(how) = &*end.borrow_and_update() {
                return Err(crashed(how));
            }
        }
        Err("OpenRGB backend started but its server did not come up within 60 s.".into())
    }

    fn note_exit(&self, how: &str, early: bool) {
        self.log(&format!("OpenRGB {how}"));
        // Safety net: if this build quits right away without its window, use the
        // minimized-to-tray start from now on (and remember it).
        if early {
            let needs_gui = Map::from_iter([(NEEDS_GUI.to_string(), json!(true))]);
            self.shared.update_settings(&needs_gui);
            self.log("OpenRGB headless start failed - using the minimized start instead");
        }
    }

    /// OpenRGB's SDK server (port 6742) is only meant for RGB Studio on this
    /// PC. Block inbound network traffic to OpenRGB.exe so nothing else on the
    /// network can drive it; Windows Firewall never filters localhost, so RGB
    /// Studio's own connection is unaffected.
    #[cfg(windows)]
    fn keep_local(&self, exe: &Path) {
        const RULE: &str = "name=RGBStudio-OpenRGB-LocalOnly";
        let exe = exe.to_string_lossy();
        let netsh = |args: &[&str]| {
            let mut command = job::quiet(crate::paths::system().join("netsh.exe"));
            command.args(["advfirewall", "firewall"]).args(args);
            job::output(command, Some(&self.job), Duration::from_secs(15))
        };
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).to_lowercase();
        let there = netsh(&["show", "rule", RULE, "verbose"]);
        if there.is_ok_and(|r| r.status.success() && text(&r.stdout).contains(&exe.to_lowercase()))
        {
            return;
        }
        let _ = netsh(&["delete", "rule", RULE]);
        let program = format!("program={exe}");
        let how = match netsh(&[
            "add",
            "rule",
            RULE,
            "dir=in",
            "action=block",
            &program,
            "enable=yes",
            "profile=any",
        ]) {
            Ok(r) if r.status.success() => "ok".to_string(),
            Ok(r) => format!(
                "failed: {} {}",
                text(&r.stdout).trim(),
                text(&r.stderr).trim()
            ),
            Err(e) => format!("failed: {e}"),
        };
        self.log(&format!("firewall: OpenRGB SDK kept local ({how})"));
    }
}

fn crashed(how: &str) -> String {
    format!("OpenRGB backend {how} (it crashed or refused to start).")
}

fn find_exe(paths: &Paths) -> Option<PathBuf> {
    // The bundled one, or a system install, just in case.
    let installed = [
        r"C:\Program Files\OpenRGB\OpenRGB.exe",
        r"C:\Program Files (x86)\OpenRGB\OpenRGB.exe",
    ];
    let installed = installed.into_iter().map(PathBuf::from);
    paths
        .bundled("bin/OpenRGB/OpenRGB.exe")
        .or_else(|| installed.into_iter().find(|exe| exe.is_file()))
}

/// Headless: '--server' without '--startminimized' (which implies the window)
/// runs only the SDK server - no window and no OpenRGB tray icon.
/// '--noautoconnect' stops it from trying to join some other OpenRGB server as a
/// client. The fallback has a tray icon, but works.
fn arguments(config: &Path, headless: bool) -> Vec<String> {
    let how = if headless {
        "--noautoconnect"
    } else {
        "--startminimized"
    };
    let config = config.to_string_lossy();
    ["--config", &config, "--server", how]
        .map(str::to_string)
        .to_vec()
}

fn command(exe: &Path, args: &[String]) -> std::process::Command {
    let mut command = job::quiet(exe);
    command.args(args);
    // Started by the scheduled task, ours is the one of Windows itself.
    if let Some(folder) = exe.parent() {
        command.current_dir(folder);
    }
    command
}

/// Turns one device detector on or off in OpenRGB's config, which it reads when
/// it starts. True if that was a change.
fn switch_detector(config: &Path, name: &str, on: bool) -> std::io::Result<bool> {
    const FILE: &str = "OpenRGB.json";
    let store = Store {
        dir: config.to_path_buf(),
    };
    let mut all = store.try_read(FILE)?;
    let detectors = object(all.entry("Detectors"));
    let detectors = object(detectors.entry("detectors"));
    if detectors.get(name) == Some(&json!(on)) {
        return Ok(false);
    }
    detectors.insert(name.into(), json!(on));
    store.write(FILE, &Value::Object(all))?;
    Ok(true)
}

/// The object at a key, put there if there is none.
fn object(entry: serde_json::map::Entry<'_>) -> &mut Map<String, Value> {
    let value = entry.or_insert_with(|| json!({}));
    if !value.is_object() {
        *value = json!({});
    }
    match value {
        Value::Object(map) => map,
        _ => unreachable!("made an object just now"),
    }
}

/// "Is an OpenRGB server there?" - done as a REAL SDK hello (magic header +
/// protocol-version request), then a clean close. OpenRGB 1.1 answers a
/// connection that is dropped without a word by resetting its connection
/// handler, so the app's real connect right after kept failing.
async fn server_up(address: &str) -> bool {
    const LIMIT: Duration = Duration::from_millis(1500);
    let Ok(Ok(mut stream)) = timeout(LIMIT, TcpStream::connect(address)).await else {
        return false;
    };
    // To device 0: packet 40 (which protocol version?) with 4 bytes, our 5.
    let mut hello = b"ORGB".to_vec();
    for number in [0u32, 40, 4, 5] {
        hello.extend(number.to_le_bytes());
    }
    if stream.write_all(&hello).await.is_err() {
        return false;
    }
    let mut answer = [0; 64];
    let up = match timeout(LIMIT, stream.read(&mut answer)).await {
        Ok(Ok(length)) => length > 0,
        Ok(Err(_)) => false,
        Err(_) => true, // connected but silent = up
    };
    let _ = stream.shutdown().await;
    // Its last words are still read, so that it isn't cut off either.
    tokio::spawn(async move {
        let rest = async { while stream.read(&mut answer).await.is_ok_and(|n| n > 0) {} };
        let _ = timeout(Duration::from_millis(200), rest).await;
    });
    up
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn asks_properly_whether_openrgb_is_there() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut hello = [0; 20];
            s.read_exact(&mut hello).await.unwrap();
            s.write_all(b"ORGB answer").await.unwrap();
            let rest = s.read(&mut [0; 8]).await.unwrap(); // 0 = a clean close
            drop(listener);
            (hello, rest)
        });
        assert!(server_up(&address).await);
        let (hello, rest) = server.await.unwrap();
        assert_eq!(&hello, b"ORGB\0\0\0\0\x28\0\0\0\x04\0\0\0\x05\0\0\0");
        assert_eq!(rest, 0);
        assert!(!server_up(&address).await); // nobody there any more
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_server_counts_as_there() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let silent = tokio::spawn(async move {
            let _connection = listener.accept().await;
            std::future::pending::<()>().await
        });
        assert!(server_up(&address).await);
        silent.abort();
    }

    #[test]
    fn detector_switch_keeps_the_rest() {
        let t = TestDir::new();
        let read = || {
            let text = std::fs::read(t.0.join("OpenRGB.json")).unwrap();
            serde_json::from_slice::<Value>(&text).unwrap()
        };
        assert!(switch_detector(&t.0, "Kraken", false).unwrap());
        assert_eq!(
            read(),
            json!({"Detectors": {"detectors": {"Kraken": false}}})
        );
        assert!(!switch_detector(&t.0, "Kraken", false).unwrap());

        let mine = json!({"Theme": "dark", "Detectors": {"initial": 1, "detectors": {"A": true}}});
        std::fs::write(t.0.join("OpenRGB.json"), mine.to_string()).unwrap();
        assert!(switch_detector(&t.0, "Kraken", false).unwrap());
        assert_eq!(
            read(),
            json!({"Theme": "dark", "Detectors": {"initial": 1,
                "detectors": {"A": true, "Kraken": false}}})
        );
    }

    #[test]
    fn works_in_its_own_folder() {
        let exe = Path::new("bin").join("OpenRGB").join("OpenRGB.exe");
        let command = command(&exe, &["--server".into()]);
        assert_eq!(command.get_program(), exe.as_os_str());
        assert_eq!(command.get_current_dir(), exe.parent());
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["--server"]);
    }

    #[test]
    fn started_without_a_window_unless_it_needs_one() {
        let config = Path::new("cfg");
        assert_eq!(
            arguments(config, true),
            ["--config", "cfg", "--server", "--noautoconnect"]
        );
        assert_eq!(
            arguments(config, false),
            ["--config", "cfg", "--server", "--startminimized"]
        );
    }

    #[cfg(unix)]
    mod with_a_stand_in {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        /// OpenRGB as a shell script, on an address where nobody listens.
        fn openrgb(t: &TestDir, script: &str) -> OpenRgb {
            let exe = t.file("app/resources/bin/OpenRGB/OpenRGB.exe");
            std::fs::write(&exe, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&exe, PermissionsExt::from_mode(0o755)).unwrap();
            OpenRgb::new(
                Shared::new(t.0.join("data")),
                Paths::new(t.0.join("app/RGB Studio.exe")),
                Job,
                Box::new(|| true),
                "127.0.0.1:1".into(),
            )
        }

        fn setting(openrgb: &OpenRgb) -> Option<Value> {
            let settings = openrgb.0.shared.settings.lock().unwrap();
            settings.get().get(NEEDS_GUI).cloned()
        }

        #[tokio::test]
        async fn one_that_quits_at_once_gets_its_window_next_time() {
            let t = TestDir::new();
            let openrgb = openrgb(&t, &format!("echo \"$@\" > {}/args; exit 7", t.0.display()));
            let error = openrgb.ensure_running().await.unwrap_err();
            assert_eq!(
                error,
                "OpenRGB backend exited with code 7 (it crashed or refused to start)."
            );
            let args = std::fs::read_to_string(t.0.join("args")).unwrap();
            assert!(
                args.ends_with("openrgb-config --server --noautoconnect\n"),
                "{args}"
            );
            let config = t.0.join("data/openrgb-config/OpenRGB.json");
            assert!(std::fs::read_to_string(config)
                .unwrap()
                .contains(KRAKEN_DETECTOR));
            for _ in 0..100 {
                if setting(&openrgb).is_some() {
                    break;
                }
                sleep(Duration::from_millis(20)).await;
            }
            assert_eq!(setting(&openrgb), Some(json!(true)));

            // Not again right away.
            let error = openrgb.ensure_running().await.unwrap_err();
            assert!(error.contains("not ready yet"), "{error}");
            *openrgb.0.last_start.lock().unwrap() = None;
            openrgb.ensure_running().await.unwrap_err();
            let args = std::fs::read_to_string(t.0.join("args")).unwrap();
            assert!(args.ends_with("--server --startminimized\n"), "{args}");
        }

        #[tokio::test]
        async fn stopping_it_is_not_taken_for_a_crash() {
            let t = TestDir::new();
            let openrgb = Arc::new(openrgb(&t, "exec sleep 60"));
            let starting = tokio::spawn({
                let openrgb = openrgb.clone();
                async move { openrgb.ensure_running().await }
            });
            let mut running = openrgb.0.running.subscribe();
            running.wait_for(|r| *r).await.unwrap();
            starting.abort(); // as the engine does when it shuts down
            let started = Instant::now();
            openrgb.stop().await;
            assert!(!*openrgb.0.running.borrow());
            assert!(started.elapsed() < Duration::from_secs(1));
            assert_eq!(setting(&openrgb), None);
            // and it stays that way
            *openrgb.0.last_start.lock().unwrap() = None;
            assert_eq!(
                openrgb.ensure_running().await.unwrap_err(),
                "RGB Studio is closing"
            );
        }

        #[tokio::test]
        async fn without_openrgb_it_says_so() {
            let t = TestDir::new();
            let openrgb = openrgb(&t, "");
            std::fs::remove_dir_all(t.0.join("app")).unwrap();
            let error = openrgb.ensure_running().await.unwrap_err();
            assert!(error.starts_with("OpenRGB backend not found."), "{error}");
        }
    }
}
