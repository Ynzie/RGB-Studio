//! The connection to OpenRGB: making it, bringing it back when it drops, and
//! reading the device list.

use super::{lock, Engine, Timings};
use crate::device::{dedupe, Device, DeviceId};
use crate::openrgb::{Client, ClientError, ClientEvent};
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::{interval_at, sleep, sleep_until, Instant, MissedTickBehavior};

const NOT_CONNECTED: &str = "Not connected";
const CLOSING: &str = "RGB Studio is closing";
/// How many scans in a row follow by themselves while OpenRGB is too slow.
const SCANS_AGAIN: u32 = 3;

#[derive(Clone)]
pub(super) struct Link {
    /// Tells this connection's news from an older one's.
    pub id: u64,
    pub fast: Client,
    /// For slow devices, see the frame loop. Not essential.
    pub slow: Option<Client>,
}

/// The wait before the next attempt. It grows, so that an OpenRGB that keeps
/// crashing doesn't get hammered.
fn longer(wait: Duration, timings: &Timings) -> Duration {
    let ms = (wait.as_millis() as f64 * 1.7).round() as u64;
    Duration::from_millis(ms).min(timings.reconnect_max)
}

impl Engine {
    /// Connects in the background and stays connected from then on. Call it
    /// inside a tokio runtime.
    pub fn start(&self) {
        self.ensure_tasks();
        if self.0.start_called.swap(true, Ordering::Relaxed) || self.is_stopped() {
            return;
        }
        let engine = self.clone();
        let first = tokio::spawn(async move {
            match engine.connect_or_join().await {
                Ok(()) => {
                    engine.log_connected();
                    engine.emit_devices("conn-restored");
                }
                Err(e) => {
                    engine.log(&format!("connect failed: {e}"));
                    engine.0.shared.emit("conn-lost", json!(e));
                    engine.0.reconnect.notify_one();
                }
            }
        });
        self.keep_task(first.abort_handle());
    }

    /// Connects, anew if there is a connection already. If an attempt is
    /// running, its result is the answer.
    pub async fn connect(&self) -> Value {
        self.ensure_tasks();
        let done = self.connect_or_join().await;
        match &done {
            Ok(()) => self.log_connected(),
            Err(e) => {
                self.log(&format!("connect failed: {e}"));
                self.0.reconnect.notify_one();
            }
        }
        self.reply(done)
    }

    fn log_connected(&self) {
        let devices = self.devices();
        let names: Vec<_> = devices.iter().map(|d| d.name.as_str()).collect();
        self.log(&format!(
            "connected: {} devices: {}",
            names.len(),
            names.join(" | ")
        ));
    }

    /// Ends early when the app closes, wherever the attempt is by then.
    async fn connect_or_join(&self) -> Result<(), String> {
        let mut stopped = self.0.stopped.subscribe();
        tokio::select! {
            biased;
            _ = stopped.wait_for(|stopped| *stopped) => Err(CLOSING.into()),
            done = self.join_or_attempt() => done,
        }
    }

    async fn join_or_attempt(&self) -> Result<(), String> {
        let before = self.0.attempts.load(Ordering::Acquire);
        let _turn = self.0.connecting.lock().await;
        self.check_open()?;
        if self.0.attempts.load(Ordering::Acquire) != before {
            let core = lock(&self.0.core);
            return match (&core.link, &core.error) {
                (Some(_), _) => Ok(()),
                (None, e) => Err(e.clone().unwrap_or(NOT_CONNECTED.into())),
            };
        }
        let done = self.attempt().await;
        if let Err(e) = &done {
            self.unlink();
            lock(&self.0.core).error = Some(e.clone());
        }
        self.0.attempts.fetch_add(1, Ordering::Release);
        done
    }

