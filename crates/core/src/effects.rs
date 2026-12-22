//! Effect engine: each effect maps (time, LED count, params) -> one color per LED.
//!
//! Every effect runs off the SAME clock (t, seconds) on every device, so all
//! devices stay in step. Patterns are sized to each strip/fan/ring: the Scale
//! slider sets how many WHOLE times the pattern repeats along it, so every
//! device shows the complete effect (a 24-LED ring shows the full palette, not
//! a 20% slice of a 110-LED wave) and rings wrap around without a seam.
//!
//! This draws the same frames as `src/effects.js`, which the page still uses
//! for its previews.

use std::collections::HashMap;
use std::f64::consts::PI;
use std::hash::{BuildHasher, RandomState};

use serde::Serialize;
use serde_json::Value;

/// No real device comes close; it stops a nonsense count from exhausting memory.
pub(crate) const MAX_LEDS: usize = u16::MAX as usize;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    /// Reads a color the way JavaScript's `parseInt(s, 16) || 0` does, so a
    /// hand-edited or half-typed value gives the same color as before.
    pub fn from_hex(s: &str) -> Rgb {
        let s = s.replacen('#', "", 1);
        // JavaScript's idea of white space differs from Rust's in these two.
        let s =
            s.trim_start_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'));
        let (negative, s) = match s.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, s.strip_prefix('+').unwrap_or(s)),
        };
        let s = s
            .strip_prefix("0x")
            .or_else(|| s.strip_prefix("0X"))
            .unwrap_or(s);
        let exact = s
            .chars()
            .map_while(|c| c.to_digit(16))
            .try_fold(0u128, |n, d| Some(n.checked_mul(16)? + u128::from(d)));
        // JavaScript holds the number as a double and shifts its low 32 bits.
        // Anything too long for u128 has only zeros down there.
        let n = exact.map_or(0.0, |n| n as f64);
        let n = if negative { -n } else { n };
        let n = (n % 4_294_967_296.0) as i64;
        Rgb {
            r: (n >> 16) as u8,
            g: (n >> 8) as u8,
            b: n as u8,
        }
    }

    /// "rrggbb"
    pub fn hex(self) -> String {
        format!("{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

const BLACK: Rgb = Rgb { r: 0, g: 0, b: 0 };
const DEFAULT_COLOR: &str = "#ff0000";

/// Speed, brightness and scale are slider positions, 0-100.
#[derive(Clone, Debug)]
pub struct Params {
    pub speed: f64,
    pub brightness: f64,
    pub scale: f64,
    pub colors: Vec<String>,
}

impl Params {
    /// Never fails: anything missing or of the wrong type gets its default.
    pub fn from_json(v: &Value) -> Params {
        let number =
            |key: &str, default: f64| v.get(key).and_then(Value::as_f64).unwrap_or(default);
        let mut colors: Vec<String> = v
            .get("colors")
            .and_then(Value::as_array)
            .map(|list| list.iter().map(color_text).collect())
            .unwrap_or_default();
        if colors.is_empty() {
            colors.push(DEFAULT_COLOR.into());
        }
        Params {
            speed: number("speed", 50.0),
            brightness: number("brightness", 100.0),
            scale: number("scale", 50.0),
            colors,
        }
    }
}

/// A color list entry as the text the JavaScript would parse. Values it treats
/// as "no color" become "", which lets an effect fall back to its own color.
pub(crate) fn color_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) if n.as_f64() != Some(0.0) => n.to_string(),
        Value::Null | Value::Bool(false) | Value::Number(_) => String::new(),
        // Not a color either way; it shows as black.
        _ => "?".into(),
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize)]
pub struct EffectInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
    /// Never changes over time.
    pub still: bool,
    /// Ignores the chosen colors.
    #[serde(rename = "noColors")]
    pub no_colors: bool,
}

const fn info(
    id: &'static str,
    name: &'static str,
    desc: &'static str,
    still: bool,
    no_colors: bool,
) -> EffectInfo {
    EffectInfo {
        id,
        name,
        desc,
        still,
        no_colors,
    }
}

