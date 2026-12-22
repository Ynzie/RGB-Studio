//! Devices as the page sees them, what each one shows, and profiles.

use crate::openrgb::Controller;
use crate::settings::{js_number, truthy, Settings};
use crate::store::{Store, PROFILES, STATE};
use indexmap::IndexMap;
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::fmt;

/// OpenRGB devices are numbered; the ones with our own drivers have names.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DeviceId {
    Num(u32),
    Name(String),
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DeviceId::Num(n) => n.fmt(f),
            DeviceId::Name(s) => s.fmt(f),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Zone {
    pub id: usize,
    pub name: String,
    /// Where the zone's LEDs start in the device's LED list.
    pub start: usize,
    pub leds_count: usize,
    pub leds_min: u32,
    pub leds_max: u32,
    pub resizable: bool,
    /// Set for an RGBW strip, see zonefmt.json.
    pub fmt: Option<ZoneFmt>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ZoneFmt {
    pub format: String,
    /// Real LED count on the strip.
    pub physical: usize,
}

impl ZoneFmt {
    fn from_json(v: &Value) -> Option<ZoneFmt> {
        let v = v.as_object()?;
        Some(ZoneFmt {
            format: v.get("format").and_then(Value::as_str).unwrap_or("").into(),
            physical: v.get("physical").and_then(js_number).unwrap_or(0.0) as usize,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub id: DeviceId,
    pub name: String,
    /// OpenRGB's type number, or a word for our own devices.
    pub kind: Value,
    pub location: String,
    pub serial: String,
    pub led_count: usize,
    pub direct_mode: Option<usize>,
    pub zones: Vec<Zone>,
    pub kraken: bool,
    pub monsgeek: bool,
}

// By hand because which keys appear depends on the kind of device.
impl Serialize for Device {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let own = self.kraken || self.monsgeek;
        let mut m = serializer.serialize_map(None)?;
        m.serialize_entry("id", &self.id)?;
        m.serialize_entry("name", &self.name)?;
        m.serialize_entry("type", &self.kind)?;
        m.serialize_entry("location", &self.location)?;
        m.serialize_entry("serial", &self.serial)?;
        m.serialize_entry("ledCount", &self.led_count)?;
        match self.direct_mode {
            Some(mode) => m.serialize_entry("directModeIdx", &mode)?,
            None if !own => m.serialize_entry("directModeIdx", &-1)?,
            None => {}
        }
        m.serialize_entry("zones", &self.zones)?;
        if self.kraken {
            m.serialize_entry("kraken", &true)?;
        }
        if self.monsgeek {
            m.serialize_entry("monsgeek", &true)?;
        }
        m.end()
    }
}

impl Device {
    /// `i` is OpenRGB's index for the device, `fmt` all of zonefmt.json.
    pub fn from_controller(i: u32, c: &Controller, fmt: &Map<String, Value>) -> Device {
        let mut device = Device {
            id: DeviceId::Num(i),
            name: c.name.clone(),
            kind: json!(c.kind),
            location: c.location.clone(),
            serial: c.serial.clone(),
            led_count: c.led_count,
            direct_mode: c
                .modes
                .iter()
                .position(|m| m.name.to_ascii_lowercase().contains("direct")),
            zones: Vec::new(),
            kraken: false,
            monsgeek: false,
        };
        // The Kraken 2024 Elite has an OpenRGB bug where resizing its zone makes
        // it duplicate LEDs without bound. Its ring is already detected right
        // and never needs sizing, so its zones are never resizable.
        let resize_unsafe = c.name.to_ascii_lowercase().contains("kraken");
        let formats = fmt.get(&device.key());
        let mut seen = HashSet::new();
        let mut start = 0;
        for (id, z) in c.zones.iter().enumerate() {
            let zone_start = start;
            start += z.leds_count as usize;
            // OpenRGB can report zones several times right over a resize. Real
            // channels have unique names, so only the first of each is kept.
            if !seen.insert(&z.name) {
                continue;
            }
            device.zones.push(Zone {
                id,
                name: z.name.clone(),
                start: zone_start,
                leds_count: z.leds_count as usize,
                leds_min: z.leds_min,
                leds_max: z.leds_max,
                resizable: !resize_unsafe && z.leds_min != z.leds_max,
                fmt: formats
                    .and_then(|f| f.get(&z.name))
                    .and_then(ZoneFmt::from_json),
            });
        }
        device
    }

    /// What saved sizes and looks are filed under. Names alone collide when two
    /// controllers share one, so the hardware's own identity comes first.
    pub fn key(&self) -> String {
        if !self.serial.is_empty() {
            self.serial.clone()
        } else if !self.location.is_empty() {
            self.location.clone()
        } else {
            format!("{}#{}", self.name, self.id)
        }
    }
}

/// Drops a physical device listed twice, which OpenRGB can do right after a
/// resize. Goes by hardware identity, not name; with neither a serial nor a
/// location the device is kept rather than risk merging real hardware.
pub fn dedupe(list: Vec<Device>) -> Vec<Device> {
    let mut seen = HashSet::new();
    list.into_iter()
        .filter(|d| {
            let id = if d.serial.is_empty() {
                &d.location
            } else {
                &d.serial
            };
            id.is_empty() || seen.insert(id.clone())
        })
        .collect()
}

/// What one device shows. Fields of state.json this version doesn't know are
/// carried along in `extra`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "Map<String, Value>")]
pub struct DeviceState {
    pub enabled: bool,
    #[serde(rename = "effectId", skip_serializing_if = "String::is_empty")]
    pub effect_id: String,
    #[serde(skip_serializing_if = "Value::is_null")]
    pub params: Value,
    #[serde(rename = "fpsGap", skip_serializing_if = "Option::is_none")]
    pub fps_gap: Option<u64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

// Never fails: one odd entry must not lose the rest of a file.
impl From<Map<String, Value>> for DeviceState {
    fn from(mut map: Map<String, Value>) -> Self {
        DeviceState {
            enabled: map.shift_remove("enabled").is_some_and(|v| truthy(&v)),
            effect_id: match map.shift_remove("effectId") {
                Some(Value::String(s)) => s,
                _ => String::new(),
            },
            params: map.shift_remove("params").unwrap_or(Value::Null),
            fps_gap: map
                .shift_remove("fpsGap")
                .and_then(|v| js_number(&v))
                .filter(|gap| *gap > 0.0)
                .map(|gap| gap.round() as u64),
            extra: map,
        }
    }
}

/// Keyed by the device's id as text, which is what the page looks up.
pub type States = IndexMap<String, DeviceState>;

/// The order JavaScript lists an object's keys in: numbers first, ascending,
/// then the rest as they were added.
fn js_order<'a, V>(entries: impl Iterator<Item = (&'a String, V)>) -> Vec<(&'a String, V)> {
    let mut entries: Vec<_> = entries.collect();
    entries.sort_by_key(|(key, _)| match key.parse::<u32>() {
        Ok(n) if n.to_string() == **key => (0, n),
        _ => (1, 0),
    });
    entries
}

/// `base` with the keys of `over` laid on top.
fn overlaid(base: Option<&Value>, over: Option<&Map<String, Value>>) -> Value {
    let mut out = base.and_then(Value::as_object).cloned().unwrap_or_default();
    if let Some(over) = over {
        out.extend(over.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    Value::Object(out)
}

/// What a device that shows up for the first time should do: the last look
/// applied to all, or else the most common one right now - not a rainbow that
/// doesn't match anything else.
pub fn current_look(settings: &Settings, states: &States) -> DeviceState {
    let look = |effect_id: &str, params: Option<&Value>| DeviceState {
        enabled: true,
        effect_id: effect_id.into(),
        params: params
            .filter(|p| truthy(p))
            .cloned()
            .unwrap_or_else(|| json!({})),
        fps_gap: None,
        extra: Map::new(),
    };
    let last = settings.get().get("lastLook");
    if let Some(id) = last.and_then(|l| l.get("effectId")?.as_str()) {
        if !id.is_empty() {
            return look(id, last.and_then(|l| l.get("params")));
        }
    }
    let mut counts = HashMap::new();
    let mut best: Option<&DeviceState> = None;
    for (_, st) in js_order(states.iter()) {
        if st.effect_id.is_empty() {
            continue;
        }
        *counts.entry(&st.effect_id).or_insert(0) += 1;
        if best.is_none_or(|b| counts[&st.effect_id] > counts[&b.effect_id]) {
            best = Some(st);
        }
    }
    match best {
        Some(b) => look(&b.effect_id, Some(&b.params)),
        None => look(
            "rainbowWave",
            Some(&json!({"speed": 50, "brightness": 100, "scale": 50, "colors": ["#ff0000"]})),
        ),
    }
}

/// Lays the saved look of each listed device over what it shows now. `saved` is
/// state.json.
pub fn restore_states(devices: &[Device], states: &mut States, saved: &Map<String, Value>) {
    for d in devices {
        let Some(s) = saved.get(&d.key()).and_then(Value::as_object) else {
            continue;
        };
        let id = d.id.to_string();
        let mut merged = match states.get(&id).map(serde_json::to_value) {
            Some(Ok(Value::Object(current))) => current,
            _ => Map::new(),
        };
        let params = overlaid(
            merged.get("params"),
            s.get("params").and_then(Value::as_object),
        );
        merged.extend(s.iter().map(|(k, v)| (k.clone(), v.clone())));
        merged.insert("params".into(), params);
        states.insert(id, merged.into());
    }
}

/// The new state.json: what is saved, updated for the devices listed now. A
/// device that hasn't been detected yet must not lose its settings.
pub fn merge_states(devices: &[Device], states: &States, mut saved: Map<String, Value>) -> Value {
    for d in devices {
        if let Some(st) = states.get(&d.id.to_string()) {
            saved.insert(d.key(), json!(st));
        }
    }
    Value::Object(saved)
}

/// Applies an effect and/or params to every device, including saved ones that
/// aren't listed at this moment, so nothing comes back different.
pub fn apply_to_all(states: &mut States, saved: &mut Map<String, Value>, partial: &Value) {
    let effect = partial.get("effectId").and_then(Value::as_str);
    let params = partial.get("params").and_then(Value::as_object);
    for st in states.values_mut() {
        if let Some(effect) = effect {
            st.effect_id = effect.into();
        }
        if params.is_some() {
            st.params = overlaid(Some(&st.params), params);
        }
    }
    for st in saved.values_mut().filter_map(Value::as_object_mut) {
        if let Some(effect) = effect.filter(|e| !e.is_empty()) {
            st.insert("effectId".into(), json!(effect));
        }
        if params.is_some() {
            let merged = overlaid(st.get("params"), params);
            st.insert("params".into(), merged);
        }
    }
}

/// Named setups in profiles.json. They are filed by device key, not by
/// OpenRGB's index, whose order changes between launches and PCs.
pub mod profiles {
    use super::*;

    const BAD_NAME: &str = "Pick a different profile name";
    const NOT_FOUND: &str = "Profile not found";

    fn bad_name(name: &str) -> bool {
        // JavaScript's trim counts U+FEFF as space and U+0085 not.
        name.chars()
            .all(|c| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
            || name.encode_utf16().count() > 60
            || ["__proto__", "constructor", "prototype"].contains(&name)
    }

    /// Everything in profiles.json, for showing. Saving goes through
    /// `read_for_change`.
    pub fn load(store: &Store) -> Map<String, Value> {
        store.read(PROFILES)
    }

    /// A file that is going to be saved or acted on; `what` names it for the
    /// user.
    fn read_for_change(
        store: &Store,
        file: &str,
        what: &str,
    ) -> Result<Map<String, Value>, String> {
        store.try_read(file).map_err(|e| {
            store.log(&format!("could not read {file}: {e}"));
            format!(
                "Could not read {what} ({file}), so nothing was changed. \
                 Another program may be using the file; try again."
            )
        })
    }

    /// Saves what the listed devices show now. Returns all the profile names.
    pub fn save(
        store: &Store,
        name: &str,
        devices: &[Device],
        states: &States,
    ) -> Result<Vec<String>, String> {
        if bad_name(name) {
            return Err(BAD_NAME.into());
        }
        let by_key = merge_states(devices, states, Map::new());
        let mut all = read_for_change(store, PROFILES, "your saved profiles")?;
        all.insert(name.into(), json!({"version": 2, "byKey": by_key}));
        let names = js_order(all.keys().map(|k| (k, ())))
            .into_iter()
            .map(|(k, ())| k.clone())
            .collect();
        store
            .write(PROFILES, &Value::Object(all))
            .map_err(|e| e.to_string())?;
        Ok(names)
    }

    /// Puts a profile into `states` and saves it, so it survives a restart.
    pub fn apply(
        store: &Store,
        name: &str,
        devices: &[Device],
        states: &mut States,
    ) -> Result<(), String> {
        if bad_name(name) {
            return Err(NOT_FOUND.into());
        }
        let all = read_for_change(store, PROFILES, "your saved profiles")?;
        let profile = all.get(name).and_then(Value::as_object).ok_or(NOT_FOUND)?;
        // Read before anything changes: the profile is only applied if it can
        // also be saved without losing the looks of absent devices.
        let saved = read_for_change(store, STATE, "your saved lighting")?;
        let by_key = profile
            .get("byKey")
            .filter(|v| truthy(v) && profile.get("version").and_then(Value::as_f64) == Some(2.0));
        if let Some(by_key) = by_key {
            for d in devices {
                if let Some(s) = by_key.get(d.key()).and_then(Value::as_object) {
                    states.insert(d.id.to_string(), s.clone().into());
                }
            }
        } else {
            // The old format is the whole setup, filed by device index.
            *states = profile
                .iter()
                .filter_map(|(id, s)| Some((id.clone(), s.as_object()?.clone().into())))
                .collect();
        }
        let saved = merge_states(devices, states, saved);
        if let Err(e) = store.write(STATE, &saved) {
            store.log(&format!("could not save device states: {e}"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openrgb::{Mode, RawZone};
    use crate::store::test_dir::TestDir;
    use serde_json::json;

    fn zone(name: &str, min: u32, max: u32, count: u32) -> RawZone {
        RawZone {
            name: name.into(),
            leds_min: min,
            leds_max: max,
            leds_count: count,
        }
    }

    fn controller(name: &str, serial: &str, location: &str) -> Controller {
        Controller {
            kind: 0,
            name: name.into(),
            serial: serial.into(),
            location: location.into(),
            active_mode: 0,
            modes: vec![],
            zones: vec![],
            led_count: 0,
        }
    }

    fn device(i: u32, serial: &str, location: &str) -> Device {
        Device::from_controller(i, &controller("Fan", serial, location), &Map::new())
    }

    fn state(v: Value) -> DeviceState {
        serde_json::from_value(v).unwrap()
    }

    fn states(v: Value) -> States {
        serde_json::from_value(v).unwrap()
    }

    fn map(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn json_of<T: Serialize>(v: &T) -> Value {
        serde_json::to_value(v).unwrap()
    }

    fn settings(text: &str) -> Settings {
        let d = TestDir::new();
        d.put("settings.json", text);
        Settings::load(&d.0)
    }

    #[test]
    fn kraken_zones_never_resizable() {
        let mut c = controller("NZXT KRAKEN 2024 Elite", "s", "");
        c.zones = vec![zone("Ring", 0, 40, 24)];
        assert!(!Device::from_controller(0, &c, &Map::new()).zones[0].resizable);
        c.name = "NZXT Hue".into();
        assert!(Device::from_controller(0, &c, &Map::new()).zones[0].resizable);
    }

    #[test]
    fn duplicate_zone_names_keep_the_first_and_offsets() {
        let mut c = controller("Hub", "", "");
        c.zones = vec![zone("A", 0, 40, 8), zone("A", 0, 40, 8), zone("B", 4, 4, 4)];
        let d = Device::from_controller(0, &c, &Map::new());
        let got: Vec<_> = d
            .zones
            .iter()
            .map(|z| (z.id, z.name.as_str(), z.start, z.resizable))
            .collect();
        assert_eq!(got, [(0, "A", 0, true), (2, "B", 16, false)]);
    }

    #[test]
    fn zone_format_is_looked_up_by_device_key() {
        let mut c = controller("Board", "", "");
        c.zones = vec![zone("JRGB", 0, 80, 39), zone("Other", 0, 80, 0)];
        let fmt = map(json!({"Board#3": {"JRGB": {"format": "rgbw", "physical": 29}}}));
        let d = Device::from_controller(3, &c, &fmt);
        assert_eq!(
            d.zones[0].fmt,
            Some(ZoneFmt {
                format: "rgbw".into(),
                physical: 29
            })
        );
        assert_eq!(d.zones[1].fmt, None);
    }

    #[test]
    fn device_json_matches_v111() {
        let mut c = controller("MSI Board", "SN1", "HID: 1");
        c.modes = ["Static", "Direct"]
            .map(|name| Mode {
                name: name.into(),
                ..Mode::default()
            })
            .to_vec();
        c.zones = vec![zone("JRAINBOW1", 0, 240, 40), zone("Onboard", 6, 6, 6)];
        c.led_count = 46;
        let fmt = map(json!({"SN1": {"JRAINBOW1": {"format": "rgbw-rg", "physical": 30}}}));
        let d = Device::from_controller(1, &c, &fmt);
        assert_eq!(
            serde_json::to_string(&d).unwrap(),
            concat!(
                r#"{"id":1,"name":"MSI Board","type":0,"location":"HID: 1","serial":"SN1","#,
                r#""ledCount":46,"directModeIdx":1,"zones":["#,
                r#"{"id":0,"name":"JRAINBOW1","start":0,"ledsCount":40,"ledsMin":0,"ledsMax":240,"#,
                r#""resizable":true,"fmt":{"format":"rgbw-rg","physical":30}},"#,
                r#"{"id":1,"name":"Onboard","start":40,"ledsCount":6,"ledsMin":6,"ledsMax":6,"#,
                r#""resizable":false,"fmt":null}]}"#
            )
        );
        // No Direct mode is -1, as findIndex gave.
        assert_eq!(json_of(&device(0, "", ""))["directModeIdx"], -1);
    }

    #[test]
    fn special_device_json_matches_v111() {
        let ring = Device {
            id: DeviceId::Name("kraken-ring".into()),
            name: "Kraken".into(),
            kind: json!("AIO"),
            location: "kraken-usb-ring".into(),
            serial: "kraken-usb-ring".into(),
            led_count: 24,
            direct_mode: None,
            zones: vec![],
            kraken: true,
            monsgeek: false,
        };
        assert_eq!(
            serde_json::to_string(&ring).unwrap(),
            concat!(
                r#"{"id":"kraken-ring","name":"Kraken","type":"AIO","location":"kraken-usb-ring","#,
                r#""serial":"kraken-usb-ring","ledCount":24,"zones":[],"kraken":true}"#
            )
        );
        let keyboard = Device {
            kraken: false,
            monsgeek: true,
            ..ring
        };
        let v = json_of(&keyboard);
        assert_eq!(v["monsgeek"], true);
        assert!(v.get("kraken").is_none());
    }

    #[test]
    fn device_ids_are_numbers_or_names() {
        assert_eq!(json_of(&DeviceId::Num(2)), json!(2));
        let id: DeviceId = serde_json::from_value(json!("monsgeek-he")).unwrap();
        assert_eq!(id, DeviceId::Name("monsgeek-he".into()));
        assert_eq!(DeviceId::Num(2).to_string(), "2");
        assert_eq!(id.to_string(), "monsgeek-he");
    }

    #[test]
    fn dedupe_keeps_same_name_different_location() {
        let list = vec![
            device(0, "", "usb1"),
            device(1, "", "usb2"),
            device(2, "", "usb1"),
            device(3, "SN", "usb3"),
            device(4, "SN", "usb4"),
        ];
        let ids: Vec<_> = dedupe(list).iter().map(|d| d.id.to_string()).collect();
        assert_eq!(ids, ["0", "1", "3"]);
    }

    #[test]
    fn device_without_id_is_kept() {
        let list = vec![device(0, "", ""), device(1, "", "")];
        assert_eq!(dedupe(list).len(), 2);
    }

    #[test]
    fn key_prefers_serial_then_location_then_name_index() {
        assert_eq!(device(5, "SN", "usb").key(), "SN");
        assert_eq!(device(5, "", "usb").key(), "usb");
        assert_eq!(device(5, "", "").key(), "Fan#5");
    }

    #[test]
    fn device_state_keeps_unknown_fields() {
        let text = r#"{"enabled":true,"effectId":"wave","params":{"b":1,"a":2},"fpsGap":66,"later":[1],"other":null}"#;
        let st: DeviceState = serde_json::from_str(text).unwrap();
        assert_eq!(st.fps_gap, Some(66));
        assert_eq!(serde_json::to_string(&st).unwrap(), text);
    }

    #[test]
    fn odd_device_state_still_loads() {
        let st = state(json!({"fpsGap": null}));
        assert_eq!(
            (st.enabled, st.effect_id.as_str(), st.fps_gap),
            (false, "", None)
        );
        assert_eq!(json_of(&st), json!({"enabled": false}));
    }

    #[test]
    fn new_device_uses_last_look() {
        let s = settings(r##"{"lastLook":{"effectId":"comet","params":{"colors":["#00ff00"]}}}"##);
        let others = states(json!({"0": {"enabled": true, "effectId": "wave", "params": {}}}));
        assert_eq!(
            json_of(&current_look(&s, &others)),
            json!({"enabled": true, "effectId": "comet", "params": {"colors": ["#00ff00"]}})
        );
    }

    #[test]
    fn new_device_copies_the_most_common_effect() {
        let s = settings("{}");
        let others = states(json!({
            "kraken-ring": {"enabled": true, "effectId": "fire", "params": {"speed": 1}},
            "1": {"enabled": false, "effectId": "wave", "params": {"speed": 2}},
            "0": {"enabled": true, "effectId": "comet", "params": {"speed": 3}},
            "2": {"enabled": true, "effectId": "wave", "params": {"speed": 4}},
        }));
        assert_eq!(
            json_of(&current_look(&s, &others)),
            json!({"enabled": true, "effectId": "wave", "params": {"speed": 4}})
        );
    }

    #[test]
    fn a_tie_goes_to_the_lowest_device_number() {
        let others = states(json!({
            "kraken-ring": {"effectId": "fire"},
            "1": {"effectId": "wave"},
            "0": {"effectId": "comet"},
        }));
        assert_eq!(current_look(&settings("{}"), &others).effect_id, "comet");
    }

    #[test]
    fn first_device_ever_gets_a_rainbow() {
        assert_eq!(
            json_of(&current_look(&settings("{}"), &States::new())),
            json!({"enabled": true, "effectId": "rainbowWave",
                   "params": {"speed": 50, "brightness": 100, "scale": 50, "colors": ["#ff0000"]}})
        );
    }

    #[test]
    fn saved_look_is_laid_over_the_current_one() {
        let devices = vec![device(0, "A", ""), device(1, "B", ""), device(2, "C", "")];
        let mut now = states(json!({
            "0": {"enabled": true, "effectId": "wave", "params": {"speed": 1, "scale": 2}, "fpsGap": 66},
            "1": {"enabled": true, "effectId": "wave", "params": {}},
        }));
        let saved = map(json!({
            "A": {"effectId": "fire", "params": {"speed": 9}, "fpsGap": null},
            "C": {"enabled": true, "effectId": "comet"},
        }));
        restore_states(&devices, &mut now, &saved);
        assert_eq!(
            json_of(&now),
            json!({
                "0": {"enabled": true, "effectId": "fire", "params": {"speed": 9, "scale": 2}},
                "1": {"enabled": true, "effectId": "wave", "params": {}},
                "2": {"enabled": true, "effectId": "comet", "params": {}},
            })
        );
    }

    #[test]
    fn saving_keeps_devices_not_present() {
        let now = states(json!({
            "0": {"enabled": true, "effectId": "wave", "params": {}},
            "7": {"enabled": true, "effectId": "fire", "params": {}},
        }));
        let saved = map(json!({"gone": {"effectId": "comet", "x": 1}, "A": {"effectId": "old"}}));
        assert_eq!(
            merge_states(&[device(0, "A", ""), device(1, "B", "")], &now, saved),
            json!({
                "gone": {"effectId": "comet", "x": 1},
                "A": {"enabled": true, "effectId": "wave", "params": {}},
            })
        );
    }

    #[test]
    fn apply_to_all_changes_present_and_saved_devices() {
        let mut now = states(json!({
            "0": {"enabled": false, "effectId": "wave", "params": {"speed": 1, "scale": 2}},
        }));
        let mut saved = map(json!({"gone": {"enabled": true, "effectId": "comet"}, "odd": null}));
        apply_to_all(
            &mut now,
            &mut saved,
            &json!({"effectId": "fire", "params": {"speed": 9}}),
        );
        assert_eq!(
            json_of(&now),
            json!({"0": {"enabled": false, "effectId": "fire", "params": {"speed": 9, "scale": 2}}})
        );
        assert_eq!(
            Value::Object(saved.clone()),
            json!({"gone": {"enabled": true, "effectId": "fire", "params": {"speed": 9}}, "odd": null})
        );

        apply_to_all(&mut now, &mut saved, &json!({"params": {"scale": 5}}));
        assert_eq!(now["0"].effect_id, "fire");
        assert_eq!(saved["gone"]["effectId"], "fire");
        assert_eq!(saved["gone"]["params"], json!({"speed": 9, "scale": 5}));
    }

    #[test]
    fn profile_roundtrip() {
        let d = TestDir::new();
        let devices = vec![device(0, "A", ""), device(1, "B", "")];
        let mut now = states(json!({
            "0": {"enabled": true, "effectId": "wave", "params": {"speed": 1}, "later": 1},
            "1": {"enabled": false, "effectId": "fire", "params": {}},
        }));
        let names = profiles::save(&d.0, "Night", &devices, &now).unwrap();
        assert_eq!(names, ["Night"]);
        assert_eq!(
            Value::Object(profiles::load(&d.0)),
            json!({"Night": {"version": 2, "byKey": {
                "A": {"enabled": true, "effectId": "wave", "params": {"speed": 1}, "later": 1},
                "B": {"enabled": false, "effectId": "fire", "params": {}},
            }}})
        );

        // The devices come back in another order.
        let swapped = vec![device(0, "B", ""), device(1, "A", "")];
        d.put("state.json", r#"{"gone":{"effectId":"comet"}}"#);
        now.clear();
        profiles::apply(&d.0, "Night", &swapped, &mut now).unwrap();
        assert_eq!(now["0"].effect_id, "fire");
        assert_eq!(now["1"].effect_id, "wave");
        let saved = d.0.read("state.json");
        assert_eq!(saved["gone"]["effectId"], "comet");
        assert_eq!(saved["A"]["effectId"], "wave");
    }

    #[test]
    fn profile_names_are_listed_as_javascript_orders_them() {
        let d = TestDir::new();
        for name in ["b", "10", "a", "2"] {
            profiles::save(&d.0, name, &[], &States::new()).unwrap();
        }
        let names = profiles::save(&d.0, "b", &[], &States::new()).unwrap();
        assert_eq!(names, ["2", "10", "b", "a"]);
    }

    #[test]
    fn old_profile_format_applies() {
        let d = TestDir::new();
        d.put(
            "profiles.json",
            r#"{"Old":{"0":{"enabled":true,"effectId":"fire","params":{}}}}"#,
        );
        let devices = vec![device(0, "A", ""), device(1, "B", "")];
        let mut now = states(json!({"1": {"enabled": true, "effectId": "wave", "params": {}}}));
        profiles::apply(&d.0, "Old", &devices, &mut now).unwrap();
        // The old format replaces the whole setup.
        assert_eq!(
            json_of(&now),
            json!({"0": {"enabled": true, "effectId": "fire", "params": {}}})
        );
        assert_eq!(d.0.read("state.json")["A"]["effectId"], "fire");
    }

    #[test]
    fn rejects_empty_long_and_proto_names() {
        let d = TestDir::new();
        let long = "x".repeat(61);
        // 31 characters, but 62 as JavaScript counts them.
        let wide = "\u{1f600}".repeat(31);
        for name in [
            "",
            "  \t",
            "\u{feff}",
            &long,
            &wide,
            "__proto__",
            "constructor",
            "prototype",
        ] {
            assert_eq!(
                profiles::save(&d.0, name, &[], &States::new()),
                Err("Pick a different profile name".to_string()),
                "{name:?}"
            );
            assert_eq!(
                profiles::apply(&d.0, name, &[], &mut States::new()),
                Err("Profile not found".to_string()),
                "{name:?}"
            );
        }
        assert!(profiles::save(&d.0, &"x".repeat(60), &[], &States::new()).is_ok());
    }

    #[test]
    fn missing_profile_is_reported_and_changes_nothing() {
        let d = TestDir::new();
        d.put("profiles.json", r#"{"Empty":null}"#);
        let mut now = states(json!({"0": {"effectId": "wave"}}));
        for name in ["Nope", "Empty"] {
            assert_eq!(
                profiles::apply(&d.0, name, &[], &mut now),
                Err("Profile not found".to_string())
            );
        }
        assert_eq!(now.len(), 1);
        assert!(!d.has("state.json"));
    }

    #[test]
    fn a_profile_that_cannot_be_saved_reports_why() {
        let d = TestDir::new();
        std::fs::create_dir(d.0.dir.join("profiles.json.tmp")).unwrap();
        assert!(profiles::save(&d.0, "Night", &[], &States::new()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn saving_a_profile_waits_out_a_short_lock() {
        let d = TestDir::new();
        let lock = d.block_briefly("profiles.json", r#"{"Kept":{"version":2,"byKey":{}}}"#);
        let names = profiles::save(&d.0, "Night", &[], &States::new());
        lock.join().unwrap();
        assert_eq!(names.unwrap(), ["Kept", "Night"]);
    }

    #[test]
    fn an_unreadable_profiles_file_is_not_saved_over() {
        let d = TestDir::new();
        d.block("profiles.json");
        let error = profiles::save(&d.0, "Night", &[], &States::new()).unwrap_err();
        assert!(
            error.starts_with("Could not read your saved profiles"),
            "{error}"
        );
        let error = profiles::apply(&d.0, "Night", &[], &mut States::new()).unwrap_err();
        assert!(
            error.starts_with("Could not read your saved profiles"),
            "{error}"
        );
    }

    #[test]
    fn a_profile_is_not_applied_over_unreadable_device_states() {
        let d = TestDir::new();
        let devices = vec![device(0, "A", "")];
        let night = states(json!({"0": {"enabled": true, "effectId": "fire", "params": {}}}));
        profiles::save(&d.0, "Night", &devices, &night).unwrap();
        d.block("state.json");

        let mut now = states(json!({"0": {"enabled": true, "effectId": "wave", "params": {}}}));
        let error = profiles::apply(&d.0, "Night", &devices, &mut now).unwrap_err();
        assert!(
            error.starts_with("Could not read your saved lighting"),
            "{error}"
        );
        assert_eq!(now["0"].effect_id, "wave");

        d.unblock("state.json", r#"{"gone":{"effectId":"comet"}}"#);
        profiles::apply(&d.0, "Night", &devices, &mut now).unwrap();
        let saved = d.0.read("state.json");
        assert_eq!(saved["gone"]["effectId"], "comet");
        assert_eq!(saved["A"]["effectId"], "fire");
    }
}
