//! Subscribing to items of the Workshop, and ending that, with one click. A small
//! program without admin rights talks to the Steam of this PC for that
//! (crates/steam-helper). It only runs while there is something to do, as Steam
//! may show meanwhile that Wallpaper Engine is played.
//!
//! What it says is taken as a stranger's: see lines.rs there.

use crate::wallpapers::{answered, blocking};
use crate::workshop::{Workshop, NO_ITEM, TOO_MANY_COMING};
use async_trait::async_trait;
use rgb_core::wallpapers::workshop::is_id;
use rgb_steam_lines::{self as lines, Order, Said, State, Trouble};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::{sleep, sleep_until, timeout, Instant};

/// It takes far less. A helper that comes later is ended at once.
const START_WITHIN: Duration = Duration::from_secs(30);
/// So long nothing may be new, neither with one item nor with another.
const SILENCE: Duration = Duration::from_secs(60);
/// So long the helper may take to end once it was told to.
const QUIT_WITHIN: Duration = Duration::from_secs(10);
/// Steam deletes the files of an item once the helper has ended.
const DELETED_WITHIN: Duration = Duration::from_secs(30);
/// After that they aren't looked for any more.
const LOOK_FOR: Duration = Duration::from_secs(15 * 60);
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// How often an item is asked for if a helper ends before it has begun with it.
const TRIES: u8 = 2;

const NO_ENGINE: &str = "This needs Wallpaper Engine installed through Steam.";
const TOO_SLOW: &str = "Windows took too long to start the part that talks to Steam.";
const ADMIN: &str = "The part that talks to Steam was started as administrator, so it did nothing.";
const UNFIT: &str = "RGB Studio can't talk to this version of Wallpaper Engine or Steam.";
const NO_LIBRARY: &str =
    "Wallpaper Engine's folder lacks the file that RGB Studio needs to talk to Steam.";
const CLOSED: &str = "Steam isn't running.";
const UNHEARD: &str = "Steam is running, but RGB Studio can't reach it. Was Steam started as \
                       administrator?";
const UNWILLING: &str = "Steam doesn't allow it. Is someone signed in to Steam, and is Wallpaper \
                         Engine in that account's library?";
const SILENT: &str = "Nothing came from Steam for a minute.";
const BROKEN: &str = "The connection to Steam broke off.";
const NOT_SUBSCRIBED: &str = "Steam didn't subscribe to it.";
const NOT_UNSUBSCRIBED: &str = "Steam didn't unsubscribe from it.";
const BUSY: &str = "Steam is still busy with this one. Try again in a moment.";
const COMING: &str = "Steam has subscribed to it, but it isn't all here yet.";
const TAKEN_OFF: &str = "It isn't shown on a monitor any more.";
const LATER: &str = "Steam deletes its files a little later.";

/// The running helper. It ends when this is dropped.
#[async_trait]
pub trait Helper: Send {
    fn tell(&mut self, order: Order);
    /// Its next line, or None once it has ended. Nothing is lost if this is given
    /// up before.
    async fn hear(&mut self) -> Option<String>;
    /// Whether there is a Steam, also one that the helper can't see.
    fn steam_runs(&self) -> bool;
}

/// Starts a helper for the Wallpaper Engine in this folder. May take a moment. The
/// error is for the user.
pub type Start = Box<dyn Fn(&Path) -> Result<Box<dyn Helper>, String> + Send + Sync>;

/// What there is to do, for all of it.
pub(crate) struct Steam {
    start: Start,
    work: Mutex<Work>,
    /// Tells of new items.
    more: Notify,
}

#[derive(Default)]
struct Work {
    /// In the order of the clicks.
    items: Vec<Item>,
    /// One task looks after all of them.
    looked_after: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Wish {
    Subscribe,
    Unsubscribe,
}

struct Item {
    id: u64,
    wish: Wish,
    state: State,
    /// Whether this helper knows of it, and whether it has begun with it.
    told: bool,
    begun: bool,
    tries: u8,
    /// Whether it was on a monitor until it was to be unsubscribed from.
    taken_off: bool,
    /// Whether Steam was downloading it until then.
    given_up: bool,
}

impl Item {
    fn new(id: u64, wish: Wish) -> Item {
        Item {
            id,
            wish,
            state: State::Asking,
            told: false,
            begun: false,
            tries: 0,
            taken_off: false,
            given_up: false,
        }
    }

    /// As the page gets it.
    fn for_page(&self) -> Value {
        for_page(self.id, self.wish, self.state, None)
    }

    /// Whether the helper has to do something for it.
    fn is_open(&self) -> bool {
        self.state != State::Gone
    }
}

fn for_page(id: u64, wish: Wish, state: State, why: Option<&str>) -> Value {
    let (state, done, of) = match state {
        State::Asking => ("asking", 0, 0),
        State::Downloading { done, of } => ("downloading", done, of),
        State::Done => ("done", 0, 0),
        State::Gone => ("gone", 0, 0),
        State::Refused => ("failed", 0, 0),
    };
    let wish = match wish {
        Wish::Subscribe => "subscribe",
        Wish::Unsubscribe => "unsubscribe",
    };
    json!({"id": id.to_string(), "wish": wish, "state": state, "done": done, "of": of, "why": why})
}

impl Steam {
    pub fn new(start: Start) -> Steam {
        Steam {
            start,
            work: Mutex::default(),
            more: Notify::new(),
        }
    }

    fn work(&self) -> MutexGuard<'_, Work> {
        self.work.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next one that the helper doesn't know of. It does from now on.
    fn next(&self) -> Option<(u64, Wish)> {
        let mut work = self.work();
        let item = work.items.iter_mut().find(|i| i.is_open() && !i.told)?;
        item.told = true;
        item.tries += 1;
        Some((item.id, item.wish))
    }

    fn note_taken_off(&self, id: u64, taken_off: bool) {
        let mut work = self.work();
        if let Some(item) = work.items.iter_mut().find(|item| item.id == id) {
            item.taken_off |= taken_off;
        }
    }

    /// How many there is still something to do with.
    pub fn going(&self) -> usize {
        self.work().items.len()
    }

    /// Whether the helper has something to do that it knows of.
    fn is_at_work(&self) -> bool {
        self.work().items.iter().any(|i| i.is_open() && i.told)
    }
}

/// How a talk with a helper goes on.
enum Goes {
    /// There was something new.
    On,
    Nowhere,
}

impl Workshop {
    /// Subscribes to an item, through Steam. `workshop-progress` tells how that goes.
    /// If it fails, there is still `open`.
    pub async fn subscribe(&self, id: String) -> Value {
        answered(self.order(&id, Wish::Subscribe))
    }

    /// The other way round. What shows the item is stopped first.
    pub async fn unsubscribe(&self, id: String) -> Value {
        answered(self.order(&id, Wish::Unsubscribe))
    }

    /// What is being done with this item, as `workshop-progress` has it.
    pub(crate) fn progress(&self, id: &str) -> Option<Value> {
        let id = lines::id(id)?;
        let work = self.0.steam.work();
        let item = work.items.iter().find(|item| item.id == id);
        item.map(Item::for_page)
    }

