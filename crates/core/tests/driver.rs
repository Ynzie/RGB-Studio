//! The Python drivers' processes, and the devices behind them. Most tests talk
//! to a real python3 running fixtures/echo_driver.py.

mod common;

use common::fake_openrgb::*;
use common::DataDir;
use rgb_core::device::{Device, DeviceState};
use rgb_core::driver::{Driver, DriverSpec, KEYBOARD, KRAKEN, MOUSE};
use rgb_core::effects::Effects;
use rgb_core::engine::{Backend, Engine, Extras};
use rgb_core::kraken::{firmware_ring, SpecialDevices};
use rgb_core::settings::{Shared, UiEvent};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::broadcast;
use tokio::time::{interval, sleep, timeout, Instant};

const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// Longer than any answer takes, also on a busy machine.
const LONG: Duration = Duration::from_secs(20);

async fn until(what: &str, check: impl Fn() -> bool) {
    let start = Instant::now();
    while !check() {
        assert!(start.elapsed() < LONG, "never: {what}");
        sleep(ms(5)).await;
    }
}

/// A driver that runs echo_driver.py.
struct Echo {
    driver: Driver,
    starts: Arc<AtomicUsize>,
    pid: Arc<AtomicU32>,
    dir: DataDir,
}

impl Echo {
    fn new(label: &'static str, options: &[&str]) -> Echo {
        let dir = DataDir::new();
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/echo_driver.py");
        let log = dir.0.join("log").to_str().unwrap().to_string();
        let mut args = vec!["-S".into(), "-E".into(), script.to_string()];
        args.extend(["--log".into(), log]);
        args.extend(options.iter().map(|s| s.to_string()));
        let starts = Arc::new(AtomicUsize::new(0));
        let pid = Arc::new(AtomicU32::new(0));
        let (count, seen) = (starts.clone(), pid.clone());
        let driver = Driver::new(
            Box::new(move || {
                Ok(DriverSpec {
                    label,
                    program: "python3".into(),
                    args: args.clone(),
                    by_rid: label == KEYBOARD,
                })
            }),
            Box::new(move |child| {
                count.fetch_add(1, Ordering::SeqCst);
                seen.store(child.id().unwrap(), Ordering::SeqCst);
            }),
        );
        Echo {
            driver,
            starts,
            pid,
            dir,
        }
    }

    fn starts(&self) -> usize {
        self.starts.load(Ordering::SeqCst)
    }

    async fn ask(&self, msg: Value) -> Result<Value, String> {
        self.driver.request(msg, LONG).await
    }

    /// Everything the script has read, with the time in seconds.
    fn log(&self) -> Vec<(f64, Value)> {
        let text = std::fs::read_to_string(self.dir.0.join("log")).unwrap_or_default();
        text.split_inclusive('\n')
            .filter(|line| line.ends_with('\n'))
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// The commands of one kind it has read.
    fn got(&self, cmd: &str) -> Vec<(f64, Value)> {
        let mut log = self.log();
        log.retain(|(_, req)| req["cmd"] == cmd);
        log
    }
}

/// A driver that can't be started, and when that was tried.
fn unavailable(reason: &'static str) -> (Driver, Arc<Mutex<Vec<Instant>>>) {
    let tries = Arc::new(Mutex::new(Vec::new()));
    let seen = tries.clone();
    let resolve = move || {
        seen.lock().unwrap().push(Instant::now());
        Err(reason.to_string())
    };
    (Driver::new(Box::new(resolve), Box::new(|_| {})), tries)
}

fn alive(pid: u32) -> bool {
    if cfg!(windows) {
        let mut list = std::process::Command::new("tasklist");
        let filter = format!("PID eq {pid}");
        let list = list.args(["/nh", "/fo", "csv", "/fi", &filter]).output();
        let list = String::from_utf8_lossy(&list.unwrap().stdout).into_owned();
        return list.contains(&format!("\"{pid}\""));
    }
    // A process that has ended but wasn't waited for still has a folder.
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| !stat.contains(") Z "))
}

fn kill(pid: u32) {
    let pid = pid.to_string();
    // Git for Windows has a "kill" too, but it only knows its own programs.
    let (program, args) = if cfg!(windows) {
        ("taskkill", ["/f", "/pid", &pid])
    } else {
        ("kill", ["-s", "KILL", &pid])
    };
    let done = std::process::Command::new(program).args(args).status();
    assert!(done.unwrap().success(), "{pid} was not killed");
}

// ---------- one driver ----------

#[tokio::test]
async fn late_reply_is_not_given_to_the_next_request() {
    let echo = Echo::new(MOUSE, &[]);
    echo.ask(json!({"n": 0})).await.unwrap();
    let slow = json!({"n": 1, "delay": 0.2});
    assert_eq!(
        echo.driver.request(slow, ms(50)).await.unwrap_err(),
        "The mouse took too long to answer - move it to wake it up."
    );
    for n in 2..5 {
        let reply = echo.ask(json!({"n": n})).await.unwrap();
        assert_eq!(reply["echo"]["n"], n);
    }
    assert_eq!(echo.starts(), 1);
}

#[tokio::test]
async fn a_request_given_up_by_its_caller_keeps_its_place() {
    let echo = Echo::new(KRAKEN, &[]);
    echo.ask(json!({"n": 0})).await.unwrap();
    let dropped = echo.ask(json!({"n": 1, "delay": 0.1}));
    assert!(timeout(ms(20), dropped).await.is_err());
    assert_eq!(echo.ask(json!({"n": 2})).await.unwrap()["echo"]["n"], 2);
}

