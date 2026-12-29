//! Settings of one speaker: its sound, a soundbar with its sub and surrounds, line-in and the box itself.
//!
//! Most speakers answer questions about a sub or height channel they don't have, so what to offer
//! follows from the speaker's description and what it's bonded with, not from what it answers.

use super::{DEVICE, RENDERING, TOPOLOGY, tags};
use crate::{Error, Renderer, Result, xml::Node};

const TV_CONTROL: (&str, &str) = ("urn:schemas-upnp-org:service:HTControl:1", "/HTControl/Control");
const AUDIO_IN: (&str, &str) = ("urn:schemas-upnp-org:service:AudioIn:1", "/AudioIn/Control");
const ZERO: &str = "<InstanceID>0</InstanceID>";
/// The soundbars with a level for speech enhancement besides the switch.
const SPEECH_LEVELS: [&str; 2] = ["S45", "S59"];

/// Something plugged into a speaker, which can start playing by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Input {
    Tv,
    LineIn,
}

impl Input {
    fn name(self) -> &'static str {
        match self {
            Self::Tv => "TV",
            Self::LineIn => "Line",
        }
    }
}

/// Settings of one speaker. On and off are 1 and 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Setting {
    Bass,
    Treble,
    /// Below zero is more to the left.
    Balance,
    Loudness,
    /// Whether the tuning made for the room is used.
    Trueplay,
    /// How loud 100 is, as a percentage.
    VolumeLimit,
    /// Leaves the volume to the amplifier behind it.
    FixedVolume,
    NightMode,
    SpeechEnhancement,
    SpeechLevel,
    Height,
    /// Holds back the TV's sound to match the picture.
    TvDelay,
    /// Passes on what the remote sends to a TV the soundbar is in front of.
    RemoteRepeater,
    /// Whether the light blinks when the remote is used.
    RemoteLight,
    Sub,
    SubLevel,
    /// Turns the sub's phase around. Trueplay takes care of it when that's on.
    SubPhase,
    /// In Hz.
    SubCrossover,
    Surrounds,
    SurroundTvLevel,
    SurroundMusicLevel,
    /// Whether the surrounds play music as loud as the front, and not only the ambience.
    SurroundFull,
    /// 0 is far away, 1 in between and 2 near.
    LeftSurroundDistance,
    /// As [`Self::LeftSurroundDistance`].
    RightSurroundDistance,
    LineInLevel,
    /// Whether playing starts when there's sound.
    Autoplay(Input),
    /// Whether the rest of the group plays along then.
    AutoplayGroup(Input),
    /// Whether [`Self::AutoplayVolume`] is used then.
    AutoplayOwnVolume(Input),
    AutoplayVolume(Input),
    StatusLight,
    ButtonLock,
}

impl Setting {
    /// The least and most it can be, or `None` if it's a switch.
    pub fn range(self) -> Option<(i32, i32)> {
        match self {
            Self::Bass | Self::Treble | Self::Height => Some((-10, 10)),
            Self::Balance => Some((-100, 100)),
            Self::VolumeLimit => Some((1, 100)),
            Self::SpeechLevel => Some((0, 4)),
            Self::TvDelay => Some((0, 5)),
            Self::SubLevel | Self::SurroundTvLevel | Self::SurroundMusicLevel => Some((-15, 15)),
            Self::SubCrossover => Some((50, 110)),
            Self::LeftSurroundDistance | Self::RightSurroundDistance => Some((0, 2)),
            Self::LineInLevel => Some((0, 12)),
            Self::AutoplayVolume(_) => Some((0, 100)),
            _ => None,
        }
    }