// Animated effects first, then the still ones.
const EFFECTS: [EffectInfo; 18] = [
    info("rainbowWave", "Rainbow Wave", "Rainbow rolling across every device (always rainbow - ignores your colors)", false, true),
    info("spectrumCycle", "Rainbow Cycle", "Everything fades through the whole rainbow together (ignores your colors - use Color Cycle for yours)", false, true),
    info("colorCycle", "Color Cycle", "Everything fades through your colors together", false, false),
    info("breathing", "Breathing", "Slow fade in and out (cycles your colors)", false, false),
    info("heartbeat", "Heartbeat", "Double pulse, like a heartbeat", false, false),
    info("colorShiftWave", "Color Shift Wave", "Your colors flowing across every device", false, false),
    info("aurora", "Aurora", "Soft drifting bands of your colors", false, false),
    info("wave", "Pulse Wave", "Waves of light rolling along", false, false),
    info("comet", "Comet", "A bright head with a fading tail", false, false),
    info("scanner", "Scanner", "A bar sweeping back and forth", false, false),
    info("chase", "Chase", "Marching dashes in your colors", false, false),
    info("sparkle", "Sparkle", "Random white (or first color) flashes", false, false),
    info("twinkle", "Twinkle", "Stars softly fading in and out in your colors", false, false),
    info("fire", "Fire", "Flickering flames (always fire colors)", false, true),
    info("candle", "Candle", "Gentle flicker in your first color", false, false),
    info("static", "Static", "One solid color", true, false),
    info("gradient", "Gradient", "Your colors spread out, standing still", true, false),
    info("off", "Off", "Lights off", true, true),
];

pub fn list() -> Vec<EffectInfo> {
    EFFECTS.to_vec()
}

type Rng = dyn FnMut() -> f64 + Send;

/// Owns what the effects remember between frames, and their random numbers.
pub struct Effects {
    rng: Box<Rng>,
    // One memory per effect and device key.
    sparkle: HashMap<String, Sparkle>,
    twinkle: HashMap<String, Twinkle>,
    fire: HashMap<String, Fire>,
    candle: HashMap<String, Candle>,
}

impl Default for Effects {
    fn default() -> Self {
        Self::new()
    }
}