#[tokio::test]
async fn exit_fails_all_waiting_requests_with_the_last_text_line() {
    let echo = Echo::new(KRAKEN, &[]);
    echo.ask(json!({"n": 0})).await.unwrap();
    let exits = json!({"text": "missing pyusb", "exit": true});
    let (a, b, c, d) = tokio::join!(
        echo.ask(json!({"n": 1, "text": "not this one"})),
        echo.ask(exits),
        echo.ask(json!({"n": 2})),
        echo.ask(json!({"n": 3})),
    );
    assert_eq!(a.unwrap()["echo"]["n"], 1);
    for failed in [b, c, d] {
        assert_eq!(
            failed.unwrap_err(),
            "Kraken driver process exited: missing pyusb"
        );
    }
    assert!(!echo.driver.running());
    assert_eq!(echo.starts(), 1);
}

#[tokio::test]
async fn exit_texts_match_v111() {
    let exit = json!({"exit": true});
    for (label, text) in [
        (KRAKEN, "Kraken driver process exited"),
        (MOUSE, "Peripheral driver stopped"),
        (KEYBOARD, "keyboard driver stopped"),
    ] {
        let echo = Echo::new(label, &[]);
        assert_eq!(echo.ask(exit.clone()).await.unwrap_err(), text);
    }
}

#[tokio::test]
async fn a_driver_that_reports_an_error_and_exits_gives_every_request_the_reason() {
    let echo = Echo::new(KRAKEN, &["--no-start", "No Kraken found"]);
    let mut events = echo.driver.events();
    let (a, b) = tokio::join!(echo.ask(json!({"n": 1})), echo.ask(json!({"n": 2})));
    for failed in [a, b] {
        // The second form if the request came just after the report.
        let error = failed.unwrap_err();
        assert!(
            error == "No Kraken found" || error == "Kraken driver process exited: No Kraken found",
            "{error}"
        );
    }
    let event = events.recv().await.unwrap();
    assert_eq!(event["event"], "error");
    assert_eq!(event["error"], "No Kraken found");
}

#[tokio::test]
async fn an_error_event_answers_what_waits_and_counts_as_no_reply() {
    let echo = Echo::new(KRAKEN, &[]);
    let event = json!({"ok": false, "event": "error", "error": "No Kraken found"});
    let e = echo.ask(json!({"n": 1, "event": event})).await;
    assert_eq!(e.unwrap_err(), "No Kraken found");
    assert_eq!(echo.ask(json!({"n": 2})).await.unwrap()["echo"]["n"], 2);
}

#[tokio::test]
async fn an_error_reply_is_an_error() {
    let echo = Echo::new(MOUSE, &[]);
    let e = echo.ask(json!({"fail": "mouse not found"})).await;
    assert_eq!(e.unwrap_err(), "mouse not found");
    assert_eq!(
        echo.ask(json!({"fail": ""})).await.unwrap_err(),
        "driver error"
    );
    assert_eq!(echo.ask(json!({"n": 1})).await.unwrap()["echo"]["n"], 1);
}

#[tokio::test]
async fn restarts_on_the_next_request() {
    let echo = Echo::new(KRAKEN, &[]);
    echo.ask(json!({"exit": true})).await.unwrap_err();
    // Not by itself, and not for a message that wants no answer.
    echo.driver.send(json!({"cmd": "color"}));
    sleep(ms(100)).await;
    assert!(!echo.driver.running());
    assert_eq!(echo.starts(), 1);

    assert_eq!(echo.ask(json!({"n": 1})).await.unwrap()["echo"]["n"], 1);
    assert!(echo.driver.running());
    assert_eq!(echo.starts(), 2);
    // What failed is not sent again.
    let exits = echo.log().iter().filter(|(_, r)| r["exit"] == true).count();
    assert_eq!(exits, 1);
}

#[tokio::test]
async fn requests_at_the_same_time_start_one_process() {
    let echo = Echo::new(MOUSE, &[]);
    let (a, b, c) = tokio::join!(
        echo.ask(json!({"n": 1})),
        echo.ask(json!({"n": 2})),
        echo.ask(json!({"n": 3}))
    );
    for (n, reply) in [(1, a), (2, b), (3, c)] {
        assert_eq!(reply.unwrap()["echo"]["n"], n);
    }
    assert_eq!(echo.starts(), 1);
}

#[tokio::test]
async fn write_to_a_dead_driver_is_an_error_only_for_that_driver() {
    let (dead, other) = (Echo::new(MOUSE, &[]), Echo::new(KRAKEN, &[]));
    other.ask(json!({"n": 1})).await.unwrap();
    dead.ask(json!({"close_input": true})).await.unwrap();
    let e = dead.ask(json!({"n": 2})).await.unwrap_err();
    assert_eq!(e, "Peripheral driver stopped");
    assert_eq!(other.ask(json!({"n": 3})).await.unwrap()["echo"]["n"], 3);
    assert_eq!(other.starts(), 1);
    // It is ended, not left behind holding the device.
    let pid = dead.pid.load(Ordering::SeqCst);
    until("ended", || !alive(pid)).await;
    assert_eq!(dead.ask(json!({"n": 4})).await.unwrap()["echo"]["n"], 4);
    assert_eq!(dead.starts(), 2);
}