    /// The name of those that are read and written the same way.
    fn eq_type(self, speaker: Option<&Abilities>) -> Option<&'static str> {
        Some(match self {
            Self::VolumeLimit => "VolumeScalingFactor",
            Self::NightMode => "NightMode",
            Self::SpeechEnhancement if speaker.is_some_and(|s| s.speech_levels) => "SpeechEnhanceEnabled",
            Self::SpeechEnhancement | Self::SpeechLevel => "DialogLevel",
            Self::Height => "HeightChannelLevel",
            Self::TvDelay => "AudioDelay",
            Self::Sub => "SubEnable",
            Self::SubLevel => "SubGain",
            Self::SubPhase => "SubPolarity",
            Self::SubCrossover => "SubCrossover",
            Self::Surrounds => "SurroundEnable",
            Self::SurroundTvLevel => "SurroundLevel",
            Self::SurroundMusicLevel => "MusicSurroundLevel",
            Self::SurroundFull => "SurroundMode",
            Self::LeftSurroundDistance => "AudioDelayLeftRear",
            Self::RightSurroundDistance => "AudioDelayRightRear",
            _ => return None,
        })
    }
}

/// What a speaker has, as far as its settings go.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Abilities {
    tv: bool,
    tv_control: bool,
    height: bool,
    balance: bool,
    speech_levels: bool,
    sub: bool,
    crossover: bool,
    surrounds: bool,
    line_in: bool,
}

impl Abilities {
    /// `channels` says which speakers it's bonded with, such as `A:LF,RF;B:SW`.
    fn new(description: &[Node], channels: &str) -> Self {
        let top = |name: &str| {
            let node = description.iter().find(|n| n.path.len() == 3 && n.name() == name);
            node.map(|n| n.text.trim()).unwrap_or_default()
        };
        let has = |word: &str, bit: u32| {
            top(word)
                .strip_prefix("0x")
                .and_then(|value| u32::from_str_radix(value, 16).ok())
                .is_some_and(|value| value & bit != 0)
        };
        let service = |kind: &str| description.iter().any(|n| n.name() == "serviceType" && n.text.contains(kind));
        let plays = |channel: &str| {
            channels.split(';').filter_map(|c| c.split_once(':')).any(|(_, c)| c.split(',').any(|c| c == channel))
        };
        // A pair says `LF,LF` and `RF,RF`, each on a speaker of its own.
        let pair = channels.split(';').any(|c| c.ends_with(":LF,LF"));
        let tv = has("feature2", 0x20_0000);
        Self {
            tv,
            tv_control: service(":HTControl:"),
            height: has("feature3", 0x10_0000),
            balance: has("feature3", 0x20) || pair,
            speech_levels: SPEECH_LEVELS.contains(&top("modelNumber")),
            sub: has("feature1", 0x400_0000) || plays("SW"),
            crossover: has("feature3", 0x10),
            surrounds: tv && (plays("LR") || plays("RR")),
            line_in: service(":AudioIn:"),
        }
    }

    /// The settings to look for, in the order to show them.
    fn settings(&self) -> Vec<Setting> {
        use Setting::*;
        let autoplay = |input| [Autoplay(input), AutoplayGroup(input), AutoplayOwnVolume(input), AutoplayVolume(input)];
        let mut found = vec![Bass, Treble];
        let mut add = |wanted: bool, settings: &[Setting]| {
            if wanted {
                found.extend_from_slice(settings);
            }
        };
        add(self.balance, &[Balance]);
        add(true, &[Loudness, Trueplay, VolumeLimit, FixedVolume]);
        add(self.tv, &[NightMode, SpeechEnhancement]);
        add(self.tv && self.speech_levels, &[SpeechLevel]);
        add(self.tv && self.height, &[Height]);
        add(self.tv, &[TvDelay]);
        add(self.tv, &autoplay(Input::Tv));
        add(self.tv_control, &[RemoteRepeater, RemoteLight]);
        add(self.sub, &[Sub, SubLevel, SubPhase]);
        add(self.sub && self.crossover, &[SubCrossover]);
        add(
            self.surrounds,
            &[
                Surrounds,
                SurroundTvLevel,
                SurroundMusicLevel,
                SurroundFull,
                LeftSurroundDistance,
                RightSurroundDistance,
            ],
        );
        add(self.line_in, &[LineInLevel]);
        add(self.line_in, &autoplay(Input::LineIn));
        add(true, &[StatusLight, ButtonLock]);
        found
    }
}

/// The volumes of the left and right channel for a balance.
fn channels(balance: i32) -> (i32, i32) {
    let balance = balance.clamp(-100, 100);
    (100 - balance.max(0), 100 + balance.min(0))
}

