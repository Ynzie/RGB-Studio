//! One connection to OpenRGB. A task reads replies and another writes, so
//! sending never waits for the network.

use super::proto::{self, command, Controller, ProtoError};
use crate::effects::Rgb;
use std::collections::VecDeque;
use std::fmt;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{sleep, timeout};

/// Protocol 5's layout changed while OpenRGB 1.0 was being developed, so asking
/// for it risks misreading 1.x data. 4 has everything we use.
const MAX_PROTOCOL: u32 = 4;
/// LED frames that may wait for a server that has stopped reading.
const MAX_QUEUED_FRAMES: usize = 256;
/// How long closing may spend sending what is still queued.
const FLUSH: Duration = Duration::from_secs(1);
const IS_UP_LIMIT: Duration = Duration::from_millis(1500);
/// The version `is_up` names in its hello.
const HELLO_VERSION: u32 = 5;

/// Device and command, which is all a reply says about what it answers.
type Key = (u32, u32);
const VERSION_KEY: Key = (0, command::PROTOCOL_VERSION);

#[derive(Debug, Clone, Copy)]
pub struct Timeouts {
    /// For the connection, and for the version request that follows it.
    pub connect: Duration,
    pub reply: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Timeouts {
            connect: Duration::from_secs(1),
            reply: Duration::from_secs(5),
        }
    }
}

#[derive(Debug)]
pub enum ClientError {
    Io(io::Error),
    Timeout,
    /// The connection is gone.
    Closed,
    Protocol(ProtoError),
    NoSuchMode(usize),
    TooManyLeds(usize),
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            ClientError::Io(e) => write!(f, "{e}"),
            ClientError::Timeout => f.write_str("OpenRGB did not answer in time"),
            ClientError::Closed => f.write_str("not connected to OpenRGB"),
            ClientError::Protocol(e) => write!(f, "{e}"),
            ClientError::NoSuchMode(i) => write!(f, "the device has no mode {i}"),
            ClientError::TooManyLeds(n) => write!(f, "{n} LEDs don't fit in one update"),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<io::Error> for ClientError {
    fn from(e: io::Error) -> Self {
        ClientError::Io(e)
    }
}

impl From<ProtoError> for ClientError {
    fn from(e: ProtoError) -> Self {
        ClientError::Protocol(e)
    }
}

#[derive(Debug)]
pub enum ClientEvent {
    DeviceListUpdated,
    Disconnected(String),
}

struct Outgoing {
    bytes: Vec<u8>,
    led_frame: bool,
}

/// A request on the wire. Once nobody waits for it any more, it stays here to
/// swallow its reply if that turns up late.
struct Pending {
    /// Counts up in the order sent.
    seq: u64,
    key: Key,
    reply: oneshot::Sender<Vec<u8>>,
    /// A version reply has arrived since this was sent.
    version_seen: bool,
    /// After that, a reply that could have been this one's went to a request
    /// already given up on.
    overtaken: bool,
}

struct State {
    /// None once the connection is closed or lost.
    outgoing: Option<mpsc::UnboundedSender<Outgoing>>,
    events: Option<mpsc::UnboundedSender<ClientEvent>>,
    /// In the order sent, which is the order OpenRGB answers in.
    pending: VecDeque<Pending>,
    answers_version: bool,
    next_seq: u64,
}

impl State {
    fn send(&self, bytes: Vec<u8>, led_frame: bool) -> Result<(), ClientError> {
        let outgoing = self.outgoing.as_ref().ok_or(ClientError::Closed)?;
        outgoing
            .send(Outgoing { bytes, led_frame })
            .map_err(|_| ClientError::Closed)
    }

    fn ask(
        &mut self,
        key: Key,
        body: &[u8],
    ) -> Result<(u64, oneshot::Receiver<Vec<u8>>), ClientError> {
        self.send(proto::packet(key.0, key.1, body), false)?;
        let (reply, answer) = oneshot::channel();
        let seq = self.next_seq;
        self.next_seq += 1;
        self.pending.push_back(Pending {
            seq,
            key,
            reply,
            version_seen: false,
            overtaken: false,
        });
        Ok((seq, answer))
    }

