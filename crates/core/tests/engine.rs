mod common;

use common::fake_openrgb::*;
use common::DataDir;
use rgb_core::device::{Device, DeviceId, DeviceState, Zone, ZoneFmt};
use rgb_core::effects::{Effects, Params, Rgb};
use rgb_core::engine::{Backend, Engine, Extras, Timings};
use rgb_core::openrgb::Timeouts;
use rgb_core::render::{min_gap, render_device};
use rgb_core::rgbw;
use rgb_core::settings::{Shared, UiEvent};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::broadcast;
use tokio::time::{sleep, timeout, Instant};

const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// Far beyond the length of a test.
const NEVER: Duration = Duration::from_secs(3600);

/// The real timings, scaled down: a paused clock would run ahead of the
/// sockets. What a test doesn't look at is out of its way.
fn quick() -> Timings {
    Timings {
        tick: ms(5),
        resend: NEVER,
        save: ms(40),
        reconnect_first: ms(20),
        reconnect_max: ms(100),
        rescans: [NEVER, NEVER],
        scan_again: NEVER,
        list_update: ms(20),
        direct_check: NEVER,
        resume: ms(5),
        settle_resize: ms(5),
        settle_restore: ms(5),
        settle_auto: ms(5),
        client: Timeouts {
            connect: Duration::from_secs(1),
            reply: Duration::from_secs(2),
        },
    }
}

/// Stands in for starting OpenRGB: fails the first few times it is asked to.
#[derive(Default)]
struct Starter {
    failures: usize,
    calls: Mutex<Vec<Instant>>,
}

#[async_trait::async_trait]
impl Backend for Starter {
    async fn ensure_running(&self) -> Result<(), String> {
        let mut calls = self.calls.lock().unwrap();
        calls.push(Instant::now());
        if calls.len() <= self.failures {
            return Err("OpenRGB is not there".into());
        }
        Ok(())
    }
}

/// Stands in for the pump ring and the keyboard.
#[derive(Default)]
struct Own {
    devices: Mutex<Vec<Device>>,
    kraken_seen: Mutex<Option<bool>>,
    streamed: Mutex<Vec<(String, bool)>>,
    changed: Mutex<Vec<(String, String, bool)>>,
    frames: AtomicUsize,
}

impl Extras for Own {
    fn devices(&self, openrgb_has_kraken: bool) -> Vec<Device> {
        *self.kraken_seen.lock().unwrap() = Some(openrgb_has_kraken);
        self.devices.lock().unwrap().clone()
    }

    fn stream(&self, d: &Device, st: &DeviceState, _t: f64) {
        self.frames.fetch_add(1, Ordering::Relaxed);
        self.streamed
            .lock()
            .unwrap()
            .push((d.id.to_string(), st.enabled));
    }

    fn changed(&self, d: &Device, st: &DeviceState, force: bool) {
        let call = (d.id.to_string(), st.effect_id.clone(), force);
        self.changed.lock().unwrap().push(call);
    }
}

impl Own {
    fn take_changed(&self) -> Vec<(String, String, bool)> {
        std::mem::take(&mut *self.changed.lock().unwrap())
    }
}

fn own_device(id: &str, kraken: bool) -> Device {
    Device {
        id: DeviceId::Name(id.into()),
        name: id.into(),
        kind: json!("AIO"),
        location: format!("{id}-usb"),
        serial: format!("{id}-usb"),
        led_count: 24,
        direct_mode: None,
        zones: vec![],
        kraken,
        monsgeek: !kraken,
    }
}

struct Rig {
    fake: Fake,
    engine: Engine,
    own: Arc<Own>,
    shared: Arc<Shared>,
    events: broadcast::Receiver<UiEvent>,
    dir: DataDir,
    unread: Vec<Packet>,
}

impl Rig {
    async fn new(dir: DataDir, controllers: Vec<FakeController>, timings: Timings) -> Rig {
        let fake = Fake::start(Script {
            controllers,
            obey: true,
            ..Script::default()
        })
        .await;
        let shared = Shared::new(dir.0.clone());
        let own = Arc::new(Own::default());
        let engine = Engine::with_timings(
            shared.clone(),
            Arc::new(Starter::default()),
            own.clone(),
            fake.addr.clone(),
            timings,
        );
        let events = shared.events.subscribe();
        Rig {
            fake,
            engine,
            own,
            shared,
            events,
            dir,
            unread: Vec::new(),
        }
    }

    /// A rig that is connected, with quick timings.
    async fn connected(dir: DataDir, controllers: Vec<FakeController>) -> Rig {
        let rig = Rig::new(dir, controllers, quick()).await;
        ok(rig.engine.connect().await);
        rig
    }

    async fn event(&mut self, name: &str) -> Value {
        let next = async {
            loop {
                let e = self.events.recv().await.unwrap();
                if e.name == name {
                    return e.payload;
                }
            }
        };
        timeout(Duration::from_secs(3), next)
            .await
            .unwrap_or_else(|_| panic!("no {name}"))
    }

    fn state(&self, id: &str) -> Value {
        self.engine.snapshot()["state"][id].clone()
    }

    fn list_updated(&self) {
        self.fake.send(packet(0, LIST_UPDATED, &[]));
    }

    /// Which of these commands were sent, and to which device. Ends with a scan
    /// of its own: once that is answered, all before it has arrived. What that
    /// scan sends shows up in the next call.
    async fn sent(&mut self, commands: &[u32]) -> Vec<(u32, u32)> {
        ok(self.engine.refresh().await);
        let mut seen = std::mem::take(&mut self.unread);
        seen.extend(self.fake.seen());
        let scan = seen.iter().rposition(|p| p.command == COUNT).unwrap();
        self.unread = seen.split_off(scan);
        seen.iter()
            .filter(|p| commands.contains(&p.command))
            .map(|p| (p.command, p.device))
            .collect()
    }

    /// The next frame for a device, and the connection it came on.
    async fn frame(&mut self, device: u32) -> (usize, Vec<Rgb>) {
        let next = async {
            loop {
                let p = self.fake.packet_of(LEDS).await;
                if p.device == device {
                    return (p.conn, leds(&p));
                }
            }
        };
        let frame = timeout(Duration::from_secs(3), next).await;
        frame.unwrap_or_else(|_| panic!("no frame for device {device}"))
    }

    /// Waits until a device is sent this frame.
    async fn shows(&mut self, device: u32, want: &[Rgb]) {
        let start = Instant::now();
        while self.frame(device).await.1 != want {
            assert!(start.elapsed() < Duration::from_secs(3), "never {want:?}");
        }
    }
}

fn leds(p: &Packet) -> Vec<Rgb> {
    let rgb = |c: &[u8]| Rgb {
        r: c[0],
        g: c[1],
        b: c[2],
    };
    p.body[6..].chunks(4).map(rgb).collect()
}

fn ok(reply: Value) -> Value {
    assert_eq!(reply["ok"], true, "{reply}");
    reply
}

async fn until(what: &str, check: impl Fn() -> bool) {
    let start = Instant::now();
    while !check() {
        assert!(start.elapsed() < Duration::from_secs(3), "never: {what}");
        sleep(ms(2)).await;
    }
}

fn mode(name: &str) -> FakeMode {
    FakeMode {
        name: name.into(),
        ..FakeMode::default()
    }
}

/// A device in Direct mode, with a zone that has a fixed size.
fn strip(name: &str, serial: &str, leds: u32) -> FakeController {
    FakeController {
        name: name.into(),
        serial: serial.into(),
        modes: vec![mode("Static"), mode("Direct")],
        active_mode: 1,
        zones: vec![FakeZone {
            name: "Strip".into(),
            leds_min: leds,
            leds_max: leds,
            leds_count: leds,
            ..FakeZone::default()
        }],
        leds: leds as usize,
        ..FakeController::default()
    }
}

/// A board with one header that needs its LED count set.
fn board(serial: &str, leds: u32) -> FakeController {
    let mut c = strip("Board", serial, leds);
    c.zones[0].name = "JRAINBOW".into();
    c.zones[0].leds_min = 0;
    c.zones[0].leds_max = 100;
    c
}

