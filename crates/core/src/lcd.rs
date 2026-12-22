//! The cooler's screen: the picture or GIF on it, the overlay that draws over
//! that picture, and the screen's settings.
//!
//! Whatever changes the screen takes its turn, so that an overlay frame can
//! never land on top of a picture that was sent after it.

use crate::driver::Driver;
use crate::overlay::{
    default_layout, frame_key, render, Clock, FontVec, Overlay, RgbImage, Sensors, SIDE,
};
use crate::settings::{js_number, truthy, Shared};
use base64::Engine as _;
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageReader};
use serde_json::{json, Map, Value};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;
use tokio::sync::{watch, Mutex as AsyncMutex};
use tokio::task::{spawn_blocking, JoinHandle};
use tokio::time::{interval_at, sleep, Instant, MissedTickBehavior};

/// The cooler is sometimes still busy right after boot.
const BUSY_WAIT: Duration = Duration::from_secs(8);
/// The shortest and longest the page offers, and what it starts with.
const INTERVALS: (u64, u64) = (2000, 5000);
const INTERVAL: u64 = 3000;
/// Larger pictures are not opened for the overlay.
const MAX_SIDE: u32 = 16384;
const MAX_MEMORY: u64 = 512 << 20;

const LAYOUT: &str = "lcdOverlay";
const MEDIA: &str = "lcdMedia";

type PcSensors = Box<dyn Fn() -> (Option<f64>, Option<f64>) + Send + Sync>;
type ReadClock = Box<dyn Fn() -> Clock + Send + Sync>;

/// The picture or GIF the user put on the screen.
#[derive(Debug, Clone)]
struct Media {
    /// "image" or "gif".
    kind: String,
    path: String,
    /// Counts the pictures sent, as one file can be sent again, changed.
    number: u64,
}

impl Media {
    fn to_json(&self) -> Value {
        json!({"type": self.kind, "path": self.path})
    }
}

/// How long the driver gets to answer.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub ask: Duration,
    /// A picture or GIF takes the cooler a while to store.
    pub upload: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            ask: Duration::from_secs(60),
            upload: Duration::from_secs(180),
        }
    }
}

/// What the running overlay is told.
#[derive(Debug, Clone, Copy)]
struct Control {
    stop: bool,
    interval: Duration,
}

struct State {
    media: Option<Media>,
    on: bool,
    /// Why the overlay or the last restore of the media failed.
    error: Option<String>,
    /// The last thing to say about putting the media back after a start.
    restore: Option<Value>,
    show_media: bool,
    interval_ms: u64,
    sensors: Sensors,
    control: Option<watch::Sender<Control>>,
    /// How often the user has put something on the screen.
    actions: u64,
    started: bool,
    font_noted: bool,
}

