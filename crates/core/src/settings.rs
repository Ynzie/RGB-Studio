//! App settings, and the state every part of the app shares.

use crate::store::{Store, SETTINGS};
use serde_json::{json, Map, Value};
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::broadcast;

/// The whole of settings.json. Kept as a map so that keys this version doesn't
/// know about are saved back untouched.
#[derive(Debug, Clone)]
pub struct Settings {
    map: Map<String, Value>,
}

impl Settings {
    /// The saved settings over the defaults, after the one-time fixes.
    pub fn load(s: &Store) -> Self {
        let mut map = object(json!({
            "dramGapMs": 33,      // RAM refresh (SMBus write gap) - 30 fps
            "gpuKeepAliveMin": 0, // forced GPU Direct-mode re-apply interval; 0 = off
            "autoStart": true,    // start (hidden in tray) when Windows logs in
            "theme": "dark",      // 'dark' | 'light'
            "accent": "#7c5cff",
            // 'live' (per LED, in sync, 30 fps) | 'smooth' (the cooler's own animation)
            "krakenRingMode": "live",
            "krakenRingFps": 5,
        }));
        map.extend(s.read(SETTINGS));
        // GPU keep-alive has no switch in the UI any more (the 2-minute check
        // re-applies Direct mode only when a card actually drops out of it).
        map.insert("gpuKeepAliveMin".into(), json!(0));
        let mut settings = Settings { map };
        if settings.apply_fixes() {
            if let Err(e) = settings.save(s) {
                s.log(&format!("could not save settings: {e}"));
            }
        }
        settings
    }

    /// Moves settings from older versions on, each step once. True if anything
    /// changed.
    fn apply_fixes(&mut self) -> bool {
        let mut changed = false;
        // Per-LED streaming froze on this cooler's firmware, so the one-color
        // stream became the default once.
        if self.first_time("ringModeFix1") {
            changed = true;
            if self.map["krakenRingMode"] != "firmware" {
                self.map.insert("krakenRingMode".into(), json!("color"));
            }
        }
        if self.first_time("ringModeFix2") {
            changed = true;
            self.map.insert("krakenRingMode".into(), json!("smooth"));
        }
        // Live frames now work: back to in-sync by default.
        if self.first_time("ringModeFix3") {
            changed = true;
            self.map.insert("krakenRingMode".into(), json!("live"));
        }
        // The ring froze at 15 fps (the cooler drops frames sent that fast and
        // only shows the odd one). Move anyone still on a fast setting to 5.
        if self.first_time("ringFpsFix1") {
            changed = true;
            if !js_number(&self.map["krakenRingFps"]).is_some_and(|fps| fps <= 5.0) {
                self.map.insert("krakenRingFps".into(), json!(5));
            }
        }
        changed
    }

    /// Marks a fix as done. True if it wasn't yet.
    fn first_time(&mut self, flag: &str) -> bool {
        if self.map.get(flag).is_some_and(truthy) {
            return false;
        }
        self.map.insert(flag.into(), json!(true));
        true
    }

    pub fn get(&self) -> &Map<String, Value> {
        &self.map
    }

    /// Lays `partial` over the settings and returns what they were before.
    pub fn merge(&mut self, partial: &Map<String, Value>) -> Map<String, Value> {
        let previous = self.map.clone();
        self.map
            .extend(partial.iter().map(|(k, v)| (k.clone(), v.clone())));
        previous
    }

    pub fn dram_gap_ms(&self) -> u64 {
        self.map
            .get("dramGapMs")
            .and_then(js_number)
            .map_or(33, |ms| ms.round() as u64)
    }

    pub fn ring_live(&self) -> bool {
        self.map.get("krakenRingMode").is_some_and(|m| m == "live")
    }

    pub fn auto_start(&self) -> bool {
        self.map.get("autoStart") != Some(&Value::Bool(false))
    }

    fn save(&self, s: &Store) -> io::Result<()> {
        s.write(SETTINGS, &Value::Object(self.map.clone()))
    }
}

/// Something the page should hear about.
#[derive(Debug, Clone)]
pub struct UiEvent {
    pub name: &'static str,
    pub payload: Value,
}

/// The one owner of the data folder, the settings and the events.
pub struct Shared {
    pub store: Store,
    pub settings: Mutex<Settings>,
    pub events: broadcast::Sender<UiEvent>,
}

impl Shared {
    pub fn new(dir: PathBuf) -> Arc<Shared> {
        let store = Store { dir };
        let settings = Mutex::new(Settings::load(&store));
        let (events, _) = broadcast::channel(64);
        Arc::new(Shared {
            store,
            settings,
            events,
        })
    }

    pub fn emit(&self, name: &'static str, payload: Value) {
        // Fails only when nothing is listening, such as with the window closed.
        let _ = self.events.send(UiEvent { name, payload });
    }

    /// Merges and saves under one lock, so that two callers can't undo each
    /// other's change. Returns the previous settings.
    pub fn update_settings(&self, partial: &Map<String, Value>) -> Map<String, Value> {
        let (previous, saved) = {
            let mut settings = self.settings.lock().unwrap_or_else(PoisonError::into_inner);
            let previous = settings.merge(partial);
            (previous, settings.save(&self.store))
        };
        if let Err(e) = saved {
            self.store.log(&format!("could not save settings: {e}"));
        }
        previous
    }
}

