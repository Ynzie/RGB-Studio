//! What every device shows, and keeping that in state.json.

use super::{failed, lock, Engine};
use crate::device::{
    apply_to_all, current_look, merge_states, profiles, restore_states, Device, States,
};
use crate::settings::Settings;
use crate::store::STATE;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::time::{sleep_until, Instant};

/// Changes are made here at once and saved a little later.
#[derive(Default)]
pub(super) struct Looks {
    /// Replaced as a whole by each scan, so nobody sees a half-built list.
    pub devices: Arc<Vec<Device>>,
    /// Of the listed devices, by id.
    pub states: States,
    /// Keys of the listed devices whose saved look has been taken into
    /// account. Any other shows a stand-in, which must not be saved over the
    /// real one.
    settled: HashSet<String>,
    /// Counts the changes. `saved` is where it was at the last good save.
    changes: u64,
    saved: u64,
    /// What "apply to all" still has to do to saved devices that aren't listed.
    for_absent: Option<Value>,
    last_look_unsaved: bool,
    /// When to save next.
    save_at: Option<Instant>,
}

impl Looks {
    fn unsaved(&self) -> bool {
        self.changes != self.saved
    }

    /// `saved`, which is state.json, with everything that has changed since.
    fn bring_up_to_date(&mut self, mut saved: Map<String, Value>) -> Value {
        if let Some(partial) = &self.for_absent {
            apply_to_all(&mut States::new(), &mut saved, partial);
        }
        for d in self.devices.iter() {
            if self.settled.insert(d.key()) {
                restore_states(std::slice::from_ref(d), &mut self.states, &saved);
            }
        }
        merge_states(&self.devices, &self.states, saved)
    }

    fn was_saved(&mut self, changes: u64) {
        self.saved = changes;
        if !self.unsaved() {
            self.for_absent = None;
        }
    }

    /// Swaps in the result of a scan. Looks stay with their device, whose
    /// number can change when OpenRGB finds more. New ones join in with what
    /// the others show.
    fn take_list(&mut self, found: Vec<Device>, settings: &Settings) {
        let mut old: HashMap<_, _> = self
            .devices
            .iter()
            .filter_map(|d| Some((d.key(), self.states.get(&d.id.to_string())?.clone())))
            .collect();
        self.states.clear();
        for d in &found {
            if let Some(st) = old.remove(&d.key()) {
                self.states.insert(d.id.to_string(), st);
            }
        }
        for d in &found {
            let id = d.id.to_string();
            if !self.states.contains_key(&id) {
                let look = current_look(settings, &self.states);
                self.states.insert(id, look);
            }
        }
        self.settled
            .retain(|key| found.iter().any(|d| d.key() == *key));
        self.devices = Arc::new(found);
    }

    /// `saved` is None if state.json can't be read.
    fn restore(&mut self, saved: Option<&Map<String, Value>>) {
        if let Some(saved) = saved {
            restore_states(&self.devices, &mut self.states, saved);
            self.settled = self.devices.iter().map(Device::key).collect();
        }
    }
}

/// Lays one "apply to all" over earlier ones.
fn merge_partials(earlier: Option<Value>, partial: &Value) -> Value {
    let mut all = earlier.unwrap_or_else(|| json!({}));
    if let Some(effect) = partial.get("effectId").filter(|e| e.is_string()) {
        all["effectId"] = effect.clone();
    }
    for (key, value) in partial
        .get("params")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        all["params"][key] = value.clone();
    }
    all
}

impl Engine {
    /// Changes one device. As in v1.1.1, every key given replaces the old
    /// value, and that goes for `params` as a whole too.
    pub fn set_state(&self, id: &str, partial: &Value) -> Value {
        {
            let mut core = lock(&self.0.core);
            let looks = &mut core.looks;
            let Some(st) = looks.states.get_mut(id) else {
                return failed("Unknown device");
            };
            if let (Ok(Value::Object(mut map)), Some(partial)) =
                (serde_json::to_value(&*st), partial.as_object())
            {
                map.extend(partial.iter().map(|(k, v)| (k.clone(), v.clone())));
                *st = map.into();
            }
            // Chosen by the user, so it counts from now on.
            let device = looks.devices.iter().find(|d| d.id.to_string() == id);
            looks.settled.extend(device.map(Device::key));
            looks.changes += 1;
        }
        self.save_soon();
        self.tell_extras(|d| d.id.to_string() == id, false);
        json!({"ok": true})
    }

    /// Changes every device, including saved ones that aren't listed now.
    pub fn apply_all(&self, partial: &Value) -> Value {
        {
            // A scan or profile must not come in between.
            let _files = lock(&self.0.files);
            let look = {
                let mut core = lock(&self.0.core);
                let looks = &mut core.looks;
                apply_to_all(&mut looks.states, &mut Map::new(), partial);
                looks.for_absent = Some(merge_partials(looks.for_absent.take(), partial));
                looks.changes += 1;
                let first = looks.devices.first();
                let first = first.and_then(|d| looks.states.get(&d.id.to_string()));
                let look = first.map(|st| {
                    let params = st.params.as_object().cloned().unwrap_or_default();
                    json!({"effectId": st.effect_id, "params": params})
                });
                looks.last_look_unsaved |= look.is_some();
                look
            };
            // For devices that appear later. In memory now, on disk with the
            // rest: sliders call this dozens of times a second.
            if let Some(look) = look {
                let partial = Map::from_iter([("lastLook".to_string(), look)]);
                lock(&self.0.shared.settings).merge(&partial);
            }
        }
        self.save_soon();
        self.tell_extras(|_| true, false);
        json!({"ok": true})
    }

