//! What can be changed of a wallpaper: the settings that its maker has given it,
//! and its picture. Only what differs from the start is saved, and only that goes
//! to the player: in a file, and for videos and pictures also as arguments.
//!
//! Makers write anything. What isn't understood is left out or shown as well as it
//! can be, and never keeps a wallpaper from playing.

use super::library::{is_gif, preset_of, read_project, text, Kind, Wallpaper};
use serde_json::{json, Map, Value};
use std::ffi::OsString;
use std::path::Path;

const MAX_SETTINGS: usize = 200;
const MAX_OPTIONS: usize = 200;
/// In characters: a label or the name of a setting, and a text.
const MAX_LABEL: usize = 200;
const MAX_TEXT: usize = 1000;
/// A longer condition, or one with more brackets in each other, isn't looked at.
const MAX_CONDITION: usize = 1000;
const MAX_DEPTH: usize = 50;

const NO_SETTINGS: &str = "These aren't settings.";

/// All there is of the picture, in the page's order.
const PICTURE: [&str; 9] = [
    "brightness",
    "contrast",
    "saturation",
    "hue",
    "gamma",
    "fit",
    "flipX",
    "flipY",
    "speed",
];
/// The ways to fit it into the screen, with the player's word for them in its file.
const FITS: [(&str, &str); 4] = [
    ("fill", "cover"),
    ("fit", "contain"),
    ("stretch", "stretch"),
    ("center", "center"),
];

/// What the user has changed of one wallpaper. A value that the wallpaper can't
/// have, or no longer, doesn't count.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Look {
    /// Of its own settings, as the page has the values.
    own: Map<String, Value>,
    picture: Map<String, Value>,
}

impl Look {
    pub(super) fn from_json(saved: &Value) -> Look {
        let part = |key: &str| saved.get(key).and_then(Value::as_object).cloned();
        Look {
            own: part("own").unwrap_or_default(),
            picture: part("picture").unwrap_or_default(),
        }
    }

    pub(super) fn to_json(&self) -> Value {
        json!({"own": self.own, "picture": self.picture})
    }

    pub(super) fn is_empty(&self) -> bool {
        self.own.is_empty() && self.picture.is_empty()
    }

    /// Back to the start: its `own` settings, or its `picture`. False if there is
    /// nothing else of that name.
    pub fn reset(&mut self, what: &str) -> bool {
        match what {
            "own" => self.own.clear(),
            "picture" => self.picture.clear(),
            _ => return false,
        }
        true
    }
}

/// What can be changed of one wallpaper.
#[derive(Debug, Clone, PartialEq)]
pub struct Adjustable {
    kind: Kind,
    /// What the player knows the wallpaper by.
    key: String,
    settings: Vec<Setting>,
    /// How many more settings there are that want a file.
    files: usize,
    /// Those of `PICTURE` that its player can do.
    can: Vec<&'static str>,
}

/// One that its maker has given it.
#[derive(Debug, Clone, PartialEq)]
struct Setting {
    key: String,
    label: String,
    what: What,
    /// As the page has it. Null for a heading.
    default: Value,
    /// It is only there if this is true.
    condition: String,
}

#[derive(Debug, Clone, PartialEq)]
enum What {
    Switch,
    Slider {
        min: f64,
        max: f64,
        step: f64,
    },
    /// The page has `#rrggbb`, the player three numbers up to 1 in a text.
    Color,
    List(Vec<Choosable>),
    Text,
    Heading,
}

/// Of a list. The page has the value as a text, the player as its maker wrote it.
#[derive(Debug, Clone, PartialEq)]
struct Choosable {
    label: String,
    value: Value,
}

/// Reads what can be changed of it. That there is nothing is no fault.
pub fn read(item: &Wallpaper) -> Adjustable {
    let play = item.play.as_deref().unwrap_or(&item.path);
    let file = play.is_file();
    let known_by = match item.kind {
        Kind::Scene => &item.path,
        // The player takes a page's folder for the whole of it.
        Kind::Web if file => play.parent().unwrap_or(play),
        Kind::Web => &item.path,
        _ => play,
    };
    let can = |field: &&str| match (item.kind, *field) {
        (Kind::Video, "speed") => !is_gif(play),
        (Kind::Video | Kind::Image | Kind::Scene, field) => field != "speed",
        (Kind::Web, field) => !matches!(field, "speed" | "fit"),
        (Kind::Live2d, field) => field == "fit",
        _ => false,
    };
    let mut found = Adjustable {
        kind: item.kind,
        key: known_as(known_by),
        settings: vec![],
        files: 0,
        can: PICTURE.into_iter().filter(can).collect(),
    };
    if !matches!(item.kind, Kind::Scene | Kind::Web) || file {
        return found;
    }
    if let Ok(project) = read_project(play) {
        let preset = (play != item.path).then(|| preset_of(&item.path));
        (found.settings, found.files) = settings(&project, &preset.unwrap_or_default());
    }
    found
}

/// The player's own way to write a path.
fn known_as(path: &Path) -> String {
    let path = path.to_string_lossy();
    let path = path.trim().trim_end_matches(['\\', '/']);
    path.replace('\\', "/").to_ascii_lowercase()
}

impl Adjustable {
    /// `{own, fileSettings, picture, can}`, with what is in `look`.
    pub fn for_page(&self, look: &Look) -> Value {
        let value = |setting: &Setting| self.value(setting, look);
        let shown = |setting: &Setting| {
            let now = |key: &str| {
                let setting = self.settings.iter().find(|s| s.key == key)?;
                setting.for_player(&value(setting))
            };
            applies(&setting.condition, &now)
        };
        let settings = self.settings.iter();
        let settings: Vec<_> = settings.map(|s| s.for_page(value(s), shown(s))).collect();
        let changed = self.picture(look);
        let picture = self.can.iter().map(|&field| {
            let value = changed.get(field).cloned();
            (field.into(), value.unwrap_or(self.start(field)))
        });
        json!({
            "own": settings,
            "fileSettings": self.files,
            "picture": picture.collect::<Map<_, _>>(),
            "can": self.can,
        })
    }

    /// Takes over what the page has changed, `{own: {key: value}, picture: {field:
    /// value}}`. An error if one of them is no good.
    pub fn change(&self, look: &mut Look, change: &Value) -> Result<(), String> {
        let change = change.as_object().ok_or(NO_SETTINGS)?;
        for (part, values) in change {
            let values = values.as_object().ok_or(NO_SETTINGS)?;
            for (key, value) in values {
                let (to, taken, start) = match part.as_str() {
                    "own" => {
                        let setting = self.settings.iter().find(|s| s.key == *key);
                        let taken = setting.and_then(|s| s.take(value));
                        let start = setting.map(|s| s.default.clone());
                        (&mut look.own, taken, start)
                    }
                    "picture" => (
                        &mut look.picture,
                        self.take(key, value),
                        Some(self.start(key)),
                    ),
                    _ => return Err(NO_SETTINGS.into()),
                };
                let taken = taken.ok_or_else(|| refused(key, value))?;
                if start.is_some_and(|start| same(&start, &taken)) {
                    to.shift_remove(key);
                } else {
                    to.insert(key.clone(), taken);
                }
            }
        }
        Ok(())
    }

