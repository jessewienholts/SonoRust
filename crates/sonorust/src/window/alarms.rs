//! De wekkers van Sonos.

use std::{cell::RefCell, rc::Rc, thread};

use airtandem_upnp::{
    Error, Renderer,
    sonos::alarms::{Alarm, CHIME, Days, Sound},
};
use wxdragon::prelude::*;

use super::{Window, background, with_window};
use crate::{
    lang::{t, tf},
    speakers::explain,
};

const SNOOZE_MINUTES: u16 = 10;

/// Het venster met wekkers, zolang het open is.
struct Open {
    list: ListBox,
    device: Renderer,
    alarms: Vec<Alarm>,
    sounds: Vec<Sound>,
}

thread_local! {
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
}

fn day_names() -> [&'static str; 7] {
    [
        t!("zondag", "Sunday"),
        t!("maandag", "Monday"),
        t!("dinsdag", "Tuesday"),
        t!("woensdag", "Wednesday"),
        t!("donderdag", "Thursday"),
        t!("vrijdag", "Friday"),
        t!("zaterdag", "Saturday"),
    ]
}

/// De volgorde waarin de dagen getoond worden, vanaf maandag.
const WEEK: [usize; 7] = [1, 2, 3, 4, 5, 6, 0];

fn days_text(days: Days) -> String {
    match days {
        Days::NONE => t!("een keer", "once").into(),
        Days::ALL => t!("elke dag", "every day").into(),
        Days::WEEKDAYS => t!("werkdagen", "weekdays").into(),
        Days::WEEKEND => t!("weekend", "weekends").into(),
        Days(on) => WEEK.iter().filter(|&&d| on[d]).map(|&d| day_names()[d]).collect::<Vec<_>>().join(", "),
    }
}

fn time_text(minutes: u16) -> String {
    format!("{}:{:02}", minutes / 60, minutes % 60)
}

/// Leest `7:30`, `07.30` of `730`, in minuten vanaf middernacht.
fn read_time(text: &str) -> Option<u16> {
    let text = text.trim();
    let (hours, minutes) = match text.split_once([':', '.']) {
        Some((hours, minutes)) if minutes.len() == 2 => (hours, minutes),
        None if text.is_ascii() && text.len() > 2 => text.split_at(text.len() - 2),
        None => (text, "0"),
        Some(_) => return None,
    };
    let (hours, minutes): (u16, u16) = (hours.parse().ok()?, minutes.parse().ok()?);
    (hours < 24 && minutes < 60).then_some(hours * 60 + minutes)
}

fn sound_text(sound: &Sound) -> String {
    if sound.uri == CHIME {
        t!("Sonos-wekkergeluid", "Sonos chime").into()
    } else if sound.title.is_empty() {
        t!("ander geluid", "another sound").into()
    } else {
        sound.title.clone()
    }
}

fn alarm_row(alarm: &Alarm, room: Option<&str>) -> String {
    let mut row = format!(
        "{}, {}, {}, {}, volume {}",
        time_text(alarm.time),
        days_text(alarm.days),
        room.unwrap_or(t!("onbekende speaker", "unknown speaker")),
        sound_text(&alarm.sound),
        alarm.volume
    );
    if !alarm.on {
        row += t!(", uit", ", off");
    }
    row
}

impl Window {
    /// Alle speakers, met hun unieke naam.
    fn rooms(&self) -> Vec<(String, String)> {
        self.state.borrow().speakers.iter().map(|s| (s.id().to_owned(), s.device.name.clone())).collect()
    }

    pub(super) fn open_alarms(&self) {
        let Some(device) = self.any_speaker() else {
            return;
        };
        if !self.begin() {
            return;
        }
        background(
            move || {
                let alarms = device.alarms().map_err(|e| explain(&e))?;
                // Zonder favorieten blijft het geluid van Sonos zelf over.
                Ok((alarms, device.alarm_sounds().unwrap_or_default(), device))
            },
            |w, result: Result<_, String>| {
                w.done();
                match result {
                    Ok((alarms, sounds, device)) => w.alarms_dialog(device, alarms, sounds),
                    Err(why) => w.say(&tf!(
                        "De wekkers konden niet worden opgehaald: {why}.",
                        "The alarms couldn't be loaded: {why}."
                    )),
                }
            },
        );
    }

