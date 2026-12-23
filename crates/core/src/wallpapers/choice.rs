//! What the user has picked: which wallpaper for which monitor, and how it is
//! played. Saved in settings.json.

use crate::settings::{Settings, Shared};
use crate::store::SETTINGS;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Its key in the settings.
const WALLPAPERS: &str = "wallpapers";

#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    /// Files the user added.
    pub own: Vec<PathBuf>,
    /// The wallpaper of each monitor, by the monitor's lasting id.
    pub monitors: BTreeMap<String, PathBuf>,
    /// 15, 30 or 60.
    pub fps: u32,
    /// At most 100.
    pub volume: u8,
    pub muted: bool,
    /// Whether they pause during fullscreen apps.
    pub pause: bool,
    /// Whether they are shown again when the app starts.
    pub at_startup: bool,
}

impl Choice {
    pub fn saved(shared: &Shared) -> Choice {
        Choice::from_json(settings(shared).get().get(WALLPAPERS))
    }

    /// Changes it and saves that. Keys this version doesn't know stay. Reads and
    /// writes files. Fails only while the settings can't be read: what they hold
    /// would be lost.
    pub fn change(shared: &Shared, change: impl FnOnce(&mut Choice)) -> Result<(), String> {
        // From reading it to having saved it, or two changes undo each other.
        static CHANGING: Mutex<()> = Mutex::new(());
        let _lock = CHANGING.lock().unwrap_or_else(PoisonError::into_inner);
        if !can_be_read(shared) {
            return Err(format!("{SETTINGS} could not be read"));
        }
        let old = settings(shared).get().get(WALLPAPERS).cloned();
        let mut choice = Choice::from_json(old.as_ref());
        change(&mut choice);
        let mut new = old.and_then(object).unwrap_or_default();
        new.extend(object(choice.to_json()).unwrap_or_default());
        let partial = Map::from_iter([(WALLPAPERS.to_string(), Value::Object(new))]);
        shared.update_settings(&partial);
        Ok(())
    }

    /// Whether it has picks that are not for the next start of the app.
    fn is_over(&self) -> bool {
        !self.at_startup && !self.monitors.is_empty()
    }

    /// The user may have edited it: what is no good becomes the default.
    fn from_json(saved: Option<&Value>) -> Choice {
        let field = |key: &str| saved.and_then(|s| s.get(key));
        let flag = |key: &str| field(key).and_then(Value::as_bool).unwrap_or(true);
        let own = field("own").and_then(Value::as_array);
        let monitors = field("monitors").and_then(Value::as_object);
        let monitors = monitors.into_iter().flatten();
        Choice {
            own: own.into_iter().flatten().filter_map(path).collect(),
            monitors: monitors
                .filter(|(id, _)| !id.trim().is_empty())
                .filter_map(|(id, saved)| Some((id.clone(), path(saved)?)))
                .collect(),
            fps: field("fps")
                .and_then(whole)
                .filter(|fps| matches!(fps, 15 | 30 | 60))
                .unwrap_or(30),
            volume: field("volume")
                .and_then(whole)
                .and_then(|volume| u8::try_from(volume).ok())
                .filter(|&volume| volume <= 100)
                .unwrap_or(50),
            muted: flag("muted"),
            pause: flag("pause"),
            at_startup: flag("atStartup"),
        }
    }

    /// As it is saved, and as the page gets it.
    pub fn to_json(&self) -> Value {
        let text = |path: &Path| json!(path.to_string_lossy());
        let monitors = self.monitors.iter();
        let monitors: Map<_, _> = monitors.map(|(id, p)| (id.clone(), text(p))).collect();
        json!({
            "own": self.own.iter().map(|p| text(p)).collect::<Vec<_>>(),
            "monitors": monitors,
            "fps": self.fps,
            "volume": self.volume,
            "muted": self.muted,
            "pause": self.pause,
            "atStartup": self.at_startup,
        })
    }
}

/// When the app starts: forgets what was shown the last time, unless it is to be
/// shown again. If the settings can't be read now, that is done as soon as they
/// are: see `Settings::save`.
pub(super) fn begin(shared: &Shared) {
    if can_be_read(shared) && Choice::saved(shared).is_over() {
        // Fails only if they can't be read.
        let _ = Choice::change(shared, |choice| choice.monitors.clear());
    }
}

/// The same with these settings, which are just being read.
pub(crate) fn forget_unless_wanted(settings: &mut Map<String, Value>) {
    if Choice::from_json(settings.get(WALLPAPERS)).is_over() {
        settings[WALLPAPERS]["monitors"] = json!({});
    }
}

/// Tries it once more if it hasn't worked yet.
fn can_be_read(shared: &Shared) -> bool {
    if settings(shared).unread() {
        shared.save_settings(); // reads them first
    }
    !settings(shared).unread()
}

fn settings(shared: &Shared) -> MutexGuard<'_, Settings> {
    shared
        .settings
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