    /// Called when a request has timed out. Replies name no request, so one
    /// that OpenRGB dropped can leave every later reply going to the request
    /// before its own, for good. The sign of it: while this one waited, a
    /// version reply arrived and then a reply like the one it wanted, and an
    /// abandoned request took that. A server that is merely slow spends longer
    /// than the limit between the two.
    ///
    /// Only what was sent before is forgotten: this request stays, in case its
    /// reply is still coming. Every request waits equally long, so those still
    /// waiting, and their markers, were sent after it.
    fn resync(&mut self, seq: u64) {
        if self.pending.iter().any(|p| p.seq == seq && p.overtaken) {
            self.pending
                .retain(|p| p.seq >= seq || !p.reply.is_closed());
        }
    }

    fn deliver(&mut self, key: Key, body: Vec<u8>) {
        if key == VERSION_KEY {
            self.answers_version = true;
            for p in &mut self.pending {
                p.version_seen = true;
            }
        }
        let Some(at) = self.pending.iter().position(|p| p.key == key) else {
            return;
        };
        let mut newer = self.pending.split_off(at);
        // Replies come in order, so anything older that was given up on is
        // never going to be answered now.
        self.pending.retain(|p| !p.reply.is_closed());
        let hit = newer.pop_front();
        self.pending.append(&mut newer);
        if let Some(hit) = hit {
            if hit.reply.send(body).is_err() {
                let same = self.pending.iter_mut().filter(|p| p.key == key);
                same.for_each(|p| p.overtaken = p.version_seen);
            }
        }
    }
}

struct Shared {
    state: Mutex<State>,
    queued_frames: AtomicUsize,
    stop: watch::Sender<bool>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        // Nothing can panic while holding it in a way that leaves it half done.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Ends the connection, once. A reason means it was lost, which is news to
    /// the caller; closing it on purpose is not.
    fn shut(&self, lost: Option<String>) {
        let mut state = self.state();
        if state.outgoing.take().is_none() {
            return;
        }
        state.pending.clear();
        if let (Some(events), Some(why)) = (state.events.take(), lost) {
            let _ = events.send(ClientEvent::Disconnected(why));
        }
        drop(state);
        self.stop.send_replace(true);
    }
}

/// Closes the connection when the last clone of the client goes.
struct Handle(Arc<Shared>);

impl Drop for Handle {
    fn drop(&mut self) {
        self.0.shut(None);
    }
}

#[derive(Clone)]
pub struct Client {
    handle: Arc<Handle>,
    protocol: u32,
    reply_timeout: Duration,
}

impl Client {
    pub async fn connect(
        addr: &str,
        name: &str,
    ) -> Result<(Client, mpsc::UnboundedReceiver<ClientEvent>), ClientError> {
        Client::connect_with(addr, name, Timeouts::default()).await
    }