    /// The player's file. Nothing is in it but what we have decided, so for all
    /// else the player does as it does without one. `free`: whether a scene gives
    /// the graphics memory back while it is paused.
    pub(super) fn file(&self, look: &Look, free: bool) -> String {
        let mut file = Map::new();
        if free && self.kind == Kind::Scene {
            file.insert("pause_free_memory".into(), json!(true));
        }
        let mut put = |name: &str, values: Map<String, Value>| {
            if !values.is_empty() {
                file.insert(name.into(), json!({ &self.key: values }));
            }
        };
        let own = self.settings.iter().filter_map(|setting| {
            let value = self.changed(setting, look)?;
            Some((setting.key.clone(), setting.for_player(&value)?))
        });
        put("wallpaper_properties", own.collect());
        let picture = self.picture(look).into_iter();
        let picture = picture.filter_map(|(field, value)| {
            let (field, value) = match field.as_str() {
                "fit" if self.has_arguments() => return None,
                "speed" => return None,
                "fit" => {
                    let fit = FITS.iter().find(|(fit, _)| value == *fit)?;
                    ("alignment", json!(fit.1))
                }
                "flipX" => ("flip_x", value),
                "flipY" => ("flip_y", value),
                field => (field, value),
            };
            Some((field.to_string(), value))
        });
        put("wallpaper_display", picture.collect());
        Value::Object(file).to_string()
    }

    /// What the player takes of it as arguments only.
    pub(super) fn arguments(&self, look: &Look) -> Vec<OsString> {
        let picture = self.picture(look);
        let mut args: Vec<OsString> = vec![];
        if self.has_arguments() {
            if let Some(fit) = picture.get("fit").and_then(Value::as_str) {
                args.extend(["--scale", fit].map(Into::into));
            }
            if let Some(speed) = picture.get("speed") {
                args.extend(["--speed", &speed.to_string()].map(Into::into));
            }
        }
        args
    }

    fn has_arguments(&self) -> bool {
        matches!(self.kind, Kind::Video | Kind::Image)
    }

    fn value(&self, setting: &Setting, look: &Look) -> Value {
        let changed = self.changed(setting, look);
        changed.unwrap_or_else(|| setting.default.clone())
    }

    /// None if it is as at the start.
    fn changed(&self, setting: &Setting, look: &Look) -> Option<Value> {
        let value = setting.take(look.own.get(&setting.key)?)?;
        (!same(&value, &setting.default)).then_some(value)
    }

    /// What of the picture isn't as at the start.
    fn picture(&self, look: &Look) -> Map<String, Value> {
        let changed = self.can.iter().filter_map(|&field| {
            let value = self.take(field, look.picture.get(field)?)?;
            (!same(&value, &self.start(field))).then(|| (field.into(), value))
        });
        changed.collect()
    }

    /// How a part of the picture is at first.
    fn start(&self, field: &str) -> Value {
        match field {
            "hue" => json!(0),
            // Its figure is seen whole, unless one wants it otherwise.
            "fit" if self.kind == Kind::Live2d => json!("fit"),
            "fit" => json!("fill"),
            "flipX" | "flipY" => json!(false),
            _ => json!(1),
        }
    }

    /// The value for a part of the picture, if it can have that.
    fn take(&self, field: &str, value: &Value) -> Option<Value> {
        let field = self.can.iter().find(|can| **can == field)?;
        let good = match *field {
            "fit" => FITS.iter().any(|(fit, _)| value == *fit),
            "flipX" | "flipY" => value.is_boolean(),
            _ => {
                let range = match *field {
                    "hue" => -180.0..=180.0,
                    "gamma" => 0.25..=2.5,
                    "speed" => 0.25..=2.0,
                    _ => 0.0..=2.0,
                };
                value.as_f64().is_some_and(|n| range.contains(&n))
            }
        };
        good.then(|| value.clone())
    }
}

impl Setting {
    fn for_page(&self, value: Value, shown: bool) -> Value {
        let kind = match self.what {
            What::Switch => "switch",
            What::Slider { .. } => "slider",
            What::Color => "color",
            What::List(_) => "list",
            What::Text => "text",
            What::Heading => "heading",
        };
        let mut all = json!({"key": self.key, "label": self.label, "kind": kind, "shown": shown});
        if self.what != What::Heading {
            all["value"] = value;
            all["default"] = self.default.clone();
        }
        match &self.what {
            What::Slider { min, max, step } => {
                for (name, n) in [("min", min), ("max", max), ("step", step)] {
                    all[name] = number(*n);
                }
            }
            What::List(options) => {
                let option = |o: &Choosable| json!({"label": o.label, "value": plain(&o.value)});
                all["options"] = options.iter().map(option).collect();
            }
            _ => {}
        }
        all
    }

    /// The page's value for it, if it can have that.
    fn take(&self, value: &Value) -> Option<Value> {
        let good = match &self.what {
            What::Switch => value.is_boolean(),
            What::Slider { min, max, .. } => {
                value.as_f64().is_some_and(|n| (*min..=*max).contains(&n))
            }
            What::Color => return hex(value.as_str()?).map(|rgb| json!(as_hex(rgb))),
            What::List(options) => options.iter().any(|o| plain(&o.value) == *value),
            What::Text => value.as_str().is_some_and(is_text),
            What::Heading => false,
        };
        good.then(|| value.clone())
    }

    /// A value as the page has it, as the player wants it.
    fn for_player(&self, value: &Value) -> Option<Value> {
        match &self.what {
            What::Color => {
                let part = |n: f64| ((n * 1e5).round() / 1e5).to_string();
                Some(json!(hex(value.as_str()?)?.map(part).join(" ")))
            }
            What::List(options) => {
                let option = options.iter().find(|o| plain(&o.value) == *value);
                option.map(|option| option.value.clone())
            }
            What::Heading => None,
            _ => Some(value.clone()),
        }
    }
}

fn is_text(text: &str) -> bool {
    let odd = |c: char| c.is_control() && !matches!(c, '\n' | '\t');
    text.chars().count() <= MAX_TEXT && !text.contains(odd)
}

fn refused(key: &str, value: &Value) -> String {
    match value.as_str() {
        Some(text) if text.chars().count() > MAX_TEXT => {
            format!("{key} can't have more than {MAX_TEXT} characters.")
        }
        _ => format!("{key} can't be {value}."),
    }
}

/// 1 and 1.0 are the same number.
fn same(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(a), Some(b)) => a == b,
        _ => a == b,
    }
}

