//! Keeps the lighting running: connects to OpenRGB, knows what every device
//! shows, and streams it. Works without the page, which only asks and changes.
//!
//! - `connection`: connecting, reconnecting, scanning for devices
//! - `looks`: what the devices show, and saving that
//! - `zones`: LED counts and types of headers
//! - `stream`: the frame loop

mod connection;
mod looks;
mod stream;
mod zones;

use crate::device::{Device, DeviceState};
use crate::effects::Effects;
use crate::openrgb::Timeouts;
use crate::settings::Shared;
use connection::Link;
use looks::Looks;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use stream::Sent;
use tokio::sync::{watch, Mutex as AsyncMutex, Notify};
use tokio::task::AbortHandle;
use tokio::time::{timeout, Instant};

/// Makes sure OpenRGB runs, starting it if needed. The call is dropped halfway
/// if the app closes meanwhile.
#[async_trait::async_trait]
pub trait Backend: Send + Sync {
    async fn ensure_running(&self) -> Result<(), String>;
}

/// The devices with drivers of our own: the Kraken's pump ring and the
/// keyboard. These may call the engine's own methods that aren't async.
pub trait Extras: Send + Sync {
    /// The ones present now. If OpenRGB lists a Kraken it drives the ring
    /// itself, and two programs must not fight over it.
    fn devices(&self, openrgb_has_kraken: bool) -> Vec<Device>;
    /// Called 30 times a second while connected, also for a device that is
    /// switched off. Must not block.
    fn stream(&self, d: &Device, st: &DeviceState, t: f64);
    /// The device's look or how it is shown has changed, or it may have
    /// forgotten it (`force`: send even what hasn't changed). Must not block.
    fn changed(&self, d: &Device, st: &DeviceState, force: bool);
}

/// How long things take. Only tests use other values.
#[doc(hidden)]
#[derive(Debug, Clone, Copy)]
pub struct Timings {
    /// Between frames.
    pub tick: Duration,
    /// Some controllers now and then drop a write. Sending an unchanged frame
    /// again this often keeps a still color from staying wrong.
    pub resend: Duration,
    /// From the last change to saving it: sliders send dozens a second.
    pub save: Duration,
    pub reconnect_first: Duration,
    pub reconnect_max: Duration,
    /// OpenRGB goes on finding devices for a while after it starts.
    pub rescans: [Duration; 2],
    /// From a scan in which OpenRGB was too slow to the next one.
    pub scan_again: Duration,
    /// From OpenRGB's last "device list updated" to scanning.
    pub list_update: Duration,
    pub direct_check: Duration,
    /// For USB and drivers to settle after waking up.
    pub resume: Duration,
    // OpenRGB can list zones and devices twice right after a resize.
    pub settle_resize: Duration,
    pub settle_restore: Duration,
    pub settle_auto: Duration,
    pub client: Timeouts,
}

impl Default for Timings {
    fn default() -> Self {
        let ms = Duration::from_millis;
        Timings {
            tick: ms(33),
            resend: ms(2000),
            save: ms(600),
            reconnect_first: ms(4000),
            reconnect_max: ms(30_000),
            rescans: [ms(5000), ms(15_000)],
            scan_again: ms(15_000),
            list_update: ms(1500),
            direct_check: ms(120_000),
            resume: ms(8000),
            settle_resize: ms(500),
            settle_restore: ms(600),
            settle_auto: ms(700),
            client: Timeouts::default(),
        }
    }
}

/// How long shutdown waits for an attempt to connect to end.
const ATTEMPT_END: Duration = Duration::from_secs(1);

/// Everything the frame loop reads. Held only for moments: never while reading
/// or writing a file, or waiting.
#[derive(Default)]
struct Core {
    /// None while not connected.
    link: Option<Link>,
    /// Why not, if something went wrong.
    error: Option<String>,
    looks: Looks,
}

