//! What wallpapers there are: Steam Workshop items for Wallpaper Engine, the
//! user's own projects in it, and files the user added.
//!
//! All of it was made by strangers. Nothing found on disk makes a scan fail,
//! and what can't be played says why.

use super::workshop::{resolutions, tag_of, Finished, Tags, GENRES, ONLY, RATINGS};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

/// Wallpaper Engine's folder of items in a Steam library.
const WORKSHOP: [&str; 4] = ["steamapps", "workshop", "content", "431960"];

/// No more than this of a text file is read.
const PROJECT_LIMIT: u64 = 4 << 20;
/// A larger preview isn't shown.
const PREVIEW_LIMIT: u64 = 16 << 20;
pub(super) const MAX_TITLE: usize = 200;
/// More tags of one item aren't looked at.
const MAX_TAGS: usize = 100;
/// So much of a video is looked at.
const VIDEO_START: u64 = 64 << 10;

const GONE: &str = "This one is gone, or its drive is.";
const INCOMPLETE: &str = "A part of this one is missing.";
const DOWNLOADING: &str = "A part of this one is missing. Steam may still be downloading it.";
const UNREADABLE: &str = "This one is damaged: its project.json can't be read.";
const UNOPENED: &str = "The file of this one can't be read.";
const OUTSIDE: &str = "This one is damaged: its file isn't in its own folder.";
pub(super) const UNSUPPORTED: &str = "RGB Studio can't play this kind of wallpaper.";
const PROGRAM: &str = "This one is a program. RGB Studio doesn't run those.";
const NO_VIDEO: &str =
    "This one isn't a video, but a playlist or an archive. RGB Studio doesn't play those.";
const NO_ENGINE: &str = "Needs Wallpaper Engine installed through Steam";
const BASE_MISSING: &str = "The wallpaper this preset is based on isn't installed.";
const BASE_IS_PRESET: &str = "This preset is based on another preset, which can't be played.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Scene,
    Video,
    Web,
    Live2d,
    Image,
    Application,
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Wallpaper {
    /// The folder of a Workshop item, or the file.
    pub path: PathBuf,
    pub title: String,
    /// Of a preset: that of what it is based on.
    pub kind: Kind,
    pub preview: Option<PathBuf>,
    pub workshop: bool,
    /// Of a Workshop item: whether Steam has finished it, as far as a scan has
    /// seen. It is listed and played without that too.
    pub finished: bool,
    /// Those that Steam has too, in its spelling.
    pub tags: Tags,
    /// One of `RATINGS`. Of a preset: the stricter one of its own and its base's.
    pub rating: Option<&'static str>,
    /// Whether it has settings of its own.
    pub customizable: Option<bool>,
    /// Since when it is on this PC and when its maker has changed it, in seconds
    /// since 1970, and its size in bytes. Only a scan looks for these.
    pub added: Option<u64>,
    pub updated: Option<u64>,
    pub size: Option<u64>,
    /// Why it can't be played, for the user.
    pub trouble: Option<String>,
    /// The number of the Workshop item that it is based on, if that one isn't here.
    pub needs: Option<String>,
    /// What the player is given. None if there is trouble. A video's or
    /// picture's file; else the item's folder, of a preset that of its base.
    pub play: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct Library {
    /// Wallpaper Engine's `assets` folder. Scenes need it.
    pub engine: Option<PathBuf>,
    pub items: Vec<Wallpaper>,
}

impl Library {
    /// The item with this path, or its copy that was kept. Goes by the paths
    /// only: whoever asks may name any place.
    pub fn find(&self, path: &Path) -> Option<&Wallpaper> {
        let mut items = self.items.iter();
        let exact = items.clone().find(|item| item.path == path);
        exact.or_else(|| items.find(|item| same_item(&item.path, path)))
    }
}

/// Whether both paths stand for one wallpaper: equal, or the same Workshop item
/// in two Steam libraries. Doesn't look at the disk.
pub fn same_item(a: &Path, b: &Path) -> bool {
    a == b || (in_workshop(a) && in_workshop(b) && a.file_name() == b.file_name())
}

/// `steam`: where Steam may be, the likeliest first. `own`: added by the user.
/// `videos`: those of the last scan, so that it doesn't have to read them again.
pub fn scan(steam: &[PathBuf], own: &[PathBuf], videos: &mut Videos) -> Library {
    let libraries = libraries(steam);
    let engine = engine_in(&libraries);

    let mut folders: Vec<PathBuf> = libraries.iter().map(|l| workshop_of(l)).collect();
    if let Some(program) = engine.as_deref().and_then(Path::parent) {
        folders.push(program.join("projects").join("myprojects"));
    }
    let mut paths: Vec<PathBuf> = folders.iter().flat_map(|f| folders_in(f)).collect();
    paths.extend_from_slice(own);

    let mut seen = HashSet::new();
    paths.retain(|path| seen.insert(identity(path)));
    let last = std::mem::take(&mut videos.0);
    let video = &mut |path| videos.look_at(path, &last);
    let mut finished = Finished::default();
    let looked_at = paths.iter().map(|path| {
        let mut item = look(path, engine.as_deref(), video);
        item.finished = item.workshop && finished.has(path);
        look_at_age(&mut item, &mut finished);
        item
    });
    let mut items = without_copies(looked_at);
    items.sort_by_cached_key(|item| (item.title.to_lowercase(), item.path.clone()));
    Library { engine, items }
}

/// Wallpaper Engine's `assets` folder, if it is installed. `steam` as in `scan`.
pub fn engine(steam: &[PathBuf]) -> Option<PathBuf> {
    engine_in(&libraries(steam))
}

fn engine_in(libraries: &[PathBuf]) -> Option<PathBuf> {
    libraries
        .iter()
        .map(|library| tidy(&library.join("steamapps/common/wallpaper_engine/assets")))
        .find(|assets| assets.is_dir())
}

/// Since when it is here, how old it is and how large. Steam says that of its own
/// items; the times of their files are only those of the download.
fn look_at_age(item: &mut Wallpaper, finished: &mut Finished) {
    let seconds = |time: std::io::Result<SystemTime>| {
        let since = time.ok()?.duration_since(SystemTime::UNIX_EPOCH).ok()?;
        Some(since.as_secs()).filter(|&seconds| seconds > 0)
    };
    let Ok(here) = fs::metadata(&item.path) else {
        return;
    };
    item.added = seconds(here.created());
    if item.workshop {
        let details = finished.details(&item.path).unwrap_or_default();
        (item.updated, item.size) = (details.updated, details.size);
    } else if here.is_dir() {
        let project = fs::metadata(item.path.join("project.json"));
        item.updated = project.ok().and_then(|file| seconds(file.modified()));
    } else {
        (item.updated, item.size) = (seconds(here.modified()), Some(here.len()));
    }
}

/// Moving an item to another library may leave a part of it behind, or all of
/// it. Only one of the two is kept: the first that can be played and that Steam
/// has finished, or else the first that can be played, or else the first.
fn without_copies(all: impl Iterator<Item = Wallpaper>) -> Vec<Wallpaper> {
    let worth = |item: &Wallpaper| {
        let plays = item.trouble.is_none();
        (plays, plays && item.finished)
    };
    let mut kept: Vec<Wallpaper> = Vec::new();
    let mut places: HashMap<OsString, usize> = HashMap::new();
    for item in all {
        let id = item.path.file_name().filter(|_| item.workshop);
        if let Some(id) = id {
            if let Some(&place) = places.get(id) {
                if worth(&item) > worth(&kept[place]) {
                    kept[place] = item;
                }
                continue;
            }
            places.insert(id.to_os_string(), kept.len());
        }
        kept.push(item);
    }
    kept
}

/// What the player is given, or why it can't play this one.
type Play = Result<PathBuf, &'static str>;

/// One of them again, right before it starts.
pub fn look_at(path: &Path, engine: Option<&Path>) -> Wallpaper {
    look(path, engine, &mut video)
}

/// `video` looks into a video's file.
fn look(path: &Path, engine: Option<&Path>, video: &mut dyn FnMut(PathBuf) -> Play) -> Wallpaper {
    let mut found = Wallpaper {
        path: path.to_path_buf(),
        title: String::new(),
        kind: Kind::Unknown,
        preview: None,
        workshop: in_workshop(path),
        finished: false,
        tags: vec![],
        rating: None,
        customizable: None,
        added: None,
        updated: None,
        size: None,
        trouble: None,
        needs: None,
        play: None,
    };
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let play = if path.is_dir() {
        found.title = name.into_owned();
        look_at_folder(&mut found, engine, video)
    } else {
        found.kind = kind_of_file(&name);
        found.title = title_of_file(&name).to_string();
        look_at_file(&mut found, video)
    };
    match play {
        Ok(play) => found.play = Some(play),
        Err(trouble) => found.trouble = Some(trouble.to_string()),
    }
    found
}

fn look_at_file(found: &mut Wallpaper, video: &mut dyn FnMut(PathBuf) -> Play) -> Play {
    let file = fs::metadata(&found.path).map_err(|_| GONE)?;
    found.customizable = Some(false);
    if is_picture(&found.path) && file.len() <= PREVIEW_LIMIT {
        found.preview = Some(found.path.clone());
    }
    match found.kind {
        Kind::Application => Err(PROGRAM),
        Kind::Unknown => Err(UNSUPPORTED),
        Kind::Video => video(found.path.clone()),
        _ => Ok(found.path.clone()),
    }
}

fn look_at_folder(
    found: &mut Wallpaper,
    engine: Option<&Path>,
    video: &mut dyn FnMut(PathBuf) -> Play,
) -> Play {
    let project = read_project(&found.path);
    if let Ok(project) = &project {
        let title = text(project, "title");
        if !title.is_empty() {
            found.title = title.chars().take(MAX_TITLE).collect();
        }
        found.tags = tags(project);
        found.rating = rating(project);
        found.preview = file_in(&found.path, &text(project, "preview"))
            .ok()
            .filter(|p| is_picture(p) && fs::metadata(p).is_ok_and(|m| m.len() <= PREVIEW_LIMIT));
    }

    let mut folder = found.path.clone();
    let (kind, play) = match &project {
        Ok(project) if is_preset(project) => {
            match base_of(&found.path, &text(project, "dependency"), engine) {
                None => {
                    let id = text(project, "dependency");
                    // Only as Steam writes it.
                    let number = id.parse::<u64>().ok().filter(|&number| number > 0);
                    found.needs = number.map(|n| n.to_string()).filter(|n| *n == id);
                    (Kind::Unknown, Err(BASE_MISSING))
                }
                Some(base) => {
                    folder = base;
                    let base = read_project(&folder);
                    if let Ok(base) = &base {
                        found.rating = stricter(found.rating, rating(base));
                    }
                    match base {
                        // One level only, so that no chain leads in a circle.
                        Ok(project) if is_preset(&project) => (Kind::Unknown, Err(BASE_IS_PRESET)),
                        Ok(project) => {
                            let judged = judge(&folder, &project, engine, video);
                            found.customizable = Some(has_settings(&project, judged.0));
                            judged
                        }
                        Err(trouble) => (Kind::Unknown, Err(trouble)),
                    }
                }
            }
        }
        Ok(project) => {
            let judged = judge(&folder, project, engine, video);
            found.customizable = Some(has_settings(project, judged.0));
            judged
        }
        Err(trouble) => (Kind::Unknown, Err(*trouble)),
    };
    found.kind = kind;
    play.map_err(|trouble| match trouble {
        INCOMPLETE if in_workshop(&folder) => DOWNLOADING,
        _ => trouble,
    })
}

fn rating(project: &Map<String, Value>) -> Option<&'static str> {
    tag_of(RATINGS, &text(project, "contentrating"))
}