pub struct Lcd {
    me: Weak<Lcd>,
    shared: Arc<Shared>,
    kraken: Driver,
    pc_sensors: PcSensors,
    clock: ReadClock,
    font: Option<FontVec>,
    limits: Limits,
    state: Mutex<State>,
    /// The media as the overlay draws it, by its number.
    decoded: Mutex<Option<(u64, Option<Arc<RgbImage>>)>>,
    /// Held while the overlay is switched or a picture sent, one after the
    /// other. It owns the one overlay task.
    switching: AsyncMutex<Option<JoinHandle<()>>>,
    /// Held while something is on its way to the screen.
    screen: AsyncMutex<()>,
    /// Keeps saves of the layout in order.
    saving: AsyncMutex<()>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Lcd {
    pub fn new(
        shared: Arc<Shared>,
        kraken: Driver,
        pc_sensors: PcSensors,
        clock: ReadClock,
        font: Option<FontVec>,
    ) -> Arc<Lcd> {
        Lcd::with_limits(shared, kraken, pc_sensors, clock, font, Limits::default())
    }

    /// `new` with other time limits than the usual ones.
    pub fn with_limits(
        shared: Arc<Shared>,
        kraken: Driver,
        pc_sensors: PcSensors,
        clock: ReadClock,
        font: Option<FontVec>,
        limits: Limits,
    ) -> Arc<Lcd> {
        let media = saved_media(lock(&shared.settings).get());
        let state = State {
            media,
            on: false,
            error: None,
            restore: None,
            show_media: true,
            interval_ms: INTERVAL,
            sensors: Sensors::default(),
            control: None,
            actions: 0,
            started: false,
            font_noted: false,
        };
        Arc::new_cyclic(|me| Lcd {
            me: me.clone(),
            shared,
            kraken,
            pc_sensors,
            clock,
            font,
            limits,
            state: Mutex::new(state),
            decoded: Mutex::default(),
            switching: AsyncMutex::default(),
            screen: AsyncMutex::default(),
            saving: AsyncMutex::default(),
        })
    }

    /// Puts the saved picture or GIF back on the screen. The overlay stays off.
    /// Only the first call does anything. Must run inside a tokio runtime.
    pub fn start(&self) {
        if std::mem::replace(&mut lock(&self.state).started, true) {
            return;
        }
        if let Some(lcd) = self.me.upgrade() {
            tokio::spawn(async move { lcd.restore().await });
        }
    }

    /// One of the page's `lcd:` calls, with its arguments as an array.
    pub async fn command(&self, name: &str, args: Value) -> Value {
        let arg = &args[0];
        let result = match name {
            "init" => self
                .ask_in_line(json!({"cmd": "status"}))
                .await
                .map(|_| json!("Kraken driver connected.")),
            "status" => self
                .ask_in_line(json!({"cmd": "status"}))
                .await
                .map(cooler_status),
            "liquid" => Ok(json!(
                "Native liquid-temp mode is a liquidctl feature — use the sensor overlay instead."
            )),
            "brightness" | "orientation" => self.done(name, "value", number(arg)).await,
            "gif" => self.send_media("gif", arg).await,
            "image" => self.send_media("image", arg).await,
            "pushFrame" => {
                let url = arg.as_str().unwrap_or("");
                let png = url.strip_prefix("data:image/png;base64,").unwrap_or(url);
                let _screen = self.screen.lock().await;
                self.ask(json!({"cmd": "frame", "png": png}))
                    .await
                    .map(|_| json!("ok"))
            }
            "ring" => self.ring(&args).await,
            "info" => self
                .ask_in_line(json!({"cmd": "lcdinfo"}))
                .await
                .map(|r| r["info"].clone()),
            "overlayGet" => Ok(self.overlay_settings()),
            "overlaySet" => self.overlay_set(arg).await,
            "overlayRun" if truthy(&arg["on"]) => Ok(self.turn_on().await),
            "overlayRun" => self.turn_off().await,
            _ => Err(format!("Unknown LCD command: {name}")),
        };
        match result {
            Ok(result) => json!({"ok": true, "result": result}),
            Err(error) => json!({"ok": false, "error": error}),
        }
    }

    pub fn status(&self) -> Value {
        let state = lock(&self.state);
        let mut status = json!({
            "on": state.on,
            "media": state.media.as_ref().map(Media::to_json),
            "showMedia": state.show_media,
            "intervalMs": state.interval_ms,
        });
        if let Some(error) = &state.error {
            status["error"] = json!(error);
        }
        if let Some(restore) = &state.restore {
            status["restore"] = restore.clone();
        }
        status
    }

    async fn ask(&self, msg: Value) -> Result<Value, String> {
        self.kraken.request(msg, self.limits.ask).await
    }

    /// For commands that don't wait for the screen. The driver does one thing
    /// at a time and the limit counts from now, so it has to cover an upload
    /// that is ahead: the command is carried out after it all the same.
    async fn ask_in_line(&self, msg: Value) -> Result<Value, String> {
        let limit = self.limits.upload + self.limits.ask;
        self.kraken.request(msg, limit).await
    }

    /// A command whose answer only says that it worked.
    async fn done(&self, cmd: &str, key: &str, value: Value) -> Result<Value, String> {
        let mut msg = json!({ "cmd": cmd });
        msg[key] = value;
        self.ask_in_line(msg).await.map(|_| json!("ok"))
    }

    async fn ring(&self, args: &Value) -> Result<Value, String> {
        let colors = match &args[1] {
            Value::Array(colors) => colors.iter().collect(),
            color if truthy(color) => vec![color],
            _ => Vec::new(),
        };
        let colors: Vec<String> = colors
            .iter()
            .map(|c| {
                let text = c.as_str().map_or_else(|| c.to_string(), str::to_string);
                text.replacen('#', "", 1)
            })
            .collect();
        let mut msg = json!({"cmd": "ring", "mode": args[0], "colors": colors});
        if !args[2].is_null() {
            msg["speed"] = args[2].clone();
        }
        self.ask_in_line(msg).await.map(|_| json!("ok"))
    }

    // ---------- the picture or GIF ----------

    async fn send_media(&self, kind: &str, path: &Value) -> Result<Value, String> {
        let mut running = self.switching.lock().await;
        acted(&mut lock(&self.state));
        // The overlay would draw over it again.
        if self.halt(&mut running).await {
            lock(&self.state).on = false;
            self.emit_overlay();
        }
        let _screen = self.screen.lock().await;
        self.upload(kind, path.clone()).await?;
        if let Some(path) = path.as_str() {
            let media = {
                let mut state = lock(&self.state);
                let number = state.media.as_ref().map_or(0, |m| m.number + 1);
                let media = Media {
                    kind: kind.into(),
                    path: path.into(),
                    number,
                };
                state.media = Some(media.clone());
                state.error = None;
                media
            };
            self.save(MEDIA, media.to_json()).await;
        }
        let sent = if kind == "gif" { "GIF" } else { "Image" };
        Ok(json!(format!("{sent} sent.")))
    }

    async fn upload(&self, kind: &str, path: Value) -> Result<(), String> {
        let msg = json!({"cmd": kind, "path": path});
        self.kraken
            .request(msg, self.limits.upload)
            .await
            .map(|_| ())
    }

    /// Writes a setting. It touches files, so not on an async worker.
    async fn save(&self, key: &'static str, value: Value) {
        let shared = self.shared.clone();
        let saved = spawn_blocking(move || {
            let partial = Map::from_iter([(key.to_string(), value)]);
            shared.update_settings(&partial);
        });
        let _ = saved.await;
    }

    /// Sends the saved media after a start, and once more if the screen was
    /// busy. Whatever the user does meanwhile has the last word.
    async fn restore(&self) {
        for last_try in [false, true] {
            {
                let _switching = self.switching.lock().await;
                let media = {
                    let state = lock(&self.state);
                    if state.actions != 0 || state.on {
                        return;
                    }
                    state.media.clone()
                };
                let Some(media) = media else { return };
                let Media { kind, path, .. } = media;
                if let Err(why) = still_there(&path).await {
                    let message = format!("Could not restore your {kind}: {why}");
                    return self.report(message, true);
                }
                let _screen = self.screen.lock().await;
                match self.upload(&kind, json!(path)).await {
                    Ok(()) => {
                        let message = format!("Restored your {kind} on the LCD.");
                        return self.report(message, false);
                    }
                    Err(e) if last_try => {
                        let message = format!("Could not restore your {kind}: {e}");
                        return self.report(message, true);
                    }
                    Err(_) => {
                        let message = format!(
                            "The screen was busy — trying your {kind} again in a few seconds…"
                        );
                        self.report(message, false);
                    }
                }
            }
            sleep(BUSY_WAIT).await;
        }
    }

    /// Tells the page how putting the media back went. Kept for `status` too,
    /// as at a start there may be no page yet.
    fn report(&self, message: String, error: bool) {
        let restore = json!({"message": message, "error": error});
        {
            let mut state = lock(&self.state);
            state.restore = Some(restore.clone());
            state.error = error.then(|| message.clone());
        }
        if error {
            self.shared.store.log(&message);
        }
        self.shared.emit("lcd-restore", restore);
    }

    // ---------- the overlay ----------

    fn overlay_settings(&self) -> Value {
        let layout = stored_layout(lock(&self.shared.settings).get());
        let state = lock(&self.state);
        json!({
            "layout": layout,
            "showMedia": state.show_media,
            "intervalMs": state.interval_ms,
        })
    }

    /// Takes what is given of `{layout, showMedia, intervalMs}`. Only the
    /// layout is saved. A running overlay picks it up at its next look, so that
    /// editing never makes it send more often.
    async fn overlay_set(&self, new: &Value) -> Result<Value, String> {
        let layout = new.get("layout");
        if layout.is_some_and(|l| !l.is_object()) {
            return Err("That is not an overlay layout.".into());
        }
        let _saving = self.saving.lock().await;
        {
            let mut state = lock(&self.state);
            if let Some(show) = new.get("showMedia") {
                state.show_media = truthy(show);
            }
            let ms = new.get("intervalMs").and_then(js_number);
            if let Some(ms) = ms.filter(|ms| !ms.is_nan()) {
                state.interval_ms = (ms as u64).clamp(INTERVALS.0, INTERVALS.1);
                let interval = Duration::from_millis(state.interval_ms);
                if let Some(control) = &state.control {
                    control.send_if_modified(|c| {
                        let changed = c.interval != interval;
                        c.interval = interval;
                        changed
                    });
                }
            }
        }
        if let Some(layout) = layout {
            self.save(LAYOUT, layout.clone()).await;
        }
        Ok(self.overlay_settings())
    }

    async fn turn_on(&self) -> Value {
        let mut running = self.switching.lock().await;
        if lock(&self.state).on {
            return self.status();
        }
        self.halt(&mut running).await; // what is left of one that failed
        let (control, note_font) = {
            let mut state = lock(&self.state);
            acted(&mut state);
            state.on = true;
            state.error = None;
            let interval = Duration::from_millis(state.interval_ms);
            let (control, told) = watch::channel(Control {
                stop: false,
                interval,
            });
            state.control = Some(control);
            let note = self.font.is_none() && !std::mem::replace(&mut state.font_noted, true);
            (told, note)
        };
        if note_font {
            self.shared
                .store
                .log("the LCD overlay has no font, so it is drawn without text");
        }
        self.emit_overlay();
        if let Some(lcd) = self.me.upgrade() {
            *running = Some(tokio::spawn(lcd.run(control)));
        }
        self.status()
    }

    /// Ends the overlay task, after the push it may be in. True if the overlay
    /// was still on, which it then still says.
    async fn halt(&self, running: &mut Option<JoinHandle<()>>) -> bool {
        if let Some(control) = lock(&self.state).control.take() {
            control.send_modify(|c| c.stop = true);
        }
        if let Some(task) = running.take() {
            let _ = task.await;
        }
        lock(&self.state).on
    }

    /// Ends the overlay and puts the picture or GIF back, rather than leaving
    /// the last overlay frame up.
    async fn turn_off(&self) -> Result<Value, String> {
        let mut running = self.switching.lock().await;
        if !self.halt(&mut running).await {
            return Ok(self.status());
        }
        let media = {
            let mut state = lock(&self.state);
            acted(&mut state);
            state.on = false;
            state.media.clone()
        };
        let restored = match media {
            Some(media) => {
                let _screen = self.screen.lock().await;
                match still_there(&media.path).await {
                    Ok(()) => self.upload(&media.kind, json!(media.path)).await,
                    gone => gone,
                }
            }
            None => Ok(()),
        };
        lock(&self.state).error = restored.clone().err();
        self.emit_overlay();
        restored.map(|()| self.status())
    }

    fn emit_overlay(&self) {
        let payload = {
            let state = lock(&self.state);
            match &state.error {
                Some(error) => json!({"on": state.on, "error": error}),
                None => json!({"on": state.on}),
            }
        };
        self.shared.emit("lcd-overlay", payload);
    }

    /// The overlay task: looks at once and then at every interval, and sends a
    /// frame when it would differ from the one on the screen.
    async fn run(self: Arc<Self>, mut control: watch::Receiver<Control>) {
        let mut period = control.borrow().interval;
        let mut ticks = interval_at(Instant::now(), period);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut shown = None;
        loop {
            tokio::select! {
                biased;
                changed = control.changed() => {
                    let now = *control.borrow_and_update();
                    if changed.is_err() || now.stop {
                        return;
                    }
                    if now.interval != period {
                        period = now.interval;
                        ticks = interval_at(Instant::now() + period, period);
                        ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
                    }
                }
                _ = ticks.tick() => {
                    if let Err(error) = self.look(&control, &mut shown).await {
                        return self.failed(&control, error);
                    }
                }
            }
        }
    }

    async fn look(
        self: &Arc<Self>,
        control: &watch::Receiver<Control>,
        shown: &mut Option<String>,
    ) -> Result<(), String> {
        // Asking the cooler can be given up when told to stop; a push can't.
        let mut stop = control.clone();
        tokio::select! {
            _ = stop.wait_for(|c| c.stop) => return Ok(()),
            () = self.read_sensors() => {}
        }
        let lcd = self.clone();
        let last = shown.clone();
        let frame = spawn_blocking(move || lcd.compose(last.as_deref()))
            .await
            .map_err(|e| format!("Could not draw the overlay: {e}"))??;
        let Some((key, png)) = frame else {
            return Ok(());
        };
        let _screen = self.screen.lock().await;
        if control.borrow().stop {
            return Ok(());
        }
        self.ask(json!({"cmd": "frame", "png": png})).await?;
        *shown = Some(key);
        Ok(())
    }

    /// A reading that can't be had keeps its last value, as in the page.
    async fn read_sensors(&self) {
        let cooler = self.ask(json!({"cmd": "status"})).await.ok();
        let (cpu, gpu) = (self.pc_sensors)();
        let mut state = lock(&self.state);
        if let Some(status) = cooler.as_ref().map(|r| &r["status"]) {
            if status.is_object() {
                state.sensors.liquid = status["liquid"].as_f64();
                state.sensors.pump = status["pump"].as_f64();
            }
        }
        state.sensors.cpu = cpu;
        state.sensors.gpu = gpu;
    }

    /// The next frame and its key, unless it is what `shown` stands for.
    /// Decodes, draws and encodes: not for an async worker.
    fn compose(&self, shown: Option<&str>) -> Result<Option<(String, String)>, String> {
        let layout = stored_layout(lock(&self.shared.settings).get());
        let (overlay, sensors, media) = {
            let state = lock(&self.state);
            let overlay = Overlay::from_layout(&layout, state.show_media, state.interval_ms);
            (overlay, state.sensors, state.media.clone())
        };
        let clock = (self.clock)();
        let key = format!(
            "{} {:?}",
            frame_key(&overlay, &sensors, &clock),
            media.as_ref().map(|m| &m.path)
        );
        if shown == Some(&key) {
            return Ok(None);
        }
        let picture = media.as_ref().and_then(|m| self.picture(m));
        let font = self.font.as_ref();
        let frame = render(&overlay, picture.as_deref(), &sensors, &clock, font);
        let mut png = Vec::new();
        frame
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .map_err(|e| format!("Could not draw the overlay: {e}"))?;
        let png = base64::engine::general_purpose::STANDARD.encode(png);
        Ok(Some((key, png)))
    }

    /// The media as a background, decoded once. None if it can't be read.
    fn picture(&self, media: &Media) -> Option<Arc<RgbImage>> {
        let mut decoded = lock(&self.decoded);
        match &*decoded {
            Some((number, picture)) if *number == media.number => picture.clone(),
            _ => {
                let picture = match decode(&media.path) {
                    Ok(picture) => Some(Arc::new(picture)),
                    Err(e) => {
                        self.shared.store.log(&format!(
                            "the overlay can't show {}, so its background is black: {e}",
                            media.path
                        ));
                        None
                    }
                };
                *decoded = Some((media.number, picture.clone()));
                picture
            }
        }
    }

    /// Stops the overlay after a push that did not work.
    fn failed(&self, control: &watch::Receiver<Control>, error: String) {
        {
            let mut state = lock(&self.state);
            // Told to stop meanwhile: whoever did that has the say.
            if control.borrow().stop {
                return;
            }
            state.on = false;
            state.error = Some(error.clone());
        }
        self.shared
            .store
            .log(&format!("LCD overlay failed: {error}"));
        self.emit_overlay();
    }
}

/// Notes that the user put something on the screen, which ends a restore that
/// is still waiting to try again.
fn acted(state: &mut State) {
    state.actions += 1;
    state.restore = None;
}

/// A clear reason if the media can no longer be sent.
async fn still_there(path: &str) -> Result<(), String> {
    let file = path.to_string();
    let there = spawn_blocking(move || std::path::Path::new(&file).is_file()).await;
    if there.unwrap_or(false) {
        Ok(())
    } else {
        Err(format!(
            "the file was moved or deleted ({path}). Pick it again."
        ))
    }
}

fn saved_media(settings: &Map<String, Value>) -> Option<Media> {
    let saved = settings.get(MEDIA)?;
    let path = saved["path"].as_str().filter(|p| !p.is_empty())?;
    let kind = if saved["type"] == "gif" {
        "gif"
    } else {
        "image"
    };
    Some(Media {
        kind: kind.into(),
        path: path.into(),
        number: 0,
    })
}

fn stored_layout(settings: &Map<String, Value>) -> Value {
    let stored = settings.get(LAYOUT).filter(|l| l.is_object());
    stored.cloned().unwrap_or_else(default_layout)
}

/// The number JavaScript's `+value` gives, whole ones without a fraction.
fn number(v: &Value) -> Value {
    match js_number(v) {
        Some(n) if n.fract() == 0.0 && n.abs() < 1e15 => json!(n as i64),
        n => json!(n),
    }
}

/// The driver's status in the shape the page was written for.
fn cooler_status(reply: Value) -> Value {
    let st = &reply["status"];
    if !st.is_object() {
        return json!({"raw": "No status yet from Kraken (try again)."});
    }
    let text = |v: &Value| match v.as_f64() {
        Some(n) => n.to_string(),
        None => v.to_string(),
    };
    let (liquid, pump) = (&st["liquid"], &st["pump"]);
    json!({
        "raw": format!(
            "Liquid temperature    {} °C\nPump speed            {} rpm",
            text(liquid),
            text(pump)
        ),
        "Liquid temperature": {"value": liquid, "unit": "°C"},
        "Pump speed": {"value": pump, "unit": "rpm"},
    })
}

/// The first frame of a picture or GIF, the right way up, over black and in
/// the screen's size.
fn decode(path: &str) -> Result<RgbImage, String> {
    let why = |e: image::ImageError| e.to_string();
    if !std::fs::metadata(path).is_ok_and(|m| m.is_file()) {
        return Err("there is no such file".into());
    }
    let mut reader = ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_MEMORY);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(why)?;
    if decoder.total_bytes() > MAX_MEMORY {
        return Err("the picture is too large".into());
    }
    // The page's canvas turns a photo as its camera noted.
    let orientation = decoder.orientation().map_err(why)?;
    let mut picture = DynamicImage::from_decoder(decoder).map_err(why)?;
    picture.apply_orientation(orientation);
    let small = picture.resize_exact(SIDE, SIDE, FilterType::Triangle);
    drop(picture);
    let mut over_black = RgbImage::new(SIDE, SIDE);
    for (to, from) in over_black.pixels_mut().zip(small.to_rgba8().pixels()) {
        let [r, g, b, a] = from.0;
        to.0 = [r, g, b].map(|c| ((u16::from(c) * u16::from(a) + 127) / 255) as u8);
    }
    Ok(over_black)
}