/// Without a point where it has no use for one.
fn number(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        json!(n as i64)
    } else {
        json!(n)
    }
}

// ---------- what its maker has written ----------

/// Its settings, and how many more there are that want a file. `preset`: values
/// that take the place of the maker's.
fn settings(project: &Map<String, Value>, preset: &Map<String, Value>) -> (Vec<Setting>, usize) {
    let general = project.get("general");
    let part = |key: &str| general?.get(key)?.as_object();
    let words = part("localization").and_then(|all| all.get("en-us")?.as_object());
    let all = part("properties").into_iter().flatten();
    let mut all: Vec<_> = all.filter_map(|(k, v)| Some((k, v.as_object()?))).collect();
    let place = |setting: &Map<String, Value>| setting.get("order").and_then(as_number);
    // Those in one place stay as they were written.
    all.sort_by(|(_, a), (_, b)| {
        let (a, b) = (place(a).unwrap_or(0.0), place(b).unwrap_or(0.0));
        a.total_cmp(&b)
    });
    let mut files = 0;
    let mut found = vec![];
    for (key, written) in all {
        let kind = written.get("type").and_then(Value::as_str);
        let kind = kind.unwrap_or_default().trim().to_lowercase();
        if matches!(&*kind, "file" | "directory" | "scenetexture") {
            files += 1;
            continue;
        }
        let value = preset.get(key).filter(|value| !value.is_null());
        let value = value.or_else(|| written.get("value"));
        let value = value.unwrap_or(&Value::Null);
        let named = !key.trim().is_empty() && key.chars().count() <= MAX_LABEL;
        let Some((what, default)) = what(&kind, written, value, words).filter(|_| named) else {
            continue;
        };
        let mut label = label(&text(written, "text"), words);
        if label.is_empty() {
            if what == What::Heading {
                continue;
            }
            label = cleaned(key);
        }
        found.push(Setting {
            key: key.clone(),
            label,
            what,
            default,
            condition: text(written, "condition"),
        });
    }
    found.truncate(MAX_SETTINGS);
    (found, files)
}

/// What it is, and its value at first. None if it is nothing that can be set.
fn what(
    kind: &str,
    written: &Map<String, Value>,
    value: &Value,
    words: Option<&Map<String, Value>>,
) -> Option<(What, Value)> {
    let kind = match kind {
        "" => guessed(written, value),
        kind => kind,
    };
    Some(match kind {
        "bool" => (What::Switch, json!(as_switch(value))),
        "slider" => slider(written, value),
        "color" => {
            let color = as_color(value).unwrap_or_default();
            (What::Color, json!(as_hex(color)))
        }
        "combo" => list(written, value, words)?,
        "textinput" => {
            let text = plain(value);
            let text = text.as_str().unwrap_or_default();
            (
                What::Text,
                json!(text.chars().take(MAX_TEXT).collect::<String>()),
            )
        }
        "text" | "group" => (What::Heading, Value::Null),
        _ => return None,
    })
}

/// What one is whose maker doesn't say so.
fn guessed(written: &Map<String, Value>, value: &Value) -> &'static str {
    match value {
        _ if written.get("options").is_some_and(Value::is_array) => "combo",
        Value::Bool(_) => "bool",
        Value::Number(_) => "slider",
        Value::String(_) | Value::Array(_) if as_color(value).is_some() => "color",
        Value::String(_) => "textinput",
        Value::Null => "text",
        _ => "",
    }
}

fn slider(written: &Map<String, Value>, value: &Value) -> (What, Value) {
    let given = |key: &str| written.get(key).and_then(as_number);
    let (min, max) = (given("min").unwrap_or(0.0), given("max").unwrap_or(100.0));
    let (min, max) = (min.min(max), min.max(max));
    let default = as_number(value).unwrap_or(min);
    // What it is at first must be possible.
    let (min, max) = (min.min(default), max.max(default));
    let fine = written.get("fraction").is_some_and(as_switch)
        || [min, max, default].iter().any(|n| n.fract() != 0.0);
    let step = match given("step").filter(|&step| step > 0.0) {
        Some(step) => step,
        None if fine => {
            let digits = given("precision").unwrap_or(2.0).clamp(1.0, 6.0);
            0.1_f64.powi(digits as i32)
        }
        None => 1.0,
    };
    let step = (step * 1e6).round().max(1.0) / 1e6;
    (What::Slider { min, max, step }, number(default))
}

fn list(
    written: &Map<String, Value>,
    value: &Value,
    words: Option<&Map<String, Value>>,
) -> Option<(What, Value)> {
    let usable = |value: &Value| plain(value).as_str().is_some_and(is_text);
    let all = written.get("options").and_then(Value::as_array);
    let all = all.into_iter().flatten().filter_map(|option| {
        let (value, name) = match option {
            Value::Object(option) => (option.get("value")?, text(option, "label")),
            option => (option, String::new()),
        };
        let mut label = label(&name, words);
        if label.is_empty() {
            label = cleaned(plain(value).as_str()?);
        }
        let value = value.clone();
        usable(&value).then_some(Choosable { label, value })
    });
    let mut all: Vec<Choosable> = all.take(MAX_OPTIONS).collect();
    let first = plain(&all.first()?.value);
    let default = plain(value);
    let Some(wanted) = default.as_str().filter(|_| usable(value)) else {
        return Some((What::List(all), first));
    };
    // The player doesn't tell upper case from lower case here.
    let mut texts = all.iter().map(|option| plain(&option.value));
    let is_it = |text: &Value| {
        let text = text.as_str();
        text.is_some_and(|text| text.eq_ignore_ascii_case(wanted))
    };
    if let Some(default) = texts.find(is_it) {
        return Some((What::List(all), default));
    }
    all.push(Choosable {
        label: cleaned(wanted),
        value: value.clone(),
    });
    Some((What::List(all), default))
}

/// One value as a text. Null if it isn't one.
fn plain(value: &Value) -> Value {
    match value {
        Value::String(_) => value.clone(),
        Value::Number(_) | Value::Bool(_) => json!(value.to_string()),
        _ => Value::Null,
    }
}

fn as_number(value: &Value) -> Option<f64> {
    let number = match value {
        Value::String(text) => text.trim().parse().ok(),
        value => value.as_f64(),
    };
    number.filter(|n: &f64| n.is_finite())
}

fn as_switch(value: &Value) -> bool {
    match value {
        Value::Bool(on) => *on,
        Value::String(text) => {
            let text = text.trim().to_lowercase();
            matches!(&*text, "true" | "1" | "yes" | "on")
        }
        value => value.as_f64().is_some_and(|n| n != 0.0),
    }
}

