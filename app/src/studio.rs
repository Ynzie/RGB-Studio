//! Puts the parts together: starts them in the right order, runs what happens
//! by the clock, and ends them.

use crate::hotkeys::Hotkeys;
use crate::tray::{Shown, Tray};
use crate::{events, window};
use rgb_core::driver::{self, Driver};
use rgb_core::engine::Engine;
use rgb_core::kraken::SpecialDevices;
use rgb_core::lcd::Lcd;
use rgb_core::migrate;
use rgb_core::overlay::FontVec;
use rgb_core::settings::Shared;
use rgb_core::store::Store;
use rgb_core::updater::{Updater, UpdaterConfig, OWNER, REPO};
use rgb_studio_lib::backend::{self, OpenRgb};
use rgb_studio_lib::hw::{self, Hardware};
use rgb_studio_lib::job::Job;
#[cfg(not(feature = "smoke-test"))]
use rgb_studio_lib::monitors;
use rgb_studio_lib::net::{GitHub, Steam};
use rgb_studio_lib::paths::{self, Paths};
use rgb_studio_lib::python::{self, Python, CANDIDATES};
use rgb_studio_lib::sensors::{self, Sensors};
use rgb_studio_lib::steam;
use rgb_studio_lib::wallpapers::{without_wallpapers, ThisPc, Wallpapers};
use rgb_studio_lib::workshop::{open_steam, Workshop};
use rgb_studio_lib::{actions, installer, launcher, power};
use serde_json::{json, Map, Value};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tauri::async_runtime::{spawn, spawn_blocking, JoinHandle};
use tauri::{AppHandle, Manager};
use tokio::sync::{watch, Mutex as AsyncMutex};
use tokio::time::{sleep, timeout};
use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

/// The lighting waits this long for the first look at the hardware. It takes
/// milliseconds; if something is wrong, everything counts as present at first.
const FIRST_LOOK: Duration = Duration::from_secs(3);
/// So that a newly plugged device is picked up without a restart.
const LOOK_EVERY: Duration = Duration::from_secs(180);
/// Shortly after start (boot is busy enough), then every 6 hours.
const FIRST_UPDATE_CHECK: Duration = Duration::from_secs(45);
const UPDATE_CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const DPI_AFTER_START: Duration = Duration::from_secs(8);
const DPI_AFTER_RESUME: Duration = Duration::from_secs(5);
/// Nothing may keep the app from ending.
const QUIT_WITHIN: Duration = Duration::from_secs(10);
/// Windows gives a program 5 seconds when the user logs off.
const SESSION_END_WITHIN: Duration = Duration::from_millis(4500);

pub const MOUSE_LIMIT: Duration = Duration::from_secs(30);

