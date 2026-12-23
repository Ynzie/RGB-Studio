//! Steam's Workshop of Wallpaper Engine: the addresses of its public pages, what
//! is in Steam's answers, and whether Steam has finished an item. Nothing is
//! fetched here.
//!
//! Steam has no list for programs without a key. The page for people has it as
//! JSON in it, and that is what is read here.

use super::library::{libraries, quoted, read_text, workshop_of, Kind, MAX_TITLE};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use url::Url;

/// Wallpaper Engine's number at Steam.
pub const APP: &str = "431960";
/// A longer answer isn't read.
pub const MAX_ANSWER: usize = 8 << 20;
/// Where Steam keeps the pictures of items. The page may load them from there.
pub const PICTURE_HOSTS: [&str; 2] = [
    "images.steamusercontent.com",
    "steamuserimages-a.akamaihd.net",
];

const LIST: &str = "https://steamcommunity.com/workshop/browse/";
const ITEM: &str = "https://api.steampowered.com/ISteamRemoteStorage/GetPublishedFileDetails/v1/";
const ITEMS_ON_A_PAGE: u64 = 30;
/// Steam counts items that it doesn't send: up to two were seen on a full page.
/// So many can be missing without anything being wrong.
const MAY_BE_MISSING: u64 = 5;
const MAX_PAGE: u32 = 1000;
const MAX_SEARCH: usize = 200;
/// Of an address of a picture.
const MAX_ADDRESS: usize = 1000;
/// So many times one JSON is a text within another one.
const MAX_WITHIN: usize = 4;
/// Folders within folders. What is deeper counts as a file.
const MAX_FOLDERS: usize = 20;
const UNTITLED: &str = "Untitled";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    /// Popular in the last seven days.
    Trend,
    TopRated,
    Newest,
    MostSubscribed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    /// Words, an item's number, or a link to one.
    pub search: String,
    pub sort: Sort,
    /// Scene, Video or Web. Steam has no others to choose from.
    pub kind: Option<Kind>,
    /// Also what isn't rated for everyone.
    pub adult: bool,
    /// The first one is 1.
    pub page: u32,
}

/// What to ask Steam.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    List(Url),
    /// One item by its number: the address, and the form that is sent there.
    Item(Url, String),
}

impl Query {
    /// The same with nothing in it that Steam isn't asked for.
    pub fn tidied(mut self) -> Query {
        self.search = self.search.trim().chars().take(MAX_SEARCH).collect();
        self.page = self.page.clamp(1, MAX_PAGE);
        self
    }

    pub fn ask(&self) -> Ask {
        let Query {
            search,
            sort,
            kind,
            adult,
            page,
        } = self.clone().tidied();
        if let Some(id) = item_meant(&search) {
            let form = format!("itemcount=1&publishedfileids%5B0%5D={id}");
            return Ask::Item(address(ITEM), form);
        }
        let sort = match sort {
            Sort::Trend => "trend",
            Sort::TopRated => "toprated",
            Sort::Newest => "mostrecent",
            Sort::MostSubscribed => "totaluniquesubscribers",
        };
        let mut url = address(LIST);
        let mut parts = url.query_pairs_mut();
        parts
            .append_pair("appid", APP)
            .append_pair("section", "readytouseitems")
            .append_pair("browsesort", sort)
            .append_pair("actualsort", sort)
            .append_pair("p", &page.to_string())
            .append_pair("numperpage", &ITEMS_ON_A_PAGE.to_string());
        if sort == "trend" {
            parts.append_pair("days", "7");
        }
        if !search.is_empty() {
            parts.append_pair("searchtext", &search);
        }
        let kind = match kind {
            Some(Kind::Scene) => Some("Scene"),
            Some(Kind::Video) => Some("Video"),
            Some(Kind::Web) => Some("Web"),
            _ => None,
        };
        for tag in kind.into_iter().chain((!adult).then_some("Everyone")) {
            parts.append_pair("requiredtags[]", tag);
        }
        parts.append_pair("excludedtags[]", "Application");
        drop(parts);
        Ask::List(url)
    }
}

fn address(text: &str) -> Url {
    Url::parse(text).expect("it is one of our own")
}

/// The item's number, if that is what is searched for: the number itself, or a
/// link to the item's page.
fn item_meant(search: &str) -> Option<String> {
    let is_number = |text: &str| (6..=20).contains(&text.len()) && is_id(text);
    if is_number(search) {
        return Some(search.into());
    }
    let link = match search.split_once("://") {
        Some(_) => Url::parse(search),
        None => Url::parse(&format!("https://{search}")),
    };
    let link = link.ok()?;
    let host = link.host_str()?;
    let page = matches!(
        link.path().trim_end_matches('/'),
        "/sharedfiles/filedetails" | "/workshop/filedetails"
    );
    if !page || !matches!(host, "steamcommunity.com" | "www.steamcommunity.com") {
        return None;
    }
    let (_, id) = link.query_pairs().find(|(name, _)| name == "id")?;
    is_number(&id).then(|| id.into_owned())
}

/// Whether this can be an item's number. Anything else could lead anywhere, as a
/// part of an address or of a path.
pub fn is_id(text: &str) -> bool {
    (1..=20).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
}

/// What opens an item in Steam, or without one the whole Workshop. None if this
/// isn't an item's number.
pub fn in_steam(id: Option<&str>) -> Option<String> {
    match id {
        None => Some(format!("steam://url/SteamWorkshopPage/{APP}")),
        Some(id) => is_id(id).then(|| format!("steam://url/CommunityFilePage/{id}")),
    }
}

