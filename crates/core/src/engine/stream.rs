//! The frame loop. Never waits: not for OpenRGB, not for files.

use super::{lock, Engine};
use crate::device::DeviceId;
use crate::effects::{Effects, Rgb};
use crate::openrgb::ClientError;
use crate::render::{is_dram, min_gap, render_device};
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::time::{sleep_until, Instant};

/// Failed writes in a row that are ridden out before the connection counts as
/// lost.
const MAX_FAILED: u32 = 10;
/// Writes spaced this far apart are to a slow device.
const SLOW: Duration = Duration::from_millis(125);

/// The last frame a device was sent.
#[derive(Default)]
pub(super) struct Sent {
    /// None if it has to be sent again.
    frame: Option<Vec<Rgb>>,
    at: Option<Instant>,
}

impl Engine {
    pub(super) async fn frame_loop(self, mut fx: Effects) {
        let mut failed = 0;
        loop {
            // Counted from when this tick really ran. One that woke up late
            // must not be followed by an early one: some controllers garble a
            // frame that comes too soon after the last.
            let now = Instant::now();
            self.tick(&mut fx, now, &mut failed);
            sleep_until(now + self.0.timings.tick).await;
        }
    }

    fn tick(&self, fx: &mut Effects, now: Instant, failed: &mut u32) {
        let (link, devices, states) = {
            let core = lock(&self.0.core);
            let Some(link) = core.link.clone() else {
                *failed = 0;
                return;
            };
            (link, core.looks.devices.clone(), core.looks.states.clone())
        };
        let t = now.duration_since(self.0.started).as_secs_f64();
        for d in devices.iter() {
            let Some(st) = states.get(&d.id.to_string()) else {
                continue;
            };
            let DeviceId::Num(id) = d.id else {
                self.0.extras.stream(d, st, t);
                continue;
            };
            if !st.enabled {
                continue;
            }
            let gap = min_gap(d, st, self.0.dram_gap.load(Ordering::Relaxed));
            // Held until the frame is noted, so that asking for it again can't
            // be overwritten.
            let mut sent = lock(&self.0.sent);
            let last = sent.entry(d.key()).or_default();
            let age = last.at.map(|at| now.duration_since(at));
            if age.is_some_and(|age| age < gap) {
                continue;
            }
            let frame = render_device(fx, d, st, t);
            if last.frame.as_ref() == Some(&frame)
                && age.is_some_and(|age| age < self.0.timings.resend)
            {
                continue;
            }
            // OpenRGB serves each connection on a thread of its own, and a slow
            // write (RAM) holds up everything behind it on the same one. The
            // second connection keeps fans, GPU and board at full rate.
            let slow = link.slow.as_ref().filter(|_| is_dram(d) || gap >= SLOW);
            match slow.unwrap_or(&link.fast).update_leds(id, &frame) {
                Ok(()) => {
                    last.frame = Some(frame);
                    last.at = Some(now);
                    *failed = 0;
                }
                Err(ClientError::TooManyLeds(_)) => {}
                Err(e) if slow.is_some() => {
                    self.drop_slow_lane(link.id, &e.to_string());
                }
                Err(e) => {
                    *failed += 1;
                    if *failed >= MAX_FAILED {
                        *failed = 0;
                        drop(sent);
                        self.lost(link.id, &e.to_string());
                        return;
                    }
                }
            }
        }
    }