/// Red, green and blue up to 1, as numbers or as a text of those or `#rrggbb`.
fn as_color(value: &Value) -> Option<[f64; 3]> {
    let parts: Vec<f64> = match value {
        Value::Array(parts) => parts.iter().map_while(as_number).collect(),
        Value::String(text) if text.trim().starts_with('#') => return hex(text.trim()),
        Value::String(text) => {
            let parts = text.split(|c: char| c.is_whitespace() || c == ',');
            let parts = parts.filter(|part| !part.is_empty());
            let parts: Result<Vec<f64>, _> = parts.map(str::parse).collect();
            parts.ok()?
        }
        _ => return None,
    };
    // Some have a fourth one, for what shines through.
    let color = matches!(parts.len(), 3 | 4) && parts.iter().all(|n| n.is_finite());
    color.then(|| [0, 1, 2].map(|n| parts[n].clamp(0.0, 1.0)))
}

fn hex(text: &str) -> Option<[f64; 3]> {
    let digits = text.strip_prefix('#')?;
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let all = u32::from_str_radix(digits, 16).ok()?;
    Some([16, 8, 0].map(|by| f64::from(all >> by & 0xff) / 255.0))
}

fn as_hex(color: [f64; 3]) -> String {
    let [r, g, b] = color.map(|n| (n * 255.0).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// A text for the page, in English if there are translations. Some makers write
/// HTML: only the words of it stay.
fn label(written: &str, words: Option<&Map<String, Value>>) -> String {
    let word = words.and_then(|words| words.get(written)?.as_str());
    if let (None, Some(name)) = (word, written.strip_prefix("ui_")) {
        // One of Wallpaper Engine's own, such as ui_browse_properties_scheme_color.
        let name = name.strip_prefix("browse_properties_").unwrap_or(name);
        let mut name = name.replace('_', " ");
        if let Some(first) = name.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        return cleaned(&name);
    }
    cleaned(&without_html(word.unwrap_or(written)))
}

/// In one line, and not too long.
fn cleaned(text: &str) -> String {
    let words = text.split(|c: char| c.is_whitespace() || c.is_control());
    let words: Vec<_> = words.filter(|word| !word.is_empty()).collect();
    let line = words.join(" ");
    line.chars().take(MAX_LABEL).collect()
}

fn without_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['<', '&']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let inner = &rest[1..];
        if rest.starts_with('<') {
            let tag = inner.starts_with(|c: char| c.is_ascii_alphabetic() || "/!".contains(c));
            if let Some(end) = inner.find('>').filter(|_| tag) {
                out.push(' ');
                rest = &inner[end + 1..];
                continue;
            }
        } else if let Some((name, after)) = inner.split_once(';') {
            if let Some(c) = character(name) {
                out.push(c);
                rest = after;
                continue;
            }
        }
        out.push_str(&rest[..1]);
        rest = inner;
    }
    out + rest
}

/// What HTML writes as `&name;`.
fn character(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => number.parse(),
            };
            char::from_u32(code.ok()?)?
        }
    })
}

// ---------- conditions ----------

/// Whether a setting with this condition is there now: a piece of JavaScript such
/// as `style.value == "2" && !plain.value`. Also if it isn't understood. `now`
/// gives a setting's value.
fn applies(condition: &str, now: &dyn Fn(&str) -> Option<Value>) -> bool {
    if condition.is_empty() || condition.len() > MAX_CONDITION {
        return true;
    }
    let mut reader = Reader {
        rest: condition,
        now,
        depth: 0,
    };
    let result = reader.either();
    let whole = reader.rest.trim().is_empty();
    result.filter(|_| whole).is_none_or(|value| is_true(&value))
}

struct Reader<'a> {
    rest: &'a str,
    now: &'a dyn Fn(&str) -> Option<Value>,
    depth: usize,
}

/// Each gives a bool, a number or a text, or None if it isn't understood.
impl Reader<'_> {
    fn next_is(&mut self, sign: &str) -> bool {
        let rest = self.rest.trim_start().strip_prefix(sign);
        self.rest = rest.unwrap_or(self.rest);
        rest.is_some()
    }

    fn either(&mut self) -> Option<Value> {
        let mut left = self.both()?;
        while self.next_is("||") {
            let right = self.both()?;
            left = if is_true(&left) { left } else { right };
        }
        Some(left)
    }

    fn both(&mut self) -> Option<Value> {
        let mut left = self.equal()?;
        while self.next_is("&&") {
            let right = self.equal()?;
            left = if is_true(&left) { right } else { left };
        }
        Some(left)
    }

    fn equal(&mut self) -> Option<Value> {
        let mut left = self.compared()?;
        loop {
            let signs = ["===", "!==", "==", "!="];
            let Some(sign) = signs.into_iter().find(|sign| self.next_is(sign)) else {
                return Some(left);
            };
            let right = self.compared()?;
            let alike =
                left.is_string() == right.is_string() && left.is_boolean() == right.is_boolean();
            let equal = if alike {
                same(&left, &right)
            } else {
                sign.len() == 2 && number_of(&left) == number_of(&right)
            };
            left = json!(equal != sign.starts_with('!'));
        }
    }

    fn compared(&mut self) -> Option<Value> {
        let left = self.single()?;
        let signs = ["<=", ">=", "<", ">"];
        let Some(sign) = signs.into_iter().find(|sign| self.next_is(sign)) else {
            return Some(left);
        };
        let right = self.single()?;
        let order = match (left.as_str(), right.as_str()) {
            (Some(left), Some(right)) => Some(left.cmp(right)),
            _ => number_of(&left).partial_cmp(&number_of(&right)),
        };
        Some(json!(order.is_some_and(|order| match sign {
            "<" => order.is_lt(),
            ">" => order.is_gt(),
            "<=" => order.is_le(),
            _ => order.is_ge(),
        })))
    }

    fn single(&mut self) -> Option<Value> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return None;
        }
        let value = if self.next_is("!") {
            json!(!is_true(&self.single()?))
        } else if self.next_is("-") {
            json!(-number_of(&self.single()?))
        } else if self.next_is("(") {
            let value = self.either()?;
            self.next_is(")").then_some(value)?
        } else {
            self.word()?
        };
        self.depth -= 1;
        Some(value)
    }

    /// A text, a number, true or false, or the value of a setting.
    fn word(&mut self) -> Option<Value> {
        let rest = self.rest.trim_start();
        let first = rest.chars().next()?;
        if matches!(first, '"' | '\'') {
            let (text, after) = rest[1..].split_once(first)?;
            self.rest = after;
            // What is behind a backslash isn't always what it looks like.
            return (!text.contains('\\')).then(|| json!(text));
        }
        let number = first.is_ascii_digit() || first == '.';
        let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$') || number && c == '.';
        let end = rest.find(|c| !part(c)).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        self.rest = after;
        match word {
            "" => None,
            "true" | "false" => Some(json!(word == "true")),
            word if number => word.parse::<f64>().ok().map(|n| json!(n)),
            word => {
                self.rest = after.strip_prefix(".value")?;
                (self.now)(word)
            }
        }
    }
}

