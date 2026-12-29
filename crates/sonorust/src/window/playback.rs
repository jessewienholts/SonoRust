//! Hoe het speelt: dempen, herhalen, spoelen, de slaaptimer en alles tegelijk pauzeren.

use std::{thread, time::Instant};

use airtandem_upnp::{Error, Renderer, TransportState, format_time, sonos::Repeat};
use wxdragon::prelude::*;

use super::{Window, background, count};
use crate::{
    lang::{t, tf},
    speakers::explain,
};

/// Een tijd zoals je hem uitspreekt: `3:20`, en alleen met uren als die er zijn.
fn short_time(ms: u64) -> String {
    let text = format_time(ms);
    text.strip_prefix("0:").map_or(text.clone(), |t| t.strip_prefix('0').unwrap_or(t).to_owned())
}

/// Leest `90`, `1:30` of `1:02:03`, in milliseconden. Een los getal is in seconden.
fn read_time(text: &str) -> Option<u64> {
    let parts: Vec<u64> = text.trim().split(':').map(|p| p.trim().parse().ok()).collect::<Option<_>>()?;
    let seconds = match parts.as_slice() {
        [s] => *s,
        [m, s] if *s < 60 => m.checked_mul(60)?.checked_add(*s)?,
        [h, m, s] if *m < 60 && *s < 60 => h.checked_mul(3600)?.checked_add(m * 60 + s)?,
        _ => return None,
    };
    seconds.checked_mul(1000)
}

fn cannot_seek(error: &Error) -> String {
    match error {
        Error::Rejected(..) => {
            t!("spoelen kan niet bij wat er nu speelt", "you can't move around in what is playing now").into()
        }
        error => explain(error),
    }
}

impl Window {
    /// Vraagt iets aan de speaker die de gekozen groep leidt, en zegt wat eruit komt.
    fn ask_lead(&self, work: impl FnOnce(&Renderer) -> Result<String, String> + Send + 'static) {
        let Some(lead) = self.lead() else {
            return;
        };
        if !self.begin() {
            return;
        }
        background(
            move || work(&lead),
            |w, result| {
                w.done();
                w.say(&result.unwrap_or_else(|why| tf!("Dat lukte niet: {why}.", "That didn't work: {why}.")));
            },
        );
    }

    /// Zegt wat er speelt, en als dat een nummer is ook waar het is.
    pub(super) fn tell_now(&self) {
        let rows = self.now_rows();
        let known: Vec<String> = rows.into_iter().filter(|r| !r.ends_with(t!(": niet bekend", ": unknown"))).collect();
        let mut text = format!("{}.", known.join(". "));
        let lead = match self.playing_now().as_slice() {
            [(_, now)] if !now.radio => self.playing_lead(),
            _ => None,
        };
        let Some(lead) = lead else {
            self.say(&text);
            return;
        };
        background(
            move || lead.position().ok(),
            move |w, position| {
                let position = position.and_then(|p| Some((p.position_ms?, p.duration_ms.filter(|&d| d > 0)?)));
                if let Some((at, length)) = position {
                    text += &tf!(" {} van {}.", " {} of {}.", short_time(at), short_time(length));
                }
                w.say(&text);
            },
        );
    }

    /// De leider van de gekozen groep die speelt.
    fn playing_lead(&self) -> Option<Renderer> {
        let state = self.state.borrow();
        let mut chosen = state.speakers.iter().filter(|s| s.playing && state.chosen.iter().any(|c| c == s.id()));
        let lead = &chosen.next()?.coordinator;
        state.speakers.iter().find(|s| s.id() == lead).map(|s| s.device.clone())
    }

    pub(super) fn change_repeat(&self) {
        self.ask_lead(|lead| {
            let repeat = lead.repeat().map_err(|e| explain(&e))?.next();
            lead.set_repeat(repeat).map_err(|e| explain(&e))?;
            Ok(match repeat {
                Repeat::Off => t!("Herhalen uit.", "Repeat off."),
                Repeat::All => t!("Alles herhalen.", "Repeat all."),
                Repeat::One => t!("Dit nummer herhalen.", "Repeat this track."),
            }
            .into())
        });
    }