impl Renderer {
    fn abilities(&self) -> Result<Abilities> {
        let answer = self.send(&self.service_at(TOPOLOGY.0, TOPOLOGY.1)?, "GetZoneGroupState", "", &[])?;
        let mut channels = String::new();
        for (name, attributes) in tags(answer.get("ZoneGroupState").map_or("", String::as_str))? {
            if name == "ZoneGroupMember" && attributes.get("UUID").is_some_and(|id| id == self.uuid()) {
                for map in ["ChannelMapSet", "HTSatChanMapSet"] {
                    channels = format!("{channels};{}", attributes.get(map).map_or("", String::as_str));
                }
            }
        }
        Ok(Abilities::new(&self.description()?, &channels))
    }

    /// Every setting this speaker has, as it is now.
    pub fn settings(&self) -> Result<Vec<(Setting, i32)>> {
        let speaker = self.abilities()?;
        let found = speaker.settings().into_iter();
        Ok(found.filter_map(|s| Some((s, self.setting(s, &speaker).ok()??))).collect())
    }

    /// A setting as it is now, or `None` if this speaker can't use it.
    fn setting(&self, setting: Setting, speaker: &Abilities) -> Result<Option<i32>> {
        let ask = |place: (&str, &str), action: &str, instance: &str, args: &[(&str, &str)], field: &str| {
            let args: Vec<(&str, String)> = args.iter().map(|(name, value)| (*name, (*value).to_owned())).collect();
            let mut answer = self.send(&self.service_at(place.0, place.1)?, action, instance, &args)?;
            answer.remove(field).ok_or_else(|| Error::Invalid("it didn't give the setting".into()))
        };
        let volume = |channel: &str| -> Result<i32> {
            number(&ask(RENDERING, "GetVolume", ZERO, &[("Channel", channel)], "CurrentVolume")?)
        };
        if let Some(name) = setting.eq_type(Some(speaker)) {
            let value = number(&ask(RENDERING, "GetEQ", ZERO, &[("EQType", name)], "CurrentValue")?)?;
            // Without a level of its own, speech enhancement is just on or off.
            let switch = setting.range().is_none();
            return Ok(Some(if switch { i32::from(value != 0) } else { value }));
        }
        let text = match setting {
            Setting::Bass => ask(RENDERING, "GetBass", ZERO, &[], "CurrentBass"),
            Setting::Treble => ask(RENDERING, "GetTreble", ZERO, &[], "CurrentTreble"),
            Setting::Loudness => ask(RENDERING, "GetLoudness", ZERO, &[("Channel", "Master")], "CurrentLoudness"),
            Setting::Balance => return Ok(Some(volume("RF")? - volume("LF")?)),
            Setting::Trueplay => {
                let action = "GetRoomCalibrationStatus";
                if number(&ask(RENDERING, action, ZERO, &[], "RoomCalibrationAvailable")?)? == 0 {
                    return Ok(None);
                }
                ask(RENDERING, action, ZERO, &[], "RoomCalibrationEnabled")
            }
            Setting::FixedVolume => {
                if number(&ask(RENDERING, "GetSupportsOutputFixed", ZERO, &[], "CurrentSupportsFixed")?)? == 0 {
                    return Ok(None);
                }
                ask(RENDERING, "GetOutputFixed", ZERO, &[], "CurrentFixed")
            }
            Setting::RemoteRepeater => ask(TV_CONTROL, "GetIRRepeaterState", "", &[], "CurrentIRRepeaterState"),
            Setting::RemoteLight => ask(TV_CONTROL, "GetLEDFeedbackState", "", &[], "LEDFeedbackState"),
            Setting::LineInLevel => ask(AUDIO_IN, "GetLineInLevel", "", &[], "CurrentLeftLineInLevel"),
            Setting::Autoplay(input) => {
                let room = ask(DEVICE, "GetAutoplayRoomUUID", "", &[("Source", input.name())], "RoomUUID")?;
                return Ok(Some(i32::from(!room.is_empty())));
            }
            Setting::AutoplayGroup(input) => {
                ask(DEVICE, "GetAutoplayLinkedZones", "", &[("Source", input.name())], "IncludeLinkedZones")
            }
            Setting::AutoplayOwnVolume(input) => {
                ask(DEVICE, "GetUseAutoplayVolume", "", &[("Source", input.name())], "UseVolume")
            }
            Setting::AutoplayVolume(input) => {
                ask(DEVICE, "GetAutoplayVolume", "", &[("Source", input.name())], "CurrentVolume")
            }
            Setting::StatusLight => ask(DEVICE, "GetLEDState", "", &[], "CurrentLEDState"),
            Setting::ButtonLock => ask(DEVICE, "GetButtonLockState", "", &[], "CurrentButtonLockState"),
            _ => return Err(Error::Invalid("an unknown setting".into())),
        }?;
        match text.trim() {
            "On" => Ok(Some(1)),
            "Off" => Ok(Some(0)),
            // Not switched off, but not there to switch on either.
            "Disabled" => Ok(None),
            value => number(value).map(Some),
        }
    }

