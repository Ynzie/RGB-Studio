//! The LCD overlay: what is drawn, and what is sent to the cooler when. The
//! cooler is a real python3 running fixtures/echo_driver.py.

mod common;

use base64::Engine as _;
use common::DataDir;
use image::{Rgb, RgbImage};
use rgb_core::driver::{Driver, DriverSpec, KRAKEN};
use rgb_core::lcd::{Lcd, Limits};
use rgb_core::overlay::{
    default_layout, draw, element_text, Clock, Element, FontVec, Overlay, Sensors,
};
use rgb_core::settings::{Shared, UiEvent};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;
use tokio::time::{sleep, Instant};

const FONT: &[u8] = include_bytes!("fixtures/DejaVuSans-Bold.ttf");

fn font() -> FontVec {
    FontVec::try_from_vec(FONT.to_vec()).unwrap()
}

fn sensors() -> Sensors {
    Sensors {
        cpu: Some(61.4),
        gpu: Some(48.0),
        liquid: Some(33.25),
        pump: Some(2400.0),
    }
}

fn clock() -> Clock {
    Clock {
        time: "07:05 PM".into(),
        date: "12/22/2026".into(),
    }
}

fn overlay(elements: Value) -> Overlay {
    Overlay::from_layout(&json!({ "elements": elements }), true, 3000)
}

fn element(v: Value) -> Element {
    overlay(json!([v])).elements.remove(0)
}

fn text(t: &str) -> String {
    element_text(
        &element(json!({"type": "text", "text": t})),
        &sensors(),
        &clock(),
    )
}

#[test]
fn text_tokens() {
    assert_eq!(text("{cpu} {liquid} {pump}"), "61° 33.3° 2400 rpm");
    assert_eq!(
        text("{GPU} at {Time}, {date}"),
        "48° at 07:05 PM, 12/22/2026"
    );
    assert_eq!(text("{fan} {cpu"), "{fan} {cpu");
    let none = element(json!({"type": "text", "text": "{cpu} {gpu} {liquid} {pump}"}));
    assert_eq!(
        element_text(&none, &Sensors::default(), &clock()),
        "-- -- -- --"
    );
}

#[test]
fn numbers_read_as_the_page_wrote_them() {
    let metric = |m: &str, v: f64| {
        let s = Sensors {
            cpu: Some(v),
            gpu: Some(v),
            liquid: Some(v),
            pump: Some(v),
        };
        element_text(
            &element(json!({"type": "metric", "metric": m})),
            &s,
            &clock(),
        )
    };
    // What node gives for toFixed and Math.round.
    assert_eq!(metric("cpu", 61.5), "62°");
    assert_eq!(metric("cpu", 62.5), "63°");
    assert_eq!(metric("gpu", 0.5), "1°");
    assert_eq!(metric("liquid", 33.25), "33.3°");
    assert_eq!(metric("liquid", 33.75), "33.8°");
    assert_eq!(metric("liquid", 33.35), "33.4°");
    assert_eq!(metric("liquid", 45.05), "45.0°");
    assert_eq!(metric("liquid", -2.25), "-2.3°");
    assert_eq!(metric("liquid", 30.0), "30.0°");
    assert_eq!(metric("pump", 1234.5), "1235 rpm");
    assert_eq!(metric("pump", 2399.49), "2399 rpm");
    assert_eq!(metric("cpu", f64::NAN), "--");
    assert_eq!(metric("fan", 1.0), "--");
}

fn gauge(liquid: Option<f64>) -> RgbImage {
    let o = overlay(json!([
        {"type": "gauge", "metric": "liquid", "x": 320, "y": 320, "size": 200, "color": "#ff0000", "max": 60}
    ]));
    let s = Sensors {
        liquid,
        ..Sensors::default()
    };
    draw(&o, None, &s, &clock(), &font())
}

/// The pixel on the ring, a given part of a turn from the top.
fn on_ring(img: &RgbImage, turn: f64) -> [u8; 3] {
    let a = turn * std::f64::consts::TAU;
    let (x, y) = (320.0 + 200.0 * a.sin(), 320.0 - 200.0 * a.cos());
    img.get_pixel(x as u32, y as u32).0
}