    fn alarms_dialog(&self, device: Renderer, alarms: Vec<Alarm>, sounds: Vec<Sound>) {
        let dialog = Dialog::builder(&self.frame, t!("Wekkers", "Alarms"))
            .with_style(DialogStyle::DefaultDialogStyle | DialogStyle::ResizeBorder)
            .build();
        let gap = dialog.from_dip_int(6);
        let rows = BoxSizer::builder(Orientation::Vertical).build();
        let label = StaticText::builder(&dialog).with_label(t!("&Wekkers", "&Alarms")).build();
        rows.add(&label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, gap);
        let list =
            ListBox::builder(&dialog).with_size(Size::new(dialog.from_dip_int(560), dialog.from_dip_int(200))).build();
        list.set_name(t!("Wekkers", "Alarms"));
        rows.add(&list, 1, SizerFlag::Expand | SizerFlag::All, gap);

        let line = BoxSizer::builder(Orientation::Horizontal).build();
        let button = |text: &str, run: fn(&Window)| {
            let button = Button::builder(&dialog).with_label(text).build();
            button.on_click(move |_| with_window(|w| run(w)));
            line.add(&button, 0, SizerFlag::Right, gap);
        };
        button(t!("&Nieuw...", "&New..."), Window::new_alarm);
        button(t!("W&ijzigen...", "&Edit..."), Window::edit_alarm);
        button(t!("&Aan of uit", "&On or off"), Window::toggle_alarm);
        button(t!("&Verwijderen", "&Delete"), Window::delete_alarm);
        let close = Button::builder(&dialog).with_id(ID_CANCEL).with_label(t!("Sluiten", "Close")).build();
        line.add(&close, 0, SizerFlag::empty(), 0);
        rows.add_sizer(&line, 0, SizerFlag::All, gap);
        dialog.set_escape_id(ID_CANCEL);

        list.on_item_double_clicked(|_| with_window(|w| w.edit_alarm()));
        list.bind_internal(EventType::CHAR_HOOK, |event| {
            super::on_key(event, |code| match code {
                WXK_RETURN | WXK_NUMPAD_ENTER => Some(Window::edit_alarm),
                WXK_SPACE => Some(Window::toggle_alarm),
                WXK_DELETE | WXK_NUMPAD_DELETE => Some(Window::delete_alarm),
                _ => None,
            });
        });

        dialog.set_sizer_and_fit(rows, true);
        dialog.centre();
        OPEN.set(Some(Open { list, device, alarms: Vec::new(), sounds }));
        self.show_alarms(alarms, None);
        list.set_focus();
        dialog.show_modal();
        OPEN.set(None);
        dialog.destroy();
    }

    /// Zet de wekkers in de lijst, met die van `id` geselecteerd, en anders dezelfde plek.
    fn show_alarms(&self, alarms: Vec<Alarm>, id: Option<&str>) {
        let rooms = self.rooms();
        OPEN.with_borrow_mut(|open| {
            let Some(open) = open else {
                return;
            };
            let place = id.and_then(|id| alarms.iter().position(|a| a.id == id));
            let place = place.or(open.list.get_selection().map(|i| i as usize)).unwrap_or(0);
            open.list.clear();
            for alarm in &alarms {
                let room = rooms.iter().find(|(id, _)| *id == alarm.room).map(|(_, name)| name.as_str());
                open.list.append(&alarm_row(alarm, room));
            }
            if alarms.is_empty() {
                open.list.append(t!("Er zijn geen wekkers", "There are no alarms"));
            }
            open.list.set_selection(place.min(alarms.len().saturating_sub(1)) as u32, true);
            open.alarms = alarms;
        });
    }

    fn selected_alarm(&self) -> Option<(Renderer, Alarm)> {
        let found = OPEN.with_borrow(|open| {
            let open = open.as_ref()?;
            let alarm = open.alarms.get(open.list.get_selection()? as usize)?;
            Some((open.device.clone(), alarm.clone()))
        });
        if found.is_none() {
            self.say(t!("Er is geen wekker geselecteerd.", "No alarm is selected."));
        }
        found
    }

