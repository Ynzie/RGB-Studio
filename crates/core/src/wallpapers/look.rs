//! What can be changed of a wallpaper: the settings that its maker has given it,
//! and its picture. Only what differs from the start is saved, and only that goes
//! to the player: in a file, and for videos and pictures also as arguments.
//!
//! Makers write anything. What isn't understood is left out or shown as well as it
//! can be, and never keeps a wallpaper from playing.

use super::library::{is_picture, preset_of, properties, read_project, text, Kind, Wallpaper};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::Path;

const MAX_SETTINGS: usize = 200;
const MAX_OPTIONS: usize = 200;
/// In characters: a label or the name of a setting, and a text.
const MAX_LABEL: usize = 200;
const MAX_TEXT: usize = 1000;
/// So much of what a maker has written for a label is looked at.
const MAX_WRITTEN: usize = 4000;
/// In bytes: what HTML writes between `&` and `;`, with it.
const MAX_NAME: usize = 12;
/// A longer condition, or one with more brackets in each other, isn't looked at.
const MAX_CONDITION: usize = 1000;
const MAX_DEPTH: usize = 50;

const NO_SETTINGS: &str = "These aren't settings.";

/// Its maker's words, by their names.
type Words<'a> = HashMap<&'a str, String>;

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
    /// Whether that is what the player begins with. Not if its maker has written
    /// something else, or nothing.
    known: bool,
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
        (Kind::Video, "speed") => !is_picture(play),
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
        (found.settings, found.files) = settings(&project, item.kind, &preset.unwrap_or_default());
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
        let all = self.settings.iter();
        let now = all.map(|s| (s.key.as_str(), s.for_player(&value(s))));
        let now: HashMap<_, _> = now.collect();
        let now = |key: &str| now.get(key).cloned().flatten();
        let settings = self.settings.iter();
        let settings = settings.map(|s| s.for_page(value(s), applies(&s.condition, &now)));
        let settings: Vec<_> = settings.collect();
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
                        let start = setting.filter(|s| s.known).map(|s| s.default.clone());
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
        let is_new = !setting.known || !same(&value, &setting.default);
        is_new.then_some(value)
    }

    /// What of it this wallpaper can't have.
    pub(super) fn left_out(&self, look: &Look) -> Look {
        let mut left = look.clone();
        left.own.retain(|key, value| {
            let setting = self.settings.iter().find(|s| s.key == *key);
            setting.and_then(|s| s.take(value)).is_none()
        });
        left.picture
            .retain(|field, value| self.take(field, value).is_none());
        left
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
                // More than enough to tell 255 steps apart.
                let part = |n: f64| ((n * 1e4).round() / 1e4).to_string();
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
fn settings(
    project: &Map<String, Value>,
    kind: Kind,
    preset: &Map<String, Value>,
) -> (Vec<Setting>, usize) {
    let words = words_of(project);
    let all = properties(project, kind).into_iter().flatten();
    let all = all.filter_map(|(key, setting)| {
        let setting = setting.as_object()?;
        let place = setting.get("order").and_then(as_number);
        Some((place.unwrap_or(0.0), key, setting))
    });
    let mut all: Vec<_> = all.collect();
    // Those in one place stay as they were written.
    all.sort_by(|(a, ..), (b, ..)| a.total_cmp(b));
    let mut files = 0;
    let mut found = vec![];
    for (_, key, written) in all {
        let kind = written.get("type").and_then(Value::as_str);
        let kind = kind.unwrap_or_default().trim().to_lowercase();
        if matches!(&*kind, "file" | "directory" | "scenetexture") {
            files += 1;
            continue;
        }
        let named = !key.trim().is_empty() && key.chars().count() <= MAX_LABEL;
        if !named || found.len() == MAX_SETTINGS {
            continue;
        }
        let value = preset.get(key).filter(|value| !value.is_null());
        let value = value.or_else(|| written.get("value"));
        let value = value.unwrap_or(&Value::Null);
        let Some((what, default, known)) = what(&kind, written, value, &words) else {
            continue;
        };
        let mut label = label(&text(written, "text"), &words);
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
            known,
            condition: text(written, "condition"),
        });
    }
    (found, files)
}