#[test]
fn gauge_covers_the_right_arc() {
    const RED: [u8; 3] = [255, 0, 0];
    const TRACK: [u8; 3] = [33, 33, 33];
    let empty = gauge(Some(20.0));
    let half = gauge(Some(40.0));
    let full = gauge(Some(75.0));
    for turn in [0.02, 0.25, 0.48, 0.52, 0.75, 0.98] {
        assert_eq!(on_ring(&empty, turn), TRACK, "empty at {turn}");
        assert_eq!(on_ring(&full, turn), RED, "full at {turn}");
        let want = if turn < 0.5 { RED } else { TRACK };
        assert_eq!(on_ring(&half, turn), want, "half at {turn}");
    }
    assert_eq!(on_ring(&gauge(None), 0.25), TRACK);
    // 14 px wide, centred on the radius.
    assert_eq!(full.get_pixel(320, 114).0, RED);
    assert_eq!(full.get_pixel(320, 126).0, RED);
    assert_eq!(full.get_pixel(320, 111).0, [0, 0, 0]);
    assert_eq!(full.get_pixel(320, 129).0, [0, 0, 0]);
}

/// Left, top, right and bottom of what was drawn on black.
fn ink(img: &RgbImage) -> (u32, u32, u32, u32) {
    let mut b = (640, 640, 0, 0);
    for (x, y, p) in img.enumerate_pixels() {
        if p.0.iter().any(|c| *c > 40) {
            b = (b.0.min(x), b.1.min(y), b.2.max(x + 1), b.3.max(y + 1));
        }
    }
    b
}

#[test]
fn text_is_centred() {
    let o = overlay(json!([
        {"type": "text", "text": "HHHH", "x": 250, "y": 400, "size": 100, "color": "#ffffff"}
    ]));
    let img = draw(&o, None, &sensors(), &clock(), &font());
    let (left, top, right, bottom) = ink(&img);
    assert!(((left + right) as f64 / 2.0 - 250.0).abs() <= 2.0);
    // The baseline is at y, and DejaVu's capitals are 0.729 of the size.
    assert!((bottom as f64 - 400.0).abs() <= 2.0, "{bottom}");
    assert!((top as f64 - 327.1).abs() <= 2.0, "{top}");
}

#[test]
fn odd_layouts_are_drawn_as_far_as_they_can_be() {
    let layout = json!([
        null, 7, "x", [], {},
        {"type": "sparkle", "x": 1, "y": 2},
        {"type": "text", "text": 5, "x": "320", "y": 320, "size": "90"},
        {"type": "text", "text": "A".repeat(100_000), "x": 320, "y": 100, "size": 1e300, "color": 7},
        {"type": "text", "text": "off", "x": -1e300, "y": 1e300, "size": 50},
        {"type": "metric", "metric": 3, "x": null, "y": {}, "size": -4},
        {"type": "clock", "x": 320, "y": 320, "size": "NaN", "color": "red"},
        {"type": "gauge", "metric": "liquid", "x": 320, "y": 320, "size": -5},
        {"type": "gauge", "metric": "liquid", "x": 1e308, "y": 320, "size": 1e308, "max": 20},
        {"type": "gauge", "x": 320, "y": 320, "size": 100, "color": "#zzz", "max": "no"},
    ]);
    let o = overlay(layout);
    let img = draw(&o, None, &sensors(), &clock(), &font());
    assert_eq!(img.dimensions(), (640, 640));
    // The last gauge is usable: its track is there.
    assert_eq!(img.get_pixel(320, 220).0, [33, 33, 33]);
    for bad in [json!(null), json!({}), json!({"elements": 3}), json!([1])] {
        let o = Overlay::from_layout(&bad, true, 3000);
        draw(&o, None, &sensors(), &clock(), &font());
    }
}