fn is_true(value: &Value) -> bool {
    match value {
        Value::Bool(on) => *on,
        Value::String(text) => !text.is_empty(),
        value => value.as_f64().is_some_and(|n| n != 0.0),
    }
}

/// As JavaScript takes it for one.
fn number_of(value: &Value) -> f64 {
    match value {
        Value::Bool(on) => f64::from(u8::from(*on)),
        Value::String(text) if text.trim().is_empty() => 0.0,
        Value::String(text) => text.trim().parse().unwrap_or(f64::NAN),
        value => value.as_f64().unwrap_or(f64::NAN),
    }
}

#[cfg(test)]
mod tests {
    use super::super::library::look_at;
    use super::*;
    use crate::store::test_dir::TestDir;
    use std::fs;
    use std::path::PathBuf;

    struct Disk(TestDir);

    impl Disk {
        fn new() -> Disk {
            Disk(TestDir::new())
        }

        fn put(&self, path: &str, text: &str) -> PathBuf {
            let path = path
                .split('/')
                .fold(self.0 .0.dir.clone(), |a, b| a.join(b));
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        }

        fn look_at(&self, path: &Path) -> Wallpaper {
            let engine = &self.0 .0.dir;
            let item = look_at(path, Some(engine));
            assert_eq!(item.trouble, None);
            item
        }

        /// What can be changed of an item with this `general`.
        fn item(&self, id: &str, kind: &str, file: &str, general: &Value) -> Adjustable {
            self.put(&format!("{id}/{file}"), "x");
            let project = json!({"type": kind, "file": file, "general": general});
            let project = self.put(&format!("{id}/project.json"), &project.to_string());
            read(&self.look_at(project.parent().unwrap()))
        }

        fn page(&self, properties: &Value) -> Adjustable {
            let general = json!({ "properties": properties });
            self.item("page", "web", "index.html", &general)
        }
    }

    fn own(all: &Adjustable, look: &Look) -> Vec<Value> {
        let page = all.for_page(look);
        page["own"].as_array().unwrap().clone()
    }

    /// The only one there is.
    fn one(setting: &Value) -> Value {
        let all = Disk::new().page(&json!({ "a": setting }));
        let mut own = own(&all, &Look::default());
        assert_eq!(own.len(), 1, "{setting}");
        own.remove(0)
    }

    fn changed(all: &Adjustable, change: &Value) -> Result<Look, String> {
        let mut look = Look::default();
        all.change(&mut look, change).map(|()| look)
    }

    fn file(all: &Adjustable, look: &Look) -> Value {
        serde_json::from_str(&all.file(look, false)).unwrap()
    }

    #[test]
    fn every_kind_of_setting_is_read_in_its_makers_order() {
        let general = json!({"properties": {
            "text": {"order": 7, "text": "Greeting", "type": "textinput", "value": "Hello"},
            "style": {"order": 6, "text": "Style", "type": "combo", "value": "2",
                "options": [{"label": "Plain", "value": "1"}, {"label": "Round", "value": "2"}]},
            "head": {"order": 1, "text": "Colors", "type": "group"},
            "schemecolor": {"order": 2, "text": "ui_browse_properties_scheme_color",
                "type": "color", "value": "1 0.5 0"},
            "size": {"order": 4, "text": "Size", "type": "slider", "value": 10, "min": 5, "max": 50},
            "speed": {"order": 5, "text": "Speed", "type": "slider", "value": 1.5, "min": 0,
                "max": 3, "fraction": true, "step": 0.1, "precision": 2},
            "rain": {"order": 3, "text": "Rain", "type": "bool", "value": true},
            "picture": {"order": 8, "text": "Picture", "type": "file", "value": ""},
            "pictures": {"order": 9, "text": "Pictures", "type": "directory", "value": ""},
            "texture": {"order": 10, "text": "Texture", "type": "sceneTexture", "value": ""},
            "key": {"order": 11, "text": "A key", "type": "usershortcut", "value": ""},
        }});
        let disk = Disk::new();
        let wanted = json!([
            {"key": "head", "label": "Colors", "kind": "heading", "shown": true},
            {"key": "schemecolor", "label": "Scheme color", "kind": "color", "shown": true,
                "value": "#ff8000", "default": "#ff8000"},
            {"key": "rain", "label": "Rain", "kind": "switch", "shown": true,
                "value": true, "default": true},
            {"key": "size", "label": "Size", "kind": "slider", "shown": true,
                "value": 10, "default": 10, "min": 5, "max": 50, "step": 1},
            {"key": "speed", "label": "Speed", "kind": "slider", "shown": true,
                "value": 1.5, "default": 1.5, "min": 0, "max": 3, "step": 0.1},
            {"key": "style", "label": "Style", "kind": "list", "shown": true,
                "value": "2", "default": "2",
                "options": [{"label": "Plain", "value": "1"}, {"label": "Round", "value": "2"}]},
            {"key": "text", "label": "Greeting", "kind": "text", "shown": true,
                "value": "Hello", "default": "Hello"},
        ]);
        for (kind, name) in [("web", "index.html"), ("scene", "scene.pkg")] {
            let page = disk
                .item(kind, kind, name, &general)
                .for_page(&Look::default());
            assert_eq!(page["own"], wanted, "{kind}");
            assert_eq!(page["fileSettings"], 3);
        }
        // The player gives these no settings.
        for (kind, name) in [("video", "a.mp4"), ("live2d", "a.model3.json")] {
            let page = disk
                .item(kind, kind, name, &general)
                .for_page(&Look::default());
            assert_eq!(
                (&page["own"], &page["fileSettings"]),
                (&json!([]), &json!(0))
            );
        }
    }