// ---------- Steam's answers ----------

/// An item in Steam's Workshop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Digits only.
    pub id: String,
    pub title: String,
    /// An address at one of `PICTURE_HOSTS`.
    pub picture: Option<String>,
    pub kind: Option<Kind>,
    /// Rated for everyone, by the one who made it.
    pub everyone: bool,
    pub subscribers: u64,
    /// In bytes.
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub items: Vec<Found>,
    /// How many pages and items there are in all.
    pub pages: u32,
    pub count: u64,
}

/// Steam's answer isn't what it was when this was written. Says what is missing,
/// for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unreadable(pub &'static str);

/// The list in the Workshop's page. `asked`: which page of it was asked for.
pub fn read_list(html: &str, asked: u32) -> Result<Page, Unreadable> {
    if html.len() > MAX_ANSWER {
        return Err(Unreadable("it is too long"));
    }
    let data = data_of(html).ok_or(Unreadable("there is no data in it"))?;
    let mut list = None;
    look_for_list(data, MAX_WITHIN, &mut list);
    let list = list.ok_or(Unreadable("there is no list in it"))?;
    if number(list.get("eresult")).is_some_and(|result| result != 1) {
        return Err(Unreadable("the list is an error"));
    }
    let results = list["results"].as_array().map_or(&[][..], Vec::as_slice);
    let items = read_items(results)?;
    let pages = number(list.get("total_pages")).unwrap_or(1);
    let count = number(list.get("total_count")).unwrap_or(items.len() as u64);
    if items.is_empty() && !results.is_empty() {
        return Err(Unreadable("no item can be used"));
    }
    // Nothing is left for a page behind the last one.
    let before = ITEMS_ON_A_PAGE * u64::from(asked.saturating_sub(1));
    let expected = count.saturating_sub(before).min(ITEMS_ON_A_PAGE);
    if items.is_empty() && expected > MAY_BE_MISSING {
        return Err(Unreadable("the items are missing"));
    }
    Ok(Page {
        pages: pages.min(u64::from(MAX_PAGE)) as u32,
        count,
        items,
    })
}

/// What Steam says about one item. An empty page if there is no such item.
pub fn read_item(json: &str) -> Result<Page, Unreadable> {
    if json.len() > MAX_ANSWER {
        return Err(Unreadable("it is too long"));
    }
    let answer: Value = serde_json::from_str(json).map_err(|_| Unreadable("it isn't JSON"))?;
    let items = answer["response"]["publishedfiledetails"].as_array();
    let items = items.filter(|items| !items.is_empty());
    let items = items.ok_or(Unreadable("there is no item in it"))?;
    // 1 means that Steam has it, 9 that there is no such item. All others are
    // troubles that may pass.
    let result = |item: &Value| item.get("result").map(|result| number(Some(result)));
    if !items
        .iter()
        .all(|i| matches!(result(i), None | Some(Some(1 | 9))))
    {
        return Err(Unreadable("the item is an error"));
    }
    let items = read_items(items)?;
    Ok(Page {
        pages: 1,
        count: items.len() as u64,
        items,
    })
}

/// What Steam's own scripts make the page of. It is JSON, in an element of its
/// own.
fn data_of(html: &str) -> Option<Value> {
    let (_, rest) = html.split_once("id=\"valve-ssr-data\"")?;
    let (_, rest) = rest.split_once('>')?;
    // Whatever comes behind it doesn't matter.
    let mut values = serde_json::Deserializer::from_str(rest).into_iter();
    values.next()?.ok()
}

/// Looks through all of it, also through what is JSON in a text again. There can
/// be several lists; the first with something in it counts, or else the first.
fn look_for_list(value: Value, within: usize, list: &mut Option<Map<String, Value>>) {
    let entries =
        |list: &Map<String, Value>| list.get("results").and_then(Value::as_array).map(Vec::len);
    if list.as_ref().and_then(entries).is_some_and(|n| n > 0) {
        return;
    }
    match value {
        Value::String(text) if within > 0 && text.contains("total_count") => {
            if let Ok(value) = serde_json::from_str(&text) {
                look_for_list(value, within - 1, list);
            }
        }
        Value::Array(all) => {
            for value in all {
                look_for_list(value, within, list);
            }
        }
        Value::Object(object) => {
            if object.contains_key("total_count") && entries(&object).is_some() {
                if list.is_none() || entries(&object) > Some(0) {
                    *list = Some(object);
                }
                return;
            }
            for (_, value) in object {
                look_for_list(value, within, list);
            }
        }
        _ => {}
    }
}

/// Leaves out what isn't a wallpaper that could be shown.
fn read_items(items: &[Value]) -> Result<Vec<Found>, Unreadable> {
    let ids: Vec<_> = items.iter().map(id_of).collect();
    if !ids.is_empty() && ids.iter().all(Option::is_none) {
        return Err(Unreadable("no item has a number"));
    }
    let mut seen = HashSet::new();
    let items = items.iter().zip(ids);
    let items = items.filter_map(|(item, id)| read_item_of_list(item, id?));
    Ok(items.filter(|item| seen.insert(item.id.clone())).collect())
}

fn id_of(item: &Value) -> Option<String> {
    let id = match &item["publishedfileid"] {
        Value::String(id) => id.clone(),
        Value::Number(id) => id.as_u64()?.to_string(),
        _ => return None,
    };
    (is_id(&id) && id.bytes().any(|b| b != b'0')).then_some(id)
}

