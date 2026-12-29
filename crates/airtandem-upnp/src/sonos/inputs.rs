//! Sound that comes in by cable: the TV on a soundbar, and line-in.

use crate::{Error, Renderer, Result};

const DEVICE: (&str, &str) = ("urn:schemas-upnp-org:service:DeviceProperties:1", "/DeviceProperties/Control");
const AUDIO_IN: (&str, &str) = ("urn:schemas-upnp-org:service:AudioIn:1", "/AudioIn/Control");
const TV: &str = "x-sonos-htastream:";
const LINE_IN: &str = "x-rincon-stream:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// Only the soundbar itself can play this. Others can join it.
    Tv(TvSound),
    /// With the name it was given. Any speaker in the system can play this.
    LineIn(String),
}

/// What a soundbar gets from the TV now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TvSound {
    /// The TV is off, or not connected.
    NoSignal,
    /// Connected, but silent.
    Silent,
    /// The format, such as `Dolby 5.1`, or empty if it isn't known.
    Format(String),
}

impl TvSound {
    /// Reads the number a soundbar gives. The low half is the encoding. Above that are the
    /// channels: overhead, subwoofer and the rest.
    fn of(code: u32) -> Self {
        let (encoding, overhead, sub, around) = (code & 0xffff, code >> 16 & 0xf, code >> 20 & 0xf, code >> 24);
        let name = match encoding {
            0 | 21 => return Self::NoSignal,
            19 | 20 | 22 => return Self::Silent,
            2 => "PCM",
            7 => return Self::Format("Dolby 2.0".into()),
            18 => return Self::Format("Dolby 5.1".into()),
            56 | 57 => "Dolby",
            58 => "Dolby Digital Plus",
            59 | 61 | 63 => "Dolby Atmos",
            60 => "Dolby TrueHD",
            62 => "Dolby Multichannel PCM",
            64 => "AAC",
            65..=67 => "DTS",
            _ => "",
        };
        Self::Format(match (name, around + sub + overhead, overhead) {
            ("", ..) | (_, 0, _) => name.to_owned(),
            (_, _, 0) => format!("{name} {around}.{sub}"),
            _ => format!("{name} {around}.{sub}.{overhead}"),
        })
    }
}

/// Whether an address is a TV input.
pub fn is_tv(uri: &str) -> bool {
    uri.starts_with(TV)
}

impl Renderer {
    /// The inputs this speaker has.
    pub fn inputs(&self) -> Result<Vec<Input>> {
        let description = self.description()?;
        let has = |kind: &str| description.iter().any(|n| n.name() == "serviceType" && n.text.contains(kind));
        let mut found = Vec::new();
        if has(":HTControl:") {
            found.push(Input::Tv(self.tv_sound()?));
        }
        if has(":AudioIn:") {
            let service = self.service_at(AUDIO_IN.0, AUDIO_IN.1)?;
            let answer = self.send(&service, "GetAudioInputAttributes", "", &[])?;
            found.push(Input::LineIn(answer.get("CurrentName").map(|n| n.trim().to_owned()).unwrap_or_default()));
        }
        Ok(found)
    }

    /// What this soundbar gets from the TV.
    pub fn tv_sound(&self) -> Result<TvSound> {
        let answer = self.send(&self.service_at(DEVICE.0, DEVICE.1)?, "GetZoneInfo", "", &[])?;
        let code = answer.get("HTAudioIn").and_then(|v| v.trim().parse().ok());
        code.map(TvSound::of).ok_or_else(|| Error::Invalid("it didn't say what the TV sends".into()))
    }

    /// Plays the TV on this soundbar's group, of which it must be the coordinator.
    pub fn play_tv(&self) -> Result<()> {
        self.set_uri(&format!("{TV}{}:spdif", self.uuid()), "")?;
        self.play()
    }

    /// Plays the line-in of the speaker with this id on this speaker's group, of which it must be
    /// the coordinator.
    pub fn play_line_in(&self, of: &str) -> Result<()> {
        self.set_uri(&format!("{LINE_IN}{of}"), "")?;
        self.play()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tv_formats_are_named() {
        let format = |name: &str| TvSound::Format(name.into());
        assert_eq!(TvSound::of(0), TvSound::NoSignal);
        assert_eq!(TvSound::of(21), TvSound::NoSignal);
        assert_eq!(TvSound::of(33_554_454), TvSound::Silent);
        assert_eq!(TvSound::of(33_554_434), format("PCM 2.0"));
        assert_eq!(TvSound::of(84_934_713), format("Dolby 5.1"));
        assert_eq!(TvSound::of(118_489_146), format("Dolby Digital Plus 7.1"));
        assert_eq!(TvSound::of(63), format("Dolby Atmos"));
        assert_eq!(TvSound::of((7 << 24) | (1 << 20) | (4 << 16) | 63), format("Dolby Atmos 7.1.4"));
        assert_eq!(TvSound::of(40), format(""));
    }
}