    fn order(&self, id: &str, wish: Wish) -> Result<(), String> {
        let id = lines::id(id).filter(|_| is_id(id)).ok_or(NO_ITEM)?;
        let mut work = self.0.steam.work();
        if let Some(item) = work.items.iter_mut().find(|item| item.id == id) {
            if item.wish != wish {
                // Only a download may take long, and Steam gives it up.
                if !matches!(item.state, State::Downloading { .. }) {
                    return Err(BUSY.into());
                }
                *item = Item::new(id, wish);
                item.given_up = true;
                self.tell_page(item.for_page());
                self.0.steam.more.notify_one();
            }
            return Ok(());
        }
        if wish == Wish::Subscribe && !self.has_room_for(&id.to_string(), work.items.len()) {
            return Err(TOO_MANY_COMING.into());
        }
        let item = Item::new(id, wish);
        self.tell_page(item.for_page());
        work.items.push(item);
        self.0.steam.more.notify_one();
        if !std::mem::replace(&mut work.looked_after, true) {
            tokio::spawn(self.clone().look_after_items());
        }
        Ok(())
    }

    fn tell_page(&self, what: Value) {
        self.0.shared.emit("workshop-progress", what);
    }

    /// Until nothing is left for a helper.
    async fn look_after_items(self) {
        loop {
            // A task of its own, so that no fault in it leaves an item waiting.
            let all = self.clone();
            let talk = tokio::spawn(async move { all.talk().await });
            let ended = match talk.await {
                Ok(ended) => ended,
                Err(fault) => {
                    self.log(format!("steam helper: {fault}")).await;
                    Err(BROKEN.into())
                }
            };
            if let Err(why) = ended {
                self.log(format!("steam helper: {why}")).await;
                self.give_up(&why);
            }
            let mut work = self.0.steam.work();
            if !work.items.iter().any(Item::is_open) {
                work.looked_after = false;
                return;
            }
        }
    }

    /// With one helper, until it has ended. The error is why nothing of what is left
    /// can be done.
    async fn talk(&self) -> Result<(), String> {
        let steam = &self.0.steam;
        let engine = self.0.wallpapers.engine_folder().await.ok_or(NO_ENGINE)?;
        let all = self.clone();
        let start = blocking(move || (all.0.steam.start)(&engine));
        let started = timeout(START_WITHIN, start).await.map_err(|_| TOO_SLOW)?;
        let mut helper = started.expect("starting the helper")?;

        let (mut ready, mut quits, mut takes_away) = (false, false, false);
        let mut news = Instant::now();
        loop {
            if ready && !quits {
                while let Some((id, wish)) = steam.next() {
                    if wish == Wish::Unsubscribe {
                        takes_away = true;
                        match self.0.wallpapers.stop_showing(&id.to_string()).await {
                            Ok(taken_off) => steam.note_taken_off(id, taken_off),
                            Err(why) => {
                                self.end(id, State::Refused, Some(&why));
                                continue;
                            }
                        }
                    }
                    helper.tell(match wish {
                        Wish::Subscribe => Order::Subscribe(id),
                        Wish::Unsubscribe => Order::Unsubscribe(id),
                    });
                    news = Instant::now();
                }
                // Steam only deletes something once the helper is gone. Else it may
                // get more to do, and ends by itself if it doesn't.
                if takes_away && !steam.is_at_work() {
                    helper.tell(Order::Quit);
                    quits = true;
                    news = Instant::now();
                }
            }
            let patience = if quits { QUIT_WITHIN } else { SILENCE };
            tokio::select! {
                line = helper.hear() => {
                    let Some(line) = line else {
                        return if ready { self.after_end() } else { Err(BROKEN.into()) };
                    };
                    match Said::read(&line) {
                        Some(Said::Ready) if !ready => {
                            ready = true;
                            news = Instant::now();
                        }
                        Some(Said::Failed(Trouble::Closed)) if !ready && helper.steam_runs() => {
                            return Err(UNHEARD.into());
                        }
                        Some(Said::Failed(trouble)) => return Err(sentence(trouble)),
                        Some(Said::State(id, state)) => {
                            if let Goes::On = self.take_in(id, state) {
                                news = Instant::now();
                            }
                        }
                        // Nothing that the helper would say.
                        _ => {}
                    }
                }
                () = steam.more.notified() => {}
                () = sleep_until(news + patience) => {
                    let waits = !quits && (!ready || steam.is_at_work());
                    return if waits { Err(SILENT.into()) } else { Ok(()) };
                }
            }
        }
    }

    /// What the helper says about one item.
    fn take_in(&self, id: u64, state: State) -> Goes {
        let mut work = self.0.steam.work();
        let mut items = work.items.iter_mut();
        let item = items.find(|i| i.id == id && i.told && i.is_open());
        // Nobody has asked for any other.
        let Some(item) = item else {
            return Goes::Nowhere;
        };
        let begins = !std::mem::replace(&mut item.begun, true);
        let wish = item.wish;
        match (wish, state) {
            (_, State::Asking) if begins => return Goes::On,
            (Wish::Subscribe, State::Downloading { .. }) if item.state != state => {
                item.state = state;
                self.tell_page(item.for_page());
                return Goes::On;
            }
            (Wish::Unsubscribe, State::Gone) => {
                item.state = state; // the page hears of it once the files are gone
                tokio::spawn(self.clone().after_unsubscribing(id));
                return Goes::On;
            }
            (Wish::Subscribe, State::Done) | (_, State::Refused) => {}
            _ => return Goes::Nowhere,
        }
        drop(work);
        let why = match wish {
            _ if state == State::Done => None,
            Wish::Subscribe => Some(NOT_SUBSCRIBED),
            Wish::Unsubscribe => Some(NOT_UNSUBSCRIBED),
        };
        self.end(id, state, why);
        Goes::On
    }

    /// Nothing more is done with this item. What Steam still downloads is waited for, as
    /// if it had been opened there: that also reads the library again.
    fn end(&self, id: u64, state: State, why: Option<&str>) {
        let mut work = self.0.steam.work();
        let Some(place) = work.items.iter().position(|item| item.id == id) else {
            return;
        };
        let item = work.items.remove(place);
        let refused = state == State::Refused;
        let downloads = item.given_up || matches!(item.state, State::Downloading { .. });
        let downloads = refused && downloads;
        let why = why.map(|why| {
            let coming = if downloads { COMING } else { "" };
            let taken_off = if refused && item.taken_off {
                TAKEN_OFF
            } else {
                ""
            };
            format!("{coming} {why} {taken_off}").trim().to_string()
        });
        self.tell_page(for_page(id, item.wish, state, why.as_deref()));
        drop(work);
        if state == State::Gone {
            self.stop_waiting_for(&id.to_string());
        }
        if state == State::Done || downloads {
            self.wait_for(id.to_string());
        }
    }

    /// The helper has ended by itself. If it hadn't begun with an item, that came
    /// too late for it, and gets another one.
    fn after_end(&self) -> Result<(), String> {
        let mut broken = Vec::new();
        for item in &mut self.0.steam.work().items {
            if item.is_open() && item.told {
                if item.begun || item.tries >= TRIES {
                    broken.push(item.id);
                }
                item.told = false;
            }
        }
        for id in broken {
            self.end(id, State::Refused, Some(BROKEN));
        }
        Ok(())
    }

    /// There is no use in trying the others.
    fn give_up(&self, why: &str) {
        let open = |item: &Item| item.is_open().then_some(item.id);
        let all: Vec<_> = self.0.steam.work().items.iter().filter_map(open).collect();
        for id in all {
            self.end(id, State::Refused, Some(why));
        }
    }