struct Inner {
    shared: Arc<Shared>,
    backend: Arc<dyn Backend>,
    extras: Arc<dyn Extras>,
    addr: String,
    timings: Timings,
    /// The effects' clock counts from here.
    started: Instant,
    core: Mutex<Core>,
    /// Held from reading a data file to having written it, so that two changes
    /// can't undo each other. Taken before `core`, never while holding it.
    files: Mutex<()>,
    /// By device key.
    sent: Mutex<HashMap<String, Sent>>,
    /// zonefmt.json, once it has been read.
    formats: Mutex<Option<Map<String, Value>>>,
    /// Copied from the settings: their lock can be held for a while during a
    /// save, and the frame loop must not wait for that.
    dram_gap: AtomicU64,
    connecting: AsyncMutex<()>,
    /// How many attempts to connect have finished.
    attempts: AtomicU64,
    /// One scan at a time. Holds the keys of the devices whose saved zone sizes
    /// have been dealt with on this connection.
    scan: AsyncMutex<HashSet<String>>,
    /// How many devices OpenRGB had at the last scan. 0 on a new connection,
    /// which may count them in another order.
    counted: AtomicU32,
    /// Whether OpenRGB was too slow for a part of the last scan.
    too_slow: watch::Sender<bool>,
    reasserting: AsyncMutex<()>,
    save_changed: Notify,
    reconnect: Notify,
    refresh: Notify,
    start_called: AtomicBool,
    tasks: Mutex<Vec<AbortHandle>>,
    /// Set for good when the app closes. From then on nothing connects.
    stopped: watch::Sender<bool>,
}

/// A handle; clones share one engine.
#[derive(Clone)]
pub struct Engine(Arc<Inner>);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic elsewhere must not stop the lights.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn failed(error: impl Into<String>) -> Value {
    json!({"ok": false, "error": error.into()})
}

impl Engine {
    pub fn new(
        shared: Arc<Shared>,
        backend: Arc<dyn Backend>,
        extras: Arc<dyn Extras>,
        addr: String,
    ) -> Engine {
        Engine::with_timings(shared, backend, extras, addr, Timings::default())
    }

    #[doc(hidden)]
    pub fn with_timings(
        shared: Arc<Shared>,
        backend: Arc<dyn Backend>,
        extras: Arc<dyn Extras>,
        addr: String,
        timings: Timings,
    ) -> Engine {
        let engine = Engine(Arc::new(Inner {
            shared,
            backend,
            extras,
            addr,
            timings,
            started: Instant::now(),
            core: Mutex::default(),
            files: Mutex::default(),
            sent: Mutex::default(),
            formats: Mutex::default(),
            dram_gap: AtomicU64::default(),
            connecting: AsyncMutex::default(),
            attempts: AtomicU64::default(),
            scan: AsyncMutex::default(),
            counted: AtomicU32::default(),
            too_slow: watch::Sender::new(false),
            reasserting: AsyncMutex::default(),
            save_changed: Notify::new(),
            reconnect: Notify::new(),
            refresh: Notify::new(),
            start_called: AtomicBool::default(),
            tasks: Mutex::default(),
            stopped: watch::Sender::new(false),
        }));
        engine.note_settings();
        engine
    }

    /// Starts the background work, once. Needs a tokio runtime.
    fn ensure_tasks(&self) {
        let mut tasks = lock(&self.0.tasks);
        if tasks.is_empty() && !self.is_stopped() {
            let e = || self.clone();
            tasks.push(tokio::spawn(e().frame_loop(Effects::new())).abort_handle());
            tasks.push(tokio::spawn(e().save_loop()).abort_handle());
            tasks.push(tokio::spawn(e().reconnect_loop()).abort_handle());
            tasks.push(tokio::spawn(e().refresh_loop()).abort_handle());
        }
    }

    /// Has a task end at shutdown.
    fn keep_task(&self, task: AbortHandle) {
        let mut tasks = lock(&self.0.tasks);
        if self.is_stopped() {
            task.abort();
        }
        tasks.push(task);
    }