    #[doc(hidden)]
    pub async fn connect_with(
        addr: &str,
        name: &str,
        timeouts: Timeouts,
    ) -> Result<(Client, mpsc::UnboundedReceiver<ClientEvent>), ClientError> {
        let stream = timeout(timeouts.connect, TcpStream::connect(addr))
            .await
            .map_err(|_| ClientError::Timeout)??;
        // Small, frequent frames must not wait to be bundled.
        stream.set_nodelay(true)?;
        let (read, write) = stream.into_split();

        let (outgoing, queue) = mpsc::unbounded_channel();
        let (events, receiver) = mpsc::unbounded_channel();
        let (stop, stopped) = watch::channel(false);
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                outgoing: Some(outgoing),
                events: Some(events),
                pending: VecDeque::new(),
                answers_version: false,
                next_seq: 0,
            }),
            queued_frames: AtomicUsize::new(0),
            stop,
        });
        tokio::spawn(read_task(read, shared.clone(), stopped.clone()));
        tokio::spawn(write_task(write, queue, shared.clone(), stopped));

        let mut client = Client {
            handle: Arc::new(Handle(shared)),
            protocol: MAX_PROTOCOL,
            reply_timeout: timeouts.reply,
        };
        let hello = MAX_PROTOCOL.to_le_bytes();
        match client.request(VERSION_KEY, &hello, timeouts.connect).await {
            Ok(reply) => client.protocol = first_u32(&reply)?.min(MAX_PROTOCOL),
            // Servers too old to say are taken to speak ours.
            Err(ClientError::Timeout) => {}
            Err(e) => return Err(e),
        }
        let mut name = name.as_bytes().to_vec();
        name.push(0);
        client.command(0, command::CLIENT_NAME, &name)?;
        Ok((client, receiver))
    }

    pub fn protocol(&self) -> u32 {
        self.protocol
    }

    pub async fn controller_count(&self) -> Result<u32, ClientError> {
        let key = (0, command::CONTROLLER_COUNT);
        let reply = self.request(key, &[], self.reply_timeout).await?;
        first_u32(&reply)
    }

    pub async fn controller(&self, id: u32) -> Result<Controller, ClientError> {
        let key = (id, command::CONTROLLER_DATA);
        let version = self.protocol.to_le_bytes();
        let reply = self.request(key, &version, self.reply_timeout).await?;
        Ok(proto::parse_controller(&reply, self.protocol)?)
    }

    /// Switches to a mode, sending it back the way the device reports it now.
    pub async fn update_mode(&self, id: u32, mode: usize) -> Result<(), ClientError> {
        let controller = self.controller(id).await?;
        let found = controller
            .modes
            .get(mode)
            .ok_or(ClientError::NoSuchMode(mode))?;
        let body = proto::mode_body(mode as u32, found, self.protocol);
        self.command(id, command::UPDATE_MODE, &body)
    }

    pub fn set_custom_mode(&self, id: u32) -> Result<(), ClientError> {
        self.command(id, command::CUSTOM_MODE, &[])
    }

    pub fn resize_zone(&self, id: u32, zone: i32, size: i32) -> Result<(), ClientError> {
        let body = [zone.to_le_bytes(), size.to_le_bytes()].concat();
        self.command(id, command::RESIZE_ZONE, &body)
    }

    /// Never waits. A frame is quietly dropped if OpenRGB has fallen far behind,
    /// since a newer one will follow.
    pub fn update_leds(&self, id: u32, colors: &[Rgb]) -> Result<(), ClientError> {
        if colors.len() > u16::MAX as usize {
            return Err(ClientError::TooManyLeds(colors.len()));
        }
        let shared = &self.handle.0;
        let state = shared.state();
        if state.outgoing.is_some()
            && shared.queued_frames.load(Ordering::Relaxed) >= MAX_QUEUED_FRAMES
        {
            return Ok(());
        }
        let body = proto::leds_body(colors);
        // Counted before it is queued, so the writer can't uncount it first.
        shared.queued_frames.fetch_add(1, Ordering::Relaxed);
        state.send(proto::packet(id, command::UPDATE_LEDS, &body), true)
    }

    pub fn close(&self) {
        self.handle.0.shut(None);
    }

    fn command(&self, device: u32, command: u32, body: &[u8]) -> Result<(), ClientError> {
        let packet = proto::packet(device, command, body);
        self.handle.0.state().send(packet, false)
    }

    async fn request(
        &self,
        key: Key,
        body: &[u8],
        limit: Duration,
    ) -> Result<Vec<u8>, ClientError> {
        let (seq, answer) = {
            let mut state = self.handle.0.state();
            let abandoned = |p: &Pending| p.key == key && p.reply.is_closed();
            if state.pending.iter().any(abandoned) {
                if state.answers_version {
                    // A late reply to the old request looks just like the one
                    // to this request. A version request in between tells them
                    // apart: its reply arrives after the old, before the new.
                    drop(state.ask(VERSION_KEY, &self.protocol.to_le_bytes())?);
                } else {
                    state.pending.retain(|p| !abandoned(p));
                }
            }
            state.ask(key, body)?
        };
        match timeout(limit, answer).await {
            Ok(reply) => reply.map_err(|_| ClientError::Closed),
            Err(_) => {
                self.handle.0.state().resync(seq);
                Err(ClientError::Timeout)
            }
        }
    }
}