    #[test]
    fn odd_settings_are_shown_as_well_as_they_can_be() {
        for (written, wanted) in [
            // Without a word of what it is.
            (json!({"value": true}), json!(["switch", true])),
            (json!({"value": 5, "type": 7}), json!(["slider", 5])),
            (json!({"value": "0 0 1"}), json!(["color", "#0000ff"])),
            (json!({"value": "0 0"}), json!(["text", "0 0"])),
            (
                json!({"value": "x", "options": ["x"]}),
                json!(["list", "x"]),
            ),
            // As another kind of value.
            (
                json!({"type": "BOOL", "value": "true"}),
                json!(["switch", true]),
            ),
            (
                json!({"type": "bool", "value": 0}),
                json!(["switch", false]),
            ),
            (json!({"type": "bool"}), json!(["switch", false])),
            (
                json!({"type": "slider", "value": "7"}),
                json!(["slider", 7]),
            ),
            (
                json!({"type": "slider", "value": "much", "min": 3}),
                json!(["slider", 3]),
            ),
            (
                json!({"type": "color", "value": [1, 0, 0]}),
                json!(["color", "#ff0000"]),
            ),
            (
                json!({"type": "color", "value": "#00FF00"}),
                json!(["color", "#00ff00"]),
            ),
            (
                json!({"type": "color", "value": "1,1,1"}),
                json!(["color", "#ffffff"]),
            ),
            (
                json!({"type": "color", "value": "0.5 0.5 0.5 1"}),
                json!(["color", "#808080"]),
            ),
            (
                json!({"type": "color", "value": "-1 9 0"}),
                json!(["color", "#00ff00"]),
            ),
            (
                json!({"type": "color", "value": "red"}),
                json!(["color", "#000000"]),
            ),
            (
                json!({"type": "color", "value": "NaN 0 0"}),
                json!(["color", "#000000"]),
            ),
            (
                json!({"type": "textinput", "value": 12}),
                json!(["text", "12"]),
            ),
            (
                json!({"type": "textinput", "value": {"a": 1}}),
                json!(["text", ""]),
            ),
            // No such option, none at first, and one in other letters.
            (
                json!({"type": "combo", "value": 3, "options": [{"value": 1}]}),
                json!(["list", "3"]),
            ),
            (
                json!({"type": "combo", "options": [{"value": 1}]}),
                json!(["list", "1"]),
            ),
            (
                json!({"type": "combo", "value": "A", "options": [{"value": "a"}]}),
                json!(["list", "a"]),
            ),
        ] {
            let setting = one(&written);
            assert_eq!(
                json!([setting["kind"], setting["value"]]),
                wanted,
                "{written}"
            );
            assert_eq!(setting["value"], setting["default"]);
            assert_eq!(setting["label"], "a");
        }
        let range = |written| {
            let setting = one(&written);
            [
                setting["min"].clone(),
                setting["max"].clone(),
                setting["step"].clone(),
            ]
        };
        let slider = |value: Value, min: Value, max: Value| json!({"type": "slider", "value": value, "min": min, "max": max});
        for (written, wanted) in [
            (json!({"type": "slider"}), json!([0, 100, 1])),
            (slider(json!(1), json!(9), json!(1)), json!([1, 9, 1])),
            (slider(json!(20), json!(0), json!(10)), json!([0, 20, 1])),
            (slider(json!(-5), json!(0), json!("x")), json!([-5, 100, 1])),
            (slider(json!(0.5), json!(0), json!(1)), json!([0, 1, 0.01])),
            (
                json!({"type": "slider", "max": 1, "fraction": true, "precision": 1}),
                json!([0, 1, 0.1]),
            ),
            (json!({"type": "slider", "step": -1}), json!([0, 100, 1])),
        ] {
            assert_eq!(json!(range(written.clone())), wanted, "{written}");
        }

        // What is no setting at all.
        let all = Disk::new().page(&json!({
            "none": null, "list": [1], "text": "x", "empty": {}, "object": {"value": {"a": 1}},
            "options": {"type": "combo", "options": [], "value": "a"},
            "worse": {"type": "combo", "options": [{"value": [1]}, null, {"label": "x"}]},
            "heading": {"type": "text", "text": "<img src='x'>"},
            "": {"type": "bool", "text": "Nameless"},
            "good": {"type": "bool", "text": "Good"},
        }));
        let own = own(&all, &Look::default());
        let keys: Vec<_> = own.iter().map(|s| s["key"].as_str().unwrap()).collect();
        assert_eq!(keys, ["good"]);
        for properties in [json!([1]), json!("x"), json!(null)] {
            assert_eq!(Disk::new().page(&properties).settings, []);
        }
    }

    #[test]
    fn there_are_never_too_many_nor_too_long_ones() {
        let long = "ä".repeat(5000);
        let mut properties = Map::new();
        for n in 0..300 {
            let setting = json!({"type": "bool", "text": long, "order": 300 - n});
            properties.insert(format!("a{n}"), setting);
        }
        let all = Disk::new().page(&Value::Object(properties));
        let settings = own(&all, &Look::default());
        assert_eq!(settings.len(), 200);
        assert_eq!(settings[0]["key"], "a299");
        assert_eq!(settings[0]["label"], "ä".repeat(200));

        let options: Vec<_> = (0..300)
            .map(|n| json!({"label": long, "value": n}))
            .collect();
        let list = one(&json!({"type": "combo", "options": options, "value": 7}));
        assert_eq!(list["options"].as_array().unwrap().len(), 200);
        assert_eq!(
            list["options"][199],
            json!({"label": "ä".repeat(200), "value": "199"})
        );
        let text = one(&json!({"type": "textinput", "value": long}));
        assert_eq!(text["value"], "ä".repeat(1000));
        let all = Disk::new().page(&json!({ long: {"type": "bool"} }));
        assert_eq!(all.settings, []);
    }

    #[test]
    fn a_label_is_only_words() {
        let words = json!({"en-us": {"ui_rain": "Heavy <i>rain</i>", "ui_odd": 1}, "de-de": {"ui_rain": "Regen"}});
        for (written, wanted) in [
            ("Rain", "Rain"),
            (
                "  <h3>Rain<br/>&amp; <b class='x'>snow</b></h3>\n",
                "Rain & snow",
            ),
            ("<script>alert(1)</script>", "alert(1)"),
            ("a < b & c > d", "a < b & c > d"),
            (
                "1 &lt; 2 &#8212; &#x41;&nbsp;&quot;x&quot;&nope;",
                "1 < 2 — A \"x\"&nope;",
            ),
            ("&lt;b&gt;", "<b>"),
            ("<b", "<b"),
            ("&#0;&#x110000;", "&#x110000;"),
            ("ui_rain", "Heavy rain"),
            ("ui_odd", "Odd"),
            ("ui_browse_properties_scheme_color", "Scheme color"),
            ("ui_", "a"),
            ("", "a"),
            ("<br>", "a"),
        ] {
            let general = json!({"localization": words,
                "properties": {"a": {"type": "bool", "text": written}}});
            let all = Disk::new().item("1", "scene", "scene.pkg", &general);
            assert_eq!(own(&all, &Look::default())[0]["label"], wanted, "{written}");
        }
    }