    fn is_stopped(&self) -> bool {
        *self.0.stopped.borrow()
    }

    /// Everything a page needs when it opens. `error` says why there is no
    /// connection; without it the first attempt is still running.
    pub fn snapshot(&self) -> Value {
        let (connected, error) = {
            let core = lock(&self.0.core);
            (core.link.is_some(), core.error.clone())
        };
        let mut v = self.devices_and_state();
        v["ok"] = json!(connected);
        v["connected"] = json!(connected);
        if let Some(error) = error {
            v["error"] = json!(error);
        }
        v
    }

    /// The payload of `devices-updated` and `conn-restored`.
    fn devices_and_state(&self) -> Value {
        let (devices, states) = {
            let core = lock(&self.0.core);
            (core.looks.devices.clone(), core.looks.states.clone())
        };
        json!({"devices": *devices, "state": states})
    }

    fn reply(&self, result: Result<(), String>) -> Value {
        match result {
            Ok(()) => {
                let mut v = self.devices_and_state();
                v["ok"] = json!(true);
                v
            }
            Err(e) => failed(e),
        }
    }

    pub fn settings(&self) -> Value {
        Value::Object(lock(&self.0.shared.settings).get().clone())
    }

    /// Merges and saves, and does what concerns the lighting. The rest (start
    /// with Windows, hotkeys, updates) is up to the caller.
    pub fn set_settings(&self, partial: &Value) -> Value {
        let partial = partial.as_object().cloned().unwrap_or_default();
        let previous = self.0.shared.update_settings(&partial);
        self.note_settings();
        const MODE: &str = "krakenRingMode";
        if partial.contains_key(MODE) && partial.get(MODE) != previous.get(MODE) {
            self.tell_extras(|d| d.kraken, true);
        }
        json!({"ok": true, "settings": self.settings()})
    }

    fn note_settings(&self) {
        let gap = lock(&self.0.shared.settings).dram_gap_ms();
        self.0.dram_gap.store(gap, Ordering::Relaxed);
    }

    /// Calls `Extras::changed` for the listed devices of our own.
    fn tell_extras(&self, which: impl Fn(&Device) -> bool, force: bool) {
        if self.is_stopped() {
            return; // their drivers are closing too
        }
        let mut own = Vec::new();
        {
            let core = lock(&self.0.core);
            for d in core.looks.devices.iter() {
                if (d.kraken || d.monsgeek) && which(d) {
                    let st = core.looks.states.get(&d.id.to_string());
                    own.extend(st.map(|st| (d.clone(), st.clone())));
                }
            }
        }
        for (d, st) in own {
            self.0.extras.changed(&d, &st, force);
        }
    }

    /// For work with files, which can wait for a locked one.
    async fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Engine) -> T + Send + 'static,
    ) -> T {
        let engine = self.clone();
        match tokio::task::spawn_blocking(move || work(&engine)).await {
            Ok(done) => done,
            Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
            // The runtime is shutting down and will drop this task too.
            Err(_) => std::future::pending().await,
        }
    }

    fn log(&self, msg: &str) {
        self.0.shared.store.log(msg);
    }

    /// Logs without touching the disk on this task, for the frame loop.
    fn log_later(&self, msg: String) {
        let engine = self.clone();
        tokio::task::spawn_blocking(move || engine.log(&msg));
    }

    /// Stops everything for good and saves what isn't saved yet.
    pub async fn shutdown(&self) {
        // First, so that whatever is still running can't connect again. Calls
        // that change devices fail once the connection is closed.
        self.0.stopped.send_replace(true);
        for task in lock(&self.0.tasks).iter() {
            task.abort();
        }
        self.unlink();
        self.blocking(Engine::save_now).await;
        // An attempt to connect ends at its next step. Closing doesn't depend
        // on it, so one that is stuck is left behind.
        let _ = timeout(ATTEMPT_END, self.0.connecting.lock()).await;
    }
}
