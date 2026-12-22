mod common;

use common::fake_openrgb::*;
use rgb_core::effects::Rgb;
use rgb_core::openrgb::{
    is_up, is_up_within, parse_controller, Client, ClientError, ClientEvent, Timeouts,
};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;

const QUICK: Timeouts = Timeouts {
    connect: Duration::from_millis(100),
    reply: Duration::from_millis(100),
};

const RED: Rgb = Rgb { r: 255, g: 0, b: 0 };
const GREEN: Rgb = Rgb { r: 0, g: 255, b: 0 };

/// Every flag bit that keeps a value: speed, direction, brightness, color.
const ALL_FLAGS: u32 = 0b111_1111;

fn mode(name: &str, flags: u32) -> FakeMode {
    FakeMode {
        name: name.into(),
        value: -1,
        flags,
        speed_min: 1,
        speed_max: 2,
        brightness_min: 3,
        brightness_max: 4,
        color_min: 5,
        color_max: 6,
        speed: 7,
        brightness: 8,
        direction: 9,
        color_mode: 10,
        colors: vec![(1, 2, 3)],
    }
}

fn keyboard() -> FakeController {
    FakeController {
        kind: 5,
        name: "Keyboard".into(),
        serial: "SN1".into(),
        location: "HID: 1".into(),
        active_mode: 1,
        modes: vec![mode("Direct", ALL_FLAGS), mode("Static", ALL_FLAGS)],
        zones: vec![
            FakeZone {
                name: "Keys".into(),
                leds_min: 6,
                leds_max: 6,
                leds_count: 6,
                matrix: Some((2, 3)),
                segments: vec!["Left".into(), "Right".into()],
            },
            FakeZone {
                name: "Strip".into(),
                leds_min: 0,
                leds_max: 120,
                leds_count: 2,
                ..FakeZone::default()
            },
        ],
        leds: 8,
    }
}

fn with_keyboard() -> Script {
    Script {
        controllers: vec![keyboard()],
        ..Script::default()
    }
}

async fn connect(fake: &Fake) -> (Client, UnboundedReceiver<ClientEvent>) {
    Client::connect_with(&fake.addr, "RGB Studio", QUICK)
        .await
        .unwrap()
}

async fn event(events: &mut UnboundedReceiver<ClientEvent>) -> Option<ClientEvent> {
    tokio::time::timeout(Duration::from_secs(1), events.recv())
        .await
        .expect("no event")
}

