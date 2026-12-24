//! Puts the wallpapers together for the page and the rest of the app: what
//! there is, what is picked, and the players that show it.

use crate::workshop::filters;
use rgb_core::settings::Shared;
use rgb_core::wallpapers::choice::Choice;
use rgb_core::wallpapers::library::{self, look_at, same_item, Kind, Library, Wallpaper};
use rgb_core::wallpapers::look::{self, Adjustable, Look};
#[cfg(any(windows, test))]
use rgb_core::wallpapers::players::Place;
use rgb_core::wallpapers::players::{Host, Monitor, Players};
use rgb_core::wallpapers::workshop::{self, Finished};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::Mutex as AsyncMutex;
use tokio::time::{sleep, timeout};

/// The files a user can add, as a file dialog wants them.
pub const FILE_KINDS: [(&str, &[&str]); 4] = [
    ("Videos", &["mp4", "mkv", "webm", "mov", "avi", "gif"]),
    ("Pictures", &["png", "jpg", "jpeg", "webp", "bmp"]),
    ("Web pages", &["html", "htm"]),
    ("Live2D models", &["model3.json"]),
];

/// A dragged slider changes a setting dozens of times, and each change may
/// restart the players.
const SETTINGS_QUIET: Duration = Duration::from_millis(400);
/// Windows tells several times about one changed monitor.
const MONITORS_QUIET: Duration = Duration::from_secs(2);
/// What still runs then ends with our process.
const STOP_WITHIN: Duration = Duration::from_secs(5);
/// No more than this of a player's log is read, from its end.
const LOG_END: u64 = 64 << 10;
const MAX_REASON: usize = 300;

const UNKNOWN: &str = "This wallpaper isn't in the list any more. Try Rescan.";
const NOT_OWN: &str = "This one isn't among the files you added.";
const NOT_THERE: &str = "This monitor isn't connected any more.";
const NO_MONITOR: &str = "No monitor is connected.";

/// What all this needs of Windows and of the rest of the app. These calls may
/// take a moment.
pub trait Pc: Host {
    /// Where Steam may be, the likeliest first.
    fn steam(&self) -> Vec<PathBuf>;
    /// Whether the player's program is there.
    fn installed(&self) -> bool;
    /// Whether Wallpaper Engine itself runs.
    fn engine_running(&self) -> bool;
    /// The page may load this one file.
    fn let_page_show(&self, file: &Path);
}

/// A handle; clones share the same.
#[derive(Clone)]
pub struct Wallpapers(Arc<Inner>);

struct Inner {
    shared: Arc<Shared>,
    pc: Arc<dyn Pc>,
    players: Players,
    library: Mutex<Option<Kept>>,
    videos: Mutex<library::Videos>,
    /// Held while the library is read.
    scanning: AsyncMutex<()>,
    /// As they were last listed. Held while they are, so that the later one of two
    /// lists is the one that is kept. The page gets them after that, so it has to
    /// tell by itself what is older: an answer or an event.
    monitors: Mutex<Vec<Monitor>>,
    settings_quiet: Quiet,
    monitors_quiet: Quiet,
}

struct Kept {
    library: Arc<Library>,
    /// When reading it began.
    since: Instant,
}

/// Tells the last of many calls from the others.
#[derive(Default)]
struct Quiet(AtomicU64);

impl Quiet {
    /// Counts a call, and gives its number.
    fn call(&self) -> u64 {
        self.0.fetch_add(1, Relaxed) + 1
    }

    /// Waits, and tells whether this call is still the last one then.
    async fn lasts(&self, turn: u64, time: Duration) -> bool {
        sleep(time).await;
        self.0.load(Relaxed) == turn
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    let done = tokio::task::spawn_blocking(work).await;
    done.map_err(|e| e.to_string())
}

/// The page's way to say how it went.
pub(crate) fn answered(done: Result<(), String>) -> Value {
    match done {
        Ok(()) => json!({"ok": true}),
        Err(e) => json!({"ok": false, "error": e}),
    }
}

/// The same with more to say.
fn answered_with(done: Result<Value, String>) -> Value {
    match done {
        Ok(mut answer) => {
            answer["ok"] = json!(true);
            answer
        }
        Err(e) => answered(Err(e)),
    }
}

impl Wallpapers {
    pub fn on(shared: Arc<Shared>, pc: Arc<dyn Pc>) -> Wallpapers {
        Wallpapers(Arc::new(Inner {
            players: Players::new(shared.clone(), pc.clone()),
            shared,
            pc,
            library: Mutex::default(),
            videos: Mutex::default(),
            scanning: AsyncMutex::default(),
            monitors: Mutex::default(),
            settings_quiet: Quiet::default(),
            monitors_quiet: Quiet::default(),
        }))
    }

    /// Once, when the app starts: shows what was shown the last time.
    pub async fn begin(&self) {
        let all = self.clone();
        let _ = blocking(move || all.list_monitors()).await;
        self.0.players.begin().await;
    }

    /// Ends all players for good. None starts after this was called.
    pub async fn stop(&self) {
        if timeout(STOP_WITHIN, self.0.players.stop()).await.is_err() {
            let shared = self.0.shared.clone();
            let _ = blocking(move || shared.store.log("a wallpaper player didn't end")).await;
        }
    }

    // ---------- what the page asks ----------

    /// Everything about them, with the library as it was last read.
    pub async fn get(&self) -> Value {
        self.overview(false).await
    }

    /// The same, but reads the library anew.
    pub async fn scan(&self) -> Value {
        self.overview(true).await
    }

    async fn overview(&self, anew: bool) -> Value {
        let all = self.clone();
        let seen = match self.library(anew).await {
            Ok(library) => blocking(move || all.describe(&library)).await,
            Err(e) => Err(e),
        };
        // Browse can be filtered without a library too.
        seen.unwrap_or_else(|e| {
            let mut answer = answered(Err(e));
            answer["filters"] = filters();
            answer
        })
    }

    fn describe(&self, library: &Library) -> Value {
        let Inner { pc, players, .. } = &*self.0;
        let kept = lock(&self.0.library).as_ref().map(|kept| kept.since);
        json!({
            "ok": true,
            "age": kept.map_or(0, |since| since.elapsed().as_secs()), // of the library
            "engine": library.engine.is_some(),
            "engineRunning": pc.engine_running(),
            "installed": pc.installed(),
            "items": library.items.iter().map(for_page).collect::<Vec<_>>(),
            "monitors": monitors_for_page(&self.list_monitors().0),
            "choice": Choice::saved(&self.0.shared).for_page(),
            "status": players.status(),
            "filters": filters(),
        })
    }

    /// Changes how they are played. The players follow a moment later, once
    /// there are no more changes.
    pub async fn set(&self, partial: &Value) -> Value {
        let (shared, partial) = (self.0.shared.clone(), partial.clone());
        let changed = self.follow_later(move || change_settings(&shared, &partial));
        answered(changed.await)
    }

    /// Changes what the players show, and has them follow a moment later, once
    /// there are no more changes.
    async fn follow_later<T: Send + 'static>(
        &self,
        change: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        // Counted now already: saving it may take longer than the quiet, and the
        // players mustn't follow the change before meanwhile.
        self.0.settings_quiet.call();
        let changed = blocking(change).await;
        // Also if this one has failed: the one before is to be followed all the same.
        let (all, turn) = (self.clone(), self.0.settings_quiet.call());
        tokio::spawn(async move {
            if all.0.settings_quiet.lasts(turn, SETTINGS_QUIET).await {
                all.0.players.apply().await;
            }
        });
        changed.and_then(|changed| changed)
    }

    /// What can be changed of a wallpaper of the library, and how it is now:
    /// `{own, fileSettings, picture, can}`.
    pub async fn look(&self, path: String) -> Value {
        let all = self.clone();
        let seen = match self.library(false).await {
            Ok(library) => blocking(move || {
                let (path, can) = all.adjustable(&library, &path)?;
                let look = Choice::saved(&all.0.shared).look(&path);
                Ok(can.for_page(&look))
            }),
            Err(e) => return answered(Err(e)),
        };
        answered_with(seen.await.and_then(|seen| seen))
    }

    /// Changes some of that: `{own: {key: value}, picture: {field: value}}`. All of
    /// it, or nothing if one value is no good. The answer is that of `look`.
    pub async fn set_look(&self, path: String, change: Value) -> Value {
        self.change_look(path, move |can, look| can.change(look, &change))
            .await
    }

    /// Back to the start: its `own` settings or its `picture`. The answer is that
    /// of `look`.
    pub async fn reset_look(&self, path: String, what: String) -> Value {
        self.change_look(path, move |_, look| {
            let done = look.reset(&what).then_some(());
            done.ok_or_else(|| format!("{what} can't be reset."))
        })
        .await
    }

    async fn change_look(
        &self,
        path: String,
        change: impl Fn(&Adjustable, &mut Look) -> Result<(), String> + Send + 'static,
    ) -> Value {
        let library = match self.library(false).await {
            Ok(library) => library,
            Err(e) => return answered(Err(e)),
        };
        let all = self.clone();
        let changed = self.follow_later(move || {
            let (path, can) = all.adjustable(&library, &path)?;
            let shared = &all.0.shared;
            let mut look = Choice::saved(shared).look(&path);
            change(&can, &mut look)?;
            Choice::change(shared, |choice| {
                choice.change_look(&path, |now| {
                    let _ = change(&can, now); // it has just worked
                    look.clone_from(now);
                });
            })?;
            Ok(can.for_page(&look))
        });
        answered_with(changed.await)
    }

    /// Goes by the library's own path, as `show` does, and gives that too.
    fn adjustable(&self, library: &Library, path: &str) -> Result<(PathBuf, Adjustable), String> {
        let item = library.find(Path::new(path)).ok_or(UNKNOWN)?;
        let item = look_at(&item.path, self.0.pc.engine().as_deref());
        match item.trouble {
            Some(trouble) => Err(trouble),
            None => Ok((item.path.clone(), look::read(&item))),
        }
    }

    /// Shows a wallpaper of the library on a monitor, by its lasting id, or on
    /// all there are. Without a path nothing is shown there any more.
    pub async fn pick(&self, monitor: Option<String>, path: Option<String>) -> Value {
        let picked = match path {
            Some(path) => self.show(monitor, path.into()).await,
            None => self.clear(monitor).await,
        };
        answered(picked)
    }

    async fn show(&self, monitor: Option<String>, path: PathBuf) -> Result<(), String> {
        let library = self.library(false).await?;
        let all = self.clone();
        let picked = blocking(move || {
            let monitors = all.monitors_there(monitor)?;
            if monitors.is_empty() {
                return Err(NO_MONITOR.into());
            }
            // From here on with the library's own path. Whatever the page named
            // is never looked at.
            let item = library.find(&path).ok_or(UNKNOWN)?;
            let item = look_at(&item.path, all.0.pc.engine().as_deref());
            if let Some(trouble) = item.trouble {
                return Err(trouble);
            }
            Choice::change(&all.0.shared, |choice| {
                let picks = monitors.iter().map(|id| (id.clone(), item.path.clone()));
                choice.monitors.extend(picks);
            })?;
            Ok(monitors)
        });
        for monitor in picked.await?? {
            self.0.players.retry(&monitor).await;
        }
        Ok(())
    }

    async fn clear(&self, monitor: Option<String>) -> Result<(), String> {
        let all = self.clone();
        let cleared = blocking(move || {
            let everywhere = monitor.is_none();
            let monitors = all.monitors_there(monitor)?;
            Choice::change(&all.0.shared, |choice| {
                choice
                    .monitors
                    .retain(|id, _| !everywhere && !monitors.contains(id));
            })
        });
        cleared.await??;
        self.0.players.apply().await;
        Ok(())
    }

