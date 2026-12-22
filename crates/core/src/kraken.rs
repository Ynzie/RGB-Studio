//! The devices with drivers of our own: the Kraken's pump ring and the MonsGeek
//! keyboard. OpenRGB doesn't know them, but they belong in the same device list,
//! so that one "Apply to all" covers them too.
//!
//! The ring has two modes (Settings > Kraken pump ring):
//! - live: every LED streamed from the same effects and clock as every other
//!   device
//! - smooth: the cooler runs its own animation with the effect's colors and
//!   speed, not in step with the rest
//!
//! The keyboard is one color: its Screen Sync mode is all the stock firmware
//! has for this, and it is what keeps it in step.

use crate::device::{Device, DeviceId, DeviceState};
use crate::driver::Driver;
use crate::effects::{color_text, scale_color, Effects, Params, Rgb};
use crate::engine::Extras;
use crate::settings::{js_number, Shared};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::Duration;
use tokio::sync::{broadcast, watch, Notify};
use tokio::task::AbortHandle;
use tokio::time::{sleep, sleep_until, timeout, Instant};

const RING_ID: &str = "kraken-ring";
const KEYBOARD_ID: &str = "monsgeek-he";

/// How long the Kraken may take to answer. Pictures and GIFs take longer.
const KRAKEN_LIMIT: Duration = Duration::from_secs(60);
/// Between two frames for the ring or the keyboard: 30 fps, like everything
/// else.
const FRAME: Duration = Duration::from_millis(33);
/// An unchanged frame is sent again this often, in case the device lost it.
const RESEND: Duration = Duration::from_secs(2);
/// A tick this old is from before a long wait. The lighting may have stopped
/// since.
const STALE: Duration = Duration::from_millis(500);
/// From the last change to sending the cooler its animation: sliders send
/// dozens of changes a second.
const QUIET: Duration = Duration::from_millis(600);
/// Before asking for the LED counts again.
const ASK_AGAIN: Duration = Duration::from_secs(30);

type Callback = Arc<dyn Fn() + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Leds {
    ring: usize,
    /// On the Kraken's RGB fan port.
    fans: usize,
}

/// What the tasks and the engine's calls share. Held only for moments.
struct Known {
    kraken: Option<bool>,
    keyboard: Option<bool>,
    /// OpenRGB lists a Kraken, so it drives the ring.
    openrgb_has_kraken: bool,
    leds: Leds,
    /// The driver was asked for the LED counts.
    leds_asked: bool,
    /// Copied from the settings, see `ring_live`.
    ring_live: bool,
    /// The ring's look. None until it is listed, so that an old one is never
    /// sent when the Kraken comes back.
    look: Option<DeviceState>,
    /// The ring may have forgotten everything: next frame with a handshake.
    reset: bool,
    /// Send the cooler its animation even if it is the same.
    force: bool,
    /// While its driver has it open.
    keyboard_name: Option<String>,
}

impl Known {
    fn may_drive_ring(&self) -> bool {
        self.kraken != Some(false) && !self.openrgb_has_kraken
    }
}

/// The color stream to the keyboard.
struct Keys {
    effects: Effects,
    /// The last color and when it was sent. None if it has to be sent again.
    sent: Option<(String, f64)>,
    last_color: Option<String>,
}