fn read_item_of_list(item: &Value, id: String) -> Option<Found> {
    // 1 means that Steam has it.
    if number(item.get("result")).is_some_and(|result| result != 1) {
        return None;
    }
    let of_app = |key: &str| number(item.get(key)).map(|app| app.to_string());
    let app = of_app("consumer_appid").or_else(|| of_app("consumer_app_id"));
    if app.is_some_and(|app| app != APP) {
        return None;
    }
    let tags = item["tags"].as_array().map_or(&[][..], Vec::as_slice);
    let has = |name: &str| {
        let is_it = |text: &Value| text.as_str().is_some_and(|t| t.eq_ignore_ascii_case(name));
        tags.iter()
            .any(|tag| is_it(&tag["tag"]) || is_it(&tag["display_name"]))
    };
    if has("Application") {
        return None;
    }
    let kinds = [
        ("Scene", Kind::Scene),
        ("Video", Kind::Video),
        ("Web", Kind::Web),
    ];
    let kind = kinds.into_iter().find(|(name, _)| has(name));
    Some(Found {
        id,
        title: title(item["title"].as_str().unwrap_or("")),
        picture: item["preview_url"].as_str().and_then(picture),
        kind: kind.map(|(_, kind)| kind),
        everyone: has("Everyone"),
        subscribers: number(item.get("subscriptions")).unwrap_or(0),
        size: number(item.get("file_size")).unwrap_or(0),
    })
}

/// Steam writes large numbers as texts.
fn number(value: Option<&Value>) -> Option<u64> {
    match value? {
        Value::Number(n) => n.as_u64(),
        Value::String(text) if is_id(text) => text.parse().ok(),
        _ => None,
    }
}

fn title(text: &str) -> String {
    let title = text.replace(char::is_control, " ");
    let title: String = title.trim().chars().take(MAX_TITLE).collect();
    if title.is_empty() {
        return UNTITLED.into();
    }
    title
}

/// Only from where Steam keeps them: the page doesn't load any others.
fn picture(address: &str) -> Option<String> {
    if address.len() > MAX_ADDRESS {
        return None;
    }
    let url = Url::parse(address).ok()?;
    let ours = url.scheme() == "https"
        && PICTURE_HOSTS.contains(&url.host_str()?)
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none();
    ours.then(|| url.into())
}

// ---------- what Steam has downloaded ----------

/// The folder of this item, in any Steam library, once all of it is there.
/// `steam`: where Steam may be.
pub fn downloaded(steam: &[PathBuf], id: &str) -> Option<PathBuf> {
    if !is_id(id) {
        return None;
    }
    let folders = libraries(steam)
        .into_iter()
        .map(|library| workshop_of(&library).join(id));
    folders.into_iter().find(|folder| is_complete(folder))
}

/// Whether Steam has finished the item in this folder: it says so, and nothing
/// of it is left where Steam puts together what it downloads.
pub fn is_complete(folder: &Path) -> bool {
    Finished::default().has(folder)
}

/// The same for many items: what Steam says about a library is only read once.
#[derive(Default)]
pub struct Finished(HashMap<PathBuf, Workshop>);

/// What a library's `steamapps/workshop` says about the items in it.
struct Workshop {
    installed: HashSet<String>,
    /// Where Steam puts together what it downloads. It may leave empty folders.
    downloads: PathBuf,
    downloading: HashSet<OsString>,
}

impl Finished {
    pub fn has(&mut self, folder: &Path) -> bool {
        // <library>/steamapps/workshop/content/431960/<id>
        let (Some(id), Some(workshop)) = (folder.file_name(), folder.ancestors().nth(3)) else {
            return false;
        };
        if !id.to_str().is_some_and(is_id) || !folder.is_dir() {
            return false;
        }
        if !self.0.contains_key(workshop) {
            self.0.insert(workshop.into(), Workshop::read(workshop));
        }
        self.0[workshop].has_finished(id)
    }
}

impl Workshop {
    fn read(folder: &Path) -> Workshop {
        let manifest = read_text(&folder.join(format!("appworkshop_{APP}.acf")));
        let downloads = folder.join("downloads").join(APP);
        let entries = fs::read_dir(&downloads).into_iter().flatten().flatten();
        Workshop {
            installed: manifest.map_or(HashSet::new(), |text| installed(&text)),
            downloading: entries.map(|entry| entry.file_name()).collect(),
            downloads,
        }
    }

    fn has_finished(&self, id: &OsStr) -> bool {
        id.to_str().is_some_and(|id| self.installed.contains(id))
            && !(self.downloading.contains(id) && has_files(&self.downloads.join(id), MAX_FOLDERS))
    }
}

/// The items that an appworkshop_431960.acf has among the installed ones. It is
/// made of `"key" "value"` and `"key" { ... }`.
fn installed(manifest: &str) -> HashSet<String> {
    const INSTALLED: &str = "WorkshopItemsInstalled";
    let mut found = HashSet::new();
    let mut within: Vec<String> = Vec::new();
    let mut key: Option<String> = None;
    let mut chars = manifest.chars();
    while let Some(c) = chars.next() {
        match c {
            '{' => {
                let name = key.take().unwrap_or_default();
                if within.len() == 2 && within[1].eq_ignore_ascii_case(INSTALLED) {
                    found.insert(name.clone());
                }
                within.push(name);
            }
            '}' => {
                key = None;
                within.pop();
            }
            '"' => match (quoted(&mut chars), key.take()) {
                (Some(word), None) => key = Some(word),
                (Some(_), Some(_)) => {}
                (None, _) => break,
            },
            _ => {}
        }
    }
    found
}

