// Throwaway: two ways to pace the frame loop, on this PC's own timers.
use std::time::{Duration, Instant as Real};
use tokio::time::{interval, MissedTickBehavior};
#[tokio::main]
async fn main() {
    for (name, how) in [("skip", MissedTickBehavior::Skip), ("delay", MissedTickBehavior::Delay)] {
        let mut ticks = interval(Duration::from_millis(33));
        ticks.set_missed_tick_behavior(how);
        ticks.tick().await;
        let mut last = Real::now();
        let mut gaps = Vec::new();
        let start = last;
        while start.elapsed() < Duration::from_secs(10) {
            ticks.tick().await;
            let now = Real::now();
            gaps.push((now - last).as_secs_f64() * 1000.0);
            last = now;
        }
        gaps.sort_by(f64::total_cmp);
        let at = |p: f64| gaps[((gaps.len() - 1) as f64 * p) as usize];
        println!("{name}: {:.1} per second, gaps min {:.1} p5 {:.1} p50 {:.1} p95 {:.1} max {:.1}",
            gaps.len() as f64 / 10.0, at(0.0), at(0.05), at(0.5), at(0.95), at(1.0));
    }
    if let Some(addr) = std::env::args().nth(1) {
        let (c, _) = rgb_core::openrgb::Client::connect(&addr, "x").await.unwrap();
        let b = c.controller(0).await.unwrap();
        println!("{} direct={} leds={} zone={:?}", b.name, b.modes[b.active_mode as usize].name, b.led_count, b.zones);
        c.update_leds(0, &[]).unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