    /// Verandert iets aan de wekkers en laadt ze daarna opnieuw.
    fn change_alarms(
        &self,
        device: Renderer,
        id: String,
        message: String,
        work: impl FnOnce(&Renderer) -> Result<(), Error> + Send + 'static,
    ) {
        if !self.begin() {
            return;
        }
        background(
            move || {
                let result = work(&device);
                (result, device.alarms(), id)
            },
            move |w, (result, alarms, id)| {
                w.done();
                if let Ok(alarms) = alarms {
                    // Een nieuwe wekker heeft nu pas een nummer.
                    let known = OPEN.with_borrow(|open| {
                        open.iter().flat_map(|o| &o.alarms).map(|a| a.id.clone()).collect::<Vec<_>>()
                    });
                    let new = alarms.iter().find(|a| !known.contains(&a.id)).map(|a| a.id.clone());
                    let id = if id.is_empty() { new.unwrap_or_default() } else { id };
                    w.show_alarms(alarms, Some(&id));
                }
                match result {
                    Ok(()) => w.say(&message),
                    Err(Error::Rejected(801, _)) => w.say(t!(
                        "Dat lukte niet. Misschien is er op die tijd al een wekker voor deze speaker.",
                        "That didn't work. There may already be an alarm at that time for this speaker."
                    )),
                    Err(why) => w.say(&tf!("Dat lukte niet: {}.", "That didn't work: {}.", explain(&why))),
                }
            },
        );
    }

    fn new_alarm(&self) {
        let Some((device, sounds)) = OPEN.with_borrow(|o| o.as_ref().map(|o| (o.device.clone(), o.sounds.clone())))
        else {
            return;
        };
        let rooms = self.rooms();
        let selected = self.selected_speaker().unwrap_or(0);
        let Some((room, _)) = rooms.get(selected).or(rooms.first()) else {
            return;
        };
        let start = Alarm {
            id: String::new(),
            time: 7 * 60,
            stops_after: Some(60),
            days: Days::WEEKDAYS,
            on: true,
            room: room.clone(),
            sound: Sound { uri: CHIME.into(), ..Sound::default() },
            play_mode: "NORMAL".into(),
            volume: 20,
            with_group: false,
        };
        if let Some(alarm) = self.alarm_dialog(start, &rooms, sounds) {
            let message = tf!("Wekker om {} gemaakt.", "Alarm at {} added.", time_text(alarm.time));
            self.change_alarms(device, String::new(), message, move |d| d.save_alarm(&alarm));
        }
    }

    fn edit_alarm(&self) {
        let Some((device, alarm)) = self.selected_alarm() else {
            return;
        };
        let sounds = OPEN.with_borrow(|o| o.as_ref().map(|o| o.sounds.clone())).unwrap_or_default();
        if let Some(alarm) = self.alarm_dialog(alarm, &self.rooms(), sounds) {
            let message = tf!("Wekker om {} gewijzigd.", "Alarm at {} changed.", time_text(alarm.time));
            self.change_alarms(device, alarm.id.clone(), message, move |d| d.save_alarm(&alarm));
        }
    }

    fn toggle_alarm(&self) {
        let Some((device, mut alarm)) = self.selected_alarm() else {
            return;
        };
        alarm.on = !alarm.on;
        let time = time_text(alarm.time);
        let message = if alarm.on {
            tf!("Wekker om {time} staat aan.", "Alarm at {time} is on.")
        } else {
            tf!("Wekker om {time} staat uit.", "Alarm at {time} is off.")
        };
        self.change_alarms(device, alarm.id.clone(), message, move |d| d.save_alarm(&alarm));
    }

    fn delete_alarm(&self) {
        let Some((device, alarm)) = self.selected_alarm() else {
            return;
        };
        let time = time_text(alarm.time);
        let question = tf!("Wil je de wekker om {time} verwijderen?", "Do you want to delete the alarm at {time}?");
        let answer = MessageDialog::builder(&self.frame, &question, t!("Wekker verwijderen", "Delete alarm"))
            .with_style(MessageDialogStyle::YesNo | MessageDialogStyle::IconQuestion)
            .build()
            .show_modal();
        if answer == ID_YES {
            let message = tf!("Wekker om {time} verwijderd.", "Alarm at {time} deleted.");
            self.change_alarms(device, alarm.id.clone(), message, move |d| d.delete_alarm(&alarm.id));
        }
    }