/// Its maker's words in English, ready for the page. Each is only looked at once,
/// however many settings have it.
fn words_of(project: &Map<String, Value>) -> Words<'_> {
    let all = project.get("general").and_then(|g| g.get("localization"));
    let all = all.and_then(|all| all.get("en-us")?.as_object());
    let all = all.into_iter().flatten();
    let all = all.filter_map(|(name, word)| {
        let (word, whole) = beginning(word.as_str()?);
        Some((name.as_str(), cleaned(&without_html(word, whole))))
    });
    all.collect()
}

/// What it is, its value at first, and whether that is `known`. None if it is
/// nothing that can be set.
fn what(
    kind: &str,
    written: &Map<String, Value>,
    value: &Value,
    words: &Words,
) -> Option<(What, Value, bool)> {
    let kind = match kind {
        "" => guessed(written, value),
        kind => kind,
    };
    Some(match kind {
        "bool" => {
            let on = as_switch(value);
            (What::Switch, json!(on.unwrap_or(false)), on.is_some())
        }
        "slider" => slider(written, value),
        "color" => {
            // As makers should write it, so that the player surely reads the same.
            let part = |n: &str| n.parse().is_ok_and(|n: f64| (0.0..=1.0).contains(&n));
            let usual = |text: &str| text.split_whitespace().all(part);
            let color = as_color(value);
            let known = color.is_some() && value.as_str().is_some_and(usual);
            (What::Color, json!(as_hex(color.unwrap_or_default())), known)
        }
        "combo" => list(written, value, words)?,
        "textinput" => {
            let all = plain(value);
            let all = all.as_str();
            let mut rest = all.unwrap_or_default().chars();
            let text: String = rest.by_ref().take(MAX_TEXT).collect();
            let known = all.is_some() && rest.next().is_none();
            (What::Text, json!(text), known)
        }
        "text" | "group" => (What::Heading, Value::Null, true),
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

fn slider(written: &Map<String, Value>, value: &Value) -> (What, Value, bool) {
    let given = |key: &str| written.get(key).and_then(as_number);
    let (min, max) = (given("min").unwrap_or(0.0), given("max").unwrap_or(100.0));
    let (min, max) = (min.min(max), min.max(max));
    let first = as_number(value);
    let default = first.unwrap_or(min);
    // What it is at first must be possible.
    let (min, max) = (min.min(default), max.max(default));
    let fine = written.get("fraction").and_then(as_switch) == Some(true)
        || [min, max, default].iter().any(|n| n.fract() != 0.0);
    let usable = |step: &f64| *step > 0.0 && *step <= max - min;
    let step = match given("step").filter(usable) {
        Some(step) => step,
        None if fine => {
            let digits = given("precision").unwrap_or(2.0).clamp(1.0, 6.0);
            0.1_f64.powi(digits as i32)
        }
        None => 1.0,
    };
    let short = (step * 1e6).round().max(1.0) / 1e6;
    let step = if short.is_finite() { short } else { step };
    let what = What::Slider { min, max, step };
    (what, number(default), first.is_some())
}

fn list(written: &Map<String, Value>, value: &Value, words: &Words) -> Option<(What, Value, bool)> {
    let usable = |value: &Value| plain(value).as_str().is_some_and(is_text);
    let all = written.get("options").and_then(Value::as_array);
    let mut all = all.into_iter().flatten().filter_map(|option| {
        let (value, name) = match option {
            Value::Object(option) => (option.get("value")?, text(option, "label")),
            option => (option, String::new()),
        };
        usable(value).then_some((value, name))
    });
    let choosable = |(value, name): (&Value, String)| {
        let mut label = label(&name, words);
        if label.is_empty() {
            label = cleaned(plain(value).as_str().unwrap_or_default());
        }
        let value = value.clone();
        Choosable { label, value }
    };
    let mut options: Vec<_> = all.by_ref().take(MAX_OPTIONS).map(choosable).collect();
    let first = plain(&options.first()?.value);
    let wanted = plain(value);
    let Some(own) = wanted.as_str().filter(|_| usable(value)) else {
        return Some((What::List(options), first, false));
    };
    // The player doesn't tell upper case from lower case here.
    let is_it = |value: &Value| {
        let value = plain(value);
        value.as_str().is_some_and(|v| v.eq_ignore_ascii_case(own))
    };
    if let Some(option) = options.iter().find(|option| is_it(&option.value)) {
        let default = plain(&option.value);
        return Some((What::List(options), default, true));
    }
    // It lies behind those, or isn't an option at all. It must be among them.
    let behind = all.find(|(value, _)| is_it(value));
    let last = choosable(behind.unwrap_or((value, String::new())));
    let default = plain(&last.value);
    options.truncate(MAX_OPTIONS - 1);
    options.push(last);
    Some((What::List(options), default, true))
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

/// None if it is neither yes nor no.
fn as_switch(value: &Value) -> Option<bool> {
    let word = value.as_str().map(|text| text.trim().to_lowercase());
    match word.as_deref() {
        Some("true" | "yes" | "on") => Some(true),
        Some("false") => Some(false),
        _ => value.as_bool().or(as_number(value).map(|n| n != 0.0)),
    }
}

/// Red, green and blue up to 1, or whole ones up to 255. They are numbers, or a
/// text of those, or `#rrggbb` or `#rgb`.
fn as_color(value: &Value) -> Option<[f64; 3]> {
    let parts: Option<Vec<f64>> = match value {
        Value::Array(parts) => parts.iter().map(as_number).collect(),
        Value::String(text) => match text.trim().as_bytes() {
            [b'#', r, g, b] => {
                let double = |&c: &u8| [char::from(c); 2];
                let digits = [r, g, b].into_iter().flat_map(double);
                return hex(&format!("#{}", digits.collect::<String>()));
            }
            [b'#', ..] => return hex(text.trim()),
            _ => {
                let finite = |n: &f64| n.is_finite();
                let text = text.replace(',', " ");
                let parts = text.split_whitespace();
                parts.map(|n| n.parse().ok().filter(finite)).collect()
            }
        },
        _ => None,
    };
    // Some have a fourth one, for what shines through.
    let color = match parts?[..] {
        [r, g, b] | [r, g, b, _] => [r, g, b],
        _ => return None,
    };
    let up_to_255 = color.iter().all(|n| n.fract() == 0.0) && color.iter().any(|n| *n > 1.0);
    let most = if up_to_255 { 255.0 } else { 1.0 };
    Some(color.map(|n| (n / most).clamp(0.0, 1.0)))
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
fn label(written: &str, words: &Words) -> String {
    if let Some(word) = words.get(written) {
        return word.clone();
    }
    let (text, whole) = beginning(written);
    cleaned(&engines_own(text).unwrap_or_else(|| without_html(text, whole)))
}

/// Wallpaper Engine has names for its own texts, such as `ui_rain_color`, which
/// only it can look up. The name says what it is about.
fn engines_own(name: &str) -> Option<String> {
    let parts: Vec<_> = name.split('_').collect();
    let about = match &parts[..] {
        // Where in Wallpaper Engine it stands.
        ["ui", "browse", "properties", about @ ..] if !about.is_empty() => about,
        ["ui", about @ ..] if !about.is_empty() => about,
        _ => return None,
    };
    let about = about.join(" ");
    let mut letters = about.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    Some(first.chain(letters).collect())
}

/// As much of a text as is looked at, and whether that is all of it. More than a
/// label can have, as there may be HTML in it.
fn beginning(text: &str) -> (&str, bool) {
    match text.char_indices().nth(MAX_WRITTEN) {
        Some((end, _)) => (&text[..end], false),
        None => (text, true),
    }
}

/// In one line, and not too long.
fn cleaned(text: &str) -> String {
    let words = text.split(|c: char| c.is_whitespace() || c.is_control());
    let words: Vec<_> = words.filter(|word| !word.is_empty()).collect();
    let line = words.join(" ");
    line.chars().take(MAX_LABEL).collect()
}

/// `whole`: false if the text goes on. Then what is last may have lost its end.
fn without_html(text: &str, whole: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    // Nothing is searched twice: once there is no `>`, there is none later either.
    let mut tags_end = true;
    while let Some(at) = rest.find(['<', '&']) {
        out.push_str(&rest[..at]);
        let (sign, inner) = rest[at..].split_at(1);
        rest = inner;
        if sign == "&" {
            let name = inner.bytes().take(MAX_NAME).position(|b| b == b';');
            if let Some((c, end)) = name.and_then(|end| Some((character(&inner[..end])?, end))) {
                out.push(c);
                rest = &inner[end + 1..];
                continue;
            }
            if !whole && inner.len() < MAX_NAME {
                return out;
            }
        } else if tags_end
            && inner.starts_with(|c: char| c.is_ascii_alphabetic() || "/!".contains(c))
        {
            if let Some(end) = inner.find('>') {
                out.push(' ');
                rest = &inner[end + 1..];
                continue;
            }
            if !whole {
                return out;
            }
            tags_end = false;
        } else if !whole && inner.is_empty() {
            return out;
        }
        out.push_str(sign);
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
    use std::time::{Duration, Instant};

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
            "schemecolor": {"order": 2, "text": "Scheme color",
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
                json!({"type": "bool", "value": "yes"}),
                json!(["switch", true]),
            ),
            (
                json!({"type": "bool", "value": " On "}),
                json!(["switch", true]),
            ),
            (
                json!({"type": "bool", "value": "off"}),
                json!(["switch", false]),
            ),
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
                json!({"type": "color", "value": "-1 1.5 0"}),
                json!(["color", "#00ff00"]),
            ),
            (
                json!({"type": "color", "value": "1 1 1 inf"}),
                json!(["color", "#000000"]),
            ),
            (
                json!({"type": "slider", "value": "NaN", "max": "inf"}),
                json!(["slider", 0]),
            ),
            (
                json!({"type": "slider", "value": "-inf"}),
                json!(["slider", 0]),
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
            (json!({"type": "slider", "step": 1e305}), json!([0, 100, 1])),
            (
                json!({"type": "slider", "step": 1e305, "max": 1e306}),
                json!([0, 1e306, 1e305]),
            ),
            (
                json!({"type": "slider", "step": 1e-9}),
                json!([0, 100, 0.000001]),
            ),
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

    /// Texts of megabytes, as a project may have them. The time is for a slow PC
    /// without optimization; what looks through the rest again for each character
    /// would take minutes.
    #[test]
    fn long_texts_do_not_take_long() {
        let limit = Duration::from_secs(10);
        let own_of = |properties: &Value, word: &str| {
            let general = json!({"properties": properties,
                "localization": {"en-us": {"word": word}}});
            let begin = Instant::now();
            let all = Disk::new().item("1", "scene", "scene.pkg", &general);
            let own = own(&all, &Look::default());
            assert!(begin.elapsed() < limit, "{:?}", begin.elapsed());
            own
        };
        for part in ["&", "<", "<a", "&#1", "a_", " "] {
            let long = part.repeat((3 << 20) / part.len());
            let own = own_of(&json!({"a": {"type": "bool", "text": long}}), "");
            assert!(own[0]["label"].as_str().unwrap().chars().count() <= 200);

            // Wherever a text can be.
            let long = &long[..300_000];
            let own = own_of(
                &json!({
                    "a": {"type": "bool", "text": "word", "condition": long},
                    "b": {"type": "bool", "text": format!("ui_{long}"), "order": long},
                    "c": {"type": "combo", "value": long, "options": [
                        {"label": long, "value": 1}, {"label": "x", "value": long}]},
                    "d": {"type": "color", "value": long, "order": long},
                    "e": {"type": "textinput", "value": long},
                    long: {"type": "bool"},
                }),
                long,
            );
            assert_eq!(own.len(), 5, "{part}");
        }

        // One long text that many use: as a translation, and in conditions.
        let word = "<b>&amp;".repeat(1 << 17);
        let mut many = Map::new();
        for n in 0..50_000 {
            let heading = json!({"type": "text", "text": "word"});
            many.insert(format!("a{n}"), heading);
        }
        let empty = "<b>".repeat(1 << 18);
        let options: Vec<_> = (0..200)
            .map(|n| json!(format!("{}{n}", "x".repeat(990))))
            .collect();
        let mut conditions = Map::new();
        let list = json!({"type": "combo", "options": options, "value": options[199]});
        conditions.insert("a".into(), list);
        for n in 0..199 {
            let condition = "a.value==1||".repeat(80) + "a.value==2";
            let setting = json!({"type": "bool", "condition": condition});
            conditions.insert(format!("b{n}"), setting);
        }
        for (properties, word, count) in [
            (Value::Object(many.clone()), &empty, 0),
            (many.into(), &word, 200),
            (conditions.into(), &word, 200),
        ] {
            assert_eq!(own_of(&properties, word).len(), count);
        }
    }

    #[test]
    fn a_first_value_that_can_not_be_read_is_no_choice() {
        for (written, value, for_player) in [
            (
                json!({"type": "color", "value": "red"}),
                "#000000",
                json!("0 0 0"),
            ),
            (json!({"type": "color"}), "#000000", json!("0 0 0")),
            (
                json!({"type": "color", "value": "#f80"}),
                "#ff8800",
                json!("1 0.5333 0"),
            ),
            (
                json!({"type": "color", "value": "128 128 128"}),
                "#808080",
                json!("0.502 0.502 0.502"),
            ),
            (
                json!({"type": "color", "value": "2 0.5 0"}),
                "#ff8000",
                json!("1 0.502 0"),
            ),
            (
                json!({"type": "color", "value": [1, 0, 0]}),
                "#ff0000",
                json!("1 0 0"),
            ),
            (
                json!({"type": "combo", "options": [{"value": 1}, {"value": 2}]}),
                "1",
                json!(1),
            ),
        ] {
            let all = Disk::new().page(&json!({ "a": written }));
            let first = own(&all, &Look::default());
            assert_eq!(first[0]["value"], value, "{written}");
            // Chosen, it is passed on, though it looks like the first one.
            let look = changed(&all, &json!({"own": {"a": value}})).unwrap();
            let file = file(&all, &look);
            let own = file["wallpaper_properties"]
                .as_object()
                .unwrap()
                .values()
                .next();
            assert_eq!(own, Some(&json!({ "a": for_player })), "{written}");
            assert_eq!(all.file(&Look::default(), false), "{}");
        }
        for (written, value) in [
            (json!({"type": "bool"}), json!(false)),
            (json!({"type": "bool", "value": "maybe"}), json!(false)),
            (json!({"type": "slider", "value": "much"}), json!(0)),
            (
                json!({"type": "textinput", "value": "x".repeat(1001)}),
                json!("x".repeat(1000)),
            ),
        ] {
            let all = Disk::new().page(&json!({ "a": written }));
            let look = changed(&all, &json!({"own": {"a": value}})).unwrap();
            assert!(!look.is_empty(), "{written}");
            assert!(all.file(&look, false).contains(r#"{"a":"#), "{written}");
        }
        for written in [
            json!({"type": "color", "value": "1 0.5 0"}),
            json!({"type": "bool", "value": "true"}),
            json!({"type": "bool", "value": "yes"}),
            json!({"type": "slider", "value": 5}),
            json!({"type": "combo", "value": "a", "options": ["b", "A"]}),
            json!({"type": "textinput", "value": ""}),
        ] {
            let all = Disk::new().page(&json!({ "a": written }));
            let value = own(&all, &Look::default())[0]["value"].clone();
            let look = changed(&all, &json!({"own": {"a": value}})).unwrap();
            assert!(look.is_empty(), "{written}");
        }
    }

    /// Where old scenes have them.
    #[test]
    fn a_scenes_settings_may_be_at_the_top_of_its_project() {
        let disk = Disk::new();
        let own_of = |kind: &str, file: &str, general: Value| {
            disk.put(&format!("{kind}/{file}"), "x");
            let old = json!({"old": {"type": "bool"}});
            let project =
                json!({"type": kind, "file": file, "properties": old, "general": general});
            let project = disk.put(&format!("{kind}/project.json"), &project.to_string());
            let item = disk.look_at(project.parent().unwrap());
            let own = own(&read(&item), &Look::default());
            assert_eq!(item.customizable, Some(!own.is_empty()));
            own.iter()
                .map(|s| s["key"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        for none in [json!(null), json!({}), json!({"properties": {}})] {
            assert_eq!(own_of("scene", "scene.pkg", none.clone()), ["old"]);
            // The player gives a page no others.
            assert_eq!(own_of("web", "index.html", none), [""; 0]);
        }
        let new = json!({"properties": {"new": {"type": "bool"}}});
        assert_eq!(own_of("scene", "scene.pkg", new), ["new"]);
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
        // The one it has at first is among them, wherever it is.
        let mut options: Vec<_> = (0..=250)
            .map(|n| json!({"label": format!("No. {n}"), "value": n}))
            .collect();
        for (value, label) in [(250, "No. 250"), (999, "999"), (199, "No. 199")] {
            let list = one(&json!({"type": "combo", "options": options, "value": value}));
            let all = list["options"].as_array().unwrap();
            assert_eq!(
                (all.len(), &list["value"]),
                (200, &json!(value.to_string()))
            );
            assert_eq!(
                all[199],
                json!({"label": label, "value": value.to_string()})
            );
        }
        options.insert(0, json!({"label": "Long", "value": long}));
        let list = one(&json!({"type": "combo", "options": options, "value": long}));
        assert_eq!(list["options"][0]["value"], "0");
        assert_eq!(list["value"], "0");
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
            ("ui_browse_properties_éclair_size", "Éclair size"),
            ("ui_browse", "Browse"),
            ("ui_", "a"),
            ("ui", "ui"),
            ("", "a"),
            ("<br>", "a"),
        ] {
            let general = json!({"localization": words,
                "properties": {"a": {"type": "bool", "text": written}}});
            let all = Disk::new().item("1", "scene", "scene.pkg", &general);
            assert_eq!(own(&all, &Look::default())[0]["label"], wanted, "{written}");
        }
    }

    /// Some have pictures and links in there.
    #[test]
    fn a_label_is_cut_before_its_html_is_read() {
        let long = "x".repeat(9000);
        for (written, wanted) in [
            (
                format!("Rain<img src='{long}'> and snow"),
                "Rain".to_string(),
            ),
            (
                format!("<a href='{}'>Rain</a>", &long[..3000]),
                "Rain".into(),
            ),
            (format!("Rain{}&amp;", "<b>".repeat(1332)), "Rain".into()),
            (format!("Rain{}&amp;", "<b>".repeat(1331)), "Rain".into()),
            (format!("Rain{}&", "<br>".repeat(998)), "Rain &".into()),
            (
                format!("Rain <b{}", &long[..300]),
                format!("Rain <b{}", &long[..193]),
            ),
        ] {
            assert_eq!(label(&written, &Words::new()), wanted);
        }
    }

    #[test]
    fn a_setting_is_only_there_when_it_applies() {
        let now = |key: &str| match key {
            "on" => Some(json!(true)),
            "off" => Some(json!(false)),
            "size" => Some(json!(10)),
            "style" => Some(json!("2")),
            "ten" => Some(json!("10")),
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
            // As JavaScript has it: texts go by letters, and an empty one is 0.
            ("ten.value < '9'", true),
            ("ten.value < 9", false),
            ("'' == 0", true),
            ("'' == 1", false),
            ("'x' < 1", false),
            ("é", true),
        ] {
            assert_eq!(applies(condition, &now), wanted, "{condition}");
        }
        for deep in ["(", "!", "-"] {
            assert!(applies(&(deep.repeat(900) + "off.value"), &now));
        }
        // Nor one that is too long.
        let long = |spaces: usize| " ".repeat(spaces) + "off.value";
        assert!(!applies(&long(MAX_CONDITION - 9), &now));
        assert!(applies(&long(MAX_CONDITION - 8), &now));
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
        // As its maker writes the values, not as the page has them.
        let all = Disk::new().page(&json!({
            "style": {"type": "combo", "value": 1, "options": [1]},
            "color": {"type": "color", "value": "1 0 0"},
            "a": {"type": "bool", "condition": "style.value === 1 && color.value == '1 0 0'"},
            "b": {"type": "bool", "condition": "style.value === '1' || color.value == '#ff0000'"},
        }));
        let own = own(&all, &Look::default());
        assert_eq!(
            (&own[2]["shown"], &own[3]["shown"]),
            (&json!(true), &json!(false))
        );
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
            "wallpaper_properties": {&key: {"rain": true, "size": 7, "color": "1 0.502 0", "style": 2, "name": ""}},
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
                // Steam has pictures that call themselves videos.
                disk.item("5", "video", "a.png", &general),
                still.clone(),
                flips.clone(),
                "--scale center",
                "/5/a.png",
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
        // Each way to fit it has the player's own word, and Live2D begins with another.
        let scene = disk.item("1", "scene", "scene.pkg", &general);
        let live2d = disk.item("4", "live2d", "a.model3.json", &general);
        for (one, fit, word) in [
            (&scene, "fit", Some("contain")),
            (&scene, "stretch", Some("stretch")),
            (&scene, "fill", None),
            (&live2d, "fill", Some("cover")),
            (&live2d, "fit", None),
        ] {
            let look = changed(one, &json!({"picture": {"fit": fit}})).unwrap();
            let file = file(one, &look);
            let there = file["wallpaper_display"].as_object();
            let there = there.and_then(|all| all.values().next()?["alignment"].as_str());
            assert_eq!(there, word, "{fit}");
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
            (r" C:\Items/ ", "c:/items"),
        ] {
            assert_eq!(known_as(Path::new(path)), key);
        }
    }
}
