//! Talks to OpenRGB's SDK server, which drives most RGB hardware.

mod client;
mod proto;

pub use client::{is_up, is_up_within, Client, ClientError, ClientEvent, Timeouts};
pub use proto::{parse_controller, Controller, Mode, ProtoError, RawZone};
