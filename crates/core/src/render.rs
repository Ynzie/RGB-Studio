//! What one device shows at a moment, and how often it can take a new frame.

use crate::device::{Device, DeviceState, Zone};
use crate::effects::{Effects, Params, Rgb};
use crate::rgbw;
use std::time::Duration;

const BLACK: Rgb = Rgb { r: 0, g: 0, b: 0 };

/// Each zone (fan, strip, header, ring) gets the whole effect sized to its own
/// LED count, so every fan and strip shows the complete pattern instead of a
/// slice of one long device-wide strip. RGBW strips are drawn for their
/// physical LEDs and packed into the header's 3-byte slots.
pub fn render_device(fx: &mut Effects, d: &Device, st: &DeviceState, t: f64) -> Vec<Rgb> {
    let key = d.key();
    let params = Params::from_json(&st.params);
    let mut draw = |count, key: &str, ring| fx.render(&st.effect_id, t, count, &params, key, ring);

    let fits = |z: &&Zone| z.leds_count > 0 && z.start + z.leds_count <= d.led_count;
    let zones: Vec<_> = d.zones.iter().filter(fits).collect();
    let covered: usize = zones.iter().map(|z| z.leds_count).sum();
    let mut colors = if covered == d.led_count {
        Vec::new()
    } else {
        draw(d.led_count, &key, false) // for the LEDs outside the zones
    };
    colors.resize(d.led_count, BLACK);

    for z in zones {
        let zone_key = format!("{key}|{}", z.name);
        let name = z.name.to_ascii_lowercase();
        let ring = name.contains("fan") || name.contains("ring");
        let mut part = match &z.fmt {
            Some(f) if f.physical > 0 => {
                let strip = draw(f.physical, &zone_key, ring);
                rgbw::pack(&strip, z.leds_count, &f.format)
            }
            _ => draw(z.leds_count, &zone_key, ring),
        };
        part.resize(z.leds_count, BLACK);
        colors[z.start..z.start + z.leds_count].copy_from_slice(&part);
    }
    colors
}

/// RAM modules, which are written over the slow SMBus.
pub(crate) fn is_dram(d: &Device) -> bool {
    const NAMES: [&str; 9] = [
        "trident",
        "gskill",
        "g.skill",
        "dram",
        "vengeance",
        "dominator",
        "ripjaws",
        "fury",
        "ballistix",
    ];
    let name = d.name.to_ascii_lowercase();
    let ddr = |s: &str| s.starts_with(|c: char| c.is_ascii_digit());
    NAMES.iter().any(|n| name.contains(n)) || name.split("ddr").skip(1).any(ddr)
}

/// The shortest time between two frames for a device. NZXT firmware needs room
/// between writes or it silently drops them, and the Kraken's ring most of all.
/// RAM has a setting. The device's own refresh rate wins over all of these.
pub fn min_gap(d: &Device, st: &DeviceState, dram_gap: u64) -> Duration {
    let name = d.name.to_ascii_lowercase();
    let auto = if is_dram(d) {
        dram_gap
    } else if name.contains("kraken") {
        100
    } else if name.contains("nzxt") || name.contains("hue") {
        50
    } else {
        33
    };
    Duration::from_millis(st.fps_gap.filter(|gap| *gap > 0).unwrap_or(auto))
}
