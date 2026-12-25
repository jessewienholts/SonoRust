//! Audio for AirTandem: capturing a source on Windows and sharing it with speakers.
//!
//! Everything travels as 32-bit float stereo at [`format::SAMPLE_RATE`]. The source pushes into a
//! [`Hub`], and each speaker reads its own [`Tap`].

pub mod effects;
pub mod format;
mod hub;
#[cfg(windows)]
pub mod windows;

pub use effects::Adjustments;
pub use format::WavStream;
pub use hub::{Hub, Tap, TapCloser};
