//! RGBW strips on RGB (3-byte) headers.
//!
//! Some strips (e.g. the light bar on some GPUs synced to a motherboard ARGB
//! header) are RGBW: every LED consumes FOUR bytes (incl. a white chip), but the
//! header sends THREE per LED slot. Sent as normal RGB the bytes drift across
//! LED boundaries -> a whitish, jumbled mess. Fix: render the effect for the
//! PHYSICAL LED count, convert to RGBW, and re-pack the 4-byte stream into
//! 3-byte header slots (needs ceil(4*N/3) slots: 29 LEDs -> 39 slots).
//!
//!   mode `rgbw`     header sends G,R,B (WS2812 order), LEDs read G,R,B,W (SK6812 RGBW)
//!   mode `rgbw-rg`  same, but LEDs read R,G,B,W   (fixes a red/green swap)
//!   mode `rgbw-alt` header sends R,G,B instead     (fixes a still-jumbled strip)

use crate::effects::{Rgb, MAX_LEDS};

/// Header slots needed to drive `physical` RGBW LEDs.
pub fn slots(physical: usize) -> usize {
    physical.saturating_mul(4).div_ceil(3)
}

/// Re-packs the colors of the physical LEDs into `slots` header colors.
pub fn pack(phys: &[Rgb], slots: usize, mode: &str) -> Vec<Rgb> {
    let mut stream = Vec::with_capacity(phys.len() * 4);
    for &Rgb { r, g, b } in phys {
        let w = r.min(g).min(b); // move the shared part onto the white chip
        let (r, g, b) = (r - w, g - w, b - w);
        if mode == "rgbw-rg" {
            stream.extend([r, g, b, w]);
        } else {
            stream.extend([g, r, b, w]);
        }
    }
    let byte = |i: usize| stream.get(i).copied().unwrap_or(0);
    (0..slots.min(self::slots(MAX_LEDS)))
        .map(|j| {
            let (x, y, z) = (byte(3 * j), byte(3 * j + 1), byte(3 * j + 2));
            if mode == "rgbw-alt" {
                Rgb { r: x, g: y, b: z }
            } else {
                Rgb { r: y, g: x, b: z }
            }
        })
        .collect()
}
