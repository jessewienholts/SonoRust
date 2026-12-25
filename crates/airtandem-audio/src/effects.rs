//! The sound adjustments applied to the source before any speaker gets it: a ten-band equaliser
//! and the balance between left and right.

use crate::format::{CHANNELS, SAMPLE_RATE};

/// The middle of each equaliser band, in hertz, an octave apart.
pub const BANDS: [u32; 10] = [31, 62, 125, 250, 500, 1_000, 2_000, 4_000, 8_000, 16_000];
/// The most a band can be raised or lowered, in decibels.
pub const MAX_GAIN_DB: i8 = 12;
/// A band's width: about an octave.
const Q: f32 = 1.41;

/// What the user has set. All zero leaves the sound untouched.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Adjustments {
    /// Each band's gain, in decibels, from -12 to 12.
    pub gains: [i8; BANDS.len()],
    /// From -100, left only, to 100, right only.
    pub balance: i8,
}

impl Adjustments {
    pub fn is_flat(&self) -> bool {
        *self == Self::default()
    }
}

/// One band's filter, a peaking equaliser from Robert Bristow-Johnson's cookbook.
#[derive(Clone, Copy, Default)]
struct Band {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    /// Each channel's memory of the last samples.
    state: [[f32; 2]; CHANNELS],
}

impl Band {
    fn new(centre: u32, gain_db: i8) -> Self {
        let a = 10f32.powf(f32::from(gain_db) / 40.0);
        let w0 = 2.0 * std::f32::consts::PI * centre as f32 / SAMPLE_RATE as f32;
        let alpha = w0.sin() / (2.0 * Q);
        let cos = w0.cos();
        let a0 = 1.0 + alpha / a;
        Self {
            b0: (1.0 + alpha * a) / a0,
            b1: -2.0 * cos / a0,
            b2: (1.0 - alpha * a) / a0,
            a1: -2.0 * cos / a0,
            a2: (1.0 - alpha / a) / a0,
            state: [[0.0; 2]; CHANNELS],
        }
    }

    fn process(&mut self, channel: usize, x: f32) -> f32 {
        let [z1, z2] = &mut self.state[channel];
        let y = self.b0 * x + *z1;
        *z1 = self.b1 * x - self.a1 * y + *z2;
        *z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// Applies [`Adjustments`] to interleaved stereo samples as they pass.
#[derive(Default)]
pub struct Effects {
    adjustments: Adjustments,
    /// Only the bands that aren't flat.
    bands: Vec<Band>,
}

impl Effects {
    pub fn set(&mut self, adjustments: Adjustments) {
        if adjustments == self.adjustments {
            return;
        }
        self.adjustments = adjustments;
        self.bands = BANDS
            .iter()
            .zip(adjustments.gains)
            .filter(|(_, gain)| *gain != 0)
            .map(|(centre, gain)| Band::new(*centre, gain.clamp(-MAX_GAIN_DB, MAX_GAIN_DB)))
            .collect();
    }

    pub fn is_flat(&self) -> bool {
        self.adjustments.is_flat()
    }

    pub fn apply(&mut self, samples: &mut [f32]) {
        if self.is_flat() {
            return;
        }
        let balance = f32::from(self.adjustments.balance.clamp(-100, 100)) / 100.0;
        let gains = [(1.0 - balance).min(1.0), (1.0 + balance).min(1.0)];
        for frame in samples.as_chunks_mut::<CHANNELS>().0 {
            for (channel, sample) in frame.iter_mut().enumerate() {
                let mut value = *sample;
                for band in &mut self.bands {
                    value = band.process(channel, value);
                }
                // Raised bands can go past full scale, which would wrap around when converted.
                *sample = (value * gains[channel]).clamp(-1.0, 1.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let v = 0.25 * (2.0 * std::f32::consts::PI * hz * i as f32 / SAMPLE_RATE as f32).sin();
                [v, v]
            })
            .collect()
    }

    fn peak(samples: &[f32]) -> f32 {
        // The start is left out, while the filters settle.
        samples[samples.len() / 2..].iter().fold(0.0, |m, s| m.max(s.abs()))
    }

    #[test]
    fn flat_settings_leave_the_sound_alone() {
        let mut effects = Effects::default();
        let mut samples = tone(1000.0, 4410);
        let before = samples.clone();
        effects.apply(&mut samples);
        assert_eq!(samples, before);
    }

    #[test]
    fn a_raised_band_is_louder_and_a_lowered_one_quieter() {
        let mut gains = [0; 10];
        gains[5] = 12;
        let mut effects = Effects::default();
        effects.set(Adjustments { gains, balance: 0 });
        let mut samples = tone(1000.0, 8820);
        effects.apply(&mut samples);
        assert!(peak(&samples) > 0.9, "{}", peak(&samples));

        gains[5] = -12;
        let mut effects = Effects::default();
        effects.set(Adjustments { gains, balance: 0 });
        let mut samples = tone(1000.0, 8820);
        effects.apply(&mut samples);
        assert!(peak(&samples) < 0.07, "{}", peak(&samples));

        // A band far away barely touches it.
        let mut gains = [0; 10];
        gains[0] = 12;
        let mut effects = Effects::default();
        effects.set(Adjustments { gains, balance: 0 });
        let mut samples = tone(8000.0, 8820);
        effects.apply(&mut samples);
        assert!((peak(&samples) - 0.25).abs() < 0.02, "{}", peak(&samples));
    }

    #[test]
    fn balance_turns_one_side_down() {
        let mut effects = Effects::default();
        effects.set(Adjustments { gains: [0; 10], balance: 50 });
        let mut samples = vec![0.5, 0.5];
        effects.apply(&mut samples);
        assert_eq!(samples, vec![0.25, 0.5]);
        effects.set(Adjustments { gains: [0; 10], balance: -100 });
        let mut samples = vec![0.5, 0.5];
        effects.apply(&mut samples);
        assert_eq!(samples, vec![0.5, 0.0]);
    }
}
