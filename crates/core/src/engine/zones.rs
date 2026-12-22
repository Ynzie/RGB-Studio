//! LED counts and types of the headers and channels that can't tell by
//! themselves what is plugged in.

use super::{failed, lock, Engine};
use crate::device::{Device, DeviceId};
use crate::openrgb::Client;
use crate::rgbw;
use crate::settings::js_number;
use crate::store::{ZONES, ZONE_FMT};
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::io;
use tokio::time::sleep;

/// A zone's size to keep: device key, zone name, LED count.
type Size = (String, String, i32);

const UNREADABLE_FORMATS: &str = "Could not read your saved LED types (zonefmt.json), so nothing \
     was changed. Another program may be using the file; try again.";

impl Engine {
    /// Sets how many LEDs are on a zone, for good.
    pub async fn resize_zone(&self, id: u32, zone: usize, size: i32) -> Value {
        let done = self.try_resize_zone(id, zone, size).await;
        self.reply(done)
    }

    async fn try_resize_zone(&self, id: u32, zone: usize, size: i32) -> Result<(), String> {
        let client = self.client()?;
        let found = self.find_zone(id, zone);
        client
            .resize_zone(id, zone as i32, size)
            .map_err(|e| e.to_string())?;
        let mut key = None;
        if let Some((d, z)) = found {
            self.remember_sizes(vec![(d.key(), d.zones[z].name.clone(), size)])
                .await;
            key = Some(d.key());
        }
        sleep(self.0.timings.settle_resize).await;
        self.rescan().await?;
        self.resend_mode(&key.into_iter().collect()).await;
        Ok(())
    }

    /// Sets the LED type of a header. 'rgb' is the normal one; the others are
    /// for an RGBW strip of `physical` LEDs, for which the header is sized to
    /// the slots the packed stream needs.
    pub async fn set_zone_format(
        &self,
        id: u32,
        zone: usize,
        format: &str,
        physical: f64,
    ) -> Value {
        let done = self.try_set_zone_format(id, zone, format, physical).await;
        self.reply(done)
    }

    async fn try_set_zone_format(
        &self,
        id: u32,
        zone: usize,
        format: &str,
        physical: f64,
    ) -> Result<(), String> {
        let client = self.client()?;
        let (d, z) = self.find_zone(id, zone).ok_or("Unknown device/zone")?;
        let (key, z) = (d.key(), &d.zones[z]);
        let physical = (physical + 0.5).floor().max(1.0) as usize;
        let (saved, size) = match format {
            "rgb" => (None, physical),
            "rgbw" | "rgbw-rg" | "rgbw-alt" => (
                Some(json!({"format": format, "physical": physical})),
                rgbw::slots(physical),
            ),
            _ => return Err("Unknown LED type".into()),
        };
        let (file_key, name) = (key.clone(), z.name.clone());
        self.blocking(move |e| e.save_format(&file_key, &name, saved))
            .await?;

        let max = if z.leds_max > 0 { z.leds_max } else { u32::MAX };
        let size = size.min(max as usize).min(i32::MAX as usize);
        if size != z.leds_count {
            client
                .resize_zone(id, zone as i32, size as i32)
                .map_err(|e| e.to_string())?;
            sleep(self.0.timings.settle_resize).await;
        }
        self.remember_sizes(vec![(key.clone(), z.name.clone(), size as i32)])
            .await;
        self.rescan().await?;
        self.resend_mode(&HashSet::from([key])).await;
        self.log(&format!(
            "zone format: {} / {} = {format}, {physical} LEDs -> {size} slots",
            d.name, z.name
        ));
        Ok(())
    }

    /// Sizes every zone that can be sized, so that all LEDs light up without
    /// the user learning what a zone is: to its maximum, or with 'detected' to
    /// what OpenRGB found, if anything.
    pub async fn auto_set_zones(&self, mode: &str) -> Value {
        match self.try_auto_set_zones(mode == "detected").await {
            Ok(touched) => {
                let mut v = self.reply(Ok(()));
                v["touched"] = json!(touched);
                v
            }
            Err(e) => failed(e),
        }
    }

    async fn try_auto_set_zones(&self, detected: bool) -> Result<usize, String> {
        let client = self.client()?;
        let mut sizes = Vec::new();
        let mut resized = HashSet::new();
        for d in self.devices().iter() {
            let DeviceId::Num(id) = d.id else { continue };
            for z in d.zones.iter().filter(|z| z.resizable) {
                let size = if detected && z.leds_count > 0 {
                    z.leds_count
                } else {
                    z.leds_max as usize
                };
                if size == 0 {
                    continue;
                }
                if size != z.leds_count && client.resize_zone(id, z.id as i32, size as i32).is_ok()
                {
                    resized.insert(d.key());
                }
                sizes.push((d.key(), z.name.clone(), size as i32));
            }
        }
        let touched = sizes.len();
        self.remember_sizes(sizes).await;
        sleep(self.0.timings.settle_auto).await;
        self.rescan().await?;
        self.resend_mode(&resized).await;
        Ok(touched)
    }