pub struct Studio {
    pub app: AppHandle,
    pub shared: Arc<Shared>,
    pub engine: Engine,
    pub special: Arc<SpecialDevices>,
    pub lcd: Arc<Lcd>,
    pub mouse: Driver,
    pub updater: Arc<Updater>,
    pub sensors: Sensors,
    pub wallpapers: Wallpapers,
    pub workshop: Workshop,
    hardware: Arc<Mutex<Hardware>>,
    backend: Arc<OpenRgb>,
    hotkeys: Hotkeys,
    tray: Option<Tray>,
    paths: Paths,
    job: Job,
    timers: Mutex<Vec<JoinHandle<()>>>,
    /// Keeps changes of the scheduled task one after the other.
    task: Mutex<()>,
    /// Held while the mouse's DPI is set or its saved values change.
    dpi: AsyncMutex<()>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---------- how far it is ----------

/// Tauri's state while the app starts and ends.
pub struct Progress {
    ready: watch::Sender<Option<Arc<Studio>>>,
    closing: watch::Sender<Closing>,
}

#[derive(Clone, Copy, PartialEq)]
enum Closing {
    No,
    Now,
    Done,
}

impl Default for Progress {
    fn default() -> Self {
        Progress {
            ready: watch::Sender::new(None),
            closing: watch::Sender::new(Closing::No),
        }
    }
}

/// Everything, once it has started. An opening page may be faster than that.
pub async fn ready(app: &AppHandle) -> Arc<Studio> {
    let mut ready = app.state::<Progress>().ready.subscribe();
    if let Ok(studio) = ready.wait_for(Option::is_some).await {
        if let Some(studio) = &*studio {
            return studio.clone();
        }
    }
    std::future::pending().await // the app is ending
}

/// Runs something as soon as everything has started.
pub fn when_ready<F>(app: &AppHandle, work: impl FnOnce(Arc<Studio>) -> F + Send + 'static)
where
    F: Future<Output = ()> + Send + 'static,
{
    let app = app.clone();
    spawn(async move { work(ready(&app).await).await });
}

// ---------- start ----------

/// The app was just started and is the only copy. `show`: with its window.
pub async fn start(
    app: AppHandle,
    shared: Arc<Shared>,
    paths: Paths,
    show: bool,
) -> Result<(), String> {
    let first_look = spawn_blocking(hw::detect);
    if show {
        window::show(&app); // it fills once the rest is there
    }
    let job = Job::new().map_err(|e| e.to_string())?;

    // Before anything can save a layout. It logs its errors, and the app works
    // without it.
    {
        let shared = shared.clone();
        let _ = blocking(move || migrate::import_electron(&shared)).await;
    }
    let tray = {
        let (app, shared) = (app.clone(), shared.clone());
        blocking(move || {
            let auto_start = lock(&shared.settings).auto_start();
            let shown = Shown {
                update: None,
                auto_start,
            };
            Tray::create(&app, shown)
                .inspect_err(|e| shared.store.log(&format!("no tray icon: {e}")))
                .ok()
        })
        .await?
    };
    let hardware: Arc<Mutex<Hardware>> = Arc::default();
    let late = look_first(&shared, &hardware, first_look).await;
    let found = *lock(&hardware);

    let python = Arc::new(Python::new(CANDIDATES, {
        let job = job.clone();
        move |candidate, imports| python::has_packages(candidate, imports, &job)
    }));
    let start_driver = |label| {
        let (paths, python, job) = (paths.clone(), python.clone(), job.clone());
        Driver::new(
            Box::new(move || python::driver(label, &paths, &python)),
            Box::new(move |child| job.add(child)),
        )
    };
    let special = SpecialDevices::new(
        shared.clone(),
        start_driver(driver::KRAKEN),
        start_driver(driver::KEYBOARD),
    );
    let sensors = Sensors::default();
    let lcd = {
        let sensors = sensors.clone();
        Lcd::new(
            shared.clone(),
            special.kraken(),
            Box::new(move || sensors.temperatures()),
            Box::new(sensors::clock),
            blocking(font).await?,
        )
    };
    let backend = Arc::new(OpenRgb::new(
        shared.clone(),
        paths.clone(),
        job.clone(),
        {
            let hardware = hardware.clone();
            Box::new(move || lock(&hardware).kraken == Some(true))
        },
        backend::ADDRESS.into(),
    ));
    let engine = Engine::new(
        shared.clone(),
        backend.clone(),
        special.clone(),
        backend::ADDRESS.into(),
    );
    special.set_present(found.kraken, found.monsgeek);
    special.on_list_change({
        let engine = engine.clone();
        Box::new(move || engine.request_refresh())
    });
    events::forward(app.clone(), &shared);
    engine.start();

    let wallpapers = {
        let app = app.clone();
        let this_pc = ThisPc {
            shared: shared.clone(),
            paths: paths.clone(),
            job: job.clone(),
            #[cfg(not(feature = "smoke-test"))]
            monitors: monitors::list,
            #[cfg(feature = "smoke-test")]
            monitors: crate::smoke::monitors,
            let_page_show: Box::new(move |file| let_page_show(&app, file)),
        };
        Wallpapers::on(shared.clone(), Arc::new(this_pc))
    };
    let workshop = {
        let steam = Arc::new(Steam::new()?);
        let open = Box::new(open_steam);
        let start = steam::starter(paths.clone(), job.clone());
        Workshop::on(shared.clone(), wallpapers.clone(), steam, open, start)
    };
    let log = {
        let shared = shared.clone();
        Arc::new(move |line: String| shared.store.log(&line))
    };
    let studio = Arc::new(Studio {
        updater: Arc::new(updater(&app, &shared).await?),
        hotkeys: Hotkeys::new(app.clone(), log),
        mouse: start_driver(driver::MOUSE),
        timers: Mutex::default(),
        task: Mutex::default(),
        dpi: AsyncMutex::default(),
        app: app.clone(),
        shared,
        engine,
        special,
        lcd,
        sensors,
        wallpapers,
        workshop,
        hardware,
        backend,
        tray,
        paths,
        job,
    });
    if let Some(file) = studio.lcd.status()["media"]["path"].as_str() {
        studio.let_page_show(Path::new(file));
    }
    studio.start_timers(late);
    app.state::<Progress>().ready.send_replace(Some(studio));
    Ok(())
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    spawn_blocking(work).await.map_err(|e| e.to_string())
}

type Look = JoinHandle<Result<Hardware, String>>;

/// Takes in the first look at the hardware, or gives it back if it takes too
/// long.
async fn look_first(
    shared: &Arc<Shared>,
    hardware: &Mutex<Hardware>,
    mut look: Look,
) -> Option<Look> {
    let trouble = match timeout(FIRST_LOOK, &mut look).await {
        Ok(Ok(Ok(found))) => {
            *lock(hardware) = found;
            return None;
        }
        Ok(Ok(Err(e))) => e,
        Ok(Err(e)) => e.to_string(),
        Err(_) => {
            log_soon(shared, "hardware check is slow, not waiting for it".into());
            return Some(look);
        }
    };
    log_soon(shared, format!("hardware check failed: {trouble}"));
    None
}

/// The overlay's font.
fn font() -> Option<FontVec> {
    let file = paths::windows().join("Fonts").join("segoeuib.ttf");
    FontVec::try_from_vec(std::fs::read(file).ok()?).ok()
}

async fn updater(app: &AppHandle, shared: &Arc<Shared>) -> Result<Updater, String> {
    let log = {
        let shared = shared.clone();
        Box::new(move |line: &str| log_soon(&shared, line.into()))
    };
    let on_status = {
        let (app, shared) = (app.clone(), shared.clone());
        Box::new(move |status: &Value| {
            shared.emit("update-status", status.clone());
            when_ready(&app, |studio| async move { studio.refresh_tray().await });
        })
    };
    let version = app.package_info().version.to_string();
    #[cfg(feature = "smoke-test")]
    let version = crate::smoke::version().unwrap_or(version);
    let config = UpdaterConfig {
        owner: OWNER.into(),
        repo: REPO.into(),
        version,
        dir: shared.store.dir.join("updates"),
        log,
        on_status,
    };
    let github = Arc::new(GitHub::new()?);
    blocking(move || Updater::new(config, github)).await
}

fn let_page_show(app: &AppHandle, file: &Path) {
    let _ = app.asset_protocol_scope().allow_file(file);
}

/// The log is a file, so not on this thread.
fn log_soon(shared: &Arc<Shared>, line: String) {
    let shared = shared.clone();
    spawn_blocking(move || shared.store.log(&line));
}

impl Studio {
    pub fn log(&self, line: String) {
        log_soon(&self.shared, line);
    }

    fn setting(&self, key: &str) -> Option<Value> {
        lock(&self.shared.settings).get().get(key).cloned()
    }

    fn start_timers(self: &Arc<Self>, late: Option<Look>) {
        if self.hardware().kraken == Some(true) {
            self.lcd.start();
        }
        self.keep(|studio| async move { studio.run_sensors().await });
        self.keep(|studio| async move { studio.wallpapers.begin().await });
        self.keep(|studio| async move { studio.sync_task().await });
        self.keep(|studio| async move { studio.register_hotkeys().await });
        self.keep(|studio| async move { studio.watch_hardware(late).await });
        self.keep(|studio| async move {
            sleep(DPI_AFTER_START).await;
            studio.apply_stored_dpi().await;
        });
        self.keep(|studio| async move {
            sleep(FIRST_UPDATE_CHECK).await;
            loop {
                if studio.setting("autoUpdateCheck") != Some(json!(false)) {
                    studio.updater.check(false).await;
                }
                sleep(UPDATE_CHECK_EVERY).await;
            }
        });
        // GPUs go back to their own lighting after sleep or unlock, and a mouse
        // forgets its live DPI. Monitors can be others after sleep.
        let studio = self.clone();
        power::watch(move |event| {
            if event != power::Event::Unlocked {
                studio.keep(|studio| async move { studio.wallpapers.monitors_changed().await });
            }
            if event == power::Event::MonitorsChanged {
                return;
            }
            studio.keep(|studio| async move { studio.engine.after_resume().await });
            if event == power::Event::Resumed {
                studio.keep(|studio| async move {
                    sleep(DPI_AFTER_RESUME).await;
                    studio.apply_stored_dpi().await;
                });
            }
        });
    }

    /// Runs something in the background until it is done or the app ends.
    fn keep<F>(self: &Arc<Self>, work: impl FnOnce(Arc<Studio>) -> F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let task = spawn(work(self.clone()));
        let mut timers = lock(&self.timers);
        timers.retain(|task| !task.inner().is_finished());
        timers.push(task);
    }

    async fn run_sensors(&self) {
        let paths = self.paths.clone();
        let Ok(Some(script)) = blocking(move || paths.bundled("bin/sensors.ps1")).await else {
            return;
        };
        let powershell = paths::powershell();
        if let Err(e) = self.sensors.follow(powershell, &script, &self.job).await {
            self.log(format!("temperature helper stopped: {e}"));
        }
    }

    // ---------- hardware ----------

    pub fn hardware(&self) -> Hardware {
        *lock(&self.hardware)
    }

    /// Special hardware (Kraken, MonsGeek HE) only gets its driver on PCs that
    /// actually have it.
    async fn watch_hardware(&self, late: Option<Look>) {
        if let Some(look) = late {
            self.take_in(look.await.map_err(|e| e.to_string()));
        }
        loop {
            sleep(LOOK_EVERY).await;
            self.take_in(blocking(hw::detect).await);
        }
    }

    fn take_in(&self, looked: Result<Result<Hardware, String>, String>) {
        let before = self.hardware();
        // A look that failed says nothing about the hardware.
        let now = looked
            .and_then(|found| found)
            .inspect_err(|e| self.log(format!("hardware check failed: {e}")))
            .unwrap_or(before);
        *lock(&self.hardware) = now;
        // Also without a change: a driver that has stopped starts again.
        self.special.set_present(now.kraken, now.monsgeek);
        if (before.kraken, before.monsgeek) != (now.kraken, now.monsgeek) {
            self.shared.emit("hw-changed", now.to_json());
            self.engine.request_refresh();
        }
        if now.kraken == Some(true) {
            self.lcd.start(); // only the first time does anything
        }
    }

    // ---------- the mouse ----------

    /// Sets the DPI and remembers it, to set it again after start and wake-up.
    pub async fn set_live_dpi(&self, id: Value, dpi: Value) -> Result<Value, String> {
        let _dpi = self.dpi.lock().await;
        let done = self.send_dpi(&id, &dpi).await?;
        let mut all = match self.setting("mouseDpi") {
            Some(Value::Object(all)) => all,
            _ => Map::new(),
        };
        let id = id.as_str().map_or_else(|| id.to_string(), str::to_string);
        all.insert(id, dpi);
        let partial = Map::from_iter([("mouseDpi".to_string(), Value::Object(all))]);
        let shared = self.shared.clone();
        blocking(move || shared.update_settings(&partial)).await?;
        Ok(done)
    }

    async fn send_dpi(&self, id: &Value, dpi: &Value) -> Result<Value, String> {
        let msg = json!({"cmd": "liveDpi", "id": id, "dpi": dpi});
        self.mouse.request(msg, MOUSE_LIMIT).await
    }

    /// Live DPI is not stored in the mouse (its onboard profile is read-only),
    /// so it resets whenever the mouse sleeps or powers off. Tries a few times
    /// because a wireless mouse can take a moment to answer.
    async fn apply_stored_dpi(&self) {
        let Some(Value::Object(saved)) = self.setting("mouseDpi") else {
            return;
        };
        for id in saved.keys() {
            for _ in 0..4 {
                {
                    let _dpi = self.dpi.lock().await;
                    // The user may have changed it since.
                    let now = self.setting("mouseDpi").unwrap_or_default();
                    if self.send_dpi(&json!(id), &now[id]).await.is_ok() {
                        break;
                    }
                }
                sleep(Duration::from_secs(3)).await;
            }
        }
    }

    // ---------- settings that need an action, not just a stored value ----------

    /// Saves, and does what the change asks for. Works with files: not on an
    /// async worker.
    pub fn set_settings(self: &Arc<Self>, partial: &Value) -> Value {
        let partial = &without_wallpapers(partial); // they have their own commands
        let before = self.engine.settings();
        let reply = self.engine.set_settings(partial);
        let changed = |key: &str| partial.get(key).is_some_and(|now| *now != before[key]);
        if changed("autoStart") {
            self.auto_start_changed();
        }
        if partial.get("periphActions").is_some() {
            self.keep(|studio| async move { studio.register_hotkeys().await });
        }
        if partial["autoUpdateCheck"] == true && before["autoUpdateCheck"] == false {
            self.keep(|studio| async move {
                studio.updater.check(false).await;
            });
        }
        reply
    }

    pub async fn toggle_auto_start(self: Arc<Self>) {
        let _ = blocking(move || {
            let on = !lock(&self.shared.settings).auto_start();
            self.engine.set_settings(&json!({ "autoStart": on }));
            self.auto_start_changed();
        })
        .await;
    }

    fn auto_start_changed(self: &Arc<Self>) {
        self.keep(|studio| async move { studio.refresh_tray().await });
        self.keep(|studio| async move { studio.sync_task().await });
    }

    async fn refresh_tray(self: Arc<Self>) {
        let _ = blocking(move || {
            let Some(tray) = &self.tray else { return };
            tray.refresh(|| Shown {
                update: self.updater.latest().map(|release| release.version),
                auto_start: lock(&self.shared.settings).auto_start(),
            });
        })
        .await;
    }

    /// Keeps the "RGB Studio" scheduled task pointed at this exe (prompt-free
    /// launches) and its logon trigger matching "Start with Windows".
    async fn sync_task(self: Arc<Self>) {
        let _ = blocking(move || {
            let _turn = lock(&self.task);
            let done = if self.paths.packaged() {
                let on = lock(&self.shared.settings).auto_start();
                launcher::sync_task(&self.paths.exe, on, &self.job)
            } else {
                Ok("skipped (dev)".into())
            };
            let how = done.unwrap_or_else(|e| format!("FAILED {e}"));
            self.shared.store.log(&format!("logon task: {how}"));
        })
        .await;
    }

    async fn register_hotkeys(self: Arc<Self>) {
        let _ = blocking(move || {
            self.hotkeys
                .register(|| actions::with_hotkeys(lock(&self.shared.settings).get()));
        })
        .await;
    }

    /// Only actions the user saved can run - the page passes an id, never a
    /// path.
    pub fn run_action(&self, asked: &Value) -> bool {
        let action = actions::by_id(lock(&self.shared.settings).get(), asked);
        let Some(action) = action else { return false };
        self.hotkeys.open(&action);
        true
    }

    /// The page may load this one file from the disk.
    pub fn let_page_show(&self, file: &Path) {
        let_page_show(&self.app, file);
    }

    // ---------- updates ----------

    /// Downloads the update and hands over to its installer.
    pub async fn install_update(&self) {
        let Ok(installer) = self.updater.download().await else {
            return; // the status says why
        };
        #[cfg(feature = "smoke-test")]
        let installer = crate::smoke::installer(installer);
        let started = blocking(move || installer::run(&installer)).await;
        match started.and_then(|started| started) {
            Ok(held) => {
                std::mem::forget(held); // stays locked until our process ends
                quit(&self.app);
            }
            Err(e) => self.updater.install_failed(&e),
        }
    }

    // ---------- end ----------

    /// Ends everything, the lighting first: that saves what isn't saved yet.
    /// Needs nothing from the UI thread, which may be waiting for this.
    async fn close(self: Arc<Self>) {
        self.hotkeys.stop();
        for timer in lock(&self.timers).drain(..) {
            timer.abort();
        }
        // Alongside the rest, as this can take a while. No player starts any more.
        let wallpapers = self.wallpapers.clone();
        let wallpapers = spawn(async move { wallpapers.stop().await });
        // Each in its own task: if one fails, the next ones still get their turn.
        let studio = self.clone();
        let _ = spawn(async move { studio.engine.shutdown().await }).await;
        let studio = self.clone();
        let _ = spawn(async move { studio.special.shutdown().await }).await;
        let studio = self.clone();
        let _ =
            spawn(async move { studio.mouse.shutdown(vec![json!({"cmd": "quit"})]).await }).await;
        let _ = wallpapers.await;
        let _ = spawn(async move { self.backend.stop().await }).await;
    }
}

/// Closes everything, once; later calls wait for the same end.
async fn close(app: AppHandle) {
    let progress = app.state::<Progress>();
    let mut closing = progress.closing.subscribe();
    let first = progress.closing.send_if_modified(|closing| {
        let first = *closing == Closing::No;
        if first {
            *closing = Closing::Now;
        }
        first
    });
    if first {
        let studio = progress.ready.borrow().clone();
        let app = app.clone();
        spawn(async move {
            if let Some(studio) = studio {
                let _ = spawn(studio.close()).await;
            }
            let closing = &app.state::<Progress>().closing;
            closing.send_replace(Closing::Done);
        });
    }
    let _ = closing.wait_for(|closing| *closing == Closing::Done).await;
}

/// Quits the app. Returns at once.
pub fn quit(app: &AppHandle) {
    std::thread::spawn(|| {
        std::thread::sleep(QUIT_WITHIN);
        end_process();
    });
    let app = app.clone();
    spawn(async move {
        close(app.clone()).await;
        let studio = app.state::<Progress>().ready.borrow().clone();
        let icon = spawn_blocking(move || {
            if let Some(tray) = studio.as_ref().and_then(|studio| studio.tray.as_ref()) {
                tray.remove();
            }
        });
        let _ = timeout(Duration::from_millis(500), icon).await;
        end_process();
    });
}

/// Called on the UI thread, and the process ends when this returns.
pub fn close_before_session_ends(app: &AppHandle) {
    let closed = close(app.clone());
    let _ = tauri::async_runtime::block_on(async { timeout(SESSION_END_WITHIN, closed).await });
}

/// Ends without waiting for anything that still runs. The helpers go with it.
pub fn end_process() -> ! {
    // SAFETY: it is our own process, and everything is saved.
    unsafe {
        let _ = TerminateProcess(GetCurrentProcess(), 0);
    }
    std::process::exit(0)
}

/// The app can't run at all. Blocks until the user has read it.
pub fn give_up(data: &Path, error: &str) {
    let dir = PathBuf::from(data);
    Store { dir }.log(&format!("could not start: {error}"));
    tell_user(&format!("RGB Studio could not start: {error}"));
}

pub fn tell_user(text: &str) {
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("RGB Studio")
        .set_description(text)
        .show();
}
