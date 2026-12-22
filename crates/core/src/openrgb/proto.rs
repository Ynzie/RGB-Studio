//! Packets of the OpenRGB SDK protocol. Everything is little-endian.

use crate::effects::Rgb;
use std::fmt;

pub(crate) const HEADER_LEN: usize = 16;
/// No real packet comes near this, so a longer one means a broken stream.
pub(crate) const MAX_BODY: u32 = 16 * 1024 * 1024;

pub(crate) mod command {
    pub const CONTROLLER_COUNT: u32 = 0;
    pub const CONTROLLER_DATA: u32 = 1;
    pub const PROTOCOL_VERSION: u32 = 40;
    pub const CLIENT_NAME: u32 = 50;
    pub const DEVICE_LIST_UPDATED: u32 = 100;
    pub const RESIZE_ZONE: u32 = 1000;
    pub const UPDATE_LEDS: u32 = 1050;
    pub const CUSTOM_MODE: u32 = 1100;
    pub const UPDATE_MODE: u32 = 1101;
}

// Bits of a mode's flags that say which of its values mean anything.
const HAS_SPEED: u32 = 1;
const HAS_DIRECTION: u32 = 0b111 << 1;
const HAS_BRIGHTNESS: u32 = 1 << 4;
const HAS_COLOR: u32 = 0b111 << 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtoError {
    /// The data ended before everything it announced had been read.
    Truncated,
}

impl fmt::Display for ProtoError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("OpenRGB sent less data than it announced")
    }
}

impl std::error::Error for ProtoError {}

#[derive(Debug, Clone)]
pub struct Controller {
    pub kind: i32,
    pub name: String,
    pub serial: String,
    pub location: String,
    pub active_mode: i32,
    pub modes: Vec<Mode>,
    pub zones: Vec<RawZone>,
    pub led_count: usize,
}

/// One of a controller's modes, with what it takes to send it back.
#[derive(Debug, Clone, Default)]
pub struct Mode {
    pub name: String,
    pub value: i32,
    pub flags: u32,
    pub speed_min: u32,
    pub speed_max: u32,
    /// The three brightness values are 0 below protocol 3.
    pub brightness_min: u32,
    pub brightness_max: u32,
    pub color_min: u32,
    pub color_max: u32,
    pub speed: u32,
    pub brightness: u32,
    pub direction: u32,
    pub color_mode: u32,
    pub colors: Vec<Rgb>,
}

#[derive(Debug, Clone)]
pub struct RawZone {
    pub name: String,
    pub leds_min: u32,
    pub leds_max: u32,
    pub leds_count: u32,
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], ProtoError> {
        if n > self.0.len() {
            return Err(ProtoError::Truncated);
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }

    fn u16(&mut self) -> Result<u16, ProtoError> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, ProtoError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn i32(&mut self) -> Result<i32, ProtoError> {
        Ok(self.u32()? as i32)
    }

    /// A length that counts the closing zero, then the text.
    fn string(&mut self) -> Result<String, ProtoError> {
        let len = self.u16()? as usize;
        let bytes = self.take(len)?;
        Ok(String::from_utf8_lossy(&bytes[..len.saturating_sub(1)]).into_owned())
    }
}

/// Reads the body of a controller data reply.
pub fn parse_controller(body: &[u8], protocol: u32) -> Result<Controller, ProtoError> {
    let r = &mut Reader(body);
    r.u32()?; // size of the whole body
    let kind = r.i32()?;
    let name = r.string()?;
    if protocol >= 1 {
        r.string()?; // vendor
    }
    r.string()?; // description
    r.string()?; // version
    let serial = r.string()?;
    let location = r.string()?;

    let mode_count = r.u16()?;
    let active_mode = r.i32()?;
    let mut modes = Vec::new();
    for _ in 0..mode_count {
        modes.push(parse_mode(r, protocol)?);
    }

    let mut zones = Vec::new();
    for _ in 0..r.u16()? {
        zones.push(parse_zone(r, protocol)?);
    }

    let led_count = r.u16()?;
    for _ in 0..led_count {
        r.string()?;
        r.u32()?;
    }
    // Current colors: unused, but a reply cut short here is still a bad one.
    let colors = r.u16()? as usize;
    r.take(colors * 4)?;

    Ok(Controller {
        kind,
        name,
        serial,
        location,
        active_mode,
        modes,
        zones,
        led_count: led_count as usize,
    })
}