    pub(super) fn toggle_crossfade(&self) {
        self.ask_lead(|lead| {
            let on = !lead.crossfade().map_err(|e| explain(&e))?;
            lead.set_crossfade(on).map_err(|e| explain(&e))?;
            Ok(if on { t!("Crossfade aan.", "Crossfade on.") } else { t!("Crossfade uit.", "Crossfade off.") }.into())
        });
    }

    /// Spoelt zoveel seconden vooruit, of terug als het minder dan nul is.
    pub(super) fn skip(&self, seconds: i64) {
        self.ask_lead(move |lead| {
            let now = lead.position().map_err(|e| cannot_seek(&e))?;
            let (Some(at), Some(length)) = (now.position_ms, now.duration_ms.filter(|&d| d > 0)) else {
                return Err(cannot_seek(&Error::Rejected(701, String::new())));
            };
            // Voorbij het einde zou de speaker weigeren.
            let to = at.saturating_add_signed(seconds * 1000).min(length.saturating_sub(1000));
            lead.seek(to).map_err(|e| cannot_seek(&e))?;
            Ok(short_time(to))
        });
    }

    pub(super) fn go_to_time(&self) {
        let dialog = TextEntryDialog::builder(
            &self.frame,
            t!("Tijd in minuten en seconden, zoals 1:30:", "Time in minutes and seconds, such as 1:30:"),
            t!("Naar een tijd gaan", "Go to a time"),
        )
        .build();
        if dialog.show_modal() != ID_OK {
            return;
        }
        let Some(to) = read_time(&dialog.get_value().unwrap_or_default()) else {
            self.say(t!("Dit is geen tijd. Typ bijvoorbeeld 1:30.", "This isn't a time. Type 1:30, for example."));
            return;
        };
        self.ask_lead(move |lead| {
            lead.seek(to).map_err(|e| cannot_seek(&e))?;
            Ok(short_time(to))
        });
    }

    pub(super) fn sleep_timer(&self) {
        let Some(lead) = self.lead() else {
            return;
        };
        if !self.begin() {
            return;
        }
        background(
            move || (lead.sleep_timer(), lead),
            |w, (left, lead)| {
                w.done();
                match left {
                    Ok(left) => w.sleep_dialog(lead, left),
                    Err(why) => w.say(&tf!(
                        "De slaaptimer is niet te lezen: {}.",
                        "The sleep timer can't be read: {}.",
                        explain(&why)
                    )),
                }
            },
        );
    }

    fn sleep_dialog(&self, lead: Renderer, left: Option<u64>) {
        // Naar boven afgerond, zodat een lopende timer nooit als 0 in beeld komt.
        let left = left.map_or(0, |ms| ms.div_ceil(60_000)) as i32;
        let question = if left == 0 {
            t!("De slaaptimer staat uit.", "The sleep timer is off.").to_owned()
        } else {
            tf!(
                "De muziek stopt over {}.",
                "The music stops in {}.",
                count(left as usize, t!("minuut", "minute"), t!("minuten", "minutes"))
            )
        };
        let Some(minutes) = self.ask_number(
            t!("Slaaptimer", "Sleep timer"),
            &question,
            t!("&Minuten tot de muziek stopt, 0 is uit", "&Minutes until the music stops, 0 is off"),
            (0, 24 * 60 - 1),
            left,
        ) else {
            return;
        };
        if !self.begin() {
            return;
        }
        background(
            move || lead.set_sleep_timer((minutes > 0).then_some(minutes as u64 * 60_000)),
            move |w, result| {
                w.done();
                w.say(&match result {
                    Ok(()) if minutes == 0 => t!("Slaaptimer uit.", "Sleep timer off.").to_owned(),
                    Ok(()) => tf!(
                        "De muziek stopt over {}.",
                        "The music stops in {}.",
                        count(minutes as usize, t!("minuut", "minute"), t!("minuten", "minutes"))
                    ),
                    Err(why) => {
                        tf!("Slaaptimer niet gewijzigd: {}.", "Sleep timer not changed: {}.", explain(&why))
                    }
                });
            },
        );
    }

