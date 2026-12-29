//! The alarms a Sonos system keeps.

use super::{FAVOURITES, Item, PLAYLISTS, describe, tags};
use crate::{Error, Renderer, Result, format_time, parse_time, xml::elements};

const CLOCK: (&str, &str) = ("urn:schemas-upnp-org:service:AlarmClock:1", "/AlarmClock/Control");
/// The address of the sound Sonos itself has for alarms.
pub const CHIME: &str = "x-rincon-buzzer:0";

/// The days an alarm goes off, from Sunday. Without any, it goes off once.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Days(pub [bool; 7]);

impl Days {
    pub const NONE: Self = Self([false; 7]);
    pub const ALL: Self = Self([true; 7]);
    pub const WEEKDAYS: Self = Self([false, true, true, true, true, true, false]);
    pub const WEEKEND: Self = Self([true, false, false, false, false, false, true]);

    fn read(text: &str) -> Option<Self> {
        match text {
            "ONCE" => Some(Self::NONE),
            "DAILY" => Some(Self::ALL),
            "WEEKDAYS" => Some(Self::WEEKDAYS),
            "WEEKENDS" => Some(Self::WEEKEND),
            _ => {
                let mut days = Self::NONE;
                for digit in text.strip_prefix("ON_")?.chars() {
                    *days.0.get_mut(digit.to_digit(10)? as usize)? = true;
                }
                Some(days)
            }
        }
    }

    fn write(self) -> String {
        match self {
            Self::NONE => "ONCE".into(),
            Self::ALL => "DAILY".into(),
            Self::WEEKDAYS => "WEEKDAYS".into(),
            Self::WEEKEND => "WEEKENDS".into(),
            Self(days) => {
                let on = (0..7).filter(|&d| days[d]).map(|d| d.to_string());
                format!("ON_{}", on.collect::<String>())
            }
        }
    }
}

/// Something an alarm can play.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sound {
    /// Empty if it isn't known.
    pub title: String,
    pub uri: String,
    pub metadata: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alarm {
    /// Empty for an alarm that isn't saved yet.
    pub id: String,
    /// In minutes from midnight, by the clock of the speakers.
    pub time: u16,
    /// After how many minutes it stops by itself.
    pub stops_after: Option<u16>,
    pub days: Days,
    pub on: bool,
    /// The speaker it is for.
    pub room: String,
    pub sound: Sound,
    pub play_mode: String,
    pub volume: u8,
    /// Whether the speakers grouped with it at that moment play it too.
    pub with_group: bool,
}

/// Alarms that can't be read are left out.
fn parse(list: &str) -> Result<Vec<Alarm>> {
    let minutes = |text: &str| parse_time(text).and_then(|ms| u16::try_from(ms / 60_000).ok());
    let mut found: Vec<Alarm> = tags(list)?
        .into_iter()
        .filter(|(name, _)| name == "Alarm")
        .filter_map(|(_, mut a)| {
            let mut take = |key: &str| a.remove(key).unwrap_or_default();
            let metadata = take("ProgramMetaData");
            let title = elements(&metadata).unwrap_or_default().into_iter();
            let title = title.filter(|n| n.path.len() == 3).find(|n| n.name() == "title").map(|n| n.text);
            Some(Alarm {
                id: Some(take("ID")).filter(|id| !id.is_empty())?,
                time: minutes(&take("StartTime"))?,
                stops_after: minutes(&take("Duration")),
                days: Days::read(&take("Recurrence"))?,
                on: take("Enabled") == "1",
                room: take("RoomUUID"),
                sound: Sound { title: title.unwrap_or_default(), uri: take("ProgramURI"), metadata },
                play_mode: take("PlayMode"),
                volume: take("Volume").parse().ok()?,
                with_group: take("IncludeLinkedZones") == "1",
            })
        })
        .collect();
    found.sort_by_key(|a| a.time);
    Ok(found)
}

impl Alarm {
    fn arguments(&self) -> Vec<(&'static str, String)> {
        let time = |minutes: u16| {
            let text = format_time(u64::from(minutes) * 60_000);
            // The speaker wants two digits for the hour.
            if text.len() < 8 { format!("0{text}") } else { text }
        };
        vec![
            ("StartLocalTime", time(self.time)),
            ("Duration", self.stops_after.map(time).unwrap_or_default()),
            ("Recurrence", self.days.write()),
            ("Enabled", i32::from(self.on).to_string()),
            ("RoomUUID", self.room.clone()),
            ("ProgramURI", self.sound.uri.clone()),
            ("ProgramMetaData", self.sound.metadata.clone()),
            ("PlayMode", self.play_mode.clone()),
            ("Volume", self.volume.min(100).to_string()),
            ("IncludeLinkedZones", i32::from(self.with_group).to_string()),
        ]
    }
}