/// `RATINGS` begins with what is for everyone. One that isn't known doesn't count.
fn stricter(a: Option<&'static str>, b: Option<&'static str>) -> Option<&'static str> {
    [a, b]
        .into_iter()
        .max_by_key(|rating| RATINGS.iter().position(|r| Some(*r) == *rating))?
}

/// What it is tagged with, as far as one can filter by that.
fn tags(project: &Map<String, Value>) -> Tags {
    let all = project.get("tags").and_then(Value::as_array);
    let all = all.into_iter().flatten().take(MAX_TAGS);
    let mut found = vec![];
    for tag in all.filter_map(Value::as_str) {
        let known = ONLY.into_iter().chain(GENRES).chain(resolutions());
        found.extend(tag_of(known, tag).filter(|tag| !found.contains(tag)));
    }
    found
}

/// Whether there is anything the user can set. The color that every item has for
/// Windows doesn't count, nor do texts and headings.
fn has_settings(project: &Map<String, Value>, kind: Kind) -> bool {
    let all = properties(project, kind).into_iter().flatten();
    let mut all = all.filter(|(name, _)| *name != "schemecolor");
    all.any(|(_, setting)| {
        let setting = setting.as_object();
        setting.is_some_and(|s| !matches!(&*text(s, "type").to_lowercase(), "text" | "group"))
    })
}

/// The settings that a project has. Some scenes have them at its top; the player
/// takes them from there if there are no others, but not for a page.
pub(super) fn properties(project: &Map<String, Value>, kind: Kind) -> Option<&Map<String, Value>> {
    let general = project.get("general").and_then(|g| g.get("properties"));
    let top = project.get("properties").filter(|_| kind == Kind::Scene);
    let mut places = [general, top].into_iter().flatten();
    places.find_map(|place| place.as_object().filter(|all| !all.is_empty()))
}

/// What the item in `folder` is, and what of it to play. Not for presets.
fn judge(
    folder: &Path,
    project: &Map<String, Value>,
    engine: Option<&Path>,
    video: &mut dyn FnMut(PathBuf) -> Play,
) -> (Kind, Play) {
    let kind = kind_of_item(project);
    let file = text(project, "file");
    let play = match kind {
        Kind::Application => Err(PROGRAM),
        Kind::Unknown => Err(UNSUPPORTED),
        Kind::Scene => match scene_in(folder, &file) {
            Ok(_) if !engine.is_some_and(Path::is_dir) => Err(NO_ENGINE),
            scene => scene.map(|_| folder.to_path_buf()),
        },
        _ if !file.is_empty() && !can_be(kind, &file) => Err(UNSUPPORTED),
        Kind::Web | Kind::Live2d => file_in(folder, &file).map(|_| folder.to_path_buf()),
        Kind::Video => file_in(folder, &file).and_then(video),
        Kind::Image => file_in(folder, &file),
    };
    (kind, play)
}

/// A project.json's own word for what it is, or else what its file is. With a
/// program as its file it is one, whatever it says.
fn kind_of_item(project: &Map<String, Value>) -> Kind {
    let by_file = kind_of_items_file(&text(project, "file"));
    if by_file == Kind::Application {
        return by_file;
    }
    match text(project, "type").to_lowercase().as_str() {
        "scene" => Kind::Scene,
        "video" => Kind::Video,
        "web" => Kind::Web,
        "live2d" => Kind::Live2d,
        "application" => Kind::Application,
        "" => by_file,
        _ => Kind::Unknown,
    }
}

/// Whether the file fits what the item says it is. The player takes any file,
/// and for a stream.json as a video it would run a downloader.
fn can_be(kind: Kind, file: &str) -> bool {
    match kind {
        Kind::Video => matches!(kind_of_items_file(file), Kind::Video | Kind::Image),
        // The name of a model is up to its maker.
        Kind::Live2d => extension(Path::new(file)) == "json",
        _ => kind_of_items_file(file) == kind,
    }
}

/// Items have a few more kinds of files than the user can add.
fn kind_of_items_file(name: &str) -> Kind {
    match extension(Path::new(name)).as_str() {
        "m4v" | "wmv" | "ogv" => Kind::Video,
        "json" | "pkg" if kind_of_file(name) == Kind::Unknown => Kind::Scene,
        _ => kind_of_file(name),
    }
}

fn kind_of_file(name: &str) -> Kind {
    if name.to_ascii_lowercase().ends_with(".model3.json") {
        return Kind::Live2d;
    }
    match extension(Path::new(name)).as_str() {
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "gif" => Kind::Video,
        "png" | "jpg" | "jpeg" | "webp" | "bmp" => Kind::Image,
        "html" | "htm" => Kind::Web,
        "exe" => Kind::Application,
        _ => Kind::Unknown,
    }
}

/// Whether the page can show it as a preview.
pub(super) fn is_picture(path: &Path) -> bool {
    kind_of_file(&path.to_string_lossy()) == Kind::Image || is_gif(path)
}

/// A moving picture. It counts as a video, but a browser shows it.
pub(super) fn is_gif(path: &Path) -> bool {
    extension(path) == "gif"
}

fn title_of_file(name: &str) -> &str {
    let ending = match kind_of_file(name) {
        Kind::Live2d => ".model3.json".len(),
        _ => match Path::new(name).extension() {
            Some(extension) => extension.len() + 1,
            None => 0,
        },
    };
    &name[..name.len() - ending]
}

/// In lower case, empty if there is none.
fn extension(path: &Path) -> String {
    let extension = path.extension().unwrap_or_default();
    extension.to_string_lossy().to_ascii_lowercase()
}

/// A preset is another item with settings of its own.
fn is_preset(project: &Map<String, Value>) -> bool {
    let settings = project.get("preset").and_then(Value::as_object);
    match text(project, "type").to_lowercase().as_str() {
        "preset" => true,
        "" => !text(project, "dependency").is_empty() || settings.is_some_and(|s| !s.is_empty()),
        _ => false,
    }
}

/// The settings that a preset has for what it is based on, by their names.
pub(super) fn preset_of(folder: &Path) -> Map<String, Value> {
    let project = read_project(folder).unwrap_or_default();
    let preset = project.get("preset").and_then(Value::as_object);
    preset.cloned().unwrap_or_default()
}

/// The folder of the item `id`: next to the preset, or in the Workshop folder
/// of a library that the engine's one knows.
fn base_of(preset: &Path, id: &str, engine: Option<&Path>) -> Option<PathBuf> {
    // Workshop ids are numbers. Anything else could lead anywhere.
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let beside = preset.parent().map(|folder| folder.join(id));
    // <library>/steamapps/common/wallpaper_engine/assets
    let library = engine.and_then(|assets| assets.ancestors().nth(4));
    let elsewhere = library
        .into_iter()
        .flat_map(|library| libraries(&[library.to_path_buf()]))
        .map(|library| workshop_of(&library).join(id));
    // An empty folder may be left of an item that is in another library now.
    let mut empty = None;
    for base in beside.into_iter().chain(elsewhere) {
        if base.join("project.json").is_file() {
            return Some(base);
        }
        if empty.is_none() && base.is_dir() {
            empty = Some(base);
        }
    }
    empty
}

/// A scene's file is often only in a package, of the same name or scene.pkg.
fn scene_in(folder: &Path, file: &str) -> Play {
    let packed = Path::new(file).with_extension("pkg");
    match file_in(folder, file) {
        Err(INCOMPLETE) => {
            file_in(folder, &packed.to_string_lossy()).or_else(|_| file_in(folder, "scene.pkg"))
        }
        other => other,
    }
}

/// The file `name` in `folder`, if it is there and has any content. It never
/// leads out of the folder, neither by its name nor through a link.
fn file_in(folder: &Path, name: &str) -> Play {
    let mut path = folder.to_path_buf();
    for part in Path::new(name).components() {
        match part {
            Component::CurDir => {}
            Component::Normal(part) => {
                // Windows drops dots and spaces at the end, so ".. " may be
                // "..", and has more than files behind a colon.
                let name = part.to_string_lossy();
                if name.ends_with(['.', ' ']) || name.contains(':') {
                    return Err(OUTSIDE);
                }
                path.push(part);
                // On Windows that's true for junctions too.
                if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
                    return Err(OUTSIDE);
                }
            }
            _ => return Err(OUTSIDE),
        }
    }
    if fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() > 0) {
        Ok(path)
    } else {
        Err(INCOMPLETE)
    }
}

/// What was in the videos of a scan, by their files.
#[derive(Default)]
pub struct Videos(HashMap<PathBuf, SeenVideo>);

#[derive(Clone)]
struct SeenVideo {
    size: u64,
    changed: SystemTime,
    play: Play,
}