fn hex(s: &str) -> Vec<u8> {
    let s: String = s.split_whitespace().collect();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

#[tokio::test]
async fn says_hello_then_its_name() {
    let mut fake = Fake::start(Script::default()).await;
    let _client = connect(&fake).await;
    let hello = fake.packet().await;
    assert_eq!((hello.command, hello.body), (VERSION, vec![4, 0, 0, 0]));
    let name = fake.packet().await;
    assert_eq!((name.command, name.body), (NAME, b"RGB Studio\0".to_vec()));
}

#[tokio::test]
async fn reads_a_controller_with_matrix_and_segments() {
    let fake = Fake::start(with_keyboard()).await;
    let (client, _events) = connect(&fake).await;
    assert_eq!(client.controller_count().await.unwrap(), 1);
    let c = client.controller(0).await.unwrap();
    assert_eq!(
        (c.kind, c.name.as_str(), c.serial.as_str()),
        (5, "Keyboard", "SN1")
    );
    assert_eq!(
        (c.location.as_str(), c.active_mode, c.led_count),
        ("HID: 1", 1, 8)
    );
    assert_eq!(c.modes.len(), 2);
    let m = &c.modes[1];
    assert_eq!(
        (m.name.as_str(), m.value, m.flags),
        ("Static", -1, ALL_FLAGS)
    );
    assert_eq!((m.speed_min, m.speed_max, m.speed), (1, 2, 7));
    assert_eq!(
        (m.brightness_min, m.brightness_max, m.brightness),
        (3, 4, 8)
    );
    assert_eq!((m.color_min, m.color_max, m.color_mode), (5, 6, 10));
    assert_eq!(
        (m.direction, &m.colors[..]),
        (9, &[Rgb { r: 1, g: 2, b: 3 }][..])
    );
    let zones: Vec<_> = c
        .zones
        .iter()
        .map(|z| (z.name.as_str(), z.leds_min, z.leds_max, z.leds_count))
        .collect();
    assert_eq!(zones, [("Keys", 6, 6, 6), ("Strip", 0, 120, 2)]);
}

#[test]
fn reads_older_protocol_layouts() {
    for protocol in 0..=4 {
        let c = parse_controller(&keyboard().body(protocol), protocol).unwrap();
        assert_eq!((c.zones.len(), c.led_count), (2, 8), "protocol {protocol}");
        let brightness = if protocol >= 3 { 8 } else { 0 };
        assert_eq!(c.modes[1].brightness, brightness, "protocol {protocol}");
    }
}

#[test]
fn clears_values_whose_flag_bit_is_not_set() {
    let mut board = keyboard();
    // Colors are still on the wire here and must be stepped over.
    board.modes = vec![mode("Plain", 0), mode("Static", ALL_FLAGS)];
    let c = parse_controller(&board.body(4), 4).unwrap();
    let m = &c.modes[0];
    assert_eq!((m.speed_min, m.speed_max, m.speed), (0, 0, 0));
    assert_eq!(
        (m.brightness_min, m.brightness_max, m.brightness),
        (0, 0, 0)
    );
    assert_eq!((m.color_min, m.color_max, m.direction), (0, 0, 0));
    assert!(m.colors.is_empty());
    assert_eq!(c.modes[1].speed, 7);
    assert_eq!(c.zones.len(), 2);
}

#[test]
fn ignores_unknown_flag_bits() {
    let mut board = keyboard();
    board.modes = vec![mode("Direct", 0xFFFF_FF00 | ALL_FLAGS)];
    let c = parse_controller(&board.body(4), 4).unwrap();
    assert_eq!(c.modes[0].flags, 0xFFFF_FF00 | ALL_FLAGS);
    assert_eq!(c.modes[0].speed, 7);
}

#[test]
fn truncated_controller_is_an_error_not_a_panic() {
    for protocol in [2, 4] {
        let body = keyboard().body(protocol);
        for end in 0..body.len() {
            assert!(
                parse_controller(&body[..end], protocol).is_err(),
                "prefix of {end} bytes"
            );
        }
    }
    // A matrix far bigger than the data must not be believed.
    let mut board = keyboard();
    board.zones[0].matrix = Some((0, 0));
    let mut body = board.body(4);
    let at = body.windows(5).position(|w| w == b"Keys\0").unwrap() + 5 + 16 + 2;
    body[at..at + 8].copy_from_slice(&[0xff; 8]);
    assert!(parse_controller(&body, 4).is_err());
}

#[tokio::test]
async fn update_leds_bytes() {
    let mut fake = Fake::start(Script::default()).await;
    let (client, _events) = connect(&fake).await;
    client.update_leds(3, &[RED, GREEN]).unwrap();
    let p = fake.packet_of(LEDS).await;
    assert_eq!(p.device, 3);
    assert_eq!(p.body, hex("0e000000 0200 ff000000 00ff0000"));
}

#[tokio::test]
async fn resize_bytes() {
    let mut fake = Fake::start(Script::default()).await;
    let (client, _events) = connect(&fake).await;
    client.resize_zone(2, 1, 40).unwrap();
    let p = fake.packet_of(RESIZE).await;
    assert_eq!((p.device, p.body), (2, hex("01000000 28000000")));
    client.set_custom_mode(2).unwrap();
    let p = fake.packet_of(CUSTOM_MODE).await;
    assert_eq!((p.device, p.body), (2, Vec::new()));
}

#[tokio::test]
async fn update_mode_echoes_the_mode_read_from_the_server() {
    let mut fake = Fake::start(with_keyboard()).await;
    let (client, _events) = connect(&fake).await;
    client.update_mode(0, 1).await.unwrap();
    let p = fake.packet_of(MODE).await;
    assert_eq!(p.device, 0);
    assert_eq!(
        p.body,
        hex("47000000 01000000 0700 53746174696300
             ffffffff 7f000000 01000000 02000000 03000000 04000000
             05000000 06000000 07000000 08000000 09000000 0a000000
             0100 01020300")
    );
    assert!(matches!(
        client.update_mode(0, 2).await,
        Err(ClientError::NoSuchMode(2))
    ));
}

#[tokio::test]
async fn update_mode_below_protocol_3_has_no_brightness() {
    let mut script = with_keyboard();
    script.version = Some(2);
    script.controllers[0].modes[0] = mode("Direct", 0);
    let mut fake = Fake::start(script).await;
    let (client, _events) = connect(&fake).await;
    assert_eq!(client.protocol(), 2);
    client.update_mode(0, 0).await.unwrap();
    assert_eq!(
        fake.packet_of(MODE).await.body,
        hex("37000000 00000000 0700 44697265637400
             ffffffff 00000000 00000000 00000000
             00000000 00000000 00000000 00000000 0a000000
             0000")
    );
}

#[tokio::test]
async fn caps_protocol_at_4() {
    for (server, ours) in [(Some(5), 4), (Some(3), 3), (None, 4)] {
        let fake = Fake::start(Script {
            version: server,
            ..Script::default()
        })
        .await;
        let (client, _events) = connect(&fake).await;
        assert_eq!(client.protocol(), ours, "server {server:?}");
    }
}

#[tokio::test]
async fn reply_split_across_packets() {
    let fake = Fake::start(Script {
        split: true,
        ..with_keyboard()
    })
    .await;
    let (client, _events) = Client::connect(&fake.addr, "RGB Studio").await.unwrap();
    assert_eq!(client.controller(0).await.unwrap().name, "Keyboard");
}

#[tokio::test]
async fn silent_server_times_out_and_the_next_request_works() {
    let fake = Fake::start(with_keyboard()).await;
    fake.script.lock().unwrap().ignore.insert(COUNT, 1);
    let (client, _events) = connect(&fake).await;
    assert!(matches!(
        client.controller_count().await,
        Err(ClientError::Timeout)
    ));
    assert_eq!(client.controller_count().await.unwrap(), 1);
    assert_eq!(client.controller_count().await.unwrap(), 1);
}

#[tokio::test]
async fn a_late_reply_is_dropped() {
    let fake = Fake::start(with_keyboard()).await;
    fake.script.lock().unwrap().hold = Some(COUNT);
    let (client, _events) = connect(&fake).await;
    assert!(client.controller_count().await.is_err());
    // The held reply says 1; it must not answer the new question.
    fake.script.lock().unwrap().controllers.push(keyboard());
    assert_eq!(client.controller_count().await.unwrap(), 2);
}

#[tokio::test]
async fn a_late_reply_is_dropped_while_another_request_is_answered() {
    let fake = Fake::start(with_keyboard()).await;
    let (client, _events) = connect(&fake).await;
    fake.script.lock().unwrap().delay = [
        (DATA, Duration::from_millis(30)),
        (COUNT, Duration::from_millis(120)),
    ]
    .into();
    // The data reply arrives while the count is waiting, the count after it.
    let other = tokio::spawn({
        let client = client.clone();
        async move { client.controller(0).await }
    });
    tokio::time::sleep(Duration::from_millis(5)).await;
    assert!(client.controller_count().await.is_err());
    assert!(other.await.unwrap().is_ok());
    {
        let mut script = fake.script.lock().unwrap();
        script.delay.clear();
        script.controllers.push(keyboard());
    }
    assert_eq!(client.controller_count().await.unwrap(), 2);
}

#[tokio::test]
async fn a_server_slower_than_the_limit_never_passes_off_an_old_reply() {
    // Version requests as slow as the rest, or answered at once.
    for (ms, slow_calls, slow_version) in [(130, 3, true), (130, 4, false), (160, 5, true)] {
        let fake = Fake::start(Script {
            numbered_counts: Some(0),
            ..Script::default()
        })
        .await;
        let (client, _events) = connect(&fake).await;
        let slow = Duration::from_millis(ms);
        let mut delay = vec![(COUNT, slow)];
        if slow_version {
            delay.push((VERSION, slow));
        }
        fake.script.lock().unwrap().delay = delay.into_iter().collect();
        let mut answers = 0;
        for call in 1..=slow_calls + 8 {
            // It speeds up again, with a backlog still to send.
            if call == slow_calls + 1 {
                fake.script.lock().unwrap().delay.clear();
            }
            if let Ok(answered) = client.controller_count().await {
                assert_eq!(answered, call, "{ms} ms, {slow_calls} slow calls");
                answers += 1;
            }
        }
        assert!(answers >= 3, "{ms} ms: only {answers} answers");
    }
}

#[tokio::test]
async fn gets_back_in_step_after_a_stretch_of_silence() {
    // How many count requests and marker requests the server drops.
    for (counts, markers) in [(2, 1), (3, 2), (6, 4)] {
        let fake = Fake::start(with_keyboard()).await;
        let (client, _events) = connect(&fake).await;
        fake.script.lock().unwrap().ignore = [(COUNT, counts), (VERSION, markers)].into();
        for _ in 0..counts {
            assert!(client.controller_count().await.is_err());
        }
        // The first call once it answers again may still be lost.
        let _ = client.controller_count().await;
        for call in 0..3 {
            let count = client.controller_count().await;
            assert!(
                matches!(count, Ok(1)),
                "{counts} lost, call {call}: {count:?}"
            );
        }
    }
}

#[tokio::test]
async fn silent_server_without_a_version_still_recovers() {
    let fake = Fake::start(Script {
        version: None,
        ..with_keyboard()
    })
    .await;
    fake.script.lock().unwrap().ignore.insert(DATA, 1);
    let (client, _events) = connect(&fake).await;
    assert!(client.controller(0).await.is_err());
    // With no version reply to mark the place, the old request is forgotten.
    assert_eq!(client.controller(0).await.unwrap().name, "Keyboard");
}

#[tokio::test]
async fn device_list_updated_event() {
    let mut fake = Fake::start(Script::default()).await;
    let (_client, mut events) = connect(&fake).await;
    fake.packet_of(NAME).await;
    fake.send(packet(0, LIST_UPDATED, &[]));
    assert!(matches!(
        event(&mut events).await,
        Some(ClientEvent::DeviceListUpdated)
    ));
}

async fn assert_lost(client: &Client, events: &mut UnboundedReceiver<ClientEvent>) {
    assert!(matches!(
        event(events).await,
        Some(ClientEvent::Disconnected(_))
    ));
    assert!(event(events).await.is_none(), "only one event");
    assert!(matches!(
        client.update_leds(0, &[RED]),
        Err(ClientError::Closed)
    ));
    assert!(matches!(
        client.controller_count().await,
        Err(ClientError::Closed)
    ));
}

#[tokio::test]
async fn disconnect_event() {
    let mut fake = Fake::start(Script::default()).await;
    let (client, mut events) = connect(&fake).await;
    fake.packet_of(NAME).await;
    fake.disconnect();
    assert_lost(&client, &mut events).await;
}

#[tokio::test]
async fn bad_header_or_huge_length_closes_the_connection() {
    let mut huge = packet(0, COUNT, &[]);
    huge[12..16].copy_from_slice(&(16 * 1024 * 1024 + 1u32).to_le_bytes());
    for bytes in [b"NOPE000000000000".to_vec(), huge] {
        let mut fake = Fake::start(Script::default()).await;
        let (client, mut events) = connect(&fake).await;
        fake.packet_of(NAME).await;
        fake.send(bytes);
        assert_lost(&client, &mut events).await;
    }
}

#[tokio::test]
async fn a_lost_connection_fails_a_waiting_request() {
    let mut fake = Fake::start(Script::default()).await;
    fake.script.lock().unwrap().ignore.insert(COUNT, 1);
    let (client, _events) = Client::connect(&fake.addr, "RGB Studio").await.unwrap();
    let waiting = tokio::spawn({
        let client = client.clone();
        async move { client.controller_count().await }
    });
    fake.packet_of(COUNT).await;
    fake.disconnect();
    assert!(matches!(waiting.await.unwrap(), Err(ClientError::Closed)));
}

#[tokio::test]
async fn close_sends_what_is_queued_and_raises_no_event() {
    let mut fake = Fake::start(Script::default()).await;
    let (client, mut events) = connect(&fake).await;
    client.update_leds(0, &[RED]).unwrap();
    client.close();
    fake.packet_of(LEDS).await;
    assert!(event(&mut events).await.is_none());
    assert!(matches!(
        client.set_custom_mode(0),
        Err(ClientError::Closed)
    ));
}

#[tokio::test]
async fn dropping_the_last_clone_closes() {
    let fake = Fake::start(Script::default()).await;
    let (client, mut events) = connect(&fake).await;
    let other = client.clone();
    drop(client);
    other.set_custom_mode(0).unwrap();
    drop(other);
    assert!(event(&mut events).await.is_none());
}

#[tokio::test]
async fn drops_led_frames_but_nothing_else_when_the_queue_is_full() {
    let mut fake = Fake::start(Script::default()).await;
    let (client, _events) = connect(&fake).await;
    fake.packet_of(NAME).await;
    // Nothing is awaited here, so the writer task can't take any of these yet.
    for _ in 0..300 {
        client.update_leds(0, &[RED]).unwrap();
    }
    client.resize_zone(0, 0, 1).unwrap();
    let mut frames = 0;
    while fake.packet().await.command == LEDS {
        frames += 1;
    }
    assert_eq!(frames, 256);
    // Once the queue has drained, frames go through again.
    client.update_leds(0, &[GREEN]).unwrap();
    fake.packet_of(LEDS).await;
}

#[tokio::test]
async fn is_up_says_hello_with_version_5() {
    let mut fake = Fake::start(Script::default()).await;
    assert!(is_up(&fake.addr).await);
    let p = fake.packet().await;
    assert_eq!((p.command, p.body), (VERSION, vec![5, 0, 0, 0]));
}

#[tokio::test]
async fn is_up_counts_a_silent_server_but_not_a_missing_one() {
    let fake = Fake::start(Script {
        version: None,
        ..Script::default()
    })
    .await;
    assert!(is_up_within(&fake.addr, Duration::from_millis(100)).await);
    // A port nobody is listening on.
    let addr = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .to_string();
    assert!(!is_up(&addr).await);
    assert!(Client::connect(&addr, "RGB Studio").await.is_err());
}
