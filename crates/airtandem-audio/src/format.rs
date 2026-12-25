//! The one format audio travels in, and turning it into a WAV stream.

use std::io::{self, Read};

use crate::hub::Tap;

/// Every source is converted to this rate, which AirPlay also uses.
pub const SAMPLE_RATE: u32 = 44_100;
/// Left and right, interleaved.
pub const CHANNELS: usize = 2;

/// A WAV header for 16-bit stereo audio of no fixed length. The sizes are the largest a WAV can
/// hold, which players treat as "keep reading".
pub fn wav_header() -> [u8; 44] {
    let channels = CHANNELS as u16;
    let bits: u16 = 16;
    let block = channels * bits / 8;
    let data_size = u32::MAX - 36;
    let mut header = [0u8; 44];
    let mut at = 0;
    let mut put = |bytes: &[u8]| {
        header[at..at + bytes.len()].copy_from_slice(bytes);
        at += bytes.len();
    };
    put(b"RIFF");
    put(&u32::MAX.to_le_bytes());
    put(b"WAVEfmt ");
    put(&16u32.to_le_bytes());
    put(&1u16.to_le_bytes());
    put(&channels.to_le_bytes());
    put(&SAMPLE_RATE.to_le_bytes());
    put(&(SAMPLE_RATE * u32::from(block)).to_le_bytes());
    put(&block.to_le_bytes());
    put(&bits.to_le_bytes());
    put(b"data");
    put(&data_size.to_le_bytes());
    header
}

/// A sample as 16 bits, clipped.
pub fn to_i16(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16
}

/// Reads a tap as a never-ending WAV file, for speakers that fetch audio over HTTP.
pub struct WavStream {
    tap: Tap,
    header: Option<[u8; 44]>,
    samples: Vec<f32>,
    pending: Vec<u8>,
    sent: usize,
}

impl WavStream {
    pub fn new(tap: Tap) -> Self {
        Self { tap, header: Some(wav_header()), samples: vec![0.0; 4096], pending: Vec::new(), sent: 0 }
    }
}

impl Read for WavStream {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if let Some(header) = self.header.take() {
            self.pending.extend_from_slice(&header);
        }
        if self.sent >= self.pending.len() {
            self.pending.clear();
            self.sent = 0;
            let Some(count) = self.tap.read_paced(&mut self.samples) else {
                return Ok(0);
            };
            for sample in &self.samples[..count] {
                self.pending.extend_from_slice(&to_i16(*sample).to_le_bytes());
            }
        }
        let count = (self.pending.len() - self.sent).min(out.len());
        out[..count].copy_from_slice(&self.pending[self.sent..self.sent + count]);
        self.sent += count;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::Hub;

    #[test]
    fn the_header_describes_16_bit_stereo() {
        let header = wav_header();
        assert_eq!(&header[..4], b"RIFF");
        assert_eq!(&header[8..16], b"WAVEfmt ");
        assert_eq!(u16::from_le_bytes([header[22], header[23]]), 2);
        assert_eq!(u32::from_le_bytes([header[24], header[25], header[26], header[27]]), 44_100);
        assert_eq!(u16::from_le_bytes([header[34], header[35]]), 16);
        assert_eq!(&header[36..40], b"data");
    }

    #[test]
    fn samples_are_clipped() {
        assert_eq!(to_i16(2.0), i16::MAX);
        assert_eq!(to_i16(-2.0), -i16::MAX);
        assert_eq!(to_i16(0.0), 0);
    }

    #[test]
    fn the_stream_starts_with_the_header_then_audio() {
        let hub = Hub::new();
        let mut stream = WavStream::new(hub.tap(0));
        hub.push(&[1.0, -1.0]);
        let mut out = [0u8; 48];
        let mut got = 0;
        while got < 48 {
            got += stream.read(&mut out[got..]).unwrap();
        }
        assert_eq!(&out[..4], b"RIFF");
        assert_eq!(i16::from_le_bytes([out[44], out[45]]), i16::MAX);
        assert_eq!(i16::from_le_bytes([out[46], out[47]]), -i16::MAX);
    }
}
