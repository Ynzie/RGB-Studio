//! Keeps the right players running: one program per monitor that a wallpaper
//! is picked for.
//!
//! Every such monitor has a task of its own, its `Keeper`. `apply` only tells
//! the keepers what is wanted; each starts and ends its player by itself, so that
//! none is ever forgotten or doubled. There are two on a monitor only while one
//! replaces another: the old one goes on until the next one's first picture, unless
//! a web page needs the folder of its browser or it is to be silent.

use super::choice::{self, Choice};
use super::library::{is_gif, look_at, same_item, Kind, Wallpaper, UNSUPPORTED};
use super::look::{self, Adjustable, Look};
use crate::settings::Shared;
use crate::store::blocking;
use async_trait::async_trait;
use serde_json::{json, Map, Value};
use std::any::Any;
use std::collections::HashMap;
use std::ffi::OsString;
use std::future::{pending, poll_fn, ready, Future};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::Poll;
use std::time::Duration;
use tokio::sync::{watch, Mutex as AsyncMutex};
use tokio::time::{sleep_until, Instant};

/// Before a player that ended by itself is started again: the first time, the
/// second, and from then on.
const PAUSES: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(10),
    Duration::from_secs(60),
];
/// After a run of this length the pauses begin with the first one again.
const LONG_RUN: Duration = Duration::from_secs(600);
/// A run shorter than this has not worked.
const QUICK_END: Duration = Duration::from_secs(30);
/// So many of those in a row, and it is given up.
const TRIES: u32 = 3;
/// From a failure to the next try that a change of the monitors may bring: the
/// first time, the second, and from then on.
const AGAIN: [Duration; 3] = [
    Duration::from_secs(60),
    Duration::from_secs(600),
    Duration::from_secs(3600),
];
/// Between two looks whether the desktop is there.
const DESKTOP: Duration = Duration::from_secs(2);
/// From the end of a player to the next one on the same monitor or at the same
/// place: its browser helpers go a moment later.
const GAP: Duration = Duration::from_millis(500);

/// Among a player's arguments if its window stays hidden until its first picture.
pub const READY_EVENT: &str = "--ready-event";
/// Has it draw on the dedicated graphics card.
const HIGH_PERF: &str = "--high-perf";

const PANICKED: &str = "RGB Studio had a problem with this wallpaper.";

#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    /// Stays the same when it is unplugged and comes back.
    pub id: String,
    /// What Windows calls it now, such as `\\.\DISPLAY1`.
    pub device: String,
    pub name: String,
    pub primary: bool,
    /// Whether it hangs on another graphics card than the one that saves power.
    /// None if that can't be told.
    pub other_card: Option<bool>,
}

/// What the players need of the system. The calls that aren't async may read
/// the disk.
#[async_trait]
pub trait Host: Send + Sync {
    fn monitors(&self) -> Vec<Monitor>;
    /// Wallpaper Engine's `assets`, asked before each start.
    fn engine(&self) -> Option<PathBuf>;
    /// `monitor`: its lasting id. Never dropped halfway, so it has to return at some
    /// time.
    async fn start(
        &self,
        monitor: &str,
        place: Place,
        orders: Orders,
    ) -> Result<Box<dyn Player>, HostError>;
}

/// What a player has to itself. While one replaces another both run, so a monitor has
/// two of each, 0 and 1.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Place {
    /// Its log and its settings. The players take turns.
    pub files: usize,
    /// The folder of its browser, if it has one. Web pages always have the first: what
    /// they have stored must be there again after each change.
    pub browser: usize,
}

/// What a player is told.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Orders {
    pub args: Vec<OsString>,
    /// The whole of its settings file. It must find this one and no other.
    pub settings: String,
}

#[derive(Debug)]
pub enum HostError {
    /// The desktop isn't there yet.
    NotYet,
    /// Why, for the user.
    Failed(String),
}

/// How far a player is that hides its window until its first picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    Loading,
    /// From now on it may be heard.
    Loaded,
    /// Its first picture is on the desktop.
    Shown,
}

/// A running player. It must end when this is dropped.
#[async_trait]
pub trait Player: Send {
    /// Until it has ended. Its exit code, if there is one. May be dropped and
    /// called again.
    async fn wait(&mut self) -> Option<i32>;
    /// Ends it, without waiting for that.
    fn kill(&mut self);
    /// After its end: why, for the user, if the host knows.
    fn why(&self) -> Option<String> {
        None
    }
    /// None if there is no first picture to wait for.
    fn stage(&self) -> Option<watch::Receiver<Stage>> {
        None
    }
    /// From `Stage::Loaded` on: it has no sounds, whatever it was told.
    fn is_silent(&self) -> bool {
        false
    }
    /// After its end: it had all the time it could need and showed nothing, so
    /// that another try is no use.
    fn hopeless(&self) -> bool {
        false
    }
}

/// A handle; clones share the same players. Only `stop` ends them: they go on
/// when all handles are gone.
#[derive(Clone)]
pub struct Players(Arc<Inner>);

struct Inner {
    shared: Arc<Shared>,
    host: Arc<dyn Host>,
    /// Held from reading the choice to telling the keepers, so that the last
    /// `apply` tells the last choice.
    applying: AsyncMutex<()>,
    wishes: Mutex<Wishes>,
    /// Each keeper has a receiver of this as long as it runs.
    keepers: watch::Sender<()>,
    /// By the monitor's device: None while it has a player, then the time from
    /// which it can have the next. Two ids can have one device for a moment, or
    /// for good if they show the same.
    devices: watch::Sender<HashMap<String, Option<Instant>>>,
    /// By the monitor's id: `{path, state, error}`.
    status: Mutex<Map<String, Value>>,
    /// What each player has open, until it is gone.
    open: Mutex<Vec<Weak<Open>>>,
}

/// An item and the file of it, or of its base, that a player plays.
type Open = Vec<PathBuf>;

#[derive(Default)]
struct Wishes {
    begun: bool,
    /// Set for good at the end. From then on there are no keepers.
    stopped: bool,
    /// By the monitor's id.
    keepers: HashMap<String, Told>,
    /// How often `monitors_changed` was called.
    changes: u64,
    /// By the monitor's id: its device, and the last `other_card` that was told
    /// there.
    cards: HashMap<String, (String, bool)>,
}

impl Wishes {
    /// Where the card can't be told now, it is still the last one. Otherwise one
    /// look that fails would start a player again, on the wrong card.
    fn remember_cards(&mut self, monitors: &mut [Monitor]) {
        for Monitor {
            id,
            device,
            other_card,
            ..
        } in monitors
        {
            if let Some(card) = *other_card {
                self.cards.insert(id.clone(), (device.clone(), card));
            } else if let Some((at, card)) = self.cards.get(id) {
                *other_card = (at == device).then_some(*card);
            }
        }
    }
}

/// Our end of a keeper, which ends when this is gone.
struct Told {
    wish: watch::Sender<Option<Wish>>,
    /// How often `retry` was called. It goes along with every wish, so that no
    /// later one hides it.
    retries: u64,
}

/// What a monitor is to show.
#[derive(Clone)]
struct Wish {
    path: PathBuf,
    /// None while the monitor isn't there.
    device: Option<String>,
    /// As the monitor has it, or had it when that could last be told.
    other_card: Option<bool>,
    choice: Arc<Choice>,
    /// Another monitor has the sound of this wallpaper.
    silent: bool,
    /// Those that other monitors have with their sound, unless all are muted.
    elsewhere: Vec<PathBuf>,
    retries: u64,
    changes: u64,
}

impl Wish {
    fn orders(&self, seen: &Seen, device: &str) -> Option<Orders> {
        orders(seen, device, self.other_card, &self.choice, self.silent)
    }

    /// Whether the player may be heard.
    fn is_heard(&self, item: &Wallpaper) -> bool {
        let has_sound = match item.kind {
            Kind::Scene | Kind::Web => true,
            Kind::Video => !item.play.as_deref().is_some_and(is_gif),
            _ => false,
        };
        has_sound && !self.is_silent()
    }

    fn is_silent(&self) -> bool {
        self.silent || self.choice.muted || self.choice.volume == 0
    }
}

/// A wallpaper as it was right before its player started.
struct Seen {
    item: Wallpaper,
    /// What can be changed of it.
    can: Adjustable,
    /// What the user has chosen for it that it can't have.
    left_out: Look,
    engine: Option<PathBuf>,
}

enum State {
    Playing,
    Waiting,
    Failed(String),
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What it gives, or what it panicked with.
async fn caught<F: Future>(work: F) -> Result<F::Output, Box<dyn Any + Send>> {
    let mut work = pin!(work);
    poll_fn(|cx| {
        // After a panic it isn't polled again.
        let step = catch_unwind(AssertUnwindSafe(|| work.as_mut().poll(cx)));
        step.map_or_else(|panic| Poll::Ready(Err(panic)), |poll| poll.map(Ok))
    })
    .await
}

/// Returns when it is there, or further. Never if there is nothing to wait for.
async fn reaches(wanted: Stage, stage: &mut Option<watch::Receiver<Stage>>) {
    if let Some(stage) = stage {
        if stage.wait_for(|now| *now >= wanted).await.is_ok() {
            return;
        }
    }
    pending().await
}

/// Ends it, and waits for that. Its exit code, and what the log says of the end.
async fn end(player: &mut dyn Player) -> (Option<i32>, &'static str) {
    tokio::select! {
        biased;
        code = player.wait() => return (code, "ended by itself"),
        () = ready(()) => {}
    }
    player.kill();
    (player.wait().await, "ended")
}

impl Players {
    pub fn new(shared: Arc<Shared>, host: Arc<dyn Host>) -> Players {
        Players(Arc::new(Inner {
            shared,
            host,
            applying: AsyncMutex::default(),
            wishes: Mutex::default(),
            keepers: watch::Sender::new(()),
            devices: watch::Sender::default(),
            status: Mutex::default(),
            open: Mutex::default(),
        }))
    }

    /// Once, when the app starts: shows what was shown the last time, if the
    /// user wants that. Before this, `apply` does nothing.
    pub async fn begin(&self) {
        let shared = self.0.shared.clone();
        blocking(move || choice::begin(&shared)).await;
        lock(&self.0.wishes).begun = true;
        self.apply().await;
    }

    /// Has the players follow the settings and the monitors there are now. Call
    /// it after any change of these. Doesn't wait for the players. One that
    /// failed is tried again only if there is a change that concerns it.
    pub async fn apply(&self) {
        self.apply_and_retry(None).await;
    }

    /// Like `apply`, when Windows tells of a change of the monitors, or after
    /// waking up. What has failed gets one more try: the cause may be gone. Not at
    /// once, and later each time: a player that crashes the graphics driver causes
    /// such a change itself, also for those on other monitors.
    pub async fn monitors_changed(&self) {
        lock(&self.0.wishes).changes += 1;
        self.apply().await;
    }

    /// Like `apply`, but if this monitor (its lasting id) has failed, or is in
    /// the pause after an end, it is tried again at once, as if for the first
    /// time. One that plays goes on.
    pub async fn retry(&self, monitor: &str) {
        self.apply_and_retry(Some(monitor)).await;
    }

    async fn apply_and_retry(&self, retry: Option<&str>) {
        let _one_at_a_time = self.0.applying.lock().await;
        let inner = self.0.clone();
        let (choice, mut monitors) =
            blocking(move || (Choice::saved(&inner.shared), inner.host.monitors())).await;
        let choice = Arc::new(choice);

        let mut wishes = lock(&self.0.wishes);
        if !wishes.begun || wishes.stopped {
            return;
        }
        wishes.remember_cards(&mut monitors);
        for id in choice.monitors.keys() {
            if !wishes.keepers.contains_key(id) {
                let keeper = self.spawn_keeper(id);
                wishes.keepers.insert(id.clone(), keeper);
            }
        }
        let silent = self.silent_ones(&choice, &monitors, retry);
        let elsewhere = |id: &str| {
            let heard = |m: &&Monitor| m.id != id && !silent.contains(&m.id.as_str());
            let heard = monitors.iter().filter(|m| !choice.muted && heard(m));
            let paths = heard.filter_map(|m| choice.monitors.get(&m.id).cloned());
            paths.collect()
        };
        let changes = wishes.changes;
        for (id, keeper) in &mut wishes.keepers {
            if retry == Some(id) {
                keeper.retries += 1;
            }
            let monitor = monitors.iter().find(|m| m.id == *id);
            // Also tells those for which nothing is new: what was missing of an
            // item may be there now.
            keeper
                .wish
                .send_replace(choice.monitors.get(id).map(|path| Wish {
                    path: path.clone(),
                    device: monitor.map(|m| m.device.clone()),
                    other_card: monitor.and_then(|m| m.other_card),
                    choice: choice.clone(),
                    silent: silent.contains(&id.as_str()),
                    elsewhere: elsewhere(id),
                    retries: keeper.retries,
                    changes,
                }));
        }
    }

    /// The monitors that show a wallpaper without its sound, as another one has
    /// it: from two players it would be heard twice, out of step. The primary one
    /// has it if it shows the wallpaper, but none that has failed as long as there
    /// is another. `retry` is the one that gets another try now.
    fn silent_ones<'a>(
        &self,
        choice: &Choice,
        monitors: &'a [Monitor],
        retry: Option<&str>,
    ) -> Vec<&'a str> {
        let status = lock(&self.0.status);
        let failed = |id: &str, path: &Path| {
            let state = |now: &Value| {
                now["state"] == "failed" && now["path"] == path.to_string_lossy().as_ref()
            };
            retry != Some(id) && status.get(id).is_some_and(state)
        };
        let shown = |m: &'a Monitor| Some((m, choice.monitors.get(&m.id)?));
        let shown: Vec<_> = monitors.iter().filter_map(shown).collect();
        let is_silent = |(m, path): &(&Monitor, &PathBuf)| {
            let same = shown.iter().filter(|(_, other)| same_item(other, path));
            let first = same.min_by_key(|(m, path)| (failed(&m.id, path), !m.primary));
            first.is_some_and(|(first, _)| first.id != m.id)
        };
        let silent = shown.iter().filter(|one| is_silent(one));
        silent.map(|(m, _)| m.id.as_str()).collect()
    }

    /// `{monitors: {id: {path, state, error}}}`, of those with a wallpaper. The
    /// event `wallpapers-status` has the same, on every change.
    pub fn status(&self) -> Value {
        json!({ "monitors": *lock(&self.0.status) })
    }

    /// The items that the monitors are to show or still show, and the files of them
    /// that are played. One that is being replaced has its own until its player has
    /// ended.
    pub fn in_use(&self) -> Vec<PathBuf> {
        // In this order: a keeper that has got further has noted its player before.
        let mut all: Vec<PathBuf> = {
            let status = lock(&self.0.status);
            let paths = status.values().filter_map(|now| now["path"].as_str());
            paths.map(PathBuf::from).collect()
        };
        let open = lock(&self.0.open);
        for player in open.iter().filter_map(Weak::upgrade) {
            all.extend(player.iter().cloned());
        }
        all
    }

    /// Notes what a player is about to open. It counts until what this gives is gone.
    fn note_open(&self, item: &Wallpaper) -> Arc<Open> {
        let paths = [Some(&item.path), item.play.as_ref()];
        let noted = Arc::new(paths.into_iter().flatten().cloned().collect());
        let mut open = lock(&self.0.open);
        open.retain(|player| player.strong_count() > 0);
        open.push(Arc::downgrade(&noted));
        noted
    }

    /// Ends all players for good. Returns when they are gone.
    pub async fn stop(&self) {
        {
            let mut wishes = lock(&self.0.wishes);
            wishes.stopped = true;
            wishes.keepers.clear();
        }
        self.0.keepers.closed().await;
    }

    fn spawn_keeper(&self, id: &str) -> Told {
        let (sender, receiver) = watch::channel(None);
        let running = self.0.keepers.subscribe();
        let mut keeper = Keeper {
            players: self.clone(),
            id: id.into(),
            wish: receiver,
            retries: 0,
            changes: 0,
            changed: false,
            attempt: Attempt::nothing(),
            old: None,
            taken: None,
            free: [Instant::now(); 2],
        };
        tokio::spawn(async move {
            // Goes last, after the player.
            let _running = running;
            while let Err(panic) = caught(keeper.run()).await {
                keeper.recover(&*panic);
                let _ = keeper.wish.changed().await;
            }
        });
        Told {
            wish: sender,
            retries: 0,
        }
    }

    /// None for a monitor without a wallpaper. True if this is news.
    fn show(&self, id: &str, now: Option<(&Path, &State)>) -> bool {
        let mut status = lock(&self.0.status);
        let new = now.map(|(path, state)| {
            let (state, error) = match state {
                State::Playing => ("playing", None),
                State::Waiting => ("waiting", None),
                State::Failed(why) => ("failed", Some(why)),
            };
            json!({"path": path.to_string_lossy(), "state": state, "error": error})
        });
        if status.get(id) == new.as_ref() {
            return false;
        }
        match new {
            Some(new) => status.insert(id.into(), new),
            None => status.remove(id),
        };
        // Still holding the lock, so that the last event has the last status.
        let all = json!({ "monitors": *status });
        self.0.shared.emit("wallpapers-status", all);
        true
    }

    /// Takes the device for a player. If that can't be yet: from when on, or
    /// None while there is still one on it.
    fn take(&self, device: &str) -> Result<Taken, Option<Instant>> {
        let mut busy = None;
        self.0.devices.send_if_modified(|devices| {
            busy = devices
                .get(device)
                .copied()
                .filter(|free| free.is_none_or(|free| free > Instant::now()));
            if busy.is_none() {
                devices.insert(device.into(), None);
            }
            false // nobody waits for this
        });
        match busy {
            Some(busy) => Err(busy),
            None => Ok(Taken {
                players: self.clone(),
                device: device.into(),
            }),
        }
    }

    fn log(&self, msg: &str) {
        self.0.shared.store.log(msg);
    }
}

/// Looks after one monitor until everything stops.
struct Keeper {
    players: Players,
    /// The monitor's.
    id: String,
    wish: watch::Receiver<Option<Wish>>,
    /// Those of the last wish that was looked at.
    retries: u64,
    changes: u64,
    /// They have changed since it failed.
    changed: bool,
    attempt: Attempt,
    /// What can still be seen while the next one loads.
    old: Option<Old>,
    /// The device, as long as there is a player on it: `old`, the next one or both.
    taken: Option<Taken>,
    /// By `Place::files`: nothing is started there before this, whatever it is and
    /// whatever device the monitor has by then: the last player's helpers may still
    /// be there. Without an old one that goes on, it is the same for both. The folder
    /// of a browser is free by then too: the last one that ended had these files.
    free: [Instant; 2],
}

/// A player that isn't what is wanted any more.
struct Old {
    player: Box<dyn Player>,
    place: Place,
    path: PathBuf,
    heard: bool,
    has_browser: bool,
    /// Goes after the player.
    _open: Arc<Open>,
}

/// While a monitor's device is taken. When this is dropped, it is given back for a
/// player after the `GAP`.
struct Taken {
    players: Players,
    device: String,
}

impl Drop for Taken {
    fn drop(&mut self) {
        let free = Instant::now() + GAP;
        self.players.0.devices.send_modify(|devices| {
            devices.insert(self.device.clone(), Some(free));
        });
    }
}