#[test]
fn media_is_dimmed_towards_the_middle() {
    let white = RgbImage::from_pixel(64, 64, Rgb([200, 200, 200]));
    let o = overlay(json!([]));
    let img = draw(&o, Some(&white), &sensors(), &clock(), &font());
    assert_eq!(img.get_pixel(320, 340).0, [110, 110, 110]); // 45 % darker
    assert_eq!(img.get_pixel(320, 500).0, [155, 155, 155]); // half way out
    assert_eq!(img.get_pixel(5, 5).0, [200, 200, 200]);
    let hidden = Overlay {
        show_media: false,
        ..o
    };
    let img = draw(&hidden, Some(&white), &sensors(), &clock(), &font());
    assert_eq!(img.get_pixel(5, 5).0, [0, 0, 0]);
}

// ---------- the screen ----------

const LONG: Duration = Duration::from_secs(20);

struct Screen {
    lcd: Arc<Lcd>,
    shared: Arc<Shared>,
    driver: Driver,
    events: broadcast::Receiver<UiEvent>,
    dir: Arc<DataDir>,
}

impl Screen {
    fn new(options: &[&str]) -> Screen {
        Screen::in_dir(Arc::new(DataDir::new()), options, Some(font()))
    }

    /// A start of the app on the data folder.
    fn in_dir(dir: Arc<DataDir>, options: &[&str], font: Option<FontVec>) -> Screen {
        Screen::with_clock(dir, options, font, Box::new(clock))
    }

    fn with_clock(
        dir: Arc<DataDir>,
        options: &[&str],
        font: Option<FontVec>,
        clock: Box<dyn Fn() -> Clock + Send + Sync>,
    ) -> Screen {
        let pc = Box::new(|| (Some(61.4), None));
        Screen::build(dir, options, font, clock, pc, Limits::default())
    }

    fn build(
        dir: Arc<DataDir>,
        options: &[&str],
        font: Option<FontVec>,
        clock: Box<dyn Fn() -> Clock + Send + Sync>,
        pc: Box<dyn Fn() -> (Option<f64>, Option<f64>) + Send + Sync>,
        limits: Limits,
    ) -> Screen {
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/echo_driver.py");
        let mut args: Vec<String> = vec!["-S".into(), "-E".into(), script.into()];
        args.extend(["--log".into(), path(&dir, "log")]);
        args.extend(["--status".into(), path(&dir, "status.json")]);
        args.extend(options.iter().map(|s| s.to_string()));
        let driver = Driver::new(
            Box::new(move || {
                Ok(DriverSpec {
                    label: KRAKEN,
                    program: "python3".into(),
                    args: args.clone(),
                    by_rid: false,
                })
            }),
            Box::new(|_| {}),
        );
        let shared = Shared::new(dir.0.clone());
        let events = shared.events.subscribe();
        let lcd = Lcd::with_limits(shared.clone(), driver.clone(), pc, clock, font, limits);
        Screen {
            lcd,
            shared,
            driver,
            events,
            dir,
        }
    }

    async fn ok(&self, name: &str, args: Value) -> Value {
        let reply = self.lcd.command(name, args).await;
        assert_eq!(reply["ok"], true, "{name}: {reply}");
        reply["result"].clone()
    }

    async fn run(&self, on: bool) -> Value {
        self.ok("overlayRun", json!([{ "on": on }])).await
    }

    /// Everything the driver has read after its start.
    fn log(&self) -> Vec<Value> {
        let text = std::fs::read_to_string(self.dir.0.join("log")).unwrap_or_default();
        text.split_inclusive('\n')
            .filter(|line| line.ends_with('\n'))
            .map(|line| serde_json::from_str::<(f64, Value)>(line).unwrap().1)
            .filter(|v| v.is_object())
            .collect()
    }

    fn sent(&self) -> Vec<String> {
        self.log()
            .iter()
            .map(|v| v["cmd"].as_str().unwrap().into())
            .collect()
    }

    fn count(&self, cmd: &str) -> usize {
        self.sent().iter().filter(|c| *c == cmd).count()
    }