fn object(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

/// Whether JavaScript would take the value as true.
pub(crate) fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// The number JavaScript would compare the value as, if it is one. Settings may
/// have been edited by hand, or saved by the page as text.
pub(crate) fn js_number(v: &Value) -> Option<f64> {
    match v {
        Value::Null => Some(0.0),
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        Value::Number(n) => n.as_f64(),
        Value::String(s) if s.trim().is_empty() => Some(0.0),
        Value::String(s) => s.trim().parse().ok().filter(|n: &f64| !n.is_nan()),
        Value::Array(_) | Value::Object(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::test_dir::TestDir;
    use serde_json::json;

    fn partial(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn defaults_match_v111() {
        let d = TestDir::new();
        let s = Settings::load(&d.0);
        assert_eq!(
            Value::Object(s.get().clone()),
            json!({
                "dramGapMs": 33, "gpuKeepAliveMin": 0, "autoStart": true,
                "theme": "dark", "accent": "#7c5cff",
                "krakenRingMode": "live", "krakenRingFps": 5,
                "ringModeFix1": true, "ringModeFix2": true, "ringModeFix3": true,
                "ringFpsFix1": true
            })
        );
        assert_eq!(s.dram_gap_ms(), 33);
        assert!(s.ring_live());
        assert!(s.auto_start());
    }

    #[test]
    fn unknown_settings_survive_a_save() {
        let d = TestDir::new();
        d.put(
            SETTINGS,
            r#"{"zzz":{"b":1,"a":2},"theme":"light","mine":null}"#,
        );
        let shared = Shared::new(d.0.dir.clone());
        shared.update_settings(&partial(json!({"accent": "#000000"})));
        let saved = d.0.read(SETTINGS);
        assert_eq!(saved["zzz"].to_string(), r#"{"b":1,"a":2}"#);
        assert_eq!(saved["mine"], Value::Null);
        assert_eq!(saved["theme"], "light");
        assert_eq!(saved["accent"], "#000000");
    }

    #[test]
    fn ring_mode_fixes_run_once() {
        let d = TestDir::new();
        d.put(
            SETTINGS,
            r#"{"krakenRingMode":"firmware","krakenRingFps":15}"#,
        );
        let s = Settings::load(&d.0);
        assert_eq!(s.get()["krakenRingMode"], "live");
        assert_eq!(s.get()["krakenRingFps"], 5);
        let saved = d.0.read(SETTINGS);
        assert_eq!(saved["ringModeFix3"], true);
        assert_eq!(saved["krakenRingMode"], "live");

        let shared = Shared::new(d.0.dir.clone());
        shared.update_settings(&partial(
            json!({"krakenRingMode": "smooth", "krakenRingFps": 15}),
        ));
        let again = Settings::load(&d.0);
        assert_eq!(again.get()["krakenRingMode"], "smooth");
        assert_eq!(again.get()["krakenRingFps"], 15);
        assert!(!again.ring_live());
    }

    #[test]
    fn a_slow_ring_rate_is_left_alone() {
        let d = TestDir::new();
        d.put(SETTINGS, r#"{"krakenRingFps":2}"#);
        assert_eq!(Settings::load(&d.0).get()["krakenRingFps"], 2);
    }

    #[test]
    fn nothing_is_written_when_nothing_needs_fixing() {
        let d = TestDir::new();
        let text =
            r#"{"ringModeFix1":true,"ringModeFix2":true,"ringModeFix3":true,"ringFpsFix1":true}"#;
        d.put(SETTINGS, text);
        Settings::load(&d.0);
        assert_eq!(d.text(SETTINGS), text);
    }

    #[test]
    fn gpu_keepalive_forced_to_zero() {
        let d = TestDir::new();
        d.put(SETTINGS, r#"{"gpuKeepAliveMin":10}"#);
        assert_eq!(Settings::load(&d.0).get()["gpuKeepAliveMin"], 0);
    }

    #[test]
    fn accessors_read_values_as_javascript_did() {
        let d = TestDir::new();
        d.put(SETTINGS, r#"{"dramGapMs":"66","autoStart":0}"#);
        let mut s = Settings::load(&d.0);
        assert_eq!(s.dram_gap_ms(), 66);
        // Only a real false turns auto start off.
        assert!(s.auto_start());
        s.merge(&partial(json!({"autoStart": false})));
        assert!(!s.auto_start());
    }

    #[test]
    fn merge_returns_the_previous_values() {
        let d = TestDir::new();
        let shared = Shared::new(d.0.dir.clone());
        let prev = shared.update_settings(&partial(json!({"theme": "light", "new": 1})));
        assert_eq!(prev["theme"], "dark");
        assert!(!prev.contains_key("new"));
        assert_eq!(shared.settings.lock().unwrap().get()["new"], 1);
        assert_eq!(d.0.read(SETTINGS)["theme"], "light");
    }

    #[test]
    fn a_failed_save_is_logged() {
        let d = TestDir::new();
        let shared = Shared::new(d.0.dir.clone());
        std::fs::create_dir(d.0.dir.join("settings.json.tmp")).unwrap();
        shared.update_settings(&partial(json!({"theme": "light"})));
        assert!(d.text("app.log").contains("could not save settings"));
    }

    #[test]
    fn events_reach_subscribers() {
        let d = TestDir::new();
        let shared = Shared::new(d.0.dir.clone());
        shared.emit("nobody-listening", Value::Null);
        let mut rx = shared.events.subscribe();
        shared.emit("conn-lost", json!("gone"));
        let event = rx.try_recv().unwrap();
        assert_eq!((event.name, event.payload), ("conn-lost", json!("gone")));
    }
}