    pub fn change_setting(&self, setting: Setting, value: i32) -> Result<()> {
        let value = setting.range().map_or(value, |(least, most)| value.clamp(least, most));
        let number = value.to_string();
        let state = (if value == 0 { "Off" } else { "On" }).to_owned();
        let tell = |place: (&str, &str), action: &str, instance: &str, args: &[(&str, String)]| {
            self.send(&self.service_at(place.0, place.1)?, action, instance, args).map(drop)
        };
        if setting.eq_type(None).is_some() {
            // Which of the two switches speech enhancement has depends on the model.
            let speaker = if setting == Setting::SpeechEnhancement { Some(self.abilities()?) } else { None };
            let name = setting.eq_type(speaker.as_ref()).unwrap_or_default().to_owned();
            return tell(RENDERING, "SetEQ", ZERO, &[("EQType", name), ("DesiredValue", number)]);
        }
        let source = |input: Input| ("Source", input.name().to_owned());
        match setting {
            Setting::Bass => tell(RENDERING, "SetBass", ZERO, &[("DesiredBass", number)]),
            Setting::Treble => tell(RENDERING, "SetTreble", ZERO, &[("DesiredTreble", number)]),
            Setting::Loudness => {
                let args = [("Channel", "Master".to_owned()), ("DesiredLoudness", number)];
                tell(RENDERING, "SetLoudness", ZERO, &args)
            }
            Setting::Balance => {
                let (left, right) = channels(value);
                for (channel, volume) in [("LF", left), ("RF", right)] {
                    let args = [("Channel", channel.to_owned()), ("DesiredVolume", volume.to_string())];
                    tell(RENDERING, "SetVolume", ZERO, &args)?;
                }
                Ok(())
            }
            Setting::Trueplay => {
                tell(RENDERING, "SetRoomCalibrationStatus", ZERO, &[("RoomCalibrationEnabled", number)])
            }
            Setting::FixedVolume => tell(RENDERING, "SetOutputFixed", ZERO, &[("DesiredFixed", number)]),
            Setting::RemoteRepeater => tell(TV_CONTROL, "SetIRRepeaterState", "", &[("DesiredIRRepeaterState", state)]),
            Setting::RemoteLight => tell(TV_CONTROL, "SetLEDFeedbackState", "", &[("LEDFeedbackState", state)]),
            Setting::LineInLevel => {
                let args = [("DesiredLeftLineInLevel", number.clone()), ("DesiredRightLineInLevel", number)];
                tell(AUDIO_IN, "SetLineInLevel", "", &args)
            }
            Setting::Autoplay(input) => {
                let room = if value == 0 { String::new() } else { self.uuid().to_owned() };
                tell(DEVICE, "SetAutoplayRoomUUID", "", &[("RoomUUID", room), source(input)])
            }
            Setting::AutoplayGroup(input) => {
                tell(DEVICE, "SetAutoplayLinkedZones", "", &[("IncludeLinkedZones", number), source(input)])
            }
            Setting::AutoplayOwnVolume(input) => {
                tell(DEVICE, "SetUseAutoplayVolume", "", &[("UseVolume", number), source(input)])
            }
            Setting::AutoplayVolume(input) => {
                tell(DEVICE, "SetAutoplayVolume", "", &[("Volume", number), source(input)])
            }
            Setting::StatusLight => tell(DEVICE, "SetLEDState", "", &[("DesiredLEDState", state)]),
            Setting::ButtonLock => tell(DEVICE, "SetButtonLockState", "", &[("DesiredButtonLockState", state)]),
            _ => Err(Error::Invalid("an unknown setting".into())),
        }
    }