    async fn until(&self, what: &str, check: impl Fn(&Screen) -> bool) {
        let start = Instant::now();
        while !check(self) {
            assert!(start.elapsed() < LONG, "never: {what}");
            sleep(Duration::from_millis(10)).await;
        }
    }

    fn frame(&self, n: usize) -> RgbImage {
        let log = self.log();
        let frame = log.iter().filter(|v| v["cmd"] == "frame").nth(n).unwrap();
        let png = base64::engine::general_purpose::STANDARD
            .decode(frame["png"].as_str().unwrap())
            .unwrap();
        image::load_from_memory(&png).unwrap().to_rgb8()
    }

    fn events(&mut self) -> Vec<(&'static str, Value)> {
        let mut all = Vec::new();
        while let Ok(e) = self.events.try_recv() {
            all.push((e.name, e.payload));
        }
        all
    }

    fn set_status(&self, liquid: f64) {
        self.dir
            .put("status.json", json!({"liquid": liquid, "pump": 2400}));
    }
}

fn path(dir: &DataDir, name: &str) -> String {
    dir.0.join(name).to_str().unwrap().to_string()
}

/// A GIF whose first frame is red and second blue.
fn gif(dir: &DataDir) -> String {
    let at = path(dir, "two.gif");
    let file = std::fs::File::create(&at).unwrap();
    let mut enc = image::codecs::gif::GifEncoder::new(file);
    for color in [[255, 0, 0, 255], [0, 0, 255, 255]] {
        let frame = image::RgbaImage::from_pixel(32, 32, image::Rgba(color));
        enc.encode_frame(image::Frame::new(frame)).unwrap();
    }
    at
}

fn png(dir: &DataDir) -> String {
    let at = path(dir, "green.png");
    RgbImage::from_pixel(16, 16, Rgb([0, 255, 0]))
        .save(&at)
        .unwrap();
    at
}

#[tokio::test]
async fn media_uses_first_gif_frame() {
    let s = Screen::new(&[]);
    let file = gif(&s.dir);
    assert_eq!(s.ok("gif", json!([file])).await, "GIF sent.");
    s.ok("overlaySet", json!([{"layout": {"elements": []}}]))
        .await;
    s.run(true).await;
    s.until("a frame", |s| s.count("frame") == 1).await;
    assert_eq!(s.frame(0).get_pixel(5, 5).0, [255, 0, 0]);
}

#[tokio::test]
async fn unchanged_overlay_is_not_pushed_again() {
    let s = Screen::new(&[]);
    s.set_status(33.2);
    s.ok("overlaySet", json!([{"intervalMs": 2000}])).await;
    s.run(true).await;
    s.until("three looks at the sensors", |s| s.count("status") >= 3)
        .await;
    assert_eq!(s.count("frame"), 1);
    s.set_status(33.4);
    s.until("the new value", |s| s.count("frame") == 2).await;
    // A reading that rounds to the same text draws the same picture.
    let seen = s.count("status");
    s.until("two more looks", |s| s.count("status") >= seen + 2)
        .await;
    assert_eq!(s.count("frame"), 2);
}

#[tokio::test]
async fn a_gauge_alone_sends_nothing() {
    // The reading moves by less than the whole degrees the text shows.
    let looks = Arc::new(AtomicUsize::new(0));
    let count = looks.clone();
    let pc = Box::new(move || {
        let n = count.fetch_add(1, Ordering::SeqCst);
        (Some(50.0 + 0.2 * (n % 2) as f64), None)
    });
    let dir = Arc::new(DataDir::new());
    let s = Screen::build(
        dir,
        &[],
        Some(font()),
        Box::new(clock),
        pc,
        Limits::default(),
    );
    let layout = json!({"elements": [
        {"type": "gauge", "metric": "cpu", "x": 320, "y": 320, "size": 270, "max": 90},
        {"type": "metric", "metric": "cpu", "x": 320, "y": 350, "size": 150},
    ]});
    s.ok(
        "overlaySet",
        json!([{"layout": layout, "intervalMs": 2000}]),
    )
    .await;
    s.run(true).await;
    s.until("three looks", |_| looks.load(Ordering::SeqCst) >= 3)
        .await;
    // The third look may still be on its way to a push.
    sleep(Duration::from_millis(500)).await;
    assert_eq!(s.count("frame"), 1);
}

