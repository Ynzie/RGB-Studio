//! An in-process stand-in for OpenRGB's SDK server: answers from a script and
//! records every packet it receives.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc};

pub const COUNT: u32 = 0;
pub const DATA: u32 = 1;
pub const VERSION: u32 = 40;
pub const NAME: u32 = 50;
pub const LIST_UPDATED: u32 = 100;
pub const RESIZE: u32 = 1000;
pub const LEDS: u32 = 1050;
pub const CUSTOM_MODE: u32 = 1100;
pub const MODE: u32 = 1101;

#[derive(Clone, Default)]
pub struct FakeMode {
    pub name: String,
    pub value: i32,
    pub flags: u32,
    pub speed_min: u32,
    pub speed_max: u32,
    pub brightness_min: u32,
    pub brightness_max: u32,
    pub color_min: u32,
    pub color_max: u32,
    pub speed: u32,
    pub brightness: u32,
    pub direction: u32,
    pub color_mode: u32,
    pub colors: Vec<(u8, u8, u8)>,
}

#[derive(Clone, Default)]
pub struct FakeZone {
    pub name: String,
    pub leds_min: u32,
    pub leds_max: u32,
    pub leds_count: u32,
    /// (height, width) of a key matrix.
    pub matrix: Option<(u32, u32)>,
    pub segments: Vec<String>,
}

#[derive(Clone, Default)]
pub struct FakeController {
    pub kind: i32,
    pub name: String,
    pub serial: String,
    pub location: String,
    pub active_mode: i32,
    pub modes: Vec<FakeMode>,
    pub zones: Vec<FakeZone>,
    pub leds: usize,
}

fn u16le(b: &mut Vec<u8>, v: usize) {
    b.extend((v as u16).to_le_bytes());
}

fn u32le(b: &mut Vec<u8>, v: u32) {
    b.extend(v.to_le_bytes());
}

fn string(b: &mut Vec<u8>, s: &str) {
    u16le(b, s.len() + 1);
    b.extend(s.as_bytes());
    b.push(0);
}

impl FakeController {
    /// The controller data reply body, laid out for a protocol version.
    pub fn body(&self, protocol: u32) -> Vec<u8> {
        let mut b = vec![0; 4];
        u32le(&mut b, self.kind as u32);
        string(&mut b, &self.name);
        if protocol >= 1 {
            string(&mut b, "Vendor");
        }
        for s in ["Description", "1.0", &self.serial, &self.location] {
            string(&mut b, s);
        }
        u16le(&mut b, self.modes.len());
        u32le(&mut b, self.active_mode as u32);
        for m in &self.modes {
            string(&mut b, &m.name);
            for v in [m.value as u32, m.flags, m.speed_min, m.speed_max] {
                u32le(&mut b, v);
            }
            if protocol >= 3 {
                u32le(&mut b, m.brightness_min);
                u32le(&mut b, m.brightness_max);
            }
            for v in [m.color_min, m.color_max, m.speed] {
                u32le(&mut b, v);
            }
            if protocol >= 3 {
                u32le(&mut b, m.brightness);
            }
            u32le(&mut b, m.direction);
            u32le(&mut b, m.color_mode);
            u16le(&mut b, m.colors.len());
            for &(r, g, bl) in &m.colors {
                b.extend([r, g, bl, 0]);
            }
        }
        u16le(&mut b, self.zones.len());
        for z in &self.zones {
            string(&mut b, &z.name);
            for v in [1, z.leds_min, z.leds_max, z.leds_count] {
                u32le(&mut b, v);
            }
            match z.matrix {
                Some((height, width)) => {
                    u16le(&mut b, (8 + 4 * height * width) as usize);
                    u32le(&mut b, height);
                    u32le(&mut b, width);
                    for led in 0..height * width {
                        u32le(&mut b, led);
                    }
                }
                None => u16le(&mut b, 0),
            }
            if protocol >= 4 {
                u16le(&mut b, z.segments.len());
                for s in &z.segments {
                    string(&mut b, s);
                    for v in [1, 0, 1] {
                        u32le(&mut b, v);
                    }
                }
            }
        }
        u16le(&mut b, self.leds);
        for led in 0..self.leds {
            string(&mut b, &format!("LED {led}"));
            u32le(&mut b, led as u32);
        }
        u16le(&mut b, self.leds);
        b.extend(vec![0; 4 * self.leds]);
        let size = b.len() as u32;
        b[..4].copy_from_slice(&size.to_le_bytes());
        b
    }
}

pub struct Script {
    /// The server's protocol version; None never answers the version request.
    pub version: Option<u32>,
    pub controllers: Vec<FakeController>,
    /// How many requests of a command to leave unanswered.
    pub ignore: HashMap<u32, usize>,
    /// Sit on the next reply to this command and send it just before the reply
    /// to whatever comes next, like a server that was busy for a while.
    pub hold: Option<u32>,
    /// How long a command's reply takes. Like a busy server, nothing else is
    /// read until it has gone.
    pub delay: HashMap<u32, Duration>,
    /// Answer count requests with 1, 2, 3..., to show which one a reply is for.
    pub numbered_counts: Option<u32>,
    /// Send replies a few bytes at a time.
    pub split: bool,
    /// Take on the zone sizes and modes the client sets, as OpenRGB does.
    pub obey: bool,
}

impl Default for Script {
    fn default() -> Self {
        Script {
            version: Some(5),
            controllers: Vec::new(),
            ignore: HashMap::new(),
            hold: None,
            delay: HashMap::new(),
            numbered_counts: None,
            split: false,
            obey: false,
        }
    }
}

#[derive(Debug)]
pub struct Packet {
    /// Which connection it came in on, counted from 0.
    pub conn: usize,
    pub device: u32,
    pub command: u32,
    pub body: Vec<u8>,
}