    /// Laat een wekker invullen. `None` na Annuleren.
    fn alarm_dialog(&self, alarm: Alarm, rooms: &[(String, String)], sounds: Vec<Sound>) -> Option<Alarm> {
        let title =
            if alarm.id.is_empty() { t!("Nieuwe wekker", "New alarm") } else { t!("Wekker wijzigen", "Edit alarm") };
        let dialog = Dialog::builder(&self.frame, title).build();
        let gap = dialog.from_dip_int(6);
        let rows = BoxSizer::builder(Orientation::Vertical).build();
        // Het label komt steeds vlak voor het besturingselement, zodat NVDA het daarbij voorleest.
        let label = |text: &str| {
            let label = StaticText::builder(&dialog).with_label(text).build();
            rows.add(&label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, gap);
        };
        label(t!("&Tijd, zoals 7:30", "&Time, such as 7:30"));
        let time = TextCtrl::builder(&dialog).with_value(&time_text(alarm.time)).build();
        time.set_name(t!("Tijd, zoals 7:30", "Time, such as 7:30"));
        rows.add(&time, 0, SizerFlag::Expand | SizerFlag::All, gap);

        label(t!("Dagen. Zonder dagen gaat de wekker een keer af.", "Days. Without days the alarm goes off once."));
        let line = BoxSizer::builder(Orientation::Horizontal).build();
        let check = |sizer: &BoxSizer, text: &str, on: bool| {
            let check = CheckBox::builder(&dialog).with_label(text).build();
            check.set_value(on);
            sizer.add(&check, 0, SizerFlag::All, gap);
            check
        };
        let days = WEEK.map(|day| (day, check(&line, day_names()[day], alarm.days.0[day])));
        rows.add_sizer(&line, 0, SizerFlag::empty(), 0);

        label("&Speaker");
        let room = Choice::builder(&dialog).build();
        room.set_name("Speaker");
        for (_, name) in rooms {
            room.append(name);
        }
        let place = rooms.iter().position(|(id, _)| *id == alarm.room);
        if let Some(place) = place {
            room.set_selection(place as u32);
        }
        rows.add(&room, 0, SizerFlag::Expand | SizerFlag::All, gap);

        // Eerst wat de wekker nu speelt, als dat niet in de lijst staat.
        let mut choices = vec![Sound { uri: CHIME.into(), ..Sound::default() }];
        choices.extend(sounds);
        let current = choices.iter().position(|s| s.uri == alarm.sound.uri).unwrap_or_else(|| {
            choices.insert(0, alarm.sound.clone());
            0
        });
        label(t!("&Geluid", "Sou&nd"));
        let sound = Choice::builder(&dialog).build();
        sound.set_name(t!("Geluid", "Sound"));
        for choice in &choices {
            sound.append(&sound_text(choice));
        }
        sound.set_selection(current as u32);
        rows.add(&sound, 0, SizerFlag::Expand | SizerFlag::All, gap);

        let spin = |text: &str, value: i32, most: i32| {
            label(text);
            let spin = SpinCtrl::builder(&dialog).with_range(0, most).with_initial_value(value).build();
            spin.set_name(&text.replace('&', ""));
            rows.add(&spin, 0, SizerFlag::Expand | SizerFlag::All, gap);
            spin
        };
        let volume = spin("&Volume", alarm.volume.into(), 100);
        let stop = spin(
            t!("Stopt na zoveel &minuten, 0 is nooit", "Stops after this many &minutes, 0 is never"),
            alarm.stops_after.unwrap_or(0).into(),
            24 * 60 - 1,
        );
        let group =
            check(&rows, t!("Ook op de &rest van de groep", "Also on the &rest of the group"), alarm.with_group);
        let on = check(&rows, t!("Wekker staat &aan", "Alarm is &on"), alarm.on);

        let line = BoxSizer::builder(Orientation::Horizontal).build();
        // Zonder ID_OK, want dan zou het venster ook sluiten als de tijd niet klopt.
        let ok = Button::builder(&dialog).with_label("OK").build();
        let cancel = Button::builder(&dialog).with_id(ID_CANCEL).with_label(t!("Annuleren", "Cancel")).build();
        ok.set_default();
        dialog.set_escape_id(ID_CANCEL);
        line.add(&ok, 0, SizerFlag::Right, gap);
        line.add(&cancel, 0, SizerFlag::empty(), 0);
        rows.add_sizer(&line, 0, SizerFlag::AlignRight | SizerFlag::All, gap * 2);
        dialog.set_sizer_and_fit(rows, true);
        dialog.centre();
        time.set_focus();

        let answer = Rc::new(RefCell::new(None));
        let (rooms, filled) = (rooms.to_vec(), Rc::clone(&answer));
        ok.on_click(move |_| {
            let place = room.get_selection().and_then(|i| rooms.get(i as usize));
            let wrong = match (read_time(&time.get_value()), place) {
                (Some(minutes), Some((room, _))) => {
                    let mut chosen = Days::NONE;
                    for (day, check) in &days {
                        chosen.0[*day] = check.is_checked();
                    }
                    let picked = sound.get_selection().and_then(|i| choices.get(i as usize));
                    filled.replace(Some(Alarm {
                        time: minutes,
                        stops_after: u16::try_from(stop.value()).ok().filter(|&m| m > 0),
                        days: chosen,
                        on: on.is_checked(),
                        room: room.clone(),
                        sound: picked.cloned().unwrap_or_else(|| alarm.sound.clone()),
                        volume: u8::try_from(volume.value().clamp(0, 100)).unwrap_or(0),
                        with_group: group.is_checked(),
                        ..alarm.clone()
                    }));
                    dialog.end_modal(ID_OK);
                    return;
                }
                (None, _) => {
                    t!("Dit is geen tijd. Typ bijvoorbeeld 7:30.", "This isn't a time. Type 7:30, for example.")
                }
                (_, None) => t!("Kies een speaker.", "Choose a speaker."),
            };
            MessageDialog::builder(&dialog, wrong, title)
                .with_style(MessageDialogStyle::OK | MessageDialogStyle::IconWarning)
                .build()
                .show_modal();
            if place.is_some() { time.set_focus() } else { room.set_focus() }
        });
        dialog.show_modal();
        dialog.destroy();
        answer.take()
    }