#[tokio::test]
async fn commands_wait_out_an_upload_ahead_of_them() {
    let limits = Limits {
        ask: Duration::from_secs(2),
        upload: Duration::from_secs(5),
    };
    let dir = Arc::new(DataDir::new());
    // The GIF takes longer than a command's own limit.
    let s = Screen::build(
        dir,
        &["--takes", "gif", "3"],
        Some(font()),
        Box::new(clock),
        Box::new(|| (None, None)),
        limits,
    );
    s.ok("status", json!([])).await; // the driver is up
    let behind = async {
        s.until("the upload", |s| s.count("gif") == 1).await;
        tokio::join!(
            s.lcd.command("brightness", json!([50])),
            s.lcd.command("orientation", json!([90])),
            s.lcd.command("info", json!([])),
            s.lcd.command("status", json!([])),
            s.lcd.command("init", json!([])),
            s.lcd.command("ring", json!(["fixed", "#ff0000", 2])),
        )
    };
    let (gif, replies) = tokio::join!(s.lcd.command("gif", json!(["/a.gif"])), behind);
    assert_eq!(gif["ok"], true, "{gif}");
    let (a, b, c, d, e, f) = replies;
    for reply in [a, b, c, d, e, f] {
        assert_eq!(reply["ok"], true, "{reply}");
    }
}

#[tokio::test]
async fn pushes_keep_to_the_offered_interval() {
    let s = Screen::new(&[]);
    let kept = s.ok("overlaySet", json!([{"intervalMs": 1}])).await;
    assert_eq!(kept["intervalMs"], 2000);
    let kept = s.ok("overlaySet", json!([{"intervalMs": 1e12}])).await;
    assert_eq!(kept["intervalMs"], 5000);
    let kept = s.ok("overlaySet", json!([{"intervalMs": "3000"}])).await;
    assert_eq!(kept["intervalMs"], 3000);
    s.ok("overlaySet", json!([{"intervalMs": 2000}])).await;
    s.set_status(30.0);
    s.run(true).await;
    s.until("first frame", |s| s.count("frame") == 1).await;
    let first = Instant::now();
    s.set_status(31.0);
    s.until("second frame", |s| s.count("frame") == 2).await;
    assert!(first.elapsed() > Duration::from_millis(1500));
    assert_eq!(s.count("status"), 2);
}

#[tokio::test]
async fn turning_off_restores_media() {
    let mut s = Screen::new(&[]);
    let file = gif(&s.dir);
    s.ok("gif", json!([file])).await;
    s.run(true).await;
    s.until("a frame", |s| s.count("frame") == 1).await;
    let status = s.run(false).await;
    assert_eq!(status["on"], false);
    assert_eq!(s.sent(), ["gif", "status", "frame", "gif"]);
    assert_eq!(s.log()[3]["path"], file.as_str());
    let events = s.events();
    assert_eq!(
        events,
        [
            ("lcd-overlay", json!({"on": true})),
            ("lcd-overlay", json!({"on": false})),
        ]
    );
    // Off already: nothing to restore.
    s.run(false).await;
    assert_eq!(s.sent().len(), 4);
    assert_eq!(s.events(), []);
}

#[tokio::test]
async fn no_frame_lands_after_the_media_is_back() {
    let s = Screen::new(&["--takes", "frame", "0.3"]);
    let file = png(&s.dir);
    s.ok("image", json!([file])).await;
    s.run(true).await;
    s.until("the push is under way", |s| s.count("frame") == 1)
        .await;
    s.run(false).await;
    sleep(Duration::from_millis(300)).await;
    assert_eq!(s.sent(), ["image", "status", "frame", "image"]);
}