impl Videos {
    /// Like `video`, but only reads what is new since `last`. This is for a list:
    /// before it plays, it is looked at anew.
    fn look_at(&mut self, path: PathBuf, last: &HashMap<PathBuf, SeenVideo>) -> Play {
        let file = fs::metadata(&path).map_err(|_| UNOPENED)?;
        if is_elsewhere(&file) {
            return Ok(path);
        }
        let (size, changed) = (file.len(), file.modified());
        let seen = self.0.get(&path).or_else(|| last.get(&path)).cloned();
        let same =
            |seen: &SeenVideo| seen.size == size && changed.as_ref().ok() == Some(&seen.changed);
        let play = match seen.filter(same) {
            Some(seen) => seen.play,
            None => video(path.clone()),
        };
        if let (Ok(changed), Ok(_) | Err(NO_VIDEO)) = (changed, &play) {
            let play = play.clone();
            self.0.insert(
                path,
                SeenVideo {
                    size,
                    changed,
                    play,
                },
            );
        }
        play
    }
}

/// Whether Windows would have to fetch the file first, such as one that is only
/// in OneDrive.
#[cfg(windows)]
fn is_elsewhere(file: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    file.file_attributes() & (OFFLINE | RECALL_ON_DATA_ACCESS) != 0
}
#[cfg(not(windows))]
fn is_elsewhere(_: &fs::Metadata) -> bool {
    false
}

/// The file, unless it only has a video's name. The player goes by what is in it,
/// and a playlist isn't a video.
fn video(path: PathBuf) -> Play {
    let mut start = Vec::new();
    let file = File::open(&path).map_err(|_| UNOPENED)?;
    let read = file.take(VIDEO_START).read_to_end(&mut start);
    read.map_err(|_| UNOPENED)?;
    if is_playlist(&start) {
        return Err(NO_VIDEO);
    }
    Ok(path)
}

/// Whether a file that starts like this is a playlist or an archive, and not a
/// video.
fn is_playlist(start: &[u8]) -> bool {
    const ARCHIVES: [&[u8]; 6] = [
        b"PK",
        b"Rar!",
        b"7z\xbc\xaf",
        b"\x1f\x8b",
        b"\xfd7zXZ",
        b"BZh",
    ];
    const UTF_16: [&[u8]; 2] = [b"\xff\xfe", b"\xfe\xff"]; // no video is a text
    const FIRST: [&str; 8] = [
        "#extm3u",
        "[playlist]",
        "[reference]",
        "[internetshortcut]",
        "# mpv edl",
        "mpv edl",
        "ffconcat",
        "<asx",
    ];
    /// Cue sheets begin with any of these.
    const CUE: [&str; 14] = [
        "file",
        "track",
        "index",
        "title",
        "catalog",
        "cdtextfile",
        "flags",
        "isrc",
        "performer",
        "postgap",
        "pregap",
        "rem",
        "songwriter",
        "message",
    ];
    let begins = |with: &[&[u8]]| with.iter().any(|with| start.starts_with(with));
    if begins(&ARCHIVES) || begins(&UTF_16) {
        return true;
    }
    // Up to the first zero, which a video has soon.
    let text = start.split(|&byte| byte == 0).next().unwrap_or_default();
    let text = String::from_utf8_lossy(text).to_ascii_lowercase();
    let text = text.trim_start_matches('\u{feff}').trim_start();
    let word = text.split(char::is_whitespace).next().unwrap_or_default();
    let network = |line: &[u8]| line.trim_ascii_start().starts_with(b"c=IN IP");
    FIRST.iter().any(|first| text.starts_with(first))
        || CUE.contains(&word)
        || ["<mpd", "<compositionplaylist"]
            .iter()
            .any(|tag| text.contains(tag))
        || start.first() != Some(&0) && start.split(|&byte| byte == b'\n').any(network)
}

pub(super) fn read_project(folder: &Path) -> Result<Map<String, Value>, &'static str> {
    let file = file_in(folder, "project.json")?;
    let text = read_text(&file).ok_or(UNREADABLE)?;
    match serde_json::from_str(&plain_json(&text)) {
        Ok(Value::Object(project)) => Ok(project),
        _ => Err(UNREADABLE),
    }
}

/// None if it can't be read or is too large. Bad UTF-8 is replaced.
pub(super) fn read_text(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    let file = File::open(path).ok()?;
    file.take(PROJECT_LIMIT + 1).read_to_end(&mut bytes).ok()?;
    let fits = bytes.len() as u64 <= PROJECT_LIMIT;
    fits.then(|| String::from_utf8_lossy(&bytes).into_owned())
}

/// A text or number of a project.json. Empty if there is none.
pub(super) fn text(project: &Map<String, Value>, key: &str) -> String {
    match project.get(key) {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// Wallpaper Engine allows comments and a comma after the last entry, and so
/// do people's files. This takes them out.
fn plain_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('"', _) => {
                out.push(c);
                while let Some(c) = chars.next() {
                    out.push(c);
                    match c {
                        '"' => break,
                        '\\' => out.extend(chars.next()),
                        _ => {}
                    }
                }
            }
            ('/', Some('/')) => {
                chars.by_ref().find(|&c| c == '\n');
                out.push('\n');
            }
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                chars.by_ref().find(|&c| {
                    let end = last == '*' && c == '/';
                    last = c;
                    end
                });
                out.push(' ');
            }
            ('}' | ']', _) => {
                let kept = out.trim_end();
                if let Some(kept) = kept.strip_suffix(',') {
                    out.truncate(kept.len());
                }
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// Every Steam library: the folders themselves, and those that Steam lists in
/// them.
pub(super) fn libraries(steam: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    for root in steam {
        let listed = ["steamapps", "config"].iter().flat_map(|folder| {
            let list = root.join(folder).join("libraryfolders.vdf");
            read_text(&list).map_or(Vec::new(), |text| library_paths(&text))
        });
        let listed = listed.map(PathBuf::from).filter(|path| path.is_absolute());
        for library in std::iter::once(root.clone()).chain(listed) {
            let library = tidy(&library);
            if seen.insert(identity(&library)) {
                found.push(library);
            }
        }
    }
    found
}

/// The value of every "path" in a libraryfolders.vdf, which is made of
/// `"key" "value"` and `"key" { ... }`.
fn library_paths(text: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let mut key: Option<String> = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '{' | '}' => key = None,
            '"' => {
                let Some(word) = quoted(&mut chars) else {
                    break;
                };
                match key.take() {
                    None => key = Some(word),
                    Some(key) if key.eq_ignore_ascii_case("path") => paths.push(word),
                    Some(_) => {}
                }
            }
            _ => {}
        }
    }
    paths
}

/// The rest of a quoted word. None if it doesn't end.
pub(super) fn quoted(chars: &mut std::str::Chars) -> Option<String> {
    let mut word = String::new();
    loop {
        match chars.next()? {
            '"' => return Some(word),
            '\\' => match chars.next()? {
                c @ ('"' | '\\') => word.push(c),
                c => word.extend(['\\', c]),
            },
            c => word.push(c),
        }
    }
}

pub(super) fn workshop_of(library: &Path) -> PathBuf {
    let mut path = library.to_path_buf();
    path.extend(WORKSHOP);
    path
}

fn in_workshop(path: &Path) -> bool {
    let mut parts = path.components().rev().skip(1);
    WORKSHOP.iter().rev().all(|name| {
        let part = parts.next();
        part.is_some_and(|part| part.as_os_str().eq_ignore_ascii_case(name))
    })
}

fn folders_in(folder: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let paths = entries.map(|entry| entry.path());
    paths.filter(|path| path.is_dir()).collect()
}

/// The same path with the system's own slashes: Steam's registry entry has
/// others.
fn tidy(path: &Path) -> PathBuf {
    path.components().collect()
}