#[derive(Clone)]
enum Order {
    Send(Vec<u8>),
    Close,
}

pub struct Fake {
    pub addr: String,
    pub script: Arc<Mutex<Script>>,
    packets: mpsc::UnboundedReceiver<Packet>,
    orders: broadcast::Sender<Order>,
}

pub fn packet(device: u32, command: u32, body: &[u8]) -> Vec<u8> {
    let mut p = b"ORGB".to_vec();
    for v in [device, command, body.len() as u32] {
        u32le(&mut p, v);
    }
    p.extend(body);
    p
}

impl Fake {
    pub async fn start(script: Script) -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let script = Arc::new(Mutex::new(script));
        let (seen, packets) = mpsc::unbounded_channel();
        let (orders, _) = broadcast::channel(16);
        let (s, o) = (script.clone(), orders.clone());
        tokio::spawn(async move {
            let mut conn = 0;
            while let Ok((stream, _)) = listener.accept().await {
                let orders = o.subscribe();
                tokio::spawn(serve(stream, conn, s.clone(), seen.clone(), orders));
                conn += 1;
            }
        });
        Fake {
            addr,
            script,
            packets,
            orders,
        }
    }

    /// The next packet any client sent.
    pub async fn packet(&mut self) -> Packet {
        tokio::time::timeout(Duration::from_secs(1), self.packets.recv())
            .await
            .expect("no packet from the client")
            .unwrap()
    }

    /// The next packet with this command, skipping others.
    pub async fn packet_of(&mut self, command: u32) -> Packet {
        loop {
            let p = self.packet().await;
            if p.command == command {
                return p;
            }
        }
    }

    /// Everything received so far that hasn't been looked at.
    pub fn seen(&mut self) -> Vec<Packet> {
        std::iter::from_fn(|| self.packets.try_recv().ok()).collect()
    }

    /// Sends raw bytes to every connected client.
    pub fn send(&self, bytes: Vec<u8>) {
        let _ = self.orders.send(Order::Send(bytes));
    }

    /// Drops every connection.
    pub fn disconnect(&self) {
        let _ = self.orders.send(Order::Close);
    }
}

async fn serve(
    stream: TcpStream,
    conn: usize,
    script: Arc<Mutex<Script>>,
    seen: mpsc::UnboundedSender<Packet>,
    mut orders: broadcast::Receiver<Order>,
) {
    // OpenRGB sends each reply at once.
    stream.set_nodelay(true).unwrap();
    let (mut read, mut write) = stream.into_split();
    // Reading has its own task so an order can't cut a packet in half.
    let (incoming, mut received) = mpsc::unbounded_channel();
    let reader = tokio::spawn(async move {
        let mut header = [0; 16];
        while read.read_exact(&mut header).await.is_ok() {
            let field = |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().unwrap());
            let mut body = vec![0; field(12) as usize];
            if read.read_exact(&mut body).await.is_err() {
                break;
            }
            let _ = incoming.send(Packet {
                conn,
                device: field(4),
                command: field(8),
                body,
            });
        }
    });
    let mut held = Vec::new();
    loop {
        tokio::select! {
            p = received.recv() => {
                let Some(p) = p else { break };
                let (reply, split) = answer(&p, &mut script.lock().unwrap(), &mut held);
                let delay = script.lock().unwrap().delay.get(&p.command).copied();
                let _ = seen.send(p);
                if let Some(delay) = delay {
                    tokio::time::sleep(delay).await;
                }
                if split {
                    for chunk in reply.chunks(7) {
                        let _ = write.write_all(chunk).await;
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                } else {
                    let _ = write.write_all(&reply).await;
                }
            }
            order = orders.recv() => match order {
                Ok(Order::Send(bytes)) => { let _ = write.write_all(&bytes).await; }
                _ => break,
            }
        }
    }
    reader.abort();
}

fn answer(p: &Packet, script: &mut Script, held: &mut Vec<u8>) -> (Vec<u8>, bool) {
    let first = |b: &[u8]| u32::from_le_bytes(b[..4].try_into().unwrap());
    if script.obey {
        obey(p, &mut script.controllers);
    }
    let body = match p.command {
        VERSION => script.version.map(|v| v.to_le_bytes().to_vec()),
        COUNT => {
            let count = match &mut script.numbered_counts {
                Some(n) => {
                    *n += 1;
                    *n
                }
                None => script.controllers.len() as u32,
            };
            Some(count.to_le_bytes().to_vec())
        }
        DATA => script
            .controllers
            .get(p.device as usize)
            .map(|c| c.body(first(&p.body))),
        _ => None,
    };
    let Some(body) = body else {
        return (Vec::new(), script.split);
    };
    if let Some(left) = script.ignore.get_mut(&p.command).filter(|n| **n > 0) {
        *left -= 1;
        return (Vec::new(), script.split);
    }
    let reply = packet(p.device, p.command, &body);
    if script.hold == Some(p.command) {
        script.hold = None;
        *held = reply;
        return (Vec::new(), script.split);
    }
    let mut out = std::mem::take(held);
    out.extend(reply);
    (out, script.split)
}

fn obey(p: &Packet, controllers: &mut [FakeController]) {
    let Some(c) = controllers.get_mut(p.device as usize) else {
        return;
    };
    let number = |at: usize| u32::from_le_bytes(p.body[at..at + 4].try_into().unwrap());
    match p.command {
        RESIZE => {
            if let Some(z) = c.zones.get_mut(number(0) as usize) {
                z.leds_count = number(4);
            }
            c.leds = c.zones.iter().map(|z| z.leds_count as usize).sum();
        }
        // The size of the packet comes first, then the mode's number.
        MODE => c.active_mode = number(4) as i32,
        _ => {}
    }
}
