//! Playing a tap through a sound device on this computer, such as speakers or Bluetooth
//! headphones.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};

use windows::Win32::{
    Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
    Media::Audio::{
        AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
        AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioClient, IAudioRenderClient,
    },
    System::{
        Com::CLSCTX_ALL,
        Threading::{CreateEventW, WaitForSingleObject},
    },
};

use super::{Com, HNS_PER_MS, describe, devices, float_format};
use crate::{format::CHANNELS, hub::Tap};

/// Plays to a local device until dropped.
pub struct LocalOutput {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// A volume from 0.0 to 1.0, shared with the playing thread.
#[derive(Clone, Default)]
pub struct Gain(Arc<AtomicU32>);

impl Gain {
    pub fn new(volume: f32) -> Self {
        Self(Arc::new(AtomicU32::new(volume.clamp(0.0, 1.0).to_bits())))
    }

    pub fn set(&self, volume: f32) {
        self.0.store(volume.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
}

struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and still open.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn run(
    device: Option<&str>,
    mut tap: Tap,
    gain: &Gain,
    delay_ms: u64,
    stop: &AtomicBool,
    started: &mpsc::Sender<Result<(), String>>,
) {
    let _com = Com::init();
    let setup = || -> windows_core::Result<(IAudioClient, IAudioRenderClient, Event, u32)> {
        let device = devices::device(device, devices::Direction::Output)?;
        let format = float_format();
        // SAFETY: COM calls on objects held here; the format and event outlive their use.
        unsafe {
            let client = device.Activate::<IAudioClient>(CLSCTX_ALL, None)?;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                100 * HNS_PER_MS,
                0,
                &format,
                None,
            )?;
            let event = Event(CreateEventW(None, false, false, None)?);
            client.SetEventHandle(event.0)?;
            let render = client.GetService::<IAudioRenderClient>()?;
            let size = client.GetBufferSize()?;
            client.Start()?;
            Ok((client, render, event, size))
        }
    };
    let (client, render, event, size) = match setup() {
        Ok(parts) => {
            let _ = started.send(Ok(()));
            parts
        }
        Err(error) => {
            let _ = started.send(Err(describe(&error)));
            return;
        }
    };
    let mut samples = vec![0.0f32; size as usize * CHANNELS];
    while !stop.load(Ordering::Acquire) {
        // SAFETY: waiting on our own event.
        let asked = unsafe { WaitForSingleObject(event.0, 200) } == WAIT_OBJECT_0;
        // The device's clock and the source's drift apart a little; never let the gap build up.
        if tap.queued_ms() > delay_ms + 400 {
            tap.trim_to(delay_ms + 100);
        }
        // SAFETY: writes exactly the frames GetBuffer gave room for, then releases them.
        let written = unsafe {
            // A device that has gone may never signal the event again, but this fails.
            let padding = match client.GetCurrentPadding() {
                Ok(padding) => padding,
                Err(error) => {
                    tracing::warn!(error = %describe(&error), "a local device stopped taking audio");
                    break;
                }
            };
            let frames = size.saturating_sub(padding);
            if !asked || frames == 0 {
                continue;
            }
            let wanted = frames as usize * CHANNELS;
            let got = tap.take(&mut samples[..wanted]);
            samples[got..wanted].fill(0.0);
            let volume = gain.get();
            for sample in &mut samples[..wanted] {
                *sample *= volume;
            }
            match render.GetBuffer(frames) {
                Ok(buffer) => {
                    std::ptr::copy_nonoverlapping(samples.as_ptr(), buffer.cast::<f32>(), wanted);
                    render.ReleaseBuffer(frames, 0).is_ok()
                }
                Err(_) => false,
            }
        };
        if !written {
            tracing::warn!("a local device stopped taking audio");
            break;
        }
    }
    // SAFETY: stopping a started client.
    let _ = unsafe { client.Stop() };
}

impl LocalOutput {
    /// Starts playing `tap` to a device, or the default one, and returns once it is playing or
    /// has failed. `delay_ms` is the delay the tap was made with.
    pub fn start(device: Option<String>, tap: Tap, gain: Gain, delay_ms: u32) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let (started, result) = mpsc::channel();
        let stopping = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("local-output".into())
            .spawn(move || run(device.as_deref(), tap, &gain, u64::from(delay_ms), &stopping, &started))
            .map_err(|e| e.to_string())?;
        match result.recv() {
            Ok(Ok(())) => Ok(Self { stop, thread: Some(thread) }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => Err("the device stopped unexpectedly".into()),
        }
    }

    /// Whether it's still playing. It ends by itself if the device is unplugged or turned off.
    pub fn is_playing(&self) -> bool {
        self.thread.as_ref().is_some_and(|thread| !thread.is_finished())
    }
}

impl Drop for LocalOutput {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