fn object(v: Value) -> Option<Map<String, Value>> {
    match v {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

fn path(v: &Value) -> Option<PathBuf> {
    let path = v.as_str().filter(|path| !path.trim().is_empty());
    path.map(PathBuf::from)
}

fn whole(v: &Value) -> Option<u32> {
    let n = v.as_f64().filter(|n| n.fract() == 0.0)?;
    (0.0..=f64::from(u32::MAX)).contains(&n).then_some(n as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::test_dir::TestDir;

    fn saved_as(wallpapers: Value) -> Choice {
        let d = TestDir::new();
        let settings = json!({ "wallpapers": wallpapers });
        d.put(SETTINGS, &settings.to_string());
        Choice::saved(&Shared::new(d.0.dir.clone()))
    }

    #[test]
    fn bad_values_in_the_settings_become_the_defaults() {
        let defaults = Choice {
            own: vec![],
            monitors: BTreeMap::new(),
            fps: 30,
            volume: 50,
            muted: true,
            pause: true,
            at_startup: true,
        };
        let d = TestDir::new();
        assert_eq!(Choice::saved(&Shared::new(d.0.dir.clone())), defaults);
        for none in [json!(null), json!([1]), json!("x"), json!({})] {
            assert_eq!(saved_as(none), defaults);
        }

        let good = json!({
            "own": ["a.mp4", "b.png"], "monitors": {"m": "a.mp4"}, "fps": 60,
            "volume": 0, "muted": false, "pause": false, "atStartup": false
        });
        let choice = Choice {
            own: vec!["a.mp4".into(), "b.png".into()],
            monitors: [("m".to_string(), "a.mp4".into())].into(),
            fps: 60,
            volume: 0,
            muted: false,
            pause: false,
            at_startup: false,
        };
        assert_eq!(saved_as(good.clone()), choice);
        assert_eq!(choice.to_json(), good);

        // Only the bad one falls back.
        let with = |key: &str, value: &Value| {
            let mut settings = good.clone();
            settings[key] = value.clone();
            saved_as(settings)
        };
        for bad in [json!(29), json!(0), json!(-30), json!("60"), json!(null)] {
            let want = Choice {
                fps: 30,
                ..choice.clone()
            };
            assert_eq!(with("fps", &bad), want, "{bad}");
        }
        for bad in [json!(101), json!(-1), json!(0.5), json!("9"), json!([])] {
            let want = Choice {
                volume: 50,
                ..choice.clone()
            };
            assert_eq!(with("volume", &bad), want, "{bad}");
        }
        for bad in [json!(0), json!("false"), json!(null)] {
            assert!(with("muted", &bad).muted, "{bad}");
            assert!(with("pause", &bad).pause, "{bad}");
            assert!(with("atStartup", &bad).at_startup, "{bad}");
        }
        for bad in [json!("a.mp4"), json!({"a": "b"}), json!(["", " ", 7, null])] {
            assert_eq!(with("own", &bad).own, Vec::<PathBuf>::new(), "{bad}");
        }
        let some = with("own", &json!([1, "a.mp4", ""]));
        assert_eq!(
            some,
            Choice {
                own: vec!["a.mp4".into()],
                ..choice.clone()
            }
        );
        let some = with("monitors", &json!({"": "x", "a": "", "b": 3, "m": "a.mp4"}));
        assert_eq!(some, choice);
        assert!(with("monitors", &json!(["a.mp4"])).monitors.is_empty());
    }

    #[test]
    fn a_change_keeps_the_keys_it_does_not_know() {
        let d = TestDir::new();
        d.put(
            SETTINGS,
            r#"{"theme":"light","wallpapers":{"later":{"b":1},"fps":60,"volume":"loud"}}"#,
        );
        let shared = Shared::new(d.0.dir.clone());
        Choice::change(&shared, |c| c.muted = false).unwrap();
        let file = d.0.read(SETTINGS);
        assert_eq!(file["theme"], "light");
        assert_eq!(file["wallpapers"]["later"], json!({"b": 1}));
        assert_eq!(file["wallpapers"]["fps"], 60);
        assert_eq!(file["wallpapers"]["volume"], 50);
        assert_eq!(file["wallpapers"]["muted"], false);
        assert_eq!(Choice::saved(&Shared::new(d.0.dir.clone())).fps, 60);
    }

    #[test]
    fn changes_at_once_do_not_undo_each_other() {
        let d = TestDir::new();
        let shared = Shared::new(d.0.dir.clone());
        std::thread::scope(|s| {
            for n in 0..8 {
                let shared = &shared;
                s.spawn(move || {
                    Choice::change(shared, |c| c.own.push(format!("{n}.mp4").into())).unwrap();
                });
            }
        });
        assert_eq!(Choice::saved(&shared).own.len(), 8);
    }

    /// Or the few known ones would replace all that are in the file.
    #[test]
    fn settings_that_could_not_be_read_are_not_replaced() {
        let d = TestDir::new();
        d.block(SETTINGS);
        let shared = Shared::new(d.0.dir.clone());
        assert!(Choice::change(&shared, |c| c.fps = 60).is_err());
        assert_eq!(Choice::saved(&shared).fps, 30);

        d.unblock(SETTINGS, r#"{"wallpapers":{"own":["a.mp4"]}}"#);
        Choice::change(&shared, |c| c.fps = 60).unwrap();
        let file = d.0.read(SETTINGS);
        assert_eq!(file["wallpapers"]["own"], json!(["a.mp4"]));
        assert_eq!(file["wallpapers"]["fps"], 60);
    }
}