#[tokio::test]
async fn turning_off_while_drawing_sends_no_frame() {
    let drawing = Arc::new(AtomicBool::new(false));
    let seen = drawing.clone();
    // Asked for while a frame is made, so a slow one keeps that going.
    let slow = Box::new(move || {
        seen.store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(300));
        clock()
    });
    let s = Screen::with_clock(Arc::new(DataDir::new()), &[], Some(font()), slow);
    let file = png(&s.dir);
    s.ok("image", json!([file])).await;
    s.run(true).await;
    s.until("drawing", |_| drawing.load(Ordering::SeqCst)).await;
    s.run(false).await;
    sleep(Duration::from_millis(400)).await;
    assert_eq!(s.sent(), ["image", "status", "image"]);
}

#[tokio::test]
async fn turning_off_does_not_wait_for_the_sensors() {
    let s = Screen::new(&["--takes", "status", "0.5"]);
    let file = png(&s.dir);
    s.ok("image", json!([file])).await;
    s.run(true).await;
    s.until("asking", |s| s.count("status") == 1).await;
    s.run(false).await;
    assert_eq!(s.sent(), ["image", "status", "image"]);
}

#[tokio::test]
async fn quick_switching_ends_as_asked_last() {
    let s = Screen::new(&["--takes", "frame", "0.1"]);
    let on = json!([{"on": true}]);
    let off = json!([{"on": false}]);
    tokio::join!(
        s.lcd.command("overlayRun", on.clone()),
        s.lcd.command("overlayRun", off.clone()),
        s.lcd.command("overlayRun", on.clone()),
    );
    assert_eq!(s.lcd.status()["on"], true);
    s.until("one loop pushes", |s| s.count("frame") >= 1).await;
    tokio::join!(
        s.lcd.command("overlayRun", on),
        s.lcd.command("overlayRun", off),
    );
    assert_eq!(s.lcd.status()["on"], false);
    let sent = s.sent().len();
    sleep(Duration::from_millis(2500)).await;
    assert_eq!(s.sent().len(), sent);
}

#[tokio::test]
async fn sending_a_picture_stops_the_overlay() {
    let mut s = Screen::new(&[]);
    s.run(true).await;
    s.until("a frame", |s| s.count("frame") == 1).await;
    let file = png(&s.dir);
    assert_eq!(s.ok("image", json!([file])).await, "Image sent.");
    let status = s.lcd.status();
    assert_eq!(status["on"], false);
    assert_eq!(status["media"], json!({"type": "image", "path": file}));
    assert_eq!(
        s.dir.json("settings.json")["lcdMedia"],
        json!({"type": "image", "path": file})
    );
    assert_eq!(s.sent(), ["status", "frame", "image"]);
    assert_eq!(s.events().last().unwrap().1, json!({"on": false}));
}

#[tokio::test]
async fn a_refused_picture_is_not_remembered() {
    let s = Screen::new(&["--refuse", "gif", "1"]);
    let reply = s.lcd.command("gif", json!(["/x.gif"])).await;
    assert_eq!(reply, json!({"ok": false, "error": "busy"}));
    assert_eq!(s.lcd.status()["media"], json!(null));
    assert_eq!(s.dir.json("settings.json")["lcdMedia"], json!(null));
}

#[tokio::test]
async fn a_failed_push_stops_the_overlay() {
    let mut s = Screen::new(&["--refuse", "frame", "1"]);
    s.ok("overlaySet", json!([{"intervalMs": 2000}])).await;
    s.run(true).await;
    s.until("off", |s| s.lcd.status()["on"] == false).await;
    assert_eq!(s.lcd.status()["error"], "busy");
    assert_eq!(
        s.events().last().unwrap(),
        &("lcd-overlay", json!({"on": false, "error": "busy"}))
    );
    sleep(Duration::from_millis(2300)).await;
    assert_eq!(s.sent(), ["status", "frame"]);
    // Turning it on again starts over.
    assert_eq!(s.run(true).await["error"], json!(null));
    s.until("a frame", |s| s.count("frame") == 2).await;
}