    /// Vraagt een getal tussen de grenzen, of `None` na Annuleren.
    fn ask_number(&self, title: &str, text: &str, label: &str, range: (i32, i32), value: i32) -> Option<i32> {
        let dialog = Dialog::builder(&self.frame, title).build();
        let gap = dialog.from_dip_int(6);
        let rows = BoxSizer::builder(Orientation::Vertical).build();
        for text in [text, label] {
            let text = StaticText::builder(&dialog).with_label(text).build();
            rows.add(&text, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, gap);
        }
        let spin = SpinCtrl::builder(&dialog).with_range(range.0, range.1).with_initial_value(value).build();
        spin.set_name(&label.replace('&', ""));
        rows.add(&spin, 0, SizerFlag::Expand | SizerFlag::All, gap);
        let ok = Button::builder(&dialog).with_id(ID_OK).with_label("OK").build();
        let cancel = Button::builder(&dialog).with_id(ID_CANCEL).with_label(t!("Annuleren", "Cancel")).build();
        ok.set_default();
        dialog.set_affirmative_id(ID_OK);
        dialog.set_escape_id(ID_CANCEL);
        let line = BoxSizer::builder(Orientation::Horizontal).build();
        line.add(&ok, 0, SizerFlag::Right, gap);
        line.add(&cancel, 0, SizerFlag::empty(), 0);
        rows.add_sizer(&line, 0, SizerFlag::AlignRight | SizerFlag::All, gap * 2);
        dialog.set_sizer_and_fit(rows, true);
        dialog.centre();
        spin.set_focus();
        let answer = dialog.show_modal();
        let value = spin.value();
        dialog.destroy();
        (answer == ID_OK).then_some(value)
    }

    /// Pauzeert elke groep die speelt, ook als die niet gekozen is.
    pub(super) fn pause_all(&self) {
        let all: Vec<Renderer> = {
            let state = self.state.borrow();
            let leads = state.speakers.iter().filter(|s| s.online && s.coordinator == s.id());
            leads.map(|s| s.device.clone()).collect()
        };
        if !self.begin() {
            return;
        }
        background(
            move || {
                let results: Vec<Result<bool, Error>> = thread::scope(|threads| {
                    let tasks: Vec<_> = all
                        .iter()
                        .map(|lead| {
                            threads.spawn(|| match lead.state()? {
                                // Wat niet te pauzeren is, zoals sommige radio, stopt.
                                TransportState::Playing | TransportState::Transitioning => match lead.pause() {
                                    Err(Error::Rejected(..)) => lead.stop().map(|()| true),
                                    result => result.map(|()| true),
                                },
                                _ => Ok(false),
                            })
                        })
                        .collect();
                    tasks.into_iter().filter_map(|t| t.join().ok()).collect()
                });
                let paused = results.iter().filter(|r| matches!(r, Ok(true))).count();
                (paused, results.into_iter().find_map(Result::err))
            },
            |w, (paused, trouble)| {
                w.done();
                w.say(&match (paused, trouble) {
                    (_, Some(why)) => {
                        tf!("Niet alles is gepauzeerd: {}.", "Not everything was paused: {}.", explain(&why))
                    }
                    (0, None) => t!("Er speelde niets.", "Nothing was playing.").to_owned(),
                    (_, None) => t!("Alles is gepauzeerd.", "Everything is paused.").to_owned(),
                });
                if paused > 0 {
                    w.state.borrow_mut().paused = true;
                }
                w.poll();
            },
        );
    }

    pub(super) fn toggle_mute(&self) {
        let Some(index) = self.selected_speaker() else {
            self.say(t!("Selecteer eerst een speaker.", "Select a speaker first."));
            return;
        };
        let (device, on) = {
            let speaker = &self.state.borrow().speakers[index];
            (speaker.device.clone(), !speaker.muted)
        };
        let ids = vec![device.uuid().to_owned()];
        let message = if on {
            tf!("{} gedempt.", "{} muted.", device.name)
        } else {
            tf!("{} niet meer gedempt.", "{} no longer muted.", device.name)
        };
        self.mute(ids, on, message, move || device.set_muted(on));
    }