    /// The ids of the monitors that are meant. An error if it isn't there.
    fn monitors_there(&self, monitor: Option<String>) -> Result<Vec<String>, String> {
        let there = self.0.pc.monitors().into_iter().map(|m| m.id);
        match monitor {
            None => Ok(there.collect()),
            Some(id) if there.into_iter().any(|m| m == id) => Ok(vec![id]),
            Some(_) => Err(NOT_THERE.into()),
        }
    }

    /// Adds files that the user has chosen in a dialog. All or none.
    pub async fn add(&self, files: Vec<PathBuf>) -> Value {
        if files.is_empty() {
            return answered(Ok(()));
        }
        let shared = self.0.shared.clone();
        let added = blocking(move || {
            for file in &files {
                let item = look_at(file, None);
                if let Some(trouble) = item.trouble {
                    let name = file.file_name().unwrap_or_default().to_string_lossy();
                    return Err(format!("{name}: {trouble}"));
                }
            }
            Choice::change(&shared, |choice| {
                for file in files {
                    if !choice.own.iter().any(|own| same_item(own, &file)) {
                        choice.own.push(file);
                    }
                }
            })
        });
        let added = added.await.and_then(|added| added);
        self.read_again_after(added).await
    }

    /// Takes one of the user's own files out of the list, and off the monitors.
    /// The file itself stays.
    pub async fn remove(&self, path: String) -> Value {
        let (shared, path) = (self.0.shared.clone(), PathBuf::from(path));
        let removed = blocking(move || {
            let own = Choice::saved(&shared).own;
            if !own.iter().any(|own| same_item(own, &path)) {
                return Err(NOT_OWN.into());
            }
            Choice::change(&shared, |choice| {
                choice.own.retain(|own| !same_item(own, &path));
                choice.forget_look(&path);
                choice
                    .monitors
                    .retain(|_, picked| !same_item(picked, &path));
            })
        });
        let removed = removed.await.and_then(|removed| removed);
        if removed.is_ok() {
            self.0.players.apply().await;
        }
        self.read_again_after(removed).await
    }

    async fn read_again_after(&self, change: Result<(), String>) -> Value {
        answered(match change {
            Ok(()) => self.read_again().await,
            Err(e) => Err(e),
        })
    }

    // ---------- the library ----------

    /// The kept one if there is one, unless it is to be read `anew`. Those who
    /// ask at the same time share one that was begun after they asked.
    async fn library(&self, anew: bool) -> Result<Arc<Library>, String> {
        let asked = Instant::now();
        let kept = || {
            let kept = lock(&self.0.library);
            let kept = kept.as_ref().filter(|kept| !anew || kept.since >= asked);
            kept.map(|kept| kept.library.clone())
        };
        if let Some(library) = kept() {
            return Ok(library);
        }
        let _one_at_a_time = self.0.scanning.lock().await;
        if let Some(library) = kept() {
            return Ok(library);
        }
        let all = self.clone();
        blocking(move || {
            let since = Instant::now();
            let Inner { shared, pc, .. } = &*all.0;
            let own = Choice::saved(shared).own;
            let library = library::scan(&pc.steam(), &own, &mut lock(&all.0.videos));
            for item in &library.items {
                if let Some(preview) = &item.preview {
                    pc.let_page_show(preview);
                }
            }
            let library = Arc::new(library);
            *lock(&all.0.library) = Some(Kept {
                library: library.clone(),
                since,
            });
            library
        })
        .await
    }

    // ---------- items of the Workshop ----------

    /// Those of these items that are there, by their numbers: with the path that
    /// the page knows it by, or with why it can't be played. Goes by the library as
    /// it was last read, but an item that Steam is still changing isn't among them.
    pub async fn there(&self, ids: Vec<String>) -> HashMap<String, Result<String, CantPlay>> {
        let Ok(library) = self.library(false).await else {
            return HashMap::new();
        };
        let found = blocking(move || {
            let mut finished = Finished::default();
            let items = library.items.iter().filter(|item| item.workshop);
            // What was wrong with one before Steam has finished it says nothing.
            let items = items.filter(|item| item.finished || item.trouble.is_none());
            let items = items.filter_map(|item| {
                let id = item.path.file_name()?.to_str()?;
                let wanted = ids.iter().any(|wanted| wanted == id);
                let plays = match &item.trouble {
                    None => Ok(text_of(&item.path)),
                    Some(trouble) => Err(CantPlay {
                        why: trouble.clone(),
                        needs: item.needs.clone(),
                    }),
                };
                (wanted && finished.has(&item.path)).then(|| (id.to_string(), plays))
            });
            items.collect()
        });
        found.await.unwrap_or_default()
    }

    /// Those of these items that Steam has downloaded completely.
    pub async fn downloaded(&self, ids: Vec<String>) -> Vec<String> {
        let all = self.clone();
        let there = blocking(move || {
            let steam = all.0.pc.steam();
            let there = |id: &String| workshop::downloaded(&steam, id).is_some();
            ids.into_iter().filter(there).collect()
        });
        there.await.unwrap_or_default()
    }

    /// Wallpaper Engine's own folder, if it is installed.
    pub async fn engine_folder(&self) -> Option<PathBuf> {
        let all = self.clone();
        let assets = blocking(move || all.0.pc.engine()).await.ok().flatten();
        assets?.parent().map(Path::to_path_buf)
    }

    /// Takes this item off all monitors, also as what another one is based on. It
    /// isn't shown any more when this returns, unless its player doesn't end. Whether
    /// it was on one.
    pub async fn stop_showing(&self, id: &str) -> Result<bool, String> {
        let (all, item) = (self.clone(), workshop::place_of(id));
        let stopped = blocking(move || {
            let Inner { shared, pc, .. } = &*all.0;
            let engine = pc.engine();
            let of_item = |path: &Path| {
                let play = look_at(path, engine.as_deref()).play;
                let play = play.iter().flat_map(|play| play.ancestors());
                same_item(path, &item) || play.into_iter().any(|part| same_item(part, &item))
            };
            let picks = Choice::saved(shared).monitors.into_values();
            let paths: Vec<_> = picks.filter(|path| of_item(path)).collect();
            if !paths.is_empty() {
                Choice::change(shared, |choice| {
                    choice.monitors.retain(|_, picked| !paths.contains(picked));
                })?;
            }
            Ok::<_, String>(paths)
        });
        let paths: Vec<_> = stopped.await??.iter().map(|path| text_of(path)).collect();
        if paths.is_empty() {
            return Ok(false);
        }
        self.0.players.apply().await;
        let is_shown = || {
            let status = self.0.players.status();
            let mut all = status["monitors"].as_object().into_iter().flatten();
            all.any(|(_, now)| paths.iter().any(|path| now["path"] == **path))
        };
        let ended = async {
            while is_shown() {
                sleep(Duration::from_millis(50)).await;
            }
        };
        let _ = timeout(STOP_WITHIN, ended).await;
        Ok(true)
    }

    /// Reads the library anew, for the page to ask for it.
    pub async fn read_again(&self) -> Result<(), String> {
        self.library(true).await.map(drop)
    }

    // ---------- the monitors ----------

    /// Call it when Windows tells that something about the monitors has changed,
    /// and after waking up. Returns once the players know.
    pub async fn monitors_changed(&self) {
        let turn = self.0.monitors_quiet.call();
        if !self.0.monitors_quiet.lasts(turn, MONITORS_QUIET).await {
            return; // a later call does it
        }
        let all = self.clone();
        let _ = blocking(move || {
            let (monitors, changed) = all.list_monitors();
            if changed {
                let monitors = monitors_for_page(&monitors);
                all.0.shared.emit("wallpapers-monitors", monitors);
            }
        })
        .await;
        self.0.players.monitors_changed().await;
    }

    /// Also whether they are others than the last time.
    fn list_monitors(&self) -> (Vec<Monitor>, bool) {
        let mut known = lock(&self.0.monitors);
        let now = self.0.pc.monitors();
        let changed = monitors_for_page(&now) != monitors_for_page(&known);
        known.clone_from(&now);
        (now, changed)
    }
}

fn monitors_for_page(monitors: &[Monitor]) -> Value {
    let one = |m: &Monitor| json!({"id": m.id, "name": m.name, "primary": m.primary});
    monitors.iter().map(one).collect()
}

pub(crate) fn kind_for_page(kind: Kind) -> &'static str {
    match kind {
        Kind::Scene => "scene",
        Kind::Video => "video",
        Kind::Web => "web",
        Kind::Live2d => "live2d",
        Kind::Image => "image",
        Kind::Application => "application",
        Kind::Unknown => "unknown",
    }
}