#[tokio::test]
async fn missing_media_file_reports_once_and_stops() {
    let dir = Arc::new(DataDir::new());
    let gone = path(&dir, "gone.gif");
    dir.put(
        "settings.json",
        json!({"lcdMedia": {"type": "gif", "path": gone}}),
    );
    let mut s = Screen::in_dir(dir, &[], Some(font()));
    s.lcd.start();
    s.lcd.start();
    s.until("the report", |s| !s.lcd.status()["restore"].is_null())
        .await;
    sleep(Duration::from_millis(200)).await;
    let message = format!(
        "Could not restore your gif: the file was moved or deleted ({gone}). Pick it again."
    );
    let report = json!({"message": message, "error": true});
    assert_eq!(s.lcd.status()["restore"], report);
    assert_eq!(s.events(), [("lcd-restore", report)]);
    assert!(s.sent().is_empty());
    let log = std::fs::read_to_string(s.dir.0.join("app.log")).unwrap();
    assert_eq!(log.matches(&message).count(), 1);
}

#[tokio::test]
async fn busy_screen_retried_once_after_8s() {
    let dir = Arc::new(DataDir::new());
    let file = png(&dir);
    dir.put(
        "settings.json",
        json!({"lcdMedia": {"type": "image", "path": file}}),
    );
    let mut s = Screen::in_dir(dir, &["--refuse", "image", "2"], Some(font()));
    let started = Instant::now();
    s.lcd.start();
    s.until("first try", |s| s.count("image") == 1).await;
    s.until("second try", |s| s.count("image") == 2).await;
    assert!(started.elapsed() >= Duration::from_secs(8));
    s.until("the verdict", |s| {
        s.lcd.status()["restore"]["message"] == "Could not restore your image: busy"
    })
    .await;
    sleep(Duration::from_millis(300)).await;
    assert_eq!(s.count("image"), 2);
    assert_eq!(
        s.events()[0].1["message"],
        "The screen was busy \u{2014} trying your image again in a few seconds\u{2026}"
    );
}

#[tokio::test]
async fn overlay_is_off_after_a_restart() {
    let dir = Arc::new(DataDir::new());
    let file = gif(&dir);
    {
        let s = Screen::in_dir(dir.clone(), &[], Some(font()));
        s.ok("gif", json!([file])).await;
        s.ok(
            "overlaySet",
            json!([{"layout": {"elements": [], "mine": 1}, "showMedia": false, "intervalMs": 5000}]),
        )
        .await;
        s.run(true).await;
        s.until("a frame", |s| s.count("frame") == 1).await;
        s.driver.shutdown(Vec::new()).await;
    }
    std::fs::remove_file(dir.0.join("log")).unwrap();
    let s = Screen::in_dir(dir, &[], Some(font()));
    s.lcd.start();
    s.until("restored", |s| {
        s.lcd.status()["restore"]["message"] == "Restored your gif on the LCD."
    })
    .await;
    assert_eq!(s.sent(), ["gif"]);
    let status = s.lcd.status();
    assert_eq!(status["on"], false);
    // Only the layout is kept, as it was given.
    assert_eq!(status["showMedia"], true);
    assert_eq!(status["intervalMs"], 3000);
    let got = s.ok("overlayGet", json!([])).await;
    assert_eq!(got["layout"], json!({"elements": [], "mine": 1}));
}

#[tokio::test]
async fn the_default_layout_is_offered_but_not_saved() {
    let s = Screen::new(&[]);
    let got = s.ok("overlayGet", json!([])).await;
    assert_eq!(got["layout"], default_layout());
    assert_eq!(got["showMedia"], true);
    assert_eq!(got["intervalMs"], 3000);
    assert_eq!(
        s.shared.settings.lock().unwrap().get().get("lcdOverlay"),
        None
    );
    let reply = s.lcd.command("overlaySet", json!([{"layout": 5}])).await;
    assert_eq!(reply["ok"], false);
}