/// Equal for two paths to the same file or folder.
fn identity(path: &Path) -> OsString {
    let path = fs::canonicalize(path).unwrap_or_else(|_| tidy(path));
    if cfg!(windows) {
        path.into_os_string().to_ascii_lowercase()
    } else {
        path.into_os_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::test_dir::TestDir;
    use std::time::Duration;

    fn scan(steam: &[PathBuf], own: &[PathBuf]) -> Library {
        super::scan(steam, own, &mut Videos::default())
    }

    const VIDEO: &str = r#"{"title": "Rain", "type": "video", "file": "rain.mp4"}"#;
    const SCENE: &str = r#"{"title": "Forest", "type": "scene", "file": "scene.json"}"#;
    const PROGRAM_ITEM: &str =
        r#"{"title": "Game", "type": "application", "file": "bin/game.exe"}"#;

    /// Folders as Steam makes them, in one that goes away with the test.
    struct Disk(TestDir);

    impl Disk {
        fn new() -> Disk {
            Disk(TestDir::new())
        }

        fn at(&self, path: &str) -> PathBuf {
            self.0 .0.dir.join(path.split('/').collect::<PathBuf>())
        }

        fn put(&self, path: &str, text: &str) -> PathBuf {
            let path = self.at(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        }

        /// A Workshop item with these files next to its project.json.
        fn item(&self, library: &str, id: &str, project: &str, files: &[&str]) -> PathBuf {
            let folder = format!("{library}/steamapps/workshop/content/431960/{id}");
            for file in files {
                self.put(&format!("{folder}/{file}"), "x");
            }
            self.put(&format!("{folder}/project.json"), project);
            self.at(&folder)
        }

        fn engine(&self, library: &str) -> PathBuf {
            let assets = format!("{library}/steamapps/common/wallpaper_engine/assets");
            fs::create_dir_all(self.at(&assets)).unwrap();
            self.at(&assets)
        }

        /// Lists the libraries the way Steam does.
        fn list(&self, vdf: &str, libraries: &[&str]) {
            let mut text = String::from("\"libraryfolders\"\n{\n");
            for (n, library) in libraries.iter().enumerate() {
                let path = self.at(library).to_str().unwrap().replace('\\', r"\\");
                text += &format!("\t\"{n}\"\n\t{{\n\t\t\"path\"\t\t\"{path}\"\n");
                text += "\t\t\"label\"\t\t\"\"\n\t\t\"apps\"\n\t\t{\n\t\t\t\"431960\"\t\t\"1\"\n\t\t}\n\t}\n";
            }
            self.put(vdf, &(text + "}\n"));
        }

        /// The items that Steam says it has installed in this library.
        fn installed(&self, library: &str, ids: &[&str]) {
            let ids = ids
                .iter()
                .map(|id| format!("\"{id}\" {{ \"size\" \"5\" }}"));
            let ids: String = ids.collect();
            let text = format!("\"AppWorkshop\" {{ \"WorkshopItemsInstalled\" {{ {ids} }} }}");
            let file = format!("{library}/steamapps/workshop/appworkshop_431960.acf");
            self.put(&file, &text);
        }

        fn scan(&self, steam: &[&str]) -> Library {
            let steam: Vec<PathBuf> = steam.iter().map(|s| self.at(s)).collect();
            scan(&steam, &[])
        }
    }

    fn titles(library: &Library) -> Vec<&str> {
        library.items.iter().map(|i| i.title.as_str()).collect()
    }

    fn trouble(wallpaper: &Wallpaper) -> &str {
        assert_ne!(wallpaper.play.is_some(), wallpaper.trouble.is_some());
        wallpaper.trouble.as_deref().unwrap_or("none")
    }

    #[test]
    fn finds_items_in_every_steam_library() {
        let d = Disk::new();
        d.list("Steam/steamapps/libraryfolders.vdf", &["Steam", "Two"]);
        d.list(
            "Steam/config/libraryfolders.vdf",
            &["Steam", "Two", "Three"],
        );
        for (library, id) in [("Steam", "1"), ("Two", "2"), ("Three", "3"), ("Other", "4")] {
            let project =
                format!(r#"{{"title": "In {library}", "type": "video", "file": "a.mp4"}}"#);
            d.item(library, id, &project, &["a.mp4"]);
        }
        d.engine("Two");
        let mine = "Two/steamapps/common/wallpaper_engine/projects/myprojects/mine";
        d.put(&format!("{mine}/project.json"), VIDEO);
        d.put(&format!("{mine}/rain.mp4"), "x");

        let found = d.scan(&["nowhere", "Steam", "Other", "Steam"]);
        assert_eq!(
            titles(&found),
            ["In Other", "In Steam", "In Three", "In Two", "Rain"]
        );
        for item in &found.items {
            assert_eq!(item.trouble, None);
            assert_eq!(item.workshop, item.title != "Rain", "{}", item.title);
        }
        assert_eq!(found.items[4].path, d.at(mine));
    }

    #[test]
    fn a_scan_tells_what_steam_has_finished() {
        let d = Disk::new();
        let all = ["Steam", "Two", "Three", "Four"];
        d.list("Steam/steamapps/libraryfolders.vdf", &all);
        let item = |library: &str, id: &str, title: &str| {
            let project = format!(r#"{{"title": "{title}", "type": "web", "file": "a.html"}}"#);
            d.item(library, id, &project, &["a.html"]);
        };
        let downloads = |id: &str| format!("Steam/steamapps/workshop/downloads/431960/{id}");
        item("Steam", "1", "Finished");
        item("Steam", "2", "Half there");
        d.put(&(downloads("2") + "/js/main.js"), "x");
        item("Steam", "3", "Being updated");
        d.put(&(downloads("3") + "/a.html"), "x");
        item("Steam", "4", "Finished with an empty folder left");
        fs::create_dir_all(d.at(&(downloads("4") + "/js"))).unwrap();
        item("Steam", "5", "Not listed");
        item("Steam", "6", "Only listed in the other library");
        item("Two", "7", "Finished in the other library");
        item("Two", "8", "Only listed in the first library");
        item("Three", "9", "No list");
        item("Four", "10", "List cut off before it");
        d.installed("Steam", &["1", "3", "4", "8"]);
        d.installed("Two", &["6", "7"]);
        let cut = "\"AppWorkshop\" { \"WorkshopItemsInstalled\" { \"1";
        d.put("Four/steamapps/workshop/appworkshop_431960.acf", cut);
        d.engine("Steam");
        let mine = "Steam/steamapps/common/wallpaper_engine/projects/myprojects/1";
        d.put(&format!("{mine}/project.json"), VIDEO);
        d.put(&format!("{mine}/rain.mp4"), "x");

        let found = scan(&[d.at("Steam")], &[d.put("Own.mp4", "x")]);
        // Whatever Steam says, all of them are there and can be played.
        assert_eq!(found.items.len(), 12);
        assert!(found.items.iter().all(|item| trouble(item) == "none"));
        let finished = found.items.iter().filter(|item| item.finished);
        assert_eq!(
            finished.map(|item| item.title.as_str()).collect::<Vec<_>>(),
            [
                "Finished",
                "Finished in the other library",
                "Finished with an empty folder left"
            ]
        );
    }

    #[test]
    fn engine_and_items_on_different_drives() {
        let d = Disk::new();
        d.list(
            "C/Steam/steamapps/libraryfolders.vdf",
            &["C/Steam", "D/Games"],
        );
        let assets = d.engine("C/Steam");
        let path = d.item("D/Games", "7", SCENE, &["scene.pkg"]);
        let found = d.scan(&["C/Steam"]);
        assert_eq!(found.engine.as_deref(), Some(&*assets));
        assert_eq!(engine(&[d.at("C/Steam")]), found.engine);
        assert_eq!(engine(&[d.at("D/Games")]), None);
        let mut items = found.items.clone();
        items[0].added = None;
        assert_eq!(
            items,
            [Wallpaper {
                path: path.clone(),
                title: "Forest".into(),
                kind: Kind::Scene,
                preview: None,
                workshop: true,
                finished: false,
                tags: vec![],
                rating: None,
                customizable: Some(false),
                added: None,
                updated: None,
                size: None,
                trouble: None,
                needs: None,
                play: Some(path.clone()),
            }]
        );
        assert_eq!(look_at(&path, Some(&assets)), items[0]);

        // The other way round.
        let d = Disk::new();
        d.list("C/Steam/config/libraryfolders.vdf", &["C/Steam", "D/Games"]);
        let assets = d.engine("D/Games");
        d.item("C/Steam", "7", SCENE, &["scene.pkg"]);
        let found = d.scan(&["C/Steam"]);
        assert_eq!(found.engine, Some(assets));
        assert_eq!(found.items[0].trouble, None);
    }

    #[test]
    fn reads_escaped_and_non_ascii_library_paths() {
        let text = r#"
            "libraryfolders"
            {
                "0" { "path" "D:\\Spiele\\Steam" "label" "path" "contentid" "12" }
                "1" { "PATH" "E:\\Müll & \"Übung\"\\スチーム" "apps" { "431960" "1" } }
                "2" { "path" "F:\\cut off"#;
        assert_eq!(
            library_paths(text),
            [r"D:\Spiele\Steam", "E:\\Müll & \"Übung\"\\スチーム"]
        );

        let d = Disk::new();
        let library = "Größere Platte/スチーム (2)";
        d.list("Steam/steamapps/libraryfolders.vdf", &[library]);
        let path = d.item(library, "8", VIDEO, &["rain.mp4"]);
        let found = d.scan(&["Steam"]);
        assert_eq!(found.items.len(), 1);
        assert_eq!(found.items[0].path, path);
        assert_eq!(found.items[0].trouble, None);
    }

    #[test]
    fn a_library_file_can_not_point_into_our_own_folder() {
        let d = Disk::new();
        let vdf = r#""libraryfolders" { "0" { "path" "" } "1" { "path" "src" } }"#;
        d.put("Steam/config/libraryfolders.vdf", vdf);
        assert_eq!(libraries(&[d.at("Steam")]), [d.at("Steam")]);
    }

    #[test]
    fn project_json_with_comments_and_trailing_commas() {
        let d = Disk::new();
        let project = "\u{feff}{
            // a line, \"title\": \"wrong\"
            \"title\": \"http://x /* no */, } \\\"q\\\" // no\", /* two
            lines **/ \"type\": \"Video\", // \"
            \"file\": \"a.mp4\",
            \"tags\": [\"x\", ],
            \"general\": { \"properties\": {}, /* last */ },
        }";
        let path = d.item("Steam", "1", project, &["a.mp4"]);
        let item = look_at(&path, None);
        assert_eq!(item.title, "http://x /* no */, } \"q\" // no");
        assert_eq!((item.kind, trouble(&item)), (Kind::Video, "none"));
    }

    #[test]
    fn kind_comes_from_the_file_if_the_type_is_missing() {
        let d = Disk::new();
        for (file, kind) in [
            ("a.json", Kind::Scene),
            ("a.pkg", Kind::Scene),
            ("a.MP4", Kind::Video),
            ("a.gif", Kind::Video),
            ("a.png", Kind::Image),
            ("a.html", Kind::Web),
            ("a.model3.json", Kind::Live2d),
            ("a.exe", Kind::Application),
            ("a.txt", Kind::Unknown),
            ("a", Kind::Unknown),
        ] {
            for project in [
                format!(r#"{{"file": "{file}"}}"#),
                format!(r#"{{"file": "{file}", "type": null}}"#),
                format!(r#"{{"file": "{file}", "type": " "}}"#),
            ] {
                let path = d.item("Steam", file, &project, &[file]);
                assert_eq!(look_at(&path, None).kind, kind, "{project}");
            }
        }
        // A type that is there counts, also one that nobody knows.
        for (name, kind) in [
            ("WEB", Kind::Web),
            ("live2d", Kind::Live2d),
            ("hologram", Kind::Unknown),
        ] {
            let project = format!(r#"{{"file": "a.mp4", "type": "{name}"}}"#);
            let path = d.item("Steam", "1", &project, &["a.mp4"]);
            assert_eq!(look_at(&path, None).kind, kind);
        }
        let path = d.item("Steam", "1", r#"{"type": "hologram"}"#, &[]);
        assert_eq!(trouble(&look_at(&path, None)), UNSUPPORTED);
    }

    #[test]
    fn a_preset_is_what_it_is_based_on() {
        let d = Disk::new();
        let engine = d.engine("Steam");
        d.item("Steam", "100", SCENE, &["scene.pkg"]);
        d.item("Steam", "101", VIDEO, &["rain.mp4"]);
        let preset = |id: &str, project: &str| {
            let path = d.item("Steam", id, project, &["p.jpg"]);
            look_at(&path, Some(&engine))
        };

        let item = preset(
            "200",
            r#"{"title": "Red", "preset": {"a": 1}, "dependency": "100", "preview": "p.jpg"}"#,
        );
        assert_eq!((item.kind, trouble(&item)), (Kind::Scene, "none"));
        assert_eq!(item.title, "Red");
        assert_eq!(
            item.path,
            d.at("Steam/steamapps/workshop/content/431960/200")
        );
        assert_eq!(item.preview, Some(item.path.join("p.jpg")));

        let item = preset("201", r#"{"type": "Preset", "dependency": 101}"#);
        assert_eq!((item.kind, trouble(&item)), (Kind::Video, "none"));

        // What the base lacks, its preset lacks too.
        let path = d.at("Steam/steamapps/workshop/content/431960/200");
        assert_eq!(trouble(&look_at(&path, None)), NO_ENGINE);

        // One level only, so a chain or a circle ends.
        let item = preset("202", r#"{"type": "preset", "dependency": "200"}"#);
        assert_eq!((item.kind, trouble(&item)), (Kind::Unknown, BASE_IS_PRESET));
        let item = preset("203", r#"{"type": "preset", "dependency": "203"}"#);
        assert_eq!((item.kind, trouble(&item)), (Kind::Unknown, BASE_IS_PRESET));

        for project in [
            r#"{"type": "preset", "dependency": "999"}"#,
            r#"{"type": "preset", "dependency": "../431960/100"}"#,
            r#"{"type": "preset", "dependency": ".."}"#,
            r#"{"type": "preset", "dependency": ""}"#,
            r#"{"type": "preset"}"#,
            r#"{"preset": {"a": 1}}"#,
        ] {
            let item = preset("204", project);
            assert_eq!(
                (item.kind, trouble(&item)),
                (Kind::Unknown, BASE_MISSING),
                "{project}"
            );
        }
    }

    #[test]
    fn a_preset_without_its_base_says_which_one_it_needs() {
        let d = Disk::new();
        // `dependency` as it is in the file.
        let needs = |dependency: &str| {
            let project = format!(r#"{{"type": "preset", "dependency": {dependency}}}"#);
            let item = look_at(&d.item("Steam", "1", &project, &[]), None);
            (trouble(&item).to_string(), item.needs)
        };
        for (dependency, id) in [
            (r#""7""#, "7"),
            ("7", "7"),
            (r#""18446744073709551615""#, "18446744073709551615"),
        ] {
            let missing = (BASE_MISSING.to_string(), Some(id.to_string()));
            assert_eq!(needs(dependency), missing, "{dependency}");
        }
        // What isn't an item's number is no help.
        let odd = r#""" "0" "07" "+7" "7x" "../7" "18446744073709551616" -7 7.5 null [7]"#;
        for dependency in odd.split(' ') {
            let missing = (BASE_MISSING.to_string(), None);
            assert_eq!(needs(dependency), missing, "{dependency}");
        }
        // One that is here isn't needed, whatever is wrong with it.
        for (project, files, why) in [
            ("{oops", &[][..], UNREADABLE),
            (VIDEO, &[], DOWNLOADING),
            (VIDEO, &["rain.mp4"], "none"),
        ] {
            d.item("Steam", "7", project, files);
            assert_eq!(needs("7"), (why.into(), None));
        }
    }

    #[test]
    fn a_preset_of_the_users_own_finds_its_base_in_the_workshop() {
        let d = Disk::new();
        d.list("Steam/steamapps/libraryfolders.vdf", &["Steam", "Two"]);
        d.engine("Steam");
        d.item("Two", "100", VIDEO, &["rain.mp4"]);
        d.put(
            "Steam/steamapps/common/wallpaper_engine/projects/myprojects/p/project.json",
            r#"{"title": "A preset", "dependency": "100"}"#,
        );
        let found = d.scan(&["Steam"]);
        assert_eq!(titles(&found), ["A preset", "Rain"]);
        assert_eq!(found.items[0].kind, Kind::Video);
        assert_eq!(found.items[0].trouble, None);
    }

    #[test]
    fn a_scene_without_the_engine_says_so() {
        let d = Disk::new();
        let path = d.item("Steam", "1", SCENE, &["scene.pkg"]);
        d.item("Steam", "2", VIDEO, &["rain.mp4"]);
        let text = "Needs Wallpaper Engine installed through Steam";
        let found = d.scan(&["Steam"]);
        assert_eq!(found.engine, None);
        assert_eq!(found.items[0].kind, Kind::Scene);
        assert_eq!(trouble(&found.items[0]), text);
        assert_eq!(trouble(&found.items[1]), "none");
        // Uninstalled since the last scan.
        assert_eq!(trouble(&look_at(&path, Some(&d.at("gone/assets")))), text);
    }

    #[test]
    fn programs_can_not_be_played() {
        let d = Disk::new();
        let text = "This one is a program. RGB Studio doesn't run those.";
        let check = |id: &str, project: &str, files: &[&str]| {
            let item = look_at(&d.item("Steam", id, project, files), None);
            assert_eq!(
                (item.kind, trouble(&item)),
                (Kind::Application, text),
                "{project} {files:?}"
            );
        };
        check("1", PROGRAM_ITEM, &["bin/game.exe"]);
        // The player tells the type without looking at case or spaces.
        check("2", r#"{"type": " APPLICATION ", "file": "a"}"#, &["a"]);
        check("3", r#"{"file": " a.EXE "}"#, &["a.EXE"]);
        // Not even while it is downloaded.
        check("4", r#"{"type": "application"}"#, &[]);
        // Through a preset.
        check("5", r#"{"type": "preset", "dependency": "1"}"#, &[]);
        check("6", r#"{"preset": {"a": 1}, "dependency": 3}"#, &[]);

        let file = d.put("game.exe", "x");
        let item = look_at(&file, None);
        assert_eq!((item.kind, trouble(&item)), (Kind::Application, text));
    }

    #[test]
    fn a_program_beside_a_wallpaper_does_no_harm() {
        let d = Disk::new();
        let path = d.item("Steam", "1", VIDEO, &["rain.mp4", "setup.exe"]);
        let item = look_at(&path, None);
        assert_eq!((item.kind, trouble(&item)), (Kind::Video, "none"));
        assert_eq!(item.play, Some(path.join("rain.mp4")));
    }

    #[test]
    fn the_player_gets_a_file_or_the_folder() {
        let d = Disk::new();
        let engine = d.engine("Steam");
        let item = |id: &str, project: &str, files: &[&str]| {
            let path = d.item("Steam", id, project, files);
            let item = look_at(&path, Some(&engine));
            assert_eq!((item.trouble, &item.path), (None, &path), "{project}");
            (path, item.play.unwrap())
        };
        // A video's folder may also have a stream.json, which the player would
        // take instead.
        let project = r#"{"type": "video", "file": "sub/a.mp4"}"#;
        let (video, play) = item("1", project, &["sub/a.mp4", "stream.json"]);
        assert_eq!(play, video.join("sub").join("a.mp4"));
        let (path, play) = item("2", r#"{"file": "a.png"}"#, &["a.png"]);
        assert_eq!(play, path.join("a.png"));
        let (scene, play) = item("3", SCENE, &["scene.pkg"]);
        assert_eq!(play, scene);
        let project = r#"{"type": "web", "file": "a.html"}"#;
        let (web, play) = item("4", project, &["a.html"]);
        assert_eq!(play, web);
        let project = r#"{"type": "live2d", "file": "a.model3.json"}"#;
        let (path, play) = item("5", project, &["a.model3.json"]);
        assert_eq!(play, path);

        // A preset gives what its base would.
        let (_, play) = item("6", r#"{"dependency": "3"}"#, &["scene.pkg"]);
        assert_eq!(play, scene);
        let (_, play) = item("7", r#"{"dependency": "4"}"#, &["a.html"]);
        assert_eq!(play, web);
        let (_, play) = item("8", r#"{"dependency": "1"}"#, &["sub/a.mp4"]);
        assert_eq!(play, video.join("sub").join("a.mp4"));
    }

    #[test]
    fn a_stated_type_takes_only_files_of_its_kind() {
        let d = Disk::new();
        let check = |kind: &str, file: &str, expected: (Kind, &str)| {
            let project = format!(r#"{{"type": "{kind}", "file": "{file}"}}"#);
            d.item("Steam", "1", &project, &[file]);
            let preset = d.item("Steam", "2", r#"{"dependency": "1"}"#, &[]);
            for path in [preset.with_file_name("1"), preset] {
                let item = look_at(&path, None);
                assert_eq!((item.kind, trouble(&item)), expected, "{project} {path:?}");
            }
        };
        for kind in ["video", "web", "live2d", "scene"] {
            check(kind, "setup.exe", (Kind::Application, PROGRAM));
            check(kind, "bin/Setup.EXE", (Kind::Application, PROGRAM));
        }
        for file in "mp4 mkv webm mov avi gif m4v WMV ogv png jpg jpeg webp bmp".split(' ') {
            check("video", &format!("a.{file}"), (Kind::Video, "none"));
        }
        // For a stream.json the player would run a downloader.
        for file in [
            "Stream.json",
            "run.bat",
            "list.m3u8",
            "a.html",
            "a.scr",
            "mp4",
        ] {
            check("video", file, (Kind::Video, UNSUPPORTED));
        }
        for file in ["a.html", "a.HTM"] {
            check("web", file, (Kind::Web, "none"));
        }
        for file in ["a.mp4", "a.js", "run.bat", "html"] {
            check("web", file, (Kind::Web, UNSUPPORTED));
        }
        for file in ["a.model3.json", "model.JSON"] {
            check("live2d", file, (Kind::Live2d, "none"));
        }
        for file in ["a.moc3", "a.mp4", "run.bat", "json"] {
            check("live2d", file, (Kind::Live2d, UNSUPPORTED));
        }
    }

    #[test]
    fn the_same_item_in_two_libraries_appears_once() {
        let d = Disk::new();
        let good = |library: &str, id: &str, title: &str| {
            let project = format!(r#"{{"title": "{title}", "type": "video", "file": "a.mp4"}}"#);
            d.item(library, id, &project, &["a.mp4"])
        };
        // A leftover first, a leftover second, two good ones, two leftovers.
        let half = r#"{"title": "half", "type": "video", "file": "a.mp4"}"#;
        d.item("One", "1", half, &[]);
        let first = good("Two", "1", "a");
        let second = good("One", "2", "b");
        d.item("Two", "2", half, &[]);
        let third = good("One", "3", "c");
        good("Two", "3", "not this");
        let fourth = d.item("One", "4", &half.replace("half", "d"), &[]);
        d.item("Two", "4", half, &[]);
        // Not an item of the Workshop, though it has the number of one.
        d.engine("One");
        let mine = d.at("One/steamapps/common/wallpaper_engine/projects/myprojects/1");
        fs::create_dir_all(&mine).unwrap();
        let other = d.put("own/2/project.json", VIDEO);
        let other = other.parent().unwrap().to_path_buf();
        // These are items, one of them of a library that isn't known.
        let own = [
            other.clone(),
            d.at("Two/steamapps/workshop/content/431960/2"),
            d.at("Three/steamapps/workshop/content/431960/3"),
        ];

        let found = scan(&[d.at("One"), d.at("Two")], &own);
        let paths: Vec<_> = found.items.iter().map(|i| i.path.clone()).collect();
        assert_eq!(paths, [mine, first, second, third, fourth, other]);
        // The good copy may also be the user's.
        let own = [good("Three", "4", "d")];
        let found = scan(&[d.at("One"), d.at("Two")], &own);
        assert_eq!(found.items.last().unwrap().path, own[0]);
        assert_eq!(found.items.last().unwrap().trouble, None);
    }

    #[test]
    fn of_two_copies_the_finished_one_is_kept() {
        let d = Disk::new();
        let good = |library: &str, id: &str| {
            let project = r#"{"title": "a", "type": "video", "file": "a.mp4"}"#;
            d.item(library, id, project, &["a.mp4"])
        };
        // Steam says nothing about what was left behind when it moved an item.
        good("One", "1");
        let first = good("Two", "1");
        let second = good("One", "2");
        good("Two", "2");
        // Both are finished, and neither is.
        let third = good("One", "3");
        good("Two", "3");
        let fourth = good("One", "4");
        good("Two", "4");
        // Finished, but it can't be played.
        let fifth = good("One", "5");
        d.item("Two", "5", r#"{"type": "video", "file": "b.mp4"}"#, &[]);
        d.installed("One", &["2", "3"]);
        d.installed("Two", &["1", "3", "5"]);

        let found = scan(&[d.at("One"), d.at("Two")], &[]);
        let by_id = |id: &str| {
            let mut all = found.items.iter();
            let item = all.find(|item| item.path.ends_with(id)).unwrap();
            assert_eq!(item.play, Some(item.path.join("a.mp4")));
            (item.path.clone(), item.finished)
        };
        assert_eq!(found.items.len(), 5);
        assert_eq!(by_id("1"), (first, true));
        assert_eq!(by_id("2"), (second, true));
        assert_eq!(by_id("3"), (third, true));
        assert_eq!(by_id("4"), (fourth, false));
        assert_eq!(by_id("5"), (fifth, false));
    }

    #[test]
    fn an_item_is_found_by_the_path_of_any_copy() {
        let d = Disk::new();
        d.list("Steam/steamapps/libraryfolders.vdf", &["Two"]);
        let good = d.item("Two", "7", VIDEO, &["rain.mp4"]);
        let left = d.item("Steam", "7", VIDEO, &[]);
        let own = d.put("mine/7", "x");
        let library = scan(&[d.at("Steam")], std::slice::from_ref(&own));
        let find = |path: &Path| library.find(path).map(|item| item.path.clone());
        assert_eq!(find(&good), Some(good.clone()));
        assert_eq!(find(&left), Some(good.clone()));
        let gone = Path::new("/x/steamapps/workshop/content/431960/7");
        assert_eq!(find(gone), Some(good.clone()));
        assert_eq!(find(&own), Some(own.clone()));
        // A file of an item, its folder's neighbors, and what isn't there at all.
        let project = good.join("project.json");
        for other in [&project, &d.at("Two"), &d.at("mine"), &d.at("other/7")] {
            assert_eq!(find(other), None, "{other:?}");
        }
        assert!(same_item(&good, &left) && !same_item(&own, &left));
    }

    #[test]
    fn a_leftover_folder_does_not_hide_the_base() {
        let d = Disk::new();
        d.list("One/steamapps/libraryfolders.vdf", &["One", "Two", "Three"]);
        let engine = d.engine("One");
        let id = "steamapps/workshop/content/431960/1";
        fs::create_dir_all(d.at(&format!("One/{id}"))).unwrap();
        fs::create_dir_all(d.at(&format!("Two/{id}"))).unwrap();
        let preset = d.item("One", "2", r#"{"dependency": "1"}"#, &[]);
        assert_eq!(trouble(&look_at(&preset, Some(&engine))), DOWNLOADING);
        let base = d.item("Three", "1", VIDEO, &["rain.mp4"]);
        let item = look_at(&preset, Some(&engine));
        assert_eq!(item.play, Some(base.join("rain.mp4")));
    }

    #[test]
    fn a_preview_is_a_picture() {
        let d = Disk::new();
        for (file, shown) in [
            ("a.png", true),
            ("a.JPG", true),
            ("a.jpeg", true),
            ("a.gif", true),
            ("a.webp", true),
            ("a.bmp", true),
            ("a.svg", false),
            ("a.html", false),
            ("a.exe", false),
            ("a.mp4", false),
            ("png", false),
        ] {
            let project = format!(r#"{{"file": "v.mp4", "preview": "{file}"}}"#);
            let path = d.item("Steam", "1", &project, &["v.mp4", file]);
            let preview = look_at(&path, None).preview;
            assert_eq!(preview, shown.then(|| path.join(file)), "{file}");
        }
    }

    #[test]
    fn file_and_preview_stay_in_the_folder() {
        let d = Disk::new();
        let outside = d.put("Steam/steamapps/workshop/content/431960/secret.mp4", "x");
        let absolute = outside.to_str().unwrap().replace('\\', r"\\");
        for way in ["../secret.mp4", "sub/../../secret.mp4", &absolute] {
            let project = format!(r#"{{"type": "video", "file": "{way}", "preview": "{way}"}}"#);
            let item = look_at(&d.item("Steam", "1", &project, &["sub/x"]), None);
            assert_eq!(trouble(&item), OUTSIDE, "{way}");
            assert_eq!(item.preview, None, "{way}");
        }
        for way in [".. /secret.mp4", "a.mp4::$DATA", "a.mp4.", "C:a.mp4"] {
            assert_eq!(file_in(&d.at("Steam"), way), Err(OUTSIDE), "{way}");
        }
        // A scene.pkg doesn't make up for it.
        let project = r#"{"type": "scene", "file": "../secret.mp4"}"#;
        let item = look_at(&d.item("Steam", "2", project, &["scene.pkg"]), None);
        assert_eq!(trouble(&item), OUTSIDE);

        let project = r#"{"type": "video", "file": "./sub/a.mp4", "preview": "sub/a.gif"}"#;
        let item = look_at(
            &d.item("Steam", "3", project, &["sub/a.mp4", "sub/a.gif"]),
            None,
        );
        assert_eq!(trouble(&item), "none");
        assert_eq!(item.preview, Some(item.path.join("sub").join("a.gif")));
    }

    #[cfg(unix)]
    #[test]
    fn links_do_not_lead_out_of_the_folder() {
        use std::os::unix::fs::symlink;
        let d = Disk::new();
        d.put("private/a.mp4", "x");
        let project = r#"{"type": "video", "file": "link/a.mp4", "preview": "a.mp4"}"#;
        let path = d.item("Steam", "1", project, &[]);
        symlink(d.at("private"), path.join("link")).unwrap();
        symlink(d.at("private/a.mp4"), path.join("a.mp4")).unwrap();
        let item = look_at(&path, None);
        assert_eq!(trouble(&item), OUTSIDE);
        assert_eq!(item.preview, None);

        // The folder itself may be one: items get moved to another drive.
        let moved = d.at("Steam/steamapps/workshop/content/431960/2");
        d.put("moved/project.json", VIDEO);
        d.put("moved/rain.mp4", "x");
        symlink(d.at("moved"), &moved).unwrap();
        // Links in a circle, and one that leads nowhere.
        symlink(&moved, d.at("moved/again")).unwrap();
        symlink("5", d.at("Steam/steamapps/workshop/content/431960/5")).unwrap();
        let found = d.scan(&["Steam"]);
        assert_eq!(titles(&found), ["1", "Rain"]);
        assert_eq!(found.items[1].trouble, None);
    }

    #[test]
    fn half_downloaded_items_say_so() {
        let d = Disk::new();
        let engine = d.engine("Steam");
        let check = |path: &Path| {
            let item = look_at(path, Some(&engine));
            assert_eq!(trouble(&item), DOWNLOADING, "{path:?}");
        };
        check(&d.item("Steam", "1", VIDEO, &[]));
        check(&d.item("Steam", "2", SCENE, &["preview.jpg"]));
        check(&d.item("Steam", "3", r#"{"type": "web"}"#, &[]));
        check(&d.item("Steam", "4", "", &["rain.mp4"]));
        let empty = d.item("Steam", "5", VIDEO, &[]);
        fs::write(empty.join("rain.mp4"), "").unwrap();
        check(&empty);
        let bare = d.at("Steam/steamapps/workshop/content/431960/6");
        fs::create_dir(&bare).unwrap();
        check(&bare);
        assert_eq!(d.scan(&["Steam"]).items.len(), 6);
        assert_eq!(look_at(&bare, None).title, "6");
        // Steam has no part in the user's own folders.
        let own = d.put("own/project.json", VIDEO);
        let item = look_at(own.parent().unwrap(), None);
        assert_eq!(trouble(&item), INCOMPLETE);
        // For a preset it is about the base's folder.
        d.put("own/project.json", r#"{"dependency": "1"}"#);
        check(own.parent().unwrap());
        check(&d.item(
            "Steam",
            "7",
            r#"{"type": "preset", "dependency": "1"}"#,
            &[],
        ));
    }

    #[test]
    fn an_item_says_what_it_is_tagged_with() {
        let d = Disk::new();
        let look = |project: &str| look_at(&d.item("Steam", "1", project, &["rain.mp4"]), None);
        let tagged = look(
            r#"{"type": "video", "file": "rain.mp4", "contentrating": "Questionable",
                "tags": ["Pixel Art", "SCI-FI", "sci-fi", "<b>mine</b>", " ", 7, null]}"#,
        );
        assert_eq!(tagged.tags, ["Pixel art", "Sci-Fi"]);
        assert_eq!(tagged.rating, Some("Questionable"));
        assert_eq!(
            look(r#"{"contentrating": "mature"}"#).rating,
            Some("Mature")
        );
        for odd in [
            VIDEO,
            r#"{"contentrating": "Nice", "tags": "Anime"}"#,
            r#"{"contentrating": ["Mature"], "tags": {"Anime": true}}"#,
            r#"{"contentrating": null, "tags": null}"#,
            "{oops",
        ] {
            let item = look(odd);
            assert_eq!((item.tags.len(), item.rating), (0, None), "{odd}");
        }
        // A preset speaks for itself.
        d.item("Steam", "2", r#"{"type": "web", "tags": ["Anime"]}"#, &[]);
        let preset = look(r#"{"dependency": "2", "tags": ["Music"]}"#);
        assert_eq!(preset.tags, ["Music"]);
        let file = look_at(&d.put("Rain.mp4", "x"), None);
        assert_eq!((file.tags.len(), file.rating), (0, None));
    }

    #[test]
    fn a_preset_has_the_stricter_rating_of_its_own_and_its_bases() {
        let d = Disk::new();
        let rated = |own: &str, base: &str| {
            let base = format!(r#"{{"type": "web", "contentrating": "{base}"}}"#);
            d.item("Steam", "2", &base, &[]);
            let own = format!(r#"{{"dependency": "2", "contentrating": "{own}"}}"#);
            look_at(&d.item("Steam", "1", &own, &[]), None).rating
        };
        for (own, base, stricter) in [
            ("Everyone", "Mature", Some("Mature")),
            ("Mature", "Everyone", Some("Mature")),
            ("Questionable", "Everyone", Some("Questionable")),
            ("Questionable", "Mature", Some("Mature")),
            ("Everyone", "Everyone", Some("Everyone")),
            // One of them that says nothing changes nothing.
            ("", "Questionable", Some("Questionable")),
            ("Everyone", "", Some("Everyone")),
            ("", "", None),
        ] {
            assert_eq!(rated(own, base), stricter, "{own} on {base}");
        }
        // Without its base there is only its own.
        let alone = r#"{"dependency": "3", "contentrating": "Everyone"}"#;
        let alone = look_at(&d.item("Steam", "1", alone, &[]), None);
        assert_eq!(alone.rating, Some("Everyone"));
    }

    #[test]
    fn an_item_with_settings_of_its_own_is_customizable() {
        let d = Disk::new();
        let look = |project: &str| look_at(&d.item("Steam", "1", project, &[]), None).customizable;
        let with = |settings: &str| {
            let general = format!(r#"{{"general": {{"properties": {settings}}}}}"#);
            look(&general)
        };
        let color = r#""schemecolor": {"type": "color", "value": "1 1 1"}"#;
        for yes in [
            r#"{"speed": {"type": "slider", "value": 1}}"#,
            r#"{"speed": {"value": 1}}"#,
            &format!(r#"{{{color}, "rain": {{"type": "bool", "value": true}}}}"#),
        ] {
            assert_eq!(with(yes), Some(true), "{yes}");
        }
        // Every item gets a color for Windows from its maker. Texts can't be set.
        for no in [
            "{}",
            "null",
            "[1]",
            r#"{"speed": 1}"#,
            &format!("{{{color}}}"),
            r#"{"thanks": {"type": "text", "text": "Hi"}, "colors": {"type": "Group"}}"#,
        ] {
            assert_eq!(with(no), Some(false), "{no}");
        }
        assert_eq!(look(VIDEO), Some(false));
        assert_eq!(look("{oops"), None);
        // A preset has the settings of its base.
        assert_eq!(look(r#"{"dependency": "2"}"#), None);
        let base = r#"{"type": "web", "general": {"properties": {"a": {"type": "bool"}}}}"#;
        d.item("Steam", "2", base, &[]);
        assert_eq!(look(r#"{"dependency": "2"}"#), Some(true));
        d.item("Steam", "3", r#"{"dependency": "2"}"#, &[]);
        assert_eq!(look(r#"{"dependency": "3"}"#), None);
        let file = look_at(&d.put("Rain.mp4", "x"), None);
        assert_eq!(file.customizable, Some(false));
        assert_eq!(look_at(&d.at("gone.mp4"), None).customizable, None);
    }

    #[test]
    fn a_scan_tells_how_large_and_how_old_items_are() {
        let d = Disk::new();
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        let age = |path: &Path| {
            File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(old)
        };
        let known = d.item("Steam", "1", VIDEO, &["rain.mp4"]);
        d.item("Steam", "2", VIDEO, &["rain.mp4"]);
        let manifest = r#""AppWorkshop" { "WorkshopItemsInstalled" {
            "1" { "size" "1048576" "timeupdated" "1700000000" } } }"#;
        d.put("Steam/steamapps/workshop/appworkshop_431960.acf", manifest);
        // Of what Steam doesn't speak of, only the times of the files are known.
        d.engine("Steam");
        let mine = "Steam/steamapps/common/wallpaper_engine/projects/myprojects/mine";
        age(&d.put(&format!("{mine}/project.json"), VIDEO)).unwrap();
        let own = d.put("Own.mp4", "12345");
        age(&own).unwrap();
        let found = scan(&[d.at("Steam")], &[own.clone(), d.at("gone.mp4")]);
        let item = |path: &Path| found.items.iter().find(|item| item.path == path).unwrap();
        let about = |path: &Path| (item(path).updated, item(path).size);
        assert_eq!(about(&known), (Some(1_700_000_000), Some(1 << 20)));
        assert_eq!(about(&known.with_file_name("2")), (None, None));
        assert_eq!(about(&d.at(mine)), (Some(1_600_000_000), None));
        assert_eq!(about(&own), (Some(1_600_000_000), Some(5)));
        assert_eq!(about(&d.at("gone.mp4")), (None, None));

        assert_eq!(item(&d.at("gone.mp4")).added, None);
        // Not every disk tells when something was put on it. Windows' do.
        let tells = fs::metadata(&own).unwrap().created().is_ok();
        assert!(tells || !cfg!(windows));
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        let now = now.unwrap().as_secs();
        for path in [&known, &d.at(mine), &own] {
            let added = item(path).added;
            assert_eq!(added.is_some(), tells);
            assert!(
                added.is_none_or(|t| now - 60 <= t && t <= now + 1),
                "{added:?}"
            );
        }
    }

    #[test]
    fn a_scene_may_be_packed() {
        let d = Disk::new();
        let engine = d.engine("Steam");
        for (file, there) in [
            ("scene.json", "scene.pkg"),
            ("scene.json", "scene.json"),
            ("car.json", "car.pkg"),
            ("car.json", "scene.pkg"),
        ] {
            let project = format!(r#"{{"type": "scene", "file": "{file}"}}"#);
            let path = d.item("Steam", &format!("{file}-{there}"), &project, &[there]);
            assert_eq!(trouble(&look_at(&path, Some(&engine))), "none", "{there}");
        }
    }

    #[test]
    fn what_is_gone_says_so() {
        let d = Disk::new();
        let path = d.at("Steam/steamapps/workshop/content/431960/1");
        assert_eq!(
            look_at(&path, None),
            Wallpaper {
                path,
                title: "1".into(),
                kind: Kind::Unknown,
                preview: None,
                workshop: true,
                finished: false,
                tags: vec![],
                rating: None,
                customizable: None,
                added: None,
                updated: None,
                size: None,
                trouble: Some(GONE.into()),
                needs: None,
                play: None,
            }
        );
        let own = [d.at("Night.mp4"), PathBuf::new()];
        let found = scan(&[], &own);
        assert_eq!(titles(&found), ["", "Night"]);
        assert_eq!(found.items[1].kind, Kind::Video);
        for item in &found.items {
            assert_eq!(trouble(item), GONE);
            assert!(!item.workshop);
        }
    }

    #[test]
    fn a_damaged_item_does_not_hide_the_others() {
        let d = Disk::new();
        let deep = "[".repeat(100_000);
        let long = format!("{}{VIDEO}", " ".repeat(PROJECT_LIMIT as usize));
        for (n, project) in ["{oops", "[1]", "null", "/*", &deep, &long]
            .iter()
            .enumerate()
        {
            d.item("Steam", &n.to_string(), project, &["rain.mp4"]);
        }
        let folder = d.item("Steam", "6", "", &[]).join("project.json");
        fs::remove_file(&folder).unwrap();
        fs::create_dir(&folder).unwrap();
        d.item("Steam", "7", VIDEO, &["rain.mp4"]);
        d.put("Steam/steamapps/workshop/content/431960/note.txt", "x");
        // Also with a list of libraries that is no text.
        let vdf = d.put("Steam/config/libraryfolders.vdf", "");
        fs::write(vdf, b"\"path\" \"\xff\xfe\0").unwrap();

        let found = d.scan(&["Steam"]);
        assert_eq!(titles(&found), ["0", "1", "2", "3", "4", "5", "6", "Rain"]);
        for item in &found.items[..6] {
            assert_eq!(trouble(item), UNREADABLE, "{}", item.title);
        }
        assert_eq!(trouble(&found.items[6]), DOWNLOADING);
        assert_eq!(found.items[7].trouble, None);
    }

    #[test]
    fn odd_values_do_no_harm() {
        let d = Disk::new();
        let project = r#"{"title": 5, "type": "video", "file": "a.mp4", "preview": ["x"]}"#;
        let item = look_at(&d.item("Steam", "1", project, &["a.mp4"]), None);
        assert_eq!((item.title.as_str(), trouble(&item)), ("5", "none"));
        assert_eq!(item.preview, None);

        let project = r#"{"title": " ", "type": ["video"], "file": {}, "dependency": []}"#;
        let item = look_at(&d.item("Steam", "2", project, &["a.mp4"]), None);
        assert_eq!((item.title.as_str(), trouble(&item)), ("2", UNSUPPORTED));

        let title = "ü".repeat(5000);
        let project = format!(r#"{{"title": "{title}", "type": "video", "file": "a.mp4"}}"#);
        let item = look_at(&d.item("Steam", "3", &project, &["a.mp4"]), None);
        assert_eq!(item.title.chars().count(), MAX_TITLE);
    }

    #[test]
    fn a_preview_that_is_too_large_is_left_out() {
        let d = Disk::new();
        let path = d.put("a.png", "");
        let file = File::options().write(true).open(&path).unwrap();
        file.set_len(PREVIEW_LIMIT).unwrap();
        assert_eq!(look_at(&path, None).preview, Some(path.clone()));
        file.set_len(PREVIEW_LIMIT + 1).unwrap();
        let item = look_at(&path, None);
        assert_eq!((item.preview.as_ref(), trouble(&item)), (None, "none"));

        // Also that of an item.
        let project = r#"{"file": "v.mp4", "preview": "p.gif"}"#;
        let item = d.item("Steam", "1", project, &["v.mp4", "p.gif"]);
        let preview = item.join("p.gif");
        let file = File::options().write(true).open(&preview).unwrap();
        file.set_len(PREVIEW_LIMIT).unwrap();
        assert_eq!(look_at(&item, None).preview, Some(preview));
        file.set_len(PREVIEW_LIMIT + 1).unwrap();
        let item = look_at(&item, None);
        assert_eq!((item.preview.as_ref(), trouble(&item)), (None, "none"));
    }

    #[test]
    fn own_files_by_extension() {
        let d = Disk::new();
        let check = |name: &str, kind: Kind, text: &str| {
            let path = d.put(name, "x");
            let found = scan(&[], std::slice::from_ref(&path));
            assert_eq!(found.items.len(), 1);
            let item = &found.items[0];
            assert_eq!((item.kind, trouble(item)), (kind, text), "{name}");
            assert_eq!(item.path, path);
            assert_eq!(item.play, (text == "none").then(|| path.clone()), "{name}");
            assert_eq!(item.title, "My file.v2", "{name}");
            assert!(!item.workshop);
            let picture = kind == Kind::Image || name.ends_with("gif");
            assert_eq!(item.preview, picture.then_some(path), "{name}");
        };
        for (extensions, kind, text) in [
            ("mp4 mkv webm mov avi gif MP4", Kind::Video, "none"),
            ("png jpg jpeg webp bmp JPG", Kind::Image, "none"),
            ("html htm", Kind::Web, "none"),
            ("model3.json Model3.JSON", Kind::Live2d, "none"),
            ("json txt lnk url", Kind::Unknown, UNSUPPORTED),
        ] {
            for extension in extensions.split(' ') {
                check(&format!("My file.v2.{extension}"), kind, text);
            }
        }
    }

    #[test]
    fn a_playlist_is_no_video() {
        let d = Disk::new();
        let long = format!("\u{1}\n{}\nc=IN IP4 127.0.0.1\n", "x".repeat(5000));
        let utf16 = |text: &str| -> Vec<u8> {
            let units = "\u{feff}".encode_utf16().chain(text.encode_utf16());
            units.flat_map(u16::to_le_bytes).collect()
        };
        let lists: [&[u8]; 26] = [
            b"#EXTM3U\nhttp://a/b\n",
            b"\xef\xbb\xbf#EXTM3U\r\nhttp://a/b\r\n",
            &utf16("#EXTM3U\nhttp://a/b\n"),
            b"#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXTINF:10,\na.ts\n",
            b"\n\n [PlayList] \nFile1=http://a/b\n",
            b"[Reference]\nRef1=http://a/b\n",
            b"[InternetShortcut]\nURL=http://a/b\n",
            b"# mpv EDL v0\nhttp://a/b,0,10\n",
            b"REM x\nFILE \"b.mp4\" WAVE\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n",
            b"\x0b\tfile \"b.mp4\" WAVE\n",
            b"ffconcat version 1.0\nfile b.mp4\n",
            b"<?xml version=\"1.0\"?>\n<MPD profiles=\"urn:mpeg:dash:profile:full:2011\">",
            b"v=0\r\ns=x\r\nc=IN IP4 127.0.0.1\r\nm=video 5004 RTP/AVP 96\r\n",
            b"\x01\x02\0\nv=0\nc=IN IP4 127.0.0.1\nm=video 5004 RTP/AVP 96\n",
            long.as_bytes(),
            b"PK\x03\x04\x14\0\0\0",
            b"7z\xbc\xaf\x27\x1c\0\x04",
            b"\x1f\x8b\x08\0",
            b"\xfd7zXZ\0\0",
            b"BZh91AY&SY",
            b"<CompositionPlaylist xmlns=\"x\"><ContentTitle>",
            b"Rar!\x1a\x07\x01\0",
            b"#extm3u\nhttp://a/b\n",
            b"\xef\xbb\xbf \n<ASX version=\"3.0\">",
            b"mpv EDL v0\nhttp://a/b,0,10\n",
            &utf16("anything")[..6],
        ];
        for list in lists {
            let text = String::from_utf8_lossy(list);
            let text = text.chars().take(40).collect::<String>();
            let own = d.put("own.mp4", "");
            fs::write(&own, list).unwrap();
            assert_eq!(trouble(&look_at(&own, None)), NO_VIDEO, "{text}");
            let item = d.item("Steam", "1", VIDEO, &[]);
            fs::write(item.join("rain.mp4"), list).unwrap();
            let item = look_at(&item, None);
            assert_eq!(
                (item.kind, trouble(&item)),
                (Kind::Video, NO_VIDEO),
                "{text}"
            );
        }
    }

    #[test]
    fn a_list_reads_only_new_videos() {
        let d = Disk::new();
        let own = d.put("own.mp4", "");
        let day = |n: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(n * 86_400);
        let write = |text: &str, day: SystemTime| {
            fs::write(&own, text).unwrap();
            let file = File::options().write(true).open(&own).unwrap();
            file.set_modified(day).unwrap();
        };
        let mut videos = Videos::default();
        let mut listed = || {
            let library = super::scan(&[], std::slice::from_ref(&own), &mut videos);
            trouble(&library.items[0]).to_string()
        };
        write("0000000", day(1));
        assert_eq!(listed(), "none");
        // Nothing tells the list, but it doesn't play.
        write("#EXTM3U", day(1));
        assert_eq!((listed(), listed()), ("none".into(), "none".into()));
        assert_eq!(trouble(&look_at(&own, None)), NO_VIDEO);
        write("#EXTM3U", day(2));
        assert_eq!((listed(), listed()), (NO_VIDEO.into(), NO_VIDEO.into()));
        write("00000000", day(2));
        assert_eq!(listed(), "none");
        // Those that are gone aren't kept.
        assert_eq!(videos.0.len(), 1);
        super::scan(&[], &[], &mut videos);
        assert_eq!(videos.0.len(), 0);
    }

    #[cfg(windows)]
    #[test]
    fn a_list_does_not_fetch_a_video() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = Disk::new();
        let own = d.put("own.mp4", "");
        fs::remove_file(&own).unwrap();
        let mut file = File::options();
        let file = file.write(true).create_new(true).attributes(0x1000);
        let mut file = file.open(&own).unwrap();
        std::io::Write::write_all(&mut file, b"#EXTM3U").unwrap();
        drop(file);
        assert!(is_elsewhere(&fs::metadata(&own).unwrap()));
        let library = scan(&[], std::slice::from_ref(&own));
        assert_eq!(trouble(&library.items[0]), "none"); // so it wasn't read
        assert_eq!(trouble(&look_at(&own, None)), NO_VIDEO);
    }

    #[test]
    fn a_video_is_no_playlist() {
        let d = Disk::new();
        let videos: [&[u8]; 10] = [
            b"\0\0\0\x20ftypisom\0\0\x02\0isomiso2avc1mp41",
            b"\0\0\0\x08wide\0\0\x01\0mdat\nc=IN IP4 of no matter",
            b"\x1aE\xdf\xa3\x9fB\x86\x81\x01B\xf7\x81\x01B\xf2\x81\x04B\x82\x84webm\0<MPD",
            b"RIFF\x0a\x01\x02\0AVI LIST",
            b"0&\xb2u\x8ef\xcf\x11\xa6\xd9\0\xaa\0b\xcel",
            b"OggS\0\x02\0\0",
            b"GIF89a\x10\0\x10\0",
            b"FLV\x01\x05\0\0\0\x09",
            b"G@\0\x10\0\0",
            b"",
        ];
        for video in videos {
            let own = d.put("own.mp4", "");
            fs::write(&own, video).unwrap();
            let start = String::from_utf8_lossy(video);
            assert_eq!(trouble(&look_at(&own, None)), "none", "{start}");
        }
        // The word at its start only looks like a cue sheet's.
        let own = d.put("own.mp4", "FILEX \u{1}");
        assert_eq!(trouble(&look_at(&own, None)), "none");
    }

    #[test]
    fn the_same_one_appears_once() {
        let d = Disk::new();
        d.list("Steam/steamapps/libraryfolders.vdf", &["Steam", "./Steam"]);
        let item = d.item("Steam", "1", VIDEO, &["rain.mp4"]);
        let file = d.put("a.mp4", "x");
        let mut own = vec![file.clone(), d.at("Steam").join("..").join("a.mp4")];
        own.extend([file, item, d.at("gone.mp4"), d.at("./gone.mp4")]);
        if cfg!(windows) {
            let other = |path: &PathBuf| {
                PathBuf::from(path.to_str().unwrap().to_uppercase().replace('\\', "/"))
            };
            own.extend(own.iter().map(other).collect::<Vec<_>>());
        }
        let found = scan(&[d.at("Steam"), d.at("Steam")], &own);
        assert_eq!(titles(&found), ["a", "gone", "Rain"]);
    }

    #[test]
    fn sorted_by_title_without_case() {
        let d = Disk::new();
        for (id, title) in ["beta", "Äpfel", "Alpha", "ALPHA", "äpfel 2", "Gamma"]
            .iter()
            .enumerate()
        {
            let project = format!(r#"{{"title": "{title}", "type": "video", "file": "a.mp4"}}"#);
            d.item("Steam", &id.to_string(), &project, &["a.mp4"]);
        }
        let own = [d.put("Beach.mp4", "x")];
        let found = scan(&[d.at("Steam")], &own);
        assert_eq!(
            titles(&found),
            ["Alpha", "ALPHA", "Beach", "beta", "Gamma", "Äpfel", "äpfel 2"]
        );
    }
}