impl Effects {
    pub fn new() -> Self {
        // xorshift is plenty for flicker. The seed comes from the hasher's
        // per-process random keys and must not be zero.
        let mut x = RandomState::new().hash_one(0u8) | 1;
        Self::with_rng(Box::new(move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 11) as f64 / (1u64 << 53) as f64
        }))
    }

    /// `rng` returns numbers from 0 up to but not including 1.
    pub fn with_rng(rng: Box<Rng>) -> Self {
        Effects {
            rng,
            sparkle: HashMap::new(),
            twinkle: HashMap::new(),
            fire: HashMap::new(),
            candle: HashMap::new(),
        }
    }

    /// `key`: stable per-device id, used only by stateful effects (Sparkle etc.).
    /// `ring`: the LEDs form a closed circle (fan, pump ring) - effects with a
    /// start and an end (Fire, Gradient) mirror so they wrap without a jump.
    /// An unknown `id` draws as Static.
    pub fn render(
        &mut self,
        id: &str,
        t: f64,
        count: usize,
        p: &Params,
        key: &str,
        ring: bool,
    ) -> Vec<Rgb> {
        let count = count.min(MAX_LEDS);
        if count == 0 {
            return Vec::new();
        }
        // Keep broken input from poisoning the effects' memory or looping forever.
        let t = if t.is_finite() { t } else { 0.0 };
        let slider = |v: f64, default: f64| {
            if v.is_nan() {
                default
            } else {
                v.clamp(0.0, 100.0)
            }
        };
        let speed = slider(p.speed, 50.0);
        let scale = slider(p.scale, 50.0);
        let brightness = slider(p.brightness, 100.0) / 100.0;

        let first = p.colors.first().map_or(DEFAULT_COLOR, String::as_str);
        // Effects that only use one color have their own for an empty entry.
        let one = |fallback: &str| Rgb::from_hex(if first.is_empty() { fallback } else { first });
        let palette = || -> Vec<Rgb> {
            if p.colors.is_empty() {
                vec![Rgb::from_hex(DEFAULT_COLOR)]
            } else {
                p.colors.iter().map(|c| Rgb::from_hex(c)).collect()
            }
        };

        let mut colors = match id {
            "rainbowWave" => rainbow_wave(t, count, speed, scale),
            "spectrumCycle" => vec![hsv_to_rgb(t * (speed / 100.0) * 180.0, 1.0, 1.0); count],
            "colorCycle" => color_cycle(t, count, speed, &palette()),
            "breathing" => breathing(t, count, speed, &palette()),
            "heartbeat" => heartbeat(t, count, speed, one("#ff0033")),
            "colorShiftWave" => color_shift_wave(t, count, speed, scale, &palette()),
            "aurora" => aurora(t, count, speed, scale, &palette()),
            "wave" => wave(t, count, speed, scale, one("#00aaff")),
            "comet" => comet(t, count, speed, scale, one("#00aaff")),
            "scanner" => scanner(t, count, speed, scale, one(DEFAULT_COLOR)),
            "chase" => chase(t, count, speed, scale, &palette()),
            "sparkle" => {
                let s = state_for(&mut self.sparkle, key, count);
                s.draw(t, speed, one("#ffffff"), &mut *self.rng)
            }
            "twinkle" => {
                let s = state_for(&mut self.twinkle, key, count);
                s.draw(t, speed, scale, &palette(), &mut *self.rng)
            }
            "fire" => {
                // On a ring, flames rise up BOTH sides from the joint and meet
                // opposite it, so the fire wraps around with no jump.
                let height = if ring && count >= 6 {
                    count.div_ceil(2)
                } else {
                    count
                };
                let s = state_for(&mut self.fire, key, height);
                s.draw(t, count, speed, scale, &mut *self.rng)
            }
            "candle" => {
                let s = state_for(&mut self.candle, key, count);
                s.draw(t, count, speed, one("#ff7a1a"), &mut *self.rng)
            }
            "gradient" => gradient(count, &palette(), ring),
            "off" => vec![BLACK; count],
            _ => vec![one(DEFAULT_COLOR); count],
        };
        if brightness < 0.999 {
            for c in &mut colors {
                *c = scale_color(*c, brightness);
            }
        }
        colors
    }
}

// ---------- color math ----------

/// JavaScript's Math.round, so halves go the same way as in the previews.
fn round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// A color from channels on the 0-255 scale.
fn rgb(r: f64, g: f64, b: f64) -> Rgb {
    Rgb {
        r: round(r) as u8,
        g: round(g) as u8,
        b: round(b) as u8,
    }
}

fn hsv_to_rgb(h: f64, s: f64, v: f64) -> Rgb {
    let h = ((h % 360.0) + 360.0) % 360.0;
    let c = v * s;
    let x = c * (1.0 - (((h / 60.0) % 2.0) - 1.0).abs());
    let m = v - c;
    let (r, g, b) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    rgb((r + m) * 255.0, (g + m) * 255.0, (b + m) * 255.0)
}

/// Hue in degrees, saturation and value 0..1.
fn rgb_to_hsv(c: Rgb) -> (f64, f64, f64) {
    let (r, g, b) = (
        f64::from(c.r) / 255.0,
        f64::from(c.g) / 255.0,
        f64::from(c.b) / 255.0,
    );
    let max = r.max(g).max(b);
    let d = max - r.min(g).min(b);
    let mut h = 0.0;
    if d != 0.0 {
        h = if max == r {
            60.0 * (((g - b) / d) % 6.0)
        } else if max == g {
            60.0 * ((b - r) / d + 2.0)
        } else {
            60.0 * ((r - g) / d + 4.0)
        };
    }
    (
        (h + 360.0) % 360.0,
        if max != 0.0 { d / max } else { 0.0 },
        max,
    )
}