#[tokio::test]
async fn without_a_font_everything_but_text_is_drawn() {
    let dir = Arc::new(DataDir::new());
    let s = Screen::in_dir(dir, &[], None);
    s.set_status(60.0);
    s.run(true).await;
    s.until("a frame", |s| s.count("frame") == 1).await;
    let frame = s.frame(0);
    assert_eq!(frame.get_pixel(590, 320).0, [124, 92, 255]); // the gauge
    assert!((150..500).all(|x| frame.get_pixel(x, 300).0 == [0, 0, 0]));
    s.run(false).await;
    s.run(true).await;
    let log = std::fs::read_to_string(s.dir.0.join("app.log")).unwrap();
    assert_eq!(log.matches("no font").count(), 1);
}

#[tokio::test]
async fn commands_send_what_v111_sent() {
    let s = Screen::new(&[]);
    let none = s.ok("status", json!([])).await;
    assert_eq!(
        none,
        json!({"raw": "No status yet from Kraken (try again)."})
    );
    s.set_status(30.0);
    let st = s.ok("status", json!([])).await;
    assert_eq!(
        st["raw"],
        "Liquid temperature    30 °C\nPump speed            2400 rpm"
    );
    assert_eq!(
        st["Liquid temperature"],
        json!({"value": 30.0, "unit": "°C"})
    );
    assert_eq!(st["Pump speed"], json!({"value": 2400, "unit": "rpm"}));
    assert_eq!(s.ok("init", json!([])).await, "Kraken driver connected.");
    assert_eq!(
        s.ok("liquid", json!([])).await,
        "Native liquid-temp mode is a liquidctl feature \u{2014} use the sensor overlay instead."
    );
    assert_eq!(s.ok("brightness", json!([55])).await, "ok");
    assert_eq!(s.ok("orientation", json!(["180"])).await, "ok");
    assert_eq!(
        s.ok("info", json!([])).await,
        json!({"brightness": 60, "orientation": 90})
    );
    s.ok("pushFrame", json!(["data:image/png;base64,QUJD"]))
        .await;
    s.ok("ring", json!(["fixed", "#ff0000", 2])).await;
    let log = s.log();
    assert_eq!(
        log[3..],
        [
            json!({"cmd": "brightness", "value": 55}),
            json!({"cmd": "orientation", "value": 180}),
            json!({"cmd": "lcdinfo"}),
            json!({"cmd": "frame", "png": "QUJD"}),
            json!({"cmd": "ring", "mode": "fixed", "colors": ["ff0000"], "speed": 2}),
        ]
    );
    let unknown = s.lcd.command("format", json!([])).await;
    assert_eq!(unknown["ok"], false);
}

#[tokio::test]
async fn a_picture_deleted_meanwhile_is_named_when_the_overlay_ends() {
    let mut s = Screen::new(&[]);
    let file = png(&s.dir);
    s.ok("image", json!([file])).await;
    s.run(true).await;
    s.until("a frame", |s| s.count("frame") == 1).await;
    std::fs::remove_file(&file).unwrap();
    let reply = s.lcd.command("overlayRun", json!([{"on": false}])).await;
    let why = format!("the file was moved or deleted ({file}). Pick it again.");
    assert_eq!(reply, json!({"ok": false, "error": why}));
    assert_eq!(s.count("image"), 1);
    assert_eq!(
        s.events().last().unwrap().1,
        json!({"on": false, "error": why})
    );
}

#[tokio::test]
async fn using_the_screen_cancels_the_retry() {
    let dir = Arc::new(DataDir::new());
    let file = png(&dir);
    dir.put(
        "settings.json",
        json!({"lcdMedia": {"type": "image", "path": file}}),
    );
    let s = Screen::in_dir(dir, &["--refuse", "image", "1"], Some(font()));
    s.lcd.start();
    s.until("busy", |s| !s.lcd.status()["restore"].is_null())
        .await;
    s.run(true).await;
    assert_eq!(s.lcd.status()["restore"], json!(null));
    sleep(Duration::from_millis(8500)).await;
    assert_eq!(s.count("image"), 1);
}