fn solid(color: &str) -> Value {
    json!({"enabled": true, "effectId": "static", "params": {"colors": [color]}})
}

fn look(v: Value) -> DeviceState {
    serde_json::from_value(v).unwrap()
}

const RED: Rgb = Rgb { r: 255, g: 0, b: 0 };
const GREEN: Rgb = Rgb { r: 0, g: 255, b: 0 };
const BLUE: Rgb = Rgb { r: 0, g: 0, b: 255 };

fn zone(name: &str, start: usize, leds_count: usize) -> Zone {
    Zone {
        id: 0,
        name: name.into(),
        start,
        leds_count,
        leds_min: 0,
        leds_max: 100,
        resizable: true,
        fmt: None,
    }
}

fn device(name: &str, zones: Vec<Zone>) -> Device {
    Device {
        id: DeviceId::Num(0),
        name: name.into(),
        kind: json!(0),
        location: String::new(),
        serial: "s".into(),
        led_count: zones.iter().map(|z| z.leds_count).sum(),
        direct_mode: Some(0),
        zones,
        kraken: false,
        monsgeek: false,
    }
}

// ---------- one device's frame ----------

#[test]
fn each_zone_shows_the_whole_effect() {
    let st = look(json!({"enabled": true, "effectId": "gradient",
        "params": {"colors": ["#ff0000", "#0000ff"]}}));
    let params = Params::from_json(&st.params);
    let mut fx = Effects::new();
    let mut whole = |n, ring| fx.render("gradient", 1.0, n, &params, "x", ring);
    let strip = whole(10, false);
    let fan = whole(8, true);
    assert_ne!(fan, whole(8, false), "a fan is a closed circle");

    let mut d = device("Hub", vec![zone("Strip", 0, 10), zone("Fan 1", 10, 8)]);
    let frame = render_device(&mut Effects::new(), &d, &st, 1.0);
    assert_eq!((&frame[..10], &frame[10..]), (&strip[..], &fan[..]));

    // LEDs in no zone show the effect across the device; a zone that doesn't
    // fit is left out.
    d.led_count = 12;
    d.zones[1].start = 10;
    let all = whole(12, false);
    let frame = render_device(&mut Effects::new(), &d, &st, 1.0);
    assert_eq!((&frame[..10], &frame[10..]), (&strip[..], &all[10..]));
}

#[test]
fn rgbw_zone_is_packed() {
    let st = look(solid("#ff8040"));
    let mut z = zone("JRGB", 0, rgbw::slots(5));
    z.fmt = Some(ZoneFmt {
        format: "rgbw".into(),
        physical: 5,
    });
    let slots = z.leds_count;
    let strip = vec![Rgb::from_hex("#ff8040"); 5];
    let want = rgbw::pack(&strip, slots, "rgbw");
    let mut d = device("Board", vec![z]);
    assert_eq!(render_device(&mut Effects::new(), &d, &st, 0.0), want);

    // A header with more slots than the strip needs: the rest stays dark.
    d.zones[0].leds_count += 3;
    d.led_count += 3;
    let frame = render_device(&mut Effects::new(), &d, &st, 0.0);
    assert_eq!(frame.len(), slots + 3);
    assert_eq!(frame[slots + 1], Rgb { r: 0, g: 0, b: 0 });
}

#[test]
fn min_gap_rules() {
    let st = look(solid("#ff0000"));
    let gap = |name: &str| min_gap(&device(name, vec![]), &st, 77).as_millis();
    for dram in [
        "G.Skill Trident Z5",
        "GSKILL",
        "Corsair Vengeance",
        "Dominator",
        "ENE DRAM",
        "DDR5 stick",
        "Ripjaws",
        "HyperX Fury",
        "Ballistix",
    ] {
        assert_eq!(gap(dram), 77, "{dram}");
    }
    assert_eq!(gap("NZXT Kraken Elite"), 100);
    assert_eq!(gap("NZXT Fan Controller"), 50);
    assert_eq!(gap("Philips Hue"), 50);
    assert_eq!(gap("MSI Board"), 33);
    assert_eq!(gap("DDR stick"), 33);

    let mut own = st.clone();
    own.fps_gap = Some(200);
    for name in ["ENE DRAM", "NZXT Kraken", "MSI Board"] {
        assert_eq!(min_gap(&device(name, vec![]), &own, 77).as_millis(), 200);
    }
}

// ---------- connecting and scanning ----------

#[tokio::test]
async fn connects_without_the_page() {
    let mut rig = Rig::new(DataDir::new(), vec![strip("Fan", "a", 3)], quick()).await;
    let before = rig.engine.snapshot();
    assert_eq!(
        before,
        json!({"ok": false, "connected": false, "devices": [], "state": {}})
    );
    rig.engine.start();
    let restored = rig.event("conn-restored").await;
    assert_eq!(restored["devices"][0]["name"], "Fan");
    assert_eq!(restored["state"]["0"]["effectId"], "rainbowWave");
    let after = rig.engine.snapshot();
    assert_eq!(
        (&after["ok"], &after["connected"]),
        (&json!(true), &json!(true))
    );
    assert_eq!(after["devices"], restored["devices"]);
    assert_eq!(rig.frame(0).await.1.len(), 3);
}

#[tokio::test]
async fn the_page_shares_a_connection_attempt_that_is_already_running() {
    let mut rig = Rig::new(DataDir::new(), vec![strip("Fan", "a", 3)], quick()).await;
    rig.engine.start();
    let (a, b) = tokio::join!(rig.engine.connect(), rig.engine.connect());
    assert_eq!(
        (ok(a)["devices"][0]["name"].clone(), ok(b)["ok"].clone()),
        (json!("Fan"), json!(true))
    );
    let names = rig.fake.seen().iter().filter(|p| p.command == NAME).count();
    assert!(names <= 4, "{names} connections for at most two attempts");
}

#[tokio::test(start_paused = true)]
async fn retries_wait_longer_each_time() {
    let dir = DataDir::new();
    let starter = Arc::new(Starter {
        failures: usize::MAX,
        ..Starter::default()
    });
    let shared = Shared::new(dir.0.clone());
    let mut events = shared.events.subscribe();
    let engine = Engine::new(
        shared,
        starter.clone(),
        Arc::new(Own::default()),
        "127.0.0.1:1".into(),
    );
    engine.start();
    sleep(Duration::from_secs(110)).await;
    let calls = starter.calls.lock().unwrap().clone();
    let gaps: Vec<_> = calls
        .windows(2)
        .map(|w| (w[1] - w[0]).as_millis() / 10 * 10)
        .collect();
    assert_eq!(gaps, [4000, 6800, 11560, 19650, 30000, 30000]);
    // The page hears the reason once, not at every attempt.
    let lost = events.try_recv().unwrap();
    assert_eq!(
        (lost.name, lost.payload),
        ("conn-lost", json!("OpenRGB is not there"))
    );
    assert!(events.try_recv().is_err());
    assert_eq!(engine.snapshot()["error"], "OpenRGB is not there");
}

#[tokio::test]
async fn a_failed_connect_is_reported_and_then_retried() {
    let dir = DataDir::new();
    let fake = Fake::start(Script::default()).await;
    let shared = Shared::new(dir.0.clone());
    let mut events = shared.events.subscribe();
    let starter = Arc::new(Starter {
        failures: 1,
        ..Starter::default()
    });
    let own = Arc::new(Own::default());
    let engine = Engine::with_timings(shared, starter, own, fake.addr.clone(), quick());
    assert_eq!(
        engine.connect().await,
        json!({"ok": false, "error": "OpenRGB is not there"})
    );
    let e = timeout(Duration::from_secs(3), events.recv()).await;
    assert_eq!(e.unwrap().unwrap().name, "conn-restored");
}

#[tokio::test]
async fn an_openrgb_that_does_not_answer_is_tried_again() {
    let mut timings = quick();
    timings.client.reply = ms(50);
    let mut rig = Rig::new(DataDir::new(), vec![strip("Fan", "a", 1)], timings).await;
    rig.fake.script.lock().unwrap().ignore.insert(COUNT, 1);
    assert_eq!(
        rig.engine.connect().await,
        json!({"ok": false, "error": "OpenRGB did not answer in time"})
    );
    let restored = rig.event("conn-restored").await;
    assert_eq!(restored["devices"][0]["name"], "Fan");
    ok(rig.engine.refresh().await);
}

