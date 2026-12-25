//! Playing on other devices: UPnP and DLNA media renderers, which include HEOS, MusicCast and
//! most network speakers and televisions.
//!
//! A renderer plays audio it fetches itself from an address it is given. So [`Relay`] serves the
//! audio from this computer, under an address that can't be guessed and only to that renderer.
//! [`Receiver`] is the other end: it lets other computers play through this one.
//!
//! Everything here is blocking, and only talks to addresses on the local network.

mod didl;
mod error;
#[cfg(any(test, feature = "fake"))]
pub mod fake;
mod receiver;
mod relay;
mod renderer;
pub mod sonos;
mod ssdp;
pub mod xml;

pub use didl::Metadata;
pub use error::{Error, Result};
pub use receiver::{
    AudioStream, Command as ReceiverCommand, Handler as ReceiverHandler, Receiver, Status as ReceiverStatus,
};
pub use relay::{Body, Open, Relay};
pub use renderer::{Position, Renderer, TransportState, format_time, parse_time};
pub use ssdp::discover;

use std::net::IpAddr;

/// Whether this address is one on a home or office network, where players live. Anything else is
/// refused, so a hostile description can't point AirTandem at the internet.
pub fn is_local(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(a) => a.is_private() || a.is_link_local() || a.is_loopback(),
        IpAddr::V6(a) => {
            let first = a.segments()[0];
            a.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
        }
    }
}