    /// What the line-in is called, such as "Turntable".
    pub fn line_in_name(&self) -> Result<String> {
        Ok(self.line_in()?.0)
    }

    /// The name and icon of the line-in, which can only be changed together.
    fn line_in(&self) -> Result<(String, String)> {
        let service = self.service_at(AUDIO_IN.0, AUDIO_IN.1)?;
        let mut answer = self.send(&service, "GetAudioInputAttributes", "", &[])?;
        let mut take = |field: &str| answer.remove(field).unwrap_or_default();
        Ok((take("CurrentName"), take("CurrentIcon")))
    }

    pub fn set_line_in_name(&self, name: &str) -> Result<()> {
        let args = [("DesiredName", name.to_owned()), ("DesiredIcon", self.line_in()?.1)];
        self.send(&self.service_at(AUDIO_IN.0, AUDIO_IN.1)?, "SetAudioInputAttributes", "", &args).map(drop)
    }
}

fn number(text: &str) -> Result<i32> {
    text.trim().parse().map_err(|_| Error::Invalid("an odd setting".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::elements;

    fn speaker(model: &str, words: [u32; 3], services: &[&str], channels: &str) -> Vec<Setting> {
        let words: String =
            (1..).zip(words).map(|(n, word)| format!("<feature{n}>{word:#010x}</feature{n}>")).collect();
        let services: String = services
            .iter()
            .map(|s| format!("<service><serviceType>urn:schemas-upnp-org:service:{s}:1</serviceType></service>"))
            .collect();
        let xml = format!(
            "<root><device><modelNumber>{model}</modelNumber>{words}<serviceList>{services}</serviceList>\
             </device></root>"
        );
        Abilities::new(&elements(&xml).unwrap(), channels).settings()
    }

    #[test]
    fn a_soundbar_offers_what_is_bonded_to_it() {
        let beam = [0x6000, 0x55a1_8732, 0x85d1_5008];
        let alone = speaker("S31", beam, &["HTControl"], "");
        assert!(alone.contains(&Setting::NightMode) && alone.contains(&Setting::Height));
        assert!(!alone.contains(&Setting::SubLevel) && !alone.contains(&Setting::Surrounds));
        assert!(!alone.contains(&Setting::SpeechLevel));
        let theatre = speaker("S31", beam, &["HTControl"], ";;A:LF,RF;B:SW;C:LR;D:RR");
        assert!(theatre.contains(&Setting::SubLevel) && theatre.contains(&Setting::Surrounds));
        assert!(!theatre.contains(&Setting::SubCrossover) && !theatre.contains(&Setting::Balance));
        assert!(speaker("S45", beam, &[], "").contains(&Setting::SpeechLevel));
    }

    #[test]
    fn other_speakers_offer_no_tv_settings() {
        let one = speaker("S18", [0, 0x05c1_8332, 0x0541_580e], &[], "");
        assert!(!one.contains(&Setting::NightMode) && !one.contains(&Setting::Balance));
        assert!(!one.contains(&Setting::LineInLevel));
        let pair = speaker("S39", [8, 0x07cd_0b12, 0x0f45_480e], &["AudioIn"], "A:LF,LF;B:RF,RF;");
        assert!(pair.contains(&Setting::Balance) && pair.contains(&Setting::LineInLevel));
        assert!(speaker("ZP90", [0x31_0001, 0x6172, 0xb_3021], &[], "").contains(&Setting::Balance));
    }

    #[test]
    fn balance_turns_down_one_side() {
        assert_eq!([-100, -30, 0, 30, 100].map(channels), [(100, 0), (100, 70), (100, 100), (70, 100), (0, 100)]);
        for balance in [-100, -30, 0, 30, 100] {
            let (left, right) = channels(balance);
            assert_eq!(right - left, balance);
        }
    }
}