    async fn attempt(&self) -> Result<(), String> {
        self.0.backend.ensure_running().await?;
        self.check_open()?;
        self.unlink();
        let connect = |name| Client::connect_with(&self.0.addr, name, self.0.timings.client);
        let (fast, events) = connect("RGB Studio").await.map_err(|e| e.to_string())?;
        self.log(&format!("SDK protocol in use: {}", fast.protocol()));
        let slow = connect("RGB Studio (slow lane)").await.ok();
        let slow = slow.map(|(client, _)| client);
        {
            let mut applied = self.0.scan.lock().await;
            applied.clear(); // check every device's saved sizes once more
            self.0.counted.store(0, Ordering::Relaxed);
            self.scan(&fast).await?;
            self.apply_saved_zones(&fast, &mut applied).await?;
        }
        lock(&self.0.sent).clear();
        // Only now, so that no frame goes by the device list from before.
        let id = self.link(fast.clone(), slow)?;
        self.tell_extras(|_| true, false);
        tokio::spawn(self.clone().watch(id, fast, events));
        Ok(())
    }

    /// Puts a connection to use. Shutdown sets its flag before it takes the
    /// connection away, so none can slip in behind it.
    pub(super) fn link(&self, fast: Client, slow: Option<Client>) -> Result<u64, String> {
        let mut core = lock(&self.0.core);
        self.check_open()?;
        let id = self.0.attempts.load(Ordering::Relaxed);
        core.link = Some(Link { id, fast, slow });
        core.error = None;
        Ok(id)
    }

    fn check_open(&self) -> Result<(), String> {
        if self.is_stopped() {
            return Err(CLOSING.into());
        }
        Ok(())
    }

    /// Closes the connection on purpose.
    pub(super) fn unlink(&self) {
        let link = lock(&self.0.core).link.take();
        if let Some(link) = link {
            link.close();
        }
    }

    /// The connection dropped: tell the page and bring it back, or the devices
    /// sit on their built-in rainbow and the effects appear to have stopped.
    pub(super) fn lost(&self, id: u64, why: &str) {
        let link = {
            let mut core = lock(&self.0.core);
            let Some(link) = core.link.take_if(|l| l.id == id) else {
                return;
            };
            core.error = Some(why.into());
            link
        };
        link.close();
        self.log_later(format!("OpenRGB connection lost: {why}"));
        self.0.shared.emit("conn-lost", json!(why));
        self.0.reconnect.notify_one();
    }

    /// Its devices go over the main connection from now on.
    pub(super) fn drop_slow_lane(&self, id: u64, why: &str) {
        let dropped = {
            let mut core = lock(&self.0.core);
            let link = core.link.as_mut().filter(|l| l.id == id);
            link.and_then(|l| l.slow.take()).is_some()
        };
        if dropped {
            self.log_later(format!("second OpenRGB connection lost: {why}"));
        }
    }

    pub(super) async fn reconnect_loop(self) {
        let timings = self.0.timings;
        loop {
            self.0.reconnect.notified().await;
            let mut wait = timings.reconnect_first;
            while !self.is_connected() {
                sleep(wait).await;
                if self.is_connected() {
                    break;
                }
                match self.connect_or_join().await {
                    Ok(()) => {
                        self.log(&format!("reconnected: {} devices", self.devices().len()));
                        self.emit_devices("conn-restored");
                    }
                    Err(_) => wait = longer(wait, &timings),
                }
            }
        }
    }

