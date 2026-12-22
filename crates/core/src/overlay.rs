//! What the cooler's round screen shows while the overlay is on: the user's
//! picture with gauges, readings and text on top, 640 by 640.
//!
//! It is drawn to look like the page's preview canvas does, since that is
//! where the layout is edited.

pub use ab_glyph::FontVec;
pub use image::RgbImage;

use crate::settings::js_number;
use ab_glyph::{point, Font, Glyph};
use image::imageops::{self, FilterType};
use serde_json::{json, Value};
use std::f32::consts::{FRAC_PI_2, PI, TAU};
use tiny_skia::{Paint, PathBuilder, Pixmap, Stroke, Transform};

pub(crate) const SIDE: u32 = 640;

/// The layout comes from a file anyone can edit: no more than this of it is
/// drawn, so that it can't keep the app busy.
const MAX_ELEMENTS: usize = 100;
const MAX_CHARS: usize = 300;
const MAX_SIZE: f64 = 640.0;
/// Far enough off the screen for anything to be out of sight.
const MAX_POSITION: f64 = 10_000.0;

/// The canvas's shadow blur of 12, as the width of a Gaussian.
const SHADOW_SIGMA: f32 = 6.0;
/// How far the shadow reaches beyond the letters.
const SHADOW_REACH: i32 = 18;
const SHADOW_ALPHA: f32 = 0.8;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sensors {
    pub cpu: Option<f64>,
    pub gpu: Option<f64>,
    pub liquid: Option<f64>,
    pub pump: Option<f64>,
}

/// Formatted by the app in the user's Windows format.
#[derive(Debug, Clone, Default)]
pub struct Clock {
    pub time: String,
    pub date: String,
}

/// One element of a stored layout. A number that is missing or unusable is
/// NaN, and what needs it isn't drawn.
#[derive(Debug, Clone)]
pub struct Element {
    pub kind: String,
    pub metric: String,
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub size: f64,
    pub color: String,
    /// The reading at which a gauge is full.
    pub max: f64,
}

#[derive(Debug, Clone)]
pub struct Overlay {
    pub elements: Vec<Element>,
    pub show_media: bool,
    pub interval_ms: u64,
}

impl Overlay {
    /// `layout` is `{"elements": [...]}` as it is stored.
    pub fn from_layout(layout: &Value, show_media: bool, interval_ms: u64) -> Overlay {
        let elements = layout["elements"].as_array();
        let elements = elements.map_or(&[][..], |e| &e[..]);
        Overlay {
            elements: elements.iter().take(MAX_ELEMENTS).map(parse).collect(),
            show_media,
            interval_ms,
        }
    }
}

/// What a user who never edited the overlay gets.
pub fn default_layout() -> Value {
    json!({ "elements": [
        { "type": "gauge", "metric": "liquid", "x": 320, "y": 320, "size": 270,
          "color": "#7c5cff", "max": 60 },
        { "type": "metric", "metric": "liquid", "x": 320, "y": 350, "size": 150,
          "color": "#ffffff" },
        { "type": "text", "text": "LIQUID", "x": 320, "y": 440, "size": 48,
          "color": "#7c5cff" },
    ] })
}