    /// Steam has done it. Its files go a moment later, or once Steam is no longer busy
    /// with Wallpaper Engine: then the page hears of it twice.
    async fn after_unsubscribing(self, id: u64) {
        let (name, begin) = (id.to_string(), Instant::now());
        let mut told = false;
        loop {
            let here = self.0.wallpapers.downloaded(vec![name.clone()]).await;
            let deleted = here.is_empty();
            if deleted || (!told && begin.elapsed() >= DELETED_WITHIN) {
                if let Err(e) = self.0.wallpapers.read_again().await {
                    self.log(format!("no new list of wallpapers: {e}")).await;
                }
                if told {
                    self.tell_page(for_page(id, Wish::Unsubscribe, State::Gone, None));
                } else {
                    self.end(id, State::Gone, (!deleted).then_some(LATER));
                }
                told = true;
            }
            sleep(LOOK_EVERY).await;
            // It may be subscribed to again.
            let over = begin.elapsed() >= LOOK_FOR || self.progress(&name).is_some();
            if deleted || (told && over) {
                return;
            }
        }
    }
}

fn sentence(trouble: Trouble) -> String {
    let sentence = match trouble {
        Trouble::Admin => ADMIN,
        Trouble::Missing => NO_LIBRARY,
        Trouble::Unfit => UNFIT,
        Trouble::Closed => CLOSED,
        Trouble::Refused => UNWILLING,
    };
    sentence.into()
}

#[cfg(all(test, windows))]
#[path = "../../crates/steam-helper/tests/made-up-steam/build.rs"]
mod made_up_steam;

#[cfg(windows)]
pub use program::starter;

#[cfg(windows)]
mod program {
    use super::*;
    use crate::desktop_user::{self, StartError, Started, Talk};
    use crate::job::Job;
    use crate::paths::Paths;
    use crate::wallpapers::runs;
    use std::ffi::OsString;
    use std::io::Write;
    use std::sync::mpsc as std_mpsc;
    use std::thread;
    use tokio::sync::mpsc;

    const PROGRAM: &str = "bin/rgb-steam.exe";
    /// Wallpaper Engine's number, which tells Steam whose items these are.
    const APP: &str = "431960";
    /// What it has said at last comes within this time.
    const LAST_WORDS: Duration = Duration::from_secs(1);

    struct Running {
        started: Started,
        ended: bool,
        /// To the threads that write and read, as both may be kept waiting. The one
        /// that writes ends with this, and with it the helper's input.
        tell: std_mpsc::Sender<Order>,
        said: mpsc::Receiver<String>,
    }

    /// Starts the helper that came with the app.
    pub fn starter(paths: Paths, job: Job) -> Start {
        Box::new(move |engine| {
            let program = paths.bundled(PROGRAM);
            let program = program.ok_or("The part that talks to Steam is missing.")?;
            start(&program, engine, &job)
        })
    }

    pub fn start(program: &Path, engine: &Path, job: &Job) -> Result<Box<dyn Helper>, String> {
        let args = [OsString::from(engine)];
        let env = ["SteamAppId", "SteamGameId"].map(|name| (name.into(), APP.into()));
        let started = desktop_user::start_to_talk(program, &args, &env, job);
        let (started, Talk { mut tell, said }) = started.map_err(|e| match e {
            StartError::NoDesktop => "Windows Explorer isn't running.".into(),
            StartError::Failed(why) => format!("The part that talks to Steam didn't start: {why}"),
        })?;
        let (orders, next) = std_mpsc::channel::<Order>();
        thread::spawn(move || {
            for order in next {
                if writeln!(tell, "{order}").is_err() {
                    return;
                }
            }
        });
        // Few: a helper that says too much waits.
        let (line, lines) = mpsc::channel(16);
        thread::spawn(move || {
            lines::read_lines(said, |one| line.blocking_send(one.into()).is_ok())
        });
        Ok(Box::new(Running {
            started,
            ended: false,
            tell: orders,
            said: lines,
        }))
    }

    #[async_trait]
    impl Helper for Running {
        fn tell(&mut self, order: Order) {
            // Fails if it has ended, which `hear` tells.
            let _ = self.tell.send(order);
        }

        async fn hear(&mut self) -> Option<String> {
            if !self.ended {
                tokio::select! {
                    biased;
                    line = self.said.recv() => return line,
                    _ = self.started.wait() => self.ended = true,
                }
            }
            // Another program may keep what it printed to open.
            timeout(LAST_WORDS, self.said.recv()).await.ok().flatten()
        }

        fn steam_runs(&self) -> bool {
            runs(&["steam.exe"])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;
    use crate::wallpapers::{Pc, Wallpapers};
    use crate::workshop::Web;
    use rgb_core::settings::{Shared, UiEvent};
    use rgb_core::updater::{Body, Response};
    use rgb_core::wallpapers::choice::Choice;
    use rgb_core::wallpapers::players::{Host, HostError, Monitor, Orders, Place, Player, Stage};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    use std::sync::Arc;
    use tokio::sync::{broadcast, mpsc, watch};
    use url::Url;

    const RAIN: &str = r#"{"title": "Rain", "type": "video", "file": "rain.mp4"}"#;

    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One start of the made-up helper, which only says what a test lets it say.
    struct Talk {
        engine: PathBuf,
        told: Arc<Mutex<Vec<String>>>,
        /// None once it has ended by itself.
        says: Option<mpsc::UnboundedSender<String>>,
        /// It is ended when nobody has the other side any more.
        killed: watch::Receiver<()>,
    }

    struct FakeHelper {
        steam_runs: bool,
        told: Arc<Mutex<Vec<String>>>,
        said: mpsc::UnboundedReceiver<String>,
        _alive: watch::Sender<()>,
    }

    #[async_trait]
    impl Helper for FakeHelper {
        fn tell(&mut self, order: Order) {
            lock(&self.told).push(order.to_string());
        }

        async fn hear(&mut self) -> Option<String> {
            let line = self.said.recv().await;
            assert_ne!(line.as_deref(), Some("panic"));
            line
        }

        fn steam_runs(&self) -> bool {
            self.steam_runs
        }
    }

    #[derive(Default)]
    struct Helpers {
        talks: Mutex<Vec<Talk>>,
        steam_runs: AtomicBool,
        /// Why none can be started.
        broken: Mutex<Option<String>>,
    }

    impl Helpers {
        fn start(&self, engine: &Path) -> Result<Box<dyn Helper>, String> {
            if let Some(why) = &*lock(&self.broken) {
                assert_ne!(why, "panic");
                return Err(why.clone());
            }
            let told = Arc::<Mutex<Vec<String>>>::default();
            let (says, said) = mpsc::unbounded_channel();
            let (alive, killed) = watch::channel(());
            lock(&self.talks).push(Talk {
                engine: engine.into(),
                told: told.clone(),
                says: Some(says),
                killed,
            });
            Ok(Box::new(FakeHelper {
                steam_runs: self.steam_runs.load(Relaxed),
                told,
                said,
                _alive: alive,
            }))
        }
    }

    /// A PC with a made-up Steam folder and two monitors.
    struct FakePc {
        steam: PathBuf,
        engine: Mutex<Option<PathBuf>>,
        /// How far the players get.
        stage: watch::Sender<Stage>,
    }

    struct FakePlayer {
        ended: watch::Sender<bool>,
        stage: watch::Receiver<Stage>,
    }

    #[async_trait]
    impl Player for FakePlayer {
        async fn wait(&mut self) -> Option<i32> {
            let _ = self.ended.subscribe().wait_for(|ended| *ended).await;
            // It takes a moment.
            sleep(Duration::from_millis(500)).await;
            Some(1)
        }

        fn kill(&mut self) {
            self.ended.send_replace(true);
        }

        fn stage(&self) -> Option<watch::Receiver<Stage>> {
            Some(self.stage.clone())
        }
    }

    #[async_trait]
    impl Host for FakePc {
        fn monitors(&self) -> Vec<Monitor> {
            let monitor = |(id, n): (&str, u32)| Monitor {
                id: id.into(),
                device: format!(r"\\.\DISPLAY{n}"),
                name: id.into(),
                primary: n == 1,
                other_card: Some(false),
            };
            [("a", 1), ("b", 2)].map(monitor).into()
        }

        fn engine(&self) -> Option<PathBuf> {
            lock(&self.engine).clone()
        }

        async fn start(&self, _: &str, _: Place, _: Orders) -> Result<Box<dyn Player>, HostError> {
            Ok(Box::new(FakePlayer {
                ended: watch::Sender::new(false),
                stage: self.stage.subscribe(),
            }))
        }
    }

    impl Pc for FakePc {
        fn steam(&self) -> Vec<PathBuf> {
            vec![self.steam.clone()]
        }

        fn installed(&self) -> bool {
            true
        }

        fn engine_running(&self) -> bool {
            false
        }

        fn let_page_show(&self, _: &Path) {}
    }

    /// Steam's page, which always has item 5.
    struct FakeWeb;

    struct Page(Option<String>);

    #[async_trait]
    impl Body for Page {
        async fn chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
            Ok(self.0.take().map(String::into_bytes))
        }
    }