    /// Looks after one connection until it ends.
    async fn watch(self, id: u64, client: Client, mut events: UnboundedReceiver<ClientEvent>) {
        let timings = self.0.timings;
        let start = Instant::now();
        let mut rescans = timings.rescans.into_iter().map(|after| start + after);
        let mut rescan = rescans.next();
        let mut list_update = None;
        let mut too_slow = self.0.too_slow.subscribe();
        too_slow.mark_changed(); // the first scan is over already
        let mut again = None;
        let mut scans_left = SCANS_AGAIN;
        let mut check = interval_at(start + timings.direct_check, timings.direct_check);
        check.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let at = |due: Option<Instant>| async move {
            match due {
                Some(due) => sleep_until(due).await,
                None => std::future::pending().await,
            }
        };
        loop {
            tokio::select! {
                event = events.recv() => match event {
                    None => return, // closed on purpose
                    Some(ClientEvent::Disconnected(why)) => return self.lost(id, &why),
                    // OpenRGB starts serving before it has found every device,
                    // and announces each new one. Also when plugged in later.
                    Some(ClientEvent::DeviceListUpdated) => {
                        list_update = Some(Instant::now() + timings.list_update);
                    }
                },
                _ = at(list_update) => {
                    list_update = None;
                    match self.rescan().await {
                        Ok(()) => {
                            let count = self.devices().len();
                            self.log(&format!("device list updated by OpenRGB: {count} devices"));
                            self.emit_devices("devices-updated");
                        }
                        Err(e) => self.log(&format!("refresh after device-list update failed: {e}")),
                    }
                }
                _ = at(rescan) => {
                    rescan = rescans.next();
                    self.rescan_quietly().await;
                }
                // After every scan, whoever asked for it.
                _ = too_slow.changed() => {
                    if !*too_slow.borrow_and_update() {
                        again = None;
                        scans_left = SCANS_AGAIN;
                    } else if again.is_none() && scans_left > 0 {
                        again = Some(Instant::now() + timings.scan_again);
                    }
                }
                _ = at(again) => {
                    again = None;
                    scans_left -= 1;
                    self.rescan_quietly().await;
                }
                _ = check.tick() => self.reassert_direct(&client, false).await,
            }
        }
    }

    /// Tells the page only if something is different.
    async fn rescan_quietly(&self) {
        let before = self.devices();
        match self.rescan().await {
            Ok(()) if self.devices() != before => self.emit_devices("devices-updated"),
            Ok(()) => {}
            Err(e) => self.log(&format!("rescan failed: {e}")),
        }
    }

    pub async fn refresh(&self) -> Value {
        let done = self.rescan().await;
        self.reply(done)
    }

    /// Rescans in the background and then tells the page, for when one of our
    /// own devices came or went. Several requests at once make one scan.
    pub fn request_refresh(&self) {
        self.0.refresh.notify_one();
    }

    pub(super) async fn refresh_loop(self) {
        loop {
            self.0.refresh.notified().await;
            // An attempt to connect may have made its list already, too early.
            drop(self.0.connecting.lock().await);
            if self.rescan().await.is_ok() {
                self.emit_devices("devices-updated");
            }
        }
    }

    pub(super) async fn rescan(&self) -> Result<(), String> {
        let mut applied = self.0.scan.lock().await;
        let client = self.client()?;
        self.scan(&client).await?;
        self.apply_saved_zones(&client, &mut applied).await
    }

    /// Reads every device and puts it in Direct mode. The caller holds `scan`.
    pub(super) async fn scan(&self, client: &Client) -> Result<(), String> {
        let formats = self.blocking(Engine::formats).await;
        let count = client.controller_count().await.map_err(|e| {
            if matches!(e, ClientError::Timeout) {
                self.0.too_slow.send_replace(true);
            }
            e.to_string()
        })?;
        let same_count = self.0.counted.swap(count, Ordering::Relaxed) == count;
        let known = self.devices();
        let mut found = Vec::new();
        let mut late = Vec::new();
        for i in 0..count {
            let c = match client.controller(i).await {
                Ok(c) => c,
                // No device can be read any more. The list we have stays.
                Err(e @ (ClientError::Closed | ClientError::Io(_))) => return Err(e.to_string()),
                // Busy, and the next one may be late because of it too.
                Err(ClientError::Timeout) => {
                    late.push(i);
                    continue;
                }
                // One unreadable device must not take down the whole list.
                Err(e) => {
                    self.log(&format!(
                        "skipped device {i} (could not read its data): {e}"
                    ));
                    continue;
                }
            };
            let d = Device::from_controller(i, &c, &formats);
            // Colors only show in Direct mode. Not sent to a device that is in
            // it already: these calls are slow and freeze every device briefly.
            match d.direct_mode {
                Some(mode) if c.active_mode != mode as i32 => {
                    let _ = client.update_mode(i, mode).await;
                }
                Some(_) => {}
                None => {
                    let _ = client.set_custom_mode(i);
                }
            }
            found.push(d);
        }
        self.0.too_slow.send_replace(!late.is_empty());
        self.keep_late(&mut found, &late, if same_count { &known } else { &[] });
        let mut found = dedupe(found);
        let kraken = |d: &Device| d.name.to_ascii_lowercase().contains("kraken");
        let has_kraken = found.iter().any(kraken);
        found.extend(self.0.extras.devices(has_kraken));
        self.blocking(move |e| e.adopt(found)).await;
        Ok(())
    }