fn parse(v: &Value) -> Element {
    let text = |key: &str| match &v[key] {
        Value::String(s) => s.chars().take(MAX_CHARS).collect(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    };
    let number = |key: &str| {
        let n = js_number(&v[key]).filter(|n| n.is_finite());
        n.unwrap_or(f64::NAN)
    };
    let max = number("max");
    Element {
        kind: text("type"),
        metric: text("metric"),
        text: text("text"),
        x: number("x").clamp(-MAX_POSITION, MAX_POSITION),
        y: number("y").clamp(-MAX_POSITION, MAX_POSITION),
        size: number("size").min(MAX_SIZE),
        color: text("color"),
        max: if max.is_nan() || max == 0.0 {
            60.0
        } else {
            max
        },
    }
}

fn reading(metric: &str, s: &Sensors) -> Option<f64> {
    match metric {
        "cpu" => s.cpu,
        "gpu" => s.gpu,
        "liquid" => s.liquid,
        "pump" => s.pump,
        _ => None,
    }
    .filter(|v| v.is_finite())
}

fn metric_text(metric: &str, s: &Sensors) -> String {
    match reading(metric, s) {
        None => "--".into(),
        Some(v) if metric == "pump" => format!("{} rpm", round(v)),
        Some(v) => format!("{}°", to_fixed(v, usize::from(metric == "liquid"))),
    }
}

/// JavaScript's Math.round: halves go up.
fn round(v: f64) -> f64 {
    let below = v.floor();
    let n = if v - below >= 0.5 { below + 1.0 } else { below };
    n + 0.0 // never "-0"
}

/// JavaScript's toFixed for 0 or 1 decimals: a value exactly half way goes away
/// from zero, where Rust's formatting goes to the even digit.
fn to_fixed(v: f64, decimals: usize) -> String {
    let a = v.abs();
    // The only doubles exactly half way: x.5 for none, x.25 and x.75 for one.
    let tie = match decimals {
        0 => a.fract() == 0.5,
        _ => (a * 4.0).fract() == 0.0 && (a * 4.0) % 2.0 == 1.0,
    };
    let scale = if decimals == 0 { 1.0 } else { 10.0 };
    let a = if tie { (a * scale).ceil() / scale } else { a };
    let sign = if v < 0.0 { "-" } else { "" };
    format!("{sign}{a:.decimals$}")
}

/// The words an element shows; nothing for a gauge.
pub fn element_text(e: &Element, s: &Sensors, c: &Clock) -> String {
    match e.kind.as_str() {
        "metric" => metric_text(&e.metric, s),
        "clock" => c.time.clone(),
        "date" => c.date.clone(),
        "text" => fill_in(&e.text, s, c),
        _ => String::new(),
    }
}

/// Puts the readings in place of `{cpu}` and the like, in any letter case.
fn fill_in(text: &str, s: &Sensors, c: &Clock) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let token = rest.find('}').map(|end| (&rest[1..end], end + 1));
        let value = token.and_then(|(name, used)| {
            let name = name.to_ascii_lowercase();
            let value = match name.as_str() {
                "time" => c.time.clone(),
                "date" => c.date.clone(),
                "cpu" | "gpu" | "liquid" | "pump" => metric_text(&name, s),
                _ => return None,
            };
            Some((value, used))
        });
        match value {
            Some((value, used)) => {
                out.push_str(&value);
                rest = &rest[used..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// How much of its ring a gauge fills. None if the numbers make no sense.
fn fill(e: &Element, s: &Sensors) -> Option<f64> {
    let Some(v) = reading(&e.metric, s) else {
        return Some(0.0);
    };
    let fill = (v - 20.0) / (e.max - 20.0);
    (!fill.is_nan()).then(|| fill.clamp(0.0, 1.0))
}

/// What has to change for a new frame to be sent; the media is the caller's to
/// add. How full a gauge is stays out: the readings behind it move far more
/// often than the words do, and frames sent that often can wedge the cooler.
pub(crate) fn frame_key(o: &Overlay, s: &Sensors, c: &Clock) -> String {
    let shown: Vec<_> = o
        .elements
        .iter()
        .map(|e| {
            let words = element_text(e, s, c);
            (&e.kind, e.x, e.y, e.size, &e.color, words)
        })
        .collect();
    format!("{shown:?} {}", o.show_media)
}

/// The frame, 640 by 640.
pub fn draw(
    o: &Overlay,
    media: Option<&RgbImage>,
    s: &Sensors,
    c: &Clock,
    font: &FontVec,
) -> RgbImage {
    render(o, media, s, c, Some(font))
}

/// Without a font everything but the words is drawn.
pub(crate) fn render(
    o: &Overlay,
    media: Option<&RgbImage>,
    s: &Sensors,
    c: &Clock,
    font: Option<&FontVec>,
) -> RgbImage {
    let mut img = Pixmap::new(SIDE, SIDE).expect("640 by 640 is a valid size");
    img.fill(tiny_skia::Color::BLACK);
    if let Some(media) = media.filter(|_| o.show_media) {
        background(&mut img, media);
    }
    for e in &o.elements {
        if e.kind == "gauge" {
            gauge(&mut img, e, s);
        } else if let Some(font) = font {
            words(&mut img, e, &element_text(e, s, c), font);
        }
    }
    let rgb = img.data().chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]);
    RgbImage::from_raw(SIDE, SIDE, rgb.collect()).expect("three bytes for each pixel")
}

/// The picture over the whole screen, darkened in the middle so that the
/// readings stand out.
fn background(img: &mut Pixmap, media: &RgbImage) {
    let resized;
    let media = if media.dimensions() == (SIDE, SIDE) {
        media
    } else {
        resized = imageops::resize(media, SIDE, SIDE, FilterType::Triangle);
        &resized
    };
    let pixels = img.data_mut().chunks_exact_mut(4);
    for (i, (to, from)) in pixels.zip(media.pixels()).enumerate() {
        let (x, y) = ((i as u32 % SIDE) as f32, (i as u32 / SIDE) as f32);
        let from_centre = (x + 0.5 - 320.0).hypot(y + 0.5 - 340.0);
        let dark = 0.45 * (1.0 - ((from_centre - 60.0) / 200.0).clamp(0.0, 1.0));
        for (to, from) in to.iter_mut().zip(from.0) {
            *to = (f32::from(from) * (1.0 - dark)).round() as u8;
        }
    }
}

fn gauge(img: &mut Pixmap, e: &Element, s: &Sensors) {
    let (x, y, r) = (e.x as f32, e.y as f32, e.size as f32);
    let Some(fill) = fill(e, s) else { return };
    if !(x.is_finite() && y.is_finite() && r > 0.0) {
        return;
    }
    let top = -FRAC_PI_2;
    let reached = top + fill as f32 * TAU;
    arc(img, (x, y), r, (top, reached), color(&e.color));
    arc(img, (x, y), r, (reached, 1.5 * PI), [255, 255, 255, 33]);
}

/// A 14 px stroke clockwise from one angle to the other, 0 being to the right.
fn arc(img: &mut Pixmap, at: (f32, f32), r: f32, (from, to): (f32, f32), rgba: [u8; 4]) {
    let sweep = to - from;
    if sweep <= 1e-4 {
        return;
    }
    let parts = (sweep / FRAC_PI_2).ceil().max(1.0);
    let step = sweep / parts;
    // How far along the tangents a curve's control points are.
    let k = 4.0 / 3.0 * (step / 4.0).tan() * r;
    let on = |a: f32| (at.0 + r * a.cos(), at.1 + r * a.sin(), a.sin(), a.cos());
    let mut path = PathBuilder::new();
    let (x, y, ..) = on(from);
    path.move_to(x, y);
    for i in 0..parts as u32 {
        let a = from + step * i as f32;
        let (x0, y0, sin0, cos0) = on(a);
        let (x1, y1, sin1, cos1) = on(a + step);
        path.cubic_to(
            x0 - k * sin0,
            y0 + k * cos0,
            x1 + k * sin1,
            y1 - k * cos1,
            x1,
            y1,
        );
    }
    let Some(path) = path.finish() else { return };
    let mut paint = Paint::default();
    paint.set_color_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]);
    let stroke = Stroke {
        width: 14.0,
        ..Stroke::default()
    };
    img.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

/// `#rgb`, `#rrggbb` or either with an alpha. Anything else is white.
fn color(text: &str) -> [u8; 4] {
    let hex = text.strip_prefix('#').unwrap_or("");
    let digits: Vec<u8> = hex
        .chars()
        .map_while(|c| c.to_digit(16).map(|d| d as u8))
        .collect();
    let mut rgba = [255; 4];
    match digits.len() {
        n if n != hex.len() => {}
        3 | 4 => {
            for (to, d) in rgba.iter_mut().zip(&digits) {
                *to = d * 17;
            }
        }
        6 | 8 => {
            for (to, d) in rgba.iter_mut().zip(digits.chunks(2)) {
                *to = d[0] * 16 + d[1];
            }
        }
        _ => {}
    }
    rgba
}

/// How much of each pixel in a part of the screen the letters cover.
struct Mask {
    left: i32,
    top: i32,
    width: usize,
    height: usize,
    cover: Vec<f32>,
}

impl Mask {
    fn get(&self, x: i32, y: i32) -> f32 {
        let (x, y) = (x - self.left, y - self.top);
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return 0.0;
        }
        self.cover[y as usize * self.width + x as usize]
    }
}