/// What was tried last, and how that went.
struct Attempt {
    path: PathBuf,
    /// Without the device and its graphics card, and with the sound also where
    /// another monitor has it: none of that makes a new attempt. Without
    /// arguments if the wallpaper can't be played.
    orders: Orders,
    /// Quick ends in a row.
    quick: u32,
    /// How many pauses there were since the last long run.
    pauses: usize,
    /// How many tries a change of the monitors has brought since then.
    again: usize,
    /// Not started before this.
    next: Instant,
    /// Set once it is given up.
    failure: Option<String>,
}

impl Keeper {
    /// A fault somewhere must not leave the monitor without a keeper. The player
    /// that was started last is dropped by now. The next wish is a new try.
    fn recover(&mut self, panic: &(dyn Any + Send)) {
        let text = panic.downcast_ref::<String>().map(String::as_str);
        let text = text.or_else(|| panic.downcast_ref::<&str>().copied());
        self.old = None;
        self.taken = None;
        self.free = [Instant::now() + GAP; 2];
        self.attempt = Attempt::nothing();
        let wish = self.wish.borrow().clone();
        let device = wish.as_ref().and_then(|wish| wish.device.as_deref());
        self.players.log(&format!(
            "wallpaper on {} failed by a panic: {}",
            device.unwrap_or(&self.id),
            text.unwrap_or("no text")
        ));
        match &wish {
            Some(wish) => self.show(wish, State::Failed(PANICKED.into())),
            None => self.players.show(&self.id, None),
        };
    }

    async fn run(&mut self) {
        // An error means that everything stops.
        while self.wish.has_changed().is_ok() {
            let wish = self.wish.borrow_and_update().clone();
            match wish {
                Some(wish) => self.follow(wish).await,
                None => {
                    self.clear().await;
                    self.attempt = Attempt::nothing();
                    self.players.show(&self.id, None);
                    let _ = self.wish.changed().await;
                }
            }
        }
        self.clear().await;
        self.players.show(&self.id, None);
    }

    /// Ends the old one, if there is one.
    async fn end_old(&mut self) {
        let Some(mut old) = self.old.take() else {
            return;
        };
        let (code, how) = end(&mut *old.player).await;
        self.has_ended(old.place, code, how);
    }

    /// The same if nothing takes its place. The device is free then.
    async fn clear(&mut self) {
        self.end_old().await;
        if self.taken.take().is_some() {
            self.free = [Instant::now() + GAP; 2];
        }
    }

    fn has_ended(&mut self, place: Place, code: Option<i32>, how: &str) {
        self.free[place.files] = Instant::now() + GAP;
        let device = self.taken.as_ref().map_or("", |taken| &taken.device);
        let code = code_text(code);
        let line = format!("wallpaper player on {device} {how} ({code})");
        self.players.log(&line);
    }

    /// The folder that the old one's browser has.
    fn old_browser(&self) -> Option<usize> {
        let old = self.old.as_ref().filter(|old| old.has_browser);
        old.map(|old| old.place.browser)
    }

    /// The old one can't wait for the next one's picture.
    fn must_end_old(&self, wish: &Wish) -> bool {
        let moved = |taken: &Taken| Some(&taken.device) != wish.device.as_ref();
        self.taken.as_ref().is_some_and(moved) || self.is_too_loud(wish)
    }

    /// The old one is heard and must not be any more: nothing is, or another monitor
    /// has its sound now.
    fn is_too_loud(&self, wish: &Wish) -> bool {
        let elsewhere = |old: &Old| wish.elsewhere.iter().any(|path| same_item(path, &old.path));
        let old = self.old.as_ref().filter(|old| old.heard);
        old.is_some_and(|old| wish.is_silent() || elsewhere(old))
    }

    /// One step towards the wish. Returns when it is time for a new look at
    /// everything, always without a player but an old one.
    async fn follow(&mut self, wish: Wish) {
        if self.must_end_old(&wish) {
            self.clear().await;
        }
        if self.retries != wish.retries {
            self.retries = wish.retries;
            self.attempt = Attempt::nothing();
        }
        if self.changes != wish.changes {
            self.changes = wish.changes;
            self.changed = true;
        }
        let Some(device) = &wish.device else {
            self.show(&wish, State::Waiting);
            let _ = self.wish.changed().await;
            return;
        };
        if self.attempt.failure.is_none() {
            self.changed = false; // it is tried anyway
        } else if self.changed && self.attempt.is_due() {
            self.changed = false;
            self.attempt.once_more();
            self.show(&wish, State::Waiting);
            if wish.silent && !wish.choice.muted {
                // It may have it back. If that comes late, it starts twice.
                self.share_the_sound();
                return self.wait_until(Instant::now() + GAP).await;
            }
        }
        // The look may take a while. What has failed stays so until then.
        if self.attempt.path != wish.path || self.attempt.failure.is_none() {
            self.show(&wish, State::Waiting);
        }

        let (host, path) = (self.players.0.host.clone(), wish.path.clone());
        let choice = wish.choice.clone();
        let look = blocking(move || {
            let engine = host.engine();
            let item = look_at(&path, engine.as_deref());
            let can = look::read(&item);
            let left_out = can.left_out(&choice.look(&item.path));
            Seen {
                item,
                can,
                left_out,
                engine,
            }
        });
        let seen = tokio::select! {
            biased;
            // A drive that doesn't answer must not hold up the end of the app.
            _ = self.wish.changed() => return,
            seen = look => seen,
        };
        let orders = orders(&seen, "", None, &wish.choice, false);
        let hidden = |orders: &Orders| orders.args.iter().any(|arg| arg == READY_EVENT);
        let page = seen.item.kind == Kind::Web;
        if !orders.as_ref().is_some_and(hidden) || page && self.old_browser() == Some(0) {
            self.clear().await; // nothing can wait behind the old one
        }
        let playable = orders.is_some();
        let orders = orders.unwrap_or_default();
        if self.attempt.path != wish.path || self.attempt.orders != orders {
            let again = self.attempt.again;
            let same = self.attempt.path == wish.path;
            self.attempt = Attempt::new(wish.path.clone(), orders);
            self.attempt.again = if same { again } else { 0 };
        }
        if !playable {
            self.attempt.failure = Some(seen.item.trouble.clone().unwrap_or(UNSUPPORTED.into()));
        }

        if let Some(why) = self.attempt.failure.clone() {
            let line = format!("wallpaper on {device} failed: {why}");
            if self.show(&wish, State::Failed(why)) {
                self.players.log(&line);
                if !wish.silent && !wish.choice.muted {
                    self.share_the_sound(); // another one may have it now
                }
            }
            if self.changed && playable {
                return self.wait_until(self.attempt.next).await;
            }
            let _ = self.wish.changed().await;
            return;
        }
        self.show(&wish, State::Waiting);
        // They take turns.
        let files = self.old.as_ref().map_or(0, |old| 1 - old.place.files);
        let free = self.old_browser().map_or(0, |browser| 1 - browser);
        let browser = if page { 0 } else { free };
        let place = Place { files, browser };
        let next = self.attempt.next.max(self.free[files]);
        if next > Instant::now() {
            return self.wait_until(next).await;
        }
        if self.taken.is_none() {
            let mut devices = self.players.0.devices.subscribe();
            match self.players.take(device) {
                Ok(taken) => self.taken = Some(taken),
                Err(Some(free)) => return self.wait_until(free).await,
                Err(None) => {
                    return tokio::select! {
                        _ = devices.changed() => {}
                        _ = self.wish.changed() => {}
                    }
                }
            }
        }
        self.play(&wish, device, place, &seen).await
    }

    /// Has it decided anew which monitor is heard.
    fn share_the_sound(&self) {
        let players = self.players.clone();
        tokio::spawn(async move { players.apply().await });
    }

    /// Until then, or until there is another wish.
    async fn wait_until(&mut self, then: Instant) {
        tokio::select! {
            () = sleep_until(then) => {}
            _ = self.wish.changed() => {}
        }
    }

    /// Starts a player. That can take half a minute. The old one goes on meanwhile, but
    /// ends at once if it must; everything else waits for the start.
    async fn start(&mut self, place: Place, orders: Orders) -> Result<Box<dyn Player>, HostError> {
        let (players, id) = (self.players.clone(), self.id.clone());
        let mut start = pin!(players.0.host.start(&id, place, orders));
        let mut news = false;
        let started = loop {
            if self.old.is_none() {
                break start.await;
            }
            tokio::select! {
                biased;
                started = &mut start => break started,
                changed = self.wish.changed() => {
                    news = true;
                    let wish = self.wish.borrow().clone();
                    let wish = wish.filter(|_| changed.is_ok());
                    if wish.is_none_or(|wish| self.must_end_old(&wish)) {
                        self.end_old().await;
                    }
                }
            }
        };
        if news {
            self.wish.mark_changed(); // it is still to be followed
        }
        started
    }

    /// Starts the attempt's player on the device and stays with it until it has
    /// ended, or is the old one. The one before ends with its first picture, or with
    /// itself if there won't be one. Then nothing is said yet: two may be too much for
    /// the graphics card, and each makes the other slower. It is tried once more alone,
    /// and only what happens then counts.
    async fn play(&mut self, wish: &Wish, device: &str, place: Place, seen: &Seen) {
        let (players, item) = (self.players.clone(), &seen.item);
        let orders = wish.orders(seen, device);
        let orders = orders.unwrap_or_default(); // it was just looked at
        let beside = self.old.is_some();
        let open = players.note_open(item); // goes after the player
        let mut player = match self.start(place, orders.clone()).await {
            Ok(player) => player,
            Err(e) => {
                match e {
                    HostError::NotYet => self.attempt.next = Instant::now() + DESKTOP,
                    HostError::Failed(why) => {
                        let line = format!("wallpaper player on {device} didn't start: {why}");
                        players.log(&line);
                        if !beside {
                            self.attempt.ended(Duration::ZERO, || why);
                        }
                    }
                }
                return self.clear().await;
            }
        };
        let since = Instant::now();
        let mut what = format!("{:?}", item.kind);
        if item.workshop {
            let number = item.path.file_name().unwrap_or_default().to_string_lossy();
            // The user can put folders with other names there.
            if number.bytes().all(|b| b.is_ascii_digit()) {
                what.push_str(&format!(", Workshop {number}"));
            }
        }
        if chooses_card(item.kind) {
            let with = orders.args.iter().any(|arg| arg == HIGH_PERF);
            let with = if with { "with" } else { "without" };
            what.push_str(&format!(", {with} {HIGH_PERF}"));
        }
        players.log(&format!("wallpaper player started on {device}: {what}"));
        if wish.other_card.is_none() && chooses_card(item.kind) {
            let line = "can't tell the graphics card of";
            players.log(&format!("{line} {device}: the one that saves power draws"));
        }
        let mut stage = player.stage();
        if stage.is_none() {
            self.end_old().await;
            self.show(wish, State::Playing);
        }
        let mut heard = wish.is_heard(item);

        let by_itself = loop {
            // Two are not to be heard at once, and it may be before its picture.
            let old_is_heard = self.old.as_ref().is_some_and(|old| old.heard);
            let enough = if heard && old_is_heard {
                Stage::Loaded
            } else {
                Stage::Shown
            };
            tokio::select! {
                biased;
                code = player.wait() => break Some(code),
                changed = self.wish.changed() => {
                    if changed.is_err() || !self.still_right(seen, &orders) {
                        break None;
                    }
                    let now = self.wish.borrow().clone();
                    if now.is_some_and(|now| self.is_too_loud(&now)) {
                        self.end_old().await;
                    }
                }
                () = reaches(enough, &mut stage) => {
                    if enough == Stage::Loaded && player.is_silent() {
                        heard = false;
                        continue;
                    }
                    self.end_old().await;
                    if enough == Stage::Shown {
                        stage = None;
                        self.show(wish, State::Playing);
                    }
                }
            }
        };
        // The picture may have come just as it ended.
        let unseen = stage.is_some_and(|stage| *stage.borrow() != Stage::Shown);
        if let (true, true, Some(code)) = (beside, unseen, by_itself) {
            self.has_ended(place, code, "ended by itself");
            let why = player.why().unwrap_or_else(|| stopped(code));
            let line = "is tried again without the old one";
            players.log(&format!("wallpaper on {device} {line}: {why}"));
            return self.clear().await;
        }
        let hopeless = by_itself.is_some() && player.hopeless();
        if hopeless {
            self.attempt.quick = TRIES - 1;
        }
        // Without a picture, the time it took doesn't make it one that works.
        let ran = if unseen {
            Duration::ZERO
        } else {
            since.elapsed()
        };
        self.attempt.ran(ran);
        let Some(code) = by_itself else {
            if unseen {
                let (code, how) = end(&mut *player).await;
                self.has_ended(place, code, how);
                if self.old.is_none() {
                    self.clear().await;
                }
                return;
            }
            // `follow` ends it if nothing can take its place.
            self.end_old().await;
            self.old = Some(Old {
                heard: heard && !player.is_silent(),
                player,
                place,
                path: wish.path.clone(),
                has_browser: has_browser(item),
                _open: open,
            });
            return;
        };
        self.has_ended(place, code, "ended by itself");
        self.show(wish, State::Waiting); // also if that was the last try
        self.attempt
            .ended(ran, || player.why().unwrap_or_else(|| stopped(code)));
        self.clear().await;
    }

    /// Whether the running player is what is wanted now. Doesn't look at the
    /// item again: what plays is fine.
    fn still_right(&mut self, seen: &Seen, orders: &Orders) -> bool {
        let wish = self.wish.borrow_and_update();
        let Some(wish) = &*wish else { return false };
        // What plays needs no other try.
        (self.retries, self.changes) = (wish.retries, wish.changes);
        let Some(device) = &wish.device else {
            return false;
        };
        // Only what an item can have is saved. If more of it is nothing for this one,
        // there is a newer one now.
        wish.path == self.attempt.path
            && seen.can.left_out(&wish.choice.look(&seen.item.path)) == seen.left_out
            && wish.orders(seen, device).as_ref() == Some(orders)
    }

    fn show(&self, wish: &Wish, state: State) -> bool {
        self.players.show(&self.id, Some((&wish.path, &state)))
    }
}

impl Attempt {
    /// No wallpaper has an empty path.
    fn nothing() -> Attempt {
        Attempt::new(PathBuf::new(), Orders::default())
    }

    fn new(path: PathBuf, orders: Orders) -> Attempt {
        Attempt {
            path,
            orders,
            quick: 0,
            pauses: 0,
            again: 0,
            next: Instant::now(),
            failure: None,
        }
    }

    /// Whether what was given up may be tried again. What can't be played is
    /// looked at each time anyway.
    fn is_due(&self) -> bool {
        !self.orders.args.is_empty() && self.next <= Instant::now()
    }

    /// One try for what was given up. If that is a quick end too, it is again.
    fn once_more(&mut self) {
        self.failure = None;
        self.quick = TRIES - 1;
        self.again += 1;
    }

    /// A player has run for so long, whatever ended it.
    fn ran(&mut self, time: Duration) {
        if time >= QUICK_END {
            self.quick = 0;
        }
        if time >= LONG_RUN {
            self.pauses = 0;
            self.again = 0;
        }
    }

    /// It has ended by itself, or didn't even start.
    fn ended(&mut self, ran: Duration, why: impl FnOnce() -> String) {
        self.next = Instant::now() + PAUSES[self.pauses.min(PAUSES.len() - 1)];
        self.pauses += 1;
        if ran < QUICK_END {
            self.quick += 1;
            if self.quick >= TRIES {
                self.failure = Some(why());
                self.next = Instant::now() + AGAIN[self.again.min(AGAIN.len() - 1)];
            }
        }
    }
}

fn code_text(code: Option<i32>) -> String {
    code.map_or("no code".into(), |code| format!("code {code}"))
}

fn stopped(code: Option<i32>) -> String {
    format!("The wallpaper player stopped ({}).", code_text(code))
}

/// Those that a browser shows. Two of them can't use the same folder at a time.
fn has_browser(item: &Wallpaper) -> bool {
    match item.kind {
        Kind::Web | Kind::Image => true,
        Kind::Video => item.play.as_deref().is_some_and(is_gif),
        _ => false,
    }
}

/// Those that the player draws itself. Unless it is told otherwise, it does so on
/// the graphics card that saves power. For a monitor that hangs on another one
/// that is slow, and each picture has to get across.
fn chooses_card(kind: Kind) -> bool {
    matches!(kind, Kind::Scene | Kind::Live2d)
}