#[tokio::test]
async fn a_killed_driver_fails_its_request_and_starts_again() {
    let (killed, other) = (Echo::new(KRAKEN, &[]), Echo::new(MOUSE, &[]));
    killed.ask(json!({"n": 0})).await.unwrap();
    other.ask(json!({"n": 0})).await.unwrap();
    let pid = killed.pid.load(Ordering::SeqCst);
    assert!(alive(pid));
    let (waiting, _) = tokio::join!(killed.ask(json!({"delay": 20})), async {
        until("read", || killed.log().len() == 3).await;
        kill(pid);
    });
    assert_eq!(waiting.unwrap_err(), "Kraken driver process exited");
    assert!(!alive(pid));
    assert_eq!(other.ask(json!({"n": 1})).await.unwrap()["echo"]["n"], 1);
    assert_eq!(killed.ask(json!({"n": 2})).await.unwrap()["echo"]["n"], 2);
}

#[tokio::test]
async fn rid_replies_out_of_order() {
    let echo = Echo::new(KEYBOARD, &[]);
    let (done, order) = (Mutex::new(Vec::new()), &AtomicUsize::new(0));
    let ask = |n: u32, msg: Value| {
        let (echo, done) = (&echo, &done);
        async move {
            let reply = echo.ask(msg).await.unwrap();
            assert_eq!(reply["echo"]["n"], n);
            done.lock().unwrap().push(n);
            order.fetch_add(1, Ordering::SeqCst);
        }
    };
    tokio::join!(
        ask(1, json!({"n": 1, "later": 0.3})),
        ask(2, json!({"n": 2, "later": 0.15})),
        ask(3, json!({"n": 3})),
    );
    assert_eq!(*done.lock().unwrap(), [3, 2, 1]);
}

#[tokio::test]
async fn a_late_reply_by_rid_is_dropped() {
    let echo = Echo::new(KEYBOARD, &[]);
    echo.ask(json!({"n": 0})).await.unwrap();
    let e = echo.driver.request(json!({"later": 0.1}), ms(20)).await;
    assert_eq!(e.unwrap_err(), "The keyboard took too long to answer.");
    let reply = echo.ask(json!({"n": 1, "later": 0.2})).await.unwrap();
    assert_eq!(reply["echo"]["n"], 1);
}

#[tokio::test]
async fn a_reason_for_not_starting_is_the_answer() {
    let (driver, tries) = unavailable("Python is missing");
    for n in 1..3 {
        let e = driver.request(json!({"n": 1}), LONG).await.unwrap_err();
        assert_eq!(e, "Python is missing");
        assert_eq!(tries.lock().unwrap().len(), n);
    }
    assert!(!driver.running());

    let spec = || {
        Ok(DriverSpec {
            label: KRAKEN,
            program: PathBuf::from("/no/such/python"),
            args: vec![],
            by_rid: false,
        })
    };
    let driver = Driver::new(Box::new(spec), Box::new(|_| {}));
    let e = driver.request(json!({"n": 1}), LONG).await.unwrap_err();
    assert!(e.starts_with("Kraken driver failed to start: "), "{e}");
}

#[tokio::test]
async fn output_that_makes_no_sense_is_dropped() {
    let echo = Echo::new(KRAKEN, &[]);
    for msg in [
        json!({"n": 1, "junk": 5_000_000}),
        json!({"n": 1, "text": "\u{0}{\"ok\":"}),
        json!({"n": 1, "text": "[1,2]"}),
        json!({"n": 1, "text": "null"}),
        json!({"n": 1, "text": ""}),
        json!({"n": 1, "stderr": 1_000_000}),
        json!({"n": 1, "event": {"event": "ready"}}),
    ] {
        assert_eq!(echo.ask(msg.clone()).await.unwrap()["echo"], msg);
    }
    let long = json!({"text": "é".repeat(500), "exit": true});
    let e = echo.ask(long).await.unwrap_err();
    assert_eq!(
        e,
        format!("Kraken driver process exited: {}", "é".repeat(200))
    );
}

#[tokio::test]
async fn an_answer_too_long_to_keep_still_counts_as_one() {
    let echo = Echo::new(KRAKEN, &[]);
    let huge = json!({"n": 1, "pad": "x".repeat(5_000_000)});
    let e = echo.ask(huge).await.unwrap_err();
    assert_eq!(e, "The driver's answer was too long.");
    assert_eq!(echo.ask(json!({"n": 2})).await.unwrap()["echo"]["n"], 2);
}

#[tokio::test]
async fn messages_pile_up_only_so_far_while_the_driver_is_busy() {
    let echo = Echo::new(KEYBOARD, &["--silent"]);
    // Fills the pipe too, which holds 64 KB.
    let pad = "x".repeat(1000);
    let busy = echo.ask(json!({"n": 1, "delay": 0.3}));
    let ((), reply) = tokio::join!(
        async {
            until("read", || echo.log().len() == 2).await;
            for _ in 0..1000 {
                echo.driver.send(json!({"cmd": "color", "pad": pad}));
                tokio::task::yield_now().await;
            }
        },
        busy
    );
    reply.unwrap();
    // A request is not held back by them.
    echo.ask(json!({"n": 2})).await.unwrap();
    let colors = echo.got("color").len();
    assert!((64..300).contains(&colors), "{colors}");
}

// ---------- shutting down ----------

#[tokio::test]
async fn shutdown_sends_the_farewell_and_lets_the_driver_finish() {
    let echo = Echo::new(KRAKEN, &[]);
    echo.ask(json!({"n": 1})).await.unwrap();
    let mut events = echo.driver.events();
    let farewell = vec![json!({"cmd": "restore"}), json!({"cmd": "quit"})];
    echo.driver.shutdown(farewell).await;
    assert!(!echo.driver.running());
    assert!(!alive(echo.pid.load(Ordering::SeqCst)));
    let log: Vec<Value> = echo.log().into_iter().map(|(_, what)| what).collect();
    assert_eq!(
        log[2..],
        [
            json!({"cmd": "restore"}),
            json!({"cmd": "quit"}),
            json!("end")
        ]
    );
    // Closing on purpose is no news.
    assert!(events.try_recv().is_err());

    echo.driver.shutdown(vec![json!({"cmd": "quit"})]).await;
    let e = echo.ask(json!({"n": 2})).await.unwrap_err();
    assert_eq!(e, "RGB Studio is closing");
    assert_eq!(echo.starts(), 1);
}