    /// Stelt de wekker uit die nu afgaat, op welke speaker dat ook is.
    pub(super) fn snooze(&self) {
        let leads: Vec<Renderer> =
            self.state.borrow().speakers.iter().filter(|s| s.coordinator == s.id()).map(|s| s.device.clone()).collect();
        if !self.begin() {
            return;
        }
        background(
            move || -> Vec<Result<(), Error>> {
                thread::scope(|threads| {
                    let tasks: Vec<_> =
                        leads.iter().map(|lead| threads.spawn(|| lead.snooze(SNOOZE_MINUTES))).collect();
                    tasks.into_iter().filter_map(|t| t.join().ok()).collect()
                })
            },
            |w, results| {
                w.done();
                w.say(&if results.iter().any(Result::is_ok) {
                    tf!(
                        "De wekker is {SNOOZE_MINUTES} minuten uitgesteld.",
                        "The alarm is snoozed for {SNOOZE_MINUTES} minutes."
                    )
                } else if results.iter().any(|r| matches!(r, Err(Error::Rejected(..)))) {
                    // Een speaker waarop geen wekker afgaat weigert.
                    t!("Er gaat nu geen wekker af.", "No alarm is going off now.").to_owned()
                } else {
                    t!("Geen enkele speaker is bereikbaar.", "None of the speakers can be reached.").to_owned()
                });
                w.poll();
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_read_as_people_type_them() {
        assert_eq!(
            ["7:30", "07.30", "730", "7", " 23:59 "].map(read_time),
            [Some(450), Some(450), Some(450), Some(420), Some(1439)]
        );
        assert_eq!(["", "24:00", "7:60", "7:3", "x", "7:30:00"].map(read_time), [None; 6]);
    }

    #[test]
    fn a_row_says_when_and_where() {
        let mut days = Days::NONE;
        (days.0[0], days.0[3]) = (true, true);
        let alarm = Alarm {
            id: "1".into(),
            time: 450,
            stops_after: None,
            days,
            on: false,
            room: "A".into(),
            sound: Sound { uri: CHIME.into(), ..Sound::default() },
            play_mode: "NORMAL".into(),
            volume: 20,
            with_group: false,
        };
        assert_eq!(
            alarm_row(&alarm, Some("Keuken")),
            "7:30, woensdag, zondag, Keuken, Sonos-wekkergeluid, volume 20, uit"
        );
    }
}