pub(crate) fn scale_color(c: Rgb, f: f64) -> Rgb {
    let f = f.clamp(0.0, 1.0); // a NaN ends up as 0 when cast
    rgb(f64::from(c.r) * f, f64::from(c.g) * f, f64::from(c.b) * f)
}

fn lerp_color(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let mix = |a: u8, b: u8| f64::from(a) + (f64::from(b) - f64::from(a)) * t;
    rgb(mix(a.r, b.r), mix(a.g, b.g), mix(a.b, b.b))
}

/// Blend through hue space (shortest arc) so transitions stay SATURATED.
/// Raw RGB lerp between e.g. pink and cyan passes through a washed-out pale
/// middle that reads as white on LEDs.
fn lerp_color_hsv(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let (ah, a_s, av) = rgb_to_hsv(a);
    let (bh, b_s, bv) = rgb_to_hsv(b);
    // Colors with no saturation (white/black/greys) have no meaningful hue,
    // so fall back to RGB lerp and palettes that DO contain white still work.
    if a_s < 0.05 || b_s < 0.05 {
        return lerp_color(a, b, t);
    }
    let mut dh = bh - ah;
    if dh > 180.0 {
        dh -= 360.0;
    }
    if dh < -180.0 {
        dh += 360.0;
    }
    hsv_to_rgb(ah + dh * t, a_s + (b_s - a_s) * t, av + (bv - av) * t)
}

/// Position 0..1 around the palette -> smoothly blended color.
fn palette_at(cols: &[Rgb], pos: f64) -> Rgb {
    let pos = ((pos % 1.0) + 1.0) % 1.0;
    let seg = pos * cols.len() as f64;
    let idx = seg.floor() as usize % cols.len();
    let next = (idx + 1) % cols.len();
    lerp_color_hsv(cols[idx], cols[next], seg - seg.floor())
}

/// Scale slider -> how many WHOLE times a pattern repeats along a device.
/// Density feels the same as a fixed wavelength (Scale 100 ~ 10 LEDs per
/// cycle, 50 ~ 110), but rounded to whole cycles - never less than one - so
/// every device shows the complete pattern and rings wrap without a seam.
/// 0 (scale <= 2) = no spatial pattern: the whole device is one color.
fn repeats(scale: f64, count: usize, density: f64) -> f64 {
    if scale <= 2.0 {
        return 0.0;
    }
    let lambda = (210.0 - scale * 2.0).max(10.0) / density; // LEDs per cycle
    round(count as f64 / lambda).max(1.0)
}

fn each_led(count: usize, f: impl FnMut(f64) -> Rgb) -> Vec<Rgb> {
    (0..count).map(|i| i as f64).map(f).collect()
}

// ---------- effects without memory ----------

fn rainbow_wave(t: f64, count: usize, speed: f64, scale: f64) -> Vec<Rgb> {
    let speed = (speed / 100.0) * 360.0; // deg per second
    let n = repeats(scale, count, 1.0);
    each_led(count, |i| {
        hsv_to_rgb(t * speed + (i / count as f64) * 360.0 * n, 1.0, 1.0)
    })
}

fn color_cycle(t: f64, count: usize, speed: f64, cols: &[Rgb]) -> Vec<Rgb> {
    let rate = 0.05 + (speed / 100.0) * 0.6; // palette steps per second
    vec![palette_at(cols, (t * rate) / cols.len() as f64); count]
}

fn breathing(t: f64, count: usize, speed: f64, cols: &[Rgb]) -> Vec<Rgb> {
    let speed = 0.2 + (speed / 100.0) * 1.5; // breaths per second
    let cycle = t * speed;
    let phase = (1.0 - ((cycle % 1.0) * PI * 2.0).cos()) / 2.0; // starts dark
    let base = cols[cycle.floor().rem_euclid(cols.len() as f64) as usize % cols.len()];
    vec![scale_color(base, phase); count]
}