#[tokio::test]
async fn restores_saved_look_and_zone_size_once() {
    let dir = DataDir::new();
    dir.put(
        "state.json",
        json!({"b": {"enabled": true, "effectId": "static",
        "params": {"colors": ["#00ff00"]}, "note": 1}}),
    );
    dir.put(
        "zones.json",
        json!({"b": {"JRAINBOW": 40}, "gone": {"X": 5}}),
    );
    let mut rig = Rig::connected(dir, vec![board("b", 0), board("c", 7)]).await;

    assert_eq!(rig.engine.snapshot()["devices"][0]["ledCount"], 40);
    assert_eq!(
        rig.state("0"),
        json!({"enabled": true, "effectId": "static",
        "params": {"speed": 50, "brightness": 100, "scale": 50, "colors": ["#00ff00"]}, "note": 1})
    );
    assert_eq!(rig.frame(0).await.1, vec![GREEN; 40]);
    // The other board's size is only remembered.
    assert_eq!(
        rig.dir.json("zones.json"),
        json!({"b": {"JRAINBOW": 40}, "gone": {"X": 5}, "c": {"JRAINBOW": 7}})
    );

    // Something else changes the size: that is not fought over.
    rig.fake.script.lock().unwrap().controllers[0] = board("b", 12);
    rig.fake.seen();
    let again = ok(rig.engine.refresh().await);
    assert_eq!(again["devices"][0]["ledCount"], 12);
    assert!(rig.fake.seen().iter().all(|p| p.command != RESIZE));
}

#[tokio::test]
async fn a_resized_header_gets_its_mode_again() {
    let dir = DataDir::new();
    dir.put("zones.json", json!({"b": {"JRAINBOW": 40}}));
    let mut rig = Rig::connected(dir, vec![board("b", 0), board("c", 7)]).await;
    let modes = rig.sent(&[RESIZE, MODE]).await;
    assert_eq!(modes, [(RESIZE, 0), (MODE, 0)]);
}

#[tokio::test]
async fn an_rgbw_strip_set_up_in_v111_works_from_the_start() {
    let sizes = json!({"b": {"JRAINBOW": 39}});
    let types = json!({"b": {"JRAINBOW": {"format": "rgbw", "physical": 29}}});
    let dir = DataDir::new();
    dir.put("state.json", json!({"b": solid("#ff8040")}));
    dir.put("zones.json", sizes.clone());
    dir.put("zonefmt.json", types.clone());
    // OpenRGB itself starts with an empty header.
    let mut rig = Rig::connected(dir, vec![board("b", 0)]).await;

    let strip = vec![Rgb::from_hex("#ff8040"); 29];
    assert_eq!(rig.frame(0).await.1, rgbw::pack(&strip, 39, "rgbw"));
    let zone = &rig.engine.snapshot()["devices"][0]["zones"][0];
    assert_eq!(zone["fmt"], types["b"]["JRAINBOW"]);
    assert_eq!(rig.dir.json("zones.json"), sizes);
    assert_eq!(rig.dir.json("zonefmt.json"), types);
}

#[tokio::test]
async fn late_device_gets_its_saved_look() {
    let dir = DataDir::new();
    dir.put("state.json", json!({"late": solid("#0000ff")}));
    let mut rig = Rig::connected(dir, vec![strip("Fan", "a", 2)]).await;
    let late = strip("RAM", "late", 2);
    rig.fake.script.lock().unwrap().controllers.push(late);
    rig.list_updated();
    let update = rig.event("devices-updated").await;
    assert_eq!(update["devices"][1]["name"], "RAM");
    assert_eq!(update["state"]["1"]["params"]["colors"], json!(["#0000ff"]));
    assert_eq!(rig.frame(1).await.1, [BLUE, BLUE]);
}

#[tokio::test]
async fn a_late_device_is_also_found_by_the_rescans() {
    let mut timings = quick();
    timings.rescans = [ms(20), ms(60)];
    let mut rig = Rig::new(DataDir::new(), vec![], timings).await;
    ok(rig.engine.connect().await);
    let late = strip("RAM", "late", 2);
    rig.fake.script.lock().unwrap().controllers.push(late);
    let update = rig.event("devices-updated").await;
    assert_eq!(update["devices"][0]["name"], "RAM");
    // Nothing new the second time, so nothing to tell the page.
    sleep(ms(100)).await;
    assert!(rig.events.try_recv().is_err());
}

#[tokio::test]
async fn list_updates_in_a_row_cause_one_scan() {
    let mut rig = Rig::connected(DataDir::new(), vec![strip("Fan", "a", 2)]).await;
    rig.fake.seen();
    for _ in 0..5 {
        rig.list_updated();
    }
    rig.event("devices-updated").await;
    sleep(ms(50)).await;
    let scans = rig
        .fake
        .seen()
        .iter()
        .filter(|p| p.command == COUNT)
        .count();
    assert_eq!(scans, 1);
}

#[tokio::test]
async fn scans_do_not_overlap() {
    let devices = vec![strip("A", "a", 1), strip("B", "b", 1)];
    let mut rig = Rig::connected(DataDir::new(), devices).await;
    rig.fake.script.lock().unwrap().delay.insert(DATA, ms(2));
    rig.fake.seen();
    let (a, b, c) = tokio::join!(
        rig.engine.refresh(),
        rig.engine.refresh(),
        rig.engine.refresh()
    );
    for reply in [a, b, c] {
        assert_eq!(ok(reply)["devices"].as_array().unwrap().len(), 2);
    }
    let requests: Vec<_> = rig
        .fake
        .seen()
        .iter()
        .filter(|p| [COUNT, DATA].contains(&p.command))
        .map(|p| (p.command, p.device))
        .collect();
    assert_eq!(requests, [(COUNT, 0), (DATA, 0), (DATA, 1)].repeat(3));
}

#[tokio::test]
async fn direct_mode_only_sent_when_needed() {
    let mut plain = strip("Old", "c", 1);
    plain.modes = vec![mode("Static")];
    let mut off = strip("B", "b", 1);
    off.active_mode = 0;
    let devices = vec![strip("A", "a", 1), off, plain];
    let mut rig = Rig::connected(DataDir::new(), devices).await;
    let modes = [MODE, CUSTOM_MODE];
    assert_eq!(rig.sent(&modes).await, [(MODE, 1), (CUSTOM_MODE, 2)]);
    assert_eq!(rig.sent(&modes).await, [(CUSTOM_MODE, 2)]);
}

#[tokio::test]
async fn a_device_that_drops_out_of_direct_mode_is_put_back() {
    let mut timings = quick();
    timings.direct_check = ms(40);
    let devices = vec![strip("A", "a", 1), strip("GPU", "g", 1)];
    let mut rig = Rig::new(DataDir::new(), devices, timings).await;
    ok(rig.engine.connect().await);
    ok(rig.engine.set_state("1", &solid("#00ff00")));
    sleep(ms(60)).await; // for at least one check that finds nothing wrong
    assert!(rig.fake.seen().iter().all(|p| p.command != MODE));
    rig.fake.script.lock().unwrap().controllers[1].active_mode = 0;
    assert_eq!(rig.fake.packet_of(MODE).await.device, 1);
    // The card forgot its colors, so they are sent again although unchanged.
    assert_eq!(rig.frame(1).await.1, [GREEN]);
}