fn text_of(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Why an item can't be played, and the number of the one that it needs for that.
pub struct CantPlay {
    pub why: String,
    pub needs: Option<String>,
}

fn for_page(item: &Wallpaper) -> Value {
    json!({
        "path": text_of(&item.path),
        "title": item.title,
        "kind": kind_for_page(item.kind),
        "preview": item.preview.as_deref().map(text_of),
        "workshop": item.workshop,
        "finished": item.finished,
        "tags": item.tags,
        "rating": item.rating,
        "customizable": item.customizable,
        "added": item.added,
        "updated": item.updated,
        "size": item.size,
        "trouble": item.trouble,
        "needs": item.needs,
    })
}

/// All of it, or nothing if one value is no good.
fn change_settings(shared: &Shared, partial: &Value) -> Result<(), String> {
    let partial = partial.as_object().ok_or("These aren't settings.")?;
    let mut trial = Choice::saved(shared);
    for (key, value) in partial {
        if !change_setting(&mut trial, key, value) {
            return Err(format!("{key} can't be {value}."));
        }
    }
    Choice::change(shared, |choice| {
        for (key, value) in partial {
            change_setting(choice, key, value);
        }
    })
}

/// False if there is no such setting, or if it can't have this value.
fn change_setting(choice: &mut Choice, key: &str, value: &Value) -> bool {
    fn put<T>(to: &mut T, value: Option<T>) -> bool {
        value.map(|value| *to = value).is_some()
    }
    let number = value.as_u64().and_then(|n| u8::try_from(n).ok());
    match key {
        "fps" => {
            let fps = number.filter(|fps| matches!(fps, 15 | 30 | 60));
            put(&mut choice.fps, fps.map(u32::from))
        }
        "volume" => put(&mut choice.volume, number.filter(|&volume| volume <= 100)),
        "muted" => put(&mut choice.muted, value.as_bool()),
        "pause" => put(&mut choice.pause, value.as_bool()),
        "freeMemory" => put(&mut choice.free_memory, value.as_bool()),
        "atStartup" => put(&mut choice.at_startup, value.as_bool()),
        _ => false,
    }
}

/// What the page may set with the app's other settings: not the wallpapers. It
/// could name any file there.
pub fn without_wallpapers(partial: &Value) -> Value {
    let mut partial = partial.clone();
    if let Some(partial) = partial.as_object_mut() {
        partial.shift_remove("wallpapers");
    }
    partial
}

/// A name for the files of a monitor, made of its lasting id, which is long and
/// has characters that no file name can have. The same for all time: FNV-1a.
fn short_name(id: &str) -> String {
    let hash = id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

/// The name of a monitor's first or second log, and also of its first or second folder
/// for browsers.
fn files_name(monitor: &str, which: usize) -> String {
    let second = if which == 0 { "" } else { "-2" };
    format!("wallpaper-{}{second}", short_name(monitor))
}

/// Where the player's browser keeps its files, and where the player has its settings.
/// Those of both players are in the first folder.
#[cfg(any(windows, test))]
fn folders(all: &Path, monitor: &str, place: Place) -> (PathBuf, PathBuf) {
    let own = if place.files == 0 {
        "player"
    } else {
        "player-2"
    };
    let browser = all.join(files_name(monitor, place.browser));
    (browser, all.join(files_name(monitor, 0)).join(own))
}

#[cfg(any(windows, test))]
fn make_ready(all: &Path, monitor: &str, place: Place, settings: &str) -> std::io::Result<()> {
    let (browser, own) = folders(all, monitor, place);
    write_settings(&own, settings)?;
    std::fs::create_dir_all(browser)
}

/// Puts them where the player looks for them. Anew before each start, so that
/// nothing older is left in it. Nobody here ever reads that file.
#[cfg(any(windows, test))]
fn write_settings(app_data: &Path, settings: &str) -> std::io::Result<()> {
    let folder = app_data.join("frame-rust");
    std::fs::create_dir_all(&folder)?;
    let file = folder.join("settings.json");
    // First, so that none is there if this one can't be written.
    let _ = std::fs::remove_file(&file);
    std::fs::write(file, settings)
}

fn end_of(log: &Path) -> Option<String> {
    let mut file = File::open(log).ok()?;
    let length = file.metadata().ok()?.len();
    let start = length.saturating_sub(LOG_END);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut end = Vec::new();
    file.take(LOG_END).read_to_end(&mut end).ok()?;
    Some(String::from_utf8_lossy(&end).into_owned())
}

/// Why a player ended, from the end of its log: the last thing the player itself
/// has said about it. The browser it uses writes its own troubles there too,
/// with "ERROR" in them, and nobody can do anything with those.
fn reason(log: &Path) -> Option<String> {
    let said = |line: &str| {
        let line = line.replace('\t', " ").replace(char::is_control, "");
        let panic = || {
            let place_and_text = line.trim().strip_prefix("Worker panic at ")?;
            place_and_text.split_once(": ").map(|(_, text)| text)
        };
        let said = line.trim().strip_prefix("Error: ").or_else(panic)?;
        (!said.trim().is_empty()).then(|| said.trim().to_string())
    };
    let said = end_of(log)?.rsplit(['\n', '\r']).find_map(said)?;
    Some(for_people(&said).chars().take(MAX_REASON).collect())
}

/// Whether the player had nothing of its video a moment after its start. It goes
/// on all the same, also with a file that is no video at all.
fn has_no_video(log: &Path) -> bool {
    let said = end_of(log).unwrap_or_default();
    said.lines().any(|line| line.contains("] vo=None "))
}

/// How often to look for a player's first picture.
const LOOK_EVERY: Duration = Duration::from_millis(250);
/// A scene that is loaded is drawn at once, but the graphics driver may have
/// much to prepare for that. A page is shown after three seconds at the latest.
const DRAWN_WITHIN: Duration = Duration::from_secs(30);
/// Large scenes on a slow disk take their time.
const LOADED_WITHIN: Duration = Duration::from_secs(180);

const NOT_DRAWN: &str = "The player can't draw this wallpaper.";
const NOT_LOADED: &str = "The player didn't get this wallpaper loaded within three minutes.";

/// Waits for the first picture of a player that hides its window until then. It
/// goes on by itself if it never gets one, and nobody would know. The looks are
/// counted, not the time: that also passes while the PC sleeps.
#[derive(Default)]
struct FirstPicture {
    looks: u32,
    /// The look at which it had loaded.
    loaded: Option<u32>,
}

#[derive(Debug, PartialEq)]
enum Seen {
    Nothing,
    Picture,
    /// There won't be one any more. Why, for the user.
    GivenUp(&'static str),
}

impl FirstPicture {
    fn look(&mut self, visible: bool, loaded: bool) -> Seen {
        if visible {
            return Seen::Picture;
        }
        let looks = |time: Duration| (time.as_millis() / LOOK_EVERY.as_millis()) as u32;
        self.looks += 1;
        if loaded {
            self.loaded.get_or_insert(self.looks);
        }
        match self.loaded {
            Some(at) if self.looks - at >= looks(DRAWN_WITHIN) => Seen::GivenUp(NOT_DRAWN),
            None if self.looks >= looks(LOADED_WITHIN) => Seen::GivenUp(NOT_LOADED),
            _ => Seen::Nothing,
        }
    }
}

/// Whether the player has said the last thing before it draws a scene, or before
/// it waits for a page. Both may be heard from then on.
fn has_loaded(log: &Path) -> bool {
    let last = ["Target FPS ", "frame-rust Phase 3 web wallpaper running "];
    let said = end_of(log).unwrap_or_default();
    said.lines()
        .any(|line| last.iter().any(|last| line.starts_with(last)))
}

/// Whether it is a scene that has none. The player says so before it has loaded.
fn has_no_sounds(log: &Path) -> bool {
    let said = end_of(log).unwrap_or_default();
    let mut stats = said.lines().filter(|line| line.starts_with("Scene Stats "));
    stats.any(|line| line.contains(" sounds=0,"))
}

/// The last thing that went wrong with drawing. It says so for each picture.
fn drawing_trouble(log: &Path) -> Option<String> {
    let said = end_of(log)?;
    let of_line = |line: &str| Some(line.split_once(" render warning: ")?.1.trim().to_string());
    let said = said.lines().rev().find_map(of_line)?;
    Some(said.chars().take(MAX_REASON).collect())
}

/// The player prints an error of WebView2 as its source code has it.
fn for_people(said: &str) -> String {
    let mut text = said;
    while let Some(rest) = text.strip_prefix("WebView2 error: ") {
        text = rest;
    }
    let error = || {
        let error = text.strip_prefix("WindowsError(Error { code: HRESULT(")?;
        let (code, error) = error.split_once("), message: \"")?;
        Some(format!("{} ({code})", error.strip_suffix("\" })")?))
    };
    let error = error().unwrap_or(text.into());
    if text == said {
        return error;
    }
    format!("Microsoft's WebView2 can't show it: {error}")
}

#[cfg(windows)]
pub(crate) use this_pc::runs;
#[cfg(windows)]
pub use this_pc::{steam_folders, ThisPc};

#[cfg(windows)]
mod this_pc {
    use super::*;
    use crate::desktop_user::{self, StartError, Started};
    use crate::job::Job;
    use crate::paths::Paths;
    use async_trait::async_trait;
    use rgb_core::wallpapers::players::{HostError, Orders, Player, Stage, READY_EVENT};
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use tokio::sync::watch;
    use tokio::time::{sleep, sleep_until, Instant};
    use windows::core::{w, BOOL, PCWSTR};
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Registry::{
        RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, GetClassNameW, GetDesktopWindow, GetWindowLongPtrW,
        GetWindowThreadProcessId, GWL_STYLE, WS_VISIBLE,
    };

    const PLAYER: &str = "bin/frame-rust/frame-tools.exe";
    /// It takes far less. A player that comes later is ended at once.
    const START_WITHIN: Duration = Duration::from_secs(30);
    /// By then a video plays, also from a disk that had to wake up.
    const VIDEO_WITHIN: Duration = Duration::from_secs(10);

    const MISSING: &str = "The wallpaper player is missing.";
    const TOO_SLOW: &str = "Windows took too long to start the wallpaper player.";
    const LOWERED: &str = "Windows runs the desktop as administrator here, so the wallpaper \
                           can't be put behind the icons.";

    const NO_VIDEO: &str = "The player can't show this video. The file may be damaged, or of a \
                            kind that it doesn't know.";
    const NO_DESKTOP: &str = "Windows Explorer, which shows the desktop, has ended.";

    pub struct ThisPc {
        pub shared: Arc<Shared>,
        pub paths: Paths,
        pub job: Job,
        /// Those that are there: `monitors::list`.
        pub monitors: fn() -> Vec<Monitor>,
        pub let_page_show: Box<dyn Fn(&Path) + Send + Sync>,
    }

    #[async_trait]
    impl Host for ThisPc {
        fn monitors(&self) -> Vec<Monitor> {
            (self.monitors)()
        }

        fn engine(&self) -> Option<PathBuf> {
            library::engine(&self.steam())
        }

        async fn start(
            &self,
            monitor: &str,
            place: Place,
            orders: Orders,
        ) -> Result<Box<dyn Player>, HostError> {
            let (shared, paths, job) = (self.shared.clone(), self.paths.clone(), self.job.clone());
            let monitor = monitor.to_string();
            let start = move || start(&monitor, place, &orders, &shared, &paths, &job);
            let start = blocking(start);
            match timeout(START_WITHIN, start).await {
                Ok(started) => Ok(Box::new(started.map_err(HostError::Failed)??)),
                Err(_) => Err(HostError::Failed(TOO_SLOW.into())),
            }
        }
    }

    /// Where Steam may be, by the registry.
    pub fn steam_folders() -> Vec<PathBuf> {
        let all = [
            (
                HKEY_CURRENT_USER,
                w!(r"Software\Valve\Steam"),
                w!("SteamPath"),
            ),
            (
                HKEY_LOCAL_MACHINE,
                w!(r"SOFTWARE\WOW6432Node\Valve\Steam"),
                w!("InstallPath"),
            ),
        ];
        let all = all.into_iter();
        let all = all.filter_map(|(root, key, value)| registry_path(root, key, value));
        all.filter(|path| path.is_absolute()).collect()
    }

    impl Pc for ThisPc {
        fn steam(&self) -> Vec<PathBuf> {
            steam_folders()
        }

        fn installed(&self) -> bool {
            self.paths.bundled(PLAYER).is_some()
        }

        fn engine_running(&self) -> bool {
            runs(&["wallpaper32.exe", "wallpaper64.exe"])
        }

        fn let_page_show(&self, file: &Path) {
            (self.let_page_show)(file);
        }
    }

    impl From<StartError> for HostError {
        fn from(e: StartError) -> HostError {
            match e {
                StartError::NoDesktop => HostError::NotYet,
                StartError::Failed(why) => HostError::Failed(why),
            }
        }
    }

    struct Running {
        started: Started,
        /// None if nothing is written there.
        log: Option<PathBuf>,
        /// When to look whether there is a video. None once that is done.
        look: Option<Instant>,
        /// None once there is one, and for those that show their window at once.
        first: Option<FirstPicture>,
        stage: watch::Sender<Stage>,
        silent: bool,
        given_up: bool,
        why: Option<String>,
    }

    fn start(
        monitor: &str,
        place: Place,
        Orders { args, settings }: &Orders,
        shared: &Shared,
        paths: &Paths,
        job: &Job,
    ) -> Result<Running, HostError> {
        let player = paths.bundled(PLAYER);
        let player = player.ok_or(HostError::Failed(MISSING.into()))?;
        // Players with the same folder would share one browser, which ends with
        // the player that has started it. The settings of a frame-rust of the user's
        // own are where all programs keep theirs, so ours gets another such place.
        let all = desktop_user::local_app_data()?.join("rgb-studio");
        let (browser, own) = folders(&all, monitor, place);
        // Made as the user, so that it belongs to them.
        if let Err(e) = desktop_user::as_user(|| make_ready(&all, monitor, place, settings))? {
            let line = format!("wallpaper player without its settings: {e}");
            shared.store.log(&line);
        }
        let env = [
            ("WEBVIEW2_USER_DATA_FOLDER".into(), browser.into()),
            ("APPDATA".into(), own.into()),
        ];
        let name = files_name(monitor, place.files);
        let log = shared.store.dir.join(format!("{name}.log"));
        let started = desktop_user::start(&player, args, &env, Some(&log), job)?;
        if let Some(e) = &started.log_error {
            shared
                .store
                .log(&format!("wallpaper player without a log: {e}"));
        } else if let Some(at) = args.iter().position(|arg| arg == "--monitor") {
            // Its name doesn't tell which monitor it is of.
            let device = args[at + 1].to_string_lossy();
            let line = format!("log of the wallpaper player on {device}: {name}");
            shared.store.log(&line);
        }
        let hidden = args.iter().any(|arg| arg == READY_EVENT);
        Ok(Running {
            log: started.log_error.is_none().then_some(log),
            started,
            look: Some(Instant::now() + VIDEO_WITHIN),
            first: hidden.then(FirstPicture::default),
            stage: watch::Sender::new(Stage::Loading),
            silent: false,
            given_up: false,
            why: None,
        })
    }

    impl Running {
        /// What `read` finds in the log. It is read as the player writes it: with
        /// the rights of the desktop's user.
        async fn read_log<T: Send + 'static>(
            &self,
            read: impl FnOnce(&Path) -> T + Send + 'static,
        ) -> Option<T> {
            let (user, log) = (self.started.user.clone(), self.log.clone()?);
            let read = blocking(move || user.with_rights(|| read(&log)).ok());
            read.await.ok().flatten()
        }

        /// Until its first picture is there, or it is ended for having none, or
        /// has ended.
        async fn first_picture(&mut self) {
            while let Some(first) = &self.first {
                let before = first.loaded.is_some();
                tokio::select! {
                    biased;
                    _ = self.started.wait() => break,
                    () = sleep(LOOK_EVERY) => {}
                }
                let id = self.started.id();
                let visible = blocking(move || shows_wallpaper(id)).await == Ok(true);
                let loaded = before || self.read_log(has_loaded).await == Some(true);
                if loaded && !before {
                    self.silent = self.read_log(has_no_sounds).await == Some(true);
                    self.stage.send_replace(Stage::Loaded);
                }
                let Some(first) = &mut self.first else { break };
                match first.look(visible, loaded) {
                    Seen::Nothing => continue,
                    Seen::Picture => drop(self.stage.send_replace(Stage::Shown)),
                    Seen::GivenUp(why) => {
                        let trouble = self.read_log(drawing_trouble).await.flatten();
                        let trouble = trouble.map(|said| format!("{why} It says: {said}"));
                        self.why = Some(trouble.unwrap_or(why.into()));
                        self.given_up = true;
                        self.started.kill();
                    }
                }
                break;
            }
            self.first = None;
        }
    }

    #[async_trait]
    impl Player for Running {
        async fn wait(&mut self) -> Option<i32> {
            self.first_picture().await;
            if let Some(look) = self.look {
                tokio::select! {
                    biased;
                    _ = self.started.wait() => {}
                    () = sleep_until(look) => {
                        let id = self.started.id();
                        let missing = self.read_log(has_no_video).await == Some(true)
                            && blocking(move || !has_window(id, "mpv")).await == Ok(true);
                        if missing {
                            self.why = Some(NO_VIDEO.into());
                            self.started.kill();
                        }
                    }
                }
                self.look = None;
            }
            let code = self.started.wait().await;
            if self.started.desktop_ended() {
                self.given_up = false;
                self.why = Some(NO_DESKTOP.into());
            } else if self.started.lowered {
                self.why = Some(LOWERED.into());
            } else if self.why.is_none() {
                self.why = self.read_log(reason).await.flatten();
            }
            code
        }

        fn kill(&mut self) {
            self.started.kill();
        }

        fn why(&self) -> Option<String> {
            self.why.clone()
        }

        fn stage(&self) -> Option<watch::Receiver<Stage>> {
            self.first.is_some().then(|| self.stage.subscribe())
        }

        fn is_silent(&self) -> bool {
            self.silent
        }

        fn hopeless(&self) -> bool {
            self.given_up
        }
    }

    /// Whether a process has a window of that class.
    fn has_window(process: u32, class: &str) -> bool {
        any_window(process, |_, name| name == class)
    }

    /// Whether the player has shown its own window. If the desktop that it is in
    /// can be seen doesn't matter.
    fn shows_wallpaper(process: u32) -> bool {
        any_window(process, |window, name| {
            // SAFETY: only asks. The window may be gone by now.
            let style = unsafe { GetWindowLongPtrW(window, GWL_STYLE) } as u32;
            name.starts_with("FrameRustWallpaperWindow_") && style & WS_VISIBLE.0 != 0
        })
    }

    /// Whether a process has a window that `is` one of those looked for, wherever
    /// it is: the one of a video is within the player's own, and that is within
    /// the desktop.
    fn any_window(process: u32, is: impl Fn(HWND, &str) -> bool) -> bool {
        struct Search<'a> {
            process: u32,
            is: &'a dyn Fn(HWND, &str) -> bool,
            found: bool,
        }
        extern "system" fn each(window: HWND, search: LPARAM) -> BOOL {
            // SAFETY: it is the `Search` below, which nobody else uses meanwhile.
            let search = unsafe { &mut *(search.0 as *mut Search) };
            let (mut process, mut class) = (0, [0; 64]);
            // SAFETY: only asks. The window may be gone by now.
            let length = unsafe {
                GetWindowThreadProcessId(window, Some(&mut process));
                GetClassNameW(window, &mut class)
            };
            let class = String::from_utf16_lossy(&class[..length.max(0) as usize]);
            search.found = process == search.process && (search.is)(window, &class);
            (!search.found).into()
        }
        let mut search = Search {
            process,
            is: &is,
            found: false,
        };
        // SAFETY: `search` outlives the call.
        unsafe {
            let search = LPARAM(&raw mut search as isize);
            let _ = EnumChildWindows(Some(GetDesktopWindow()), Some(each), search);
        }
        search.found
    }

    fn registry_path(root: HKEY, key: PCWSTR, value: PCWSTR) -> Option<PathBuf> {
        let mut text = [0u16; 1024];
        let mut size = size_of_val(&text) as u32;
        let into = Some(text.as_mut_ptr().cast());
        // SAFETY: the size is that of the buffer.
        let read =
            unsafe { RegGetValueW(root, key, value, RRF_RT_REG_SZ, None, into, Some(&mut size)) };
        let text = text.split(|&c| c == 0).next().unwrap_or_default();
        (read.is_ok() && !text.is_empty()).then(|| OsString::from_wide(text).into())
    }

    /// Whether any program with one of these names runs.
    pub fn runs(names: &[&str]) -> bool {
        let mut found = false;
        // SAFETY: the structure has its size in it, and the handle is closed.
        unsafe {
            let Ok(all) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                return false;
            };
            let mut one = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            let mut next = Process32FirstW(all, &mut one);
            while next.is_ok() && !found {
                let name = one.szExeFile.split(|&c| c == 0).next().unwrap_or_default();
                let name = String::from_utf16_lossy(name);
                found = names.iter().any(|n| n.eq_ignore_ascii_case(&name));
                next = Process32NextW(all, &mut one);
            }
            let _ = CloseHandle(all);
        }
        found
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::testdir::TestDir;
        use windows::Win32::Foundation::{LRESULT, WPARAM};

        #[test]
        fn running_programs_are_found_by_name() {
            let own = std::env::current_exe().unwrap();
            let own = own.file_name().unwrap().to_str().unwrap();
            assert!(runs(&["no such.exe", &own.to_uppercase()]));
            assert!(!runs(&["no such.exe", &own[1..]]));
        }

        #[test]
        fn a_path_is_read_from_the_registry() {
            let key = w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
            let read = |value| registry_path(HKEY_LOCAL_MACHINE, key, value);
            let windows = read(w!("SystemRoot")).unwrap();
            assert!(windows
                .as_os_str()
                .eq_ignore_ascii_case(crate::paths::windows()));
            assert_eq!(read(w!("no such value")), None);
        }

        fn pc(dir: &TestDir) -> ThisPc {
            std::fs::create_dir_all(dir.0.join("data")).unwrap();
            ThisPc {
                shared: Shared::new(dir.0.join("data")),
                paths: Paths::new(dir.file("app/RGB Studio.exe")),
                job: Job::new().unwrap(),
                monitors: crate::monitors::list,
                let_page_show: Box::new(|_| {}),
            }
        }

        #[test]
        fn a_window_is_found_by_its_process_and_class() {
            use windows::Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_CHILD, WS_POPUP,
            };
            let own = std::process::id();
            let make = |class, style, parent| {
                let (name, size) = (w!("RGB Studio test"), 10);
                let extra = WINDOW_EX_STYLE(0);
                // SAFETY: the texts outlive the call. The classes are Windows' own.
                unsafe {
                    CreateWindowExW(
                        extra, class, name, style, 0, 0, size, size, parent, None, None, None,
                    )
                }
                .unwrap()
            };
            let outer = make(w!("Static"), WS_POPUP, None);
            assert!(!has_window(own, "ScrollBar"));
            make(w!("ScrollBar"), WS_CHILD, Some(outer));
            assert!(has_window(own, "ScrollBar") && has_window(own, "Static"));
            assert!(!has_window(own, "Scroll") && !has_window(0, "ScrollBar"));
            // SAFETY: our own window, with the one inside.
            unsafe { DestroyWindow(outer) }.unwrap();
            assert!(!has_window(own, "ScrollBar"));
        }

        #[test]
        fn a_wallpaper_is_shown_once_its_window_is_visible() {
            use windows::Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, ShowWindow,
                SW_SHOWNA, WINDOW_EX_STYLE, WNDCLASSW, WS_CHILD, WS_POPUP,
            };
            extern "system" fn plain(window: HWND, what: u32, w: WPARAM, l: LPARAM) -> LRESULT {
                // SAFETY: passes on what Windows has sent.
                unsafe { DefWindowProcW(window, what, w, l) }
            }
            let class = w!("FrameRustWallpaperWindow_1");
            let kind = WNDCLASSW {
                lpfnWndProc: Some(plain),
                lpszClassName: class,
                ..Default::default()
            };
            let make = |class, style, parent| {
                let (name, extra) = (w!("RGB Studio test"), WINDOW_EX_STYLE(0));
                // SAFETY: the texts outlive the call.
                unsafe {
                    CreateWindowExW(
                        extra, class, name, style, 0, 0, 10, 10, parent, None, None, None,
                    )
                }
                .unwrap()
            };
            // SAFETY: the class and its procedure are there until the program ends.
            assert_ne!(unsafe { RegisterClassW(&kind) }, 0);
            let own = std::process::id();
            // Within another one, as in the desktop, which isn't shown here.
            let outer = make(w!("Static"), WS_POPUP, None);
            let inner = make(class, WS_CHILD, Some(outer));
            assert!(!shows_wallpaper(own));
            // SAFETY: our own windows.
            unsafe {
                let _ = ShowWindow(inner, SW_SHOWNA);
                assert!(shows_wallpaper(own) && !shows_wallpaper(0));
                DestroyWindow(outer).unwrap();
            }
            assert!(!shows_wallpaper(own));
        }

        #[tokio::test]
        async fn without_the_player_only_the_start_fails() {
            let dir = TestDir::new();
            let pc = pc(&dir);
            assert!(!pc.installed());
            match pc.start("a", Place::default(), Orders::default()).await {
                Err(HostError::Failed(why)) => assert_eq!(why, MISSING),
                _ => panic!("it did start"),
            }
        }

        fn files_of(monitor: &str, which: usize) -> PathBuf {
            let all = crate::paths::local().join("rgb-studio");
            all.join(files_name(monitor, which))
        }

        /// Goes away with the test.
        struct Files(PathBuf);

        impl Drop for Files {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
                let _ = std::fs::remove_dir(self.0.parent().unwrap()); // if it is empty
            }
        }

        /// Needs admin rights, as the tests in desktop_user.rs do. The clock
        /// jumps from look to look.
        #[tokio::test(start_paused = true)]
        async fn a_player_that_never_draws_is_ended_and_says_why() {
            let dir = TestDir::new();
            let pc = pc(&dir);
            let player = dir.file(&format!("app/resources/{PLAYER}"));
            std::fs::copy(crate::paths::system().join("cmd.exe"), player).unwrap();
            let say = "echo Target FPS   : 30& echo Monitor 1 render warning: no card& \
                       ping -n 300 127.0.0.1 >nul& rem";
            let orders = Orders {
                args: ["/d", "/c", say, READY_EVENT].map(OsString::from).into(),
                ..Orders::default()
            };
            let mut player = pc.start("c", Place::default(), orders).await.unwrap();
            let _files = Files(files_of("c", 0));
            let name = format!("{}.log", files_name("c", 0));
            let log = pc.shared.store.dir.join(name);
            let begin = std::time::Instant::now();
            while drawing_trouble(&log).is_none() {
                assert!(begin.elapsed() < Duration::from_secs(20), "it says nothing");
                std::thread::sleep(Duration::from_millis(10));
            }
            let stage = player.stage().unwrap();
            assert!(player.wait().await.is_some());
            assert!(*stage.borrow() == Stage::Loaded && player.hopeless());
            assert!(begin.elapsed() < Duration::from_secs(60));
            let why = player.why().unwrap();
            // Explorer has admin rights on GitHub's machines.
            let wanted = format!("{NOT_DRAWN} It says: no card");
            assert!(why == LOWERED || why == wanted, "{why}");
        }

        /// Needs admin rights, as the tests in desktop_user.rs do.
        #[tokio::test]
        async fn a_player_tells_why_it_ended() {
            let dir = TestDir::new();
            let pc = pc(&dir);
            let player = dir.file(&format!("app/resources/{PLAYER}"));
            std::fs::copy(crate::paths::system().join("cmd.exe"), player).unwrap();
            assert!(pc.installed());
            let say = "cd /d %APPDATA%& type frame-rust\\settings.json& echo.& \
                       echo Error: %WEBVIEW2_USER_DATA_FOLDER%& exit 3";
            let _files =
                [("a", 0), ("a", 1), ("b", 0)].map(|(id, which)| Files(files_of(id, which)));
            for (monitor, (files, browser), settings) in [
                ("a", (0, 0), r#"{"longer": 1}"#),
                ("a", (0, 0), "{}"),
                ("a", (1, 0), "{}"),
                ("a", (0, 1), "{}"),
                ("a", (1, 1), "{}"),
                ("b", (0, 0), "{}"),
            ] {
                let orders = Orders {
                    args: ["/d", "/c", say].map(OsString::from).into(),
                    settings: settings.into(),
                };
                let mut player = pc
                    .start(monitor, Place { files, browser }, orders)
                    .await
                    .unwrap();
                let ended = timeout(Duration::from_secs(30), player.wait()).await;
                assert_eq!(ended.unwrap(), Some(3));
                let name = files_name(monitor, files);
                let log = pc.shared.store.dir.join(format!("{name}.log"));
                // Only of the last start.
                let said = std::fs::read_to_string(&log).unwrap();
                let line = files_of(monitor, browser).display().to_string();
                let said: Vec<_> = said.lines().collect();
                assert_eq!(said, [settings, &format!("Error: {line}")]);
                assert_eq!(reason(&log), Some(line.clone()));
                // Explorer has admin rights on GitHub's machines.
                let why = player.why().unwrap();
                assert!(why == LOWERED || why == line, "{why}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;
    use async_trait::async_trait;
    use rgb_core::settings::UiEvent;
    use rgb_core::wallpapers::players::{HostError, Orders, Player};
    use std::fs;
    use std::sync::atomic::AtomicU32;
    use tokio::sync::{broadcast, watch};
    use tokio::time::{advance, Instant};

    const RAIN: &str = r#"{"title": "Rain", "type": "video", "file": "rain.mp4"}"#;
    const PROGRAM: &str = r#"{"title": "Game", "type": "application", "file": "game.exe"}"#;

    /// A PC with a made-up Steam folder.
    struct FakePc {
        steam: PathBuf,
        monitors: Mutex<Vec<Monitor>>,
        /// The arguments of every start.
        starts: Mutex<Vec<(String, Vec<String>)>>,
        /// The settings of the last one.
        settings: Mutex<String>,
        broken: Mutex<bool>,
        shown: Mutex<Vec<PathBuf>>,
        /// `steam` is asked once for each scan.
        scans: AtomicU32,
        scanning: AtomicU32,
        slow: Mutex<Duration>,
        /// Looking for Steam goes wrong.
        no_library: Mutex<bool>,
    }

    fn monitor(id: &str, n: usize) -> Monitor {
        Monitor {
            id: id.into(),
            device: format!(r"\\.\DISPLAY{n}"),
            name: format!("Monitor {id}"),
            primary: n == 1,
            other_card: Some(false),
        }
    }

    #[async_trait]
    impl Host for FakePc {
        fn monitors(&self) -> Vec<Monitor> {
            lock(&self.monitors).clone()
        }

        fn engine(&self) -> Option<PathBuf> {
            None
        }

        async fn start(
            &self,
            monitor: &str,
            _place: Place,
            orders: Orders,
        ) -> Result<Box<dyn Player>, HostError> {
            *lock(&self.settings) = orders.settings;
            let args = orders.args.iter().map(|a| a.to_string_lossy().into_owned());
            lock(&self.starts).push((monitor.into(), args.collect()));
            if *lock(&self.broken) {
                return Err(HostError::Failed("It is broken.".into()));
            }
            Ok(Box::new(FakePlayer(watch::Sender::new(false))))
        }
    }

    impl Pc for FakePc {
        fn steam(&self) -> Vec<PathBuf> {
            self.scans.fetch_add(1, Relaxed);
            assert_eq!(self.scanning.fetch_add(1, Relaxed), 0, "two at once");
            std::thread::sleep(*lock(&self.slow));
            self.scanning.fetch_sub(1, Relaxed);
            assert!(!*lock(&self.no_library), "no library");
            vec![self.steam.clone()]
        }

        fn installed(&self) -> bool {
            true
        }

        fn engine_running(&self) -> bool {
            false
        }

        fn let_page_show(&self, file: &Path) {
            lock(&self.shown).push(file.into());
        }
    }

    struct FakePlayer(watch::Sender<bool>);

    #[async_trait]
    impl Player for FakePlayer {
        async fn wait(&mut self) -> Option<i32> {
            let _ = self.0.subscribe().wait_for(|ended| *ended).await;
            Some(1)
        }

        fn kill(&mut self) {
            self.0.send_replace(true);
        }
    }

    struct Rig {
        dir: TestDir,
        pc: Arc<FakePc>,
        shared: Arc<Shared>,
        all: Wallpapers,
        events: broadcast::Receiver<UiEvent>,
    }

    impl Rig {
        fn new(monitors: &[&str]) -> Rig {
            let dir = TestDir::new();
            let monitors = monitors.iter().zip(1..).map(|(id, n)| monitor(id, n));
            let pc = Arc::new(FakePc {
                steam: dir.0.join("Steam"),
                monitors: Mutex::new(monitors.collect()),
                starts: Mutex::default(),
                settings: Mutex::default(),
                broken: Mutex::default(),
                shown: Mutex::default(),
                scans: AtomicU32::default(),
                scanning: AtomicU32::default(),
                slow: Mutex::default(),
                no_library: Mutex::default(),
            });
            let shared = Shared::new(dir.0.join("data"));
            let events = shared.events.subscribe();
            Rig {
                all: Wallpapers::on(shared.clone(), pc.clone()),
                dir,
                pc,
                shared,
                events,
            }
        }

        /// A Workshop item with one file besides its project.json.
        fn item(&self, library: &str, id: &str, project: &str, file: &str) -> PathBuf {
            let folder = format!("{library}/steamapps/workshop/content/431960/{id}");
            self.put(&format!("{folder}/{file}"), "x");
            self.put(&format!("{folder}/project.json"), project);
            self.at(&folder)
        }

        fn at(&self, path: &str) -> PathBuf {
            let parts = path.split('/');
            parts.fold(self.dir.0.clone(), |all, part| all.join(part))
        }

        fn put(&self, path: &str, text: &str) -> PathBuf {
            let path = self.dir.file(path);
            fs::write(&path, text).unwrap();
            path
        }

        async fn begin(&self) {
            self.all.begin().await;
            sleep(Duration::from_secs(1)).await;
        }

        async fn pick(&self, monitor: Option<&str>, path: Option<&Path>) -> Result<(), String> {
            let path = path.map(|path| path.to_str().unwrap().to_string());
            let answer = self.all.pick(monitor.map(String::from), path).await;
            sleep(Duration::from_secs(1)).await;
            result(&answer)
        }

        fn choice(&self) -> Choice {
            Choice::saved(&self.shared)
        }

        /// What is picked, as "monitor: name of the file or folder".
        fn picks(&self) -> Vec<String> {
            let picks = self.choice().monitors.into_iter();
            picks
                .map(|(id, path)| format!("{id}: {}", path.file_name().unwrap().display()))
                .collect()
        }

        /// The monitors on which something plays.
        async fn playing(&self) -> Vec<String> {
            let answer = self.all.get().await;
            let status = answer["status"]["monitors"].as_object().unwrap().clone();
            let playing = status.iter().filter(|(_, one)| one["state"] == "playing");
            playing.map(|(id, _)| id.clone()).collect()
        }

        fn starts(&self) -> usize {
            lock(&self.pc.starts).len()
        }

        fn scans(&self) -> u32 {
            self.pc.scans.load(Relaxed)
        }

        async fn titles(&self) -> Vec<String> {
            let answer = self.all.get().await;
            let items = answer["items"].as_array().unwrap().iter();
            items.map(|i| i["title"].as_str().unwrap().into()).collect()
        }

        fn events(&mut self, name: &str) -> Vec<Value> {
            let events = std::iter::from_fn(|| self.events.try_recv().ok());
            let ours = events.filter(|event| event.name == name);
            ours.map(|event| event.payload).collect()
        }
    }

    fn result(answer: &Value) -> Result<(), String> {
        match (answer["ok"].as_bool(), answer["error"].as_str()) {
            (Some(true), None) => Ok(()),
            (Some(false), Some(error)) => Err(error.into()),
            _ => panic!("{answer}"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_page_gets_everything_at_once() {
        let rig = Rig::new(&["a", "b"]);
        let project = r#"{"title": "Rain", "type": "video", "file": "rain.mp4", "preview": "p.jpg",
            "tags": ["Nature"], "contentrating": "Everyone"}"#;
        let rain = rig.item("Steam", "1", project, "rain.mp4");
        fs::write(rain.join("p.jpg"), "x").unwrap();
        let game = rig.item("Steam", "2", PROGRAM, "game.exe");
        let installed = r#""AppWorkshop" { "WorkshopItemsInstalled" {
            "1" { "size" "5" "timeupdated" "1700000000" } } }"#;
        rig.put("Steam/steamapps/workshop/appworkshop_431960.acf", installed);
        rig.begin().await;
        let begin = std::time::Instant::now();
        rig.pick(Some("b"), Some(&rain)).await.unwrap();
        let mut answer = rig.all.get().await;
        // The library's age is real time, and saving the pick may take some.
        let age = answer["age"].take().as_u64().unwrap();
        // Not every disk tells when something was put on it.
        for item in answer["items"].as_array_mut().unwrap() {
            let added = item["added"].take();
            assert!(
                added.is_null() || added.as_u64() > Some(1_700_000_000),
                "{added}"
            );
        }
        assert!(age <= begin.elapsed().as_secs(), "{age}");
        let trouble = "This one is a program. RGB Studio doesn't run those.";
        assert_eq!(
            answer,
            json!({
                "ok": true,
                "age": null,
                "engine": false,
                "engineRunning": false,
                "installed": true,
                "items": [
                    {"path": game, "title": "Game", "kind": "application", "preview": null,
                        "workshop": true, "finished": false, "tags": [], "rating": null,
                        "customizable": false, "added": null, "updated": null, "size": null,
                        "trouble": trouble, "needs": null},
                    {"path": rain, "title": "Rain", "kind": "video", "preview": rain.join("p.jpg"),
                        "workshop": true, "finished": true, "tags": ["Nature"],
                        "rating": "Everyone", "customizable": false, "added": null,
                        "updated": 1_700_000_000, "size": 5, "trouble": null, "needs": null},
                ],
                "filters": filters(),
                "monitors": [
                    {"id": "a", "name": "Monitor a", "primary": true},
                    {"id": "b", "name": "Monitor b", "primary": false},
                ],
                "choice": {"own": [], "monitors": {"b": rain}, "fps": 30, "volume": 50,
                    "muted": true, "pause": true, "freeMemory": false, "atStartup": true},
                "status": {"monitors": {"b": {"path": rain, "state": "playing", "error": null}}},
            })
        );
        // The page may load that one picture and nothing else.
        assert_eq!(*lock(&rig.pc.shown), [rain.join("p.jpg")]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_filters_are_told_also_without_a_library() {
        let rig = Rig::new(&["a"]);
        *lock(&rig.pc.no_library) = true;
        for answer in [rig.all.get().await, rig.all.scan().await] {
            assert!(result(&answer).is_err(), "{answer}");
            assert_eq!(answer["filters"], filters());
        }
        *lock(&rig.pc.no_library) = false;
        assert_eq!(rig.titles().await, [""; 0]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_library_is_kept_and_read_once_at_a_time() {
        let rig = Rig::new(&["a"]);
        rig.item("Steam", "1", RAIN, "rain.mp4");
        *lock(&rig.pc.slow) = Duration::from_millis(50);
        let (mut one, mut two) = tokio::join!(rig.all.get(), rig.all.get());
        for answer in [&mut one, &mut two] {
            answer["age"].take(); // in real time, so they may differ
        }
        assert_eq!(
            (one["items"][0]["title"].as_str(), rig.scans()),
            (Some("Rain"), 1)
        );
        assert_eq!(one, two);
        rig.item("Steam", "2", PROGRAM, "game.exe");
        assert_eq!(rig.titles().await, ["Rain"]);
        assert_eq!(rig.scans(), 1);
        // All that ask while one is being read share the next.
        let many = [(); 5].map(|()| rig.all.scan());
        let [a, b, c, d, e] = many;
        let answers = tokio::join!(a, b, c, d, e);
        assert_eq!(answers.4["items"][0]["title"], "Game");
        assert!((2..=3).contains(&rig.scans()), "{}", rig.scans());
        assert_eq!(rig.titles().await, ["Game", "Rain"]);
    }

    #[tokio::test(start_paused = true)]
    async fn pick_takes_only_what_the_library_has() {
        let rig = Rig::new(&["a", "b"]);
        let rain = rig.item("Steam", "1", RAIN, "rain.mp4");
        let elsewhere = rig.put("private/other.mp4", "x");
        rig.begin().await;
        let relative = PathBuf::from("rain.mp4");
        let up = rain.join("..").join("1");
        for path in [
            &elsewhere,
            &rain.join("rain.mp4"),
            &relative,
            &up,
            &PathBuf::new(),
        ] {
            let refused = rig.pick(None, Some(path)).await;
            assert_eq!(refused, Err(UNKNOWN.into()), "{path:?}");
        }
        assert_eq!((rig.picks().len(), rig.starts()), (0, 0));

        // The copy of the item in another library stands for the same.
        let copy = rig.at("Old/steamapps/workshop/content/431960/1");
        rig.pick(Some("a"), Some(&copy)).await.unwrap();
        assert_eq!(rig.choice().monitors["a"], rain);
        let starts = lock(&rig.pc.starts).clone();
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0].0, "a");
        assert_eq!(starts[0].1[1], rain.join("rain.mp4").to_str().unwrap());
    }

    #[tokio::test(start_paused = true)]
    async fn one_with_trouble_is_not_picked() {
        let rig = Rig::new(&["a"]);
        let rain = rig.item("Steam", "1", RAIN, "rain.mp4");
        let game = rig.item("Steam", "2", PROGRAM, "game.exe");
        rig.begin().await;
        let refused = rig.pick(None, Some(&game)).await.unwrap_err();
        assert!(refused.contains("is a program"), "{refused}");
        // It was fine when the library was read.
        assert_eq!(rig.titles().await, ["Game", "Rain"]);
        fs::write(rain.join("project.json"), PROGRAM).unwrap();
        let refused = rig.pick(None, Some(&rain)).await.unwrap_err();
        assert!(refused.contains("is a program"), "{refused}");
        fs::remove_dir_all(&rain).unwrap();
        let refused = rig.pick(None, Some(&rain)).await.unwrap_err();
        assert!(refused.contains("gone"), "{refused}");
        assert_eq!((rig.picks().len(), rig.starts()), (0, 0));
    }

    #[tokio::test(start_paused = true)]
    async fn it_is_picked_for_one_monitor_or_for_all_there_are() {
        let rig = Rig::new(&["a", "b", "c"]);
        let rain = rig.item("Steam", "1", RAIN, "rain.mp4");
        let snow = rig.item("Steam", "2", RAIN, "rain.mp4");
        rig.begin().await;
        rig.pick(None, Some(&rain)).await.unwrap();
        assert_eq!(rig.playing().await, ["a", "b", "c"]);
        lock(&rig.pc.monitors).pop();
        for path in [Some(&*snow), None] {
            assert_eq!(rig.pick(Some("c"), path).await, Err(NOT_THERE.into()));
        }
        rig.pick(Some("b"), Some(&snow)).await.unwrap();
        assert_eq!(rig.picks(), ["a: 1", "b: 2", "c: 1"]);
        rig.pick(None, Some(&snow)).await.unwrap();
        assert_eq!(rig.picks(), ["a: 2", "b: 2", "c: 1"]);
        assert_eq!(rig.playing().await, ["a", "b"]);

        rig.pick(Some("a"), None).await.unwrap();
        assert_eq!(rig.picks(), ["b: 2", "c: 1"]);
        assert_eq!(rig.playing().await, ["b"]);
        // Also what would come back with a monitor.
        rig.pick(None, None).await.unwrap();
        assert_eq!((rig.picks().len(), rig.playing().await.len()), (0, 0));

        lock(&rig.pc.monitors).clear();
        assert!(rig.pick(None, Some(&rain)).await.is_err());
        rig.pick(None, None).await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_second_click_tries_a_failed_one_again() {
        let rig = Rig::new(&["a"]);
        let rain = rig.item("Steam", "1", RAIN, "rain.mp4");
        rig.begin().await;
        *lock(&rig.pc.broken) = true;
        rig.pick(None, Some(&rain)).await.unwrap();
        sleep(Duration::from_secs(3600)).await;
        let failed = &rig.all.get().await["status"]["monitors"]["a"];
        assert_eq!(failed["error"], "It is broken.");
        let tried = rig.starts();
        *lock(&rig.pc.broken) = false;
        rig.pick(None, Some(&rain)).await.unwrap();
        assert_eq!(rig.starts(), tried + 1);
        assert_eq!(rig.playing().await, ["a"]);
    }

    #[tokio::test(start_paused = true)]
    async fn changed_monitors_try_a_failed_one_again() {
        let rig = Rig::new(&["a"]);
        let rain = rig.item("Steam", "1", RAIN, "rain.mp4");
        rig.begin().await;
        *lock(&rig.pc.broken) = true;
        rig.pick(None, Some(&rain)).await.unwrap();
        sleep(Duration::from_secs(3600)).await;
        assert_eq!(rig.playing().await.len(), 0);
        *lock(&rig.pc.broken) = false;
        rig.all.monitors_changed().await;
        sleep(Duration::from_secs(1)).await;
        assert_eq!(rig.playing().await, ["a"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_video_is_looked_at_anew_before_it_plays() {
        let rig = Rig::new(&["a"]);
        let rain = rig.item("Steam", "1", RAIN, "rain.mp4");
        let file = PathBuf::from(&rain).join("rain.mp4");
        let write = |text: &str| {
            std::fs::write(&file, text).unwrap();
            let file = std::fs::File::options().write(true).open(&file).unwrap();
            file.set_modified(std::time::UNIX_EPOCH).unwrap();
        };
        write("0000000");
        rig.begin().await;
        rig.all.scan().await;
        write("#EXTM3U");
        let trouble = |answer: Value| answer["items"][0]["trouble"].clone();
        assert_eq!(trouble(rig.all.scan().await), Value::Null);
        let refused = rig.pick(None, Some(&rain)).await.unwrap_err();
        assert!(refused.contains("playlist"), "{refused}");

        // Also if it was picked before.
        write("0000000");
        rig.pick(None, Some(&rain)).await.unwrap();
        assert_eq!(rig.playing().await, ["a"]);
        write("#EXTM3U");
        result(&rig.all.set(&json!({"muted": false})).await).unwrap();
        sleep(Duration::from_secs(5)).await;
        assert_eq!(rig.playing().await.len(), 0);
    }

    #[test]
    fn every_file_of_the_dialog_can_be_played() {
        let dir = TestDir::new();
        let kinds = [Kind::Video, Kind::Image, Kind::Web, Kind::Live2d];
        for ((name, endings), kind) in FILE_KINDS.iter().zip(kinds) {
            for ending in *endings {
                let item = look_at(&dir.file(&format!("a.{ending}")), None);
                assert_eq!((item.kind, item.trouble), (kind, None), "{name}: {ending}");
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn only_good_values_are_set() {
        let rig = Rig::new(&[]);
        let good = json!({"fps": 60, "volume": 0, "muted": false, "pause": false,
            "freeMemory": true, "atStartup": false});
        result(&rig.all.set(&good).await).unwrap();
        let expected = Choice {
            own: vec![],
            monitors: Default::default(),
            fps: 60,
            volume: 0,
            muted: false,
            pause: false,
            free_memory: true,
            at_startup: false,
            looks: Default::default(),
        };
        assert_eq!(rig.choice(), expected);
        result(&rig.all.set(&json!({})).await).unwrap();
        for bad in [
            json!({"fps": 31}),
            json!({"fps": "30"}),
            json!({"volume": 101}),
            json!({"volume": -1}),
            json!({"volume": 20.5}),
            json!({"volume": 256}),
            json!({"volume": null}),
            json!({"muted": 1}),
            json!({"pause": "true"}),
            json!({"freeMemory": 0}),
            json!({"atStartup": null}),
            json!({"own": ["C:\\a.mp4"]}),
            json!({"monitors": {"a": "C:\\a.mp4"}}),
            json!({"other": 1}),
            json!({"volume": 30, "fps": 5}),
            json!([1]),
            json!(null),
        ] {
            assert!(result(&rig.all.set(&bad).await).is_err(), "{bad}");
            assert_eq!(rig.choice(), expected, "{bad}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_dragged_slider_restarts_the_player_once() {
        let rig = Rig::new(&["a"]);
        let rain = rig.item("Steam", "1", RAIN, "rain.mp4");
        rig.begin().await;
        result(&rig.all.set(&json!({"muted": false})).await).unwrap();
        rig.pick(None, Some(&rain)).await.unwrap();
        for volume in 1..=60 {
            let before = Instant::now();
            result(&rig.all.set(&json!({ "volume": volume })).await).unwrap();
            // By the test's clock, however slow the disk is: it doesn't wait.
            assert_eq!(before.elapsed(), Duration::ZERO);
            sleep(Duration::from_millis(50)).await;
        }
        assert_eq!((rig.choice().volume, rig.starts()), (60, 1));
        sleep(Duration::from_secs(5)).await;
        assert_eq!(rig.starts(), 2);
        let last = lock(&rig.pc.starts)[1].1.join(" ");
        assert!(last.contains("--volume 60"), "{last}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_dragged_slider_restarts_the_player_once_on_a_slow_disk() {
        let rig = Rig::new(&["a"]);
        let rain = rig.item("Steam", "1", RAIN, "rain.mp4");
        rig.begin().await;
        result(&rig.all.set(&json!({"muted": false})).await).unwrap();
        rig.pick(None, Some(&rain)).await.unwrap();
        for volume in 1..=5 {
            // Nothing else can be saved while this one is.
            let (begun, busy) = std::sync::mpsc::channel();
            let (done, wait) = std::sync::mpsc::channel::<()>();
            let shared = rig.shared.clone();
            let other = std::thread::spawn(move || {
                Choice::change(&shared, |_| {
                    begun.send(()).unwrap();
                    let _ = wait.recv();
                })
            });
            busy.recv().unwrap();
            let volume_only = json!({ "volume": volume });
            let set = rig.all.set(&volume_only);
            tokio::pin!(set);
            tokio::select! {
                biased;
                answer = &mut set => panic!("saved already: {answer}"),
                () = async {
                    for _ in 0..10 {
                        advance(SETTINGS_QUIET / 5).await;
                        // The players would follow on other threads.
                        std::thread::sleep(Duration::from_millis(5));
                    }
                } => {}
            }
            drop(done);
            other.join().unwrap().unwrap();
            result(&set.await).unwrap();
            if volume % 2 == 0 {
                sleep(Duration::from_millis(50)).await; // else the next is there at once
            }
        }
        assert_eq!((rig.choice().volume, rig.starts()), (5, 1));
        sleep(Duration::from_secs(5)).await;
        assert_eq!(rig.starts(), 2);
        let last = lock(&rig.pc.starts)[1].1.join(" ");
        assert!(last.contains("--volume 5 "), "{last}");
    }

    #[tokio::test(start_paused = true)]
    async fn what_was_saved_is_followed_also_if_the_next_change_fails() {
        let rig = Rig::new(&["a"]);
        let rain = rig.item("Steam", "1", RAIN, "rain.mp4");
        rig.begin().await;
        result(&rig.all.set(&json!({"muted": false})).await).unwrap();
        rig.pick(None, Some(&rain)).await.unwrap();
        result(&rig.all.set(&json!({"volume": 70})).await).unwrap();
        sleep(Duration::from_millis(50)).await;
        result(&rig.all.set(&json!({"volume": 101})).await).unwrap_err();
        sleep(Duration::from_secs(5)).await;
        assert_eq!((rig.choice().volume, rig.starts()), (70, 2));
        let last = lock(&rig.pc.starts)[1].1.join(" ");
        assert!(last.contains("--volume 70"), "{last}");
        // A change that fails is no reason to start anything.
        result(&rig.all.set(&json!({"volume": 101})).await).unwrap_err();
        sleep(Duration::from_secs(5)).await;
        assert_eq!(rig.starts(), 2);
    }

    const PAGE: &str = r#"{"title": "Clock", "type": "web", "file": "a.html",
        "general": {"properties": {
            "big": {"type": "bool", "text": "Big", "value": true, "order": 1},
            "size": {"type": "slider", "text": "Size", "value": 5, "max": 10, "order": 2,
                "condition": "big.value == true"},
            "sound": {"type": "file", "text": "Sound"}}}}"#;

    #[tokio::test(start_paused = true)]
    async fn the_look_of_a_wallpaper_is_changed_saved_and_followed_once() {
        let rig = Rig::new(&["a"]);
        let clock = rig.item("Steam", "1", PAGE, "a.html");
        rig.begin().await;
        rig.pick(None, Some(&clock)).await.unwrap();
        let path = text_of(&clock);
        let start = json!({"ok": true,
            "own": [
                {"key": "big", "label": "Big", "kind": "switch", "shown": true,
                    "value": true, "default": true},
                {"key": "size", "label": "Size", "kind": "slider", "shown": true,
                    "value": 5, "default": 5, "min": 0, "max": 10, "step": 1},
            ],
            "fileSettings": 1,
            "picture": {"brightness": 1, "contrast": 1, "saturation": 1, "hue": 0, "gamma": 1,
                "flipX": false, "flipY": false},
            "can": ["brightness", "contrast", "saturation", "hue", "gamma", "flipX", "flipY"],
        });
        assert_eq!(rig.all.look(path.clone()).await, start);

        for size in 0..=9 {
            let change = json!({"own": {"big": false, "size": size}, "picture": {"hue": 5}});
            let now = rig.all.set_look(path.clone(), change).await;
            let mut wanted = start.clone();
            wanted["own"][0]["value"] = json!(false);
            wanted["own"][1]["value"] = json!(size);
            wanted["own"][1]["shown"] = json!(false);
            wanted["picture"]["hue"] = json!(5);
            assert_eq!(now, wanted);
            sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(rig.starts(), 1);
        sleep(Duration::from_secs(5)).await;
        assert_eq!(rig.starts(), 2);
        let settings = lock(&rig.pc.settings).clone();
        let own = r#"{"big":false,"size":9}"#;
        assert!(
            settings.contains(own) && settings.contains(r#"{"hue":5}"#),
            "{settings}"
        );
        let saved: Value =
            serde_json::from_slice(&fs::read(rig.dir.0.join("data/settings.json")).unwrap())
                .unwrap();
        let look = json!({"own": {"big": false, "size": 9}, "picture": {"hue": 5}});
        assert_eq!(saved["wallpapers"]["looks"], json!({ &path: look }));
        assert_eq!(rig.all.get().await["choice"].get("looks"), None);

        // One group goes back to the start, then the other.
        let now = rig.all.reset_look(path.clone(), "own".into()).await;
        assert_eq!(
            (&now["own"], &now["picture"]["hue"]),
            (&start["own"], &json!(5))
        );
        assert_eq!(
            rig.all.reset_look(path.clone(), "picture".into()).await,
            start
        );
        assert!(rig.choice().looks.is_empty());
        sleep(Duration::from_secs(5)).await;
        assert_eq!((rig.starts(), lock(&rig.pc.settings).as_str()), (3, "{}"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_look_takes_only_good_values_and_known_wallpapers() {
        let rig = Rig::new(&[]);
        let clock = text_of(&rig.item("Steam", "1", PAGE, "a.html"));
        let game = text_of(&rig.item("Steam", "2", PROGRAM, "game.exe"));
        // A project that the library doesn't have.
        rig.put("elsewhere/a.html", "x");
        let other = rig.put("elsewhere/project.json", PAGE);
        let other = text_of(other.parent().unwrap());
        for bad in [
            json!({"own": {"big": 1}}),
            json!({"own": {"big": false, "size": 11}}),
            json!({"own": {"sound": "C:\\a.mp3"}}),
            json!({"own": {"other": 1}}),
            json!({"own": {"big": false}, "picture": {"fit": "fit"}}),
            json!({"picture": {"speed": 2}}),
            json!({"more": {"big": false}}),
            json!([1]),
            json!(null),
        ] {
            let answer = rig.all.set_look(clock.clone(), bad.clone()).await;
            assert!(result(&answer).is_err(), "{bad}");
        }
        let good = json!({"picture": {"hue": 5}});
        for (path, why) in [
            (other, UNKNOWN),
            (String::new(), UNKNOWN),
            (game, "This one is a program. RGB Studio doesn't run those."),
        ] {
            let all = [
                rig.all.look(path.clone()).await,
                rig.all.set_look(path.clone(), good.clone()).await,
                rig.all.reset_look(path.clone(), "own".into()).await,
            ];
            for answer in all {
                assert_eq!(result(&answer), Err(why.into()), "{path}");
            }
        }
        let odd = rig.all.reset_look(clock, "all".into()).await;
        assert!(result(&odd).is_err());
        assert!(rig.choice().looks.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn own_files_come_and_go() {
        let rig = Rig::new(&["a", "b"]);
        let rain = rig.item("Steam", "1", RAIN, "rain.mp4");
        let sea = rig.put("films/Sea.mp4", "x");
        let model = rig.put("films/Cat.model3.json", "x");
        rig.begin().await;
        assert_eq!(rig.titles().await, ["Rain"]);
        result(&rig.all.add(vec![]).await).unwrap(); // canceled
        assert_eq!(rig.scans(), 1);
        for bad in ["films/setup.exe", "films/notes.txt", "films/data.json"] {
            let bad = rig.put(bad, "x");
            let refused = result(&rig.all.add(vec![sea.clone(), bad]).await).unwrap_err();
            assert!(refused.contains(": "), "{refused}");
        }
        assert_eq!(rig.choice().own.len(), 0);
        for _ in 0..2 {
            let files = vec![sea.clone(), model.clone()];
            result(&rig.all.add(files).await).unwrap();
            assert_eq!(rig.choice().own, [sea.clone(), model.clone()]);
            assert_eq!(rig.titles().await, ["Cat", "Rain", "Sea"]);
        }

        rig.pick(Some("a"), Some(&sea)).await.unwrap();
        rig.pick(Some("b"), Some(&rain)).await.unwrap();
        for path in [&sea, &rain] {
            let fast = json!({"picture": {"speed": 2}});
            result(&rig.all.set_look(text_of(path), fast).await).unwrap();
        }
        for not_own in [rain.to_str().unwrap(), "films/Sea.mp4", ""] {
            let refused = rig.all.remove(not_own.into()).await;
            assert_eq!(result(&refused), Err(NOT_OWN.into()));
        }
        assert_eq!(rig.playing().await, ["a", "b"]);
        fs::remove_file(&model).unwrap(); // that doesn't matter
        for own in [&sea, &model] {
            let removed = rig.all.remove(own.to_str().unwrap().into()).await;
            result(&removed).unwrap();
        }
        sleep(Duration::from_secs(1)).await;
        assert!(sea.is_file());
        assert_eq!(rig.titles().await, ["Rain"]);
        assert_eq!(
            (rig.choice().own.len(), rig.picks()),
            (0, vec!["b: 1".to_string()])
        );
        assert_eq!(rig.playing().await, ["b"]);
        assert!(rig.choice().looks.keys().eq([&rain]));
    }

    #[tokio::test(start_paused = true)]
    async fn changed_monitors_are_told_once_and_followed() {
        let mut rig = Rig::new(&["a", "b"]);
        let rain = rig.item("Steam", "1", RAIN, "rain.mp4");
        rig.begin().await;
        rig.pick(None, Some(&rain)).await.unwrap();
        rig.all.monitors_changed().await;
        assert_eq!(rig.events("wallpapers-monitors"), Vec::<Value>::new());

        lock(&rig.pc.monitors).pop();
        let all = rig.all.clone();
        let more = tokio::spawn(async move {
            sleep(Duration::from_millis(1500)).await;
            all.monitors_changed().await;
        });
        rig.all.monitors_changed().await;
        assert!(!more.is_finished());
        assert_eq!(rig.playing().await, ["a", "b"]);
        // The page has just asked: it knows the new ones, but not from when on.
        more.await.unwrap();
        sleep(Duration::from_secs(1)).await;
        assert_eq!(rig.playing().await, ["a"]);
        assert_eq!(rig.events("wallpapers-monitors").len(), 0);

        *lock(&rig.pc.monitors) = vec![monitor("a", 2), monitor("b", 1)];
        rig.all.monitors_changed().await;
        sleep(Duration::from_secs(1)).await;
        let list = json!([
            {"id": "a", "name": "Monitor a", "primary": false},
            {"id": "b", "name": "Monitor b", "primary": true},
        ]);
        assert_eq!(rig.events("wallpapers-monitors"), [list]);
        assert_eq!(rig.playing().await, ["a", "b"]);
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_starts_after_the_end() {
        let rig = Rig::new(&["a"]);
        let rain = rig.item("Steam", "1", RAIN, "rain.mp4");
        rig.begin().await;
        rig.pick(None, Some(&rain)).await.unwrap();
        result(&rig.all.set(&json!({"volume": 5})).await).unwrap();
        rig.all.stop().await;
        assert_eq!(rig.playing().await.len(), 0);
        rig.pick(None, Some(&rain)).await.unwrap();
        rig.all.monitors_changed().await;
        rig.all.begin().await;
        sleep(Duration::from_secs(3600)).await;
        assert_eq!(rig.starts(), 1);
    }

    #[test]
    fn the_page_can_not_set_them_with_the_other_settings() {
        let sent = json!({"theme": "kara", "wallpapers": {"monitors": {"a": "C:\\a.exe"}}});
        assert_eq!(without_wallpapers(&sent), json!({"theme": "kara"}));
        assert_eq!(without_wallpapers(&json!(null)), json!(null));
    }

    #[test]
    fn each_monitor_has_a_short_name_of_its_own() {
        const DELL: &str = r"\\?\DISPLAY#DEL40F1#5&1&0&UID256#{e6f07b5f-ee97-4a90}";
        // The folder of a monitor must be the same after an update too.
        assert_eq!(short_name(DELL), "80c8d1aa97624d09");
        let ids = [
            DELL,
            &format!("{DELL}-2"),
            &DELL.replace('6', "7"),
            "",
            "a",
            "b",
        ];
        let names: std::collections::HashSet<_> = ids.iter().map(|id| short_name(id)).collect();
        assert_eq!(names.len(), ids.len());
        for name in names {
            assert!(name.len() == 16 && name.bytes().all(|b| b.is_ascii_alphanumeric()));
        }
    }

    #[test]
    fn a_player_finds_only_its_newest_settings() {
        let dir = TestDir::new();
        let own = dir.0.join("wallpaper-1/player");
        for settings in [r#"{"a": "longer than the next one"}"#, "{}"] {
            write_settings(&own, settings).unwrap();
            let file = fs::read_to_string(own.join("frame-rust/settings.json"));
            assert_eq!(file.unwrap(), settings);
        }
        // The old file goes first, so that it isn't used if this one can't be
        // written: under another name it is still as it was.
        let other = dir.0.join("other");
        fs::hard_link(own.join("frame-rust/settings.json"), &other).unwrap();
        write_settings(&own, "new").unwrap();
        assert_eq!(fs::read_to_string(other).unwrap(), "{}");
        dir.file("file");
        fs::write(dir.0.join("file"), "x").unwrap();
        assert!(write_settings(&dir.0.join("file"), "{}").is_err());
    }

    #[test]
    fn a_players_reason_is_one_short_line() {
        let dir = TestDir::new();
        let log = dir.file("player.log");
        assert_eq!(reason(&dir.0.join("none.log")), None);
        assert_eq!(reason(&log), None);
        let read = |text: &[u8]| {
            fs::write(&log, text).unwrap();
            reason(&log)
        };
        assert_eq!(read(b"all is well\n"), None);
        let text = b"Error: first\nError: second\r\n  Error: no\t\x1bwindow\0 \xff here  \r\nbye\n";
        assert_eq!(read(text).as_deref(), Some("no window \u{fffd} here"));
        let long = format!("Error: {}", "\u{e4}".repeat(1000));
        assert_eq!(read(long.as_bytes()).unwrap().chars().count(), 300);
        // Only the end is read.
        let mut text = b"Error: at the start\n".to_vec();
        text.extend(vec![b'x'; 70_000]);
        assert_eq!(read(&text), None);
        text.extend(b"\nError: at the end");
        assert_eq!(read(&text).as_deref(), Some("at the end"));
    }

    #[test]
    fn a_player_without_a_video_tells_so() {
        let dir = TestDir::new();
        let log = dir.file("player.log");
        assert!(!has_no_video(&log));
        // As it printed them on a real Windows.
        let begin = "frame-rust Phase 2 video wallpaper running (1 monitor(s)).\n";
        let good = r#"  [\\.\DISPLAY1] vo=Some("gpu-next") hwdec=Some("no") size=Some(640)xSome(400) fps=Some(10.0) dropped=None"#;
        let bad = r"  [\\.\DISPLAY1] vo=None hwdec=None size=NonexNone fps=None dropped=None";
        for (line, wanted) in [("", false), (good, false), (bad, true)] {
            fs::write(&log, format!("{begin}{line}\n")).unwrap();
            assert_eq!(has_no_video(&log), wanted, "{line}");
        }
    }

    #[test]
    fn a_first_picture_is_waited_for_but_not_for_ever() {
        // What each look finds, and how many it takes.
        let looks = |at: &dyn Fn(u32) -> (bool, bool)| {
            let mut first = FirstPicture::default();
            let mut count = 0;
            loop {
                count += 1;
                let (visible, loaded) = at(count);
                match first.look(visible, loaded) {
                    Seen::Nothing => {}
                    seen => return (seen, count / 4),
                }
            }
        };
        assert_eq!(looks(&|_| (true, false)), (Seen::Picture, 0));
        assert_eq!(looks(&|n| (n == 700, n > 600)), (Seen::Picture, 175));
        assert_eq!(looks(&|_| (false, false)), (Seen::GivenUp(NOT_LOADED), 180));
        // Loaded late: it still has all of its time to draw.
        let late = |n| (false, n == 640);
        assert_eq!(looks(&late), (Seen::GivenUp(NOT_DRAWN), 190));
    }

    #[test]
    fn a_players_log_tells_how_far_it_is() {
        let dir = TestDir::new();
        let log = dir.file("player.log");
        assert!(!has_loaded(&log) && drawing_trouble(&log).is_none());
        // As it printed them on a real Windows.
        let begin = "=== frame-rust Phase 4b Scene Runner ===\nScene        : C:\\Target FPS \n";
        fs::write(&log, begin).unwrap();
        assert!(!has_loaded(&log));
        let begin = format!("{begin}Target FPS   : 30 | Monitors: 1 | Audio: muted\n");
        fs::write(&log, &begin).unwrap();
        assert!(has_loaded(&log) && drawing_trouble(&log).is_none());
        let trouble = |what| format!("Monitor \\\\.\\DISPLAY1 render warning: {what}\n");
        fs::write(&log, begin + &trouble("first") + &trouble("last") + "bye").unwrap();
        assert_eq!(drawing_trouble(&log).as_deref(), Some("last"));
        // Its sounds are known by then, also of one whose name looks like that.
        for (sounds, silent) in [(0, true), (2, false), (10, false)] {
            let stats = format!("Scene Stats  : layers=3, scripts=0, sounds={sounds}, lights=0\n");
            fs::write(&log, format!("Scene        : C:\\sounds=0, \n{stats}")).unwrap();
            assert_eq!(has_no_sounds(&log), silent, "{sounds}");
        }
        fs::write(&log, "Scene        : C:\\sounds=0, \n").unwrap();
        assert!(!has_no_sounds(&log));
        // A page may be heard from here on, long before its window is shown.
        let page = "frame-rust Phase 3 web wallpaper running (1 monitor(s), title=\"x\")";
        fs::write(&log, page).unwrap();
        assert!(has_loaded(&log));
        fs::write(&log, format!("Scene        : {page}")).unwrap();
        assert!(!has_loaded(&log));
    }

    #[test]
    fn a_monitor_has_two_folders_for_browsers_and_two_for_settings() {
        let dir = TestDir::new();
        // What pages have stored up to 1.4 is there.
        let first = dir.0.join(format!("wallpaper-{}", short_name("a")));
        let second = dir.0.join(format!("wallpaper-{}-2", short_name("a")));
        let at = |files, browser| folders(&dir.0, "a", Place { files, browser });
        assert_eq!(at(0, 0), (first.clone(), first.join("player")));
        assert_eq!(at(1, 0), (first.clone(), first.join("player-2")));
        assert_eq!(at(0, 1), (second.clone(), first.join("player")));
        assert_eq!(at(1, 1), (second.clone(), first.join("player-2")));
        assert_ne!(folders(&dir.0, "b", Place::default()).0, first);

        // The second one is only made if it is used, and what is in both stays.
        let ready = |files, browser, settings: &str| {
            make_ready(&dir.0, "a", Place { files, browser }, settings).unwrap();
            let own = at(files, browser).1.join("frame-rust/settings.json");
            assert_eq!(fs::read_to_string(own).unwrap(), settings);
        };
        ready(1, 0, "{}");
        assert!(first.exists() && !second.exists());
        ready(0, 1, r#"{"a": 1}"#);
        assert!(second.exists());
        for folder in [&first, &second] {
            fs::write(folder.join("stored"), "x").unwrap();
        }
        ready(0, 0, "{}");
        ready(1, 1, "{}");
        assert!(first.join("stored").exists() && second.join("stored").exists());
    }

    #[test]
    fn a_players_reason_is_for_people() {
        let dir = TestDir::new();
        let log = dir.file("player.log");
        for (text, wanted) in [
            // As the player printed it on a real Windows.
            (
                r#"Error: WebView2 error: WebView2 error: WindowsError(Error { code: HRESULT(0x80070057), message: "The parameter is incorrect." })"#,
                Some("Microsoft's WebView2 can't show it: The parameter is incorrect. (0x80070057)"),
            ),
            (
                "Error: WebView2 error: no such browser",
                Some("Microsoft's WebView2 can't show it: no such browser"),
            ),
            (
                "Worker panic at crates/tools/src/main.rs:12:5: a: b",
                Some("a: b"),
            ),
            // The player's own word counts more than what its browser says of
            // itself, before and after it.
            (
                "[1:2:1223/101112.131:ERROR:a.cc(1)] x\nError: gone\n[1:2:1223/101112.131:ERROR:a.cc(1)] Error: y",
                Some("gone"),
            ),
            ("[1:2:1223/101112.131:ERROR:a.cc(1)] x", None),
            ("Web pause warning on 1: some error", None),
            ("Error: ", None),
        ] {
            fs::write(&log, text).unwrap();
            assert_eq!(reason(&log).as_deref(), wanted, "{text}");
        }
    }
}