/// A line of text centred on x with its baseline at y, over its own shadow.
fn words(img: &mut Pixmap, e: &Element, text: &str, font: &FontVec) {
    let (x, y, size) = (e.x as f32, e.y as f32, e.size as f32);
    if !(x.is_finite() && y.is_finite() && size > 0.0) {
        return;
    }
    let Some(mask) = mask(text, font, (x, y), size) else {
        return;
    };
    let rgba = color(&e.color);
    let opacity = f32::from(rgba[3]) / 255.0;
    let shadow = blur(&mask);
    let pixels = img.data_mut();
    for y in shadow.top.max(0)..(shadow.top + shadow.height as i32).min(SIDE as i32) {
        for x in shadow.left.max(0)..(shadow.left + shadow.width as i32).min(SIDE as i32) {
            let dark = shadow.get(x, y) * SHADOW_ALPHA * opacity;
            let ink = mask.get(x, y) * opacity;
            let at = (y as usize * SIDE as usize + x as usize) * 4;
            for (to, c) in pixels[at..at + 3].iter_mut().zip(rgba) {
                let under = f32::from(*to) * (1.0 - dark);
                *to = (under * (1.0 - ink) + f32::from(c) * ink).round() as u8;
            }
        }
    }
}

/// The letters of a line, as far as they or their shadow can be seen.
fn mask(text: &str, font: &FontVec, (x, y): (f32, f32), size: f32) -> Option<Mask> {
    // The canvas size is that of the em square; ab_glyph's is the line height.
    let scale = size * font.height_unscaled() / font.units_per_em()?;
    let to_px = size / font.units_per_em()?;
    let mut pen = 0.0;
    let mut last = None;
    let mut glyphs: Vec<Glyph> = Vec::new();
    for ch in text.chars().take(MAX_CHARS) {
        let id = font.glyph_id(if ch.is_ascii_whitespace() { ' ' } else { ch });
        if let Some(last) = last {
            pen += font.kern_unscaled(last, id) * to_px;
        }
        glyphs.push(id.with_scale_and_position(scale, point(pen, y)));
        pen += font.h_advance_unscaled(id) * to_px;
        last = Some(id);
    }
    let start = x - pen / 2.0;
    let outlines: Vec<_> = glyphs
        .into_iter()
        .filter_map(|mut g| {
            g.position.x += start;
            font.outline_glyph(g)
        })
        .collect();

    let edge = SHADOW_REACH as f32;
    let (min, max) = (-edge, SIDE as f32 + edge);
    let bounds = outlines
        .iter()
        .map(|o| o.px_bounds())
        .reduce(|a, b| ab_glyph::Rect {
            min: point(a.min.x.min(b.min.x), a.min.y.min(b.min.y)),
            max: point(a.max.x.max(b.max.x), a.max.y.max(b.max.y)),
        })?;
    let left = bounds.min.x.clamp(min, max) as i32;
    let top = bounds.min.y.clamp(min, max) as i32;
    let right = bounds.max.x.clamp(min, max) as i32;
    let bottom = bounds.max.y.clamp(min, max) as i32;
    let (width, height) = ((right - left) as usize, (bottom - top) as usize);
    if width == 0 || height == 0 {
        return None;
    }
    let mut cover = vec![0.0f32; width * height];
    for outline in outlines {
        let at = outline.px_bounds();
        // A glyph wholly out of sight need not be drawn.
        if at.max.x < min || at.min.x > max || at.max.y < min || at.min.y > max {
            continue;
        }
        outline.draw(|gx, gy, c| {
            let px = at.min.x as i32 + gx as i32 - left;
            let py = at.min.y as i32 + gy as i32 - top;
            if px >= 0 && py >= 0 && (px as usize) < width && (py as usize) < height {
                let to = &mut cover[py as usize * width + px as usize];
                *to = (*to + c).min(1.0);
            }
        });
    }
    Some(Mask {
        left,
        top,
        width,
        height,
        cover,
    })
}