pub struct SpecialDevices {
    shared: Arc<Shared>,
    kraken: Driver,
    keyboard: Driver,
    known: Mutex<Known>,
    keys: Mutex<Keys>,
    /// The engine's last tick for the ring: the effects' time, and when it came.
    tick: watch::Sender<(f64, Instant)>,
    ring_changed: Notify,
    keyboard_wanted: Notify,
    list_changed: Mutex<Option<Callback>>,
    tasks: Mutex<Vec<AbortHandle>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic elsewhere must not stop the lights.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl SpecialDevices {
    /// Needs to be called inside a tokio runtime. Starts no driver yet: the
    /// keyboard's starts with `set_present`, the Kraken's when it has something
    /// to do.
    pub fn new(shared: Arc<Shared>, kraken: Driver, keyboard: Driver) -> Arc<Self> {
        let ring_live = lock(&shared.settings).ring_live();
        let events = keyboard.events();
        let special = Arc::new(SpecialDevices {
            shared,
            kraken,
            keyboard,
            known: Mutex::new(Known {
                kraken: None,
                keyboard: None,
                openrgb_has_kraken: false,
                leds: Leds { ring: 24, fans: 0 },
                leds_asked: false,
                ring_live,
                look: None,
                reset: false,
                force: false,
                keyboard_name: None,
            }),
            keys: Mutex::new(Keys {
                effects: Effects::new(),
                sent: None,
                last_color: None,
            }),
            tick: watch::Sender::new((0.0, Instant::now())),
            ring_changed: Notify::new(),
            keyboard_wanted: Notify::new(),
            list_changed: Mutex::default(),
            tasks: Mutex::default(),
        });
        let s = || special.clone();
        *lock(&special.tasks) = vec![
            tokio::spawn(s().ring_loop(special.tick.subscribe())).abort_handle(),
            tokio::spawn(s().animation_loop()).abort_handle(),
            tokio::spawn(s().keyboard_loop(events)).abort_handle(),
        ];
        special
    }

    pub fn kraken(&self) -> Driver {
        self.kraken.clone()
    }

    pub fn keyboard(&self) -> Driver {
        self.keyboard.clone()
    }

    /// A settings command (kb_scan, kb_save, kb_restore) for the keyboard. Like
    /// `keyboard().request`, but starts no driver on a PC without a keyboard: it
    /// would leave the request open until it times out.
    pub async fn ask_keyboard(&self, msg: Value, limit: Duration) -> Result<Value, String> {
        // A driver that runs is asked all the same: it may have opened a keyboard
        // that was plugged in since the last look at the hardware.
        let absent = lock(&self.known).keyboard == Some(false);
        if absent && !self.keyboard.running() {
            return Err("MonsGeek keyboard not found (plug it in with the cable).".into());
        }
        self.keyboard.request(msg, limit).await
    }

    /// Which of the two this PC has; None if that isn't known, which counts as
    /// present. Call it again after each new look at the hardware, also without
    /// a change: it starts the keyboard's driver again if that has stopped.
    pub fn set_present(&self, kraken: Option<bool>, keyboard: Option<bool>) {
        let (came, went) = {
            let mut known = lock(&self.known);
            let before = known.kraken != Some(false);
            let now = kraken != Some(false);
            known.kraken = kraken;
            known.keyboard = keyboard;
            known.force |= now && !before;
            if !now {
                known.look = None;
            }
            (now && !before, before && !now)
        };
        if keyboard != Some(false) {
            self.keyboard_wanted.notify_one();
        }
        if came {
            self.ring_changed.notify_one();
        }
        if came || went {
            self.tell_list_changed();
        }
    }

    /// `f` is called when `devices` would answer differently: the keyboard came
    /// or went, the Kraken did, or its LED counts are known. It must not block.
    pub fn on_list_change(&self, f: Box<dyn Fn() + Send + Sync>) {
        *lock(&self.list_changed) = Some(f.into());
    }

    fn tell_list_changed(&self) {
        let f = lock(&self.list_changed).clone();
        if let Some(f) = f {
            f();
        }
    }

    /// For the About page. Null without a Kraken.
    pub fn ring_info(&self) -> Value {
        let known = lock(&self.known);
        if known.kraken == Some(false) {
            return Value::Null;
        }
        json!({"ring": known.leds.ring, "fans": known.leds.fans, "known": known.leds_asked})
    }

    /// Has the ring greeted again before its next frame, as it needs to be
    /// after sleep. `changed` with `force` does this too.
    pub fn reset_ring(&self) {
        lock(&self.known).reset = true;
    }

    /// Ends both drivers for good. The keyboard gets its last color to keep, so
    /// that it doesn't sit frozen while RGB Studio isn't running.
    pub async fn shutdown(&self) {
        for task in lock(&self.tasks).iter() {
            task.abort();
        }
        let quit = json!({"cmd": "quit"});
        let mut farewell = Vec::new();
        if lock(&self.known).keyboard_name.is_some() {
            let color = lock(&self.keys).last_color.clone();
            farewell.extend(color.map(|hex| json!({"cmd": "restore", "hex": hex})));
        }
        farewell.push(quit.clone());
        tokio::join!(
            self.kraken.shutdown(vec![quit]),
            self.keyboard.shutdown(farewell)
        );
    }

    /// Logs without touching the disk on this task.
    fn log(&self, msg: String) {
        let shared = self.shared.clone();
        tokio::task::spawn_blocking(move || shared.store.log(&msg));
    }

    // ---------- pump ring ----------

    /// Whether the ring is in live mode, and whether that is certain. The
    /// settings can be locked for a while during a save; the last known mode
    /// has to do then.
    fn ring_live(&self) -> (bool, bool) {
        let live = match self.shared.settings.try_lock() {
            Ok(settings) => Some(settings.ring_live()),
            Err(TryLockError::Poisoned(e)) => Some(e.into_inner().ring_live()),
            Err(TryLockError::WouldBlock) => None,
        };
        let mut known = lock(&self.known);
        if let Some(live) = live {
            // Coming from the cooler's own animation takes a handshake.
            known.reset |= live && !known.ring_live;
            known.ring_live = live;
        }
        (known.ring_live, live.is_some())
    }

    /// Live mode. Each frame waits for the cooler's answer to the one before:
    /// frames sent faster than it takes them are dropped, which looks frozen or
    /// choppy.
    async fn ring_loop(self: Arc<Self>, mut ticks: watch::Receiver<(f64, Instant)>) {
        let mut effects = Effects::new();
        let mut sent: Option<([Vec<String>; 2], Instant)> = None;
        let mut fails = 0;
        let mut next = Instant::now();
        loop {
            sleep_until(next).await;
            // The newest one; those that came in the meantime are skipped.
            if ticks.changed().await.is_err() {
                return;
            }
            let (t, at) = *ticks.borrow_and_update();
            let now = Instant::now();
            next = now + FRAME;
            let late = now - at;
            if late > STALE || !self.ring_live().0 {
                continue;
            }
            let (look, leds, reset) = {
                let mut known = lock(&self.known);
                let Some(look) = known.look.clone() else {
                    continue;
                };
                (look, known.leds, std::mem::take(&mut known.reset))
            };
            if reset {
                sent = None;
                fails = 0;
            }
            // In step with the other devices also if the tick had to wait.
            let frame = ring_frame(&mut effects, &look, leds, t + late.as_secs_f64());
            if sent
                .as_ref()
                .is_some_and(|(last, at)| *last == frame && now - *at < RESEND)
            {
                continue;
            }
            let [ring, fans] = &frame;
            let msg = leds_message(ring, fans, reset);
            match self.kraken.request(msg, KRAKEN_LIMIT).await {
                Ok(_) => {
                    sent = Some((frame, now));
                    fails = 0;
                    self.ask_for_leds();
                }
                Err(e) => {
                    fails += 1;
                    if fails == 1 || fails % 50 == 0 {
                        self.log(format!("kraken ring frame failed: {e}"));
                    }
                    next = Instant::now() + back_off(fails);
                }
            }
        }
    }

    /// Asks the driver, once, how many LEDs the ring and the fan port have.
    fn ask_for_leds(self: &Arc<Self>) {
        if std::mem::replace(&mut lock(&self.known).leds_asked, true) {
            return;
        }
        let this = self.clone();
        tokio::spawn(async move {
            let msg = json!({"cmd": "lightinfo"});
            match this.kraken.request(msg, KRAKEN_LIMIT).await {
                Ok(answer) => this.learn_leds(&answer["info"]),
                Err(e) => {
                    this.log(format!(
                        "kraken light info failed (using 24 LEDs, retry in 30 s): {e}"
                    ));
                    sleep(ASK_AGAIN).await;
                    lock(&this.known).leds_asked = false;
                }
            }
        });
    }

    fn learn_leds(&self, info: &Value) {
        if !info.is_object() {
            return;
        }
        let count = |key: &str| info.get(key).and_then(Value::as_u64).unwrap_or(0) as usize;
        let leds = Leds {
            ring: match count("ring") {
                0 => 24,
                n => n,
            },
            fans: count("fans"),
        };
        let before = std::mem::replace(&mut lock(&self.known).leds, leds);
        self.log(format!(
            "kraken lighting: ring {} LEDs, fan port {} LEDs",
            leds.ring, leds.fans
        ));
        if leds != before {
            self.tell_list_changed();
        }
    }

    /// Smooth mode: gives the cooler its animation, once per change.
    async fn animation_loop(self: Arc<Self>) {
        let mut effects = Effects::new();
        let mut shown = None;
        loop {
            self.ring_changed.notified().await;
            while timeout(QUIET, self.ring_changed.notified()).await.is_ok() {}
            let live = loop {
                match self.ring_live() {
                    (live, true) => break live,
                    _ => sleep(Duration::from_millis(20)).await,
                }
            };
            let (look, leds, force) = {
                let mut known = lock(&self.known);
                // Not listed; the first tick for it comes back here.
                let Some(look) = known.look.clone() else {
                    continue;
                };
                (look, known.leds, std::mem::take(&mut known.force))
            };
            if live {
                shown = None;
                continue;
            }
            let msg = firmware_ring(&look.effect_id, &look, leds.ring, &mut effects);
            if !force && shown.as_ref() == Some(&msg) {
                continue;
            }
            match self.kraken.request(msg.clone(), KRAKEN_LIMIT).await {
                Ok(_) => {
                    // A frame of single LEDs has no name of its own.
                    let mode = msg.get("mode").cloned().unwrap_or(json!("direct"));
                    self.shared.emit("ring-synced", mode);
                    shown = Some(msg);
                }
                Err(e) => {
                    self.log(format!("Kraken ring sync failed: {e}"));
                    self.shared.emit("ring-sync-failed", json!(e));
                }
            }
        }
    }

    // ---------- keyboard ----------

    /// Keeps track of whether the keyboard is there: its driver says "ready"
    /// when it has opened it and "error" when it has lost it, and goes on
    /// looking for it by itself.
    async fn keyboard_loop(self: Arc<Self>, mut events: broadcast::Receiver<Value>) {
        let mut last_error = String::new();
        loop {
            tokio::select! {
                () = self.keyboard_wanted.notified() => match self.keyboard.start().await {
                    Ok(()) => last_error.clear(),
                    Err(e) if e == last_error => {}
                    Err(e) => {
                        self.log(format!("keyboard driver not started: {e}"));
                        last_error = e;
                    }
                },
                event = events.recv() => match event {
                    Ok(event) => self.keyboard_event(&event),
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => return,
                },
            }
        }
    }

    fn keyboard_event(&self, event: &Value) {
        let ready = match event["event"].as_str() {
            Some("ready") => true,
            Some("error") => false,
            _ => return,
        };
        let had = {
            let mut known = lock(&self.known);
            let had = known.keyboard_name.is_some();
            let name = event["name"].as_str().filter(|name| !name.is_empty());
            known.keyboard_name = ready.then(|| match name {
                Some(name) => format!("MonsGeek {name}"),
                None => "MonsGeek M1 V5 HE".into(),
            });
            had
        };
        if had != ready {
            self.tell_list_changed();
        }
    }

    fn stream_keyboard(&self, st: &DeviceState, t: f64) {
        if lock(&self.known).keyboard_name.is_none() {
            return;
        }
        let mut keys = lock(&self.keys);
        let age = keys.sent.as_ref().map(|(_, at)| t - at);
        // A little less than a frame, as the times are not exact.
        if age.is_some_and(|age| (0.0..FRAME.as_secs_f64() * 0.9).contains(&age)) {
            return;
        }
        let mut color = Rgb::default();
        if st.enabled {
            // Without a pattern along the device it is one color.
            let params = Params {
                scale: 0.0,
                ..Params::from_json(&st.params)
            };
            let frame = keys
                .effects
                .render(&st.effect_id, t, 1, &params, KEYBOARD_ID, false);
            color = frame.first().copied().unwrap_or_default();
        }
        let hex = color.hex();
        let same = keys.sent.as_ref().is_some_and(|(last, _)| *last == hex);
        if same && age.is_some_and(|age| (0.0..RESEND.as_secs_f64()).contains(&age)) {
            return;
        }
        self.keyboard.send(json!({"cmd": "color", "hex": hex}));
        keys.last_color = Some(hex.clone());
        keys.sent = Some((hex, t));
    }
}

/// These only leave notes for the tasks, or put a line in the keyboard driver's
/// queue: the frame loop and the page's calls must not wait.
impl Extras for SpecialDevices {
    fn devices(&self, openrgb_has_kraken: bool) -> Vec<Device> {
        let mut known = lock(&self.known);
        known.openrgb_has_kraken = openrgb_has_kraken;
        if openrgb_has_kraken {
            known.look = None;
        }
        let mut list = Vec::new();
        if known.may_drive_ring() {
            let Leds { ring, fans } = known.leds;
            let and_fans = if fans > 0 { " + Fans" } else { "" };
            list.push(Device {
                kraken: true,
                led_count: ring + fans,
                ..device(
                    RING_ID,
                    format!("Kraken Elite \u{2014} Pump Ring{and_fans}"),
                    "AIO",
                    "kraken-usb-ring",
                )
            });
        }
        if let Some(name) = &known.keyboard_name {
            list.push(Device {
                monsgeek: true,
                ..device(KEYBOARD_ID, name.clone(), "Keyboard", "monsgeek-usb")
            });
        }
        list
    }