fn first_u32(body: &[u8]) -> Result<u32, ClientError> {
    let bytes = body.get(..4).and_then(|b| b.try_into().ok());
    Ok(u32::from_le_bytes(bytes.ok_or(ProtoError::Truncated)?))
}

async fn read_task(mut read: OwnedReadHalf, shared: Arc<Shared>, mut stop: watch::Receiver<bool>) {
    tokio::select! {
        why = read_packets(&mut read, &shared) => shared.shut(Some(why)),
        _ = stop.wait_for(|stop| *stop) => {}
    }
}

/// Runs until the stream is no use any more, and says why.
async fn read_packets(read: &mut OwnedReadHalf, shared: &Shared) -> String {
    let lost = |e: io::Error| match e.kind() {
        io::ErrorKind::UnexpectedEof => "disconnected".to_string(),
        _ => e.to_string(),
    };
    loop {
        let mut header = [0; proto::HEADER_LEN];
        if let Err(e) = read.read_exact(&mut header).await {
            return lost(e);
        }
        let Some((device, command, len)) = proto::parse_header(&header) else {
            return "bad packet header".into();
        };
        if len > proto::MAX_BODY {
            return format!("packet of {len} bytes is too long");
        }
        let mut body = vec![0; len as usize];
        if let Err(e) = read.read_exact(&mut body).await {
            return lost(e);
        }
        let mut state = shared.state();
        if command == command::DEVICE_LIST_UPDATED {
            if let Some(events) = &state.events {
                let _ = events.send(ClientEvent::DeviceListUpdated);
            }
        } else {
            state.deliver((device, command), body);
        }
    }
}

async fn write_task(
    mut write: OwnedWriteHalf,
    mut queue: mpsc::UnboundedReceiver<Outgoing>,
    shared: Arc<Shared>,
    mut stop: watch::Receiver<bool>,
) {
    // The queue ends when the connection is shut, so this also sends what was
    // left in it, unless OpenRGB isn't taking it.
    let send_all = async {
        while let Some(next) = queue.recv().await {
            write.write_all(&next.bytes).await?;
            if next.led_frame {
                shared.queued_frames.fetch_sub(1, Ordering::Relaxed);
            }
        }
        write.shutdown().await
    };
    let gave_up = async {
        let _ = stop.wait_for(|stop| *stop).await;
        sleep(FLUSH).await;
    };
    tokio::select! {
        sent = send_all => if let Err(e) = sent {
            shared.shut(Some(e.to_string()));
        },
        _ = gave_up => {}
    }
}

/// Whether an OpenRGB server is there. A real hello and a clean close: OpenRGB
/// 1.1 mishandles a connection that is dropped without a word, and the next
/// real connect then fails.
pub async fn is_up(addr: &str) -> bool {
    is_up_within(addr, IS_UP_LIMIT).await
}

#[doc(hidden)]
pub async fn is_up_within(addr: &str, limit: Duration) -> bool {
    let Ok(Ok(mut stream)) = timeout(limit, TcpStream::connect(addr)).await else {
        return false;
    };
    let hello = proto::packet(0, command::PROTOCOL_VERSION, &HELLO_VERSION.to_le_bytes());
    if stream.write_all(&hello).await.is_err() {
        return false;
    }
    let mut reply = [0; 64];
    let up = match timeout(limit, stream.read(&mut reply)).await {
        Ok(read) => matches!(read, Ok(n) if n > 0),
        // Connected but silent still counts.
        Err(_) => true,
    };
    let _ = stream.shutdown().await;
    up
}
