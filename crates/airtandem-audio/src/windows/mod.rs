//! WASAPI: finding devices and apps, capturing them, and playing to local devices.

mod capture;
mod devices;
mod nowplaying;
mod quiet;
mod render;
mod sessions;

pub use capture::{Capture, Source};
pub use devices::{Device, Direction, devices};
pub use nowplaying::{MediaCommand, NowPlaying, control, from_title, now_playing, system_now_playing};
pub use quiet::{Quiet, Scope, heal, screen_reader};
pub use render::{Gain, LocalOutput};
pub use sessions::{AudioApp, apps};

use windows::Win32::{
    Media::{Audio::WAVEFORMATEX, Multimedia::WAVE_FORMAT_IEEE_FLOAT},
    System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
};

use crate::format::{CHANNELS, SAMPLE_RATE};

/// 100-nanosecond units, as WASAPI counts time.
const HNS_PER_MS: i64 = 10_000;

/// COM for the life of the thread that holds this.
pub(crate) struct Com(bool);

impl Com {
    pub(crate) fn init() -> Self {
        // SAFETY: called once on this thread; undone in Drop on the same thread.
        let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self(result.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful CoInitializeEx above.
            unsafe { CoUninitialize() };
        }
    }
}

/// 32-bit float stereo at our rate. Windows converts to and from it for us.
pub(crate) fn float_format() -> WAVEFORMATEX {
    let block = (CHANNELS * 4) as u16;
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
        nChannels: CHANNELS as u16,
        nSamplesPerSec: SAMPLE_RATE,
        nAvgBytesPerSec: SAMPLE_RATE * u32::from(block),
        nBlockAlign: block,
        wBitsPerSample: 32,
        cbSize: 0,
    }
}

/// A short, readable reason for a failed call.
pub(crate) fn describe(error: &windows_core::Error) -> String {
    let message = error.message();
    if message.trim().is_empty() { format!("error {:#010x}", error.code().0) } else { message.trim().to_owned() }
}