    fn stream(&self, d: &Device, st: &DeviceState, t: f64) {
        if d.monsgeek {
            self.stream_keyboard(st, t);
        } else if d.kraken {
            let first = {
                let mut known = lock(&self.known);
                if !known.may_drive_ring() {
                    return; // the list is about to change
                }
                known.look.replace(st.clone()).is_none()
            };
            if first {
                self.ring_changed.notify_one();
            }
            self.tick.send_replace((t, Instant::now()));
        }
    }

    fn changed(&self, d: &Device, st: &DeviceState, force: bool) {
        if d.monsgeek && force {
            lock(&self.keys).sent = None;
        } else if d.kraken {
            {
                let mut known = lock(&self.known);
                if !known.may_drive_ring() {
                    return;
                }
                known.look = Some(st.clone());
                known.reset |= force;
                known.force |= force;
            }
            self.ring_changed.notify_one();
        }
    }
}

fn device(id: &str, name: String, kind: &str, place: &str) -> Device {
    Device {
        id: DeviceId::Name(id.into()),
        name,
        kind: json!(kind),
        location: place.into(),
        serial: place.into(),
        led_count: 0,
        direct_mode: None,
        zones: Vec::new(),
        kraken: false,
        monsgeek: false,
    }
}

/// Gives the driver time to recover: it reopens the cooler after a few failed
/// frames.
fn back_off(fails: u32) -> Duration {
    Duration::from_millis(500) * fails.min(10)
}

/// The colors for the ring and for the fan port.
fn ring_frame(fx: &mut Effects, st: &DeviceState, leds: Leds, t: f64) -> [Vec<String>; 2] {
    if !st.enabled {
        return [leds.ring, leds.fans].map(|n| vec![Rgb::default().hex(); n]);
    }
    let params = Params::from_json(&st.params);
    let mut draw = |count, key, ring| {
        let frame = fx.render(&st.effect_id, t, count, &params, key, ring);
        frame.into_iter().map(Rgb::hex).collect()
    };
    [
        draw(leds.ring, RING_ID, true),
        draw(leds.fans, "kraken-ring|fans", false),
    ]
}

fn leds_message(ring: &[String], fans: &[String], reinit: bool) -> Value {
    json!({"cmd": "leds", "ring": ring, "fans": fans, "reinit": reinit})
}

/// The closest thing to an effect that the cooler can do by itself. For
/// Gradient, which stands still, that is one frame of single LEDs.
pub fn firmware_ring(effect: &str, st: &DeviceState, leds: usize, fx: &mut Effects) -> Value {
    if st.enabled && effect == "gradient" {
        let params = Params::from_json(&st.params);
        let frame = fx.render(effect, 0.0, leds, &params, RING_ID, true);
        let ring: Vec<String> = frame.into_iter().map(Rgb::hex).collect();
        return leds_message(&ring, &[], true);
    }
    // The animation, and how many of the effect's colors it takes.
    let (mode, take) = match effect {
        _ if !st.enabled => ("off", 0),
        "off" => ("off", 0),
        "rainbowWave" => ("rainbow-flow", 0),
        "spectrumCycle" => ("spectrum-wave", 0),
        "breathing" => ("breathing", 8),
        "comet" | "scanner" => ("marquee-3", 1),
        "sparkle" | "twinkle" => ("starry-night", 1),
        "colorCycle" | "colorShiftWave" | "aurora" => ("fading", 8),
        "heartbeat" | "wave" => ("pulse", 1),
        "chase" => ("alternating-3", 2),
        "candle" | "fire" => ("candle", 1),
        _ => ("fixed", 1),
    };
    let own = match st.params.get("colors").and_then(Value::as_array) {
        _ if effect == "fire" => vec!["#ff6a00".to_string()],
        // An empty list stays empty: the cooler has a color for that.
        Some(colors) => colors.iter().map(color_text).collect(),
        None => vec!["#ff0000".to_string()],
    };
    let number = |key: &str, default: f64| match st.params.get(key) {
        None | Some(Value::Null) => default,
        Some(v) => js_number(v).unwrap_or(default),
    };
    let brightness = number("brightness", 100.0) / 100.0;
    let colors: Vec<String> = own
        .iter()
        .take(take)
        .map(|c| scale_color(Rgb::from_hex(c), brightness).hex())
        .collect();
    // The cooler has 5 speeds, slowest to fastest.
    let speed = match number("speed", 50.0) {
        s if s < 15.0 => 0,
        s if s < 35.0 => 1,
        s if s < 60.0 => 2,
        s if s < 85.0 => 3,
        _ => 4,
    };
    json!({"cmd": "ring", "mode": mode, "colors": colors, "speed": speed})
}