#[tokio::test]
async fn shutdown_ends_the_drivers_input() {
    let echo = Echo::new(KRAKEN, &[]);
    echo.ask(json!({"n": 1})).await.unwrap();
    echo.driver.shutdown(vec![]).await;
    assert_eq!(echo.log().last().unwrap().1, json!("end"));
}

#[tokio::test]
async fn shutdown_kills_a_driver_that_does_not_listen() {
    let echo = Echo::new(KRAKEN, &["--stay"]);
    echo.ask(json!({"n": 1})).await.unwrap();
    // Busy, with a pipe too full for the farewell.
    let busy = echo.driver.clone();
    let waiting = tokio::spawn(async move { busy.request(json!({"delay": 20}), LONG).await });
    until("busy", || echo.log().len() == 3).await;
    let big = echo.driver.clone();
    tokio::spawn(async move { big.request(json!({"pad": "x".repeat(200_000)}), LONG).await });
    sleep(ms(20)).await;

    let start = Instant::now();
    let quit = || vec![json!({"cmd": "quit"})];
    // Twice at once.
    tokio::join!(echo.driver.shutdown(quit()), echo.driver.shutdown(quit()));
    let took = start.elapsed();
    assert!(took >= ms(390) && took < Duration::from_secs(5), "{took:?}");
    assert!(!alive(echo.pid.load(Ordering::SeqCst)));
    assert!(waiting.await.unwrap().is_err());
}

#[tokio::test]
async fn shutdown_of_a_driver_that_never_started_does_nothing() {
    let echo = Echo::new(KRAKEN, &[]);
    echo.driver.shutdown(vec![json!({"cmd": "quit"})]).await;
    assert_eq!(echo.starts(), 0);
}

#[tokio::test]
async fn shutdown_does_not_wait_for_a_driver_that_is_starting() {
    let started = Arc::new(AtomicUsize::new(0));
    let seen = started.clone();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    let driver = Driver::new(
        Box::new(move || {
            wait.lock().unwrap().recv().unwrap();
            Ok(DriverSpec {
                label: KRAKEN,
                program: "python3".into(),
                args: vec!["-c".into(), "input()".into()],
                by_rid: false,
            })
        }),
        Box::new(move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
        }),
    );
    let asking = driver.clone();
    let asked = tokio::spawn(async move { asking.request(json!({"n": 1}), LONG).await });
    sleep(ms(20)).await;
    let start = Instant::now();
    driver.shutdown(vec![]).await;
    assert!(start.elapsed() < ms(300));
    go.send(()).unwrap();
    assert_eq!(asked.await.unwrap().unwrap_err(), "RGB Studio is closing");
    assert_eq!(started.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn dropping_everything_ends_the_process() {
    let echo = Echo::new(KRAKEN, &["--stay"]);
    let (driver, pid) = (echo.driver.clone(), echo.pid.clone());
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(driver.request(json!({"n": 1}), LONG)).unwrap();
    })
    .join()
    .unwrap();
    let pid = pid.load(Ordering::SeqCst);
    until("ended", || !alive(pid)).await;
}

// ---------- the ring and the keyboard ----------

fn look(v: Value) -> DeviceState {
    serde_json::from_value(v).unwrap()
}

fn solid(color: &str) -> DeviceState {
    look(json!({"enabled": true, "effectId": "static", "params": {"colors": [color]}}))
}

/// The ring and the keyboard, without an engine: the test makes the calls.
struct Bench {
    special: Arc<SpecialDevices>,
    shared: Arc<Shared>,
    events: broadcast::Receiver<UiEvent>,
    list_changes: Arc<AtomicUsize>,
    dir: DataDir,
}

impl Bench {
    fn new(mode: &str, kraken: &Driver, keyboard: &Driver) -> Bench {
        let dir = DataDir::new();
        dir.put(
            "settings.json",
            json!({"krakenRingMode": mode, "ringModeFix1": true, "ringModeFix2": true,
                "ringModeFix3": true, "ringFpsFix1": true}),
        );
        let shared = Shared::new(dir.0.clone());
        let events = shared.events.subscribe();
        let special = SpecialDevices::new(shared.clone(), kraken.clone(), keyboard.clone());
        let list_changes = Arc::new(AtomicUsize::new(0));
        let count = list_changes.clone();
        special.on_list_change(Box::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        }));
        Bench {
            special,
            shared,
            events,
            list_changes,
            dir,
        }
    }

    fn set_mode(&self, mode: &str) {
        let partial = json!({"krakenRingMode": mode});
        self.shared.update_settings(partial.as_object().unwrap());
    }

    fn device(&self, id: &str) -> Option<Device> {
        let mut list = self.special.devices(false).into_iter();
        list.find(|d| d.id.to_string() == id)
    }

    /// Keeps calling `stream` for the ring, as the engine does, with whatever
    /// look is in the returned slot. More often than the engine: that the ring
    /// gets no more than 30 frames a second must not depend on it.
    fn stream_ring(&self, st: DeviceState) -> Arc<Mutex<DeviceState>> {
        self.stream_as(self.device("kraken-ring").unwrap(), st)
    }

    fn stream_as(&self, ring: Device, st: DeviceState) -> Arc<Mutex<DeviceState>> {
        let (special, slot) = (self.special.clone(), Arc::new(Mutex::new(st)));
        let looks = slot.clone();
        tokio::spawn(async move {
            let mut ticks = interval(ms(10));
            let start = Instant::now();
            loop {
                let t = ticks.tick().await.duration_since(start).as_secs_f64();
                let st = looks.lock().unwrap().clone();
                special.stream(&ring, &st, t);
            }
        });
        slot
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
        timeout(LONG, next).await.expect(name)
    }

    fn app_log(&self) -> String {
        std::fs::read_to_string(self.dir.0.join("app.log")).unwrap_or_default()
    }
}