    pub(super) fn toggle_group_mute(&self) {
        let Some(index) = self.selected_speaker() else {
            self.say(t!("Selecteer eerst een speaker.", "Select a speaker first."));
            return;
        };
        let found = {
            let state = self.state.borrow();
            let lead = state.speakers[index].coordinator.clone();
            let group = || state.speakers.iter().filter(|s| s.coordinator == lead);
            // Is er nog een te horen, dan gaat de hele groep stil.
            let on = group().any(|s| !s.muted);
            let ids: Vec<String> = group().map(|s| s.id().to_owned()).collect();
            let device = state.speakers.iter().find(|s| s.id() == lead).map(|s| s.device.clone());
            device.map(|device| (device, ids, on))
        };
        let Some((device, ids, on)) = found else {
            return;
        };
        let message = if on {
            t!("Groep gedempt.", "Group muted.")
        } else {
            t!("Groep niet meer gedempt.", "Group no longer muted.")
        };
        self.mute(ids, on, message.into(), move || device.set_group_muted(on));
    }

    fn mute(
        &self,
        ids: Vec<String>,
        on: bool,
        message: String,
        work: impl FnOnce() -> Result<(), Error> + Send + 'static,
    ) {
        background(work, move |w, result| {
            if let Err(why) = result {
                w.say(&tf!("Dempen is niet gewijzigd: {}.", "Mute not changed: {}.", explain(&why)));
                return;
            }
            let count = {
                let mut state = w.state.borrow_mut();
                for id in &ids {
                    // Wat een speaker nog van voor de wijziging meldt telt dan even niet.
                    state.touched.insert(id.clone(), Instant::now());
                }
                for speaker in state.speakers.iter_mut().filter(|s| ids.iter().any(|id| id == s.id())) {
                    speaker.muted = on;
                }
                state.speakers.len()
            };
            for index in 0..count {
                w.refresh_row(index);
            }
            w.say(&message);
        });
    }

    /// Laat het volume van de geselecteerde speaker geleidelijk veranderen.
    pub(super) fn fade(&self) {
        let Some(index) = self.selected_speaker() else {
            self.say(t!("Selecteer eerst een speaker.", "Select a speaker first."));
            return;
        };
        let (device, volume, fixed) = {
            let speaker = &self.state.borrow().speakers[index];
            (speaker.device.clone(), speaker.volume, speaker.fixed)
        };
        let name = device.name.clone();
        let Some(volume) = volume.filter(|_| !fixed) else {
            self.say(&tf!("Het volume van {name} is niet te wijzigen.", "The volume of {name} can't be changed."));
            return;
        };
        let Some(to) = self.ask_number(
            t!("Langzaam naar een volume", "Fade to a volume"),
            &tf!("{name} staat nu op {volume}.", "{name} is now at {volume}."),
            t!("&Volume, van 0 tot 100", "&Volume, from 0 to 100"),
            (0, 100),
            volume.into(),
        ) else {
            return;
        };
        let to = u8::try_from(to.clamp(0, 100)).unwrap_or(0);
        background(
            move || device.fade_to(to),
            move |w, result| match result {
                Ok(()) => w.say(&tf!("{name} gaat naar volume {to}.", "{name} is fading to volume {to}.")),
                Err(why) => w.say(&tf!(
                    "Volume van {name} niet gewijzigd: {}.",
                    "Volume of {name} not changed: {}.",
                    explain(&why)
                )),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_read_and_written_the_short_way() {
        assert_eq!([0, 5_000, 65_000, 3_723_000].map(short_time), ["0:00", "0:05", "1:05", "1:02:03"]);
        assert_eq!(["90", "1:30", " 1:02:03 "].map(read_time), [Some(90_000), Some(90_000), Some(3_723_000)]);
        assert_eq!(["", "x", "1:75", "1:2:3:4", "-5"].map(read_time), [None; 5]);
    }
}