/// What the player is told, each kind by its own command: `run-wallpaper`
/// would find out the kind by itself, and also run programs. None if this one
/// can't be played. The volume is only in it if it is heard: another one starts
/// the player again.
fn orders(
    seen: &Seen,
    device: &str,
    other_card: Option<bool>,
    choice: &Choice,
    silent: bool,
) -> Option<Orders> {
    let Seen {
        item, can, engine, ..
    } = seen;
    let look = choice.look(&item.path);
    let play = item.play.as_ref()?;
    let muted = choice.muted || silent;
    let (fps, volume) = (choice.fps.to_string(), choice.volume.to_string());
    let mut args: Vec<OsString> = Vec::new();
    // Has the player hide its window until there is something in it. What
    // follows is the name of an event that it sets then. We look at the window
    // instead, and without a name it looks for no event. Not for videos: mpv
    // can stop for good in a window that is hidden at first.
    let hidden = [READY_EVENT, ""].map(OsString::from);
    match item.kind {
        Kind::Scene => {
            args.extend(["run-scene".into(), play.into()]);
            args.extend(hidden);
            args.extend(["--fps", &fps, "--we-assets"].map(Into::into));
            args.push(engine.as_ref()?.into());
            if muted {
                args.push("--mute".into());
            } else {
                args.extend(["--volume", &volume].map(Into::into));
            }
        }
        // Shown by a browser, without mpv.
        Kind::Image => {
            args.extend(["run-video".into(), play.into()]);
            args.extend(hidden);
        }
        Kind::Video if is_gif(play) => {
            args.extend(["run-video".into(), play.into()]);
            args.extend(hidden);
        }
        // Silent unless it is told otherwise. Without a name of a graphics card
        // it takes the one that saves power, which often isn't the monitor's;
        // with an empty one mpv takes Windows' first.
        Kind::Video => {
            args.extend(["run-video".into(), play.into()]);
            args.extend(["--adapter", ""].map(Into::into));
            if !muted {
                args.extend(["--volume", &volume, "--unmute"].map(Into::into));
            }
        }
        Kind::Web => {
            args.extend(["run-web".into(), play.into()]);
            args.extend(hidden);
            args.extend(["--fps", &fps].map(Into::into));
            // It knows no volume.
            if muted || choice.volume == 0 {
                args.push("--mute".into());
            }
        }
        Kind::Live2d => {
            args.extend(["run-live2d".into(), play.into()]);
            args.extend(hidden);
            args.extend(["--fps", &fps].map(Into::into));
        }
        Kind::Application | Kind::Unknown => return None,
    }
    args.extend(can.arguments(&look));
    let preset = *play != item.path;
    if preset && matches!(item.kind, Kind::Scene | Kind::Web) {
        args.extend(["--preset-dir".into(), (&item.path).into()]);
    }
    if other_card == Some(true) && chooses_card(item.kind) {
        args.push(HIGH_PERF.into());
    }
    args.extend(["--no-tray", "--monitor", device].map(Into::into));
    if !choice.pause {
        args.push("--no-pause".into());
    }
    let settings = can.file(&look, choice.pause && choice.free_memory);
    Some(Orders { args, settings })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::UiEvent;
    use crate::store::test_dir::TestDir;
    use crate::store::SETTINGS;
    use std::collections::VecDeque;
    use std::fs;
    use std::path::Path;
    use std::sync::mpsc;
    use tokio::sync::broadcast;
    use tokio::time::sleep;

    const HOUR: Duration = Duration::from_secs(3600);

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn secs(secs: u64) -> Duration {
        Duration::from_secs(secs)
    }

    fn monitor(id: &str, device: u32) -> Monitor {
        Monitor {
            id: id.into(),
            device: format!(r"\\.\DISPLAY{device}"),
            name: format!("Monitor {id}"),
            primary: device == 1,
            other_card: Some(false),
        }
    }

    fn on_card(id: &str, device: u32, other_card: Option<bool>) -> Monitor {
        Monitor {
            other_card,
            ..monitor(id, device)
        }
    }

    /// One player, from its start to its end.
    struct Life {
        monitor: String,
        place: Place,
        device: String,
        args: Vec<String>,
        settings: String,
        started: Instant,
        /// The code, once it has ended.
        ended: watch::Sender<Option<Option<i32>>>,
        ended_at: Mutex<Option<Instant>>,
        /// It didn't end by itself.
        killed: Mutex<bool>,
        why: Option<String>,
        /// How long it takes to end when it is killed.
        dying: Duration,
        stage: watch::Sender<Stage>,
        silent: bool,
        hopeless: bool,
    }

    /// By what the player is told.
    fn opens_browser(args: &[String]) -> bool {
        let hidden = args.iter().any(|arg| arg == READY_EVENT);
        args[0] == "run-web" || args[0] == "run-video" && hidden
    }

    impl Life {
        fn runs(&self) -> bool {
            self.ended.borrow().is_none()
        }

        fn end(&self, code: Option<i32>) {
            if self.runs() {
                *lock(&self.ended_at) = Some(Instant::now());
                self.ended.send_replace(Some(code));
            }
        }
    }

    struct FakePlayer {
        life: Arc<Life>,
        /// Where it panics.
        panics: Option<&'static str>,
    }

    impl FakePlayer {
        fn reach(&self, place: &str) {
            assert_ne!(self.panics, Some(place), "a fault in {place}");
        }
    }

    #[async_trait]
    impl Player for FakePlayer {
        async fn wait(&mut self) -> Option<i32> {
            self.reach("wait");
            let mut ended = self.life.ended.subscribe();
            let code = ended.wait_for(Option::is_some).await.unwrap();
            code.unwrap()
        }

        fn kill(&mut self) {
            self.reach("kill");
            let life = self.life.clone();
            *lock(&life.killed) |= life.runs();
            if life.dying.is_zero() {
                return life.end(Some(1));
            }
            tokio::spawn(async move {
                sleep(life.dying).await;
                life.end(Some(1));
            });
        }

        fn why(&self) -> Option<String> {
            assert!(!self.life.runs(), "asked while it runs");
            self.life.why.clone()
        }

        fn stage(&self) -> Option<watch::Receiver<Stage>> {
            let stage = self.life.stage.subscribe();
            let already = *stage.borrow() == Stage::Shown;
            (!already).then_some(stage)
        }

        fn is_silent(&self) -> bool {
            assert!(*self.life.stage.borrow() != Stage::Loading, "too early");
            self.life.silent
        }

        fn hopeless(&self) -> bool {
            self.life.hopeless
        }
    }

    impl Drop for FakePlayer {
        fn drop(&mut self) {
            *lock(&self.life.killed) |= self.life.runs();
            self.life.end(None);
        }
    }

    #[derive(Default)]
    struct FakeHost {
        monitors: Mutex<Vec<Monitor>>,
        /// How long it really takes to list them the next time.
        listing: Mutex<Duration>,
        engine: Mutex<Option<PathBuf>>,
        lives: Mutex<Vec<Arc<Life>>>,
        /// What the next starts fail with, and when each was tried.
        refusals: Mutex<VecDeque<HostError>>,
        refused: Mutex<Vec<Instant>>,
        why: Mutex<Option<String>>,
        /// Where the next one panics.
        panics: Mutex<Option<&'static str>>,
        /// The next look at an item waits until the other end is gone.
        looking: Mutex<Option<mpsc::Receiver<()>>>,
        starting: Mutex<Duration>,
        dying: Mutex<Duration>,
        /// The next ones take their time until there is something to see.
        slow: Mutex<bool>,
        silent: Mutex<bool>,
        hopeless: Mutex<bool>,
        /// What must never happen.
        wrong: Mutex<Vec<String>>,
    }

    impl FakeHost {
        fn reach(&self, place: &str) {
            let panics = lock(&self.panics).take_if(|p| *p == place);
            assert_eq!(panics, None, "a fault in {place}");
        }
    }

    #[async_trait]
    impl Host for FakeHost {
        fn monitors(&self) -> Vec<Monitor> {
            let monitors = lock(&self.monitors).clone();
            let listing = std::mem::take(&mut *lock(&self.listing));
            std::thread::sleep(listing);
            monitors
        }

        fn engine(&self) -> Option<PathBuf> {
            let looking = lock(&self.looking).take();
            if let Some(looking) = looking {
                let _ = looking.recv();
            }
            self.reach("engine");
            lock(&self.engine).clone()
        }

        async fn start(
            &self,
            monitor: &str,
            place: Place,
            orders: Orders,
        ) -> Result<Box<dyn Player>, HostError> {
            let Orders { args, settings } = orders;
            let args: Vec<String> = args.iter().map(|a| a.to_str().unwrap().into()).collect();
            let at = args.iter().position(|a| a == "--monitor").unwrap();
            let device = args[at + 1].clone();
            self.reach("start");
            let lives = lock(&self.lives).clone();
            let near = |l: &&Arc<Life>| l.device == device || l.monitor == monitor;
            let (running, over): (Vec<_>, Vec<_>) =
                lives.iter().filter(near).partition(|l| l.runs());
            // Only one that hides its window may start beside another: the one it is to
            // replace, which must be seen and have other files, also for its browser.
            let hidden = args.iter().any(|arg| arg == READY_EVENT);
            let shares = |l: &Life| {
                let both = opens_browser(&l.args) && opens_browser(&args);
                let browser = both && l.place.browser == place.browser;
                l.monitor == monitor && (l.place.files == place.files || browser)
            };
            if args[0] == "run-web" && place.browser != 0 {
                lock(&self.wrong).push(format!("{monitor}: a page without what it has stored"));
            }
            let replaced = |l: &Life| {
                let seen = *l.stage.borrow() == Stage::Shown;
                let here = l.device == device && l.monitor == monitor;
                hidden && seen && here && !shares(l)
            };
            if running.len() > 1 || running.iter().any(|l| !replaced(l)) {
                let wrong = format!("{monitor} on {device} beside {}", running.len());
                lock(&self.wrong).push(wrong);
            }
            for life in over {
                let gap = lock(&life.ended_at).unwrap().elapsed();
                // An old one may end by itself just as the next one starts.
                let known = running.is_empty() && *lock(&life.killed);
                if gap < ms(500) && (known || shares(life)) {
                    let wrong = format!("{monitor} on {device} {gap:?} after the last one");
                    lock(&self.wrong).push(wrong);
                }
            }
            let starting = *lock(&self.starting);
            sleep(starting).await;
            if let Some(error) = lock(&self.refusals).pop_front() {
                lock(&self.refused).push(Instant::now());
                return Err(error);
            }
            let life = Arc::new(Life {
                monitor: monitor.into(),
                place,
                device,
                args,
                settings,
                started: Instant::now(),
                ended: watch::Sender::new(None),
                ended_at: Mutex::default(),
                killed: Mutex::default(),
                why: lock(&self.why).clone(),
                dying: *lock(&self.dying),
                stage: watch::Sender::new(if hidden && *lock(&self.slow) {
                    Stage::Loading
                } else {
                    Stage::Shown
                }),
                silent: *lock(&self.silent),
                hopeless: *lock(&self.hopeless),
            });
            lock(&self.lives).push(life.clone());
            let panics = lock(&self.panics).take();
            Ok(Box::new(FakePlayer { life, panics }))
        }
    }

    struct Rig {
        dir: TestDir,
        shared: Arc<Shared>,
        host: Arc<FakeHost>,
        players: Players,
        events: broadcast::Receiver<UiEvent>,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            if !std::thread::panicking() {
                assert_eq!(*lock(&self.host.wrong), Vec::<String>::new());
            }
        }
    }

    impl Rig {
        /// Monitors with these ids, as \\.\DISPLAY1 and so on.
        fn new(monitors: &[&str]) -> Rig {
            Rig::on(TestDir::new(), monitors)
        }

        fn on(dir: TestDir, monitors: &[&str]) -> Rig {
            let shared = Shared::new(dir.0.dir.clone());
            let host = Arc::new(FakeHost::default());
            let monitors = monitors.iter().zip(1..).map(|(id, n)| monitor(id, n));
            *lock(&host.monitors) = monitors.collect();
            let engine = dir.0.dir.join("engine");
            fs::create_dir_all(&engine).unwrap();
            *lock(&host.engine) = Some(engine);
            let players = Players::new(shared.clone(), host.clone());
            let events = shared.events.subscribe();
            Rig {
                dir,
                shared,
                host,
                players,
                events,
            }
        }

        fn file(&self, path: &str) -> PathBuf {
            let path = self.dir.0.dir.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "x").unwrap();
            path
        }

        /// An item with that file in it.
        fn item(&self, id: &str, kind: &str, file: &str) -> PathBuf {
            self.file(&format!("{id}/{file}"));
            self.project(id, json!({"type": kind, "file": file}))
        }

        fn preset(&self, id: &str, base: &str) -> PathBuf {
            fs::create_dir_all(self.dir.0.dir.join(id)).unwrap();
            self.project(id, json!({"type": "preset", "dependency": base}))
        }

        fn project(&self, id: &str, project: Value) -> PathBuf {
            let folder = self.dir.0.dir.join(id);
            fs::write(folder.join("project.json"), project.to_string()).unwrap();
            folder
        }

        fn pick(&self, monitor: &str, path: Option<&Path>) {
            self.set(|c| match path {
                Some(path) => drop(c.monitors.insert(monitor.into(), path.into())),
                None => drop(c.monitors.remove(monitor)),
            });
        }

        fn set(&self, change: impl FnOnce(&mut Choice)) {
            Choice::change(&self.shared, change).unwrap();
        }

        /// Changes it, applies that, and gives it a second.
        async fn change(&self, change: impl FnOnce(&mut Choice)) {
            self.set(change);
            self.apply().await;
        }

        async fn apply(&self) {
            self.players.apply().await;
            sleep(secs(1)).await;
        }

        /// Has the monitor play the first one and then load the other, which shows
        /// nothing yet. Gives the players of both.
        async fn replace(&self, monitor: &str, first: &Path, next: &Path) -> [Arc<Life>; 2] {
            *lock(&self.host.slow) = false;
            self.pick(monitor, Some(first));
            self.players.begin().await;
            sleep(secs(1)).await;
            let old = self.last(monitor);
            *lock(&self.host.slow) = true;
            self.pick(monitor, Some(next));
            self.apply().await;
            [old, self.last(monitor)]
        }

        async fn begin(&self) {
            self.players.begin().await;
            sleep(secs(1)).await;
        }

        /// How many were started on that monitor.
        fn starts(&self, monitor: &str) -> usize {
            let lives = lock(&self.host.lives);
            lives.iter().filter(|l| l.monitor == monitor).count()
        }

        fn last(&self, monitor: &str) -> Arc<Life> {
            let lives = lock(&self.host.lives);
            let last = lives.iter().rfind(|l| l.monitor == monitor);
            last.expect("none was started").clone()
        }

        fn running(&self) -> usize {
            lock(&self.host.lives).iter().filter(|l| l.runs()).count()
        }

        /// Ends the player by itself, and tells how many seconds later there
        /// is another. None if there is none for an hour.
        async fn comes_back(&self, monitor: &str, code: i32) -> Option<u64> {
            let last = self.last(monitor);
            assert!(last.runs());
            last.end(Some(code));
            let end = Instant::now();
            while end.elapsed() < HOUR {
                sleep(ms(100)).await;
                let next = self.last(monitor);
                if next.runs() {
                    return Some((next.started - end).as_millis() as u64 / 100 / 10);
                }
            }
            None
        }

        fn state(&self, monitor: &str) -> String {
            let status = self.players.status();
            let one = &status["monitors"][monitor];
            let state = one["state"].as_str().unwrap_or("none").to_string();
            assert_eq!(one["error"].is_string(), state == "failed", "{one}");
            state
        }

        fn error(&self, monitor: &str) -> String {
            assert_eq!(self.state(monitor), "failed");
            let status = self.players.status();
            status["monitors"][monitor]["error"]
                .as_str()
                .unwrap()
                .into()
        }

        fn log(&self) -> String {
            self.dir.text("app.log")
        }
    }

    /// In real time, whether the clock is paused or not.
    async fn until(what: &str, done: impl Fn() -> bool) {
        let begin = std::time::Instant::now();
        while !done() {
            assert!(begin.elapsed() < secs(20), "never {what}");
            std::thread::sleep(ms(1));
            tokio::task::yield_now().await;
        }
    }

    /// The arguments that every player gets here, after its own.
    fn full(own: &[&str], device: u32) -> Vec<String> {
        let device = format!(r"\\.\DISPLAY{device}");
        let all = ["--no-tray", "--monitor", &device];
        own.iter().chain(&all).map(|a| a.to_string()).collect()
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_picked_starts_nothing() {
        let rig = Rig::new(&["a", "b"]);
        rig.file("rain.mp4");
        rig.begin().await;
        rig.apply().await;
        sleep(HOUR).await;
        assert_eq!(lock(&rig.host.lives).len(), 0);
        assert_eq!(rig.players.status(), json!({"monitors": {}}));
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_starts_before_begin() {
        let rig = Rig::new(&["a"]);
        rig.pick("a", Some(&rig.file("rain.mp4")));
        rig.apply().await;
        assert_eq!(rig.starts("a"), 0);
        rig.begin().await;
        assert_eq!(rig.starts("a"), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn one_player_per_monitor() {
        let mut rig = Rig::new(&["a", "b", "c"]);
        let (rain, snow) = (rig.file("rain.mp4"), rig.file("snow.mp4"));
        rig.pick("a", Some(&rain));
        rig.pick("b", Some(&snow));
        rig.begin().await;
        rig.apply().await;
        rig.apply().await;
        assert_eq!(lock(&rig.host.lives).len(), 2);
        assert_eq!(rig.running(), 2);
        for (id, path, device) in [("a", &rain, 1), ("b", &snow, 2)] {
            let path = path.to_str().unwrap();
            assert_eq!(
                rig.last(id).args,
                full(&["run-video", path, "--adapter", ""], device)
            );
        }
        let status = json!({"monitors": {
            "a": {"path": rain, "state": "playing", "error": null},
            "b": {"path": snow, "state": "playing", "error": null},
        }});
        assert_eq!(rig.players.status(), status);

        // Every change was told, and nothing else.
        let mut told = Vec::new();
        while let Ok(event) = rig.events.try_recv() {
            assert_eq!(event.name, "wallpapers-status");
            told.push(event.payload);
        }
        assert_eq!(told.len(), 4, "{told:?}");
        assert_eq!(told.last(), Some(&status));

        let log = rig.log();
        assert!(
            log.contains("wallpaper player started on \\\\.\\DISPLAY1: Video\n"),
            "{log}"
        );

        rig.pick("a", None);
        rig.apply().await;
        assert!(!rig.last("a").runs());
        assert!(rig.last("b").runs());
        assert_eq!(rig.state("a"), "none");
        assert!(rig
            .log()
            .contains(r"wallpaper player on \\.\DISPLAY1 ended (code 1)"));
    }

    #[tokio::test(start_paused = true)]
    async fn arguments_of_each_kind() {
        let rig = Rig::new(&["a"]);
        rig.begin().await;
        let scene = rig.item("1", "scene", "scene.pkg");
        let video = rig.item("2", "video", "rain.mp4");
        let web = rig.item("3", "web", "index.html");
        let live2d = rig.item("4", "live2d", "cat.model3.json");
        let picture = rig.file("sea.png");
        let moving = rig.file("waves.GIF");
        let engine = lock(&rig.host.engine).clone().unwrap();
        let text = |path: &Path| path.to_str().unwrap().to_string();
        let (engine, file) = (text(&engine), text(&video.join("rain.mp4")));

        let quiet = |c: &mut Choice| (c.muted, c.volume, c.fps) = (true, 50, 30);
        let loud = |c: &mut Choice| (c.muted, c.volume, c.fps) = (false, 70, 60);
        let at_zero = |c: &mut Choice| (c.muted, c.volume, c.fps) = (false, 0, 15);
        type Set<'a> = &'a dyn Fn(&mut Choice);
        let cases: [(&Path, Set, String); 14] = [
            (
                &scene,
                &quiet,
                format!(
                    "run-scene|{}|--ready-event||--fps|30|--we-assets|{engine}|--mute",
                    text(&scene)
                ),
            ),
            (
                &scene,
                &loud,
                format!(
                    "run-scene|{}|--ready-event||--fps|60|--we-assets|{engine}|--volume|70",
                    text(&scene)
                ),
            ),
            (
                &scene,
                &at_zero,
                format!(
                    "run-scene|{}|--ready-event||--fps|15|--we-assets|{engine}|--volume|0",
                    text(&scene)
                ),
            ),
            (&video, &quiet, format!("run-video|{file}|--adapter|")),
            (
                &video,
                &loud,
                format!("run-video|{file}|--adapter||--volume|70|--unmute"),
            ),
            (
                &moving,
                &quiet,
                format!("run-video|{}|--ready-event|", text(&moving)),
            ),
            (
                &picture,
                &quiet,
                format!("run-video|{}|--ready-event|", text(&picture)),
            ),
            (
                &picture,
                &loud,
                format!("run-video|{}|--ready-event|", text(&picture)),
            ),
            (
                &web,
                &quiet,
                format!("run-web|{}|--ready-event||--fps|30|--mute", text(&web)),
            ),
            (
                &web,
                &loud,
                format!("run-web|{}|--ready-event||--fps|60", text(&web)),
            ),
            (
                &web,
                &at_zero,
                format!("run-web|{}|--ready-event||--fps|15|--mute", text(&web)),
            ),
            (
                &live2d,
                &quiet,
                format!("run-live2d|{}|--ready-event||--fps|30", text(&live2d)),
            ),
            (
                &live2d,
                &loud,
                format!("run-live2d|{}|--ready-event||--fps|60", text(&live2d)),
            ),
            (
                &live2d,
                &at_zero,
                format!("run-live2d|{}|--ready-event||--fps|15", text(&live2d)),
            ),
        ];
        for (path, set, own) in cases {
            rig.pick("a", Some(path));
            rig.change(set).await;
            let own: Vec<&str> = own.split('|').collect();
            assert_eq!(rig.last("a").args, full(&own, 1));
            assert_eq!(rig.running(), 1);
        }
        for path in [&scene, &picture, &web, &live2d] {
            rig.pick("a", Some(path));
            rig.change(|c| c.pause = true).await;
            let mut want = rig.last("a").args.clone();
            rig.change(|c| c.pause = false).await;
            want.push("--no-pause".into());
            assert_eq!(rig.last("a").args, want);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_look_goes_to_the_player_in_its_settings_and_arguments() {
        let rig = Rig::new(&["a"]);
        let scene = rig.item("1", "scene", "scene.pkg");
        let own = json!({"rain": {"type": "bool", "value": true}});
        let project = json!({"type": "scene", "file": "scene.pkg", "general": {"properties": own}});
        rig.project("1", project);
        let video = rig.file("rain.mp4");
        let look = json!({"own": {"rain": false}, "picture": {"hue": 5, "fit": "fit", "speed": 2}});
        for path in [&scene, &video] {
            rig.set(|c| c.change_look(path, |l| *l = Look::from_json(&look)));
        }
        rig.pick("a", Some(&scene));
        rig.begin().await;
        // What there is of a file is what the look has said to it: see there.
        let file = |path: &Path| {
            let item = look_at(path, Some(path));
            look::read(&item).file(&Look::from_json(&look), false)
        };
        let last = rig.last("a");
        assert!(
            last.settings.contains(r#""rain":false"#),
            "{}",
            last.settings
        );
        assert_eq!(last.settings, file(&scene));
        assert!(!last.args.join(" ").contains("--s"), "{:?}", last.args);

        rig.pick("a", Some(&video));
        rig.apply().await;
        let last = rig.last("a");
        assert_eq!(last.settings, file(&video));
        let (path, at) = (video.to_str().unwrap(), "--adapter");
        let own = ["run-video", path, at, "", "--scale", "fit", "--speed", "2"];
        assert_eq!(last.args, full(&own, 1));

        // Without a look it gets an empty file, so that it doesn't take another.
        rig.change(|c| c.forget_look(&video)).await;
        let last = rig.last("a");
        assert_eq!((rig.starts("a"), last.settings.as_str()), (3, "{}"));
        assert_eq!(last.args, full(&own[..4], 1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_changed_look_starts_only_its_own_player_and_once() {
        let rig = Rig::new(&["a", "b"]);
        let (rain, snow) = (rig.file("rain.mp4"), rig.file("snow.mp4"));
        rig.pick("a", Some(&rain));
        rig.pick("b", Some(&snow));
        *lock(&rig.host.starting) = secs(3);
        rig.players.begin().await;
        let hue = |hue: u32| {
            let look = Look::from_json(&json!({"picture": {"hue": hue}}));
            rig.set(|c| c.change_look(&rain, |l| *l = look));
        };
        // While the first one still starts.
        for n in 1..=20 {
            hue(n);
            rig.players.apply().await;
            sleep(ms(50)).await;
        }
        assert_eq!(rig.starts("a"), 0);
        sleep(secs(20)).await;
        assert_eq!((rig.starts("a"), rig.starts("b")), (2, 1));
        assert!(rig.last("a").settings.contains(r#""hue":20"#));
        // The same once more is no change.
        hue(20);
        rig.apply().await;
        sleep(secs(20)).await;
        assert_eq!((rig.starts("a"), rig.running()), (2, 2));
    }

    /// Steam updates a wallpaper while it plays.
    #[tokio::test(start_paused = true)]
    async fn a_look_that_came_with_an_update_starts_the_player_again() {
        let rig = Rig::new(&["a"]);
        let page = rig.item("1", "web", "index.html");
        let project = |own: Value| {
            let general = json!({ "properties": own });
            rig.project(
                "1",
                json!({"type": "web", "file": "index.html", "general": general}),
            );
        };
        project(json!({"rain": {"type": "slider", "value": 1, "max": 5}}));
        let own = |own: &Value| Look::from_json(&json!({ "own": own }));
        // What it can't have any more is no reason.
        rig.set(|c| c.change_look(&page, |l| *l = own(&json!({"gone": 1}))));
        rig.pick("a", Some(&page));
        rig.begin().await;
        rig.apply().await;
        assert_eq!(
            (rig.starts("a"), rig.last("a").settings.as_str()),
            (1, "{}")
        );

        project(json!({"rain": {"type": "slider", "value": 1, "max": 9},
            "snow": {"type": "bool", "value": false}}));
        rig.apply().await;
        assert_eq!(rig.starts("a"), 1);
        for (starts, look, there) in [
            (2, json!({"gone": 1, "snow": true}), r#"{"snow":true}"#),
            (3, json!({"gone": 1, "rain": 8}), r#"{"rain":8}"#),
        ] {
            rig.change(|c| c.change_look(&page, |l| *l = own(&look)))
                .await;
            assert_eq!(rig.starts("a"), starts);
            let last = rig.last("a");
            assert!(last.settings.contains(there), "{}", last.settings);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn only_a_scene_that_pauses_is_told_to_free_its_memory() {
        let rig = Rig::new(&["a", "b"]);
        rig.pick("a", Some(&rig.item("1", "scene", "scene.pkg")));
        rig.pick("b", Some(&rig.item("2", "web", "index.html")));
        rig.begin().await;
        assert_eq!(rig.last("a").settings, "{}");
        rig.change(|c| c.free_memory = true).await;
        assert_eq!(rig.last("a").settings, r#"{"pause_free_memory":true}"#);
        rig.change(|c| c.pause = false).await;
        assert_eq!(rig.last("a").settings, "{}");
        rig.change(|c| c.free_memory = false).await;
        // The page started again only for `pause`.
        assert_eq!((rig.starts("a"), rig.starts("b")), (3, 2));
        assert_eq!(rig.last("b").settings, "{}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_changed_look_is_a_new_try_for_a_failed_one() {
        let rig = Rig::new(&["a"]);
        let rain = rig.file("rain.mp4");
        rig.pick("a", Some(&rain));
        rig.begin().await;
        while rig.state("a") != "failed" {
            rig.last("a").end(Some(1));
            sleep(secs(11)).await;
        }
        let before = rig.starts("a");
        rig.apply().await;
        assert_eq!((rig.starts("a"), rig.state("a")), (before, "failed".into()));
        let look = Look::from_json(&json!({"picture": {"hue": 5}}));
        rig.change(|c| c.change_look(&rain, |l| *l = look)).await;
        assert_eq!(
            (rig.starts("a"), rig.state("a")),
            (before + 1, "playing".into())
        );
    }

    #[tokio::test(start_paused = true)]
    async fn scenes_are_drawn_on_the_card_of_the_monitor() {
        let rig = Rig::new(&["a"]);
        rig.begin().await;
        let scene = rig.item("1", "scene", "scene.pkg");
        for (path, choosy) in [
            (scene, true),
            (rig.preset("10", "1"), true),
            (rig.item("4", "live2d", "cat.model3.json"), true),
            (rig.item("2", "video", "rain.mp4"), false),
            (rig.item("3", "web", "index.html"), false),
            (rig.file("sea.png"), false),
            (rig.file("waves.gif"), false),
        ] {
            *lock(&rig.host.monitors) = vec![on_card("a", 1, Some(false))];
            rig.pick("a", Some(&path));
            rig.apply().await;
            let saving = rig.last("a").args.clone();
            let of_card = ["--high-perf", "--presentation"];
            assert!(!saving.iter().any(|a| of_card.contains(&a.as_str())));

            *lock(&rig.host.monitors) = vec![on_card("a", 1, Some(true))];
            rig.apply().await;
            let mut args = rig.last("a").args.clone();
            if choosy {
                let at = args.iter().position(|a| a == "--high-perf");
                args.remove(at.unwrap_or_else(|| panic!("no --high-perf: {args:?}")));
            }
            assert_eq!(args, saving);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn each_monitor_has_its_own_card_and_may_get_another() {
        let rig = Rig::new(&[]);
        let scene = rig.item("1", "scene", "scene.pkg");
        let cards = |a, b| {
            *lock(&rig.host.monitors) = vec![on_card("a", 1, a), on_card("b", 2, b)];
        };
        let told = |id: &str| rig.last(id).args.contains(&"--high-perf".to_string());
        let starts = || (rig.starts("a"), rig.starts("b"));
        rig.pick("a", Some(&scene));
        rig.pick("b", Some(&scene));
        cards(Some(true), Some(false));
        rig.begin().await;
        assert_eq!((told("a"), told("b")), (true, false));
        for said in [
            "1: Scene, with --high-perf",
            "2: Scene, without --high-perf",
        ] {
            let line = format!("player started on \\\\.\\DISPLAY{said}\n");
            assert!(rig.log().contains(&line), "{}", rig.log());
        }

        rig.players.monitors_changed().await;
        sleep(secs(1)).await;
        assert_eq!(starts(), (1, 1));
        cards(Some(true), Some(true));
        rig.players.monitors_changed().await;
        sleep(secs(1)).await;
        assert_eq!((told("a"), told("b")), (true, true));
        assert_eq!((starts(), rig.running()), ((1, 2), 2));

        // One that has failed doesn't start all over because of that: a player
        // that crashes the graphics driver may cause it.
        while rig.comes_back("b", 7).await.is_some() {}
        let before = starts();
        cards(Some(true), Some(false));
        rig.apply().await;
        assert_eq!((rig.state("b").as_str(), starts()), ("failed", before));
    }

    #[tokio::test(start_paused = true)]
    async fn what_was_known_of_a_card_stays_while_it_is_unknown() {
        let rig = Rig::new(&[]);
        let scene = rig.item("1", "scene", "scene.pkg");
        let now = |device, a| {
            *lock(&rig.host.monitors) = vec![on_card("a", device, a), on_card("b", 2, None)];
        };
        let told = |id: &str| rig.last(id).args.contains(&"--high-perf".to_string());
        let starts = || (rig.starts("a"), rig.starts("b"));
        rig.pick("a", Some(&scene));
        rig.pick("b", Some(&scene));
        now(1, Some(true));
        rig.begin().await;
        assert_eq!((told("a"), told("b")), (true, false));

        now(1, None);
        rig.players.monitors_changed().await;
        sleep(secs(1)).await;
        rig.change(|c| (c.muted, c.volume) = (true, 20)).await;
        assert_eq!((told("a"), starts()), (true, (1, 1)));
        // Another change starts it again, still with what was known.
        rig.change(|c| c.fps = 15).await;
        assert_eq!((told("a"), told("b"), starts()), (true, false, (2, 2)));

        now(1, Some(false));
        rig.apply().await;
        rig.apply().await;
        assert_eq!((told("a"), starts()), (false, (3, 2)));

        // At another device it may hang on another card.
        now(1, Some(true));
        rig.apply().await;
        assert!(told("a"));
        now(3, None);
        rig.apply().await;
        assert_eq!((told("a"), starts()), (false, (5, 2)));
    }

    #[tokio::test(start_paused = true)]
    async fn an_unknown_card_is_only_told_in_the_log() {
        let rig = Rig::new(&[]);
        *lock(&rig.host.monitors) = vec![on_card("a", 1, None)];
        rig.begin().await;
        let unknown = r"can't tell the graphics card of \\.\DISPLAY1";
        rig.pick("a", Some(&rig.file("rain.mp4")));
        rig.apply().await;
        assert!(!rig.log().contains(unknown), "{}", rig.log());
        rig.pick("a", Some(&rig.item("1", "scene", "scene.pkg")));
        rig.apply().await;
        rig.apply().await;
        assert_eq!((rig.state("a").as_str(), rig.starts("a")), ("playing", 2));
        assert!(!rig.last("a").args.contains(&"--high-perf".into()));
        assert_eq!(rig.log().matches(unknown).count(), 1, "{}", rig.log());
    }

    #[tokio::test(start_paused = true)]
    async fn a_preset_is_played_through_its_base() {
        let rig = Rig::new(&["a"]);
        rig.begin().await;
        for (base, kind, file) in [
            ("1", "scene", "scene.pkg"),
            ("2", "web", "index.html"),
            ("3", "video", "rain.mp4"),
        ] {
            let base_path = rig.item(base, kind, file);
            let preset = rig.preset(&format!("{base}0"), base);
            rig.pick("a", Some(&base_path));
            rig.apply().await;
            let of_base = rig.last("a").args.clone();
            while rig.comes_back("a", 7).await.is_some() {}
            rig.pick("a", Some(&preset));
            rig.apply().await;
            let mut args = rig.last("a").args.clone();
            // It is another wallpaper, even if the player gets the same.
            assert_eq!(rig.state("a"), "playing");
            assert_eq!(rig.players.status()["monitors"]["a"]["path"], json!(preset));
            if kind != "video" {
                let at = args.iter().position(|a| a == "--preset-dir").unwrap();
                args.remove(at);
                assert_eq!(args.remove(at), preset.to_str().unwrap());
            }
            assert_eq!(args, of_base);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_log_has_the_number_of_a_workshop_item_only() {
        let rig = Rig::new(&["a"]);
        rig.begin().await;
        let workshop = |id: &str| format!("steamapps/workshop/content/431960/{id}");
        rig.item(&workshop("1"), "scene", "scene.pkg");
        for path in [
            rig.item(&workshop("2"), "web", "index.html"),
            rig.preset(&workshop("3"), "1"),
            rig.item(&workshop("My copy"), "live2d", "cat.model3.json"),
            rig.item("4", "scene", "scene.pkg"),
        ] {
            rig.pick("a", Some(&path));
            rig.apply().await;
        }
        let log = rig.log();
        for said in [
            "Web, Workshop 2",
            "Scene, Workshop 3, without --high-perf",
            "Live2d, without --high-perf",
            "Scene, without --high-perf",
        ] {
            let line = format!("started on \\\\.\\DISPLAY1: {said}\n");
            assert!(log.contains(&line), "{log}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn it_plays_once_its_first_picture_is_there() {
        let mut rig = Rig::new(&["a"]);
        rig.begin().await;
        *lock(&rig.host.slow) = true;
        rig.pick("a", Some(&rig.item("1", "scene", "scene.pkg")));
        rig.apply().await;
        while rig.events.try_recv().is_ok() {}
        // Whatever happens until then: it is still the same start.
        rig.apply().await;
        rig.players.monitors_changed().await;
        sleep(secs(60)).await;
        assert_eq!((rig.state("a").as_str(), rig.starts("a")), ("waiting", 1));
        assert!(rig.events.try_recv().is_err());
        rig.last("a").stage.send_replace(Stage::Shown);
        sleep(ms(10)).await;
        assert_eq!((rig.state("a").as_str(), rig.starts("a")), ("playing", 1));
        rig.apply().await;
        assert_eq!((rig.state("a").as_str(), rig.starts("a")), ("playing", 1));

        // One that ends before is started again, like any other.
        assert_eq!(rig.comes_back("a", 1).await, Some(2));
        assert_eq!(rig.state("a"), "waiting");
        rig.pick("a", None);
        rig.apply().await;
        assert_eq!((rig.state("a").as_str(), rig.running()), ("none", 0));
    }

    #[tokio::test(start_paused = true)]
    async fn one_that_ends_without_a_picture_has_failed_however_long_it_took() {
        let rig = Rig::new(&["a"]);
        rig.begin().await;
        *lock(&rig.host.slow) = true;
        rig.pick("a", Some(&rig.item("1", "scene", "scene.pkg")));
        rig.apply().await;
        for pause in [Some(2), Some(10), None] {
            // Longer than a quick end takes, and than a long run.
            sleep(secs(700)).await;
            assert_eq!(rig.state("a"), "waiting");
            assert_eq!(rig.comes_back("a", 7).await, pause);
        }
        assert_eq!((rig.state("a").as_str(), rig.starts("a")), ("failed", 3));

        // Its picture may come just as it ends.
        rig.players.retry("a").await;
        sleep(secs(40)).await;
        rig.last("a").stage.send_replace(Stage::Shown);
        assert_eq!(rig.comes_back("a", 7).await, Some(2));
    }

    #[tokio::test(start_paused = true)]
    async fn one_that_never_shows_anything_has_failed_at_once() {
        let rig = Rig::new(&["a"]);
        rig.begin().await;
        (*lock(&rig.host.slow), *lock(&rig.host.hopeless)) = (true, true);
        *lock(&rig.host.why) = Some("Can't draw it.".into());
        rig.pick("a", Some(&rig.item("1", "scene", "scene.pkg")));
        rig.apply().await;
        // Longer than a quick end takes.
        sleep(secs(200)).await;
        assert_eq!(rig.comes_back("a", 1).await, None);
        assert_eq!(
            (rig.error("a").as_str(), rig.starts("a")),
            ("Can't draw it.", 1)
        );
        rig.players.retry("a").await;
        sleep(secs(1)).await;
        assert_eq!((rig.state("a").as_str(), rig.starts("a")), ("waiting", 2));
        rig.last("a").stage.send_replace(Stage::Shown);
        sleep(secs(1)).await;
        assert_eq!(rig.state("a"), "playing");
    }

    #[tokio::test(start_paused = true)]
    async fn a_program_never_starts() {
        let rig = Rig::new(&["a"]);
        rig.begin().await;
        rig.item("1", "application", "game.exe");
        for path in [
            rig.file("game.exe"),
            rig.item("2", "application", "game.exe"),
            rig.item("3", "video", "game.exe"),
            rig.preset("4", "1"),
        ] {
            rig.pick("a", Some(&path));
            rig.apply().await;
            assert!(rig.error("a").contains("is a program"));
        }
        let odd = rig.item("5", "hologram", "a.mp4");
        rig.pick("a", Some(&odd));
        rig.apply().await;
        assert!(rig.error("a").contains("can't play this kind"));
        sleep(HOUR).await;
        assert_eq!(rig.starts("a"), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn only_what_changed_starts_again() {
        let rig = Rig::new(&["a", "b"]);
        rig.pick("a", Some(&rig.item("1", "web", "index.html")));
        rig.pick("b", Some(&rig.file("rain.mp4")));
        rig.begin().await;
        let starts = || (rig.starts("a"), rig.starts("b"));
        assert_eq!(starts(), (1, 1));
        rig.apply().await;
        assert_eq!(starts(), (1, 1));
        rig.change(|c| c.fps = 60).await; // no matter to a video
        assert_eq!(starts(), (2, 1));
        rig.change(|c| c.volume = 80).await; // no matter without sound
        assert_eq!(starts(), (2, 1));
        rig.change(|c| c.muted = false).await;
        assert_eq!(starts(), (3, 2));
        rig.change(|c| c.volume = 60).await; // no matter to a web page
        assert_eq!(starts(), (3, 3));
        rig.pick("b", Some(&rig.file("snow.mp4")));
        rig.apply().await;
        assert_eq!(starts(), (3, 4));
        rig.pick("b", Some(&rig.file("sea.png")));
        rig.apply().await;
        rig.change(|c| c.volume = 40).await; // nor to a picture
        rig.change(|c| c.muted = true).await;
        assert_eq!(starts(), (4, 5));
        assert_eq!(rig.running(), 2);
    }

    /// The monitors whose player has sound.
    fn heard(rig: &Rig) -> Vec<String> {
        let lives = lock(&rig.host.lives);
        let heard = lives.iter().filter(|l| l.runs());
        let heard = heard.filter(|l| l.args.iter().any(|a| a == "--unmute"));
        let mut heard: Vec<_> = heard.map(|l| l.monitor.clone()).collect();
        heard.sort();
        heard
    }

    #[tokio::test(start_paused = true)]
    async fn one_wallpaper_on_two_monitors_is_heard_once() {
        let rig = Rig::new(&["b", "a", "c"]);
        let all = lock(&rig.host.monitors).clone();
        // The same Workshop item in two Steam libraries is the same one too.
        let item = |library: &str| {
            let id = format!("{library}/steamapps/workshop/content/431960/1");
            rig.item(&id, "video", "rain.mp4")
        };
        rig.pick("a", Some(&item("One")));
        rig.pick("b", Some(&item("Two")));
        rig.pick("c", Some(&item("One")));
        rig.set(|c| c.muted = false);
        rig.begin().await;
        // The primary one, wherever it is in the list.
        assert_eq!((heard(&rig), rig.running()), (vec!["b".into()], 3));
        rig.apply().await;
        let starts = |id| rig.starts(id);
        assert_eq!((starts("a"), starts("b"), starts("c")), (1, 1, 1));

        // It is unplugged, and comes back.
        *lock(&rig.host.monitors) = all[1..].to_vec();
        rig.apply().await;
        assert_eq!((heard(&rig), rig.running()), (vec!["a".into()], 2));
        assert_eq!((starts("a"), starts("c")), (2, 1));
        *lock(&rig.host.monitors) = all;
        rig.apply().await;
        assert_eq!((heard(&rig), rig.running()), (vec!["b".into()], 3));

        // Another wallpaper there: both have their sound.
        rig.pick("b", Some(&rig.file("snow.mp4")));
        rig.apply().await;
        assert_eq!(heard(&rig), ["a", "b"]);
        rig.change(|c| c.muted = true).await;
        assert_eq!((heard(&rig).len(), rig.running()), (0, 3));
    }

    #[tokio::test(start_paused = true)]
    async fn when_the_one_with_the_sound_fails_another_has_it() {
        let rig = Rig::new(&["a", "b"]);
        let rain = rig.file("rain.mp4");
        rig.pick("a", Some(&rain));
        rig.pick("b", Some(&rain));
        rig.set(|c| c.muted = false);
        rig.begin().await;
        assert_eq!(heard(&rig), ["a"]);
        while rig.comes_back("a", 7).await.is_some() {}
        assert_eq!((rig.state("a").as_str(), rig.starts("a")), ("failed", 3));
        assert_eq!((heard(&rig), rig.starts("b")), (vec!["b".into()], 2));
        rig.apply().await;
        assert_eq!((rig.starts("a"), rig.starts("b")), (3, 2));
        // Tried again, it is the primary one that has it.
        rig.players.retry("a").await;
        sleep(secs(1)).await;
        assert_eq!((heard(&rig), rig.running()), (vec!["a".into()], 2));

        // Both fail, one after the other. Nothing goes round in circles then.
        while rig.comes_back("a", 7).await.is_some() {}
        while rig.comes_back("b", 7).await.is_some() {}
        let starts = (rig.starts("a"), rig.starts("b"));
        for _ in 0..5 {
            rig.apply().await;
            sleep(HOUR).await;
        }
        assert_eq!((rig.starts("a"), rig.starts("b")), starts);
        assert_eq!(
            (rig.state("a"), rig.state("b")),
            ("failed".into(), "failed".into())
        );
    }

    #[tokio::test(start_paused = true)]
    async fn half_a_second_from_one_player_to_the_next() {
        let rig = Rig::new(&["a"]);
        *lock(&rig.host.dying) = ms(300);
        rig.pick("a", Some(&rig.file("rain.mp4")));
        rig.begin().await;
        let first = rig.last("a");
        let change = Instant::now();
        rig.change(|c| c.pause = false).await;
        let ended = lock(&first.ended_at).unwrap();
        assert_eq!((ended - change).as_millis() / 10, 30);
        assert_eq!((rig.last("a").started - ended).as_millis() / 10, 50);

        // The same if nothing was picked for a moment.
        let second = rig.last("a");
        rig.pick("a", None);
        rig.players.apply().await;
        sleep(ms(400)).await;
        assert!(!second.runs());
        rig.pick("a", Some(&rig.file("rain.mp4")));
        rig.apply().await;
        let ended = lock(&second.ended_at).unwrap();
        assert_eq!((rig.last("a").started - ended).as_millis() / 10, 50);
    }

    #[tokio::test(start_paused = true)]
    async fn a_player_that_ends_is_started_again_later() {
        let rig = Rig::new(&["a"]);
        rig.pick("a", Some(&rig.file("rain.mp4")));
        rig.begin().await;
        for pause in [2, 10, 60, 60, 60] {
            sleep(secs(31)).await;
            assert_eq!(rig.comes_back("a", 0).await, Some(pause));
        }
        // A long run, and it begins with the short pause again.
        sleep(secs(601)).await;
        assert_eq!(rig.comes_back("a", 0).await, Some(2));
        sleep(secs(31)).await;
        assert_eq!(rig.comes_back("a", 0).await, Some(10));
        assert_eq!(rig.state("a"), "playing");
        let log = rig.log();
        assert!(
            log.contains(r"wallpaper player on \\.\DISPLAY1 ended by itself (code 0)"),
            "{log}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_apply_does_not_cut_the_pause_short() {
        let rig = Rig::new(&["a"]);
        rig.pick("a", Some(&rig.file("rain.mp4")));
        rig.begin().await;
        sleep(secs(31)).await;
        assert_eq!(rig.comes_back("a", 0).await, Some(2));
        rig.last("a").end(Some(0));
        for _ in 0..9 {
            rig.apply().await;
        }
        assert_eq!((rig.state("a").as_str(), rig.running()), ("waiting", 0));
        sleep(secs(2)).await;
        assert_eq!((rig.state("a").as_str(), rig.running()), ("playing", 1));
        // A change does: it is another try.
        rig.last("a").end(Some(0));
        rig.change(|c| c.pause = false).await;
        assert_eq!(rig.running(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn three_quick_ends_in_a_row_are_a_failure() {
        let rig = Rig::new(&["a"]);
        rig.pick("a", Some(&rig.file("rain.mp4")));
        rig.begin().await;
        // Two, and a longer run between them and the next two.
        assert_eq!(rig.comes_back("a", 7).await, Some(2));
        assert_eq!(rig.comes_back("a", 7).await, Some(10));
        sleep(secs(31)).await;
        assert_eq!(rig.comes_back("a", 7).await, Some(60));
        sleep(secs(28)).await;
        assert_eq!(rig.comes_back("a", 7).await, Some(60));
        assert_eq!(rig.comes_back("a", 7).await, Some(60));
        assert_eq!(rig.comes_back("a", 7).await, None);
        let error = "The wallpaper player stopped (code 7).";
        assert_eq!(rig.error("a"), error);
        assert!(rig
            .log()
            .contains(&format!(r"wallpaper on \\.\DISPLAY1 failed: {error}")));

        // Nothing has changed for a video.
        let starts = rig.starts("a");
        rig.apply().await;
        rig.change(|c| c.fps = 60).await;
        sleep(HOUR).await;
        assert_eq!(rig.starts("a"), starts);
        assert_eq!(rig.error("a"), error);

        // With a change it has three tries again.
        *lock(&rig.host.why) = Some("It has no codec for this.".into());
        rig.change(|c| c.pause = false).await;
        assert_eq!(rig.state("a"), "playing");
        assert_eq!(rig.comes_back("a", 7).await, Some(2));
        assert_eq!(rig.comes_back("a", 7).await, Some(10));
        assert_eq!(rig.comes_back("a", 7).await, None);
        assert_eq!(rig.error("a"), "It has no codec for this.");

        rig.pick("a", Some(&rig.file("snow.mp4")));
        rig.apply().await;
        assert_eq!(rig.state("a"), "playing");
    }

    #[tokio::test(start_paused = true)]
    async fn ends_of_our_own_are_no_failure() {
        let rig = Rig::new(&["a"]);
        let rain = rig.file("rain.mp4");
        rig.pick("a", Some(&rain));
        rig.begin().await;
        assert_eq!(rig.comes_back("a", 7).await, Some(2));
        assert_eq!(rig.comes_back("a", 7).await, Some(10));
        // Gone and back again, after a second each time.
        for _ in 0..5 {
            let monitors = std::mem::take(&mut *lock(&rig.host.monitors));
            rig.apply().await;
            assert_eq!((rig.state("a").as_str(), rig.running()), ("waiting", 0));
            *lock(&rig.host.monitors) = monitors;
            rig.apply().await;
            assert_eq!((rig.state("a").as_str(), rig.running()), ("playing", 1));
        }
        assert_eq!(rig.comes_back("a", 7).await, None);
        assert_eq!(rig.state("a"), "failed");
        // Stopped and picked again, the user wants another try.
        rig.pick("a", None);
        rig.apply().await;
        rig.pick("a", Some(&rain));
        rig.apply().await;
        assert_eq!(rig.state("a"), "playing");
    }

    #[tokio::test(start_paused = true)]
    async fn three_failed_starts_are_a_failure() {
        let rig = Rig::new(&["a"]);
        rig.pick("a", Some(&rig.file("rain.mp4")));
        let refusals = ["one", "two", "three"].map(|e| HostError::Failed(e.into()));
        *lock(&rig.host.refusals) = refusals.into();
        let begin = Instant::now();
        rig.begin().await;
        assert_eq!(rig.state("a"), "waiting");
        sleep(HOUR).await;
        let at = lock(&rig.host.refused).clone();
        let at: Vec<u64> = at.iter().map(|at| (*at - begin).as_secs()).collect();
        assert_eq!(at, [0, 2, 12]);
        assert_eq!((rig.error("a").as_str(), rig.starts("a")), ("three", 0));
        assert!(rig
            .log()
            .contains(r"wallpaper player on \\.\DISPLAY1 didn't start: one"));
        rig.change(|c| c.pause = false).await;
        assert_eq!(rig.state("a"), "playing");
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_monitor_can_be_tried_again() {
        let rig = Rig::new(&["a", "b"]);
        let rain = rig.file("rain.mp4");
        rig.pick("a", Some(&rain));
        rig.begin().await;
        while rig.comes_back("a", 7).await.is_some() {}
        for tries in 0..2 {
            assert_eq!(rig.state("a"), "failed", "{tries}");
            rig.players.retry("a").await;
            sleep(ms(10)).await;
            assert_eq!(rig.state("a"), "playing");
            // With fresh counts.
            assert_eq!(rig.comes_back("a", 7).await, Some(2));
            assert_eq!(rig.comes_back("a", 7).await, Some(10));
            assert_eq!(rig.comes_back("a", 7).await, None);
        }

        // In a pause it starts at once, but not before the half second is over.
        rig.players.retry("a").await;
        sleep(secs(31)).await;
        assert_eq!(rig.comes_back("a", 0).await, Some(2));
        let last = rig.last("a");
        last.end(Some(0));
        sleep(ms(100)).await;
        rig.players.retry("a").await;
        sleep(ms(900)).await;
        let ended = lock(&last.ended_at).unwrap();
        assert_eq!((rig.last("a").started - ended).as_millis() / 10, 50);

        // What is still broken fails again. Others are not touched.
        fs::remove_file(&rain).unwrap();
        while rig.comes_back("a", 7).await.is_some() {}
        rig.players.retry("a").await;
        rig.players.retry("b").await;
        rig.players.retry("nowhere").await;
        sleep(secs(1)).await;
        assert_eq!(rig.error("a"), "This one is gone, or its drive is.");
        assert_eq!((rig.state("b").as_str(), rig.running()), ("none", 0));
    }

    #[tokio::test(start_paused = true)]
    async fn changed_monitors_give_a_failed_one_another_try() {
        let rig = Rig::new(&["a", "b"]);
        rig.pick("a", Some(&rig.file("rain.mp4")));
        rig.pick("b", Some(&rig.file("snow.mp4")));
        rig.begin().await;
        let fail = async || {
            assert_eq!(rig.comes_back("a", 7).await, Some(2));
            assert_eq!(rig.comes_back("a", 7).await, Some(10));
            rig.last("a").end(Some(7));
            sleep(secs(1)).await;
            assert_eq!(rig.state("a"), "failed");
        };
        fail().await;
        sleep(HOUR).await;
        assert_eq!(rig.starts("a"), 3);
        rig.players.monitors_changed().await;
        sleep(secs(1)).await;
        assert_eq!(rig.state("a"), "playing");

        // The same when it was unplugged and is back.
        rig.last("a").end(Some(7));
        sleep(secs(1)).await;
        assert_eq!(rig.state("a"), "failed");
        let last = lock(&rig.host.monitors).remove(0);
        rig.players.monitors_changed().await;
        sleep(HOUR).await;
        assert_eq!(rig.state("a"), "waiting");
        lock(&rig.host.monitors).push(last);
        rig.players.monitors_changed().await;
        sleep(secs(1)).await;
        assert_eq!(rig.state("a"), "playing");
        // What plays goes on.
        assert_eq!(rig.starts("b"), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn changed_monitors_say_nothing_new_of_a_deleted_one() {
        let rig = Rig::new(&["a"]);
        let rain = rig.file("rain.mp4");
        rig.pick("a", Some(&rain));
        fs::remove_file(&rain).unwrap();
        rig.begin().await;
        assert_eq!(rig.state("a"), "failed");
        let told = rig.events.len();
        for _ in 0..3 {
            sleep(HOUR).await;
            rig.players.monitors_changed().await;
        }
        assert_eq!(rig.events.len(), told);
        // It is back, and has all its tries.
        rig.file("rain.mp4");
        rig.players.monitors_changed().await;
        sleep(secs(1)).await;
        assert_eq!(rig.comes_back("a", 7).await, Some(2));
        assert_eq!(rig.comes_back("a", 7).await, Some(10));
    }

    #[tokio::test(start_paused = true)]
    async fn a_change_soon_after_a_failure_is_not_forgotten() {
        let rig = Rig::new(&["a"]);
        rig.pick("a", Some(&rig.file("rain.mp4")));
        rig.begin().await;
        let fail = async || {
            rig.last("a").end(Some(7));
            sleep(secs(1)).await;
            assert_eq!(rig.state("a"), "failed");
        };
        assert_eq!(rig.comes_back("a", 7).await, Some(2));
        assert_eq!(rig.comes_back("a", 7).await, Some(10));
        fail().await;
        // One try, and a longer wait for the next one each time.
        for (wait, starts) in [(60, 4), (600, 5), (3600, 6), (3600, 7)] {
            sleep(secs(wait / 2)).await;
            rig.players.monitors_changed().await;
            sleep(secs(wait / 2 - 5)).await;
            assert_eq!(
                (rig.state("a"), rig.starts("a")),
                ("failed".into(), starts - 1)
            );
            sleep(secs(5)).await;
            assert_eq!(
                (rig.state("a"), rig.starts("a")),
                ("playing".into(), starts)
            );
            fail().await;
        }
        // From the beginning after the user's own try, and after a long run.
        for long_run in [false, true] {
            if long_run {
                rig.players.monitors_changed().await;
                sleep(2 * HOUR).await;
            } else {
                rig.players.retry("a").await;
                sleep(secs(1)).await;
            }
            while rig.state("a") != "failed" {
                assert_eq!(rig.state("a"), "playing");
                rig.last("a").end(Some(7));
                sleep(secs(61)).await;
            }
            rig.players.monitors_changed().await;
            sleep(secs(1)).await;
            assert_eq!(rig.state("a"), "playing");
            fail().await;
        }
    }

    /// Each player ends after that time, and the monitors change with it, as by a
    /// crash of the graphics driver.
    async fn crashes(rig: &Rig, after: Duration, time: Duration) {
        let begin = Instant::now();
        while begin.elapsed() < time {
            for id in ["a", "b"] {
                let last = lock(&rig.host.lives)
                    .iter()
                    .rfind(|l| l.monitor == id)
                    .cloned();
                let last = last.filter(|l| l.runs() && l.started.elapsed() >= after);
                if let Some(last) = last {
                    last.end(Some(7));
                    let players = rig.players.clone();
                    tokio::spawn(async move {
                        sleep(secs(2)).await;
                        players.monitors_changed().await;
                    });
                }
            }
            sleep(ms(500)).await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn two_players_that_change_the_monitors_do_not_go_on_for_ever() {
        let rig = Rig::new(&["a", "b"]);
        rig.pick("a", Some(&rig.file("rain.mp4")));
        rig.begin().await;
        crashes(&rig, secs(20), secs(65)).await;
        rig.pick("b", Some(&rig.file("snow.mp4")));
        rig.players.apply().await;
        crashes(&rig, secs(20), HOUR).await;
        let starts = |rig: &Rig| (rig.starts("a"), rig.starts("b"));
        // Three at first, then one after a minute and one after ten.
        assert_eq!(starts(&rig), (5, 5));
        crashes(&rig, secs(20), 5 * HOUR).await;
        let (a, b) = starts(&rig);
        assert!(a <= 10 && b <= 10, "{a} and {b}");
    }

    #[tokio::test(start_paused = true)]
    async fn the_sound_comes_back_with_the_one_that_had_it() {
        let rig = Rig::new(&["a", "b"]);
        let rain = rig.file("rain.mp4");
        rig.pick("a", Some(&rain));
        rig.pick("b", Some(&rain));
        rig.set(|c| c.muted = false);
        rig.begin().await;
        while rig.comes_back("a", 7).await.is_some() {}
        assert_eq!(heard(&rig), ["b"]);
        rig.players.monitors_changed().await;
        sleep(secs(2)).await;
        assert_eq!((heard(&rig), rig.running()), (vec!["a".into()], 2));
        assert_eq!(rig.starts("a"), 4);
    }

    #[tokio::test(start_paused = true)]
    async fn a_player_that_changes_the_monitors_is_given_up_too() {
        let rig = Rig::new(&["a"]);
        rig.pick("a", Some(&rig.file("rain.mp4")));
        rig.begin().await;
        crashes(&rig, ms(0), HOUR).await;
        assert_eq!((rig.state("a").as_str(), rig.starts("a")), ("failed", 5));
    }

    #[tokio::test(start_paused = true)]
    async fn a_retry_leaves_what_plays() {
        let rig = Rig::new(&["a", "b"]);
        rig.pick("a", Some(&rig.file("rain.mp4")));
        rig.pick("b", Some(&rig.file("snow.mp4")));
        rig.begin().await;
        assert_eq!(rig.comes_back("a", 7).await, Some(2));
        assert_eq!(rig.comes_back("a", 7).await, Some(10));
        rig.players.retry("a").await;
        sleep(secs(1)).await;
        assert_eq!((rig.starts("a"), rig.starts("b")), (3, 1));
        // It is over with that: the next quick end is the third all the same.
        assert_eq!(rig.comes_back("a", 7).await, None);
        // It applies as well.
        rig.pick("b", None);
        rig.players.retry("b").await;
        sleep(secs(1)).await;
        assert_eq!((rig.state("b").as_str(), rig.running()), ("none", 0));
    }

    #[tokio::test(start_paused = true)]
    async fn a_retry_is_not_lost_among_applies() {
        let rig = Rig::new(&["a"]);
        rig.pick("a", Some(&rig.file("rain.mp4")));
        let refusals = ["one", "two", "three"].map(|e| HostError::Failed(e.into()));
        *lock(&rig.host.refusals) = refusals.into();
        *lock(&rig.host.starting) = secs(5);
        rig.begin().await;
        while lock(&rig.host.refused).len() < 2 {
            sleep(ms(100)).await;
        }
        // The third start is under way, so all of these are seen after it.
        sleep(secs(11)).await;
        assert_eq!(lock(&rig.host.refused).len(), 2);
        tokio::join!(
            rig.players.apply(),
            rig.players.retry("a"),
            rig.players.apply()
        );
        sleep(secs(10)).await;
        assert_eq!(lock(&rig.host.refused).len(), 3);
        assert_eq!(rig.state("a"), "playing");
    }

    #[tokio::test(start_paused = true)]
    async fn a_panic_does_not_end_a_monitor_for_good() {
        for place in ["engine", "start", "wait", "kill"] {
            let rig = Rig::new(&["a", "b"]);
            rig.pick("b", Some(&rig.item("1", "web", "index.html")));
            rig.set(|c| c.muted = false);
            rig.begin().await;
            *lock(&rig.host.panics) = Some(place);
            rig.pick("a", Some(&rig.file("rain.mp4")));
            // Only the new one looks and starts.
            rig.players.apply().await;
            sleep(ms(100)).await;
            if place == "kill" {
                rig.change(|c| c.volume = 80).await;
            }
            assert!(rig.error("a").contains("RGB Studio"), "{place}");
            assert_eq!((rig.state("b").as_str(), rig.running()), ("playing", 1));
            let log = rig.log();
            assert!(log.contains(&format!("a fault in {place}")), "{log}");
            rig.apply().await;
            assert_eq!(rig.state("a"), "playing", "{place}");
            assert_eq!((rig.starts("b"), rig.running()), (1, 2));
            rig.players.stop().await;
            assert_eq!(rig.running(), 0);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_panic_while_unpicking_leaves_nothing_that_plays() {
        let rig = Rig::new(&["a"]);
        rig.pick("a", Some(&rig.file("rain.mp4")));
        *lock(&rig.host.panics) = Some("kill");
        rig.begin().await;
        assert_eq!(rig.state("a"), "playing");
        rig.pick("a", None);
        rig.apply().await;
        assert!(rig.log().contains("a fault in kill"));
        assert_eq!(rig.players.status(), json!({"monitors": {}}));
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_new_plays_while_a_drive_does_not_answer() {
        for how in ["changed", "ended", "ended for the third time"] {
            let rig = Rig::new(&["a"]);
            rig.pick("a", Some(&rig.file("rain.mp4")));
            rig.begin().await;
            if how == "ended for the third time" {
                assert_eq!(rig.comes_back("a", 7).await, Some(2));
                assert_eq!(rig.comes_back("a", 7).await, Some(10));
            }
            assert_eq!(rig.state("a"), "playing");
            let (answer, looking) = mpsc::channel();
            *lock(&rig.host.looking) = Some(looking);
            if how == "changed" {
                rig.set(|c| c.pause = false);
                rig.players.apply().await;
            } else {
                rig.last("a").end(Some(7));
            }
            until("the look", || lock(&rig.host.looking).is_none()).await;
            // What played before a change goes on.
            assert_eq!(rig.running(), usize::from(how == "changed"));
            assert_eq!(
                (rig.state("a").as_str(), rig.starts("a") % 2),
                ("waiting", 1)
            );
            drop(answer);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn one_monitor_failing_leaves_the_other() {
        let rig = Rig::new(&["a", "b"]);
        rig.pick("a", Some(&rig.file("rain.mp4")));
        rig.pick("b", Some(&rig.file("snow.mp4")));
        rig.begin().await;
        while rig.comes_back("a", 7).await.is_some() {}
        assert_eq!(rig.state("a"), "failed");
        assert_eq!((rig.state("b").as_str(), rig.starts("b")), ("playing", 1));
        assert_eq!(rig.comes_back("b", 7).await, Some(2));
    }

    #[tokio::test(start_paused = true)]
    async fn a_missing_monitor_is_waited_for_and_gets_its_wallpaper_back() {
        let rig = Rig::new(&["a"]);
        let (rain, snow) = (rig.file("rain.mp4"), rig.file("snow.mp4"));
        rig.pick("a", Some(&rain));
        rig.pick("b", Some(&snow));
        rig.begin().await;
        assert_eq!(rig.state("b"), "waiting");
        lock(&rig.host.monitors).push(monitor("b", 2));
        rig.apply().await;
        assert_eq!(rig.state("b"), "playing");
        let first = rig.last("b");
        lock(&rig.host.monitors).pop();
        rig.apply().await;
        assert!(!first.runs());
        assert_eq!(rig.state("b"), "waiting");
        sleep(HOUR).await;
        assert_eq!(rig.starts("b"), 1);
        lock(&rig.host.monitors).push(monitor("b", 2));
        rig.apply().await;
        assert_eq!(rig.last("b").args, first.args);
        assert_eq!((rig.starts("a"), rig.starts("b")), (1, 2));
    }

    #[tokio::test(start_paused = true)]
    async fn the_same_monitor_under_another_device_name() {
        let rig = Rig::new(&["a"]);
        rig.pick("a", Some(&rig.file("rain.mp4")));
        rig.begin().await;
        *lock(&rig.host.monitors) = vec![monitor("new", 1), monitor("a", 3)];
        rig.apply().await;
        assert_eq!(rig.last("a").device, r"\\.\DISPLAY3");
        assert_eq!((rig.starts("a"), rig.running()), (2, 1));
        assert_eq!(rig.starts("new"), 0);
    }

    /// The fake host tells if two are on one of them, here as everywhere.
    #[tokio::test(start_paused = true)]
    async fn monitors_that_swap_their_names_never_have_two() {
        let rig = Rig::new(&["a", "b"]);
        let slow = rig.file("slow.mp4");
        *lock(&rig.host.dying) = secs(5);
        rig.pick("a", Some(&slow));
        rig.begin().await;
        *lock(&rig.host.dying) = Duration::ZERO;
        rig.pick("b", Some(&rig.file("rain.mp4")));
        rig.apply().await;
        *lock(&rig.host.monitors) = vec![monitor("a", 2), monitor("b", 1)];
        rig.apply().await;
        // b waits for a's player to be gone.
        assert_eq!((rig.state("b").as_str(), rig.starts("b")), ("waiting", 1));
        sleep(secs(6)).await;
        assert_eq!(rig.last("a").device, r"\\.\DISPLAY2");
        assert_eq!(rig.last("b").device, r"\\.\DISPLAY1");
        assert_eq!(rig.running(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn waits_for_the_desktop() {
        let rig = Rig::new(&["a"]);
        rig.pick("a", Some(&rig.file("rain.mp4")));
        *lock(&rig.host.refusals) = (0..10).map(|_| HostError::NotYet).collect();
        let begin = Instant::now();
        rig.begin().await;
        for _ in 0..9 {
            assert_eq!(rig.state("a"), "waiting");
            sleep(secs(2)).await;
        }
        assert_eq!(rig.starts("a"), 0);
        sleep(secs(2)).await;
        assert_eq!(rig.state("a"), "playing");
        let at = lock(&rig.host.refused).clone();
        let at: Vec<u64> = at.iter().map(|at| (*at - begin).as_secs()).collect();
        assert_eq!(at, (0..10).map(|n| n * 2).collect::<Vec<_>>());
        // None of them counted.
        assert_eq!(rig.comes_back("a", 7).await, Some(2));
        assert_eq!(rig.comes_back("a", 7).await, Some(10));
        assert_eq!(rig.comes_back("a", 7).await, None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_deleted_item_is_a_failure_with_its_reason() {
        let rig = Rig::new(&["a", "b"]);
        let item = rig.item("1", "video", "rain.mp4");
        rig.pick("a", Some(&item));
        rig.pick("b", Some(&rig.file("snow.mp4")));
        rig.begin().await;
        fs::remove_dir_all(&item).unwrap();
        assert_eq!(rig.comes_back("a", 0).await, None);
        assert_eq!(rig.error("a"), "This one is gone, or its drive is.");
        rig.apply().await;
        assert_eq!((rig.starts("a"), rig.starts("b")), (1, 1));

        // Half of it is there again, then all of it.
        fs::create_dir(&item).unwrap();
        rig.project("1", json!({"type": "video", "file": "rain.mp4"}));
        rig.apply().await;
        assert_eq!(rig.error("a"), "A part of this one is missing.");
        sleep(HOUR).await;
        rig.file("1/rain.mp4");
        rig.apply().await;
        assert_eq!((rig.state("a").as_str(), rig.starts("a")), ("playing", 2));

        // A scene without the engine.
        *lock(&rig.host.engine) = None;
        rig.pick("a", Some(&rig.item("2", "scene", "scene.pkg")));
        rig.apply().await;
        assert!(rig.error("a").contains("Needs Wallpaper Engine"));
        let log = rig.log();
        let gone = log.matches("DISPLAY1 failed: This one is gone").count();
        assert_eq!(gone, 1, "{log}");
    }

    #[tokio::test(start_paused = true)]
    async fn not_at_startup_if_switched_off() {
        let dir = TestDir::new();
        let picked = json!({"wallpapers": {
            "monitors": {"a": dir.0.dir.join("rain.mp4")}, "atStartup": false, "later": 1
        }});
        dir.put(SETTINGS, &picked.to_string());
        let rig = Rig::on(dir, &["a"]);
        let rain = rig.file("rain.mp4");
        rig.begin().await;
        rig.apply().await;
        assert_eq!(rig.starts("a"), 0);
        let saved = rig.dir.0.read(SETTINGS);
        assert_eq!(saved["wallpapers"]["monitors"], json!({}));
        assert_eq!(saved["wallpapers"]["later"], 1);
        // What is picked from now on plays.
        rig.pick("a", Some(&rain));
        rig.apply().await;
        assert_eq!(rig.starts("a"), 1);
    }

    /// The file of the last time, which couldn't be read when the app started.
    fn unread(at_startup: bool) -> (Rig, String) {
        let dir = TestDir::new();
        dir.block(SETTINGS);
        let rig = Rig::on(dir, &["a", "b"]);
        let file = json!({"wallpapers": {
            "monitors": {"a": rig.file("rain.mp4")}, "atStartup": at_startup, "later": 1
        }});
        (rig, file.to_string())
    }

    #[tokio::test(start_paused = true)]
    async fn settings_that_can_be_read_at_the_begin_count() {
        for at_startup in [true, false] {
            let (rig, file) = unread(at_startup);
            rig.dir.unblock(SETTINGS, &file);
            rig.begin().await;
            assert_eq!(rig.starts("a"), usize::from(at_startup));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn not_at_startup_also_if_that_is_read_later() {
        for read_before in [true, false] {
            let (rig, file) = unread(false);
            rig.begin().await;
            rig.dir.unblock(SETTINGS, &file);
            if read_before {
                let theme = json!({"theme": "light"});
                rig.shared.update_settings(theme.as_object().unwrap());
                rig.apply().await;
            }
            // Only what the user picks now is there.
            rig.pick("b", Some(&rig.file("snow.mp4")));
            rig.apply().await;
            assert_eq!((rig.starts("a"), rig.starts("b")), (0, 1));
            let saved = rig.dir.0.read(SETTINGS);
            let monitors = saved["wallpapers"]["monitors"].as_object().unwrap();
            assert_eq!(monitors.keys().collect::<Vec<_>>(), ["b"]);
            assert_eq!(saved["wallpapers"]["later"], 1);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn stop_ends_all_and_nothing_comes_back() {
        let rig = Rig::new(&["a", "b", "c", "d"]);
        *lock(&rig.host.dying) = ms(700);
        for id in ["a", "b", "c", "gone"] {
            rig.pick(id, Some(&rig.file(&format!("{id}.mp4"))));
        }
        rig.begin().await;
        assert_eq!(rig.running(), 3);
        // One is in its pause, and one just starting.
        rig.last("b").end(Some(0));
        *lock(&rig.host.starting) = secs(3);
        rig.pick("d", Some(&rig.file("d.mp4")));
        rig.players.apply().await;
        sleep(ms(100)).await;

        let begin = Instant::now();
        let (first, second) = (rig.players.clone(), rig.players.clone());
        tokio::join!(
            async {
                first.stop().await;
                assert_eq!(rig.running(), 0);
            },
            async {
                second.stop().await;
                assert_eq!(rig.running(), 0);
            },
        );
        // As long as the start and its end took, and no longer.
        assert_eq!(begin.elapsed().as_millis() / 100, 36);
        let starts = lock(&rig.host.lives).len();
        assert_eq!(rig.players.status(), json!({"monitors": {}}));
        rig.change(|c| c.volume = 80).await;
        rig.players.begin().await;
        rig.players.stop().await;
        sleep(HOUR).await;
        assert_eq!(lock(&rig.host.lives).len(), starts);
        // The choice stays for the next start of the app.
        assert_eq!(Choice::saved(&rig.shared).monitors.len(), 5);
    }

    #[tokio::test]
    async fn a_slow_apply_does_not_undo_a_later_one() {
        let rig = Rig::new(&["a"]);
        let (rain, snow) = (rig.file("rain.mp4"), rig.file("snow.mp4"));
        rig.players.begin().await;
        *lock(&rig.host.listing) = ms(100);
        rig.pick("a", Some(&snow));
        let first = async { rig.players.apply().await };
        let second = async {
            sleep(ms(20)).await;
            rig.pick("a", Some(&rain));
            rig.players.apply().await;
        };
        tokio::join!(first, second);
        let wish = lock(&rig.players.0.wishes).keepers["a"]
            .wish
            .borrow()
            .clone();
        assert_eq!(wish.unwrap().path, rain);
        until("the later one plays", || {
            rig.running() == 1 && rig.last("a").args[1] == rain.to_str().unwrap()
        })
        .await;
    }

    /// With real threads and no paused clock.
    #[test]
    fn stop_does_not_wait_for_a_drive() {
        let rig = Rig::new(&["a"]);
        rig.pick("a", Some(&rig.file("rain.mp4")));
        // Before the look at the item, the host is asked for the engine.
        let stuck = lock(&rig.host.engine);
        let stopped = std::thread::scope(|s| {
            let stop = s.spawn(|| {
                let mut runtime = tokio::runtime::Builder::new_multi_thread();
                let runtime = runtime.enable_time().build().unwrap();
                runtime.block_on(async {
                    rig.players.begin().await;
                    sleep(ms(50)).await;
                    rig.players.stop().await;
                });
                runtime.shutdown_background();
            });
            let begin = std::time::Instant::now();
            while !stop.is_finished() && begin.elapsed() < secs(5) {
                std::thread::sleep(ms(5));
            }
            let stopped = stop.is_finished();
            drop(stuck);
            stopped
        });
        assert!(stopped);
        assert_eq!(rig.starts("a"), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn the_last_of_many_changes_wins() {
        let rig = Rig::new(&["a"]);
        *lock(&rig.host.starting) = secs(1);
        *lock(&rig.host.dying) = ms(200);
        let files: Vec<PathBuf> = (0..40).map(|n| rig.file(&format!("{n}.mp4"))).collect();
        rig.begin().await;
        let mut applies = Vec::new();
        for (n, file) in files.iter().enumerate() {
            rig.pick("a", (n % 5 != 3).then_some(file.as_path()));
            let players = rig.players.clone();
            applies.push(tokio::spawn(async move { players.apply().await }));
            sleep(ms(n as u64 * 37 % 400)).await;
        }
        for apply in applies {
            apply.await.unwrap();
        }
        sleep(secs(5)).await;
        assert_eq!(rig.running(), 1);
        assert_eq!(rig.last("a").args[1], files[39].to_str().unwrap());
        assert_eq!(rig.state("a"), "playing");
        // What was no longer wanted when its turn came wasn't started at all.
        assert!(rig.starts("a") < 15, "{}", rig.starts("a"));
    }

    /// With real threads and no paused clock.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_stop_among_many_changes_leaves_nothing() {
        for _ in 0..20 {
            let rig = Rig::new(&["a", "b"]);
            let files = [rig.file("rain.mp4"), rig.file("snow.mp4")];
            rig.pick("b", Some(&files[0]));
            rig.players.begin().await;
            let mut applies = Vec::new();
            for n in 0..6 {
                rig.pick("a", Some(&files[n % 2]));
                let players = rig.players.clone();
                applies.push(tokio::spawn(async move { players.apply().await }));
            }
            rig.players.stop().await;
            assert_eq!(rig.running(), 0);
            for apply in applies {
                apply.await.unwrap();
            }
            tokio::task::yield_now().await;
            assert_eq!(rig.running(), 0);
        }
    }

    // ---------- one replaces another ----------

    const FIRST: Place = Place {
        files: 0,
        browser: 0,
    };

    #[tokio::test(start_paused = true)]
    async fn the_old_one_stays_until_the_next_one_shows_its_first_picture() {
        let rig = Rig::new(&["a"]);
        let scene = rig.item("1", "scene", "scene.pkg");
        let own = json!({"rain": {"type": "bool", "value": true}});
        let project = json!({"type": "scene", "file": "scene.pkg", "general": {"properties": own}});
        rig.project("1", project);
        rig.pick("a", Some(&scene));
        rig.begin().await;
        *lock(&rig.host.slow) = true;
        let (page, sea) = (rig.item("2", "web", "index.html"), rig.file("sea.png"));
        let waves = rig.file("waves.gif");
        let cat = rig.item("3", "live2d", "cat.model3.json");
        let look = Look::from_json(&json!({"own": {"rain": false}}));
        type Change<'a> = Box<dyn FnOnce(&mut Choice) + 'a>;
        let show = |path: &PathBuf| -> Change {
            let path = path.clone();
            Box::new(move |c| drop(c.monitors.insert("a".into(), path)))
        };
        let changes: [(&str, Change); 10] = [
            ("fps", Box::new(|c| c.fps = 15)),
            ("mute", Box::new(|c| c.muted = false)),
            ("volume", Box::new(|c| c.volume = 80)),
            ("pause", Box::new(|c| c.pause = false)),
            ("look", Box::new(|c| c.change_look(&scene, |l| *l = look))),
            ("page", show(&page)),
            ("picture", show(&sea)),
            ("GIF", show(&waves)),
            ("Live2D", show(&cat)),
            ("scene", show(&scene)),
        ];
        let replaced = async |what: &str, old: Arc<Life>| {
            for _ in 0..2 {
                let new = rig.last("a");
                assert!(old.runs() && new.runs(), "{what}");
                assert_eq!(
                    (rig.running(), rig.state("a").as_str()),
                    (2, "waiting"),
                    "{what}"
                );
                assert_eq!(old.place.files + new.place.files, 1);
                sleep(secs(60)).await;
            }
            let new = rig.last("a");
            let shown = Instant::now();
            new.stage.send_replace(Stage::Shown);
            sleep(ms(10)).await;
            assert_eq!(
                (rig.running(), rig.state("a").as_str()),
                (1, "playing"),
                "{what}"
            );
            assert!(new.runs());
            assert!(lock(&old.ended_at).unwrap() - shown < ms(5), "{what}");
        };
        let mut starts = 1;
        for (what, change) in changes {
            let old = rig.last("a");
            rig.change(change).await;
            starts += 1;
            assert_eq!(rig.starts("a"), starts, "{what}");
            replaced(what, old).await;
        }
        let old = rig.last("a");
        *lock(&rig.host.monitors) = vec![on_card("a", 1, Some(true))];
        rig.apply().await;
        replaced("graphics card", old).await;
        assert_eq!(rig.starts("a"), starts + 1);
        let log = rig.log();
        let last: Vec<_> = log.lines().rev().take(2).collect();
        assert!(last[1].contains("started on") && last[0].ends_with("DISPLAY1 ended (code 1)"));
    }

    #[tokio::test(start_paused = true)]
    async fn what_a_player_has_is_in_use_until_it_has_ended() {
        let rig = Rig::new(&["a"]);
        *lock(&rig.host.dying) = ms(300);
        let scene = rig.item("1", "scene", "scene.pkg");
        let base = rig.item("2", "scene", "scene.pkg");
        let look = rig.preset("3", "2");
        let uses = |item: &Path| {
            let all = rig.players.in_use();
            all.iter().any(|path| path.starts_with(item))
        };
        assert!(!uses(&scene));
        let [_, next] = rig.replace("a", &scene, &look).await;
        // The old one is still seen. The next one plays what the preset is based on.
        assert_eq!(rig.running(), 2);
        assert!(uses(&scene) && uses(&base) && uses(&look));
        next.stage.send_replace(Stage::Shown);
        sleep(ms(200)).await;
        assert!(uses(&scene), "it still ends");
        sleep(ms(200)).await;
        assert!(!uses(&scene) && uses(&base) && uses(&look));

        rig.pick("a", None);
        rig.players.apply().await;
        sleep(ms(200)).await;
        assert!(uses(&base) && uses(&look), "it still ends");
        sleep(ms(200)).await;
        assert_eq!(rig.players.in_use(), Vec::<PathBuf>::new());

        // Also what is only to be shown, and what couldn't be.
        rig.pick("a", Some(&rig.dir.0.dir.join("none")));
        rig.apply().await;
        assert_eq!(rig.state("a"), "failed");
        assert_eq!(rig.players.in_use(), [rig.dir.0.dir.join("none")]);
    }

    /// mpv can stop for good in a window that is hidden at first.
    #[tokio::test(start_paused = true)]
    async fn before_a_video_the_old_one_ends() {
        let rig = Rig::new(&["a"]);
        *lock(&rig.host.dying) = ms(300);
        let scene = rig.item("1", "scene", "scene.pkg");
        let [old, video] = rig.replace("a", &scene, &rig.file("rain.mp4")).await;
        let ended = lock(&old.ended_at).unwrap();
        assert_eq!((video.started - ended).as_millis() / 10, 50);
        assert_eq!((video.place, rig.running()), (FIRST, 1));

        // A video itself can wait for the next one.
        video.stage.send_replace(Stage::Shown);
        rig.pick("a", Some(&scene));
        rig.apply().await;
        assert!(video.runs() && rig.last("a").runs() && rig.running() == 2);
        rig.last("a").stage.send_replace(Stage::Shown);
        sleep(secs(1)).await;
        assert_eq!((video.runs(), rig.state("a").as_str()), (false, "playing"));
    }

    /// A page always has the first folder, where it finds what it has stored. Pictures
    /// and GIFs are shown by a browser too, but store nothing: they get the one that is
    /// free. The fake host tells of two that share one, also if the second comes too
    /// soon.
    #[tokio::test(start_paused = true)]
    async fn only_a_page_ends_the_browser_before_it() {
        let rig = Rig::new(&["a"]);
        *lock(&rig.host.dying) = ms(300);
        let page = rig.item("1", "web", "a.html");
        let other = rig.item("2", "web", "b.html");
        let scene = rig.item("3", "scene", "scene.pkg");
        let picture = |name: &str| rig.file(&format!("{name}.png"));
        let (sea, sky) = (picture("sea"), picture("sky"));
        let waves = rig.file("waves.gif");
        rig.pick("a", Some(&page));
        rig.begin().await;
        assert_eq!(rig.last("a").place, FIRST);
        *lock(&rig.host.slow) = true;
        // What comes next, whether the one before it stays, and which folder it gets.
        let steps = [
            ("page to page", &other, false, Some(0)),
            ("page to picture", &sea, true, Some(1)),
            ("picture in the second to page", &page, true, Some(0)),
            ("page to scene", &scene, true, None),
            ("scene to picture", &sea, true, Some(0)),
            ("picture in the first to page", &page, false, Some(0)),
            ("page to GIF", &waves, true, Some(1)),
            ("GIF to scene", &scene, true, None),
            ("scene to GIF", &waves, true, Some(0)),
            ("GIF to picture", &sea, true, Some(1)),
            ("picture to picture", &sky, true, Some(0)),
            ("a second time", &sea, true, Some(1)),
            ("a third time", &sky, true, Some(0)),
            ("a fourth time", &sea, true, Some(1)),
            ("to a page after all that", &other, true, Some(0)),
        ];
        for (what, path, stays, folder) in steps {
            let old = rig.last("a");
            rig.pick("a", Some(path));
            rig.apply().await;
            let new = rig.last("a");
            assert_eq!((old.runs(), new.runs()), (stays, true), "{what}");
            assert!(new.args[1].starts_with(path.to_str().unwrap()), "{what}");
            assert_eq!(rig.state("a"), "waiting", "{what}");
            if let Some(folder) = folder {
                assert_eq!(new.place.browser, folder, "{what}");
            }
            if !stays {
                let gap = new.started - lock(&old.ended_at).unwrap();
                assert_eq!((gap.as_millis() / 10, new.place), (50, FIRST), "{what}");
            }
            new.stage.send_replace(Stage::Shown);
            sleep(secs(1)).await;
            assert_eq!((rig.running(), rig.state("a").as_str()), (1, "playing"));
        }

        // A changed one too.
        let old = rig.last("a");
        rig.change(|c| c.fps = 15).await;
        assert!(!old.runs() && rig.last("a").place == FIRST);
        rig.last("a").stage.send_replace(Stage::Shown);
        rig.pick("a", Some(&sea));
        rig.apply().await;
        rig.last("a").stage.send_replace(Stage::Shown);
        sleep(secs(1)).await;
        let old = rig.last("a");
        rig.change(|c| c.pause = false).await;
        assert!(old.runs() && rig.last("a").place.browser == 1 - old.place.browser);
    }

    /// Those that load and are changed again don't count: the folder is chosen by the
    /// one that can be seen.
    #[tokio::test(start_paused = true)]
    async fn a_folder_is_chosen_by_the_one_that_stays() {
        let rig = Rig::new(&["a"]);
        *lock(&rig.host.dying) = ms(300);
        let (page, other) = (
            rig.item("1", "web", "a.html"),
            rig.item("2", "web", "b.html"),
        );
        let scene = rig.item("3", "scene", "scene.pkg");
        let (sea, sky) = (rig.file("sea.png"), rig.file("sky.png"));
        let load = async |path: &PathBuf| {
            rig.pick("a", Some(path));
            rig.apply().await;
            rig.last("a")
        };
        // Over a scene, all have the first one, half a second after the last.
        let [old, _] = rig.replace("a", &scene, &page).await;
        for path in [&sea, &other, &sky, &page] {
            assert_eq!(load(path).await.place.browser, 0);
            assert!(old.runs() && rig.running() == 2);
        }
        // Over a page, pictures have the second one.
        rig.last("a").stage.send_replace(Stage::Shown);
        sleep(secs(1)).await;
        let old = rig.last("a");
        for path in [&sea, &sky, &sea] {
            assert_eq!(load(path).await.place.browser, 1);
            assert!(old.runs() && rig.running() == 2);
        }
        // If a page is wanted after all, both of them end.
        let loading = rig.last("a");
        rig.pick("a", Some(&other));
        rig.players.apply().await;
        sleep(secs(2)).await;
        assert!(!old.runs() && !loading.runs());
        assert_eq!((rig.running(), rig.last("a").place), (1, FIRST));
    }

    #[tokio::test(start_paused = true)]
    async fn mute_is_at_once() {
        let mute = |c: &mut Choice| c.muted = true;
        let to_zero = |c: &mut Choice| c.volume = 0;
        type Set<'a> = &'a dyn Fn(&mut Choice);
        let ways: [(&str, Set); 2] = [("mute", &mute), ("volume 0", &to_zero)];
        for (way, set) in ways {
            // Also if the wallpaper is on a drive that doesn't answer.
            let rig = Rig::new(&["a"]);
            let scene = rig.item("1", "scene", "scene.pkg");
            rig.pick("a", Some(&scene));
            rig.set(|c| c.muted = false);
            rig.begin().await;
            let old = rig.last("a");
            let (answer, looking) = mpsc::channel();
            *lock(&rig.host.looking) = Some(looking);
            *lock(&rig.host.slow) = true;
            rig.set(set);
            rig.players.apply().await;
            until("the look", || lock(&rig.host.looking).is_none()).await;
            assert!(!old.runs(), "{way}");
            drop(answer);
            sleep(secs(1)).await;
            assert_eq!((rig.running(), rig.last("a").place), (1, FIRST), "{way}");

            // While the next one loads: with sound, and without any of its own.
            let (page, sea) = (rig.item("2", "web", "a.html"), rig.file("sea.png"));
            for (next, starts) in [(&page, 3), (&sea, 2)] {
                let rig = Rig::new(&["a"]);
                rig.set(|c| (c.muted, c.volume) = (false, 40));
                let [old, new] = rig.replace("a", &scene, next).await;
                assert!(old.runs() && new.runs(), "{way}");
                // Louder or not, that can wait.
                rig.change(|c| c.volume = 70).await;
                assert!(old.runs() && rig.running() == 2, "{way}");
                rig.set(set);
                rig.players.apply().await;
                sleep(ms(10)).await;
                assert!(!old.runs(), "{way}");
                sleep(secs(1)).await;
                assert_eq!((rig.running(), rig.starts("a")), (1, starts), "{way}");
                assert_eq!(rig.state("a"), "waiting", "{way}");
            }
        }

        // One that isn't heard can stay.
        let rig = Rig::new(&["a"]);
        let scene = rig.item("1", "scene", "scene.pkg");
        let [old, _] = rig.replace("a", &scene, &rig.file("sea.png")).await;
        rig.change(|c| c.volume = 0).await;
        assert!(old.runs() && rig.running() == 2);
    }

    #[tokio::test(start_paused = true)]
    async fn if_the_next_one_comes_to_nothing_the_old_one_ends_too() {
        let failed = |why: &str| HostError::Failed(why.into());
        for how in [
            "refused",
            "no desktop",
            "ended",
            "given up",
            "gone",
            "no program",
        ] {
            let rig = Rig::new(&["a"]);
            let (scene, next) = (
                rig.item("1", "scene", "scene.pkg"),
                rig.item("2", "web", "a.html"),
            );
            let game = rig.item("3", "application", "game.exe");
            rig.pick("a", Some(&scene));
            rig.begin().await;
            let old = rig.last("a");
            (*lock(&rig.host.slow), *lock(&rig.host.hopeless)) = (true, how == "given up");
            *lock(&rig.host.why) = Some("Can't draw it.".into());
            match how {
                "refused" => lock(&rig.host.refusals).push_back(failed("No.")),
                "no desktop" => lock(&rig.host.refusals).push_back(HostError::NotYet),
                "gone" => fs::remove_dir_all(&next).unwrap(),
                _ => {}
            }
            rig.pick("a", Some(if how == "no program" { &game } else { &next }));
            rig.players.apply().await;
            sleep(ms(300)).await;
            if matches!(how, "ended" | "given up") {
                // However long it took.
                sleep(secs(100)).await;
                assert!(old.runs() && rig.running() == 2, "{how}");
                rig.last("a").end(Some(7));
                sleep(ms(10)).await;
            }
            assert_eq!(rig.running(), 0, "{how}");
            match how {
                "gone" => assert!(rig.error("a").contains("is gone")),
                "no program" => assert!(rig.error("a").contains("is a program")),
                _ => {
                    assert_eq!(rig.state("a"), "waiting", "{how}");
                    sleep(secs(3)).await;
                    let next = rig.last("a");
                    assert_eq!((rig.running(), next.place), (1, FIRST), "{how}");
                    assert!(next.runs() && !old.runs(), "{how}");
                }
            }
        }
    }

    /// Two may be too much for a graphics card, and each makes the other slower.
    #[tokio::test(start_paused = true)]
    async fn what_came_to_nothing_beside_the_old_one_is_tried_alone() {
        let hows = ["refused", "given up", "ended"];
        for (how, works) in hows.iter().flat_map(|how| [(*how, true), (*how, false)]) {
            let case = format!("{how}, works alone: {works}");
            let rig = Rig::new(&["a"]);
            let scene = rig.item("1", "scene", "scene.pkg");
            let next = rig.item("2", "scene", "scene.pkg");
            *lock(&rig.host.why) = Some("Can't draw it.".into());
            let refuse = |times: usize| {
                let error = || HostError::Failed("Can't draw it.".into());
                lock(&rig.host.refusals).extend((0..times).map(|_| error()));
            };
            rig.pick("a", Some(&scene));
            rig.begin().await;
            let old = rig.last("a");
            (*lock(&rig.host.slow), *lock(&rig.host.hopeless)) = (true, how == "given up");
            if how == "refused" {
                refuse(if works { 1 } else { 4 });
            }
            rig.pick("a", Some(&next));
            rig.players.apply().await;
            sleep(ms(100)).await;
            if how != "refused" {
                sleep(secs(200)).await;
                assert!(old.runs() && rig.running() == 2, "{case}");
                rig.last("a").end(Some(7));
                sleep(ms(100)).await;
            }
            assert_eq!(
                (rig.running(), rig.state("a").as_str()),
                (0, "waiting"),
                "{case}"
            );
            assert!(!old.runs(), "{case}");
            if works {
                *lock(&rig.host.hopeless) = false;
            }
            sleep(ms(500)).await;
            if works || how != "refused" {
                // Not later, as nothing has gone wrong yet.
                let alone = rig.last("a");
                assert!(alone.runs() && rig.running() == 1, "{case}");
                let gap = alone.started - lock(&old.ended_at).unwrap();
                assert_eq!((gap.as_millis() / 10, alone.place), (50, FIRST), "{case}");
                assert_eq!(rig.state("a"), "waiting", "{case}");
            }
            if works {
                rig.last("a").stage.send_replace(Stage::Shown);
                sleep(secs(1)).await;
                assert_eq!(rig.state("a"), "playing", "{case}");
                // The next change is one like any other.
                let old = rig.last("a");
                rig.change(|c| c.fps = 15).await;
                assert!(old.runs() && rig.last("a").runs() && rig.running() == 2);
                rig.last("a").stage.send_replace(Stage::Shown);
                sleep(secs(1)).await;
                assert_eq!((rig.running(), rig.state("a").as_str()), (1, "playing"));
                continue;
            }
            // As for one that was alone from the start.
            match how {
                "refused" => {
                    sleep(secs(20)).await;
                    let tries = lock(&rig.host.refused).clone();
                    let gaps: Vec<_> = tries.windows(2).map(|t| (t[1] - t[0]).as_secs()).collect();
                    assert_eq!(gaps, [0, 2, 10], "{case}");
                }
                "given up" => assert_eq!(rig.comes_back("a", 7).await, None),
                _ => {
                    assert_eq!(rig.comes_back("a", 7).await, Some(2));
                    assert_eq!(rig.comes_back("a", 7).await, Some(10));
                    assert_eq!(rig.comes_back("a", 7).await, None);
                }
            }
            assert_eq!(rig.error("a"), "Can't draw it.", "{case}");
            let starts = rig.starts("a");
            sleep(HOUR).await;
            assert_eq!((rig.running(), rig.starts("a")), (0, starts), "{case}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_or_a_change_may_come_before_it_is_tried_alone() {
        // While the old one ends, before the next start, and while that one loads.
        for after in [100, 500, 2000] {
            for how in ["stop", "unpicked", "changed"] {
                let case = format!("{how} after {after} ms");
                let rig = Rig::new(&["a"]);
                (*lock(&rig.host.dying), *lock(&rig.host.hopeless)) = (ms(300), true);
                let scene = rig.item("1", "scene", "scene.pkg");
                let next = rig.item("2", "scene", "scene.pkg");
                let [old, new] = rig.replace("a", &scene, &next).await;
                assert!(old.runs());
                new.end(Some(7));
                sleep(ms(after)).await;
                assert_eq!(old.runs(), after == 100, "{case}");
                assert_eq!(rig.starts("a"), if after == 2000 { 3 } else { 2 }, "{case}");
                match how {
                    "stop" => rig.players.stop().await,
                    "unpicked" => rig.pick("a", None),
                    _ => rig.pick("a", Some(&rig.item("3", "scene", "scene.pkg"))),
                }
                rig.players.apply().await;
                sleep(secs(2)).await;
                if how != "changed" {
                    let starts = rig.starts("a");
                    sleep(HOUR).await;
                    assert_eq!((rig.running(), rig.starts("a")), (0, starts), "{case}");
                    assert_eq!(rig.state("a"), "none", "{case}");
                    continue;
                }
                // It is alone from the start, so what happens to it counts.
                assert!(rig.last("a").runs() && rig.running() == 1, "{case}");
                assert_eq!(rig.comes_back("a", 7).await, None, "{case}");
                assert_eq!(rig.state("a"), "failed", "{case}");
            }
        }
    }

    /// A start can take half a minute.
    #[tokio::test(start_paused = true)]
    async fn mute_and_stop_do_not_wait_for_a_start() {
        let kinds = [
            "mute",
            "volume 0",
            "stop",
            "unpicked",
            "unplugged",
            "device",
            "volume",
            "another",
        ];
        for how in kinds {
            let rig = Rig::new(&["a"]);
            rig.pick("a", Some(&rig.item("1", "scene", "scene.pkg")));
            rig.set(|c| (c.muted, c.volume) = (false, 40));
            rig.begin().await;
            let old = rig.last("a");
            *lock(&rig.host.starting) = secs(20);
            rig.pick("a", Some(&rig.item("2", "web", "a.html")));
            rig.apply().await;
            assert!(old.runs() && rig.running() == 1);
            let mut stop = None;
            match how {
                "mute" => rig.set(|c| c.muted = true),
                "volume 0" => rig.set(|c| c.volume = 0),
                "stop" => {
                    let players = rig.players.clone();
                    stop = Some(tokio::spawn(async move { players.stop().await }));
                }
                "unpicked" => rig.pick("a", None),
                "unplugged" => lock(&rig.host.monitors).clear(),
                "device" => *lock(&rig.host.monitors) = vec![monitor("a", 3)],
                "volume" => rig.set(|c| c.volume = 70),
                _ => rig.pick("a", Some(&rig.file("sea.png"))),
            }
            if stop.is_none() {
                rig.players.apply().await;
            }
            sleep(ms(10)).await;
            let stays = matches!(how, "volume" | "another");
            assert_eq!(old.runs(), stays, "{how}");
            sleep(secs(60)).await;
            assert!(!old.runs(), "{how}");
            let (running, state) = match how {
                "stop" | "unpicked" => (0, "none"),
                "unplugged" => (0, "waiting"),
                _ => (1, "playing"),
            };
            assert_eq!(
                (rig.running(), rig.state("a").as_str()),
                (running, state),
                "{how}"
            );
            let last = rig.last("a");
            let has = |what: &str| last.args.iter().any(|arg| arg.ends_with(what));
            match how {
                "mute" | "volume 0" => assert!(has("--mute")),
                "device" => assert!(has("DISPLAY3")),
                "another" => assert!(has("sea.png")),
                _ => {}
            }
            if let Some(stop) = stop {
                stop.await.unwrap();
            }
        }
    }

    /// The keeper gets both at the same time.
    #[tokio::test(start_paused = true)]
    async fn a_picture_that_comes_with_a_change_or_an_end_has_been_there() {
        let rig = Rig::new(&["a"]);
        let cat = |id: &str| rig.item(id, "live2d", "cat.model3.json");
        let [old, new] = rig.replace("a", &cat("1"), &cat("2")).await;
        rig.pick("a", Some(&cat("3")));
        rig.players.apply().await;
        new.stage.send_replace(Stage::Shown);
        sleep(secs(1)).await;
        // So it is the one that stays.
        assert!(!old.runs() && new.runs() && rig.last("a").runs());
        assert_eq!((rig.running(), rig.state("a").as_str()), (2, "waiting"));

        // What ends then has worked: it isn't tried anew at once.
        let last = rig.last("a");
        last.stage.send_replace(Stage::Shown);
        assert_eq!(rig.comes_back("a", 7).await, Some(2));
        assert_eq!(rig.running(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn of_many_changes_the_last_replaces_the_oldest() {
        let rig = Rig::new(&["a"]);
        let scene = rig.item("1", "scene", "scene.pkg");
        let files: Vec<PathBuf> = (0..30).map(|n| rig.file(&format!("{n}.png"))).collect();
        (*lock(&rig.host.dying), *lock(&rig.host.starting)) = (ms(200), ms(300));
        let [old, mut last] = rig.replace("a", &scene, &files[0]).await;
        // Slowly, so that each one starts, and then fast.
        for (n, file) in files.iter().enumerate().skip(1) {
            rig.pick("a", Some(file));
            rig.players.apply().await;
            sleep(ms(if n < 5 { 1500 } else { 70 })).await;
            assert!(old.runs() && rig.running() <= 2, "{n}");
            assert_eq!(rig.state("a"), "waiting");
            if n < 5 {
                assert!(!last.runs());
                last = rig.last("a");
                assert!(last.runs() && last.args[1] == file.to_str().unwrap());
            }
        }
        sleep(secs(2)).await;
        let last = rig.last("a");
        assert_eq!(last.args[1], files[29].to_str().unwrap());
        assert!(old.runs() && last.runs() && rig.running() == 2);
        assert!(rig.starts("a") < 15, "{}", rig.starts("a"));
        last.stage.send_replace(Stage::Shown);
        sleep(secs(1)).await;
        assert_eq!((rig.running(), last.runs()), (1, true));
        assert_eq!(rig.state("a"), "playing");
    }

    /// Its files must be free again, and what plays goes on until then.
    #[tokio::test(start_paused = true)]
    async fn a_place_is_used_again_half_a_second_after_its_player_ended() {
        let rig = Rig::new(&["a"]);
        let cat = |id: &str| rig.item(id, "live2d", "cat.model3.json");
        let (one, two) = (cat("1"), cat("2"));
        let [first, second] = rig.replace("a", &one, &two).await;
        second.stage.send_replace(Stage::Shown);
        sleep(ms(100)).await;
        assert!(!first.runs());
        rig.pick("a", Some(&one));
        rig.apply().await;
        let third = rig.last("a");
        let gap = third.started - lock(&first.ended_at).unwrap();
        assert_eq!((gap.as_millis() / 10, third.place), (50, first.place));
        assert!(second.runs() && third.runs());

        // With nothing left it begins at the first place.
        rig.pick("a", None);
        rig.apply().await;
        assert_eq!((rig.running(), rig.state("a").as_str()), (0, "none"));
        rig.pick("a", Some(&one));
        rig.apply().await;
        assert_eq!((rig.running(), rig.last("a").place), (1, FIRST));
    }

    #[tokio::test(start_paused = true)]
    async fn both_end_with_what_they_are_for() {
        for when in ["looking", "starting", "loading"] {
            for how in ["stop", "unpicked", "unplugged", "another device"] {
                let rig = Rig::new(&["a"]);
                rig.pick("a", Some(&rig.item("1", "scene", "scene.pkg")));
                rig.begin().await;
                let old = rig.last("a");
                *lock(&rig.host.slow) = true;
                let (answer, looking) = mpsc::channel();
                match when {
                    "looking" => *lock(&rig.host.looking) = Some(looking),
                    "starting" => *lock(&rig.host.starting) = secs(3),
                    _ => {}
                }
                rig.pick("a", Some(&rig.file("sea.png")));
                rig.players.apply().await;
                if when == "looking" {
                    until("the look", || lock(&rig.host.looking).is_none()).await;
                } else {
                    sleep(secs(1)).await;
                }
                assert!(old.runs(), "{when}, {how}");
                assert_eq!(rig.running(), if when == "loading" { 2 } else { 1 });
                match how {
                    "stop" => {
                        rig.players.stop().await;
                        assert_eq!(rig.running(), 0, "{when}");
                    }
                    "unpicked" => rig.pick("a", None),
                    "unplugged" => lock(&rig.host.monitors).clear(),
                    _ => *lock(&rig.host.monitors) = vec![monitor("a", 3)],
                }
                rig.players.apply().await;
                // The clock stands still until that is answered.
                drop(answer);
                sleep(secs(10)).await;
                assert!(!old.runs(), "{when}, {how}");
                let last = rig.last("a");
                match how {
                    "another device" => {
                        assert!(last.runs() && last.device.ends_with('3'), "{when}");
                        assert_eq!((rig.running(), last.place), (1, FIRST), "{when}");
                    }
                    "unplugged" => {
                        assert_eq!((rig.running(), rig.state("a").as_str()), (0, "waiting"))
                    }
                    _ => assert_eq!((rig.running(), rig.state("a").as_str()), (0, "none")),
                }
            }
        }
    }

    /// All orders of these.
    fn orders_of(events: &[&'static str]) -> Vec<Vec<&'static str>> {
        if events.is_empty() {
            return vec![Vec::new()];
        }
        let with_first = |n: usize| {
            let (first, mut rest) = (events[n], events.to_vec());
            rest.remove(n);
            let all = orders_of(&rest).into_iter();
            all.map(move |order| [vec![first], order].concat())
        };
        (0..events.len()).flat_map(with_first).collect()
    }

    #[tokio::test(start_paused = true)]
    async fn a_picture_an_end_a_change_and_a_stop_can_come_in_any_order() {
        let with_stop = orders_of(&["picture", "end", "change", "stop"]);
        let without = orders_of(&["picture", "end", "change"]);
        assert_eq!((with_stop.len(), without.len()), (24, 6));
        for order in with_stop.iter().chain(&without) {
            // At once, so that the keeper finds several together, or one by one: while
            // it still ends a player, and after that. The last one is another page, which
            // can't start beside this one, or a picture or a cat, which can.
            let pauses = [None, Some(ms(10)), Some(ms(300)), Some(ms(1500))];
            let nexts = ["page", "picture", "cat"];
            for (pause, next) in pauses.iter().flat_map(|p| nexts.map(|next| (*p, next))) {
                let rig = Rig::new(&["a"]);
                let sea = rig.item("2", "scene", "scene.pkg");
                let sky = match next {
                    "page" => rig.item("3", "web", "b.html"),
                    "picture" => rig.file("sky.png"),
                    _ => rig.item("3", "live2d", "cat.model3.json"),
                };
                *lock(&rig.host.dying) = ms(100);
                let [old, new] = rig
                    .replace("a", &sea, &rig.item("1", "web", "a.html"))
                    .await;
                assert!(old.runs() && new.runs());
                let mut stop = None;
                for event in order {
                    match *event {
                        "picture" => drop(new.stage.send_replace(Stage::Shown)),
                        "end" => new.end(Some(7)),
                        "change" => {
                            rig.pick("a", Some(&sky));
                            rig.players.apply().await;
                        }
                        _ => {
                            let players = rig.players.clone();
                            stop = Some(tokio::spawn(async move { players.stop().await }));
                        }
                    }
                    if let Some(pause) = pause {
                        sleep(pause).await;
                    }
                }
                let case = format!("{order:?} {pause:?} {next}");
                if let Some(stop) = stop {
                    stop.await.unwrap();
                    assert_eq!(rig.running(), 0, "{case}");
                    let starts = rig.starts("a");
                    sleep(HOUR).await;
                    assert_eq!((rig.running(), rig.starts("a")), (0, starts), "{case}");
                    assert_eq!(rig.state("a"), "none", "{case}");
                    continue;
                }
                sleep(secs(5)).await;
                let last = rig.last("a");
                assert!(
                    last.runs() && last.args[1].starts_with(sky.to_str().unwrap()),
                    "{case}"
                );
                assert_eq!(rig.state("a"), "waiting", "{case}");
                assert!(!new.runs(), "{case}");
                if pause.is_some() {
                    // Nothing of the one in between came before the change.
                    assert_eq!(old.runs(), order[0] == "change", "{case}");
                }
                last.stage.send_replace(Stage::Shown);
                sleep(secs(1)).await;
                assert_eq!((rig.running(), last.runs()), (1, true), "{case}");
                assert_eq!(rig.state("a"), "playing", "{case}");
            }
        }
    }

    /// The fake host tells of three on a monitor, of two that share their files, and of
    /// one that comes too soon after another.
    #[tokio::test(start_paused = true)]
    async fn whatever_happens_the_last_wish_plays_alone() {
        for seed in 0..40_u64 {
            let rig = Rig::new(&["a", "b"]);
            let items = [
                rig.item("1", "scene", "scene.pkg"),
                rig.item("2", "web", "a.html"),
                rig.file("rain.mp4"),
                rig.file("sea.png"),
                rig.item("5", "live2d", "cat.model3.json"),
                rig.file("waves.gif"),
            ];
            let mut state = seed;
            let mut dice = |sides: u64| {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                (state >> 33) % sides
            };
            *lock(&rig.host.dying) = ms(dice(3) * 150);
            *lock(&rig.host.starting) = ms(dice(3) * 200);
            rig.set(|c| c.muted = seed % 2 == 0);
            rig.players.begin().await;
            let mut last = [0, 0];
            for _ in 0..25 {
                *lock(&rig.host.slow) = dice(4) > 0;
                *lock(&rig.host.silent) = dice(2) > 0;
                *lock(&rig.host.hopeless) = dice(3) == 0;
                if dice(12) == 0 {
                    let error = HostError::Failed("No.".into());
                    lock(&rig.host.refusals).push_back(error);
                }
                let n = dice(2) as usize;
                let id = ["a", "b"][n];
                let lives = lock(&rig.host.lives).clone();
                let player = lives.iter().rfind(|l| l.monitor == id);
                match (dice(8), player) {
                    (0..=2, _) => {
                        last[n] = dice(6) as usize;
                        rig.pick(id, Some(&items[last[n]]));
                    }
                    (3, _) => rig.set(|c| c.fps = [15, 30, 60][dice(3) as usize]),
                    (4, Some(player)) => player
                        .stage
                        .send_modify(|now| *now = (*now).max(Stage::Loaded)),
                    (5, Some(player)) => drop(player.stage.send_replace(Stage::Shown)),
                    (6, Some(player)) => player.end(Some(7)),
                    (7, _) => rig.set(|c| c.muted = dice(2) == 0),
                    _ => {}
                }
                rig.players.apply().await;
                sleep(ms([0, 0, 40, 300, 900][dice(5) as usize])).await;
            }
            rig.pick("a", Some(&items[last[0]]));
            rig.pick("b", Some(&items[last[1]]));
            (*lock(&rig.host.slow), *lock(&rig.host.hopeless)) = (false, false);
            lock(&rig.host.refusals).clear();
            for id in ["a", "b"] {
                rig.players.retry(id).await;
            }
            // Those that wait for their first picture get it.
            for _ in 0..2 {
                sleep(secs(70)).await;
                for life in lock(&rig.host.lives).iter().filter(|l| l.runs()) {
                    life.stage.send_replace(Stage::Shown);
                }
            }
            sleep(secs(1)).await;
            assert_eq!(*lock(&rig.host.wrong), Vec::<String>::new(), "{seed}");
            assert_eq!(rig.running(), 2, "{seed}");
            for (id, n) in [("a", last[0]), ("b", last[1])] {
                assert!(rig.last(id).runs(), "{seed}");
                let args = &rig.last(id).args;
                assert!(args[1].starts_with(items[n].to_str().unwrap()), "{seed}");
                assert_eq!(rig.state(id), "playing", "{seed}");
            }
            rig.players.stop().await;
            assert_eq!(rig.running(), 0, "{seed}");
        }
    }

    /// A scene or a page is heard before it shows a picture.
    #[tokio::test(start_paused = true)]
    async fn the_old_ones_sound_ends_where_that_of_the_next_begins() {
        let quiet = |c: &mut Choice| c.muted = true;
        let loud = |c: &mut Choice| (c.muted, c.volume) = (false, 40);
        let at_zero = |c: &mut Choice| (c.muted, c.volume) = (false, 0);
        type Set<'a> = &'a dyn Fn(&mut Choice);
        // What there is first and next, and whether the old one stays once the next is
        // loaded.
        let cases: [(&str, Set, &str, Set, bool); 9] = [
            ("scene", &loud, "web", &loud, false),
            ("web", &loud, "scene", &loud, false),
            ("video", &loud, "scene", &loud, false),
            (
                "scene",
                &loud,
                "scene",
                &|c: &mut Choice| c.volume = 41,
                false,
            ),
            ("scene", &quiet, "scene", &loud, true),
            ("scene", &at_zero, "web", &at_zero, true),
            ("scene", &loud, "image", &loud, true),
            ("image", &loud, "scene", &loud, true),
            (
                "live2d",
                &loud,
                "live2d",
                &|c: &mut Choice| c.fps = 15,
                true,
            ),
        ];
        for (n, (first, set_first, next, set_next, stays)) in cases.into_iter().enumerate() {
            let rig = Rig::new(&["a"]);
            let one = |kind: &str| match kind {
                "image" => rig.file("sea.png"),
                "video" => rig.file("rain.mp4"),
                "live2d" => rig.item(kind, kind, "cat.model3.json"),
                kind => rig.item(kind, kind, "a.html"),
            };
            rig.pick("a", Some(&one(first)));
            rig.set(set_first);
            rig.begin().await;
            let old = rig.last("a");
            *lock(&rig.host.slow) = true;
            rig.pick("a", Some(&one(next)));
            rig.change(set_next).await;
            let new = rig.last("a");
            assert!(old.runs() && new.runs() && rig.running() == 2, "{n}");
            new.stage.send_replace(Stage::Loaded);
            sleep(secs(1)).await;
            assert_eq!((old.runs(), new.runs()), (stays, true), "{n}");
            assert_eq!(rig.state("a"), "waiting", "{n}");
            new.stage.send_replace(Stage::Shown);
            sleep(secs(1)).await;
            assert_eq!((old.runs(), new.runs()), (false, true), "{n}");
            assert_eq!(
                (rig.state("a").as_str(), rig.starts("a")),
                ("playing", 2),
                "{n}"
            );
        }
    }

    /// Most scenes have no sounds.
    #[tokio::test(start_paused = true)]
    async fn a_scene_without_sounds_is_not_heard() {
        for (old_is_silent, new_is_silent) in [(true, false), (false, true), (true, true)] {
            let rig = Rig::new(&["a"]);
            let scene = |id: &str| rig.item(id, "scene", "scene.pkg");
            rig.set(|c| (c.muted, c.volume) = (false, 40));
            rig.pick("a", Some(&scene("1")));
            *lock(&rig.host.silent) = old_is_silent;
            rig.begin().await;
            let old = rig.last("a");
            *lock(&rig.host.silent) = new_is_silent;
            *lock(&rig.host.slow) = true;
            rig.pick("a", Some(&scene("2")));
            rig.apply().await;
            let new = rig.last("a");
            new.stage.send_replace(Stage::Loaded);
            sleep(secs(1)).await;
            let case = format!("{old_is_silent} {new_is_silent}");
            assert!(old.runs() && new.runs() && rig.running() == 2, "{case}");
            // Mute is only for one that is heard.
            rig.change(|c| c.muted = true).await;
            assert_eq!(old.runs(), old_is_silent, "{case}");
        }
    }

    /// Two monitors with the same wallpaper have its sound once, also while one of
    /// them gets another.
    #[tokio::test(start_paused = true)]
    async fn an_old_one_does_not_keep_a_sound_that_another_monitor_has_now() {
        let rig = Rig::new(&["a", "b"]);
        let (scene, page) = (
            rig.item("1", "scene", "scene.pkg"),
            rig.item("2", "web", "a.html"),
        );
        rig.pick("a", Some(&scene));
        rig.pick("b", Some(&scene));
        rig.set(|c| c.muted = false);
        rig.begin().await;
        let silent = |life: &Life| life.args.iter().any(|arg| arg == "--mute");
        let (a, b) = (rig.last("a"), rig.last("b"));
        assert_eq!((silent(&a), silent(&b)), (false, true));
        // Nobody else has it: it stays.
        *lock(&rig.host.slow) = true;
        rig.change(|c| c.fps = 15).await;
        assert!(a.runs() && b.runs() && rig.running() == 4);
        for id in ["a", "b"] {
            rig.last(id).stage.send_replace(Stage::Shown);
        }
        sleep(secs(1)).await;
        let (a, b) = (rig.last("a"), rig.last("b"));
        assert_eq!((rig.running(), silent(&a), silent(&b)), (2, false, true));

        // The other one has it from now on. Its own old one had none.
        rig.pick("a", Some(&page));
        rig.apply().await;
        assert!(!a.runs() && b.runs() && rig.last("a").runs() && !silent(&rig.last("b")));
        assert_eq!(rig.running(), 3);
        for id in ["a", "b"] {
            rig.last(id).stage.send_replace(Stage::Shown);
        }
        sleep(secs(1)).await;

        // While the next one is loading already, which goes on.
        rig.pick("b", Some(&page));
        rig.apply().await;
        rig.last("b").stage.send_replace(Stage::Shown);
        sleep(secs(1)).await;
        rig.pick("a", Some(&rig.item("3", "live2d", "cat.model3.json")));
        rig.pick("b", Some(&rig.item("4", "live2d", "dog.model3.json")));
        rig.apply().await;
        let old = lock(&rig.host.lives).clone();
        let next = rig.last("a");
        let old = old
            .iter()
            .rfind(|l| l.monitor == "a" && l.args[0] == "run-web");
        assert!(old.unwrap().runs() && next.runs());
        rig.pick("b", Some(&page));
        rig.apply().await;
        assert!(!old.unwrap().runs() && next.runs());
        assert_eq!(rig.state("a"), "waiting");
    }

    #[tokio::test(start_paused = true)]
    async fn an_old_one_may_end_by_itself_while_the_next_one_loads() {
        let rig = Rig::new(&["a"]);
        let (sea, sky) = (rig.item("1", "scene", "scene.pkg"), rig.file("sky.png"));
        let [old, new] = rig.replace("a", &sea, &sky).await;
        old.end(Some(9));
        rig.apply().await;
        assert!(new.runs() && rig.running() == 1);
        assert_eq!((rig.state("a").as_str(), rig.starts("a")), ("waiting", 2));
        new.stage.send_replace(Stage::Shown);
        sleep(secs(1)).await;
        assert_eq!((rig.state("a").as_str(), rig.starts("a")), ("playing", 2));
        let log = rig.log();
        assert!(log.contains("DISPLAY1 ended by itself (code 9)"), "{log}");
        // It is no failure of the one that plays.
        assert_eq!(rig.comes_back("a", 7).await, Some(2));
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_panic_neither_of_the_two_is_left() {
        for place in ["engine", "start", "wait", "kill", "kill of the old one"] {
            let rig = Rig::new(&["a"]);
            if place == "kill of the old one" {
                *lock(&rig.host.panics) = Some("kill");
            }
            rig.pick("a", Some(&rig.item("1", "scene", "scene.pkg")));
            rig.begin().await;
            assert_eq!(rig.state("a"), "playing");
            *lock(&rig.host.slow) = true;
            if place != "kill of the old one" {
                *lock(&rig.host.panics) = Some(place);
            }
            rig.pick("a", Some(&rig.file("sky.png")));
            rig.apply().await;
            match place {
                "kill" => rig.change(|c| c.pause = false).await,
                "kill of the old one" => {
                    assert_eq!(rig.running(), 2);
                    rig.last("a").stage.send_replace(Stage::Shown);
                    sleep(secs(1)).await;
                }
                _ => {}
            }
            assert!(rig.error("a").contains("RGB Studio"), "{place}");
            assert_eq!(rig.running(), 0, "{place}");
            *lock(&rig.host.slow) = false;
            rig.apply().await;
            assert_eq!(
                (rig.state("a").as_str(), rig.running()),
                ("playing", 1),
                "{place}"
            );
        }
    }
}