    #[async_trait]
    impl Web for FakeWeb {
        async fn send(&self, _: &Url, _: Option<&str>) -> Result<Response, String> {
            let item =
                json!({"publishedfileid": "5", "title": "Rain", "tags": [{"tag": "Everyone"}]});
            let list = json!({"eresult": 1, "total_pages": 1, "total_count": 1, "results": [item]});
            let data = json!({"renderContext": {"queryData": list.to_string()}});
            let page = format!("<script id=\"valve-ssr-data\">{data}</script>");
            Ok(Response {
                status: 200,
                location: None,
                content_length: None,
                body: Box::new(Page(Some(page))),
            })
        }
    }

    struct Rig {
        dir: TestDir,
        pc: Arc<FakePc>,
        shared: Arc<Shared>,
        helpers: Arc<Helpers>,
        wallpapers: Wallpapers,
        all: Workshop,
        events: broadcast::Receiver<UiEvent>,
    }

    impl Rig {
        fn new() -> Rig {
            let dir = TestDir::new();
            let steam = dir.0.join("Steam");
            let assets = ["steamapps", "common", "wallpaper_engine", "assets"];
            let assets = assets.iter().fold(steam.clone(), |all, n| all.join(n));
            let pc = Arc::new(FakePc {
                steam,
                engine: Mutex::new(Some(assets)),
                stage: watch::Sender::new(Stage::Shown),
            });
            let shared = Shared::new(dir.0.join("data"));
            let events = shared.events.subscribe();
            let wallpapers = Wallpapers::on(shared.clone(), pc.clone());
            let helpers = Arc::<Helpers>::default();
            let start: Start = {
                let helpers = helpers.clone();
                Box::new(move |engine| helpers.start(engine))
            };
            let open = Box::new(|_: &str| Ok(()));
            let web = Arc::new(FakeWeb);
            Rig {
                all: Workshop::on(shared.clone(), wallpapers.clone(), web, open, start),
                dir,
                pc,
                shared,
                helpers,
                wallpapers,
                events,
            }
        }

        async fn subscribe(&self, id: &str) -> Result<(), String> {
            result(&self.all.subscribe(id.into()).await)
        }

        async fn unsubscribe(&self, id: &str) -> Result<(), String> {
            result(&self.all.unsubscribe(id.into()).await)
        }

        /// Subscribes to these with a helper that is ready and has begun with them.
        async fn begun(&self, ids: &[&str]) {
            for id in ids {
                self.subscribe(id).await.unwrap();
            }
            settle().await;
            self.says("ready").await;
            for id in ids {
                self.says(&format!("state {id} asking")).await;
            }
        }

        fn starts(&self) -> usize {
            lock(&self.helpers.talks).len()
        }

        /// The last helper says this.
        async fn says(&self, line: &str) {
            {
                let talks = lock(&self.helpers.talks);
                let says = &talks.last().expect("no helper").says;
                // It may have been ended.
                let _ = says.as_ref().expect("it has ended").send(line.into());
            }
            settle().await;
        }

        /// The last helper ends by itself.
        async fn ends(&self) {
            lock(&self.helpers.talks).last_mut().unwrap().says = None;
            settle().await;
        }

        /// What each helper was told.
        fn told(&self) -> Vec<Vec<String>> {
            let talks = lock(&self.helpers.talks);
            talks.iter().map(|talk| lock(&talk.told).clone()).collect()
        }

        /// Whether there is a helper that the app hasn't let go of.
        fn helper_runs(&self) -> bool {
            let talks = lock(&self.helpers.talks);
            talks.iter().any(|talk| talk.killed.has_changed().is_ok())
        }

        /// The news so far, as "id state", "id state done/of" or "id state: why".
        fn news(&mut self) -> Vec<String> {
            let events = std::iter::from_fn(|| self.events.try_recv().ok());
            let ours = events.filter_map(|event| {
                let what = &event.payload;
                let text = |name: &str| what[name].as_str().map(String::from);
                let id = text("id")?;
                match event.name {
                    "workshop-progress" => {
                        let state = text("state").unwrap();
                        Some(match (text("why"), what["of"].as_u64().unwrap()) {
                            (Some(why), _) => format!("{id} {state}: {why}"),
                            (None, 0) => format!("{id} {state}"),
                            (None, of) => format!("{id} {state} {}/{of}", what["done"]),
                        })
                    }
                    "workshop-arrived" => Some(format!("{id} arrived: {}", what["listed"])),
                    _ => None,
                }
            });
            ours.collect()
        }

        /// The folder of an item in the library.
        fn place(&self, id: &str) -> PathBuf {
            let parts = ["steamapps", "workshop", "content", "431960", id];
            parts
                .iter()
                .fold(self.pc.steam.clone(), |all, n| all.join(n))
        }

        fn put(&self, id: &str, project: &str) -> PathBuf {
            let place = self.place(id);
            fs::create_dir_all(&place).unwrap();
            fs::write(place.join("rain.mp4"), "x").unwrap();
            fs::write(place.join("project.json"), project).unwrap();
            place
        }

        /// Steam says that it has these, and no others.
        fn finished(&self, ids: &[&str]) {
            let ids = ids
                .iter()
                .map(|id| format!("\"{id}\" {{ \"size\" \"5\" }}"));
            let ids: String = ids.collect();
            let text = format!("\"AppWorkshop\" {{ \"WorkshopItemsInstalled\" {{ {ids} }} }}");
            let file = "Steam/steamapps/workshop/appworkshop_431960.acf";
            fs::write(self.dir.file(file), text).unwrap();
        }

        async fn pick(&self, monitor: &str, path: &Path) {
            let path = path.to_str().unwrap().to_string();
            let answer = self.wallpapers.pick(Some(monitor.into()), Some(path)).await;
            result(&answer).unwrap();
            sleep(Duration::from_secs(1)).await;
        }

        /// The monitors that have a pick, and those on which something plays.
        async fn monitors(&self) -> (Vec<String>, Vec<String>) {
            let picked = Choice::saved(&self.shared).monitors.into_keys();
            let answer = self.wallpapers.get().await;
            let plays = answer["status"]["monitors"].as_object().unwrap();
            (picked.collect(), plays.keys().cloned().collect())
        }
    }

    fn result(answer: &Value) -> Result<(), String> {
        match (answer["ok"].as_bool(), answer["error"].as_str()) {
            (Some(true), None) => Ok(()),
            (Some(false), Some(error)) => Err(error.into()),
            _ => panic!("{answer}"),
        }
    }

    /// Lets all that can go on do so.
    async fn settle() {
        sleep(Duration::from_millis(100)).await;
    }