    #[test]
    fn a_setting_is_only_there_when_it_applies() {
        let now = |key: &str| match key {
            "on" => Some(json!(true)),
            "off" => Some(json!(false)),
            "size" => Some(json!(10)),
            "style" => Some(json!("2")),
            "名字" => Some(json!("x")),
            _ => None,
        };
        for (condition, wanted) in [
            ("", true),
            ("on.value", true),
            ("off.value", false),
            ("!off.value && on.value", true),
            ("!on.value", false),
            ("!!on.value", true),
            ("on.value == true", true),
            ("off.value===true", false),
            ("on.value != true", false),
            ("on.value !== true", false),
            ("on.value == 1", true),
            ("on.value === 1", false),
            ("style.value == 2", true),
            ("style.value === 2", false),
            ("style.value == '2'", true),
            ("style.value == \"3\"", false),
            ("style.value == '1' || style.value == '2'", true),
            ("off.value || off.value", false),
            ("off.value && on.value || on.value", true),
            ("off.value && (on.value || on.value)", false),
            ("size.value > 9.5", true),
            ("size.value <= 9", false),
            ("size.value >= 10 && size.value < 11", true),
            ("size.value > -1", true),
            ("size.value", true),
            ("名字.value == 'y'", false),
            // What isn't understood is shown.
            ("nobody.value", true),
            ("off", true),
            ("off.value == ", true),
            ("off.value.length", true),
            ("off.value = 1", true),
            ("off.value; on.value", true),
            ("(off.value", true),
            ("['a'].includes(style.value)", true),
            ("off.value == '\\'", true),
            ("off.value == 'a", true),
            ("é", true),
        ] {
            assert_eq!(applies(condition, &now), wanted, "{condition}");
        }
        for deep in ["(", "!", "-"] {
            assert!(applies(&(deep.repeat(900) + "off.value"), &now));
        }
        assert!(!applies(
            &("(".repeat(20) + "off.value" + &")".repeat(20)),
            &now
        ));

        // With what is chosen now, not with how it was.
        let all = Disk::new().page(&json!({
            "style": {"type": "combo", "value": 1, "options": [{"value": 1}, {"value": 2}]},
            "more": {"type": "slider", "condition": "style.value == 2"},
            "head": {"type": "text", "text": "More", "condition": "style.value == 2"},
        }));
        let shown = |look: &Look| {
            own(&all, look)
                .iter()
                .map(|s| s["shown"] == true)
                .collect::<Vec<_>>()
        };
        assert_eq!(shown(&Look::default()), [true, false, false]);
        let look = changed(&all, &json!({"own": {"style": "2"}})).unwrap();
        assert_eq!(shown(&look), [true; 3]);
    }