fn heartbeat(t: f64, count: usize, speed: f64, base: Rgb) -> Vec<Rgb> {
    let period = 1.6 - (speed / 100.0) * 1.0; // seconds per beat
    let x = (t % period) / period;
    let pulse = |c: f64, w: f64| (-((x - c) / w).powi(2)).exp();
    vec![scale_color(base, pulse(0.1, 0.05).max(0.65 * pulse(0.3, 0.06))); count]
}

fn color_shift_wave(t: f64, count: usize, speed: f64, scale: f64, cols: &[Rgb]) -> Vec<Rgb> {
    let speed = (speed / 100.0) * 2.0;
    let n = repeats(scale, count, 1.0); // 0 = uniform color, perfectly synced everywhere
    each_led(count, |i| {
        palette_at(cols, t * speed + (n * i) / count as f64)
    })
}

fn gradient(count: usize, cols: &[Rgb], ring: bool) -> Vec<Rgb> {
    if count <= 1 || cols.len() < 2 {
        return vec![cols[0]; count];
    }
    // Spread the palette once along each device. On a ring it goes there
    // and back (first color at the joint) so there's no hard seam.
    each_led(count, |i| {
        let mut f = i / (count - 1) as f64;
        if ring {
            f = (2.0 * i) / count as f64;
            if f > 1.0 {
                f = 2.0 - f;
            }
        }
        let last = cols.len() - 1;
        let pos = f * last as f64;
        let idx = last.min(pos.floor() as usize);
        lerp_color_hsv(cols[idx], cols[last.min(idx + 1)], pos - idx as f64)
    })
}

fn aurora(t: f64, count: usize, speed: f64, scale: f64, cols: &[Rgb]) -> Vec<Rgb> {
    let s = 0.5 + (speed / 100.0) * 2.5; // drift (rad/s): visible even at low speed
    let n = repeats(scale, count, 1.0).max(1.0);
    each_led(count, |i| {
        let x = (2.0 * PI * n * i) / count as f64; // whole periods: seamless on rings
        let pos = 0.5 + 0.25 * (x + t * s).sin() + 0.25 * (2.0 * x - t * s * 0.6).sin();
        let glow = 0.45 + 0.55 * (0.5 + 0.5 * (x - t * s * 1.3).sin());
        scale_color(palette_at(cols, pos), glow)
    })
}

fn wave(t: f64, count: usize, speed: f64, scale: f64, base: Rgb) -> Vec<Rgb> {
    let n = repeats(scale, count, 3.0).max(1.0); // pulses along the device
    let rate = 0.25 + (speed / 100.0) * 1.75; // pulses passing per second
    each_led(count, |i| {
        let ph = ((n * i) / count as f64 - t * rate) * PI * 2.0;
        scale_color(base, (0.5 + 0.5 * ph.sin()).powf(2.2))
    })
}

fn comet(t: f64, count: usize, speed: f64, scale: f64, base: Rgb) -> Vec<Rgb> {
    let laps = 0.15 + (speed / 100.0) * 1.1; // laps per second, same on every device
    let tail = round(count as f64 * (0.15 + (scale / 100.0) * 0.5)).max(2.0);
    let head = ((t * laps) % 1.0) * count as f64;
    each_led(count, |i| {
        let mut d = head - i;
        if d < 0.0 {
            d += count as f64;
        }
        if d < tail {
            scale_color(base, (1.0 - d / tail).powi(2))
        } else {
            BLACK
        }
    })
}

fn scanner(t: f64, count: usize, speed: f64, scale: f64, base: Rgb) -> Vec<Rgb> {
    let period = 3.2 - (speed / 100.0) * 2.6; // seconds per sweep and back
    let x = (t % period) / period;
    let tri = if x < 0.5 { x * 2.0 } else { 2.0 - x * 2.0 }; // 0 -> 1 -> 0
    let ease = tri * tri * (3.0 - 2.0 * tri); // slow down at the ends
    let pos = ease * (count as f64 - 1.0).max(0.0);
    let width = (1.0 + (scale / 100.0) * 4.0).max(1.0);
    each_led(count, |i| {
        scale_color(base, (1.0 - (i - pos).abs() / width).max(0.0))
    })
}