impl Renderer {
    /// Every alarm in this speaker's system, by time of day.
    pub fn alarms(&self) -> Result<Vec<Alarm>> {
        let answer = self.send(&self.service_at(CLOCK.0, CLOCK.1)?, "ListAlarms", "", &[])?;
        parse(answer.get("CurrentAlarmList").map_or("", String::as_str))
    }

    /// Saves a new alarm, or changes the one with this id.
    pub fn save_alarm(&self, alarm: &Alarm) -> Result<()> {
        if alarm.time >= 24 * 60 || alarm.stops_after.is_some_and(|m| m == 0 || m >= 24 * 60) {
            return Err(Error::Invalid("the time of the alarm isn't possible".into()));
        }
        let mut args = alarm.arguments();
        let action = if alarm.id.is_empty() {
            "CreateAlarm"
        } else {
            args.insert(0, ("ID", alarm.id.clone()));
            "UpdateAlarm"
        };
        self.send(&self.service_at(CLOCK.0, CLOCK.1)?, action, "", &args).map(drop)
    }

    pub fn delete_alarm(&self, id: &str) -> Result<()> {
        self.send(&self.service_at(CLOCK.0, CLOCK.1)?, "DestroyAlarm", "", &[("ID", id.to_owned())]).map(drop)
    }

    /// Silences the alarm that is playing on this speaker for so many minutes. The speaker refuses if there is none.
    pub fn snooze(&self, minutes: u16) -> Result<()> {
        self.av("SnoozeAlarm", &[("Duration", format_time(u64::from(minutes) * 60_000))]).map(drop)
    }

    /// The favourites and Sonos playlists, which an alarm can play besides the chime.
    pub fn alarm_sounds(&self) -> Result<Vec<Sound>> {
        let mut items: Vec<Item> = Vec::new();
        for place in [FAVOURITES, PLAYLISTS] {
            let mut count = 0;
            loop {
                let (more, total) = self.browse(place, count)?;
                count += more.len();
                let done = more.is_empty() || count >= total;
                items.extend(more);
                if done {
                    break;
                }
            }
        }
        let sound = |item: Item| Sound { metadata: describe(&item), title: item.title, uri: item.uri };
        Ok(items.into_iter().filter(Item::can_play).map(sound).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_round_trip() {
        for text in ["ONCE", "DAILY", "WEEKDAYS", "WEEKENDS", "ON_034"] {
            assert_eq!(Days::read(text).unwrap().write(), text);
        }
        assert_eq!(Days::read("ON_12345"), Some(Days::WEEKDAYS));
        assert_eq!((Days::read("ON_7"), Days::read("NEVER")), (None, None));
    }

    #[test]
    fn alarms_are_read_and_written_the_same() {
        let list = r#"<Alarms><Alarm ID="14" StartTime="21:05:00" Duration="02:00:00" Recurrence="ON_16" Enabled="1"
            RoomUUID="RINCON_1" ProgramURI="x-rincon-buzzer:0" ProgramMetaData="" PlayMode="SHUFFLE" Volume="25"
            IncludeLinkedZones="0"/><Alarm ID="3" StartTime="07:00:00" Duration="" Recurrence="ONCE" Enabled="0"
            RoomUUID="RINCON_2" ProgramURI="x:1" ProgramMetaData="&lt;D&gt;&lt;item&gt;&lt;title&gt;A &amp;amp; B&lt;/title&gt;&lt;/item&gt;&lt;/D&gt;"
            PlayMode="NORMAL" Volume="5" IncludeLinkedZones="1"/><Alarm ID="4" StartTime="x"/></Alarms>"#;
        let found = parse(list).unwrap();
        let [early, late] = found.as_slice() else { panic!("{found:?}") };
        assert_eq!((early.time, early.stops_after, early.on, early.sound.title.as_str()), (420, None, false, "A & B"));
        assert_eq!((late.time, late.stops_after, late.volume), (21 * 60 + 5, Some(120), 25));
        let sent = late.arguments();
        let sent: Vec<&str> = sent.iter().map(|(_, value)| value.as_str()).collect();
        assert_eq!(
            sent,
            ["21:05:00", "02:00:00", "ON_16", "1", "RINCON_1", "x-rincon-buzzer:0", "", "SHUFFLE", "25", "0"]
        );
        assert_eq!(early.arguments()[0].1, "07:00:00");
    }
}
