//! Browsing Steam's Workshop: asks Steam for its lists, opens an item in Steam,
//! and tells when Steam has downloaded it. Subscribing is in steam.rs.

use crate::steam::{Start, Steam};
use crate::wallpapers::{answered, blocking, kind_for_page, CantPlay, Wallpapers};
use async_trait::async_trait;
use rgb_core::settings::Shared;
use rgb_core::updater::Response;
use rgb_core::wallpapers::workshop::{
    self, resolutions, Ask, Found, Page, Query, Sort, Tags, Unreadable, CATEGORIES, GENRES,
    MAX_ANSWER, ONLY, RATINGS, RESOLUTIONS, TYPES,
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::Mutex as AsyncMutex;
use tokio::time::{sleep, sleep_until, timeout, Instant};
use url::Url;

/// Between two questions to Steam.
const PAUSE: Duration = Duration::from_secs(1);
const ANSWER_WITHIN: Duration = Duration::from_secs(20);
const MAX_REDIRECTS: usize = 5;
/// Answers are kept for so long, and no more than so many.
const KEEP_FOR: Duration = Duration::from_secs(10 * 60);
const KEEP: usize = 50;

/// It takes far less.
const OPEN_WITHIN: Duration = Duration::from_secs(30);
/// Between two looks whether Steam has downloaded what was opened.
const LOOK_EVERY: Duration = Duration::from_secs(3);
/// By then the user has subscribed to it, or doesn't want to.
const WAIT_FOR: Duration = Duration::from_secs(15 * 60);
/// More than anyone clicks together in that time. One look is for all of them.
const MAX_WAITING: usize = 500;

const NO_ANSWER: &str = "Steam can't be reached. Is this PC connected to the internet?";
const TOO_SLOW: &str = "Steam took too long to answer.";
const TOO_MANY: &str = "Steam says there were too many requests. Try again in a minute.";
const DIFFERENT: &str =
    "Steam's Workshop page isn't what RGB Studio expects, so it can't be shown here.";
/// The page of 1.4.0 has no other choice of ratings.
const NOT_FOR_ALL: &str =
    "This one isn't rated for everyone. Switch on \"Show adult content\" to see it.";
const NOT_RATED: &str = "This one has no age rating. Choose all under \"Age rating\" to see it.";
const REPLACED: &str = "Something else was searched for since.";
pub(crate) const NO_ITEM: &str = "This isn't the number of a Workshop item.";
const NOT_OPENED: &str = "Windows took too long to open Steam.";
pub(crate) const TOO_MANY_COMING: &str =
    "Too many wallpapers are still on their way from Steam. Try again once some are here.";
const NOT_YET: &str = "Steam hasn't downloaded it so far. Click to try again.";
/// Steam has it, but the library has something else, or couldn't be read.
const ELSEWHERE: &str = "Steam has downloaded it. Look for it in My wallpapers, with Rescan.";

/// Sends the requests. It must not follow redirects by itself: every address is
/// checked here first.
#[async_trait]
pub trait Web: Send + Sync {
    /// Sends a GET, or a POST with this form, and returns as soon as the headers
    /// are there. Any status is an answer, not an error.
    async fn send(&self, url: &Url, form: Option<&str>) -> Result<Response, String>;
}

/// Has Steam open an address, with the rights of the user at the desktop. May
/// take a moment. The error is for the user.
pub type Open = Box<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// A handle; clones share the same.
#[derive(Clone)]
pub struct Workshop(pub(crate) Arc<Inner>);

pub(crate) struct Inner {
    pub(crate) shared: Arc<Shared>,
    pub(crate) wallpapers: Wallpapers,
    pub(crate) steam: Steam,
    web: Arc<dyn Web>,
    open: Open,
    /// When Steam has answered the last time. Held by the one who asks.
    turn: AsyncMutex<Option<Instant>>,
    /// The newest last.
    kept: Mutex<Vec<Kept>>,
    /// What was asked for last, as its first page.
    newest: Mutex<Option<Query>>,
    /// What the user has opened in Steam. As long as there is any, one task looks
    /// after them. The oldest first.
    waiting: Mutex<Vec<Waiting>>,
}

struct Kept {
    ask: Ask,
    page: Arc<Page>,
    since: Instant,
}

struct Waiting {
    id: String,
    until: Instant,
}

/// Why there is no list.
#[derive(Debug, PartialEq)]
struct Trouble {
    /// For the user.
    text: String,
    /// Steam has changed something, so asking again won't help.
    unreadable: bool,
    /// More about it, for the log.
    details: Option<String>,
}

impl Trouble {
    fn new(text: &str, details: impl Into<Option<String>>) -> Trouble {
        Trouble {
            text: text.into(),
            unreadable: false,
            details: details.into(),
        }
    }

    fn unreadable(details: String) -> Trouble {
        Trouble {
            unreadable: true,
            ..Trouble::new(DIFFERENT, details)
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Workshop {
    pub fn on(
        shared: Arc<Shared>,
        wallpapers: Wallpapers,
        web: Arc<dyn Web>,
        open: Open,
        start: Start,
    ) -> Workshop {
        Workshop(Arc::new(Inner {
            shared,
            wallpapers,
            steam: Steam::new(start),
            web,
            open,
            turn: AsyncMutex::default(),
            kept: Mutex::default(),
            newest: Mutex::default(),
            waiting: Mutex::default(),
        }))
    }

    // ---------- the list ----------

    /// A page of what the page searches for.
    pub async fn browse(&self, query: &Value) -> Value {
        let has_switch = query["adult"].is_boolean() && !query["ratings"].is_array();
        let query = query_of(query);
        let page = match self.page(&query, has_switch).await {
            Ok(page) => page,
            Err(trouble) => {
                let Trouble {
                    text,
                    unreadable,
                    details,
                } = trouble;
                if let Some(details) = details {
                    self.log(format!("workshop: {details}")).await;
                }
                return json!({"ok": false, "error": text, "unreadable": unreadable});
            }
        };
        let ids = page.items.iter().map(|item| item.id.clone()).collect();
        let there = self.0.wallpapers.there(ids).await;
        let item = |item: &Found| {
            let there = there.get(&item.id).map(Result::as_ref);
            json!({
                "id": item.id,
                "title": item.title,
                "picture": item.picture,
                "kind": item.kind.map(kind_for_page),
                "subscribers": item.subscribers,
                "size": item.size,
                "path": there.and_then(Result::ok),
                "trouble": there.and_then(Result::err).map(|trouble| &trouble.why),
                "needs": there.and_then(Result::err).and_then(|trouble| trouble.needs.as_ref()),
                "progress": self.progress(&item.id),
            })
        };
        json!({
            "ok": true,
            "items": page.items.iter().map(item).collect::<Vec<_>>(),
            "page": query.page,
            "pages": page.pages,
            "count": page.count,
        })
    }

    /// `has_switch`: whoever asks has "Show adult content", and no ratings.
    async fn page(&self, query: &Query, has_switch: bool) -> Result<Arc<Page>, Trouble> {
        let ask = query.ask();
        let page = self.answer(query, &ask).await?;
        // In a list they are left out already.
        let hidden = |item: &&Found| !item.is_rated(&query.ratings);
        match page.items.iter().find(hidden) {
            Some(item) if matches!(ask, Ask::Item(..)) => {
                let text = not_shown(&item.ratings, has_switch);
                Err(Trouble::new(&text, None))
            }
            _ => Ok(page),
        }
    }

    /// A kept one, or Steam's. Steam is asked one thing at a time, and what nobody
    /// waits for any more, as the user has typed on, isn't asked at all.
    async fn answer(&self, query: &Query, ask: &Ask) -> Result<Arc<Page>, Trouble> {
        let list = Some(Query {
            page: 1,
            ..query.clone()
        });
        lock(&self.0.newest).clone_from(&list);
        if *ask == Ask::Nothing {
            return Ok(Arc::default());
        }
        if let Some(page) = self.kept(ask) {
            return Ok(page);
        }
        let mut last = self.0.turn.lock().await;
        if let Some(page) = self.kept(ask) {
            return Ok(page);
        }
        if let Some(last) = *last {
            sleep_until(last + PAUSE).await;
        }
        if *lock(&self.0.newest) != list {
            return Err(Trouble::new(REPLACED, None));
        }
        let answer = timeout(ANSWER_WITHIN, fetch(&*self.0.web, ask)).await;
        *last = Some(Instant::now());
        let answer = answer.map_err(|_| Trouble::new(TOO_SLOW, None))??;
        let mut page = read(ask, query.page, answer).await?;
        let before = page.items.len();
        if matches!(ask, Ask::List(_)) {
            let others = keep_rated(&mut page, &query.ratings);
            if page.items.is_empty() && others {
                // Steam doesn't go by the ratings any more.
                let ratings = query.ratings.join(" or ");
                let why = format!("none of Steam's {before} items is rated {ratings}");
                return Err(Trouble::unreadable(why));
            }
        }
        let page = Arc::new(page);
        self.keep(ask, &page);
        Ok(page)
    }

    fn kept(&self, ask: &Ask) -> Option<Arc<Page>> {
        let mut all = lock(&self.0.kept);
        all.retain(|kept| kept.since.elapsed() < KEEP_FOR);
        let kept = all.iter().find(|kept| kept.ask == *ask);
        kept.map(|kept| kept.page.clone())
    }

    fn keep(&self, ask: &Ask, page: &Arc<Page>) {
        let mut all = lock(&self.0.kept);
        if all.len() >= KEEP {
            all.remove(0);
        }
        all.push(Kept {
            ask: ask.clone(),
            page: page.clone(),
            since: Instant::now(),
        });
    }

    pub(crate) async fn log(&self, line: String) {
        let shared = self.0.shared.clone();
        let _ = blocking(move || shared.store.log(&line)).await;
    }

    // ---------- Steam ----------

    /// Opens an item in Steam, where the user can subscribe to it, and waits for
    /// it: `workshop-arrived` tells how that ended. Without a number it is the
    /// whole Workshop.
    pub async fn open(&self, id: Option<String>) -> Value {
        let going = self.0.steam.going();
        let opened = match id.as_deref() {
            Some(id) if !self.has_room_for(id, going) => Err(TOO_MANY_COMING.into()),
            id => self.open_in_steam(id).await,
        };
        match (&opened, id) {
            (Ok(()), Some(id)) => self.wait_for(id),
            (Ok(()), None) => {}
            (Err(e), _) => self.log(format!("Steam wasn't opened: {e}")).await,
        }
        answered(opened)
    }

    async fn open_in_steam(&self, id: Option<&str>) -> Result<(), String> {
        let address = workshop::in_steam(id).ok_or(NO_ITEM)?;
        let all = self.clone();
        let open = blocking(move || (all.0.open)(&address));
        let opened = timeout(OPEN_WITHIN, open).await;
        opened.map_err(|_| NOT_OPENED)??
    }

    /// Whether this one can be waited for too, or is already. `going`: how many the
    /// helper is at, which may all have to be waited for.
    pub(crate) fn has_room_for(&self, id: &str, going: usize) -> bool {
        let waiting = lock(&self.0.waiting);
        waiting.len() + going < MAX_WAITING || waiting.iter().any(|one| one.id == id)
    }

    /// Steam may have it by now, so it is never refused here: ask `has_room_for` before.
    pub(crate) fn wait_for(&self, id: String) {
        let mut waiting = lock(&self.0.waiting);
        let first = waiting.is_empty();
        waiting.retain(|one| one.id != id); // from now on again
        waiting.push(Waiting {
            id,
            until: Instant::now() + WAIT_FOR,
        });
        if first {
            let all = self.clone();
            tokio::spawn(async move { all.look_after_waiting().await });
        }
    }

    /// Without a word: the page hears otherwise what became of it.
    pub(crate) fn stop_waiting_for(&self, id: &str) {
        lock(&self.0.waiting).retain(|one| one.id != id);
    }

    /// Until nothing is waited for any more.
    async fn look_after_waiting(self) {
        loop {
            sleep(LOOK_EVERY).await;
            let ids = lock(&self.0.waiting).iter().map(|w| w.id.clone()).collect();
            let here = self.0.wallpapers.downloaded(ids).await;
            let there = if here.is_empty() {
                Default::default()
            } else {
                if let Err(e) = self.0.wallpapers.read_again().await {
                    self.log(format!("no new list of wallpapers: {e}")).await;
                }
                self.0.wallpapers.there(here.clone()).await
            };
            let mut waiting = lock(&self.0.waiting);
            waiting.retain(|one| {
                let here = here.contains(&one.id);
                let waits = !here && Instant::now() < one.until;
                if !waits {
                    let otherwise = if here { ELSEWHERE } else { NOT_YET };
                    self.ended(&one.id, there.get(&one.id), otherwise);
                }
                waits
            });
            if waiting.is_empty() {
                return;
            }
        }
    }

    /// Nobody waits for this one any more. `listed`: the library has it, so `why`
    /// is what that says of it. Else it is `otherwise`.
    fn ended(&self, id: &str, there: Option<&Result<String, CantPlay>>, otherwise: &str) {
        let (path, why) = match there {
            Some(Ok(path)) => (Some(path), None),
            Some(Err(trouble)) => (None, Some(trouble.why.as_str())),
            None => (None, Some(otherwise)),
        };
        let what = json!({"id": id, "path": path, "why": why, "listed": there.is_some()});
        self.0.shared.emit("workshop-arrived", what);
    }
}

/// What the page can choose from, as `query_of` takes it.
pub fn filters() -> Value {
    let resolutions = RESOLUTIONS.iter().map(|some| {
        let one = |tag: &&str| json!({"tag": tag, "label": &tag[some.begins.len()..]});
        json!({"name": some.name, "tags": some.tags.iter().map(one).collect::<Vec<_>>()})
    });
    json!({
        "only": ONLY,
        "types": TYPES,
        "categories": CATEGORIES,
        "ratings": RATINGS,
        "resolutions": resolutions.collect::<Vec<_>>(),
        "genres": GENRES,
    })
}

/// What the page asks for. Anything it can't ask for counts as left out.
fn query_of(query: &Value) -> Query {
    let first = Query::default();
    let search = query["search"].as_str().unwrap_or("");
    let sort = match query["sort"].as_str() {
        Some("trend") => Sort::Trend,
        Some("topRated") => Sort::TopRated,
        Some("newest") => Sort::Newest,
        Some("updated") => Sort::Updated,
        Some("mostSubscribed") => Sort::MostSubscribed,
        _ => Sort::Match, // of nothing: what is popular
    };
    // How the page of 1.4.0 asks.
    let types = match query["kind"].as_str() {
        Some("scene") => vec!["Scene"],
        Some("video") => vec!["Video"],
        Some("web") => vec!["Web"],
        _ => first.types,
    };
    let ratings = match query["adult"] == true {
        true => RATINGS.into(),
        false => first.ratings,
    };
    let number = |key: &str| {
        let number = query[key].as_u64();
        number.map(|n| u32::try_from(n).unwrap_or(u32::MAX))
    };
    let genres = &query["genres"];
    let query = Query {
        search: search.into(),
        sort,
        days: number("days").unwrap_or(first.days),
        only: chosen(&query["only"], ONLY).unwrap_or(first.only),
        types: chosen(&query["types"], TYPES).unwrap_or(types),
        categories: chosen(&query["categories"], CATEGORIES).unwrap_or(first.categories),
        ratings: chosen(&query["ratings"], RATINGS).unwrap_or(ratings),
        resolutions: chosen(&query["resolutions"], resolutions()).unwrap_or(first.resolutions),
        wanted: chosen(&genres["wanted"], GENRES).unwrap_or(first.wanted),
        hidden: chosen(&genres["hidden"], GENRES).unwrap_or(first.hidden),
        page: number("page").unwrap_or(first.page),
    };
    query.tidied()
}

/// Those of `all` that the page names, always in the same order, so that the same
/// wishes are the same question. None if it names no list.
fn chosen(wishes: &Value, all: impl IntoIterator<Item = &'static str>) -> Option<Tags> {
    let wishes = wishes.as_array()?;
    let all = all.into_iter();
    Some(all.filter(|tag| wishes.iter().any(|w| w == tag)).collect())
}

/// Steam's answer, as long as it stays on the host that was asked.
async fn fetch(web: &dyn Web, ask: &Ask) -> Result<Vec<u8>, Trouble> {
    let (first, form) = match ask {
        Ask::List(url) => (url, None),
        Ask::Item(url, form) => (url, Some(form.as_str())),
        Ask::Nothing => unreachable!("nobody asks for nothing"),
    };
    let mut url = first.clone();
    for _ in 0..=MAX_REDIRECTS {
        let answer = web.send(&url, form).await;
        let answer = answer.map_err(|e| Trouble::new(NO_ANSWER, e))?;
        match answer.status {
            200 => return body(answer).await,
            301 | 302 | 303 | 307 | 308 => {
                let to = answer.location.unwrap_or_default();
                let to = url.join(&to).ok().filter(|to| same_host(to, first));
                let away = || Trouble::unreadable("Steam's page is somewhere else now".into());
                url = to.ok_or_else(away)?;
                sleep(PAUSE).await;
            }
            429 => return Err(Trouble::new(TOO_MANY, None)),
            status => {
                let text =
                    format!("Steam answered with an error (HTTP {status}). Try again later.");
                let details = format!("Steam answered with HTTP {status}");
                return Err(Trouble::new(&text, details));
            }
        }
    }
    let details = "Steam's page leads from one address to the next";
    Err(Trouble::unreadable(details.into()))
}

fn same_host(url: &Url, asked: &Url) -> bool {
    url.scheme() == "https"
        && url.host() == asked.host()
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
}

async fn body(mut answer: Response) -> Result<Vec<u8>, Trouble> {
    let too_long = || Trouble::unreadable("Steam's answer is too long".into());
    if answer.content_length.is_some_and(|n| n > MAX_ANSWER as u64) {
        return Err(too_long());
    }
    let mut all = Vec::new();
    let cut = |e| Trouble::new(NO_ANSWER, e);
    while let Some(part) = answer.body.chunk().await.map_err(cut)? {
        if all.len() + part.len() > MAX_ANSWER {
            return Err(too_long());
        }
        all.extend(part);
    }
    Ok(all)
}

async fn read(ask: &Ask, asked: u32, answer: Vec<u8>) -> Result<Page, Trouble> {
    let list = matches!(ask, Ask::List(_));
    let read = blocking(move || {
        let text = String::from_utf8_lossy(&answer);
        let page = if list {
            workshop::read_list(&text, asked)
        } else {
            workshop::read_item(&text)
        };
        page.map_err(|Unreadable(why)| {
            let length = answer.len();
            Trouble::unreadable(format!(
                "can't read Steam's answer of {length} bytes: {why}"
            ))
        })
    });
    read.await.map_err(|e| Trouble::new(DIFFERENT, e))?
}

/// Leaves out of a list what isn't rated as it was asked for, and tells whether
/// any of that has another rating. Steam was asked for no others, but one day it
/// may not take notice of that any more. What has no rating comes with two of them.
fn keep_rated(page: &mut Page, ratings: &[&str]) -> bool {
    let mut others = false;
    page.items.retain(|item| {
        let stays = item.is_rated(ratings);
        others |= !stays && !item.ratings.is_empty();
        stays
    });
    others
}

/// Why one item isn't shown, and how to see it.
fn not_shown(ratings: &[&str], has_switch: bool) -> String {
    if has_switch {
        return NOT_FOR_ALL.into();
    }
    if ratings.is_empty() {
        return NOT_RATED.into();
    }
    let ratings = ratings.join(" and ");
    format!("This one is rated {ratings}. Choose that under \"Age rating\" to see it.")
}

/// Opens an address in Steam. As a program of the user at the desktop, never with
/// our admin rights: Steam would keep them, and every game it starts would have
/// them too.
///
/// Not through explorer.exe, as what a mouse button opens: which rights that ends
/// up with is up to Windows, and it says nothing if there is no Steam.
#[cfg(windows)]
pub fn open_steam(address: &str) -> Result<(), String> {
    use crate::desktop_user::{self, StartError};
    use std::path::{Path, PathBuf};
    use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};

    // The registry has the path with slashes.
    let tidy = |folder: PathBuf| folder.components().collect::<PathBuf>().join("steam.exe");
    let mut programs = crate::wallpapers::steam_folders().into_iter().map(tidy);
    let steam = programs.find(|program: &PathBuf| Path::is_file(program));
    let steam = steam.ok_or("Steam isn't installed on this PC.")?;
    // The user has just clicked in our window, so it is up to us who may come to
    // the front. If Windows doesn't want that, Steam blinks in the taskbar.
    // SAFETY: takes a number.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    // As Windows itself opens such an address.
    let args = ["--".into(), address.into()];
    desktop_user::open(&steam, &args).map_err(|e| match e {
        StartError::NoDesktop => "Windows Explorer isn't running.".into(),
        StartError::Failed(why) => format!("Steam didn't open: {why}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;
    use crate::wallpapers::Pc;
    use rgb_core::settings::UiEvent;
    use rgb_core::updater::Body;
    use rgb_core::wallpapers::players::{Host, HostError, Monitor, Orders, Place, Player};
    use std::collections::VecDeque;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    use tokio::sync::broadcast;

    const RAIN: &str = r#"{"title": "Rain", "type": "video", "file": "rain.mp4"}"#;
    const SCENE: &str = r#"{"title": "Sea", "type": "scene", "file": "scene.json"}"#;
    const PROGRAM: &str = "This one is a program. RGB Studio doesn't run those.";
    const NO_ENGINE: &str = "Needs Wallpaper Engine installed through Steam";
    const BROWSE: &str = "https://steamcommunity.com/workshop/browse/";

    /// What the made-up Steam does when it is asked.
    enum Does {
        Says(String),
        Status(u16),
        LeadsTo(&'static str),
        IsAway,
        IsSilent,
        /// Announces so much.
        Announces(u64),
        /// Never stops, and doesn't say so before.
        GoesOn,
        BreaksOff,
        /// After the first part.
        GoesSilent,
    }

    #[derive(Default)]
    struct FakeSteam {
        /// For the next questions. After that there is a list for every one.
        next: Mutex<VecDeque<Does>>,
        asked: Mutex<Vec<(Instant, Url, Option<String>)>>,
        busy: AtomicBool,
    }

    /// Parts of an answer. After the last one it breaks off if there is an error.
    struct Parts(VecDeque<Vec<u8>>, Option<&'static str>, bool);

    #[async_trait]
    impl Body for Parts {
        async fn chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
            if self.2 {
                return Ok(Some(vec![b' '; 1 << 20]));
            }
            match (self.0.pop_front(), self.1) {
                (None, Some(e)) => Err(e.into()),
                (part, _) => Ok(part),
            }
        }
    }

    /// Parts of an answer, of which the end never comes.
    struct Silent(VecDeque<Vec<u8>>);

    #[async_trait]
    impl Body for Silent {
        async fn chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
            if self.0.is_empty() {
                sleep(Duration::from_secs(1000)).await;
            }
            Ok(self.0.pop_front())
        }
    }

    #[async_trait]
    impl Web for FakeSteam {
        async fn send(&self, url: &Url, form: Option<&str>) -> Result<Response, String> {
            assert!(!self.busy.swap(true, Relaxed), "two questions at once");
            let now = Instant::now();
            lock(&self.asked).push((now, url.clone(), form.map(String::from)));
            let next = lock(&self.next).pop_front();
            let does = next.unwrap_or_else(|| Does::Says(list_for(url)));
            sleep(Duration::from_millis(300)).await;
            self.busy.store(false, Relaxed);
            let mut answer = Response {
                status: 200,
                location: None,
                content_length: None,
                body: Box::new(Parts(VecDeque::new(), None, false)),
            };
            let parts = |text: &str| text.as_bytes().chunks(100).map(<[u8]>::to_vec).collect();
            match does {
                Does::Says(text) => answer.body = Box::new(Parts(parts(&text), None, false)),
                Does::Status(status) => answer.status = status,
                Does::LeadsTo(to) => {
                    answer.status = 302;
                    answer.location = Some(to.into());
                }
                Does::IsAway => return Err("no such host".into()),
                Does::IsSilent => sleep(Duration::from_secs(1000)).await,
                Does::Announces(length) => answer.content_length = Some(length),
                Does::GoesOn => answer.body = Box::new(Parts(VecDeque::new(), None, true)),
                Does::BreaksOff => {
                    answer.body = Box::new(Parts(parts("<html>"), Some("cut"), false));
                }
                Does::GoesSilent => answer.body = Box::new(Silent(parts("<html>"))),
            }
            Ok(answer)
        }
    }

    /// An item, named after what was searched for.
    fn list_for(url: &Url) -> String {
        let part = |name: &str| {
            let part = url.query_pairs().find(|(n, _)| n == name);
            part.map(|(_, value)| value.into_owned())
        };
        let title = format!(
            "{} {}",
            part("searchtext").unwrap_or_default(),
            part("p").unwrap_or_default()
        );
        page_with(&json!([item("11", title.trim())]))
    }

    fn item(id: &str, title: &str) -> Value {
        json!({"publishedfileid": id, "title": title, "file_size": "5", "subscriptions": 7,
            "preview_url": "https://images.steamusercontent.com/ugc/1/A/",
            "tags": [{"tag": "Video"}, {"tag": "Everyone"}]})
    }

    fn page_with(items: &Value) -> String {
        let list = json!({"eresult": 1, "total_pages": 9, "total_count": 250, "results": items});
        let data = json!({"renderContext": {"queryData": list.to_string()}});
        format!("<html><script id=\"valve-ssr-data\">{data}</script></html>")
    }

    /// A PC with a made-up Steam folder and no monitor.
    struct FakePc(PathBuf);

    #[async_trait]
    impl Host for FakePc {
        fn monitors(&self) -> Vec<Monitor> {
            vec![]
        }

        fn engine(&self) -> Option<PathBuf> {
            None
        }

        async fn start(&self, _: &str, _: Place, _: Orders) -> Result<Box<dyn Player>, HostError> {
            Err(HostError::NotYet)
        }
    }

    impl Pc for FakePc {
        fn steam(&self) -> Vec<PathBuf> {
            vec![self.0.clone()]
        }

        fn installed(&self) -> bool {
            true
        }

        fn engine_running(&self) -> bool {
            false
        }

        fn let_page_show(&self, _: &Path) {}
    }

    struct Rig {
        dir: TestDir,
        steam: Arc<FakeSteam>,
        opened: Arc<Mutex<Vec<String>>>,
        /// Why Steam can't be opened.
        closed: Arc<Mutex<Option<String>>>,
        all: Workshop,
        events: broadcast::Receiver<UiEvent>,
    }

    impl Rig {
        fn new() -> Rig {
            let dir = TestDir::new();
            let shared = Shared::new(dir.0.join("data"));
            let events = shared.events.subscribe();
            let pc = Arc::new(FakePc(dir.0.join("Steam")));
            let steam = Arc::<FakeSteam>::default();
            let opened = Arc::<Mutex<Vec<String>>>::default();
            let closed = Arc::<Mutex<Option<String>>>::default();
            let open: Open = {
                let (opened, closed) = (opened.clone(), closed.clone());
                Box::new(move |address| {
                    if let Some(why) = &*lock(&closed) {
                        return Err(why.clone());
                    }
                    lock(&opened).push(address.into());
                    Ok(())
                })
            };
            let wallpapers = Wallpapers::on(shared.clone(), pc);
            Rig {
                all: Workshop::on(shared, wallpapers, steam.clone(), open, no_helper()),
                dir,
                steam,
                opened,
                closed,
                events,
            }
        }

        fn next(&self, does: impl IntoIterator<Item = Does>) {
            lock(&self.steam.next).extend(does);
        }

        async fn search(&self, search: &str, page: u32) -> Value {
            let query = json!({"search": search, "page": page});
            self.all.browse(&query).await
        }

        /// The titles that are found, or the error and whether it is about how
        /// Steam's page looks.
        async fn titles(&self, search: &str) -> Result<Vec<String>, (String, bool)> {
            titles(&self.search(search, 1).await)
        }

        fn questions(&self) -> usize {
            lock(&self.steam.asked).len()
        }

        fn put(&self, path: &str, text: &str) {
            let path = self.dir.file(&format!("Steam/steamapps/workshop/{path}"));
            std::fs::write(path, text).unwrap();
        }

        fn item(&self, id: &str, project: &str) -> PathBuf {
            self.put(&format!("content/431960/{id}/project.json"), project);
            self.put(&format!("content/431960/{id}/rain.mp4"), "x");
            let folder = ["Steam", "steamapps", "workshop", "content", "431960", id];
            folder.iter().fold(self.dir.0.clone(), |all, n| all.join(n))
        }

        /// Steam says that it has finished these.
        fn finished(&self, ids: &[&str]) {
            let ids = ids
                .iter()
                .map(|id| format!("\"{id}\" {{ \"size\" \"5\" }}"));
            let ids: String = ids.collect();
            let text = format!("\"AppWorkshop\" {{ \"WorkshopItemsInstalled\" {{ {ids} }} }}");
            self.put("appworkshop_431960.acf", &text);
        }

        async fn open(&self, id: &str) -> Value {
            self.all.open(Some(id.into())).await
        }

        /// How it ended for those that were waited for.
        fn arrived(&mut self) -> Vec<Value> {
            let events = std::iter::from_fn(|| self.events.try_recv().ok());
            let ours = events.filter(|event| event.name == "workshop-arrived");
            ours.map(|event| event.payload).collect()
        }
    }

    /// These tests don't subscribe to anything.
    fn no_helper() -> Start {
        Box::new(|_| Err("not here".into()))
    }

    fn plays(id: &str, path: &str) -> Value {
        json!({"id": id, "path": path, "why": null, "listed": true})
    }

    fn cant_play(id: &str, why: &str) -> Value {
        json!({"id": id, "path": null, "why": why, "listed": true})
    }

    fn never_came(id: &str) -> Value {
        json!({"id": id, "path": null, "why": NOT_YET, "listed": false})
    }

    fn titles(answer: &Value) -> Result<Vec<String>, (String, bool)> {
        if answer["ok"] == false {
            let error = answer["error"].as_str().unwrap().to_string();
            return Err((error, answer["unreadable"].as_bool().unwrap()));
        }
        assert_eq!(answer["ok"], true);
        let items = answer["items"].as_array().unwrap().iter();
        Ok(items.map(|i| i["title"].as_str().unwrap().into()).collect())
    }

    fn ok() -> Value {
        json!({"ok": true})
    }

    async fn seconds(seconds: u64) {
        sleep(Duration::from_secs(seconds)).await;
    }

    // ---------- the list ----------

    #[tokio::test(start_paused = true)]
    async fn the_page_gets_a_list() {
        let rig = Rig::new();
        let there = rig.item("11", RAIN);
        rig.item("12", RAIN); // Steam is still at it
        rig.item(
            "13",
            r#"{"title": "x", "type": "application", "file": "x.exe"}"#,
        );
        rig.finished(&["11", "13"]);
        let mut plain = item("14", "<b>Snow</b>");
        plain["tags"] = json!([{"tag": "Everyone"}]);
        plain["preview_url"] = json!("https://example.com/x.png");
        let items = json!([
            item("11", "Rain"),
            item("12", "Half"),
            item("13", "Odd"),
            plain
        ]);
        rig.next([Does::Says(page_with(&items))]);
        let query = json!({"search": " a b ", "sort": "mostSubscribed", "kind": "video",
            "adult": true, "page": 3});
        let answer = rig.all.browse(&query).await;
        let picture = "https://images.steamusercontent.com/ugc/1/A/";
        let card = |id: &str, title: &str, path: Option<&Path>| {
            json!({"id": id, "title": title, "picture": picture, "kind": "video",
                "subscribers": 7, "size": 5, "path": path, "trouble": null, "needs": null,
                "progress": null})
        };
        let mut plain = card("14", "<b>Snow</b>", None);
        plain["kind"] = json!(null);
        plain["picture"] = json!(null);
        // It is there, so it says why it can't be played. The half one has nothing
        // to say yet.
        let mut odd = card("13", "Odd", None);
        odd["trouble"] = json!(PROGRAM);
        assert_eq!(
            answer,
            json!({"ok": true, "page": 3, "pages": 9, "count": 250, "items": [
                card("11", "Rain", Some(&there)), card("12", "Half", None), odd, plain]})
        );
        let asked = lock(&rig.steam.asked)[0].1.to_string();
        assert!(asked.starts_with(BROWSE), "{asked}");
        for part in [
            "browsesort=totaluniquesubscribers&",
            "searchtext=a+b&",
            "p=3&",
        ] {
            assert!(asked.contains(part), "{asked}");
        }
        let must = "requiredtags%5B%5D=";
        assert_eq!(asked.matches(must).count(), 1, "{asked}");
        assert!(asked.contains(&format!("{must}Video&")), "{asked}");
        assert!(!asked.contains("Everyone"));
    }

    #[test]
    fn the_page_gets_every_filter() {
        let filters = filters();
        let keys: Vec<_> = filters.as_object().unwrap().keys().collect();
        let groups = [
            "only",
            "types",
            "categories",
            "ratings",
            "resolutions",
            "genres",
        ];
        assert_eq!(keys, groups);
        assert_eq!(
            filters["ratings"],
            json!(["Everyone", "Questionable", "Mature"])
        );
        let special = json!([
            "Approved",
            "Audio responsive",
            "3D",
            "Customizable",
            "Puppet Warp",
            "HDR",
            "Media Integration",
            "User Shortcut",
            "Video Texture"
        ]);
        assert_eq!(filters["only"], special);
        assert_eq!(filters["genres"].as_array().unwrap().len(), 25);
        let dual = &filters["resolutions"][2];
        assert_eq!(dual["name"], "Dual monitor");
        let second = json!({"tag": "Dual 3840 x 1080", "label": "3840 x 1080"});
        assert_eq!(dual["tags"][1], second);

        // All of what it gets can be asked for.
        let groups = filters["resolutions"].as_array().unwrap().iter();
        let sizes = groups.flat_map(|group| group["tags"].as_array().unwrap());
        let sizes: Vec<_> = sizes.map(|size| &size["tag"]).collect();
        let query = query_of(&json!({
            "only": filters["only"],
            "types": filters["types"],
            "categories": filters["categories"],
            "ratings": filters["ratings"],
            "resolutions": sizes,
            "genres": {"wanted": filters["genres"], "hidden": filters["genres"]},
        }));
        let everything = Query {
            only: ONLY.into(),
            ratings: RATINGS.into(),
            wanted: GENRES.into(),
            hidden: GENRES.into(),
            ..Query::default()
        };
        assert_eq!(query, everything);
    }

    #[test]
    fn only_what_is_in_the_lists_is_asked_for() {
        let query = query_of(&json!({
            "search": "rain", "sort": "topRated", "days": 30, "page": 2,
            "only": ["Customizable", "Approved", "Not installed yet"],
            "types": ["Web", "Application", "Scene", "scene"],
            "categories": ["Asset", "Preset"],
            "ratings": ["Mature", 5, null, "Mature&p=1"],
            "resolutions": ["1920 x 1080", "Ultrawide"],
            "genres": {"wanted": ["Sci-Fi", "Anime", "Scene"], "hidden": ["Memes", "Everyone"]},
        }));
        let expected = Query {
            search: "rain".into(),
            sort: Sort::TopRated,
            days: 30,
            only: vec!["Approved", "Customizable"],
            types: vec!["Scene", "Web"],
            categories: vec!["Preset"],
            ratings: vec!["Mature"],
            resolutions: vec!["1920 x 1080"],
            wanted: vec!["Anime", "Sci-Fi"],
            hidden: vec!["Memes"],
            page: 2,
        };
        assert_eq!(query, expected);
        // An empty list isn't one that is left out.
        assert!(query_of(&json!({"ratings": []})).ratings.is_empty());
        assert!(query_of(&json!({"ratings": ["Nice"], "adult": true}))
            .ratings
            .is_empty());
    }

    #[test]
    fn every_order_can_be_asked_for() {
        for (name, sort) in [
            ("trend", Sort::Trend),
            ("topRated", Sort::TopRated),
            ("newest", Sort::Newest),
            ("updated", Sort::Updated),
            ("mostSubscribed", Sort::MostSubscribed),
            ("match", Sort::Match),
        ] {
            let query = query_of(&json!({"sort": name, "search": "rain"}));
            assert_eq!(query.sort, sort);
        }
        // A search begins with what fits best.
        assert_eq!(query_of(&json!({"search": "rain"})).sort, Sort::Match);
        assert_eq!(query_of(&json!({"search": " "})).sort, Sort::Trend);
        assert_eq!(query_of(&json!({"sort": "match"})).sort, Sort::Trend);
    }

    #[test]
    fn what_the_page_of_1_4_0_asks_for_is_understood() {
        let query = query_of(&json!({"kind": "web", "adult": true}));
        assert_eq!(
            (query.types, query.ratings),
            (vec!["Web"], RATINGS.to_vec())
        );
        let query = query_of(&json!({"kind": null, "adult": false}));
        assert_eq!(query, Query::default());
        // Nothing else is left out for it.
        let address = |query: Value| match query_of(&query).ask() {
            Ask::List(url) => url.query().unwrap().replace("tags%5B%5D", ""),
            ask => panic!("{ask:?}"),
        };
        let all = "appid=431960&section=readytouseitems&browsesort=toprated&actualsort=toprated\
            &p=1&numperpage=30";
        assert_eq!(
            address(json!({"search": "", "sort": "topRated", "kind": null, "adult": true})),
            format!("{all}&excluded=Application&excluded=Asset")
        );
        assert_eq!(
            address(json!({"search": "", "sort": "topRated", "kind": "video", "adult": false})),
            format!(
                "{all}&required=Video&required=Everyone&excluded=Application&excluded=Asset\
                 &excluded=Scene&excluded=Web&excluded=Questionable&excluded=Mature"
            )
        );
        // The new form counts if both are there.
        let both =
            json!({"kind": "web", "adult": true, "types": ["Scene"], "ratings": ["Everyone"]});
        let query = query_of(&both);
        assert_eq!(
            (query.types, query.ratings),
            (vec!["Scene"], vec!["Everyone"])
        );
    }

    #[tokio::test(start_paused = true)]
    async fn with_a_group_switched_off_nothing_is_found() {
        let rig = Rig::new();
        let nothing = json!({"ok": true, "items": [], "page": 2, "pages": 0, "count": 0});
        for group in ["types", "categories", "ratings", "resolutions"] {
            let mut query = json!({"page": 2});
            query[group] = json!([]);
            assert_eq!(rig.all.browse(&query).await, nothing, "{group}");
        }
        assert_eq!(rig.questions(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn other_filters_are_another_question() {
        let rig = Rig::new();
        let queries = [
            json!({}),
            json!({"days": 30}),
            json!({"sort": "updated"}),
            json!({"only": ["Approved"]}),
            json!({"types": ["Web"]}),
            json!({"categories": ["Preset"]}),
            json!({"ratings": ["Everyone", "Questionable"]}),
            json!({"ratings": RATINGS, "types": ["Web"]}),
            json!({"resolutions": ["1920 x 1080"]}),
            json!({"genres": {"wanted": ["Anime"]}}),
            json!({"genres": {"hidden": ["Anime"]}}),
        ];
        for _ in 0..2 {
            for query in &queries {
                rig.all.browse(query).await;
            }
        }
        assert_eq!(rig.questions(), queries.len());
        // In another order it is the same question.
        let turned = json!({"ratings": ["Questionable", "Everyone"]});
        assert_eq!(titles(&rig.all.browse(&turned).await).unwrap(), ["1"]);
        assert_eq!(rig.questions(), queries.len());
    }

    #[test]
    fn odd_wishes_count_as_left_out() {
        for odd in [
            json!({}),
            json!(null),
            json!([]),
            json!({"search": 1, "sort": "x", "kind": "application", "adult": "true", "page": -1}),
            json!({"kind": null, "adult": 1, "page": 0, "days": "30"}),
            json!({"days": 31, "only": "Approved", "types": "Web", "categories": 1,
                "ratings": "Mature", "resolutions": {"1920 x 1080": true}, "genres": ["Anime"]}),
            json!({"days": u64::MAX, "ratings": null, "genres": {"wanted": "Anime", "hidden": 7}}),
        ] {
            assert_eq!(query_of(&odd), Query::default(), "{odd}");
        }
        assert_eq!(query_of(&json!({"page": u64::MAX})).page, 1000);
    }

    #[tokio::test(start_paused = true)]
    async fn steam_is_asked_one_thing_at_a_time() {
        let rig = Rig::new();
        let pages = (1..=4).map(|page| {
            let all = rig.all.clone();
            tokio::spawn(async move { all.browse(&json!({"page": page})).await })
        });
        let pages: Vec<_> = pages.collect();
        for (page, number) in pages.into_iter().zip(1..) {
            let answer = page.await.unwrap();
            assert_eq!(answer["page"], number);
            assert_eq!(titles(&answer).unwrap(), [number.to_string()]);
        }
        let asked = lock(&rig.steam.asked);
        let times: Vec<_> = asked.iter().map(|(time, ..)| *time).collect();
        assert_eq!(times.len(), 4);
        for two in times.windows(2) {
            // Steam takes 300 ms for each.
            let between = two[1] - two[0];
            assert!(between >= Duration::from_millis(1300), "{between:?}");
            assert!(between < Duration::from_millis(1400), "{between:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn what_was_typed_on_the_way_is_not_asked() {
        let rig = Rig::new();
        let typed = ["r", "ra", "rai", "rain"].map(|search| {
            let all = rig.all.clone();
            tokio::spawn(async move { all.browse(&json!({"search": search})).await })
        });
        let mut answers = Vec::new();
        for answer in typed {
            answers.push(titles(&answer.await.unwrap()));
        }
        // Steam was asked for the first one before the others came.
        let replaced = Err((REPLACED.to_string(), false));
        let found = |title: &str| Ok(vec![title.to_string()]);
        let expected = [found("r 1"), replaced.clone(), replaced, found("rain 1")];
        assert_eq!(answers, expected);
        assert_eq!(rig.questions(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn answers_are_kept_for_a_while() {
        let rig = Rig::new();
        rig.titles("rain").await.unwrap();
        rig.titles(" rain ").await.unwrap();
        assert_eq!(rig.questions(), 1);
        rig.search("rain", 2).await;
        assert_eq!(rig.questions(), 2);
        seconds(599).await;
        rig.search("rain", 2).await;
        assert_eq!(rig.questions(), 2);
        rig.titles("rain").await.unwrap();
        assert_eq!(rig.questions(), 3);

        for n in 0..50 {
            rig.titles(&format!("no {n}")).await.unwrap();
        }
        assert_eq!(lock(&rig.all.0.kept).len(), 50);
        rig.titles("no 0").await.unwrap();
        assert_eq!(rig.questions(), 53);
        rig.titles("rain").await.unwrap();
        assert_eq!(rig.questions(), 54);
    }

    #[tokio::test(start_paused = true)]
    async fn a_failure_is_said_and_the_next_try_works() {
        let rig = Rig::new();
        let error =
            |status: u16| format!("Steam answered with an error (HTTP {status}). Try again later.");
        for (does, text, unreadable) in [
            (Does::IsAway, NO_ANSWER.to_string(), false),
            (Does::BreaksOff, NO_ANSWER.into(), false),
            (Does::IsSilent, TOO_SLOW.into(), false),
            (Does::Status(429), TOO_MANY.into(), false),
            (Does::Status(503), error(503), false),
            (Does::Status(403), error(403), false),
            (Does::Announces(9 << 20), DIFFERENT.into(), true),
            (Does::GoesOn, DIFFERENT.into(), true),
            (Does::Says(String::new()), DIFFERENT.into(), true),
            (
                Does::Says("<form>Sign in</form>".into()),
                DIFFERENT.into(),
                true,
            ),
        ] {
            let before = rig.questions();
            rig.next([does]);
            let start = Instant::now();
            assert_eq!(rig.titles("rain").await, Err((text, unreadable)));
            assert!(start.elapsed() < Duration::from_secs(22));
            assert_eq!(rig.questions(), before + 1, "it was asked again by itself");
        }
        assert_eq!(rig.titles("rain").await.unwrap(), ["rain 1"]);
        let log = std::fs::read_to_string(rig.dir.0.join("data/app.log")).unwrap();
        assert!(log.contains("workshop: no such host"), "{log}");
        assert!(log.contains("of 20 bytes: there is no data in it"), "{log}");
        let too_long = log.matches("workshop: Steam's answer is too long");
        assert_eq!(too_long.count(), 2, "{log}");
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_that_cant_be_used_is_not_kept() {
        let rig = Rig::new();
        let mut other = item("11", "Rain");
        other["consumer_appid"] = json!(730);
        let one = |result: u32| {
            let mut item = item("1234567", "Rain");
            item["result"] = json!(result);
            Does::Says(json!({"response": {"publishedfiledetails": [item]}}).to_string())
        };
        for (search, broken) in [
            ("rain", Does::Says(page_with(&json!([])))),
            ("snow", Does::Says(page_with(&json!([other])))),
            ("1234567", one(16)),
        ] {
            let good = match search {
                "1234567" => one(1),
                _ => Does::Says(page_with(&json!([item("11", "Rain")]))),
            };
            let before = rig.questions();
            rig.next([broken, good]);
            let different = Err((DIFFERENT.into(), true));
            assert_eq!(rig.titles(search).await, different, "{search}");
            assert_eq!(rig.titles(search).await.unwrap(), ["Rain"], "{search}");
            assert_eq!(rig.questions(), before + 2, "{search}");
        }
        // There are 9 pages. This is kept, as any other.
        rig.next([Does::Says(page_with(&json!([])))]);
        let before = rig.questions();
        for _ in 0..2 {
            let behind = rig.search("rain", 10).await;
            assert_eq!(titles(&behind).unwrap().len(), 0);
            assert_eq!(behind["pages"], 9);
        }
        assert_eq!(rig.questions(), before + 1);
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_chosen_ratings_are_shown() {
        let rig = Rig::new();
        let mut adult = item("12", "Adult");
        adult["tags"] = json!([{"tag": "Video"}, {"tag": "Mature"}]);
        let mut unrated = item("13", "Unrated");
        unrated["tags"] = json!([{"tag": "Video"}]);
        // Steam takes no notice of what was asked for.
        let all = page_with(&json!([adult, item("11", "Rain"), unrated]));
        let none = page_with(&json!([adult, unrated]));
        let steam = [&all, &all, &none, &all].map(|page| Does::Says(page.clone()));
        rig.next(steam);
        assert_eq!(rig.titles("").await.unwrap(), ["Rain"]);
        assert_eq!(rig.titles("").await.unwrap(), ["Rain"]);
        assert_eq!(rig.questions(), 1);
        let all_ratings = rig.all.browse(&json!({"ratings": RATINGS})).await;
        assert_eq!(titles(&all_ratings).unwrap(), ["Adult", "Rain", "Unrated"]);
        assert_eq!(rig.titles("").await.unwrap(), ["Rain"]);
        assert_eq!(rig.questions(), 2);

        // Only a Steam that doesn't go by the ratings any more sends nothing else.
        assert_eq!(rig.titles("b").await, Err((DIFFERENT.into(), true)));
        assert_eq!(titles(&rig.search("b", 2).await).unwrap(), ["Rain"]);
        assert_eq!(rig.questions(), 4);
        let log = || std::fs::read_to_string(rig.dir.0.join("data/app.log")).unwrap_or_default();
        let line = "workshop: none of Steam's 2 items is rated Everyone";
        assert!(log().contains(line), "{}", log());

        rig.next([Does::Says(all.clone()), Does::Says(all)]);
        let mature = rig.all.browse(&json!({"ratings": ["Mature"]})).await;
        assert_eq!(titles(&mature).unwrap(), ["Adult"]);
        let rated = json!({"ratings": ["Questionable", "Mature"]});
        assert_eq!(titles(&rig.all.browse(&rated).await).unwrap(), ["Adult"]);

        // Of two ratings Steam can't be asked for, so what has none comes too.
        rig.next([Does::Says(page_with(&json!([unrated])))]);
        // Nothing is left of this page, but the next may have some. It is kept.
        let rated = json!({"ratings": ["Questionable", "Mature"], "search": "c"});
        let nothing = json!({"ok": true, "items": [], "page": 1, "pages": 9, "count": 250});
        for _ in 0..2 {
            assert_eq!(rig.all.browse(&rated).await, nothing);
        }
        assert_eq!(rig.questions(), 7);
        assert_eq!(log().matches("none of").count(), 1, "{}", log());
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_as_long_as_it_may_be_is_read() {
        let rig = Rig::new();
        let page = page_with(&json!([item("11", "Rain")]));
        let page = page.clone() + &" ".repeat(MAX_ANSWER - page.len());
        rig.next([Does::Says(page.clone() + " "), Does::Says(page)]);
        assert_eq!(rig.titles("").await, Err((DIFFERENT.into(), true)));
        assert_eq!(rig.titles("").await.unwrap(), ["Rain"]);
        let log = std::fs::read_to_string(rig.dir.0.join("data/app.log")).unwrap();
        assert!(
            log.contains("workshop: Steam's answer is too long"),
            "{log}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_host_that_was_asked_may_answer() {
        let rig = Rig::new();
        for away in [
            "https://example.com/workshop/browse/",
            "https://store.steampowered.com/",
            "https://steamcommunity.com.example.com/",
            "http://steamcommunity.com/workshop/browse/",
            "https://steamcommunity.com:8443/",
            "https://a@steamcommunity.com/",
            "//example.com/",
            "file:///C:/",
            "https://",
        ] {
            rig.next([Does::LeadsTo(away)]);
            let before = rig.questions();
            assert_eq!(
                rig.titles("").await,
                Err((DIFFERENT.into(), true)),
                "{away}"
            );
            assert_eq!(rig.questions(), before + 1, "{away} was asked");
        }
        rig.next([
            Does::LeadsTo("/workshop/browse/?new=1"),
            Does::Says(page_with(&json!([item("11", "Rain")]))),
        ]);
        assert_eq!(rig.titles("").await.unwrap(), ["Rain"]);
        {
            let asked = lock(&rig.steam.asked);
            let [.., before, last] = &asked[..] else {
                panic!("it asked only once");
            };
            assert_eq!(last.1.as_str(), format!("{BROWSE}?new=1"));
            assert!(last.0 - before.0 >= PAUSE);
        }

        let before = rig.questions();
        rig.next((0..20).map(|_| Does::LeadsTo("/workshop/browse/")));
        let circle = rig.titles("snow").await;
        assert_eq!(circle, Err((DIFFERENT.into(), true)));
        assert_eq!(rig.questions(), before + 1 + MAX_REDIRECTS);
    }

    #[tokio::test(start_paused = true)]
    async fn one_item_is_found_by_its_number() {
        let rig = Rig::new();
        let answer = |tag: &str| {
            let mut item = item("1234567", "Rain");
            item["tags"] = json!([{"tag": tag}]);
            Does::Says(json!({"response": {"publishedfiledetails": [item]}}).to_string())
        };
        rig.next([answer("Everyone"), answer("Mature"), answer("Scene")]);
        assert_eq!(rig.titles("1234567").await.unwrap(), ["Rain"]);
        let link = "https://steamcommunity.com/sharedfiles/filedetails/?id=2345678";
        let why = |answer: Value| titles(&answer).unwrap_err().0;
        let ask = |search: &str, more: Value| {
            let mut query = json!({"search": search});
            query
                .as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            let all = rig.all.clone();
            async move { all.browse(&query).await }
        };
        let mature = "This one is rated Mature. Choose that under \"Age rating\" to see it.";
        for new in [json!({}), json!({"ratings": ["Everyone", "Questionable"]})] {
            assert_eq!(why(ask(link, new).await), mature);
        }
        // The page of 1.4.0 has only a switch.
        let switch =
            "This one isn't rated for everyone. Switch on \"Show adult content\" to see it.";
        assert_eq!(why(ask(link, json!({"adult": false})).await), switch);
        let both = json!({"adult": false, "ratings": ["Everyone"]});
        assert_eq!(why(ask(link, both).await), mature);
        let unrated = "This one has no age rating. Choose all under \"Age rating\" to see it.";
        assert_eq!(
            why(ask("3456789", json!({"ratings": ["Mature"]})).await),
            unrated
        );
        assert_eq!(why(ask("3456789", json!({"adult": false})).await), switch);
        let shown = ask("3456789", json!({"adult": true})).await;
        assert_eq!(titles(&shown).unwrap(), ["Rain"]);
        // It is known by now.
        let adult = json!({"search": link, "ratings": ["Mature"]});
        assert_eq!(titles(&rig.all.browse(&adult).await).unwrap(), ["Rain"]);
        assert_eq!(rig.questions(), 3);
        let asked = lock(&rig.steam.asked);
        let (_, url, form) = &asked[0];
        assert_eq!(url.host_str(), Some("api.steampowered.com"));
        assert!(form.as_ref().unwrap().ends_with("=1234567"));
    }

    #[tokio::test(start_paused = true)]
    async fn an_item_of_another_game_isnt_found_by_its_number() {
        let rig = Rig::new();
        let answer = |key: &str, app: Value| {
            let mut item = item("1234567", "Rain");
            item.as_object_mut().unwrap().remove("consumer_appid");
            item[key] = app;
            Does::Says(json!({"response": {"publishedfiledetails": [item]}}).to_string())
        };
        // Both names are Steam's.
        let others = [
            answer("consumer_app_id", json!(730)),
            answer("consumer_appid", json!("730")),
            answer("consumer_app_id", json!(431960)),
        ];
        rig.next(others);
        for (number, found) in [("1234567", 0), ("2345678", 0), ("3456789", 1)] {
            let titles = rig.titles(number).await.unwrap();
            assert_eq!(titles.len(), found, "{number}");
        }
    }

    // ---------- Steam ----------

    #[tokio::test(start_paused = true)]
    async fn steam_only_opens_what_has_a_number() {
        let mut rig = Rig::new();
        assert_eq!(rig.all.open(None).await, ok());
        assert_eq!(rig.open("1234567").await, ok());
        let opened = [
            "steam://url/SteamWorkshopPage/431960",
            "steam://url/CommunityFilePage/1234567",
        ];
        assert_eq!(*lock(&rig.opened), opened);
        for bad in ["", "-1", "1 --x", "../1", "steam://run/1", "１２"] {
            let refused = json!({"ok": false, "error": NO_ITEM});
            assert_eq!(rig.open(bad).await, refused, "{bad}");
        }
        assert_eq!(lock(&rig.opened).len(), 2);

        *lock(&rig.closed) = Some("Steam isn't installed on this PC.".into());
        let answer = rig.open("2345678").await;
        let failed = json!({"ok": false, "error": "Steam isn't installed on this PC."});
        assert_eq!(answer, failed);
        seconds(16 * 60).await;
        // Nobody waits for what wasn't opened.
        assert_eq!(rig.arrived(), [never_came("1234567")]);
        assert_eq!(rig.questions(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn an_item_arrives_once_all_of_it_is_there() {
        let mut rig = Rig::new();
        rig.next([Does::Says(page_with(&json!([item("11", "Rain")])))]);
        assert_eq!(rig.search("", 1).await["items"][0]["path"], json!(null));
        rig.open("11").await;
        seconds(10).await;
        let folder = rig.item("11", RAIN);
        rig.put("downloads/431960/11/rain.mp4", "half");
        seconds(10).await;
        rig.finished(&["11"]);
        seconds(10).await;
        assert!(rig.arrived().is_empty());
        let part = "Steam/steamapps/workshop/downloads/431960/11/rain.mp4";
        std::fs::remove_file(rig.dir.0.join(part)).unwrap();
        seconds(4).await;
        let path = folder.to_str().unwrap().to_string();
        assert_eq!(rig.arrived(), [plays("11", &path)]);
        // The library is up to date by then, and a kept answer too.
        assert_eq!(rig.search("", 1).await["items"][0]["path"], json!(path));
        assert_eq!(rig.questions(), 1);
        seconds(20 * 60).await;
        assert!(rig.arrived().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn an_item_that_is_also_in_another_library_arrives() {
        let mut rig = Rig::new();
        // An old copy, of which Steam knows nothing any more.
        rig.item("11", RAIN);
        let other = rig.dir.0.join("Other");
        let list = rig.dir.file("Steam/steamapps/libraryfolders.vdf");
        let path = other.to_str().unwrap().replace('\\', "\\\\");
        let list_text = format!("\"libraryfolders\" {{ \"1\" {{ \"path\" \"{path}\" }} }}");
        std::fs::write(list, list_text).unwrap();
        rig.next([Does::Says(page_with(&json!([item("11", "Rain")])))]);
        assert_eq!(rig.search("", 1).await["items"][0]["path"], json!(null));
        rig.open("11").await;
        seconds(10).await;
        assert!(rig.arrived().is_empty());

        let workshop = other.join("steamapps").join("workshop");
        let folder = workshop.join("content").join("431960").join("11");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("project.json"), RAIN).unwrap();
        std::fs::write(folder.join("rain.mp4"), "x").unwrap();
        let manifest = "\"AppWorkshop\" { \"WorkshopItemsInstalled\" { \"11\" { } } }";
        std::fs::write(workshop.join("appworkshop_431960.acf"), manifest).unwrap();
        seconds(4).await;
        let path = folder.to_str().unwrap().to_string();
        assert_eq!(rig.arrived(), [plays("11", &path)]);
        assert_eq!(rig.search("", 1).await["items"][0]["path"], json!(path));
        // My wallpapers has the same copy, so that is what a click plays.
        let library = rig.all.0.wallpapers.get().await;
        assert_eq!(library["items"].as_array().unwrap().len(), 1);
        assert_eq!(library["items"][0]["path"], json!(path));
    }

    #[tokio::test(start_paused = true)]
    async fn what_cant_be_played_arrives_with_the_reason() {
        let mut rig = Rig::new();
        rig.item("11", r#"{"type": "application", "file": "x.exe"}"#);
        rig.finished(&["11"]);
        rig.open("11").await;
        seconds(4).await;
        assert_eq!(rig.arrived(), [cant_play("11", PROGRAM)]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_reason_goes_once_it_can_be_played() {
        let mut rig = Rig::new();
        let trouble = |answer: &Value| {
            let item = &answer["items"][0];
            (item["path"].is_null(), item["trouble"].clone())
        };
        let list = page_with(&json!([item("11", "Sea")]));
        rig.next([Does::Says(list)]);
        let folder = rig.item("11", SCENE);
        rig.put("content/431960/11/scene.json", "{}");
        // As long as Steam is at it, there is nothing to say.
        assert_eq!(trouble(&rig.search("", 1).await), (true, json!(null)));
        rig.finished(&["11"]);
        // Nobody has looked since then. What was wrong before may be over.
        assert_eq!(trouble(&rig.search("", 1).await), (true, json!(null)));
        rig.open("11").await;
        seconds(4).await;
        assert_eq!(rig.arrived(), [cant_play("11", NO_ENGINE)]);
        let answer = rig.search("", 1).await;
        assert_eq!(trouble(&answer), (true, json!(NO_ENGINE)));

        let assets = "Steam/steamapps/common/wallpaper_engine/assets/x";
        std::fs::write(rig.dir.file(assets), "").unwrap();
        rig.open("11").await;
        seconds(4).await;
        let path = folder.to_str().unwrap();
        assert_eq!(rig.arrived(), [plays("11", path)]);
        assert_eq!(trouble(&rig.search("", 1).await), (false, json!(null)));
        assert_eq!(rig.questions(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn one_that_the_library_has_from_elsewhere_says_where_it_is() {
        let mut rig = Rig::new();
        // Steam has finished this one, but it can't be played. An old copy that
        // Steam knows nothing of can, so that one is in My wallpapers.
        rig.item("11", SCENE);
        rig.finished(&["11"]);
        let other = rig.dir.0.join("Other");
        let list = rig.dir.file("Steam/steamapps/libraryfolders.vdf");
        let path = other.to_str().unwrap().replace('\\', "\\\\");
        let list_text = format!("\"libraryfolders\" {{ \"1\" {{ \"path\" \"{path}\" }} }}");
        std::fs::write(list, list_text).unwrap();
        let old = "Other/steamapps/workshop/content/431960/11";
        for (file, text) in [("project.json", RAIN), ("rain.mp4", "x")] {
            std::fs::write(rig.dir.file(&format!("{old}/{file}")), text).unwrap();
        }
        rig.open("11").await;
        seconds(4).await;
        let elsewhere = json!({"id": "11", "path": null, "why": ELSEWHERE, "listed": false});
        assert_eq!(rig.arrived(), [elsewhere]);
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_ends_by_itself_and_can_begin_again() {
        let mut rig = Rig::new();
        rig.open("11").await;
        seconds(10 * 60).await;
        rig.open("11").await; // counts from now on
        rig.open("12").await;
        seconds(14 * 60).await;
        assert!(rig.arrived().is_empty());
        seconds(64).await;
        assert_eq!(rig.arrived(), [never_came("11"), never_came("12")]);
        assert!(lock(&rig.all.0.waiting).is_empty());

        rig.open("11").await;
        rig.item("11", RAIN);
        rig.finished(&["11"]);
        seconds(4).await;
        assert!(rig.arrived()[0]["path"].is_string());
    }

    #[tokio::test(start_paused = true)]
    async fn only_so_many_are_waited_for() {
        let mut rig = Rig::new();
        for id in 1..=500 {
            assert_eq!(rig.open(&id.to_string()).await, ok());
        }
        // None of them is forgotten for another one, which isn't even opened.
        let refused = json!({"ok": false, "error": TOO_MANY_COMING});
        assert_eq!(rig.open("501").await, refused);
        assert_eq!(lock(&rig.opened).len(), 500);
        // What is waited for already takes no more room, nor does the Workshop itself.
        assert_eq!(rig.open("500").await, ok());
        assert_eq!(rig.all.open(None).await, ok());
        assert!(rig.arrived().is_empty());
        seconds(16 * 60).await;
        let ids = (1..=500).map(|id| never_came(&id.to_string()));
        assert_eq!(rig.arrived(), ids.collect::<Vec<_>>());
        assert_eq!(rig.open("501").await, ok());
    }

    // ---------- the real Steam ----------

    /// Prints what tells how an answer looks, for the day it looks different.
    fn describe(text: &str) {
        let print = |mark: &str, before: usize, after: usize| {
            let count = text.matches(mark).count();
            let Some(place) = text.find(mark) else {
                return println!("  no {mark}");
            };
            let start = text.floor_char_boundary(place.saturating_sub(before));
            let end = text.ceil_char_boundary((place + after).min(text.len()));
            let around = text[start..end].replace(['\n', '\r'], " ");
            println!("  {mark}, {count} times: {around}");
        };
        print("id=\"valve-ssr-data\"", 60, 120);
        print("queryData", 20, 100);
        print("total_count", 60, 240);
        print("serverQuery", 0, 420);
        for mark in ["preview_url", "file_size", "/login/", "openid", "<form"] {
            print(mark, 0, 60);
        }
    }

    /// The answer to one question, or None if there is none.
    async fn text_from(web: &dyn Web, ask: &Ask) -> Option<Vec<u8>> {
        let (first, form) = match ask {
            Ask::List(url) => (url, None),
            Ask::Item(url, form) => (url, Some(form.as_str())),
            Ask::Nothing => panic!("there is nothing to ask"),
        };
        let mut url = first.clone();
        for _ in 0..5 {
            sleep(PAUSE).await;
            let start = Instant::now();
            let no_answer = |e: String| println!("  no answer: {e}");
            let mut answer = web.send(&url, form).await.map_err(no_answer).ok()?;
            let (status, length) = (answer.status, answer.content_length);
            let mut text = Vec::new();
            while let Some(part) = answer.body.chunk().await.map_err(no_answer).ok()? {
                text.extend(part);
            }
            let (host, took) = (url.host_str().unwrap(), start.elapsed());
            println!(
                "  HTTP {status} from {host}, {} bytes in {took:?}, announced as {length:?}, to {:?}",
                text.len(),
                answer.location
            );
            match answer.location.and_then(|to| url.join(&to).ok()) {
                Some(to) => url = to,
                None if status == 200 => return Some(text),
                None => {
                    println!(
                        "  {}",
                        String::from_utf8_lossy(&text[..text.len().min(300)])
                    );
                    return None;
                }
            }
        }
        println!("  it leads from one address to the next");
        None
    }

    async fn steams_text(web: &dyn Web, name: &str, ask: &Ask) -> Option<Vec<u8>> {
        match ask {
            Ask::List(url) | Ask::Item(url, _) => println!("\n{name}: {url}"),
            Ask::Nothing => println!("\n{name}: nothing"),
        }
        let text = timeout(ANSWER_WITHIN, text_from(web, ask)).await;
        text.unwrap_or_else(|_| {
            println!("  no answer within {ANSWER_WITHIN:?}");
            None
        })
    }

    /// The names of the filters in Steam's page, by their groups.
    fn steams_filters(html: &str) -> Option<Vec<(String, Vec<String>)>> {
        fn look_for(value: &Value) -> Option<Value> {
            match value {
                Value::String(text) if text.contains("readytouse_tags") => {
                    look_for(&serde_json::from_str(text).ok()?)
                }
                Value::Array(all) => all.iter().find_map(look_for),
                Value::Object(object) => match object.get("readytouse_tags") {
                    Some(groups) => Some(groups.clone()),
                    None => object.values().find_map(look_for),
                },
                _ => None,
            }
        }
        let (_, data) = html.split_once("id=\"valve-ssr-data\"")?;
        let (_, data) = data.split_once('>')?;
        let mut data = serde_json::Deserializer::from_str(data).into_iter();
        let groups = look_for(&data.next()?.ok()?)?;
        let name = |of: &Value| Some(of["name"].as_str()?.to_string());
        let group = |group: &Value| {
            let tags = group["tags"].as_array()?.iter().map(name);
            Some((name(group)?, tags.collect::<Option<_>>()?))
        };
        groups.as_array()?.iter().map(group).collect()
    }

    /// Every tag that this app knows.
    fn known_tags() -> Vec<&'static str> {
        let all = [&ONLY[..], &TYPES, &CATEGORIES, &RATINGS, &GENRES].concat();
        all.into_iter().chain(resolutions()).collect()
    }

    #[test]
    fn steams_filters_are_found_in_its_page() {
        let groups = json!([
            {"name": "Miscellaneous", "tags": [{"id": "1", "name": "Approved"}, {"name": "3D"}]},
            {"name": "Type", "tags": [{"name": "Scene", "display_name": "Szene"}]},
        ]);
        let tags = json!({"guide_tags": [], "readytouse_tags": groups}).to_string();
        let page =
            |data: Value| format!("<html><script id=\"valve-ssr-data\">{data}</script></html>");
        let expected = [
            ("Miscellaneous".into(), vec!["Approved".into(), "3D".into()]),
            ("Type".into(), vec!["Scene".into()]),
        ];
        let found = steams_filters(&page(json!({"loaderData": ["{}", "x", tags]})));
        assert_eq!(found.unwrap(), expected);
        for without in [
            page_with(&json!([item("11", "readytouse_tags")])),
            page(json!({"readytouse_tags": [{"name": "Type"}]})),
            String::new(),
        ] {
            assert_eq!(steams_filters(&without), None, "{without}");
        }
    }

    /// One question to Steam. None if it doesn't answer it, or not in time.
    async fn ask_steam(web: &dyn Web, name: &str, query: Query) -> Option<Result<Page, Trouble>> {
        let text = steams_text(web, name, &query.ask()).await?;
        describe(&String::from_utf8_lossy(&text));
        let page = read(&query.ask(), query.page, text).await;
        match &page {
            Ok(page) => {
                println!("  read: {} pages, {} items", page.pages, page.count);
                let everyone = page.items.iter().filter(|i| i.is_rated(&["Everyone"]));
                let everyone = everyone.count();
                let here = page.items.len();
                println!("  here: {here}, rated for everyone: {everyone}");
                for item in page.items.iter().take(3) {
                    println!("  {item:?}");
                }
            }
            Err(trouble) => println!("  read: {trouble:?}"),
        }
        Some(page)
    }

    #[tokio::test(start_paused = true)]
    async fn a_steam_that_breaks_off_or_is_silent_has_not_answered() {
        let steam = FakeSteam::default();
        for does in [
            Does::IsAway,
            Does::BreaksOff,
            Does::IsSilent,
            Does::GoesSilent,
            Does::Status(429),
        ] {
            lock(&steam.next).push_back(does);
            let start = Instant::now();
            let ask = ask_steam(&steam, "rain", query_of(&json!({})));
            assert_eq!(ask.await, None);
            assert!(start.elapsed() < Duration::from_secs(30));
        }
        lock(&steam.next).push_back(Does::Says("<form>Sign in</form>".into()));
        let sign_in = ask_steam(&steam, "rain", query_of(&json!({}))).await;
        assert!(sign_in.unwrap().unwrap_err().unreadable);
        let page = ask_steam(&steam, "rain", query_of(&json!({}))).await;
        assert_eq!(page.unwrap().unwrap().items.len(), 1);
    }

    /// Compares the filters with those in Steam's page. An error if ours don't fit
    /// any more, or if nobody can tell although Steam has answered. Else what is
    /// worth a warning.
    async fn compare_filters(web: &dyn Web) -> Result<Vec<String>, String> {
        let Some(page) = steams_text(web, "the filters", &Query::default().ask()).await else {
            let why = "Steam didn't answer, so nobody knows whether the filters still fit";
            return Ok(vec![why.into()]);
        };
        let steams = steams_filters(&String::from_utf8_lossy(&page));
        let Some(steams) = steams else {
            return Err("Steam's page has no list of filters any more".into());
        };
        let known = known_tags();
        let mut missing = known.clone();
        let mut warnings = Vec::new();
        for (group, tags) in &steams {
            println!("  {group}: {tags:?}");
            // Of assets, which aren't listed.
            if ["Asset Type", "Asset Genre", "Script Type"].contains(&group.as_str()) {
                continue;
            }
            missing.retain(|known| !tags.iter().any(|tag| tag == known));
            for tag in tags.iter().map(String::as_str) {
                let unused = ["Application", "Asset", "Asset Pack"].contains(&tag);
                if !unused && !known.contains(&tag) {
                    warnings.push(format!("Steam has a new filter in {group}: {tag}"));
                }
            }
        }
        if !missing.is_empty() {
            return Err(format!("Steam doesn't have {missing:?}"));
        }
        Ok(warnings)
    }

    #[tokio::test(start_paused = true)]
    async fn filters_that_cant_be_compared_are_only_fine_without_an_answer() {
        let steam = FakeSteam::default();
        let page = |tags: Vec<&str>| {
            let tags: Vec<_> = tags.iter().map(|tag| json!({"name": tag})).collect();
            let data = json!({"readytouse_tags": [{"name": "All", "tags": tags}]});
            Does::Says(format!("<script id=\"valve-ssr-data\">{data}</script>"))
        };
        let silent = "Steam didn't answer, so nobody knows whether the filters still fit";
        let silent = Ok(vec![silent.to_string()]);
        let gone = Err("Steam's page has no list of filters any more".to_string());
        let (all, mut fewer) = (known_tags(), known_tags());
        let newer = [&all[..], &["New"]].concat();
        fewer.retain(|tag| *tag != "Anime");
        for (does, expected) in [
            (Does::IsAway, silent.clone()),
            (Does::Status(429), silent),
            (
                Does::Says(page_with(&json!([item("11", "Rain")]))),
                gone.clone(),
            ),
            (Does::Says("<form>Sign in</form>".into()), gone),
            (page(all), Ok(vec![])),
            (
                page(newer),
                Ok(vec!["Steam has a new filter in All: New".into()]),
            ),
            (page(fewer), Err("Steam doesn't have [\"Anime\"]".into())),
        ] {
            lock(&steam.next).push_back(does);
            assert_eq!(compare_filters(&steam).await, expected);
        }
    }

    /// Only this one asks Steam. The list isn't there for programs, so one day it
    /// may look different: then this fails, and the app says so to its users. A
    /// Steam that doesn't answer is only worth a warning.
    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "asks Steam over the internet"]
    async fn steam_still_answers() {
        let web = crate::net::Steam::new().unwrap();
        // Said last, so that the rest is looked at all the same.
        let filters = compare_filters(&web).await;
        for warning in filters.iter().flatten() {
            println!("\n::warning title=Steam::{warning}");
        }
        let mut all = Vec::new();
        for (name, query) in [
            ("the first page", json!({})),
            ("the second page", json!({"page": 2})),
            ("rain, popular", json!({"search": "rain", "sort": "trend"})),
            (
                "rain, best match",
                json!({"search": "rain", "sort": "match"}),
            ),
            (
                "rain, updated",
                json!({"search": "rain", "sort": "updated"}),
            ),
            (
                "popular scenes",
                json!({"types": ["Scene"], "sort": "mostSubscribed"}),
            ),
            (
                "the best web pages",
                json!({"types": ["Web"], "sort": "topRated"}),
            ),
            (
                "new videos for all ages",
                json!({"types": ["Video"], "sort": "newest", "ratings": RATINGS}),
            ),
            (
                "the year's best for some",
                json!({"days": 365, "ratings": ["Questionable", "Mature"]}),
            ),
            // No item was both when this was written.
            (
                "anime or nature",
                json!({"genres": {"wanted": ["Anime", "Nature"]}}),
            ),
            (
                "one size without games",
                json!({"resolutions": ["Dual 3840 x 1080"],
                "genres": {"hidden": ["Game"]}}),
            ),
        ] {
            let query = query_of(&query);
            let page = ask_steam(&web, name, query.clone()).await;
            all.push((name, query, page));
        }
        let nothing = query_of(&json!({"search": "qzxjvkwqzxjvkwqzxjvkw"}));
        let nothing = ask_steam(&web, "nothing", nothing).await;
        // One that is there for sure: whoever made it could take down any other.
        let first = all[0].2.as_ref().and_then(|page| page.as_ref().ok());
        let listed = first.and_then(|page| page.items.first()).cloned();
        let one = match &listed {
            Some(item) => {
                let query = query_of(&json!({"search": item.id}));
                ask_steam(&web, "one item", query).await
            }
            None => None,
        };
        if all.iter().any(|(.., page)| page.is_none()) || nothing.is_none() || one.is_none() {
            println!(
                "\n::warning title=Steam::Steam didn't answer everything, so nobody knows \
                 whether the Workshop's list can still be read"
            );
        }

        if let Some(nothing) = nothing {
            assert!(nothing.unwrap().items.is_empty());
        }
        if let Some(one) = one {
            let one = one.unwrap();
            let [item] = &one.items[..] else {
                panic!("not one item: {:?}", one.items);
            };
            let listed = listed.unwrap();
            assert_eq!((&item.id, item.kind), (&listed.id, listed.kind));
        }
        let read = all
            .into_iter()
            .filter_map(|(name, query, page)| Some((name, query, page?.unwrap())));
        let read: Vec<_> = read.collect();
        for (n, (name, query, page)) in read.iter().enumerate() {
            assert!(page.items.len() > 10, "{name}");
            assert!(page.pages > 0 && page.count >= page.items.len() as u64);
            // Single ones may lack something.
            for has in [
                |item: &Found| item.title != "Untitled",
                |item: &Found| item.picture.is_some(),
                |item: &Found| item.kind.is_some(),
                |item: &Found| item.size > 0,
            ] {
                let have = page.items.iter().filter(|item| has(item)).count();
                assert!(have * 2 > page.items.len(), "{:?}", page.items);
            }
            for item in &page.items {
                // Of two ratings Steam can only be asked to leave out the third. So what
                // isn't rated comes too, and the app leaves it out.
                let unrated = query.ratings.len() == 2 && item.ratings.is_empty();
                assert!(unrated || item.is_rated(&query.ratings), "{name}: {item:?}");
                if let [only] = query.types[..] {
                    let kind = item.kind.map(kind_for_page);
                    assert_eq!(kind, Some(&*only.to_lowercase()), "{name}: {item:?}");
                }
            }
            // Each is another list.
            assert!(
                !read[..n].iter().any(|(.., before)| before == page),
                "{name}"
            );
        }
        // Steam takes an order that it doesn't know for the popular one.
        let list = |name: &str| {
            read.iter()
                .find(|(n, ..)| *n == name)
                .map(|(.., page)| page)
        };
        if let Some(popular) = list("rain, popular") {
            for name in ["rain, best match", "rain, updated"] {
                let Some(other) = list(name) else {
                    continue;
                };
                let is_popular = |item: &&Found| popular.items.iter().any(|p| p.id == item.id);
                let same = other.items.iter().filter(is_popular).count();
                println!(
                    "{name}: {same} of {} are among the popular ones",
                    other.items.len()
                );
                assert!(
                    same * 2 < other.items.len(),
                    "{name} is no order of its own"
                );
            }
        }
        filters.unwrap();
    }
}