/// The mask blurred, and as much larger as the blur reaches.
fn blur(mask: &Mask) -> Mask {
    let reach = SHADOW_REACH;
    let mut weights: Vec<f32> = (-reach..=reach)
        .map(|d| (-((d * d) as f32) / (2.0 * SHADOW_SIGMA * SHADOW_SIGMA)).exp())
        .collect();
    let total: f32 = weights.iter().sum();
    weights.iter_mut().for_each(|w| *w /= total);

    let r = reach as usize;
    let (width, height) = (mask.width + 2 * r, mask.height + 2 * r);
    // Across first, then down.
    let mut across = vec![0.0f32; width * mask.height];
    for y in 0..mask.height {
        for x in 0..mask.width {
            let c = mask.cover[y * mask.width + x];
            if c > 0.0 {
                let to = &mut across[y * width + x..][..2 * r + 1];
                to.iter_mut().zip(&weights).for_each(|(t, w)| *t += c * w);
            }
        }
    }
    let mut cover = vec![0.0f32; width * height];
    for y in 0..mask.height {
        let from = &across[y * width..][..width];
        for (d, w) in weights.iter().enumerate() {
            let to = &mut cover[(y + d) * width..][..width];
            to.iter_mut().zip(from).for_each(|(t, c)| *t += c * w);
        }
    }
    Mask {
        left: mask.left - reach,
        top: mask.top - reach,
        width,
        height,
        cover,
    }
}