/// Whether there is any file in it. Steam may leave empty folders behind.
fn has_files(folder: &Path, within: usize) -> bool {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut folders = entries.map(|entry| {
        let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
        is_folder.then(|| entry.path())
    });
    folders.any(|folder| match folder {
        Some(folder) if within > 0 => has_files(&folder, within - 1),
        _ => true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::test_dir::TestDir;
    use serde_json::json;

    fn query(search: &str) -> Query {
        Query {
            search: search.into(),
            sort: Sort::Trend,
            kind: None,
            adult: false,
            page: 1,
        }
    }

    /// What is asked for, without what is the same each time.
    fn asked(query: Query) -> Vec<(String, String)> {
        let Ask::List(url) = query.ask() else {
            panic!("{query:?} is one item");
        };
        let (address, _) = url.as_str().split_once('?').unwrap();
        assert_eq!(address, "https://steamcommunity.com/workshop/browse/");
        let mut parts: Vec<_> = url.query_pairs().into_owned().collect();
        for (name, value) in [
            ("appid", "431960"),
            ("section", "readytouseitems"),
            ("numperpage", "30"),
            ("excludedtags[]", "Application"),
        ] {
            let same = |part: &(String, String)| part.0 == name;
            let place = parts.iter().position(same).expect(name);
            assert_eq!(parts.remove(place).1, value);
            assert!(!parts.iter().any(same), "{name} twice");
        }
        parts
    }

    fn parts(parts: &[(&str, &str)]) -> Vec<(String, String)> {
        let own = |(name, value): &(&str, &str)| (name.to_string(), value.to_string());
        parts.iter().map(own).collect()
    }

    #[test]
    fn asks_for_every_order() {
        for (sort, name) in [
            (Sort::Trend, "trend"),
            (Sort::TopRated, "toprated"),
            (Sort::Newest, "mostrecent"),
            (Sort::MostSubscribed, "totaluniquesubscribers"),
        ] {
            let mut expected = vec![("browsesort", name), ("actualsort", name), ("p", "1")];
            expected.extend((sort == Sort::Trend).then_some(("days", "7")));
            expected.push(("requiredtags[]", "Everyone"));
            let query = Query { sort, ..query("") };
            assert_eq!(asked(query), parts(&expected));
        }
    }

    #[test]
    fn asks_for_a_kind_and_for_whom() {
        let tags = |kind, adult| {
            let query = Query {
                kind,
                adult,
                ..query("")
            };
            let tags = asked(query).into_iter();
            let tags = tags.filter(|(name, _)| name == "requiredtags[]");
            tags.map(|(_, tag)| tag).collect::<Vec<_>>()
        };
        assert_eq!(tags(None, false), ["Everyone"]);
        assert_eq!(tags(Some(Kind::Scene), false), ["Scene", "Everyone"]);
        assert_eq!(tags(Some(Kind::Video), true), ["Video"]);
        assert_eq!(tags(Some(Kind::Web), true), ["Web"]);
        assert!(tags(None, true).is_empty());
        assert!(tags(Some(Kind::Application), true).is_empty());
    }

    #[test]
    fn a_search_stays_one_part_of_the_address() {
        for (search, sent) in [
            ("rain", "searchtext=rain"),
            ("  night city ", "searchtext=night+city"),
            ("a&p=2#x", "searchtext=a%26p%3D2%23x"),
            ("Tür", "searchtext=T%C3%BCr"),
            ("12345", "searchtext=12345"), // too short for an item
            ("https://example.com/?id=1234567890", "%3Fid%3D1234567890"),
        ] {
            let Ask::List(url) = query(search).ask() else {
                panic!("{search}");
            };
            assert!(url.as_str().contains(sent), "{url}");
            assert_eq!(url.host_str(), Some("steamcommunity.com"));
            let found = asked(query(search));
            let found = found.iter().find(|(name, _)| name == "searchtext").unwrap();
            assert_eq!(found.1, search.trim());
        }
        assert!(!asked(query("  ")).iter().any(|(n, _)| n == "searchtext"));
        let long = asked(query(&"ü".repeat(5000)));
        assert!(long.contains(&("searchtext".into(), "ü".repeat(200))));
    }

    #[test]
    fn a_page_is_one_there_can_be() {
        for (page, sent) in [(0, "1"), (1, "1"), (7, "7"), (1000, "1000"), (5000, "1000")] {
            let query = Query { page, ..query("") };
            assert!(asked(query).contains(&("p".into(), sent.into())));
        }
    }

    #[test]
    fn a_number_or_a_link_means_one_item() {
        const ID: &str = "1234567890";
        for search in [
            ID,
            " 1234567890 ",
            "https://steamcommunity.com/sharedfiles/filedetails/?id=1234567890",
            "http://steamcommunity.com/sharedfiles/filedetails?id=1234567890",
            "https://steamcommunity.com/workshop/filedetails/?id=1234567890&searchtext=a",
            "https://steamcommunity.com/workshop/filedetails/?l=german&id=1234567890#x",
            "steamcommunity.com/sharedfiles/filedetails/?id=1234567890",
        ] {
            let Ask::Item(url, form) = query(search).ask() else {
                panic!("{search}");
            };
            assert_eq!(
                url.as_str(),
                "https://api.steampowered.com/ISteamRemoteStorage/GetPublishedFileDetails/v1/"
            );
            let form: Vec<_> = url::form_urlencoded::parse(form.as_bytes()).collect();
            assert_eq!(form.len(), 2);
            assert_eq!(form[0], ("itemcount".into(), "1".into()));
            assert_eq!(form[1], ("publishedfileids[0]".into(), ID.into()));
        }
        for search in [
            "12345",
            "123456789012345678901",
            "１２３４５６７",
            "https://steamcommunity.com/sharedfiles/filedetails/?id=12&id=1234567",
            "https://steamcommunity.com/sharedfiles/filedetails/?id=123456x",
            "https://steamcommunity.com/id/someone/?id=1234567",
            "https://steamcommunity.com.example.com/sharedfiles/filedetails/?id=1234567",
        ] {
            assert!(matches!(query(search).ask(), Ask::List(_)), "{search}");
        }
    }

    #[test]
    fn steam_only_gets_numbers_to_open() {
        let whole = "steam://url/SteamWorkshopPage/431960";
        assert_eq!(in_steam(None).as_deref(), Some(whole));
        let one = "steam://url/CommunityFilePage/1234567890";
        assert_eq!(in_steam(Some("1234567890")).as_deref(), Some(one));
        for bad in ["", " 1", "-1", "1 -x", "1/../2", "1\"", "١٢٣", "x"] {
            assert_eq!(in_steam(Some(bad)), None, "{bad}");
        }
        assert_eq!(in_steam(Some(&"1".repeat(21))), None);
    }

    // ---------- the list ----------

    fn item(id: &str, title: &str) -> Value {
        json!({
            "result": 1,
            "publishedfileid": id,
            "title": title,
            "preview_url": format!("https://images.steamusercontent.com/ugc/{id}/ABC/"),
            "file_size": "1048576",
            "consumer_appid": 431960,
            "subscriptions": 4321,
            "tags": [{"tag": "Video", "display_name": "Video"},
                {"tag": "Everyone", "display_name": "Everyone"}],
        })
    }

    fn list(items: Value) -> Value {
        json!({"eresult": 1, "total_pages": 334, "total_count": 10_000, "results": items})
    }

    /// A page as Steam makes them, with the list in it, `times` as a text.
    fn page(json: &Value, times: usize) -> String {
        let query = |key: &str, data: &Value| json!({"state": {"data": data, "status": "success"}, "queryKey": [key, 431960]});
        let queries = [query("app", &json!({"total": 3})), query("list", json)];
        let queries = json!({"mutations": [], "queries": queries});
        let queries = (0..times).fold(queries, |all, _| json!(all.to_string()));
        let data = json!({
            "loaderData": ["{\"serverQuery\":{\"childpublishedfileid\":\"\"}}", "{}", "null"],
            "clientAssets": {"js": [{"href": "https://example.com/a.js"}]},
            "renderContext": {"queryData": queries},
        });
        // Or a title could end the element.
        let data = data.to_string().replace('<', r"\u003c");
        format!(
            "<!DOCTYPE html><html><head><title>Steam \"Workshop\"</title></head>\
             <body><div data-x=\"1\">It's</div>\
             <script type=\"application/json\" id=\"valve-ssr-data\" nonce=\"1-a\">{data}</script>\
             <script>{{const e=document.getElementById(\"valve-ssr-data\");\
             const d=JSON.parse(e.textContent);}}</script></body></html>"
        )
    }

    #[test]
    fn reads_the_list_however_deep_it_is() {
        for times in [0, 1, 2] {
            let html = page(
                &list(json!([item("11", "Rain"), item("12", "Snow")])),
                times,
            );
            let read = read_list(&html, 1).unwrap();
            assert_eq!((read.pages, read.count), (334, 10_000));
            assert_eq!(
                read.items[0],
                Found {
                    id: "11".into(),
                    title: "Rain".into(),
                    picture: Some("https://images.steamusercontent.com/ugc/11/ABC/".into()),
                    kind: Some(Kind::Video),
                    everyone: true,
                    subscribers: 4321,
                    size: 1 << 20,
                }
            );
            assert_eq!(read.items[1].title, "Snow");
            assert_eq!(read.items.len(), 2);
        }
    }

    fn read(items: Value) -> Vec<Found> {
        read_list(&page(&list(items), 1), 1).unwrap().items
    }

    #[test]
    fn titles_are_only_texts() {
        for title in [
            r#"The "best" \ one"#,
            "</script><script>alert(1)</script>",
            r"\u0041 and \n",
            "Größe 雨 🌧",
            r#"{"total_count":1,"results":[]}"#,
            r#"id="valve-ssr-data">{}"#,
        ] {
            for times in [0, 1, 2] {
                let html = page(&list(json!([item("11", title)])), times);
                assert_eq!(read_list(&html, 1).unwrap().items[0].title, title);
            }
        }
        let cleaned = |title: &str| read(json!([item("11", title)]))[0].title.clone();
        assert_eq!(cleaned("  a\n\tb\u{0}  "), "a  b");
        assert_eq!(cleaned(" \n "), "Untitled");
        assert_eq!(cleaned(&"ü".repeat(500)), "ü".repeat(200));
    }

    #[test]
    fn what_is_missing_is_left_out() {
        let found = read(json!([{"publishedfileid": "11"}]));
        let nothing = Found {
            id: "11".into(),
            title: "Untitled".into(),
            picture: None,
            kind: None,
            everyone: false,
            subscribers: 0,
            size: 0,
        };
        assert_eq!(found, [nothing]);
        let numbers = json!([{"publishedfileid": 12, "file_size": 7, "subscriptions": "8",
            "title": 9, "preview_url": 10, "tags": "Video"}]);
        let found = &read(numbers)[0];
        assert_eq!(
            (found.id.as_str(), found.size, found.subscribers),
            ("12", 7, 8)
        );
        let odd = json!([{"publishedfileid": "13", "file_size": -7, "subscriptions": 1.5,
            "tags": [null, 3, {"tag": null}]}]);
        assert_eq!(read(odd)[0].size, 0);
    }

    #[test]
    fn only_wallpapers_are_listed_and_each_once() {
        let mut items = vec![item("11", "Rain"), item("11", "Rain again"), json!(null)];
        for id in ["", "0", "1a", "-5", "../../x", "123456789012345678901"] {
            items.push(item(id, "no number"));
        }
        for (key, value) in [
            ("tags", json!([{"tag": "Application"}])),
            (
                "tags",
                json!([{"tag": "Video"}, {"display_name": "application"}]),
            ),
            ("consumer_appid", json!(730)),
            ("consumer_appid", json!("730")),
            ("result", json!(9)),
        ] {
            let mut item = item(&(100 + items.len()).to_string(), "no wallpaper");
            item[key] = value;
            items.push(item);
        }
        items.push(item("12", "Snow"));
        let titles: Vec<_> = read(json!(items)).into_iter().map(|i| i.title).collect();
        assert_eq!(titles, ["Rain", "Snow"]);
    }

    #[test]
    fn pictures_only_come_from_steam() {
        for good in [
            "https://images.steamusercontent.com/ugc/1/A/?imw=200&imh=200",
            "https://steamuserimages-a.akamaihd.net/ugc/1/A/",
        ] {
            assert_eq!(picture(good).as_deref(), Some(good));
        }
        for bad in [
            "http://images.steamusercontent.com/ugc/1/A/",
            "https://example.com/ugc/1/A/",
            "https://images.steamusercontent.com.example.com/a",
            "https://images.steamusercontent.com@example.com/a",
            "https://a@images.steamusercontent.com/a",
            "https://images.steamusercontent.com:8443/a",
            "//images.steamusercontent.com/a",
            "javascript:alert(1)",
            "",
        ] {
            assert_eq!(picture(bad), None, "{bad}");
        }
        let long = format!("https://{}/{}", PICTURE_HOSTS[0], "a".repeat(2000));
        assert_eq!(picture(&long), None);
        let quoted = picture("https://images.steamusercontent.com/a\" onerror=\"x").unwrap();
        assert!(!quoted.contains(['"', ' ']), "{quoted}");
    }

    #[test]
    fn nothing_found_is_a_list_too() {
        let none = json!({"eresult": 1, "total_pages": 0, "total_count": 0, "results": []});
        let nothing = Page {
            items: vec![],
            pages: 0,
            count: 0,
        };
        assert_eq!(read_list(&page(&none, 1), 1), Ok(nothing));
    }

    #[test]
    fn a_list_that_lost_its_items_isnt_an_empty_one() {
        let why = |list: &Value, asked: u32| read_list(&page(list, 1), asked).map_err(|e| e.0);
        let missing = Err("the items are missing");
        // It says that there are 10,000 on 334 pages.
        let mut none = list(json!([]));
        for asked in [1, 2, 334] {
            assert_eq!(why(&none, asked), missing, "page {asked}");
        }
        // Behind the last page there is nothing.
        for asked in [335, 1000] {
            let behind = why(&none, asked).unwrap();
            assert_eq!((behind.items.len(), behind.pages), (0, 334));
        }
        for pages in [json!(0), json!(null)] {
            none["total_pages"] = pages;
            assert_eq!(why(&none, 1), missing);
        }
        // Steam counts a few that it doesn't send, so a short page can be empty.
        for (count, asked, is_missing) in [
            (1, 1, false),
            (5, 1, false),
            (6, 1, true),
            (5, 0, false), // the same as the first page
            (6, 0, true),
            (30, 1, true),
            (31, 2, false), // one is left for the last page
            (35, 2, false),
            (36, 2, true),
            (36, 3, false),
            (u64::MAX, u32::MAX, true),
        ] {
            none["total_count"] = json!(count);
            none["total_pages"] = json!(count.div_ceil(30));
            let read = why(&none, asked);
            if is_missing {
                assert_eq!(read, missing, "{count}, page {asked}");
            } else {
                let read = read.unwrap();
                assert_eq!((read.items.len(), read.count), (0, count));
            }
        }

        for (key, value) in [
            ("consumer_appid", json!(730)),
            ("result", json!(2)),
            ("tags", json!([{"tag": "Application"}])),
        ] {
            let mut other = item("11", "Rain");
            other[key] = value;
            let useless = list(json!([other, null]));
            for asked in [1, 335] {
                assert_eq!(why(&useless, asked), Err("no item can be used"), "{key}");
            }
            let some = list(json!([other, item("12", "Snow")]));
            assert_eq!(why(&some, 1).unwrap().items.len(), 1);
        }
    }

    #[test]
    fn the_list_with_items_counts() {
        let (none, some) = (list(json!([])), list(json!([item("11", "Rain")])));
        for both in [json!([none, some]), json!([some, none])] {
            assert_eq!(read_list(&page(&both, 1), 1).unwrap().items.len(), 1);
        }
    }

    #[test]
    fn a_huge_number_of_pages_is_cut() {
        let mut list = list(json!([item("11", "Rain")]));
        list["total_pages"] = json!(u64::MAX);
        assert_eq!(read_list(&page(&list, 1), 1).unwrap().pages, 1000);
    }

    #[test]
    fn other_pages_are_told_from_an_empty_list() {
        let why = |html: &str| read_list(html, 1).unwrap_err().0;
        for html in [
            "",
            "<html><body>An error was encountered while processing your request</body></html>",
            "<html><form action=\"https://steamcommunity.com/login/dologin\"></form></html>",
            "document.getElementById(\"valve-ssr-data\")",
            "id=\"valve-ssr-data\"",
            "id=\"valve-ssr-data\">",
            "id=\"valve-ssr-data\">{\"a\":</script>",
        ] {
            assert_eq!(why(html), "there is no data in it", "{html}");
        }
        for data in [
            "{}",
            "[null]",
            "{\"total_count\":3}",
            "\"total_count\"",
            "\"{total_count\"",
        ] {
            let html = format!("<script id=\"valve-ssr-data\">{data}</script>");
            assert_eq!(why(&html), "there is no list in it", "{html}");
        }
        let mut refused = list(json!([]));
        refused["eresult"] = json!(15);
        assert_eq!(why(&page(&refused, 1)), "the list is an error");
        let renamed = list(json!([{"id": "11", "title": "Rain"}]));
        assert_eq!(why(&page(&renamed, 1)), "no item has a number");
        for nonsense in ["x", "id=\"valve-ssr-data\">", "\"\\", "[", "ü"] {
            let html = nonsense.repeat((9 << 20) / nonsense.len());
            assert_eq!(why(&html), "it is too long");
        }
    }

    /// Numbers that only look random, the same each time.
    struct Dice(u64);

    impl Dice {
        fn below(&mut self, limit: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % limit.max(1) as u64) as usize
        }
    }

    #[test]
    fn nothing_that_is_cut_or_changed_ends_the_app() {
        let good = page(&list(json!([item("11", "Rä\"in"), item("12", "Snow")])), 2);
        let answer = json!({"response": {"publishedfiledetails": [item("11", "Rain")]}});
        let manifest = "\"AppWorkshop\" { \"WorkshopItemsInstalled\" { \"11\" { } } }";
        let read_all = |text: &str| {
            let _ = read_list(text, 1);
            let _ = read_item(text);
            installed(text);
            let _ = query(text).ask();
        };
        for whole in [&*good, &*answer.to_string(), manifest] {
            for (end, _) in whole.char_indices() {
                read_all(&whole[..end]);
            }
            let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
            for _ in 0..3000 {
                let mut bytes = whole.as_bytes().to_vec();
                for _ in 0..=dice.below(4) {
                    let place = dice.below(bytes.len());
                    match dice.below(3) {
                        0 => bytes[place] = dice.below(256) as u8,
                        1 => drop(bytes.remove(place)),
                        _ => bytes.insert(place, b"\"\\{}[](),u0"[dice.below(11)]),
                    }
                }
                read_all(&String::from_utf8_lossy(&bytes));
            }
        }
        // Deeper than any stack.
        read_all(&"[".repeat(1 << 20));
        let data = "<script id=\"valve-ssr-data\">";
        read_all(&format!("{data}{}", "[".repeat(1 << 20)));
        let within = "[".repeat(1 << 20) + "total_count";
        read_all(&format!("{data}{}", json!(within)));
        read_all(&"{".repeat(1 << 20));
    }

    #[test]
    fn nonsense_doesnt_take_long() {
        let start = std::time::Instant::now();
        for part in [
            "id=\"valve-ssr-data\">",
            "id=\"valve-ssr-data\">[",
            "id=\"valve-ssr-data\">\"total_count",
            "[\"total_count\",[]],",
            "\"[\\\"total_count\\\",[]]\",",
        ] {
            let begins = "<script id=\"valve-ssr-data\">[";
            let parts = (MAX_ANSWER - begins.len() - 5) / part.len();
            let html = format!("{begins}{}null]", part.repeat(parts));
            assert!(read_list(&html, 1).is_err());
        }
        assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
    }

    // ---------- one item ----------

    #[test]
    fn reads_one_item() {
        let answer =
            |items: Value| json!({"response": {"result": 1, "publishedfiledetails": items}});
        let mut rain = item("11", "Rain");
        let app = rain.as_object_mut().unwrap().remove("consumer_appid");
        rain["consumer_app_id"] = app.unwrap();
        rain["tags"] = json!([{"tag": "Scene"}, {"tag": "Mature"}]);
        let read = read_item(&answer(json!([rain])).to_string()).unwrap();
        assert_eq!((read.pages, read.count, read.items.len()), (1, 1, 1));
        let found = &read.items[0];
        assert_eq!(
            (found.title.as_str(), found.kind),
            ("Rain", Some(Kind::Scene))
        );
        assert!(!found.everyone);

        let mut other = rain.clone();
        other["consumer_app_id"] = json!(730);
        let mut program = rain.clone();
        program["tags"] = json!([{"tag": "Application"}]);
        for nothing in [
            json!([other]),
            json!([program]),
            json!([{"publishedfileid": "11", "result": 9}]),
        ] {
            let read = read_item(&answer(nothing).to_string()).unwrap();
            assert_eq!((read.count, read.items.len()), (0, 0));
        }
        let why = |text: &str| read_item(text).unwrap_err().0;
        assert_eq!(why("<html>Forbidden</html>"), "it isn't JSON");
        assert_eq!(why("{\"response\": {}}"), "there is no item in it");
        assert_eq!(why("[]"), "there is no item in it");
        assert_eq!(
            why(&answer(json!([])).to_string()),
            "there is no item in it"
        );
        // Failed, denied, too slow, too many questions, and what can't be.
        for result in [
            json!(2),
            json!(15),
            json!(16),
            json!(84),
            json!("no"),
            json!(null),
        ] {
            rain["result"] = result;
            let failed = answer(json!([rain])).to_string();
            assert_eq!(why(&failed), "the item is an error", "{failed}");
        }
        assert_eq!(why(&"1".repeat(9 << 20)), "it is too long");
    }

    // ---------- what Steam has downloaded ----------

    /// A Steam folder that goes away with the test.
    struct Steam(TestDir);

    impl Steam {
        const WORKSHOP: &str = "steamapps/workshop";

        fn new() -> Steam {
            Steam(TestDir::new())
        }

        fn put(&self, path: &str, text: &str) {
            let path = self.0 .0.dir.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn item(&self, id: &str) {
            let folder = format!("{}/content/431960/{id}", Self::WORKSHOP);
            self.put(&format!("{folder}/project.json"), "{}");
        }

        /// As Steam writes it.
        fn manifest(&self, installed: &[&str], known: &[&str]) {
            let items = |ids: &[&str]| {
                let one =
                    |id: &&str| format!("\t\t\"{id}\"\n\t\t{{\n\t\t\t\"size\"\t\t\"5\"\n\t\t}}\n");
                ids.iter().map(one).collect::<String>()
            };
            let text = format!(
                "\"AppWorkshop\"\n{{\n\t\"appid\"\t\t\"431960\"\n\t\"NeedsDownload\"\t\t\"0\"\n\
                 \t\"WorkshopItemsInstalled\"\n\t{{\n{}\t}}\n\
                 \t\"WorkshopItemDetails\"\n\t{{\n{}\t}}\n}}\n",
                items(installed),
                items(known)
            );
            self.put(&format!("{}/appworkshop_431960.acf", Self::WORKSHOP), &text);
        }

        fn has(&self, id: &str) -> bool {
            let folder = self.0 .0.dir.clone();
            let found = downloaded(&["nowhere".into(), folder.clone()], id);
            let expected = folder.join(Self::WORKSHOP).join("content/431960").join(id);
            assert!(found.as_ref().is_none_or(|found| *found == expected));
            found.is_some()
        }
    }

    #[test]
    fn an_item_is_there_once_steam_has_finished_it() {
        let steam = Steam::new();
        assert!(!steam.has("11"));
        steam.manifest(&[], &["11"]);
        assert!(!steam.has("11"), "only subscribed to");
        steam.item("11");
        assert!(!steam.has("11"), "not finished");
        let part = "steamapps/workshop/downloads/431960/11/deep/er/video.mp4";
        steam.put(part, "x");
        assert!(!steam.has("11"), "half there");
        steam.manifest(&["11"], &["11"]);
        assert!(!steam.has("11"), "a part is left");
        fs::remove_file(steam.0 .0.dir.join(part)).unwrap();
        assert!(steam.has("11"), "only empty folders are left");
        assert!(!steam.has("1") && !steam.has("111") && !steam.has("5"));
        steam.manifest(&["11", "12"], &["11", "12"]);
        assert!(!steam.has("12"), "it has no folder");
    }

    #[test]
    fn an_item_is_found_in_every_library() {
        let (steam, other) = (Steam::new(), Steam::new());
        other.item("11");
        other.manifest(&["11"], &["11"]);
        assert!(!steam.has("11"));
        let path = other.0 .0.dir.to_str().unwrap().replace('\\', r"\\");
        let list = format!("\"libraryfolders\" {{ \"1\" {{ \"path\" \"{path}\" }} }}");
        steam.put("steamapps/libraryfolders.vdf", &list);
        let found = downloaded(std::slice::from_ref(&steam.0 .0.dir), "11").unwrap();
        assert!(found.starts_with(&other.0 .0.dir));
    }

    #[test]
    fn each_library_is_read_once_for_many_items() {
        let steam = Steam::new();
        steam.item("11");
        steam.item("12");
        steam.manifest(&["11", "12"], &[]);
        let content = steam.0 .0.dir.join(Steam::WORKSHOP).join("content/431960");
        let mut finished = Finished::default();
        assert!(finished.has(&content.join("11")));
        steam.manifest(&[], &[]);
        assert!(finished.has(&content.join("12")));
        assert!(!is_complete(&content.join("12")));
    }

    #[test]
    fn only_a_number_leads_to_a_folder() {
        let steam = Steam::new();
        steam.item("11");
        steam.manifest(&["11", "..", "../431960/11", ""], &[]);
        for bad in ["..", "../431960/11", "", ".", "11 ", "11/"] {
            assert!(!steam.has(bad), "{bad}");
        }
        assert!(!is_complete(Path::new("")) && !is_complete(Path::new("/")));
    }
}