    #[test]
    fn a_presets_values_are_the_first_ones() {
        let disk = Disk::new();
        let properties = json!({
            "color": {"type": "color", "value": "0 0 0"},
            "rain": {"type": "bool", "value": false},
            "size": {"type": "slider", "value": 5},
        });
        let base = disk.item(
            "77",
            "scene",
            "scene.pkg",
            &json!({ "properties": properties }),
        );
        let preset = json!({"type": "preset", "dependency": "77",
            "preset": {"color": "1 1 1", "rain": true, "size": null, "gone": 4}});
        let folder = disk.put("78/project.json", &preset.to_string());
        let folder = folder.parent().unwrap();
        let all = read(&disk.look_at(folder));
        let values = |all: &Adjustable| {
            own(all, &Look::default())
                .iter()
                .map(|s| s["default"].clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(values(&all), [json!("#ffffff"), json!(true), json!(5)]);
        assert_eq!(values(&base), [json!("#000000"), json!(false), json!(5)]);

        // It goes by the preset, not by its base.
        let look = changed(
            &all,
            &json!({"own": {"rain": false}, "picture": {"hue": 5}}),
        )
        .unwrap();
        let key = known_as(folder);
        assert!(key.ends_with("/78"), "{key}");
        let wanted = json!({"wallpaper_properties": {&key: {"rain": false}},
            "wallpaper_display": {&key: {"hue": 5}}});
        assert_eq!(file(&all, &look), wanted);
    }

    #[test]
    fn only_possible_values_are_taken() {
        let all = Disk::new().page(&json!({
            "rain": {"type": "bool", "value": false},
            "size": {"type": "slider", "value": 5, "min": 1, "max": 10},
            "color": {"type": "color", "value": "0 0 0"},
            "style": {"type": "combo", "value": 1, "options": [{"value": 1}, {"value": "b"}]},
            "name": {"type": "textinput", "value": ""},
            "head": {"type": "text", "text": "More"},
            "file": {"type": "file"},
        }));
        let long = "ä".repeat(1001);
        for (key, good, bad) in [
            (
                "rain",
                vec![json!(true)],
                vec![json!(1), json!("true"), json!(null)],
            ),
            (
                "size",
                vec![json!(1), json!(9.5), json!(10)],
                vec![json!(0), json!(11), json!("5"), json!(null)],
            ),
            (
                "color",
                vec![json!("#12abEF")],
                vec![
                    json!("red"),
                    json!("#fff"),
                    json!("#12abeg"),
                    json!("1 0 0"),
                    json!("#+12abe"),
                ],
            ),
            (
                "style",
                vec![json!("b")],
                vec![json!("2"), json!("B"), json!(1)],
            ),
            (
                "name",
                vec![json!("a\nb"), json!(long[2..])],
                vec![json!(long), json!("a\0"), json!(5)],
            ),
            ("head", vec![], vec![json!("x"), json!(null)]),
            ("file", vec![], vec![json!("C:\\a.png")]),
            ("other", vec![], vec![json!(1)]),
        ] {
            for value in good {
                let look = changed(&all, &json!({"own": {key: value}})).unwrap();
                let now = own(&all, &look);
                let now = now.iter().find(|s| s["key"] == key).unwrap();
                let lower = value.as_str().map(|text| json!(text.to_lowercase()));
                let wanted = lower.filter(|_| key == "color").unwrap_or(value);
                assert_eq!(now["value"], wanted, "{key}");
            }
            for value in bad {
                let why = changed(&all, &json!({"own": {key: value}})).unwrap_err();
                assert!(
                    why.starts_with(key) && why.len() < 200,
                    "{key} {value}: {why}"
                );
            }
        }
        for odd in [
            json!(null),
            json!([1]),
            json!({"own": 1}),
            json!({"other": {}}),
            json!({"other": {"a": 1}}),
        ] {
            let taken = changed(&all, &odd);
            assert!(taken.is_err() || odd == json!({"other": {}}), "{odd}");
        }

        // The first value isn't a change.
        let mut look = changed(&all, &json!({"own": {"size": 6, "rain": true}})).unwrap();
        all.change(&mut look, &json!({"own": {"size": 5.0}}))
            .unwrap();
        assert_eq!(
            look.to_json(),
            json!({"own": {"rain": true}, "picture": {}})
        );
        assert!(!look.reset("all"));
        assert!(look.reset("picture") && !look.is_empty());
        assert!(look.reset("own") && look.is_empty());
    }

    #[test]
    fn the_player_gets_each_value_as_its_maker_writes_it() {
        let disk = Disk::new();
        let all = disk.page(&json!({
            "rain": {"type": "bool", "value": "false"},
            "size": {"type": "slider", "value": "5"},
            "color": {"type": "color", "value": "0 0 0"},
            "style": {"type": "combo", "value": 1, "options": [{"value": 1}, {"value": 2}, {"value": "c"}]},
            "name": {"type": "textinput", "value": "x"},
            "same": {"type": "bool", "value": true},
        }));
        assert_eq!(all.file(&Look::default(), false), "{}");
        let look = changed(&all, &json!({
            "own": {"rain": true, "size": 7, "color": "#ff8000", "style": "2", "name": "", "same": true},
            "picture": {"brightness": 0.5, "flipX": true, "contrast": 1},
        })).unwrap();
        let key = known_as(&disk.0 .0.dir.join("page"));
        let wanted = json!({
            "wallpaper_properties": {&key: {"rain": true, "size": 7, "color": "1 0.50196 0", "style": 2, "name": ""}},
            "wallpaper_display": {&key: {"brightness": 0.5, "flip_x": true}},
        });
        assert_eq!(file(&all, &look), wanted);
        // What was saved is read again, and what is no good (any more) left out.
        let saved = Look::from_json(&look.to_json());
        assert_eq!(saved, look);
        let old = Look::from_json(&json!({
            "own": {"rain": "yes", "size": 900, "gone": 1, "name": "y"},
            "picture": {"hue": 999, "fit": "fit", "gamma": 2},
        }));
        let wanted = json!({
            "wallpaper_properties": {&key: {"name": "y"}},
            "wallpaper_display": {&key: {"gamma": 2}},
        });
        assert_eq!(file(&all, &old), wanted);
        for odd in [json!(null), json!([1]), json!({"own": [1], "picture": "x"})] {
            assert!(Look::from_json(&odd).is_empty());
        }
    }

    #[test]
    fn each_kind_has_the_picture_settings_its_player_can_do() {
        let disk = Disk::new();
        let page = disk.put("own/page.html", "x");
        let general = json!({});
        let colors = ["brightness", "contrast", "saturation", "hue", "gamma"];
        let some = |more: &[&'static str]| [&colors[..], more].concat();
        let still = some(&["fit", "flipX", "flipY"]);
        let all = json!({"brightness": 0, "contrast": 2, "saturation": 0.5, "hue": -180, "gamma": 2.5,
            "fit": "center", "flipX": true, "flipY": true, "speed": 0.25});
        let in_file = |more: Value| {
            let mut wanted = json!({"brightness": 0, "contrast": 2, "saturation": 0.5, "hue": -180, "gamma": 2.5});
            for (key, value) in more.as_object().unwrap() {
                wanted[key] = value.clone();
            }
            wanted
        };
        let flips = in_file(json!({"flip_x": true, "flip_y": true}));
        let file_of = |name: &str| read(&disk.look_at(&disk.put(name, "x")));
        let cases = [
            (
                disk.item("1", "scene", "scene.pkg", &general),
                still.clone(),
                in_file(json!({"alignment": "center", "flip_x": true, "flip_y": true})),
                "",
                "/1",
            ),
            (
                disk.item("2", "web", "index.html", &general),
                some(&["flipX", "flipY"]),
                flips.clone(),
                "",
                "/2",
            ),
            (
                read(&disk.look_at(&page)),
                some(&["flipX", "flipY"]),
                flips.clone(),
                "",
                "/own",
            ),
            (
                disk.item("3", "video", "a.mp4", &general),
                PICTURE.to_vec(),
                flips.clone(),
                "--scale center --speed 0.25",
                "/3/a.mp4",
            ),
            (
                file_of("Rain.MP4"),
                PICTURE.to_vec(),
                flips.clone(),
                "--scale center --speed 0.25",
                "/rain.mp4",
            ),
            (
                file_of("rain.gif"),
                still.clone(),
                flips.clone(),
                "--scale center",
                "/rain.gif",
            ),
            (
                file_of("sea.png"),
                still,
                flips,
                "--scale center",
                "/sea.png",
            ),
            (
                disk.item("4", "live2d", "a.model3.json", &general),
                vec!["fit"],
                json!({"alignment": "center"}),
                "",
                "/4",
            ),
        ];
        for (one, can, display, args, key) in cases {
            let start = one.for_page(&Look::default());
            assert_eq!(start["can"], json!(can), "{key}");
            let fields: Vec<_> = start["picture"].as_object().unwrap().keys().collect();
            assert_eq!(fields, can, "{key}");
            let wanted: Map<_, _> = can
                .iter()
                .map(|&field| (field.to_string(), all[field].clone()))
                .collect();
            for (field, value) in all.as_object().unwrap() {
                let taken = changed(&one, &json!({"picture": {field: value}}));
                assert_eq!(
                    taken.is_ok(),
                    can.contains(&field.as_str()),
                    "{key} {field}"
                );
            }
            let look = changed(&one, &json!({ "picture": wanted })).unwrap();
            assert_eq!(one.for_page(&look)["picture"], json!(wanted), "{key}");
            let file = file(&one, &look);
            let (path, there) = file["wallpaper_display"]
                .as_object()
                .unwrap()
                .iter()
                .next()
                .unwrap();
            assert!(path.ends_with(key) && !path.contains('\\'), "{path}");
            assert_eq!(there, &display, "{key}");
            let given: Vec<_> = one
                .arguments(&look)
                .iter()
                .map(|a| a.to_str().unwrap().to_string())
                .collect();
            assert_eq!(given.join(" "), args, "{key}");
            // As at the start, nothing is told.
            assert_eq!(one.arguments(&Look::default()), Vec::<OsString>::new());
            assert_eq!(one.file(&Look::default(), false), "{}");
            let back = changed(&one, &json!({"picture": start["picture"]})).unwrap();
            assert!(back.is_empty(), "{key}: {back:?}");
        }
        let video = file_of("snow.mp4");
        assert_eq!(
            video.for_page(&Look::default())["picture"],
            json!({"brightness": 1, "contrast": 1,
            "saturation": 1, "hue": 0, "gamma": 1, "fit": "fill", "flipX": false, "flipY": false, "speed": 1})
        );
        for (field, bad) in [
            ("brightness", json!(2.1)),
            ("contrast", json!(-0.1)),
            ("saturation", json!("1")),
            ("hue", json!(181)),
            ("gamma", json!(0.2)),
            ("fit", json!("cover")),
            ("fit", json!(1)),
            ("flipX", json!(1)),
            ("speed", json!(0)),
            ("speed", json!(2.5)),
            ("size", json!(1)),
        ] {
            let why = changed(&video, &json!({"picture": {field: bad}})).unwrap_err();
            assert_eq!(why, format!("{field} can't be {bad}."));
        }
    }

    #[test]
    fn the_player_knows_a_path_in_small_letters() {
        for (path, key) in [
            (r"C:\Steam\Items\12", "c:/steam/items/12"),
            (r"D:/My Films\Ä B.MP4", "d:/my films/Ä b.mp4"),
            (r"C:\Items\", "c:/items"),
        ] {
            assert_eq!(known_as(Path::new(path)), key);
        }
    }
}