fn parse_mode(r: &mut Reader, protocol: u32) -> Result<Mode, ProtoError> {
    let brightness = protocol >= 3;
    let mut m = Mode {
        name: r.string()?,
        value: r.i32()?,
        flags: r.u32()?,
        speed_min: r.u32()?,
        speed_max: r.u32()?,
        ..Mode::default()
    };
    if brightness {
        m.brightness_min = r.u32()?;
        m.brightness_max = r.u32()?;
    }
    m.color_min = r.u32()?;
    m.color_max = r.u32()?;
    m.speed = r.u32()?;
    if brightness {
        m.brightness = r.u32()?;
    }
    m.direction = r.u32()?;
    m.color_mode = r.u32()?;
    for _ in 0..r.u16()? {
        let c = r.take(4)?;
        m.colors.push(Rgb {
            r: c[0],
            g: c[1],
            b: c[2],
        });
    }

    // Values the flags don't vouch for are zeroed, and go back to OpenRGB so.
    if m.flags & HAS_SPEED == 0 {
        (m.speed_min, m.speed_max, m.speed) = (0, 0, 0);
    }
    if m.flags & HAS_BRIGHTNESS == 0 {
        (m.brightness_min, m.brightness_max, m.brightness) = (0, 0, 0);
    }
    if m.flags & HAS_DIRECTION == 0 {
        m.direction = 0;
    }
    if m.flags & HAS_COLOR == 0 || m.colors.is_empty() {
        (m.color_min, m.color_max) = (0, 0);
        m.colors.clear();
    }
    Ok(m)
}

fn parse_zone(r: &mut Reader, protocol: u32) -> Result<RawZone, ProtoError> {
    let name = r.string()?;
    r.i32()?; // zone type
    let zone = RawZone {
        name,
        leds_min: r.u32()?,
        leds_max: r.u32()?,
        leds_count: r.u32()?,
    };
    // A key matrix, unused: height, width, then one LED number per cell.
    if r.u16()? != 0 {
        let cells = (r.u32()? as usize).checked_mul(r.u32()? as usize);
        let bytes = cells.and_then(|n| n.checked_mul(4));
        r.take(bytes.ok_or(ProtoError::Truncated)?)?;
    }
    if protocol >= 4 {
        for _ in 0..r.u16()? {
            r.string()?;
            r.take(12)?; // type, start, length
        }
    }
    if protocol >= 5 {
        r.u32()?; // zone flags
    }
    Ok(zone)
}

pub(crate) fn packet(device: u32, command: u32, body: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(HEADER_LEN + body.len());
    p.extend(b"ORGB");
    for v in [device, command, body.len() as u32] {
        p.extend(v.to_le_bytes());
    }
    p.extend(body);
    p
}

/// Device, command and body length of a packet header.
pub(crate) fn parse_header(header: &[u8; HEADER_LEN]) -> Option<(u32, u32, u32)> {
    let r = &mut Reader(header);
    if r.take(4).ok()? != b"ORGB" {
        return None;
    }
    Some((r.u32().ok()?, r.u32().ok()?, r.u32().ok()?))
}

fn push_colors(b: &mut Vec<u8>, colors: &[Rgb]) {
    b.extend((colors.len() as u16).to_le_bytes());
    for c in colors {
        b.extend([c.r, c.g, c.b, 0]);
    }
}

/// Puts the body's own size in front of it, which some commands want.
fn sized(body: Vec<u8>) -> Vec<u8> {
    let mut b = ((body.len() + 4) as u32).to_le_bytes().to_vec();
    b.extend(body);
    b
}

/// The caller keeps the count within 16 bits.
pub(crate) fn leds_body(colors: &[Rgb]) -> Vec<u8> {
    let mut b = Vec::with_capacity(2 + 4 * colors.len());
    push_colors(&mut b, colors);
    sized(b)
}

pub(crate) fn mode_body(index: u32, m: &Mode, protocol: u32) -> Vec<u8> {
    let mut b = index.to_le_bytes().to_vec();
    b.extend((m.name.len() as u16 + 1).to_le_bytes());
    b.extend(m.name.as_bytes());
    b.push(0);
    let brightness = protocol >= 3;
    let values = [
        Some(m.value as u32),
        Some(m.flags),
        Some(m.speed_min),
        Some(m.speed_max),
        brightness.then_some(m.brightness_min),
        brightness.then_some(m.brightness_max),
        Some(m.color_min),
        Some(m.color_max),
        Some(m.speed),
        brightness.then_some(m.brightness),
        Some(m.direction),
        Some(m.color_mode),
    ];
    for v in values.into_iter().flatten() {
        b.extend(v.to_le_bytes());
    }
    push_colors(&mut b, &m.colors);
    sized(b)
}