fn no_driver() -> Driver {
    unavailable("not in this test").0
}

#[test]
fn firmware_ring_matches_v111() {
    // Made by running the ring code of v1.1.1's main.js: [look, LEDs, message].
    let cases: Vec<(DeviceState, usize, Value)> =
        serde_json::from_str(include_str!("fixtures/firmware_ring.json")).unwrap();
    let mut effects = std::collections::HashSet::new();
    let mut fx = Effects::new();
    for (st, leds, want) in cases {
        let got = firmware_ring(&st.effect_id, &st, leds, &mut fx);
        assert_eq!(got, want, "{st:?}");
        effects.insert(st.effect_id);
    }
    for e in rgb_core::effects::list() {
        assert!(effects.contains(e.id), "{} is not covered", e.id);
    }
}

#[tokio::test(start_paused = true)]
async fn ring_backs_off_500ms_steps_to_5s() {
    let (kraken, tries) = unavailable("no Python");
    let bench = Bench::new("live", &kraken, &no_driver());
    bench.stream_ring(solid("#ff0000"));
    sleep(Duration::from_secs(45)).await;
    let tries = tries.lock().unwrap().clone();
    let gaps: Vec<u128> = tries
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).as_millis())
        .collect();
    let want = [
        500, 1000, 1500, 2000, 2500, 3000, 3500, 4000, 4500, 5000, 5000,
    ];
    assert!(gaps.len() >= want.len(), "{gaps:?}");
    for (gap, want) in gaps.iter().zip(want) {
        assert!((want..want + 70).contains(gap), "{gaps:?}");
    }
    // Logged once, not every time.
    let log = bench.app_log();
    assert_eq!(
        log.matches("kraken ring frame failed: no Python").count(),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn ring_stops_with_the_lighting() {
    let (kraken, tries) = unavailable("no Python");
    let bench = Bench::new("live", &kraken, &no_driver());
    let ring = bench.device("kraken-ring").unwrap();
    // The second failure makes it wait 1 s, and the last call is made at the
    // start of that.
    for wait in [600, 100, 5000] {
        bench.special.stream(&ring, &solid("#ff0000"), 0.0);
        sleep(ms(wait)).await;
    }
    assert_eq!(tries.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn ring_frame_waits_for_reply() {
    let echo = Echo::new(KRAKEN, &["--leds-take", "0.2"]);
    let bench = Bench::new("live", &echo.driver, &no_driver());
    let slot = bench.stream_ring(solid("#000001"));
    until("the first frame", || !echo.got("leds").is_empty()).await;
    // These all come up while the first frame is on its way.
    for color in ["#000002", "#000003", "#000004"] {
        *slot.lock().unwrap() = solid(color);
        sleep(ms(35)).await;
    }
    until("the second frame", || echo.got("leds").len() == 2).await;
    *slot.lock().unwrap() = solid("#000005");
    until("the third frame", || echo.got("leds").len() == 3).await;

    let frames = echo.got("leds");
    let first = |f: &Value| f["ring"][0].as_str().unwrap().to_string();
    assert_eq!(first(&frames[0].1), "000001");
    assert_eq!(first(&frames[1].1), "000004", "only the newest is kept");
    assert_eq!(first(&frames[2].1), "000005");
    for pair in frames.windows(2) {
        assert!(pair[1].0 - pair[0].0 > 0.19, "sent before the answer");
    }
}

#[tokio::test]
async fn ring_frames_look_as_in_v111() {
    let echo = Echo::new(KRAKEN, &["--lights", "4", "2"]);
    let bench = Bench::new("live", &echo.driver, &no_driver());
    assert_eq!(
        bench.special.ring_info(),
        json!({"ring": 24, "fans": 0, "known": false})
    );
    let ring = json!(bench.device("kraken-ring").unwrap());
    assert_eq!(
        ring,
        json!({"id": "kraken-ring", "name": "Kraken Elite \u{2014} Pump Ring", "type": "AIO",
            "location": "kraken-usb-ring", "serial": "kraken-usb-ring", "ledCount": 24,
            "zones": [], "kraken": true})
    );
    let slot = bench.stream_ring(solid("#ff0000"));
    // The driver is asked once how many LEDs there are.
    until("told", || bench.list_changes.load(Ordering::SeqCst) == 1).await;
    assert_eq!(
        bench.special.ring_info(),
        json!({"ring": 4, "fans": 2, "known": true})
    );
    let last = || echo.got("leds").last().unwrap().1.clone();
    let leds = |color: &str, ring: usize, fans: usize| {
        json!({"cmd": "leds", "ring": vec![color; ring], "fans": vec![color; fans],
            "reinit": false})
    };
    until("fans", || last() == leds("ff0000", 4, 2)).await;
    let ring = bench.device("kraken-ring").unwrap();
    assert_eq!(ring.name, "Kraken Elite \u{2014} Pump Ring + Fans");
    assert_eq!(ring.led_count, 6);
    *slot.lock().unwrap() = look(json!({"enabled": false, "effectId": "static"}));
    until("dark", || last() == leds("000000", 4, 2)).await;

    let sent: Vec<Value> = echo.log().into_iter().map(|(_, req)| req).collect();
    assert_eq!(sent[1], leds("ff0000", 24, 0));
    assert_eq!(sent[2], json!({"cmd": "lightinfo"}));
    assert_eq!(echo.got("lightinfo").len(), 1);
}

#[tokio::test]
async fn a_still_ring_is_sent_every_2s_and_an_animated_one_30_times_a_second() {
    let echo = Echo::new(KRAKEN, &["--lights", "24", "0"]);
    let bench = Bench::new("live", &echo.driver, &no_driver());
    // Up already, so that Python's start doesn't count.
    echo.ask(json!({"cmd": "status"})).await.unwrap();
    let slot = bench.stream_ring(solid("#ff0000"));
    until("two frames", || echo.got("leds").len() == 2).await;
    let still = echo.got("leds");
    let gap = still[1].0 - still[0].0;
    // The script can be late to note the first one on a busy machine.
    assert!(gap > 1.6, "{gap}");

    *slot.lock().unwrap() = look(json!({"enabled": true, "effectId": "rainbowWave"}));
    let start = Instant::now();
    sleep(ms(500)).await;
    let frames = echo.got("leds").len() - 2;
    // Fewer on a busy machine, but never more.
    let most = start.elapsed().as_millis() as usize / 33 + 2;
    assert!((2..=most).contains(&frames), "{frames} of {most}");

    // A reset sends even what the ring shows already, with a new handshake.
    *slot.lock().unwrap() = solid("#ff0000");
    sleep(ms(200)).await;
    let before = echo.got("leds").len();
    bench.special.reset_ring();
    until("sent again", || echo.got("leds").len() == before + 1).await;
    let reinit: Vec<bool> = echo
        .got("leds")
        .iter()
        .map(|(_, f)| f["reinit"] == true)
        .collect();
    assert!(reinit[before]);
    assert_eq!(reinit.iter().filter(|r| **r).count(), 1);
}

#[tokio::test]
async fn back_in_live_mode_the_ring_gets_a_handshake() {
    let echo = Echo::new(KRAKEN, &[]);
    let bench = Bench::new("live", &echo.driver, &no_driver());
    bench.stream_ring(solid("#ff0000"));
    until("streamed", || echo.got("leds").len() == 1).await;
    // The engine doesn't pass this on while the ring isn't listed.
    bench.set_mode("smooth");
    sleep(ms(100)).await;
    bench.set_mode("live");
    until("streamed again", || echo.got("leds").len() == 2).await;
    assert_eq!(echo.got("leds")[1].1["reinit"], true);
}

#[tokio::test]
async fn smooth_mode_sends_the_coolers_own_animation_once() {
    let echo = Echo::new(KRAKEN, &[]);
    let mut bench = Bench::new("smooth", &echo.driver, &no_driver());
    let ring = bench.device("kraken-ring").unwrap();
    // A slider being dragged.
    for speed in 0..20 {
        let st = json!({"enabled": true, "effectId": "comet",
            "params": {"speed": speed, "colors": ["#00ff00"]}});
        bench.special.changed(&ring, &look(st), false);
        sleep(ms(5)).await;
    }
    assert_eq!(bench.event("ring-synced").await, json!("marquee-3"));
    let st = look(json!({"enabled": true, "effectId": "comet",
        "params": {"speed": 20, "colors": ["#00ff00"]}}));
    // The same again: only when forced.
    bench.special.changed(&ring, &st, false);
    sleep(ms(700)).await;
    bench.special.changed(&ring, &st, true);
    bench.event("ring-synced").await;
    let sent: Vec<Value> = echo.log().into_iter().skip(1).map(|(_, r)| r).collect();
    let want = json!({"cmd": "ring", "mode": "marquee-3", "colors": ["00ff00"], "speed": 1});
    assert_eq!(sent, [want.clone(), want]);

    // Switched to in-sync, the effects stream it instead.
    bench.set_mode("live");
    bench.special.changed(&ring, &st, true);
    bench.stream_ring(st);
    until("streamed", || !echo.got("leds").is_empty()).await;
    assert_eq!(echo.got("leds")[0].1["reinit"], true);
    sleep(ms(700)).await;
    assert_eq!(echo.got("ring").len(), 2);
}

#[tokio::test]
async fn a_failed_animation_is_reported() {
    let (kraken, tries) = unavailable("no Python");
    let mut bench = Bench::new("smooth", &kraken, &no_driver());
    let ring = bench.device("kraken-ring").unwrap();
    bench.special.changed(&ring, &solid("#ff0000"), false);
    assert_eq!(bench.event("ring-sync-failed").await, json!("no Python"));
    sleep(ms(700)).await;
    assert_eq!(tries.lock().unwrap().len(), 1, "tried again by itself");
}

#[tokio::test]
async fn an_absent_kraken_is_left_alone_until_it_appears() {
    let echo = Echo::new(KRAKEN, &[]);
    let mut bench = Bench::new("smooth", &echo.driver, &no_driver());
    let ring = bench.device("kraken-ring").unwrap();
    bench.special.changed(&ring, &solid("#00ff00"), false);
    bench.special.set_present(Some(false), Some(false));
    assert_eq!(bench.list_changes.load(Ordering::SeqCst), 1);
    assert!(bench.special.devices(false).is_empty());
    assert_eq!(bench.special.ring_info(), Value::Null);
    bench.special.changed(&ring, &solid("#ff0000"), true);
    sleep(ms(700)).await;
    assert_eq!(echo.starts(), 0);

    bench.special.set_present(Some(true), Some(false));
    assert_eq!(bench.list_changes.load(Ordering::SeqCst), 2);
    bench.special.set_present(Some(true), Some(false));
    assert_eq!(bench.list_changes.load(Ordering::SeqCst), 2);
    // Until it is listed again, its look may be out of date.
    sleep(ms(700)).await;
    assert_eq!(echo.starts(), 0);
    bench.stream_ring(solid("#ff0000"));
    assert_eq!(bench.event("ring-synced").await, json!("fixed"));
    assert_eq!(echo.got("ring")[0].1["colors"], json!(["ff0000"]));
}

#[tokio::test]
async fn keyboard_color_deduped_and_resent_every_2s() {
    let echo = Echo::new(KEYBOARD, &["--silent", "--name", "M1 V5 HE"]);
    let bench = Bench::new("live", &no_driver(), &echo.driver);
    bench.special.set_present(Some(false), None);
    until("the keyboard", || bench.device("monsgeek-he").is_some()).await;
    let keyboard = bench.device("monsgeek-he").unwrap();
    let frame = |n: u32| f64::from(n) * 0.033;
    let mut colors = Vec::new();
    for n in 0..100 {
        bench.special.stream(&keyboard, &solid("#ff8000"), frame(n));
    }
    echo.ask(json!({"n": 1})).await.unwrap();
    colors.extend(["ff8000", "ff8000"]);
    let hexes = || -> Vec<String> {
        let hex = |(_, r): (f64, Value)| r["hex"].as_str().unwrap().to_string();
        echo.got("color").into_iter().map(hex).collect()
    };
    assert_eq!(hexes(), colors);

    // A change goes out at once, off is black, and force repeats.
    bench
        .special
        .stream(&keyboard, &solid("#0000ff"), frame(100));
    let off = look(json!({"enabled": false, "effectId": "static"}));
    bench.special.stream(&keyboard, &off, frame(101));
    bench.special.stream(&keyboard, &off, frame(102));
    bench.special.changed(&keyboard, &off, true);
    bench.special.stream(&keyboard, &off, frame(103));
    bench
        .special
        .stream(&keyboard, &solid("#0000ff"), frame(104));
    echo.ask(json!({"n": 2})).await.unwrap();
    colors.extend(["0000ff", "000000", "000000", "0000ff"]);
    assert_eq!(hexes(), colors);

    // It gets its last color back for good.
    bench.special.shutdown().await;
    let log: Vec<Value> = echo.log().into_iter().map(|(_, r)| r).collect();
    let end = [
        json!({"cmd": "restore", "hex": "0000ff"}),
        json!({"cmd": "quit"}),
        json!("end"),
    ];
    assert_eq!(log[log.len() - 3..], end);
}

#[tokio::test]
async fn keyboard_comes_and_goes() {
    let echo = Echo::new(KEYBOARD, &["--silent", "--name", "M1 V5 HE"]);
    let bench = Bench::new("live", &no_driver(), &echo.driver);
    let changes = || bench.list_changes.load(Ordering::SeqCst);
    assert!(bench.device("monsgeek-he").is_none());
    assert_eq!(echo.starts(), 0, "not before it is known to be wanted");
    bench.special.set_present(None, None);
    until("listed", || changes() == 1).await;
    assert_eq!(
        json!(bench.device("monsgeek-he").unwrap()),
        json!({"id": "monsgeek-he", "name": "MonsGeek M1 V5 HE", "type": "Keyboard",
            "location": "monsgeek-usb", "serial": "monsgeek-usb", "ledCount": 0, "zones": [],
            "monsgeek": true})
    );
    // Unplugged: the driver says so every 3 s.
    let gone = json!({"ok": false, "event": "error", "error": "unplugged"});
    let back = json!({"ok": true, "event": "ready", "name": "M1"});
    for _ in 0..2 {
        echo.ask(json!({"event": gone})).await.unwrap();
    }
    until("gone", || changes() == 2).await;
    assert!(bench.device("monsgeek-he").is_none());
    echo.ask(json!({"event": back})).await.unwrap();
    until("back", || changes() == 3).await;
    assert_eq!(bench.device("monsgeek-he").unwrap().name, "MonsGeek M1");
    // Crashed: gone, until the next look at what is plugged in.
    echo.ask(json!({"exit": true})).await.unwrap_err();
    until("gone again", || changes() == 4).await;
    assert!(bench.device("monsgeek-he").is_none());
    assert_eq!(echo.starts(), 1);
    bench.special.set_present(None, Some(true));
    until("started again", || changes() == 5).await;
    assert_eq!(echo.starts(), 2);
}

#[tokio::test]
async fn an_absent_keyboard_is_not_asked() {
    let echo = Echo::new(KEYBOARD, &[]);
    let bench = Bench::new("live", &no_driver(), &echo.driver);
    bench.special.set_present(None, Some(false));
    let ask = |n: u32| bench.special.ask_keyboard(json!({"n": n}), LONG);
    assert_eq!(
        ask(1).await.unwrap_err(),
        "MonsGeek keyboard not found (plug it in with the cable)."
    );
    assert_eq!(echo.starts(), 0);
    bench.special.set_present(None, Some(true));
    assert_eq!(ask(2).await.unwrap()["echo"]["n"], 2);
}

#[tokio::test]
async fn a_running_keyboard_driver_is_asked_whatever_the_last_check_said() {
    let echo = Echo::new(KEYBOARD, &[]);
    let bench = Bench::new("live", &no_driver(), &echo.driver);
    let changes = || bench.list_changes.load(Ordering::SeqCst);
    bench.special.set_present(None, Some(true));
    until("listed", || changes() == 1).await;
    // Unplugged during a check and plugged back in: the driver has it open
    // again long before the next check.
    bench.special.set_present(None, Some(false));
    assert!(bench.device("monsgeek-he").is_some());
    let ask = |msg: Value| bench.special.ask_keyboard(msg, LONG);
    assert_eq!(ask(json!({"n": 1})).await.unwrap()["echo"]["n"], 1);
    // Also while it is looking for it.
    let gone = json!({"ok": false, "event": "error", "error": "unplugged"});
    ask(json!({"event": gone})).await.unwrap();
    until("gone", || changes() == 2).await;
    assert_eq!(ask(json!({"n": 2})).await.unwrap()["echo"]["n"], 2);

    // Once it has stopped it isn't started for a keyboard that isn't there.
    ask(json!({"exit": true})).await.unwrap_err();
    assert_eq!(
        ask(json!({"n": 3})).await.unwrap_err(),
        "MonsGeek keyboard not found (plug it in with the cable)."
    );
    assert_eq!(echo.starts(), 1);
}

// ---------- with the engine ----------

struct Started;

#[async_trait::async_trait]
impl Backend for Started {
    async fn ensure_running(&self) -> Result<(), String> {
        Ok(())
    }
}

fn openrgb_device(name: &str, serial: &str) -> FakeController {
    FakeController {
        name: name.into(),
        serial: serial.into(),
        modes: vec![FakeMode {
            name: "Direct".into(),
            ..FakeMode::default()
        }],
        leds: 4,
        ..FakeController::default()
    }
}

async fn connected(bench: &Bench, controllers: Vec<FakeController>) -> (Fake, Engine) {
    let script = Script {
        controllers,
        obey: true,
        ..Script::default()
    };
    let fake = Fake::start(script).await;
    let engine = Engine::new(
        bench.shared.clone(),
        Arc::new(Started),
        bench.special.clone(),
        fake.addr.clone(),
    );
    let reply = engine.connect().await;
    assert_eq!(reply["ok"], true, "{reply}");
    (fake, engine)
}

#[tokio::test]
async fn missing_python_reports_a_reason_and_lighting_continues() {
    const WHY: &str = "Python is not installed";
    let ((kraken, ring_tries), (keyboard, keyboard_tries)) = (unavailable(WHY), unavailable(WHY));
    let mut bench = Bench::new("live", &kraken, &keyboard);
    bench.special.set_present(None, None);
    let (mut fake, engine) = connected(&bench, vec![openrgb_device("Strip", "s")]).await;
    let tried = |t: &Mutex<Vec<Instant>>| !t.lock().unwrap().is_empty();
    until("tried", || tried(&ring_tries) && tried(&keyboard_tries)).await;
    let kraken = bench.special.kraken();
    let e = kraken.request(json!({"cmd": "status"}), LONG);
    assert_eq!(e.await.unwrap_err(), WHY);
    let e = bench.special.ask_keyboard(json!({"cmd": "kb_scan"}), LONG);
    assert_eq!(e.await.unwrap_err(), WHY);

    fake.seen();
    for _ in 0..10 {
        let frame = timeout(LONG, fake.packet_of(LEDS)).await;
        assert_eq!(frame.expect("the lights stopped").device, 0);
    }
    let snapshot = engine.snapshot();
    assert_eq!(snapshot["connected"], true);
    let names: Vec<&Value> = snapshot["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| &d["id"])
        .collect();
    assert_eq!(names, [&json!(0), &json!("kraken-ring")]);
    while let Ok(e) = bench.events.try_recv() {
        assert_ne!(e.name, "conn-lost");
    }
    let log = bench.app_log();
    assert!(log.contains("kraken ring frame failed: Python is not installed"));
    assert!(log.contains("keyboard driver not started: Python is not installed"));
}

#[tokio::test]
async fn a_crashing_ring_driver_leaves_the_lights_alone() {
    let echo = Echo::new(KRAKEN, &["--no-start", "USB is busy"]);
    let bench = Bench::new("live", &echo.driver, &no_driver());
    let (mut fake, _engine) = connected(&bench, vec![openrgb_device("Strip", "s")]).await;
    until("restarted", || echo.starts() >= 2).await;
    fake.seen();
    for _ in 0..10 {
        timeout(LONG, fake.packet_of(LEDS)).await.unwrap();
    }
}

#[tokio::test]
async fn ring_hidden_when_openrgb_lists_a_kraken() {
    for mode in ["live", "smooth"] {
        let echo = Echo::new(KRAKEN, &[]);
        let bench = Bench::new(mode, &echo.driver, &no_driver());
        let ring = bench.device("kraken-ring").unwrap();
        let (_fake, engine) = connected(&bench, vec![openrgb_device("NZXT Kraken", "k")]).await;
        let devices = engine.snapshot()["devices"].clone();
        assert_eq!(devices.as_array().unwrap().len(), 1, "{devices}");
        assert_eq!(devices[0]["id"], 0);
        // Not even a call from before the list changed gets through.
        bench.special.changed(&ring, &solid("#ff0000"), true);
        bench.stream_as(ring, solid("#ff0000"));
        sleep(ms(700)).await;
        assert_eq!(echo.starts(), 0);
    }
}