#[tokio::test]
async fn one_unreadable_device_does_not_hide_the_rest() {
    let mut timings = quick();
    timings.client.reply = ms(100);
    let devices = vec![strip("A", "a", 1), strip("B", "b", 1), strip("C", "c", 1)];
    let mut rig = Rig::new(DataDir::new(), devices, timings).await;
    rig.fake.script.lock().unwrap().ignore.insert(DATA, 1);
    let reply = ok(rig.engine.connect().await);
    let ids: Vec<_> = reply["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["id"].clone(), d["name"].clone()))
        .collect();
    assert_eq!(ids, [(json!(1), json!("B")), (json!(2), json!("C"))]);
    assert_eq!(rig.frame(2).await.1.len(), 1);
    let again = ok(rig.engine.refresh().await);
    assert_eq!(again["devices"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn a_device_that_takes_anothers_number_keeps_its_own_look() {
    let devices = vec![strip("A", "a", 1), strip("B", "b", 1)];
    let mut rig = Rig::connected(DataDir::new(), devices).await;
    let mut slow = solid("#0000ff");
    slow["fpsGap"] = json!(200);
    ok(rig.engine.set_state("0", &solid("#ff0000")));
    ok(rig.engine.set_state("1", &slow));
    // A new device comes first now, before the changes have been saved.
    let new = strip("New", "n", 1);
    rig.fake.script.lock().unwrap().controllers.insert(0, new);
    ok(rig.engine.refresh().await);
    assert_eq!(rig.state("1")["params"]["colors"], json!(["#ff0000"]));
    assert_eq!(rig.state("1").get("fpsGap"), None);
    assert_eq!(rig.state("2")["params"]["colors"], json!(["#0000ff"]));
    assert_eq!(rig.state("2")["fpsGap"], 200);
    rig.engine.shutdown().await;
    let saved = rig.dir.json("state.json");
    assert_eq!(saved["a"]["params"]["colors"], json!(["#ff0000"]));
    assert_eq!(saved["b"]["params"]["colors"], json!(["#0000ff"]));
    rig.fake.seen();
}

// ---------- losing the connection ----------

#[tokio::test]
async fn reconnects_after_drop_and_emits_conn_lost_then_conn_restored() {
    let mut rig = Rig::connected(DataDir::new(), vec![strip("Fan", "a", 2)]).await;
    ok(rig.engine.set_state("0", &solid("#00ff00")));
    rig.fake.disconnect();
    let first = timeout(Duration::from_secs(3), rig.events.recv()).await;
    let first = first.unwrap().unwrap();
    assert_eq!(first.name, "conn-lost");
    assert!(first.payload.is_string());
    let lost = rig.engine.snapshot();
    assert_eq!(
        (&lost["ok"], &lost["error"]),
        (&json!(false), &first.payload)
    );
    assert_eq!(lost["devices"][0]["name"], "Fan", "the cards stay");
    assert_eq!(
        rig.engine.refresh().await,
        json!({"ok": false, "error": "Not connected"})
    );
    let second = timeout(Duration::from_secs(3), rig.events.recv()).await;
    let second = second.unwrap().unwrap();
    assert_eq!(second.name, "conn-restored");
    assert_eq!(second.payload["state"]["0"]["effectId"], "static");
    rig.fake.seen();
    assert_eq!(rig.engine.snapshot().get("error"), None);
}

#[tokio::test]
async fn losing_the_connection_during_a_scan_keeps_the_device_list() {
    let mut timings = quick();
    timings.reconnect_first = NEVER;
    let devices = vec![strip("A", "a", 1), strip("B", "b", 1)];
    let mut rig = Rig::new(DataDir::new(), devices, timings).await;
    ok(rig.engine.connect().await);
    rig.fake.script.lock().unwrap().ignore.insert(DATA, 1);
    rig.fake.seen(); // so that the next request is the new scan's
    let engine = rig.engine.clone();
    let scan = tokio::spawn(async move { engine.refresh().await });
    rig.fake.packet_of(DATA).await;
    rig.fake.disconnect();
    let reply = timeout(Duration::from_secs(1), scan).await;
    assert_eq!(reply.unwrap().unwrap()["ok"], false);
    let devices = rig.engine.snapshot()["devices"].clone();
    assert_eq!(devices.as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn shutdown_does_not_look_like_a_lost_connection() {
    let mut rig = Rig::connected(DataDir::new(), vec![strip("Fan", "a", 2)]).await;
    rig.engine.shutdown().await;
    sleep(ms(60)).await;
    assert!(rig.events.try_recv().is_err());
    assert_eq!(rig.engine.snapshot()["connected"], false);
}

// ---------- quitting ----------

/// OpenRGB that takes a while to start. `block` holds the thread as well, so
/// that nothing can cut in before the call returns.
struct SlowStarter {
    calls: AtomicUsize,
    block: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl SlowStarter {
    fn new(block: Option<std::sync::mpsc::Receiver<()>>) -> Arc<SlowStarter> {
        Arc::new(SlowStarter {
            calls: AtomicUsize::new(0),
            block: Mutex::new(block),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl Backend for SlowStarter {
    async fn ensure_running(&self) -> Result<(), String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let block = self.block.lock().unwrap().take();
        match block {
            Some(block) => drop(block.recv_timeout(Duration::from_secs(5))),
            None => sleep(NEVER).await,
        }
        Ok(())
    }
}

fn engine_with(starter: Arc<SlowStarter>, dir: &DataDir, addr: &str) -> Engine {
    Engine::with_timings(
        Shared::new(dir.0.clone()),
        starter,
        Arc::new(Own::default()),
        addr.into(),
        quick(),
    )
}

async fn shut_down(engine: &Engine) {
    timeout(Duration::from_secs(3), engine.shutdown())
        .await
        .expect("shutdown hangs");
}

#[tokio::test]
async fn quitting_while_starting_does_not_start_openrgb_again() {
    let dir = DataDir::new();
    let mut fake = Fake::start(Script::default()).await;
    let starter = SlowStarter::new(None);
    let engine = engine_with(starter.clone(), &dir, &fake.addr);
    engine.start();
    until("starting", || starter.calls() == 1).await;
    // The page waits for the attempt that is running.
    let page = tokio::spawn({
        let engine = engine.clone();
        async move { engine.connect().await }
    });
    sleep(ms(20)).await;
    shut_down(&engine).await;
    let reply = timeout(Duration::from_secs(1), page).await;
    assert_eq!(reply.expect("still waiting").unwrap()["ok"], false);
    // Nor does anything asked for later.
    engine.start();
    assert_eq!(engine.connect().await["ok"], false);
    sleep(ms(50)).await;
    assert_eq!(starter.calls(), 1);
    assert_eq!(engine.snapshot()["connected"], false);
    assert!(fake.seen().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quitting_just_before_openrgb_is_up_does_not_connect() {
    let dir = DataDir::new();
    // OpenRGB 1.1 mishandles a connection that is dropped without a word, so
    // there must not even be one.
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = server.local_addr().unwrap().to_string();
    let (up, block) = std::sync::mpsc::channel();
    let starter = SlowStarter::new(Some(block));
    let engine = engine_with(starter.clone(), &dir, &addr);
    let page = tokio::spawn({
        let engine = engine.clone();
        async move { engine.connect().await }
    });
    until("starting", || starter.calls() == 1).await;
    let quit = engine.shutdown();
    tokio::pin!(quit);
    // Begun, and perhaps waiting for the attempt.
    let done = timeout(ms(20), &mut quit).await.is_ok();
    up.send(()).unwrap();
    if !done {
        let quit = timeout(Duration::from_secs(3), quit).await;
        quit.expect("shutdown hangs");
    }
    assert_eq!(page.await.unwrap()["ok"], false);
    assert_eq!(engine.snapshot()["connected"], false);
    assert!(timeout(ms(50), server.accept()).await.is_err());
}

#[tokio::test]
async fn quitting_during_the_first_scan_does_not_connect() {
    let mut off = strip("B", "b", 1);
    off.active_mode = 0;
    let devices = vec![strip("A", "a", 1), off];
    let mut rig = Rig::new(DataDir::new(), devices, quick()).await;
    rig.fake.script.lock().unwrap().delay.insert(DATA, ms(40));
    let page = tokio::spawn({
        let engine = rig.engine.clone();
        async move { engine.connect().await }
    });
    rig.fake.packet_of(DATA).await;
    shut_down(&rig.engine).await;
    assert_eq!(page.await.unwrap()["ok"], false);
    sleep(ms(150)).await;
    assert!(
        rig.fake.seen().iter().all(|p| p.command == NAME),
        "wrote on"
    );
    assert_eq!(rig.engine.snapshot()["connected"], false);
}

#[tokio::test]
async fn zone_changes_stop_at_shutdown() {
    for call in 0..3 {
        let mut timings = quick();
        timings.settle_resize = ms(60);
        timings.settle_auto = ms(60);
        let mut rig = Rig::new(DataDir::new(), vec![board("b", 8)], timings).await;
        ok(rig.engine.connect().await);
        let engine = rig.engine.clone();
        let change = tokio::spawn(async move {
            match call {
                0 => engine.resize_zone(0, 0, 30).await,
                1 => engine.set_zone_format(0, 0, "rgbw", 30.0).await,
                _ => engine.auto_set_zones("max").await,
            }
        });
        rig.fake.packet_of(RESIZE).await;
        shut_down(&rig.engine).await;
        sleep(ms(20)).await; // for what was on its way
        rig.fake.seen();
        assert_eq!(
            change.await.unwrap(),
            json!({"ok": false, "error": "Not connected"})
        );
        sleep(ms(20)).await;
        assert!(rig.fake.seen().is_empty(), "call {call}");
        assert_eq!(rig.engine.refresh().await["ok"], false);
    }
}

#[tokio::test]
async fn resuming_stops_at_shutdown() {
    let mut rig = Rig::connected(DataDir::new(), vec![strip("GPU", "g", 1)]).await;
    *rig.own.devices.lock().unwrap() = vec![own_device("ring", true)];
    ok(rig.engine.refresh().await);
    rig.fake.seen();
    rig.own.take_changed();
    rig.fake.script.lock().unwrap().delay.insert(DATA, ms(40));
    let resume = tokio::spawn({
        let engine = rig.engine.clone();
        async move { engine.after_resume().await }
    });
    rig.fake.packet_of(DATA).await; // the scan
    rig.fake.packet_of(DATA).await; // putting the card back in Direct mode
    shut_down(&rig.engine).await;
    resume.await.unwrap();
    sleep(ms(60)).await;
    assert!(rig.fake.seen().iter().all(|p| p.command != MODE));
    assert_eq!(rig.own.take_changed(), []);
}

// ---------- an OpenRGB that is slow for a while ----------

/// Its limit for an answer, and an answer that takes longer.
const LIMIT: Duration = ms(100);
const TOO_SLOW: Duration = ms(140);

fn impatient(scan_again: Duration) -> Timings {
    let mut timings = quick();
    timings.client.reply = LIMIT;
    timings.scan_again = scan_again;
    timings
}

impl Rig {
    fn slow(&self, command: u32, slow: bool) {
        let delay = &mut self.fake.script.lock().unwrap().delay;
        delay.clear();
        if slow {
            delay.insert(command, TOO_SLOW);
        }
    }

    /// The next packet with this command. Frames may go on without end.
    async fn received(&mut self, command: u32) -> Packet {
        let next = timeout(Duration::from_secs(3), self.fake.packet_of(command)).await;
        next.unwrap_or_else(|_| panic!("no packet {command}"))
    }

    /// The listed devices, as "number name".
    fn listed(&self) -> Vec<String> {
        let devices = &self.engine.snapshot()["devices"];
        let names = devices.as_array().unwrap().iter();
        names
            .map(|d| format!("{} {}", d["id"], d["name"].as_str().unwrap()))
            .collect()
    }

    /// Wakes up while the first answer to a command is slow.
    async fn resume_with_one_slow(&mut self, command: u32) {
        self.fake.seen();
        self.slow(command, true);
        let engine = self.engine.clone();
        let resume = tokio::spawn(async move { engine.after_resume().await });
        self.received(command).await;
        self.slow(command, false);
        resume.await.unwrap();
    }
}

fn abc() -> Vec<FakeController> {
    ["A", "B", "C"].map(|name| strip(name, name, 1)).into()
}

const ALL: [&str; 3] = ["0 A", "1 B", "2 C"];

#[tokio::test]
async fn one_slow_answer_after_waking_does_not_drop_a_device() {
    let mut rig = Rig::new(DataDir::new(), abc(), impatient(NEVER)).await;
    ok(rig.engine.connect().await);
    ok(rig.engine.set_state("0", &solid("#ff0000")));
    rig.shows(0, &[RED]).await;
    rig.resume_with_one_slow(DATA).await;
    assert_eq!(rig.listed(), ALL);
    ok(rig.engine.set_state("0", &solid("#0000ff")));
    rig.shows(0, &[BLUE]).await;
}

#[tokio::test]
async fn a_slow_device_count_after_waking_still_puts_devices_back_in_direct_mode() {
    let mut rig = Rig::new(DataDir::new(), abc(), impatient(NEVER)).await;
    ok(rig.engine.connect().await);
    rig.resume_with_one_slow(COUNT).await;
    assert_eq!(rig.listed(), ALL);
    for device in 0..3 {
        assert_eq!(rig.received(MODE).await.device, device);
    }
}

#[tokio::test]
async fn no_device_is_dropped_while_every_answer_is_slow() {
    let mut rig = Rig::new(DataDir::new(), abc(), impatient(LIMIT * 3)).await;
    ok(rig.engine.connect().await);
    rig.slow(DATA, true);
    rig.engine.after_resume().await;
    assert_eq!(rig.listed(), ALL);
    // The next scan, which comes by itself, is as slow. Then OpenRGB is well.
    rig.fake.script.lock().unwrap().controllers[2].name = "New".into();
    rig.fake.seen();
    rig.received(COUNT).await;
    rig.received(COUNT).await;
    assert_eq!(rig.listed(), ALL);
    rig.slow(DATA, false);
    let update = rig.event("devices-updated").await;
    assert_eq!(update["devices"][2]["name"], "New");
}

#[tokio::test]
async fn devices_that_were_too_slow_for_the_first_scan_are_found_later() {
    let mut rig = Rig::new(DataDir::new(), abc(), impatient(ms(200))).await;
    rig.slow(DATA, true);
    ok(rig.engine.connect().await);
    assert_eq!(rig.listed(), [""; 0]);
    rig.slow(DATA, false);
    rig.event("devices-updated").await;
    assert_eq!(rig.listed(), ALL);
    // All are there, so that was the last scan.
    rig.fake.seen();
    sleep(ms(500)).await;
    assert!(rig.fake.seen().iter().all(|p| p.command != COUNT));
}

#[tokio::test]
async fn a_device_that_never_answers_is_asked_only_a_few_times_more() {
    let mut rig = Rig::new(DataDir::new(), abc(), impatient(ms(20))).await;
    rig.fake
        .script
        .lock()
        .unwrap()
        .ignore
        .insert(DATA, usize::MAX);
    ok(rig.engine.connect().await);
    rig.fake.seen();
    let scans = |rig: &mut Rig| {
        let seen = rig.fake.seen();
        seen.iter().filter(|p| p.command == COUNT).count()
    };
    sleep(ms(2500)).await;
    assert_eq!(scans(&mut rig), 3);
    // Once it has answered it gets as many again.
    rig.fake.script.lock().unwrap().ignore.clear();
    ok(rig.engine.refresh().await);
    rig.fake
        .script
        .lock()
        .unwrap()
        .ignore
        .insert(DATA, usize::MAX);
    ok(rig.engine.refresh().await);
    assert_eq!(rig.listed(), ALL);
    sleep(ms(2500)).await;
    assert_eq!(scans(&mut rig), 2 + 3);
}

#[tokio::test]
async fn a_slow_device_is_not_kept_under_a_number_that_may_be_anothers() {
    // As many devices as before, but others: what answers first is the last one.
    for (now, slow, want) in [
        (["B", "A", "C"], 0, ["1 A", "2 C"]),
        (["B", "C", "D"], 2, ["0 B", "1 C"]),
        (["A", "C", "D"], 2, ["0 A", "1 C"]),
    ] {
        let mut rig = Rig::new(DataDir::new(), abc(), impatient(ms(60))).await;
        ok(rig.engine.connect().await);
        rig.fake.script.lock().unwrap().controllers = now.map(|n| strip(n, n, 1)).into();
        rig.slow(DATA, slow == 0);
        let engine = rig.engine.clone();
        rig.fake.seen();
        let scan = tokio::spawn(async move { engine.refresh().await });
        for i in 0..3 {
            assert_eq!(rig.received(DATA).await.device, i);
            // The next one is asked for once this has been answered or not.
            rig.slow(DATA, slow == i + 1);
        }
        ok(scan.await.unwrap());
        assert_eq!(rig.listed(), want, "{now:?}");
        rig.slow(DATA, false);
        rig.event("devices-updated").await;
        assert_eq!(rig.listed(), [0, 1, 2].map(|i| format!("{i} {}", now[i])));
    }
}

#[tokio::test]
async fn another_number_of_devices_keeps_no_slow_one() {
    let rig = Rig::new(DataDir::new(), abc(), impatient(NEVER)).await;
    ok(rig.engine.connect().await);
    rig.fake.script.lock().unwrap().controllers.remove(0);
    rig.slow(DATA, true);
    ok(rig.engine.refresh().await);
    assert_eq!(rig.listed(), [""; 0]);
}

#[tokio::test]
async fn quitting_ends_the_wait_for_the_next_scan() {
    let mut rig = Rig::new(DataDir::new(), abc(), impatient(ms(150))).await;
    ok(rig.engine.connect().await);
    rig.resume_with_one_slow(DATA).await;
    shut_down(&rig.engine).await;
    sleep(ms(20)).await; // for what was on its way
    rig.fake.seen();
    sleep(ms(400)).await;
    assert!(rig.fake.seen().is_empty());
}

// ---------- streaming ----------

#[tokio::test]
async fn identical_frame_resent_after_2s() {
    assert_eq!(Timings::default().resend, Duration::from_secs(2));
    let mut timings = quick();
    timings.resend = ms(120);
    let mut rig = Rig::new(DataDir::new(), vec![strip("Fan", "a", 2)], timings).await;
    ok(rig.engine.connect().await);
    ok(rig.engine.set_state("0", &solid("#00ff00")));
    rig.shows(0, &[GREEN, GREEN]).await;
    let start = Instant::now();
    assert_eq!(rig.frame(0).await.1, [GREEN, GREEN]);
    let gap = start.elapsed();
    assert!(gap >= ms(90), "resent after {gap:?}");

    // A disabled device is left alone.
    ok(rig.engine.set_state("0", &json!({"enabled": false})));
    sleep(ms(20)).await;
    rig.fake.seen();
    sleep(ms(200)).await;
    assert!(rig.fake.seen().is_empty());
}

#[tokio::test]
async fn dram_uses_second_connection() {
    let devices = vec![
        strip("Trident Z5", "ram", 1),
        strip("Fan", "fan", 1),
        strip("Slow", "slow", 1),
    ];
    let dir = DataDir::new();
    let mut slow = solid("#ff0000");
    slow["fpsGap"] = json!(125);
    dir.put("state.json", json!({"slow": slow}));
    let mut rig = Rig::connected(dir, devices).await;
    let mut names = Vec::new();
    let mut lanes = std::collections::BTreeMap::new();
    while lanes.len() < 3 {
        let p = rig.fake.packet().await;
        match p.command {
            NAME => names.push((p.conn, String::from_utf8(p.body).unwrap())),
            LEDS => drop(lanes.insert(p.device, p.conn)),
            _ => {}
        }
    }
    assert_eq!(
        names,
        [
            (0, "RGB Studio\0".to_string()),
            (1, "RGB Studio (slow lane)\0".to_string())
        ]
    );
    assert_eq!(
        lanes.into_iter().collect::<Vec<_>>(),
        [(0, 1), (1, 0), (2, 1)]
    );
}

#[tokio::test]
async fn ring_and_keyboard_are_streamed_while_connected() {
    let dir = DataDir::new();
    dir.put("state.json", json!({"ring-usb": solid("#0000ff")}));
    let mut timings = quick();
    timings.reconnect_first = NEVER;
    let mut rig = Rig::new(dir, vec![strip("NZXT Kraken", "k", 1)], timings).await;
    *rig.own.devices.lock().unwrap() = vec![own_device("ring", true), own_device("kb", false)];
    let reply = ok(rig.engine.connect().await);
    assert_eq!(*rig.own.kraken_seen.lock().unwrap(), Some(true));
    assert_eq!(reply["devices"][1]["id"], "ring");
    assert_eq!(reply["devices"][2]["id"], "kb");
    assert_eq!(
        reply["state"]["ring"]["params"]["colors"],
        json!(["#0000ff"])
    );
    assert_eq!(
        rig.own.take_changed(),
        [
            ("ring".to_string(), "static".to_string(), false),
            ("kb".to_string(), "rainbowWave".to_string(), false)
        ]
    );

    let streamed = |id: &str, on| {
        let seen = rig.own.streamed.lock().unwrap();
        seen.contains(&(id.to_string(), on))
    };
    until("streamed", || {
        streamed("ring", true) && streamed("kb", true)
    })
    .await;
    // Also while switched off, so the driver can turn the LEDs dark.
    ok(rig.engine.set_state("ring", &json!({"enabled": false})));
    assert_eq!(
        rig.own.take_changed(),
        [("ring".to_string(), "static".to_string(), false)]
    );
    until("streamed while off", || streamed("ring", false)).await;

    // As in every version so far, they pause while OpenRGB is away.
    rig.fake.disconnect();
    rig.event("conn-lost").await;
    sleep(ms(20)).await;
    let frames = rig.own.frames.load(Ordering::Relaxed);
    sleep(ms(30)).await;
    assert_eq!(rig.own.frames.load(Ordering::Relaxed), frames);
    // Their look can still be changed.
    ok(rig.engine.set_state("kb", &solid("#00ff00")));
    assert_eq!(rig.own.take_changed().len(), 1);
    rig.engine.shutdown().await;
    assert_eq!(rig.dir.json("state.json")["kb-usb"]["effectId"], "static");
}

#[tokio::test]
async fn resume_puts_everything_back() {
    let mut plain = strip("Old", "o", 1);
    plain.modes = vec![mode("Static")];
    let devices = vec![strip("GPU", "g", 1), plain];
    let mut rig = Rig::connected(DataDir::new(), devices).await;
    *rig.own.devices.lock().unwrap() = vec![own_device("ring", true)];
    ok(rig.engine.refresh().await);
    ok(rig.engine.set_state("0", &solid("#00ff00")));
    ok(rig.engine.set_state("1", &solid("#00ff00")));
    sleep(ms(80)).await; // both have their color now
    rig.fake.seen();
    rig.own.take_changed();
    rig.engine.after_resume().await;
    // Sent although the device says it is in Direct mode already.
    assert_eq!(rig.fake.packet_of(MODE).await.device, 0);
    let mut again = [
        rig.fake.packet_of(LEDS).await.device,
        rig.fake.packet_of(LEDS).await.device,
    ];
    again.sort();
    assert_eq!(again, [0, 1]);
    assert_eq!(
        rig.own.take_changed(),
        [("ring".to_string(), "rainbowWave".to_string(), true)]
    );
}

#[tokio::test]
async fn a_requested_refresh_tells_the_page() {
    let mut rig = Rig::connected(DataDir::new(), vec![]).await;
    *rig.own.devices.lock().unwrap() = vec![own_device("kb", false)];
    rig.engine.request_refresh();
    let update = rig.event("devices-updated").await;
    assert_eq!(update["devices"][0]["id"], "kb");
    assert_eq!(update["state"]["kb"]["enabled"], true);
}

// ---------- looks ----------

#[tokio::test]
async fn new_params_replace_the_old_ones() {
    let rig = Rig::connected(DataDir::new(), vec![strip("Fan", "a", 1)]).await;
    let set = |partial: Value| {
        assert_eq!(rig.engine.set_state("0", &partial), json!({"ok": true}));
        rig.state("0")
    };
    set(json!({"effectId": "comet", "fpsGap": 50, "own": 1}));
    // v1.1.1 assigns the partial first and merges `params` after, by which time
    // both sides are the new object: what it leaves out is gone.
    assert_eq!(
        set(json!({"params": {"speed": 9}})),
        json!({"enabled": true, "effectId": "comet", "fpsGap": 50, "own": 1, "params": {"speed": 9}})
    );
    // Without `params` they stay.
    assert_eq!(
        set(json!({"enabled": false, "fpsGap": 0})),
        json!({"enabled": false, "effectId": "comet", "own": 1, "params": {"speed": 9}})
    );
    assert_eq!(
        rig.engine.set_state("9", &json!({})),
        json!({"ok": false, "error": "Unknown device"})
    );
}

#[tokio::test]
async fn change_just_before_a_rescan_is_not_lost() {
    let dir = DataDir::new();
    dir.put(
        "state.json",
        json!({"a": solid("#ff0000"), "gone": solid("#ff0000")}),
    );
    let mut timings = quick();
    timings.save = NEVER;
    let rig = Rig::new(dir, vec![strip("Fan", "a", 1)], timings).await;
    ok(rig.engine.connect().await);
    ok(rig.engine.set_state("0", &solid("#00ff00")));
    let reply = ok(rig.engine.refresh().await);
    assert_eq!(reply["state"]["0"]["params"]["colors"], json!(["#00ff00"]));
    let saved = rig.dir.json("state.json");
    assert_eq!(saved["a"]["params"]["colors"], json!(["#00ff00"]));
    assert_eq!(saved["gone"], solid("#ff0000"));
}

#[tokio::test]
async fn changes_are_saved_once_they_stop() {
    let rig = Rig::connected(DataDir::new(), vec![strip("Fan", "a", 1)]).await;
    for speed in 0..10 {
        ok(rig
            .engine
            .set_state("0", &json!({"params": {"speed": speed}})));
    }
    assert_eq!(rig.dir.json("state.json"), Value::Null);
    until("saved", || {
        rig.dir.json("state.json")["a"]["params"] == json!({"speed": 9})
    })
    .await;
}

#[tokio::test]
async fn pending_save_flushed_on_shutdown() {
    let mut timings = quick();
    timings.save = NEVER;
    let rig = Rig::new(DataDir::new(), vec![strip("Fan", "a", 1)], timings).await;
    ok(rig.engine.connect().await);
    ok(rig.engine.set_state("0", &solid("#00ff00")));
    ok(rig.engine.apply_all(&json!({"effectId": "comet"})));
    rig.engine.shutdown().await;
    assert_eq!(rig.dir.json("state.json")["a"]["effectId"], "comet");
    assert_eq!(
        rig.dir.json("settings.json")["lastLook"]["effectId"],
        "comet"
    );
}

#[tokio::test]
async fn apply_all_updates_absent_devices_and_last_look() {
    let dir = DataDir::new();
    dir.put(
        "state.json",
        json!({
            "a": {"enabled": false, "effectId": "static", "params": {"speed": 1, "scale": 2}},
            "gone": {"enabled": false, "effectId": "static", "params": {"speed": 3, "scale": 4}},
        }),
    );
    let rig = Rig::connected(dir, vec![strip("Fan", "a", 1)]).await;
    let partials = [
        json!({"effectId": "comet"}),
        json!({"params": {"speed": 70}}),
        json!({"params": {"brightness": 60}}),
    ];
    for partial in partials {
        assert_eq!(rig.engine.apply_all(&partial), json!({"ok": true}));
    }
    assert_eq!(rig.state("0")["effectId"], "comet");
    // At once, for a device that turns up now.
    let last = json!({"effectId": "comet",
        "params": {"speed": 70, "brightness": 60, "scale": 2, "colors": ["#ff0000"]}});
    assert_eq!(rig.engine.settings()["lastLook"], last);
    until("saved", || {
        rig.dir.json("settings.json")["lastLook"] == last
    })
    .await;
    let saved = rig.dir.json("state.json");
    assert_eq!(saved["a"]["effectId"], "comet");
    assert_eq!(
        saved["gone"],
        json!({"enabled": false, "effectId": "comet",
            "params": {"speed": 70, "scale": 4, "brightness": 60}})
    );
}

#[tokio::test]
async fn the_last_look_is_saved_later_if_it_could_not_be_at_once() {
    // Either settings.json can't be written or it could never be read.
    for blocked in ["settings.json.tmp", "settings.json"] {
        let dir = DataDir::new();
        let blocker = dir.0.join(blocked);
        std::fs::create_dir(&blocker).unwrap();
        let rig = Rig::connected(dir, vec![strip("Fan", "a", 1)]).await;
        ok(rig.engine.apply_all(&json!({"effectId": "comet"})));
        until("saved", || {
            rig.dir.json("state.json")["a"]["effectId"] == "comet"
        })
        .await;
        sleep(ms(50)).await; // for the settings, which come next
        std::fs::remove_dir(&blocker).unwrap();
        rig.engine.shutdown().await;
        let saved = rig.dir.json("settings.json");
        assert_eq!(saved["lastLook"]["effectId"], "comet", "{blocked}");
    }
}

#[tokio::test(start_paused = true)]
async fn apply_all_before_the_first_connection_still_reaches_saved_devices() {
    let dir = DataDir::new();
    dir.put("state.json", json!({"gone": solid("#ff0000")}));
    let engine = Engine::new(
        Shared::new(dir.0.clone()),
        Arc::new(Starter {
            failures: usize::MAX,
            ..Starter::default()
        }),
        Arc::new(Own::default()),
        "127.0.0.1:1".into(),
    );
    engine.start();
    ok(engine.apply_all(&json!({"effectId": "comet"})));
    sleep(ms(590)).await;
    assert_eq!(dir.json("state.json")["gone"]["effectId"], "static");
    sleep(ms(20)).await;
    until("saved", || {
        dir.json("state.json")["gone"]["effectId"] == "comet"
    })
    .await;
    assert_eq!(engine.settings().get("lastLook"), None);
}

/// Something unreadable where the file should be: a folder gives a real error.
#[tokio::test]
async fn saved_looks_survive_a_time_when_they_cannot_be_read() {
    let dir = DataDir::new();
    let path = dir.0.join("state.json");
    std::fs::create_dir(&path).unwrap();
    let devices = vec![strip("Fan", "a", 1), strip("Strip", "b", 1)];
    let mut timings = quick();
    timings.save = NEVER;
    let rig = Rig::new(dir, devices, timings).await;
    ok(rig.engine.connect().await);
    assert_eq!(rig.state("0")["effectId"], "rainbowWave");
    ok(rig.engine.set_state("1", &solid("#0000ff")));
    ok(rig.engine.refresh().await);
    assert_eq!(rig.state("1")["params"]["colors"], json!(["#0000ff"]));
    std::fs::remove_dir(&path).unwrap();
    rig.dir.put(
        "state.json",
        json!({"a": solid("#00ff00"), "b": solid("#00ff00"), "gone": solid("#00ff00")}),
    );
    rig.engine.shutdown().await;
    let saved = rig.dir.json("state.json");
    // Nobody touched "a": the stand-in look must not replace its own.
    assert_eq!(saved["a"]["params"]["colors"], json!(["#00ff00"]));
    assert_eq!(saved["b"]["params"]["colors"], json!(["#0000ff"]));
    assert_eq!(saved["gone"], solid("#00ff00"));
    assert_eq!(rig.state("0")["effectId"], "static");
}

#[tokio::test]
async fn profiles_are_shown_at_once_and_saved() {
    let mut rig = Rig::connected(DataDir::new(), vec![strip("Fan", "a", 1)]).await;
    *rig.own.devices.lock().unwrap() = vec![own_device("ring", true)];
    ok(rig.engine.refresh().await);
    // Refreshed so rarely that only a new look can make it send a frame.
    let mut rare = solid("#00ff00");
    rare["fpsGap"] = json!(3_600_000);
    ok(rig.engine.set_state("0", &rare));
    assert_eq!(
        rig.engine.save_profile("Green"),
        json!({"ok": true, "profiles": ["Green"]})
    );
    assert_eq!(rig.engine.load_profiles()["Green"]["version"], 2);
    ok(rig.engine.set_state("0", &solid("#ff0000")));
    ok(rig.engine.set_state("0", &json!({"fpsGap": 0})));
    rig.shows(0, &[RED]).await;
    rig.own.take_changed();
    let reply = ok(rig.engine.apply_profile("Green"));
    assert_eq!(reply["state"]["0"]["params"]["colors"], json!(["#00ff00"]));
    assert_eq!(rig.dir.json("state.json")["a"], reply["state"]["0"]);
    assert_eq!(rig.frame(0).await.1, [GREEN]);
    assert_eq!(rig.own.take_changed().len(), 1);
    assert_eq!(
        rig.engine.apply_profile("Nope"),
        json!({"ok": false, "error": "Profile not found"})
    );
    assert_eq!(
        rig.engine.save_profile(" "),
        json!({"ok": false, "error": "Pick a different profile name"})
    );
}

/// A connected rig showing red, whose "Green" profile was applied while
/// state.json could not be written.
async fn applied_but_not_saved(save: Duration) -> Rig {
    let mut timings = quick();
    timings.save = save;
    let dir = DataDir::new();
    dir.put("state.json", json!({"a": solid("#ff0000")}));
    dir.put(
        "profiles.json",
        json!({"Green": {"version": 2, "byKey": {"a": solid("#00ff00")}}}),
    );
    let rig = Rig::new(dir, vec![strip("Fan", "a", 1)], timings).await;
    ok(rig.engine.connect().await);
    // Saving goes through this file; a folder in its place makes it fail.
    let blocker = rig.dir.0.join("state.json.tmp");
    std::fs::create_dir(&blocker).unwrap();
    let reply = ok(rig.engine.apply_profile("Green"));
    assert_eq!(reply["state"]["0"], solid("#00ff00"));
    assert_eq!(rig.dir.json("state.json")["a"], solid("#ff0000"));
    std::fs::remove_dir(&blocker).unwrap();
    rig
}

#[tokio::test]
async fn a_profile_that_could_not_be_saved_survives_a_rescan() {
    let rig = applied_but_not_saved(NEVER).await;
    let reply = ok(rig.engine.refresh().await);
    let colors = json!(["#00ff00"]);
    assert_eq!(reply["state"]["0"]["params"]["colors"], colors);
    assert_eq!(rig.dir.json("state.json")["a"]["params"]["colors"], colors);
}

#[tokio::test]
async fn a_profile_that_could_not_be_saved_is_saved_later() {
    let rig = applied_but_not_saved(ms(40)).await;
    until("saved", || {
        rig.dir.json("state.json")["a"]["params"]["colors"] == json!(["#00ff00"])
    })
    .await;
}

// ---------- zones ----------

#[tokio::test]
async fn a_set_zone_size_is_kept() {
    let mut rig = Rig::connected(DataDir::new(), vec![board("b", 0)]).await;
    rig.fake.seen();
    let reply = ok(rig.engine.resize_zone(0, 0, 30).await);
    assert_eq!(reply["devices"][0]["ledCount"], 30);
    assert_eq!(rig.dir.json("zones.json"), json!({"b": {"JRAINBOW": 30}}));
    let resize = rig.fake.packet_of(RESIZE).await;
    assert_eq!(resize.body, [0, 0, 0, 0, 30, 0, 0, 0]);
    assert_eq!(rig.fake.packet_of(MODE).await.device, 0);
}

#[tokio::test]
async fn an_rgbw_strip_gets_the_slots_it_needs() {
    let dir = DataDir::new();
    dir.put(
        "zonefmt.json",
        json!({"other": {"X": {"format": "rgbw", "physical": 3}}}),
    );
    let mut rig = Rig::connected(dir, vec![board("b", 0)]).await;
    ok(rig.engine.set_state("0", &solid("#00ff00")));
    let reply = ok(rig.engine.set_zone_format(0, 0, "rgbw", 28.6).await);
    let zone = &reply["devices"][0]["zones"][0];
    assert_eq!(zone["ledsCount"], 39);
    assert_eq!(zone["fmt"], json!({"format": "rgbw", "physical": 29}));
    assert_eq!(rig.dir.json("zones.json"), json!({"b": {"JRAINBOW": 39}}));
    let want = rgbw::pack(&[GREEN; 29], 39, "rgbw");
    rig.shows(0, &want).await;

    // No more slots than the header has.
    let reply = ok(rig.engine.set_zone_format(0, 0, "rgbw-alt", 90.0).await);
    assert_eq!(reply["devices"][0]["zones"][0]["ledsCount"], 100);

    let reply = ok(rig.engine.set_zone_format(0, 0, "rgb", 0.0).await);
    let zone = &reply["devices"][0]["zones"][0];
    assert_eq!(
        (&zone["ledsCount"], &zone["fmt"]),
        (&json!(1), &Value::Null)
    );
    assert_eq!(
        rig.dir.json("zonefmt.json"),
        json!({"other": {"X": {"format": "rgbw", "physical": 3}}, "b": {}})
    );
    assert_eq!(
        rig.engine.set_zone_format(0, 0, "grb", 5.0).await,
        json!({"ok": false, "error": "Unknown LED type"})
    );
    assert_eq!(
        rig.engine.set_zone_format(0, 7, "rgb", 5.0).await,
        json!({"ok": false, "error": "Unknown device/zone"})
    );
}

#[tokio::test]
async fn auto_set_sizes_every_header() {
    let devices = vec![board("b", 8), board("c", 0), strip("Fan", "a", 3)];
    let mut rig = Rig::connected(DataDir::new(), devices).await;
    let reply = ok(rig.engine.auto_set_zones("detected").await);
    assert_eq!(reply["touched"], 2);
    let zones = json!({"b": {"JRAINBOW": 8}, "c": {"JRAINBOW": 100}});
    assert_eq!(rig.dir.json("zones.json"), zones);
    let reply = ok(rig.engine.auto_set_zones("max").await);
    assert_eq!(reply["devices"][0]["ledCount"], 100);
    let resized: Vec<_> = rig
        .fake
        .seen()
        .iter()
        .filter(|p| p.command == RESIZE)
        .map(|p| p.device)
        .collect();
    assert_eq!(resized, [1, 0]);
}

#[tokio::test]
async fn zone_calls_need_a_connection() {
    let rig = Rig::new(DataDir::new(), vec![], quick()).await;
    let no = json!({"ok": false, "error": "Not connected"});
    assert_eq!(rig.engine.resize_zone(0, 0, 1).await, no);
    assert_eq!(rig.engine.set_zone_format(0, 0, "rgb", 1.0).await, no);
    assert_eq!(rig.engine.auto_set_zones("max").await, no);
    assert_eq!(rig.engine.refresh().await, no);
}

// ---------- settings ----------

#[tokio::test]
async fn settings_take_effect_at_once() {
    let mut rig = Rig::connected(DataDir::new(), vec![strip("DRAM", "r", 1)]).await;
    *rig.own.devices.lock().unwrap() = vec![own_device("ring", true), own_device("kb", false)];
    ok(rig.engine.refresh().await);
    rig.own.take_changed();
    let reply = ok(rig.engine.set_settings(&json!({"theme": "light"})));
    assert_eq!(reply["settings"], rig.engine.settings());
    assert_eq!(rig.dir.json("settings.json")["theme"], "light");
    assert_eq!(rig.own.take_changed(), []);

    ok(rig
        .engine
        .set_settings(&json!({"krakenRingMode": "smooth"})));
    assert_eq!(
        rig.own.take_changed(),
        [("ring".to_string(), "rainbowWave".to_string(), true)]
    );
    // Same mode again: nothing to do.
    ok(rig
        .engine
        .set_settings(&json!({"krakenRingMode": "smooth"})));
    assert_eq!(rig.own.take_changed(), []);

    rig.frame(0).await;
    ok(rig.engine.set_settings(&json!({"dramGapMs": 3_600_000})));
    sleep(ms(20)).await;
    rig.fake.seen();
    sleep(ms(80)).await;
    assert!(rig.fake.seen().is_empty());
}

#[tokio::test]
async fn a_locked_settings_file_does_not_stop_the_lights() {
    let mut rig = Rig::connected(DataDir::new(), vec![strip("DRAM", "r", 1)]).await;
    let shared = rig.shared.clone();
    let (held, wait) = std::sync::mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        let _settings = shared.settings.lock().unwrap();
        let _ = wait.recv_timeout(Duration::from_secs(5));
    });
    until("locked", || rig.shared.settings.try_lock().is_err()).await;
    rig.fake.seen();
    for _ in 0..3 {
        rig.frame(0).await;
    }
    held.send(()).unwrap();
    holder.join().unwrap();
}