    /// Restores saved zone sizes. Once per device and connection, when it is
    /// first seen: OpenRGB lists a device twice after a resize, so repeating it
    /// could go on for ever. Zones with no saved size have theirs remembered.
    pub(super) async fn apply_saved_zones(
        &self,
        client: &Client,
        applied: &mut HashSet<String>,
    ) -> Result<(), String> {
        let devices = self.devices();
        let new: Vec<_> = devices
            .iter()
            .filter(|d| !applied.contains(&d.key()))
            .collect();
        if new.iter().any(|d| d.zones.iter().any(|z| z.resizable)) {
            let read = self.blocking(|e| e.0.shared.store.try_read(ZONES)).await;
            let saved = match read {
                Ok(saved) => saved,
                Err(e) => {
                    // The next scan tries again.
                    self.log(&format!("could not restore zone sizes: {e}"));
                    return Ok(());
                }
            };
            let mut detected = Vec::new();
            let mut resized = HashSet::new();
            for d in &new {
                let DeviceId::Num(id) = d.id else { continue };
                for z in d.zones.iter().filter(|z| z.resizable) {
                    let size = saved
                        .get(&d.key())
                        .and_then(|zones| zones.get(&z.name))
                        .filter(|size| !size.is_null())
                        .and_then(js_number);
                    match size {
                        None => detected.push((d.key(), z.name.clone(), z.leds_count as i32)),
                        Some(size) if size != z.leds_count as f64 => {
                            if client.resize_zone(id, z.id as i32, size as i32).is_ok() {
                                resized.insert(d.key());
                            }
                        }
                        Some(_) => {}
                    }
                }
            }
            applied.extend(new.iter().map(|d| d.key()));
            self.remember_sizes(detected).await;
            if !resized.is_empty() {
                sleep(self.0.timings.settle_restore).await;
                self.scan(client).await?;
                self.resend_mode_on(client, &resized).await;
            }
        } else {
            applied.extend(new.iter().map(|d| d.key()));
        }
        Ok(())
    }

    /// After a resize a controller keeps its old LED layout until the mode is
    /// sent again: MSI Mystic Light and others carry each header's LED count in
    /// the mode packet. Without this the new LEDs show a jumbled mess.
    async fn resend_mode(&self, keys: &HashSet<String>) {
        if let Ok(client) = self.client() {
            self.resend_mode_on(&client, keys).await;
        }
    }

    async fn resend_mode_on(&self, client: &Client, keys: &HashSet<String>) {
        for d in self.devices().iter().filter(|d| keys.contains(&d.key())) {
            let (DeviceId::Num(id), Some(mode)) = (&d.id, d.direct_mode) else {
                continue;
            };
            if client.update_mode(*id, mode).await.is_ok() {
                self.log(&format!("re-applied Direct mode after resize: {}", d.name));
            }
            self.resend(&d.key());
        }
    }

    /// The device, and where the zone is in its list.
    fn find_zone(&self, id: u32, zone: usize) -> Option<(Device, usize)> {
        let devices = self.devices();
        let d = devices.iter().find(|d| d.id == DeviceId::Num(id))?;
        let at = d.zones.iter().position(|z| z.id == zone)?;
        Some((d.clone(), at))
    }

    async fn remember_sizes(&self, sizes: Vec<Size>) {
        if !sizes.is_empty() {
            self.blocking(move |e| e.save_sizes(sizes)).await;
        }
    }

    fn save_sizes(&self, sizes: Vec<Size>) {
        let _files = lock(&self.0.files);
        let store = &self.0.shared.store;
        let saved = store.try_read(ZONES).and_then(|mut all| {
            for (key, zone, size) in sizes {
                entry(&mut all, &key).insert(zone, json!(size));
            }
            store.write(ZONES, &Value::Object(all))
        });
        if let Err(e) = saved {
            self.log(&format!("could not save zone sizes: {e}"));
        }
    }

    /// None clears the zone's entry.
    fn save_format(&self, key: &str, zone: &str, format: Option<Value>) -> Result<(), String> {
        let _files = lock(&self.0.files);
        let store = &self.0.shared.store;
        let mut all = self.known_formats().map_err(|e| {
            self.log(&format!("could not read {ZONE_FMT}: {e}"));
            UNREADABLE_FORMATS
        })?;
        match format {
            Some(format) => drop(entry(&mut all, key).insert(zone.into(), format)),
            None => {
                if let Some(zones) = all.get_mut(key).and_then(Value::as_object_mut) {
                    zones.shift_remove(zone);
                }
            }
        }
        if let Err(e) = store.write(ZONE_FMT, &Value::Object(all.clone())) {
            self.log(&format!("could not save LED types: {e}"));
        }
        *lock(&self.0.formats) = Some(all);
        Ok(())
    }

    /// zonefmt.json, read once: a change that couldn't be saved must still hold
    /// until the app closes.
    fn known_formats(&self) -> io::Result<Map<String, Value>> {
        let mut formats = lock(&self.0.formats);
        if let Some(formats) = &*formats {
            return Ok(formats.clone());
        }
        let read = self.0.shared.store.try_read(ZONE_FMT)?;
        *formats = Some(read.clone());
        Ok(read)
    }

    /// For showing only: empty if zonefmt.json can't be read.
    pub(super) fn formats(&self) -> Map<String, Value> {
        let _files = lock(&self.0.files);
        self.known_formats().unwrap_or_else(|e| {
            self.log(&format!("could not read {ZONE_FMT}: {e}"));
            Map::new()
        })
    }
}

/// The object under a key, made if there is none.
fn entry<'a>(all: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    let v = all.entry(key).or_insert_with(|| json!({}));
    if !v.is_object() {
        *v = json!({});
    }
    v.as_object_mut().expect("made an object above")
}