    pub fn load_profiles(&self) -> Value {
        Value::Object(profiles::load(&self.0.shared.store))
    }

    pub fn save_profile(&self, name: &str) -> Value {
        let _files = lock(&self.0.files);
        let (devices, states) = {
            let core = lock(&self.0.core);
            (core.looks.devices.clone(), core.looks.states.clone())
        };
        match profiles::save(&self.0.shared.store, name, &devices, &states) {
            Ok(names) => json!({"ok": true, "profiles": names}),
            Err(e) => failed(e),
        }
    }

    pub fn apply_profile(&self, name: &str) -> Value {
        {
            let files = lock(&self.0.files);
            self.save_holding(&files);
            let (devices, before) = {
                let core = lock(&self.0.core);
                (core.looks.devices.clone(), core.looks.states.clone())
            };
            let mut after = before.clone();
            if let Err(e) = profiles::apply(&self.0.shared.store, name, &devices, &mut after) {
                return failed(e);
            }
            // Only what the profile changed: the page may have changed another
            // device while the files were being read.
            let mut core = lock(&self.0.core);
            let states = &mut core.looks.states;
            states.retain(|id, _| after.contains_key(id));
            for (id, st) in after {
                if before.get(&id) != Some(&st) {
                    states.insert(id, st);
                }
            }
            // Saved already, unless that failed: then the next scan would bring
            // the old look back.
            core.looks.changes += 1;
        }
        self.save_soon();
        lock(&self.0.sent).clear(); // show it right away
        self.tell_extras(|_| true, false);
        json!({"ok": true, "state": lock(&self.0.core).looks.states})
    }

    /// Takes over a finished scan and restores saved looks. After every scan,
    /// because OpenRGB finds devices gradually and late ones need theirs too.
    pub(super) fn adopt(&self, found: Vec<Device>) {
        let _files = lock(&self.0.files);
        let store = &self.0.shared.store;
        let saved = store.try_read(STATE);
        if let Err(e) = &saved {
            self.log(&format!("could not restore device states: {e}"));
        }
        let settings = lock(&self.0.shared.settings).clone();
        let to_write = {
            let mut core = lock(&self.0.core);
            let looks = &mut core.looks;
            match saved {
                Ok(saved) if looks.unsaved() => {
                    // A change that is still waiting to be saved wins over the
                    // file. Under the old numbers, which it was made with.
                    let current = looks.bring_up_to_date(saved);
                    looks.take_list(found, &settings);
                    looks.restore(current.as_object());
                    Some((current, looks.changes))
                }
                saved => {
                    looks.take_list(found, &settings);
                    looks.restore(saved.ok().as_ref());
                    None
                }
            }
        };
        if let Some((current, changes)) = to_write {
            self.write_states(&current, changes);
        }
    }

    fn save_soon(&self) {
        lock(&self.0.core).looks.save_at = Some(Instant::now() + self.0.timings.save);
        self.0.save_changed.notify_one();
    }

    pub(super) async fn save_loop(self) {
        loop {
            let save_at = lock(&self.0.core).looks.save_at;
            let changed = self.0.save_changed.notified();
            let Some(at) = save_at else {
                changed.await;
                continue;
            };
            tokio::select! {
                _ = changed => {}
                _ = sleep_until(at) => {
                    {
                        let due = &mut lock(&self.0.core).looks.save_at;
                        if *due != save_at {
                            continue; // changed again just now
                        }
                        *due = None;
                    }
                    self.blocking(Engine::save_now).await;
                }
            }
        }
    }

    /// Saves what has changed. If that fails it stays marked as unsaved, for
    /// the next save, scan or shutdown.
    pub(super) fn save_now(&self) {
        self.save_holding(&lock(&self.0.files));
    }

    fn save_holding(&self, _files: &std::sync::MutexGuard<'_, ()>) {
        let store = &self.0.shared.store;
        let (states, last_look) = {
            let looks = &mut lock(&self.0.core).looks;
            let states = looks.unsaved() || looks.settled.len() < looks.devices.len();
            (states, std::mem::take(&mut looks.last_look_unsaved))
        };
        if states {
            match store.try_read(STATE) {
                Ok(saved) => {
                    let (current, changes) = {
                        let looks = &mut lock(&self.0.core).looks;
                        (looks.bring_up_to_date(saved), looks.changes)
                    };
                    self.write_states(&current, changes);
                }
                Err(e) => self.log(&format!("could not save device states: {e}")),
            }
        }
        if last_look {
            // Merged already; this writes it.
            self.0.shared.update_settings(&Map::new());
        }
    }

    fn write_states(&self, current: &Value, changes: u64) {
        match self.0.shared.store.write(STATE, current) {
            Ok(()) => lock(&self.0.core).looks.was_saved(changes),
            Err(e) => self.log(&format!("could not save device states: {e}")),
        }
    }
}