    async fn seconds(seconds: u64) {
        sleep(Duration::from_secs(seconds)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn one_click_subscribes_and_the_item_arrives() {
        let mut rig = Rig::new();
        rig.subscribe("5").await.unwrap();
        // At once, before there is a helper.
        assert_eq!(rig.news(), ["5 asking"]);
        settle().await;
        let engine = rig.pc.steam.join("steamapps").join("common");
        let given = lock(&rig.helpers.talks)[0].engine.clone();
        assert_eq!(given, engine.join("wallpaper_engine"));
        // It isn't told anything until it can do it.
        assert_eq!(rig.told(), [[""; 0]]);
        rig.says("ready").await;
        assert_eq!(rig.told(), [["subscribe 5"]]);
        rig.says("state 5 asking").await;
        rig.says("state 5 downloading 0 0").await;
        rig.says("state 5 downloading 10 40").await;
        rig.says("state 5 downloading 10 40").await;
        assert_eq!(rig.news(), ["5 downloading", "5 downloading 10/40"]);
        // A page that is only opened now gets it with the list.
        let progress = json!({"id": "5", "wish": "subscribe", "state": "downloading", "done": 10,
            "of": 40, "why": null});
        let everything = json!({"search": "", "page": 1, "ratings": ["Everyone"]});
        let page = rig.all.browse(&everything).await;
        assert_eq!(page["items"][0]["progress"], progress, "{page}");
        rig.says("state 5 done").await;
        assert_eq!(rig.news(), ["5 done"]);
        let page = rig.all.browse(&everything).await;
        assert_eq!(page["items"][0]["progress"], Value::Null, "{page}");
        // The library has the last word.
        rig.put("5", RAIN);
        rig.finished(&["5"]);
        seconds(4).await;
        assert_eq!(rig.news(), ["5 arrived: true"]);
        // It ends by itself, for want of work.
        assert_eq!(rig.told(), [["subscribe 5"]]);
        rig.ends().await;
        assert!(!rig.helper_runs());
        assert_eq!(rig.starts(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn many_clicks_are_one_order_each_for_one_helper() {
        let mut rig = Rig::new();
        for id in ["3", "1", "3", "2", "1", "3"] {
            rig.subscribe(id).await.unwrap();
        }
        assert_eq!(rig.news(), ["3 asking", "1 asking", "2 asking"]);
        settle().await;
        rig.says("ready").await;
        let order = ["subscribe 3", "subscribe 1", "subscribe 2"];
        assert_eq!(rig.told(), [order]);
        // Also while it is at work, and after that.
        rig.says("state 3 asking").await;
        for id in ["3", "4"] {
            rig.subscribe(id).await.unwrap();
        }
        settle().await;
        assert_eq!(rig.told()[0][3..], ["subscribe 4"]);
        for id in ["3", "1", "2", "4"] {
            rig.says(&format!("state {id} done")).await;
        }
        rig.subscribe("5").await.unwrap();
        settle().await;
        assert_eq!(rig.told()[0][4..], ["subscribe 5"]);
        assert_eq!(rig.starts(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn only_one_thing_is_done_with_an_item_at_a_time() {
        let mut rig = Rig::new();
        rig.subscribe("5").await.unwrap();
        assert_eq!(rig.unsubscribe("5").await, Err(BUSY.into()));
        settle().await;
        rig.says("ready").await;
        assert_eq!(rig.told(), [["subscribe 5"]]);
        rig.says("state 5 done").await;
        rig.unsubscribe("5").await.unwrap();
        assert_eq!(rig.subscribe("5").await, Err(BUSY.into()));
        settle().await;
        assert_eq!(rig.told(), [["subscribe 5", "unsubscribe 5"]]);
        assert_eq!(rig.news(), ["5 asking", "5 done", "5 asking"]);
    }

    #[tokio::test(start_paused = true)]
    async fn only_an_items_number_is_taken() {
        let mut rig = Rig::new();
        let long = "1".repeat(21);
        for id in [
            "", "0", "05", "+5", "-5", " 5", "5\n", "5 6", "x", "٥", &long,
        ] {
            assert_eq!(rig.subscribe(id).await, Err(NO_ITEM.into()), "{id:?}");
            assert_eq!(rig.unsubscribe(id).await, Err(NO_ITEM.into()), "{id:?}");
        }
        seconds(1).await;
        assert_eq!((rig.starts(), rig.news()), (0, vec![]));
    }

    #[tokio::test(start_paused = true)]
    async fn each_of_many_that_fail_together_is_told() {
        let mut rig = Rig::new();
        for id in 1..=500 {
            rig.subscribe(&id.to_string()).await.unwrap();
        }
        assert_eq!(rig.subscribe("501").await, Err(TOO_MANY_COMING.into()));
        assert_eq!(rig.news().len(), 500);
        settle().await;
        rig.says("failed closed").await;
        let failed = (1..=500).map(|id| format!("{id} failed: {CLOSED}"));
        assert_eq!(rig.news(), failed.collect::<Vec<_>>());
    }

    #[tokio::test(start_paused = true)]
    async fn what_steam_takes_is_always_waited_for() {
        let mut rig = Rig::new();
        for id in 1..=498 {
            rig.all.wait_for(id.to_string());
        }
        rig.begun(&["1001", "1002"]).await;
        rig.news();
        // There is room for those two, and for no other.
        assert_eq!(rig.subscribe("1003").await, Err(TOO_MANY_COMING.into()));
        settle().await;
        assert_eq!(rig.told(), [["subscribe 1001", "subscribe 1002"]]);
        rig.says("state 1001 done").await;
        rig.says("state 1002 done").await;
        assert_eq!(rig.subscribe("1003").await, Err(TOO_MANY_COMING.into()));
        assert_eq!(rig.news(), ["1001 done", "1002 done"]);
        // One of them can be asked for again, and any can be got rid of.
        rig.subscribe("1").await.unwrap();
        rig.unsubscribe("1004").await.unwrap();
        rig.news();
        rig.put("1001", RAIN);
        rig.put("1002", RAIN);
        rig.finished(&["1001", "1002"]);
        seconds(4).await;
        assert_eq!(rig.news(), ["1001 arrived: true", "1002 arrived: true"]);
        rig.says("state 1 done").await;
        rig.says("state 1004 refused").await;
        rig.subscribe("1003").await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn what_the_helper_shouldnt_say_changes_nothing() {
        let mut rig = Rig::new();
        rig.subscribe("5").await.unwrap();
        settle().await;
        rig.news();
        // It isn't ready, and was not told of any item.
        rig.says("state 5 done").await;
        rig.says("ready").await;
        for line in [
            "",
            "ready",
            "state 5 gone",
            "state 6 done",
            "state 05 done",
            "state 5 done done",
            "state 5 downloading 5 <b>",
            "failed <b>",
            "subscribe 7",
            "Setting breakpad minidump AppID = 431960",
        ] {
            rig.says(line).await;
        }
        assert_eq!(rig.news(), [""; 0]);
        assert_eq!(rig.told(), [["subscribe 5"]]);
        rig.says("state 5 done").await;
        assert_eq!(rig.news(), ["5 done"]);
        rig.says("state 5 refused").await;
        assert_eq!(rig.news(), [""; 0]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_helper_that_breaks_off_leaves_nothing_waiting() {
        let mut rig = Rig::new();
        for id in ["1", "2", "3"] {
            rig.subscribe(id).await.unwrap();
        }
        settle().await;
        rig.says("ready").await;
        rig.says("state 1 downloading 1 9").await;
        rig.says("state 2 asking").await;
        rig.news();
        rig.ends().await;
        let here = format!("Steam has subscribed to it, but it isn't all here yet. {BROKEN}");
        let failed = [format!("1 failed: {here}"), format!("2 failed: {BROKEN}")];
        assert_eq!(rig.news(), failed);
        // It hadn't begun with the third: that gets another helper, but only one.
        assert_eq!(rig.starts(), 2);
        rig.says("ready").await;
        assert_eq!(rig.told()[1], ["subscribe 3"]);
        rig.ends().await;
        assert_eq!(rig.news(), [format!("3 failed: {BROKEN}")]);
        assert_eq!((rig.starts(), rig.helper_runs()), (2, false));
        // Steam goes on with what it has begun.
        rig.put("1", RAIN);
        rig.finished(&["1"]);
        seconds(4).await;
        assert_eq!(rig.news(), ["1 arrived: true"]);
        // And another click begins anew.
        rig.subscribe("2").await.unwrap();
        settle().await;
        assert_eq!((rig.starts(), rig.news()), (3, vec!["2 asking".into()]));
    }

    #[tokio::test(start_paused = true)]
    async fn a_helper_that_ends_before_it_is_ready_is_enough() {
        let mut rig = Rig::new();
        rig.subscribe("1").await.unwrap();
        settle().await;
        rig.ends().await;
        assert_eq!(
            rig.news(),
            ["1 asking".into(), format!("1 failed: {BROKEN}")]
        );
        assert_eq!(rig.starts(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_minute_without_news_is_the_end() {
        let mut rig = Rig::new();
        let silent = |id: &str| format!("{id} failed: {SILENT}");
        // It never gets ready.
        rig.subscribe("1").await.unwrap();
        seconds(59).await;
        assert_eq!(rig.news(), ["1 asking"]);
        seconds(2).await;
        assert_eq!(rig.news(), [silent("1")]);
        assert!(!rig.helper_runs());
        // Or it says nothing new of what it was told.
        rig.begun(&["1", "2"]).await;
        rig.news();
        for done in 1..5 {
            seconds(50).await;
            rig.says(&format!("state 1 downloading {done} 9")).await;
        }
        assert_eq!(rig.news().len(), 4);
        for _ in 0..5 {
            seconds(11).await;
            rig.says("state 1 downloading 4 9").await;
            rig.says("state 2 asking").await;
        }
        assert_eq!(rig.news(), [""; 0]);
        seconds(6).await;
        let here = format!("Steam has subscribed to it, but it isn't all here yet. {SILENT}");
        assert_eq!(rig.news(), [format!("1 failed: {here}"), silent("2")]);
        assert!(!rig.helper_runs());
        assert_eq!(rig.starts(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn what_stands_in_the_way_is_said() {
        for (word, why) in [
            ("closed", CLOSED),
            ("refused", UNWILLING),
            ("missing", NO_LIBRARY),
            ("unfit", UNFIT),
            ("admin", ADMIN),
        ] {
            let mut rig = Rig::new();
            rig.subscribe("1").await.unwrap();
            rig.subscribe("2").await.unwrap();
            settle().await;
            rig.news();
            rig.says(&format!("failed {word}")).await;
            let failed = ["1", "2"].map(|id| format!("{id} failed: {why}"));
            assert_eq!(rig.news(), failed);
            assert_eq!((rig.starts(), rig.helper_runs()), (1, false));
        }
        // The helper doesn't see one with more rights than its own.
        let mut rig = Rig::new();
        rig.helpers.steam_runs.store(true, Relaxed);
        rig.subscribe("1").await.unwrap();
        settle().await;
        rig.says("failed closed").await;
        assert_eq!(
            rig.news(),
            ["1 asking".into(), format!("1 failed: {UNHEARD}")]
        );
        // Steam is closed in the middle, which takes it a moment.
        rig.begun(&["1"]).await;
        rig.news();
        rig.says("failed closed").await;
        assert_eq!(rig.news(), [format!("1 failed: {CLOSED}")]);
    }

    #[tokio::test(start_paused = true)]
    async fn without_a_helper_every_item_fails() {
        let mut rig = Rig::new();
        *lock(&rig.helpers.broken) = Some("It is broken.".into());
        rig.subscribe("1").await.unwrap();
        settle().await;
        assert_eq!(rig.news(), ["1 asking", "1 failed: It is broken."]);
        *lock(&rig.helpers.broken) = Some("panic".into());
        rig.subscribe("1").await.unwrap();
        settle().await;
        // What went wrong is for the log.
        assert_eq!(
            rig.news(),
            ["1 asking".into(), format!("1 failed: {BROKEN}")]
        );
        let log = || fs::read_to_string(rig.dir.0.join("data").join("app.log")).unwrap();
        assert!(log().contains("steam helper: "), "{}", log());
        *lock(&rig.helpers.broken) = None;
        let engine = lock(&rig.pc.engine).take();
        rig.subscribe("1").await.unwrap();
        settle().await;
        assert_eq!(rig.news()[1], format!("1 failed: {NO_ENGINE}"));
        assert_eq!(rig.starts(), 0);
        // It is looked for every time.
        *lock(&rig.pc.engine) = engine;
        rig.subscribe("1").await.unwrap();
        settle().await;
        assert_eq!(rig.starts(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_fault_of_our_own_leaves_nothing_waiting() {
        let mut rig = Rig::new();
        rig.begun(&["1", "2"]).await;
        rig.news();
        rig.says("panic").await;
        let failed = ["1", "2"].map(|id| format!("{id} failed: {BROKEN}"));
        assert_eq!(rig.news(), failed);
        assert!(!rig.helper_runs());
        rig.subscribe("1").await.unwrap();
        settle().await;
        assert_eq!(rig.starts(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_download_can_be_given_up() {
        let mut rig = Rig::new();
        rig.begun(&["1", "2"]).await;
        rig.says("state 1 downloading 1 9").await;
        rig.news();
        // Not while Steam hasn't answered yet.
        assert_eq!(rig.unsubscribe("2").await, Err(BUSY.into()));
        rig.unsubscribe("1").await.unwrap();
        rig.says("state 1 downloading 2 9").await; // was on its way
        let orders = ["subscribe 1", "subscribe 2", "unsubscribe 1"];
        assert_eq!(rig.told(), [orders]);
        assert_eq!(rig.news(), ["1 asking"]);
        assert_eq!(rig.subscribe("1").await, Err(BUSY.into()));
        rig.says("state 1 asking").await;
        rig.says("state 1 gone").await;
        seconds(1).await;
        assert_eq!(rig.news(), ["1 gone"]);
        // Nobody waits for it any more, but for the other.
        rig.says("state 2 downloading 1 9").await;
        rig.ends().await;
        let news = rig.news();
        assert!(news[1].starts_with("2 failed: "), "{news:?}");
        assert_eq!((news.len(), rig.starts()), (2, 1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_download_that_cant_be_given_up_still_arrives() {
        let mut rig = Rig::new();
        rig.begun(&["5", "6"]).await;
        for id in ["5", "6"] {
            rig.says(&format!("state {id} downloading 1 9")).await;
            rig.unsubscribe(id).await.unwrap();
        }
        settle().await;
        rig.news();
        rig.says("state 5 asking").await;
        rig.says("state 5 refused").await;
        rig.says("failed closed").await;
        let still = "Steam has subscribed to it, but it isn't all here yet.";
        let failed = [
            format!("5 failed: {still} {NOT_UNSUBSCRIBED}"),
            format!("6 failed: {still} {CLOSED}"),
        ];
        assert_eq!(rig.news(), failed);
        rig.put("5", RAIN);
        rig.finished(&["5"]);
        seconds(4).await;
        assert_eq!(rig.news(), ["5 arrived: true"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_preset_can_be_played_once_its_base_arrives() {
        let mut rig = Rig::new();
        let look = rig.put("5", r#"{"title": "Look", "dependency": "6", "preset": {}}"#);
        rig.finished(&["5"]);
        rig.wallpapers.begin().await;
        let everything = json!({"search": "", "page": 1, "ratings": ["Everyone"]});
        // In the library, and in Steam's list: what the page knows of it.
        let known = || async {
            let mine = rig.wallpapers.get().await["items"].take();
            let mine = mine.as_array().unwrap().iter();
            let mine = mine.clone().find(|item| item["path"] == json!(look));
            let listed = rig.all.browse(&everything).await["items"][0].take();
            [mine.unwrap().clone(), listed]
                .map(|item| (item["trouble"].clone(), item["needs"].clone()))
        };
        let missing = "The wallpaper this preset is based on isn't installed.";
        let missing = (json!(missing), json!("6"));
        assert_eq!(known().await, [missing.clone(), missing]);
        // Nobody has asked for that one.
        assert_eq!(rig.starts(), 0);

        rig.begun(&["6"]).await;
        rig.says("state 6 done").await;
        rig.put("6", RAIN);
        rig.finished(&["5", "6"]);
        seconds(4).await;
        assert_eq!(
            known().await,
            [(Value::Null, Value::Null), (Value::Null, Value::Null)]
        );
        let news = rig.news();
        assert_eq!(news.last().unwrap(), "6 arrived: true");
    }

    #[tokio::test(start_paused = true)]
    async fn one_that_steam_refuses_doesnt_stop_the_others() {
        let mut rig = Rig::new();
        rig.begun(&["1", "2"]).await;
        rig.unsubscribe("3").await.unwrap();
        settle().await;
        rig.news();
        rig.says("state 1 refused").await;
        rig.says("state 2 done").await;
        rig.says("state 3 refused").await;
        let one = format!("1 failed: {NOT_SUBSCRIBED}");
        let three = format!("3 failed: {NOT_UNSUBSCRIBED}");
        assert_eq!(rig.news(), [one, "2 done".into(), three]);
    }

    #[tokio::test(start_paused = true)]
    async fn an_order_that_comes_too_late_goes_to_the_next_helper() {
        let mut rig = Rig::new();
        rig.begun(&["1"]).await;
        rig.says("state 1 done").await;
        seconds(9).await;
        rig.subscribe("2").await.unwrap();
        settle().await;
        assert_eq!(rig.told(), [["subscribe 1", "subscribe 2"]]);
        rig.ends().await; // it had made up its mind before
        rig.says("ready").await;
        assert_eq!(rig.told()[1], ["subscribe 2"]);
        rig.says("state 2 done").await;
        rig.news();
        // One that doesn't end for want of work is ended.
        seconds(61).await;
        assert!(!rig.helper_runs());
        assert_eq!(rig.starts(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn what_plays_is_stopped_before_it_is_unsubscribed_from() {
        let mut rig = Rig::new();
        let rain = rig.put("5", RAIN);
        // One that is only another look of the first.
        let look = rig.put("6", r#"{"title": "Look", "dependency": "5", "preset": {}}"#);
        let other = rig.put("7", RAIN);
        rig.finished(&["5", "6", "7"]);
        rig.wallpapers.begin().await;
        rig.pick("a", &rain).await;
        rig.pick("b", &look).await;
        let both = || {
            (
                vec!["a".to_string(), "b".into()],
                vec!["a".to_string(), "b".into()],
            )
        };
        assert_eq!(rig.monitors().await, both());

        rig.unsubscribe("5").await.unwrap();
        settle().await;
        // Not for a helper that may not even get ready.
        assert_eq!(rig.monitors().await, both());
        rig.says("ready").await;
        assert_eq!(rig.told(), [[""; 0]]); // the players still end
        seconds(1).await;
        assert_eq!(rig.monitors().await, (vec![], vec![]));
        assert_eq!(rig.told(), [["unsubscribe 5"]]);
        rig.says("state 5 asking").await;
        rig.says("state 5 gone").await;
        // It has to end before Steam deletes the files. The page hears of it then.
        assert_eq!(rig.told(), [["unsubscribe 5", "quit"]]);
        rig.ends().await;
        seconds(5).await;
        assert_eq!(rig.news(), ["5 asking"]);
        fs::remove_dir_all(&rain).unwrap();
        rig.finished(&["6", "7"]);
        seconds(2).await;
        assert_eq!(rig.news(), ["5 gone"]);
        let answer = rig.wallpapers.get().await;
        let items = answer["items"].as_array().unwrap();
        assert!(items.iter().all(|item| item["path"] != json!(rain)));

        // Another one's goes on.
        rig.pick("a", &other).await;
        rig.unsubscribe("6").await.unwrap();
        settle().await;
        rig.says("ready").await;
        assert_eq!(rig.told()[1], ["unsubscribe 6"]);
        assert_eq!(rig.monitors().await, (vec!["a".into()], vec!["a".into()]));

        // What was taken off for nothing is said.
        rig.unsubscribe("7").await.unwrap();
        seconds(1).await;
        assert_eq!(rig.monitors().await, (vec![], vec![]));
        rig.news();
        rig.says("state 6 refused").await;
        rig.says("failed closed").await;
        assert_eq!(
            rig.news(),
            [
                format!("6 failed: {NOT_UNSUBSCRIBED}"),
                format!("7 failed: {CLOSED} {TAKEN_OFF}"),
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn what_was_just_replaced_is_waited_for_as_well() {
        const SCENE: &str = r#"{"title": "Sea", "type": "scene", "file": "scene.pkg"}"#;
        let rig = Rig::new();
        let rain = rig.put("5", RAIN);
        let look = rig.put("6", r#"{"title": "Look", "dependency": "5", "preset": {}}"#);
        let [sea, storm] = ["7", "8"].map(|id| {
            let place = rig.put(id, SCENE);
            fs::write(place.join("scene.pkg"), "x").unwrap();
            place
        });
        rig.finished(&["5", "6", "7", "8"]);
        let engine = lock(&rig.pc.engine).clone().unwrap();
        fs::create_dir_all(engine).unwrap();
        rig.wallpapers.begin().await;
        rig.pick("a", &rain).await;
        rig.pick("b", &look).await;
        // The next ones have no picture yet, so the old ones stay.
        rig.pc.stage.send_replace(Stage::Loading);
        rig.pick("a", &sea).await;
        rig.pick("b", &sea).await;
        rig.unsubscribe("5").await.unwrap();
        settle().await;
        rig.says("ready").await;
        seconds(2).await;
        assert_eq!(rig.told(), [[""; 0]]);
        rig.pc.stage.send_replace(Stage::Shown);
        settle().await;
        assert_eq!(rig.told(), [[""; 0]]); // the old ones still end
        seconds(1).await;
        assert_eq!(rig.told(), [["unsubscribe 5"]]);
        let both = vec!["a".to_string(), "b".into()];
        assert_eq!(rig.monitors().await, (both.clone(), both));

        // Not for ever.
        rig.pc.stage.send_replace(Stage::Loading);
        rig.pick("a", &storm).await;
        rig.unsubscribe("7").await.unwrap();
        seconds(4).await;
        assert_eq!(rig.told(), [["unsubscribe 5"]]);
        seconds(2).await;
        assert_eq!(rig.told(), [["unsubscribe 5", "unsubscribe 7"]]);
    }

    #[tokio::test(start_paused = true)]
    async fn files_that_stay_a_while_are_no_failure() {
        let mut rig = Rig::new();
        rig.put("5", RAIN);
        rig.finished(&["5"]);
        rig.unsubscribe("5").await.unwrap();
        settle().await;
        rig.says("ready").await;
        rig.says("state 5 gone").await;
        // A click meanwhile is for the next helper, as this one is to end. It is
        // ended if it doesn't.
        rig.subscribe("6").await.unwrap();
        seconds(9).await;
        assert_eq!((rig.starts(), rig.helper_runs()), (1, true));
        seconds(2).await;
        assert_eq!(rig.starts(), 2);
        rig.says("ready").await;
        assert_eq!(
            rig.told(),
            [["unsubscribe 5", "quit"], ["subscribe 6", ""]].map(|t| {
                t.into_iter()
                    .filter(|line| !line.is_empty())
                    .collect::<Vec<_>>()
            })
        );
        assert_eq!(rig.news(), ["5 asking", "6 asking"]);
        seconds(20).await;
        assert_eq!(rig.news(), [format!("5 gone: {LATER}")]);
        // The page hears of it again once they are.
        seconds(5 * 60).await;
        fs::remove_dir_all(rig.place("5")).unwrap();
        rig.finished(&[]);
        seconds(5).await;
        let news = rig.news();
        assert_eq!(news.last().unwrap(), "5 gone");
        let answer = rig.wallpapers.get().await;
        assert_eq!(answer["items"], json!([]));
    }

    #[tokio::test(start_paused = true)]
    async fn files_that_stay_are_forgotten_when_it_is_subscribed_to_again() {
        let mut rig = Rig::new();
        rig.put("5", RAIN);
        rig.finished(&["5"]);
        rig.unsubscribe("5").await.unwrap();
        settle().await;
        rig.says("ready").await;
        rig.says("state 5 gone").await;
        rig.ends().await;
        seconds(31).await;
        assert_eq!(rig.news(), ["5 asking".into(), format!("5 gone: {LATER}")]);
        rig.begun(&["5"]).await;
        seconds(5).await;
        rig.finished(&[]); // Steam brings it up to date
        rig.says("state 5 downloading 1 9").await;
        seconds(5).await;
        assert_eq!(rig.news(), ["5 asking", "5 downloading 1/9"]);
    }

    #[tokio::test(start_paused = true)]
    async fn files_that_stay_are_not_looked_for_for_ever() {
        let mut rig = Rig::new();
        rig.put("5", RAIN);
        rig.finished(&["5"]);
        rig.unsubscribe("5").await.unwrap();
        settle().await;
        rig.says("ready").await;
        rig.says("state 5 gone").await;
        rig.ends().await;
        seconds(16 * 60).await;
        rig.news();
        rig.finished(&[]);
        seconds(60).await;
        assert_eq!(rig.news(), [""; 0]);
    }

    #[tokio::test(start_paused = true)]
    async fn what_is_unsubscribed_from_is_not_waited_for() {
        let mut rig = Rig::new();
        result(&rig.all.open(Some("5".into())).await).unwrap();
        rig.unsubscribe("5").await.unwrap();
        settle().await;
        rig.says("ready").await;
        rig.says("state 5 gone").await;
        seconds(1).await;
        assert_eq!(rig.news(), ["5 asking", "5 gone"]);
        seconds(20 * 60).await;
        assert_eq!(rig.news(), [""; 0]);
    }
}

/// With the real helper and a made-up `steam_api64.dll`. The helper is there once the
/// whole workspace was built for its tests.
#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use crate::job::Job;
    use crate::testdir::TestDir;

    struct Rig {
        dir: TestDir,
        /// The helper ends with it.
        _job: Job,
        helper: Box<dyn Helper>,
    }

    impl Rig {
        /// `does` and `cfg` are what steam_api64.rs knows.
        fn new(does: &str, cfg: Option<&str>) -> Rig {
            let dir = TestDir::new();
            made_up_steam::build(&dir.0, cfg);
            Rig::with(dir, does)
        }

        fn with(dir: TestDir, does: &str) -> Rig {
            assert!(
                crate::launcher::is_admin(),
                "Run this test in a terminal that was opened as administrator."
            );
            std::fs::write(dir.0.join("does.txt"), does).unwrap();
            let tests = std::env::current_exe().unwrap();
            // How far below it cargo puts the tests has changed with its version.
            let mut near = tests.ancestors().map(|dir| dir.join("rgb-steam.exe"));
            let program = near.find(|program| program.is_file());
            let program = program.expect("cargo build -p rgb-steam makes it");
            let job = Job::new().unwrap();
            let helper = program::start(&program, &dir.0, &job).unwrap();
            Rig {
                dir,
                _job: job,
                helper,
            }
        }

        async fn hear(&mut self) -> Option<Said> {
            let line = timeout(Duration::from_secs(30), self.helper.hear()).await;
            let line = line.expect("it says nothing and doesn't end")?;
            Some(Said::read(&line).unwrap_or_else(|| panic!("{line:?}")))
        }

        /// All that it says from now on.
        async fn rest(&mut self) -> Vec<Said> {
            let mut all = Vec::new();
            while let Some(said) = self.hear().await {
                all.push(said);
            }
            all
        }

        /// What the made-up Steam was asked for.
        fn calls(&self) -> Vec<String> {
            let calls = std::fs::read_to_string(self.dir.0.join("calls.txt"));
            calls
                .unwrap_or_default()
                .lines()
                .map(String::from)
                .collect()
        }
    }

    #[tokio::test]
    async fn the_real_helper_subscribes_and_ends_it_again() {
        for (cfg, init, ugc) in [(None, "InitFlat", 21), (Some("older"), "Init", 14)] {
            let mut rig = Rig::new("", cfg);
            assert_eq!(rig.hear().await, Some(Said::Ready));
            rig.helper.tell(Order::Subscribe(5));
            assert_eq!(rig.hear().await, Some(Said::State(5, State::Asking)));
            let mut last = 0;
            let mut said = rig.hear().await.unwrap();
            while let Said::State(5, State::Downloading { done, of }) = said {
                // At first Steam doesn't say how much it is.
                assert!((done, of) == (0, 0) || (done > last && of == 4_000_000_000));
                last = done;
                said = rig.hear().await.unwrap();
            }
            assert_eq!(said, Said::State(5, State::Done));
            assert!(last > 0);
            rig.helper.tell(Order::Unsubscribe(5));
            assert_eq!(rig.hear().await, Some(Said::State(5, State::Asking)));
            assert_eq!(rig.hear().await, Some(Said::State(5, State::Gone)));
            rig.helper.tell(Order::Quit);
            assert_eq!(rig.hear().await, None);
            let calls = [
                format!("{init} 431960 431960"),
                format!("SubscribeItem v{ugc:03} 5"),
                format!("UnsubscribeItem v{ugc:03} 5"),
                "Shutdown".into(),
            ];
            assert_eq!(rig.calls(), calls);
        }
    }

    #[tokio::test]
    async fn the_real_helper_says_what_is_wrong() {
        let failed = |trouble| vec![Said::Failed(trouble)];
        for (does, cfg, trouble) in [
            ("closed", None, Trouble::Closed),
            ("refuses", None, Trouble::Refused),
            ("", Some("lacking"), Trouble::Unfit),
        ] {
            assert_eq!(Rig::new(does, cfg).rest().await, failed(trouble), "{does}");
        }
        let empty = Rig::with(TestDir::new(), "").rest().await;
        assert_eq!(empty, failed(Trouble::Missing));
        let asking = Said::State(5, State::Asking);
        for (does, last) in [("ends", failed(Trouble::Closed)), ("crashes", vec![])] {
            let mut rig = Rig::new(does, None);
            assert_eq!(rig.hear().await, Some(Said::Ready));
            rig.helper.tell(Order::Subscribe(5));
            let mut said = rig.rest().await;
            if said.first() == Some(&asking) {
                said.remove(0);
            }
            assert_eq!(said, last, "{does}");
        }
    }
}