fn chase(t: f64, count: usize, speed: f64, scale: f64, cols: &[Rgb]) -> Vec<Rgb> {
    let len = cols.len() as f64;
    // Whole dash pairs along the device (seamless on rings), ~3-4 LEDs per dash.
    let want = 2.0 + (scale / 100.0) * 4.0;
    let mut pairs = round(count as f64 / (2.0 * want)).max(1.0);
    // Multiple of the color count so the color order also wraps cleanly.
    if pairs >= len {
        pairs = round(pairs / len) * len;
    }
    let rate = 0.5 + (speed / 100.0) * 5.0; // dashes moving per second
    each_led(count, |i| {
        let k = ((i / count as f64) * 2.0 * pairs - t * rate).floor();
        if k.rem_euclid(2.0) != 0.0 {
            return BLACK;
        }
        cols[(k / 2.0).rem_euclid(len) as usize % cols.len()]
    })
}

// ---------- effects with memory ----------

/// What a stateful effect remembers about one device.
trait Memory {
    fn new(count: usize) -> Self;
    fn count(&self) -> usize;
}

/// Starts over when the device's LED count changes.
fn state_for<'a, M: Memory>(map: &'a mut HashMap<String, M>, key: &str, count: usize) -> &'a mut M {
    // Looked up first so that a normal frame doesn't allocate the key again.
    if map.get(key).is_none_or(|s| s.count() != count) {
        map.insert(key.to_owned(), M::new(count));
    }
    map.get_mut(key).expect("inserted above")
}

/// Time between frames, capped so a pause doesn't make the effect jump.
#[derive(Default)]
struct Clock(Option<f64>);

impl Clock {
    fn step(&mut self, t: f64) -> f64 {
        let dt = self.0.map_or(0.0, |last| (t - last).clamp(0.0, 0.25));
        self.0 = Some(t);
        dt
    }
}

struct Sparkle {
    clock: Clock,
    vals: Vec<f64>,
}

impl Memory for Sparkle {
    fn new(count: usize) -> Self {
        Sparkle {
            clock: Clock::default(),
            vals: vec![0.0; count],
        }
    }
    fn count(&self) -> usize {
        self.vals.len()
    }
}

impl Sparkle {
    fn draw(&mut self, t: f64, speed: f64, base: Rgb, rng: &mut Rng) -> Vec<Rgb> {
        let frames = self.clock.step(t) * 30.0; // tuned originally at 30 fps
        let decay = (0.02 + (speed / 100.0) * 0.15) * frames;
        let spawn = (0.002 + (speed / 100.0) * 0.03) * frames;
        for v in &mut self.vals {
            *v = (*v - decay).max(0.0);
            if rng() < spawn {
                *v = 1.0;
            }
        }
        self.vals.iter().map(|&v| scale_color(base, v)).collect()
    }
}

struct Twinkle {
    clock: Clock,
    life: Vec<f64>,
    col: Vec<usize>,
}

impl Memory for Twinkle {
    fn new(count: usize) -> Self {
        Twinkle {
            clock: Clock::default(),
            life: vec![0.0; count],
            col: vec![0; count],
        }
    }
    fn count(&self) -> usize {
        self.life.len()
    }
}

impl Twinkle {
    fn draw(&mut self, t: f64, speed: f64, scale: f64, cols: &[Rgb], rng: &mut Rng) -> Vec<Rgb> {
        let dt = self.clock.step(t);
        let dur = 2.4 - (speed / 100.0) * 1.8; // seconds per twinkle
        let density = 0.08 + (scale / 100.0) * 0.35; // share of LEDs lit
        self.life
            .iter_mut()
            .zip(&mut self.col)
            .map(|(life, col)| {
                if *life > 0.0 {
                    *life = (*life - dt / dur).max(0.0);
                } else if rng() < (density / dur) * dt {
                    *life = 1.0;
                    *col = (rng() * cols.len() as f64).floor() as usize;
                }
                if *life > 0.0 {
                    scale_color(cols[*col % cols.len()], (*life * PI).sin())
                } else {
                    BLACK
                }
            })
            .collect()
    }
}