    /// Has the device's current frame sent again.
    pub(super) fn resend(&self, key: &str) {
        if let Some(sent) = lock(&self.0.sent).get_mut(key) {
            sent.frame = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Backend, Extras};
    use super::*;
    use crate::device::{Device, DeviceState};
    use crate::engine::connection::Link;
    use crate::openrgb::{Client, Controller, Timeouts};
    use crate::settings::Shared;
    use crate::store::test_dir::TestDir;
    use serde_json::{json, Map};
    use std::sync::Arc;
    use tokio::net::TcpListener;
    use tokio::time::{advance, pause, sleep};

    struct Nothing;

    #[async_trait::async_trait]
    impl Backend for Nothing {
        async fn ensure_running(&self) -> Result<(), String> {
            Ok(())
        }
    }

    impl Extras for Nothing {
        fn devices(&self, _: bool) -> Vec<Device> {
            Vec::new()
        }
        fn stream(&self, _: &Device, _: &DeviceState, _: f64) {}
        fn changed(&self, _: &Device, _: &DeviceState, _: bool) {}
    }

    /// An engine with one device in one still color, on a connection that takes
    /// everything. Ticks are up to the test.
    struct Bench {
        engine: Engine,
        client: Client,
        fx: Effects,
        failed: u32,
        start: Instant,
        dir: TestDir,
        server: TcpListener,
    }

    impl Bench {
        async fn new(name: &str) -> Bench {
            let dir = TestDir::new();
            let nothing = Arc::new(Nothing);
            let shared = Shared::new(dir.0.dir.clone());
            let engine = Engine::new(shared, nothing.clone(), nothing, String::new());
            let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = server.local_addr().unwrap().to_string();
            let limits = Timeouts {
                connect: Duration::from_millis(50),
                reply: Duration::from_millis(50),
            };
            let (client, _) = Client::connect_with(&addr, "test", limits).await.unwrap();
            let controller = Controller {
                kind: 0,
                name: name.into(),
                serial: "s".into(),
                location: String::new(),
                active_mode: 0,
                modes: vec![],
                zones: vec![],
                led_count: 1,
            };
            {
                let core = &mut *lock(&engine.0.core);
                core.link = Some(Link {
                    id: 1,
                    fast: client.clone(),
                    slow: None,
                });
                let device = Device::from_controller(0, &controller, &Map::new());
                core.looks.devices = Arc::new(vec![device]);
                let look = json!({"enabled": true, "effectId": "static"});
                let look = serde_json::from_value(look).unwrap();
                core.looks.states.insert("0".into(), look);
            }
            Bench {
                engine,
                client,
                fx: Effects::new(),
                failed: 0,
                start: Instant::now(),
                dir,
                server,
            }
        }

        fn tick(&mut self, ms: u64) {
            let now = self.start + Duration::from_millis(ms);
            self.engine.tick(&mut self.fx, now, &mut self.failed);
        }

        /// The ticks, counted from 0, at which a frame went out.
        fn sent_at(&mut self, ticks: u64) -> Vec<u64> {
            let mut out = Vec::new();
            for tick in 0..ticks {
                self.tick(tick * 33);
                let at = self.start + Duration::from_millis(tick * 33);
                if lock(&self.engine.0.sent)["s"].at == Some(at) {
                    out.push(tick);
                }
            }
            out
        }

        /// The log is written in the background.
        async fn logged(&self, text: &str) {
            let log = self.dir.0.dir.join("app.log");
            while !std::fs::read_to_string(&log).is_ok_and(|log| log.contains(text)) {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }

        fn connected(&self) -> bool {
            lock(&self.engine.0.core).link.is_some()
        }
    }

    #[tokio::test]
    async fn a_still_frame_goes_out_every_2_seconds() {
        let mut b = Bench::new("Fan").await;
        // 61 ticks of 33 ms are the first to add up to 2 s.
        assert_eq!(b.sent_at(130), [0, 61, 122]);
    }

    #[tokio::test]
    async fn a_moving_frame_waits_for_the_devices_gap() {
        for (name, every) in [("Fan", 1), ("NZXT Hub", 2), ("NZXT Kraken", 4)] {
            let mut b = Bench::new(name).await;
            lock(&b.engine.0.core).looks.states[0].effect_id = "spectrumCycle".into();
            let want: Vec<u64> = (0..12).step_by(every).collect();
            assert_eq!(b.sent_at(12), want, "{name}");
        }
    }

    /// Windows wakes a waiting program up to 16 ms late. The frame after a late
    /// one must not make up for it: some controllers garble what comes too soon.
    #[tokio::test]
    async fn a_frame_after_a_late_one_is_not_early() {
        let b = Bench::new("Board").await;
        lock(&b.engine.0.core).looks.states[0].effect_id = "spectrumCycle".into();
        pause();
        let frames = tokio::spawn(b.engine.clone().frame_loop(Effects::new()));
        let last = || lock(&b.engine.0.sent)["s"].at;
        let ms = Duration::from_millis;
        sleep(ms(2)).await;
        let first = last();
        advance(ms(60)).await; // it was due after 33
        sleep(ms(2)).await;
        let late = last();
        assert_ne!(late, first);
        sleep(ms(29)).await;
        assert_eq!(last(), late);
        sleep(ms(5)).await;
        assert_ne!(last(), late);
        frames.abort();
    }

    #[tokio::test]
    async fn ten_failed_writes_in_a_row_drop_the_connection() {
        let mut b = Bench::new("Fan").await;
        let mut events = b.engine.0.shared.events.subscribe();
        b.client.close();
        for tick in 0..9 {
            b.tick(tick * 33);
        }
        assert!(b.connected());
        assert!(events.try_recv().is_err());
        b.tick(9 * 33);
        assert!(!b.connected());
        let e = events.try_recv().unwrap();
        assert_eq!(
            (e.name, e.payload),
            ("conn-lost", json!("not connected to OpenRGB"))
        );
        b.logged("OpenRGB connection lost").await;
    }

    #[tokio::test]
    async fn without_the_second_connection_ram_uses_the_first() {
        let mut b = Bench::new("DRAM").await;
        let dead = b.client.clone();
        let addr = b.server.local_addr().unwrap().to_string();
        let limits = Timeouts {
            connect: Duration::from_millis(50),
            reply: Duration::from_millis(50),
        };
        let (fast, _) = Client::connect_with(&addr, "test", limits).await.unwrap();
        dead.close();
        {
            let mut core = lock(&b.engine.0.core);
            let link = core.link.as_mut().unwrap();
            link.fast = fast;
            link.slow = Some(dead);
        }
        assert_eq!(b.sent_at(3), [1]);
        assert!(b.connected());
        b.logged("second OpenRGB connection lost").await;
    }

    #[tokio::test]
    async fn no_connection_is_put_to_use_after_shutdown() {
        let b = Bench::new("Fan").await;
        let client = b.client.clone();
        assert!(b.engine.link(client.clone(), None).is_ok());
        b.engine.shutdown().await;
        assert!(b.engine.link(client, None).is_err());
        assert!(!b.connected());
    }
}
