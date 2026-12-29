//! How a group plays: muting, repeating, crossfading, fading and the sleep timer.

use super::RENDERING;
use crate::{Error, Renderer, Result, format_time, parse_time};

const GROUP: (&str, &str) =
    ("urn:schemas-upnp-org:service:GroupRenderingControl:1", "/MediaRenderer/GroupRenderingControl/Control");
const ZERO: &str = "<InstanceID>0</InstanceID>";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repeat {
    Off,
    All,
    One,
}

impl Repeat {
    fn of(mode: &str) -> Self {
        match mode {
            "REPEAT_ALL" | "SHUFFLE" => Self::All,
            "REPEAT_ONE" | "SHUFFLE_REPEAT_ONE" => Self::One,
            _ => Self::Off,
        }
    }

    /// The next one, for a key that goes round.
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }
}

/// The play mode with this repeating and the same order.
fn with_repeat(mode: &str, repeat: Repeat) -> &'static str {
    match (mode.starts_with("SHUFFLE"), repeat) {
        (false, Repeat::Off) => "NORMAL",
        (false, Repeat::All) => "REPEAT_ALL",
        (false, Repeat::One) => "REPEAT_ONE",
        (true, Repeat::Off) => "SHUFFLE_NOREPEAT",
        (true, Repeat::All) => "SHUFFLE",
        (true, Repeat::One) => "SHUFFLE_REPEAT_ONE",
    }
}

impl Renderer {
    pub fn is_muted(&self) -> Result<bool> {
        let service = self.service_at(RENDERING.0, RENDERING.1)?;
        let answer = self.send(&service, "GetMute", ZERO, &[("Channel", "Master".to_owned())])?;
        Ok(answer.get("CurrentMute").is_some_and(|v| v.trim() == "1"))
    }

    pub fn set_muted(&self, on: bool) -> Result<()> {
        let args = [("Channel", "Master".to_owned()), ("DesiredMute", i32::from(on).to_string())];
        self.send(&self.service_at(RENDERING.0, RENDERING.1)?, "SetMute", ZERO, &args).map(drop)
    }

    /// Mutes the whole group this speaker leads, or lets it be heard again.
    pub fn set_group_muted(&self, on: bool) -> Result<()> {
        let args = [("DesiredMute", i32::from(on).to_string())];
        self.send(&self.service_at(GROUP.0, GROUP.1)?, "SetGroupMute", ZERO, &args).map(drop)
    }

    /// Goes to a volume gradually, from where it is now.
    pub fn fade_to(&self, volume: u8) -> Result<()> {
        let args = [
            ("Channel", "Master".to_owned()),
            ("RampType", "SLEEP_TIMER_RAMP_TYPE".to_owned()),
            ("DesiredVolume", volume.min(100).to_string()),
            ("ResetVolumeAfter", "0".to_owned()),
            ("ProgramURI", String::new()),
        ];
        self.send(&self.service_at(RENDERING.0, RENDERING.1)?, "RampToVolume", ZERO, &args).map(drop)
    }

    pub fn repeat(&self) -> Result<Repeat> {
        Ok(Repeat::of(&self.play_mode()?))
    }

    /// Changes repeating, and leaves shuffle as it is.
    pub fn set_repeat(&self, repeat: Repeat) -> Result<()> {
        let mode = with_repeat(&self.play_mode()?, repeat);
        self.av("SetPlayMode", &[("NewPlayMode", mode.to_owned())]).map(drop)
    }

    /// Whether one track fades into the next.
    pub fn crossfade(&self) -> Result<bool> {
        Ok(self.av("GetCrossfadeMode", &[])?.get("CrossfadeMode").is_some_and(|v| v.trim() == "1"))
    }

    pub fn set_crossfade(&self, on: bool) -> Result<()> {
        self.av("SetCrossfadeMode", &[("CrossfadeMode", i32::from(on).to_string())]).map(drop)
    }

    /// How long until the sleep timer stops the music, in milliseconds, or `None` if it's off.
    pub fn sleep_timer(&self) -> Result<Option<u64>> {
        let answer = self.av("GetRemainingSleepTimerDuration", &[])?;
        Ok(answer.get("RemainingSleepTimerDuration").and_then(|t| parse_time(t)))
    }

    /// Stops the music after this long, less than a day. `None` turns the timer off.
    pub fn set_sleep_timer(&self, ms: Option<u64>) -> Result<()> {
        if ms.is_some_and(|ms| ms >= 24 * 3_600_000) {
            return Err(Error::Invalid("a sleep timer is less than a day".into()));
        }
        let time = ms.map(format_time).unwrap_or_default();
        self.av("ConfigureSleepTimer", &[("NewSleepTimerDuration", time)]).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeating_keeps_the_order_as_it_was() {
        for mode in ["NORMAL", "SHUFFLE_NOREPEAT"] {
            let mut now = mode;
            for expected in [Repeat::All, Repeat::One, Repeat::Off] {
                now = with_repeat(now, Repeat::of(now).next());
                assert_eq!(Repeat::of(now), expected);
                assert_eq!(now.starts_with("SHUFFLE"), mode.starts_with("SHUFFLE"));
            }
            assert_eq!(now, mode);
        }
    }
}