struct Fire {
    clock: Clock,
    heat: Vec<f64>,
    prev: Vec<f64>,
    acc: f64,
}

impl Memory for Fire {
    fn new(count: usize) -> Self {
        Fire {
            clock: Clock::default(),
            heat: vec![0.0; count],
            prev: vec![0.0; count],
            acc: 0.0,
        }
    }
    fn count(&self) -> usize {
        self.heat.len()
    }
}

impl Fire {
    /// `total` is the LED count; the flame is shorter than that on a ring.
    fn draw(&mut self, t: f64, total: usize, speed: f64, scale: f64, rng: &mut Rng) -> Vec<Rgb> {
        let count = self.heat.len();
        self.acc += self.clock.step(t);
        // Speed = how fast the flames flicker (simulation steps per second);
        // frames in between are blended, so it flows instead of jittering.
        let rate = 6.0 + (speed / 100.0) * 24.0;
        // Cooling scaled by length so flames reach ~the top on any device.
        let max_cool = (0.9 + (1.0 - scale / 100.0) * 1.6) / count.max(4) as f64;
        let sparking = 0.55;
        let spark_zone = round(count as f64 * 0.12).max(1.0);
        while self.acc >= 1.0 / rate {
            self.acc -= 1.0 / rate;
            self.prev.copy_from_slice(&self.heat);
            let h = &mut self.heat;
            for v in h.iter_mut() {
                *v = (*v - rng() * max_cool).max(0.0);
            }
            for i in (2..count).rev() {
                h[i] = (h[i - 1] + h[i - 2] * 2.0) / 3.0;
            }
            if count > 1 {
                h[1] = (h[0] + h[1]) / 2.0;
            }
            if rng() < sparking {
                let y = ((rng() * spark_zone).floor() as usize).min(count - 1);
                h[y] = (h[y] + 0.6 + rng() * 0.4).min(1.0);
            }
        }
        let f = (self.acc * rate).min(1.0);
        (0..total)
            .map(|i| {
                let i = if total == count {
                    i
                } else {
                    i.min(total - 1 - i)
                };
                let v = self.prev[i] + (self.heat[i] - self.prev[i]) * f;
                // black -> red -> orange -> yellow
                if v < 0.4 {
                    rgb((v / 0.4) * 255.0, 0.0, 0.0)
                } else if v < 0.8 {
                    rgb(255.0, ((v - 0.4) / 0.4) * 140.0, 0.0)
                } else {
                    rgb(
                        255.0,
                        140.0 + round(((v - 0.8) / 0.2) * 100.0),
                        ((v - 0.8) / 0.2) * 40.0,
                    )
                }
            })
            .collect()
    }
}

struct Candle {
    clock: Clock,
    count: usize,
    level: f64,
    target: f64,
    hold: f64,
}

impl Memory for Candle {
    fn new(count: usize) -> Self {
        Candle {
            clock: Clock::default(),
            count,
            level: 1.0,
            target: 1.0,
            hold: 0.0,
        }
    }
    fn count(&self) -> usize {
        self.count
    }
}

impl Candle {
    fn draw(&mut self, t: f64, count: usize, speed: f64, base: Rgb, rng: &mut Rng) -> Vec<Rgb> {
        let dt = self.clock.step(t);
        self.hold -= dt;
        if self.hold <= 0.0 {
            self.target = 0.55 + rng() * 0.45;
            self.hold = 0.05 + rng() * (0.35 - (speed / 100.0) * 0.25);
        }
        self.level += (self.target - self.level) * (dt * 12.0).min(1.0);
        vec![scale_color(base, self.level); count]
    }
}