    /// Devices that didn't answer in time stay in the list as they were, or
    /// they would get no more frames. But not if the list has changed: one
    /// device's frames must not go to another.
    fn keep_late(&self, found: &mut Vec<Device>, late: &[u32], known: &[Device]) {
        let moved = found.iter().any(|d| {
            let same = |k: &Device| (k.id == d.id) == (k.key() == d.key());
            !known.iter().all(same)
        });
        for &i in late {
            let id = DeviceId::Num(i);
            let kept = known.iter().find(|k| k.id == id && !moved);
            let how = match kept {
                Some(d) => format!("kept device {i} as it was ({})", d.name),
                None => format!("skipped device {i}"),
            };
            self.log(&format!("{how}: {}", ClientError::Timeout));
            if let Some(d) = kept {
                let at = found.partition_point(|f| matches!(f.id, DeviceId::Num(n) if n < i));
                found.insert(at, d.clone());
            }
        }
    }

    /// Puts devices back in Direct mode: graphics cards can drop out of it
    /// after sleep or a driver reset. Sending it isn't free, as many lighting
    /// chips blink when it happens, so without `force` only a device that says
    /// it is in another mode gets it.
    async fn reassert_direct(&self, client: &Client, force: bool) {
        let Ok(_busy) = self.0.reasserting.try_lock() else {
            return;
        };
        for d in self.devices().iter() {
            let (DeviceId::Num(id), Some(mode)) = (&d.id, d.direct_mode) else {
                continue;
            };
            if !force {
                match client.controller(*id).await {
                    Ok(c) if c.active_mode != mode as i32 => {}
                    _ => continue,
                }
            }
            if client.update_mode(*id, mode).await.is_ok() {
                self.resend(&d.key());
            }
        }
    }

    /// Call it when the PC wakes up or is unlocked.
    pub async fn after_resume(&self) {
        sleep(self.0.timings.resume).await;
        // If only the list could not be read, the one we have will do.
        let _ = self.rescan().await;
        let Ok(client) = self.client() else {
            return;
        };
        self.reassert_direct(&client, true).await;
        lock(&self.0.sent).clear();
        self.tell_extras(|_| true, true);
    }

    fn is_connected(&self) -> bool {
        lock(&self.0.core).link.is_some()
    }

    pub(super) fn client(&self) -> Result<Client, String> {
        let core = lock(&self.0.core);
        let link = core.link.as_ref().ok_or(NOT_CONNECTED)?;
        Ok(link.fast.clone())
    }

    pub(super) fn devices(&self) -> Arc<Vec<Device>> {
        lock(&self.0.core).looks.devices.clone()
    }

    fn emit_devices(&self, name: &'static str) {
        self.0.shared.emit(name, self.devices_and_state());
    }
}

impl Link {
    fn close(&self) {
        self.fast.close();
        if let Some(slow) = &self.slow {
            slow.close();
        }
    }
}
