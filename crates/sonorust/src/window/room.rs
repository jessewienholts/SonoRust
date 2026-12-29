//! Informatie over een speaker, zijn naam, en stereoparen.

use std::thread;

use airtandem_upnp::{
    Error, Renderer,
    sonos::room::{About, Bond},
};
use wxdragon::{clipboard::Clipboard, prelude::*};

use super::{Window, background, with_window};
use crate::{
    lang::{t, tf},
    speakers::{Speaker, explain},
};

fn about_rows(speaker: &Speaker, about: &About, bond: Option<Bond>) -> Vec<String> {
    let mut rows = vec![tf!("Naam: {}", "Name: {}", speaker.device.name)];
    let mut row = |label: &str, value: &str| {
        if !value.is_empty() {
            rows.push(format!("{label}: {value}"));
        }
    };
    row("Model", &about.model);
    row(t!("Modelnummer", "Model number"), &about.model_number);
    row(t!("Versie", "Version"), &about.version);
    row(t!("Volledige versie", "Full version"), &about.build);
    row(t!("IP-adres", "IP address"), &speaker.device.address.to_string());
    row(t!("Serienummer", "Serial number"), &about.serial_number);
    if let Some(battery) = speaker.battery {
        let charging = if battery.charging {
            t!("wordt opgeladen", "charging")
        } else {
            t!("wordt niet opgeladen", "not charging")
        };
        row(t!("Batterij", "Battery"), &tf!("{} procent, {charging}", "{} percent, {charging}", battery.percent));
    }
    match bond {
        Some(Bond::Pair) => row(t!("Opstelling", "Setup"), t!("stereopaar", "stereo pair")),
        Some(Bond::Other) => {
            row(t!("Opstelling", "Setup"), t!("met sub of surrounds", "with a sub or surrounds"));
        }
        _ => {}
    }
    rows
}

impl Window {
    /// De geselecteerde speaker, als die aan staat.
    fn speaker_to_manage(&self) -> Option<Speaker> {
        let Some(index) = self.selected_speaker() else {
            self.say(t!("Selecteer eerst een speaker.", "Select a speaker first."));
            return None;
        };
        let speaker = self.state.borrow().speakers[index].clone();
        if !speaker.online {
            self.say(&tf!("{} is niet bereikbaar.", "{} can't be reached.", speaker.device.name));
            return None;
        }
        Some(speaker)
    }

    pub(super) fn about_speaker(&self) {
        let Some(speaker) = self.speaker_to_manage().filter(|_| self.begin()) else {
            return;
        };
        background(
            move || {
                let about = speaker.device.about();
                (about, speaker.device.bond().ok(), speaker)
            },
            |w, (about, bond, speaker)| {
                w.done();
                match about {
                    Ok(about) => w.about_dialog(&speaker, &about_rows(&speaker, &about, bond)),
                    Err(why) => w.say(&tf!(
                        "De informatie over {} is niet te lezen: {}.",
                        "The information about {} can't be read: {}.",
                        speaker.device.name,
                        explain(&why)
                    )),
                }
            },
        );
    }

    fn about_dialog(&self, speaker: &Speaker, about: &[String]) {
        let title = tf!("Informatie over {}", "Information about {}", speaker.device.name);
        let dialog = Dialog::builder(&self.frame, &title).build();
        let gap = dialog.from_dip_int(6);
        let rows = BoxSizer::builder(Orientation::Vertical).build();
        let label = StaticText::builder(&dialog).with_label(t!("&Informatie", "&Information")).build();
        rows.add(&label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, gap);
        let size = Size::new(dialog.from_dip_int(420), dialog.from_dip_int(180));
        let list = ListBox::builder(&dialog).with_size(size).build();
        list.set_name(t!("Informatie", "Information"));
        for row in about {
            list.append(row);
        }
        list.set_selection(0, true);
        rows.add(&list, 1, SizerFlag::Expand | SizerFlag::All, gap);
        let line = BoxSizer::builder(Orientation::Horizontal).build();
        let copy = Button::builder(&dialog).with_label(t!("&Alles kopiëren", "&Copy all")).build();
        let text = about.join("\r\n");
        copy.on_click(move |_| {
            let done = Clipboard::get().set_text(&text);
            with_window(|w| {
                w.say(if done { t!("Gekopieerd.", "Copied.") } else { t!("Kopiëren lukte niet.", "Copying failed.") });
            });
        });
        let close = Button::builder(&dialog).with_id(ID_CANCEL).with_label(t!("Sluiten", "Close")).build();
        dialog.set_escape_id(ID_CANCEL);
        line.add(&copy, 0, SizerFlag::Right, gap);
        line.add(&close, 0, SizerFlag::empty(), 0);
        rows.add_sizer(&line, 0, SizerFlag::AlignRight | SizerFlag::All, gap * 2);
        dialog.set_sizer_and_fit(rows, true);
        dialog.centre();
        list.set_focus();
        dialog.show_modal();
        dialog.destroy();
    }

    /// Verandert iets aan de opstelling, en leest daarna opnieuw welke speakers er zijn.
    fn manage(&self, work: impl FnOnce() -> Result<(), Error> + Send + 'static, message: String) {
        if !self.begin() {
            return;
        }
        background(work, move |w, result| {
            w.done();
            w.say(&match result {
                Ok(()) => message,
                Err(why) => tf!("Dat lukte niet: {}.", "That didn't work: {}.", explain(&why)),
            });
            w.poll();
        });
    }

    fn confirm_change(&self, title: &str, question: &str) -> bool {
        MessageDialog::builder(&self.frame, question, title)
            .with_style(MessageDialogStyle::YesNo | MessageDialogStyle::IconQuestion)
            .build()
            .show_modal()
            == ID_YES
    }

    pub(super) fn rename_room(&self) {
        let Some(speaker) = self.speaker_to_manage() else {
            return;
        };
        let now = speaker.device.name.clone();
        let dialog = TextEntryDialog::builder(
            &self.frame,
            &tf!(
                "Nieuwe naam voor {now}. Elke Sonos-app toont die ook.",
                "New name for {now}. Every Sonos app shows it too."
            ),
            t!("Naam van speaker wijzigen", "Rename speaker"),
        )
        .with_default_value(&now)
        .build();
        if dialog.show_modal() != ID_OK {
            return;
        }
        let name = dialog.get_value().unwrap_or_default().trim().to_owned();
        if name.is_empty() || name == now {
            return;
        }
        let message = tf!("{now} heet nu {name}.", "{now} is now called {name}.");
        self.manage(move || speaker.device.rename_room(&name), message);
    }

    pub(super) fn make_pair(&self) {
        let Some(left) = self.speaker_to_manage() else {
            return;
        };
        let state = self.state.borrow();
        let others: Vec<Renderer> =
            state.speakers.iter().filter(|s| s.online && s.id() != left.id()).map(|s| s.device.clone()).collect();
        drop(state);
        if !self.begin() {
            return;
        }
        background(
            move || {
                // Alleen losse speakers van hetzelfde model, zoals de Sonos-app ook doet.
                let alone = |device: &Renderer| {
                    (device.bond().ok()? == Bond::Alone).then_some(())?;
                    device.about().ok().map(|a| a.model_number).filter(|m| !m.is_empty())
                };
                let model = alone(&left.device);
                let found: Vec<Renderer> = thread::scope(|threads| {
                    let tasks: Vec<_> = others.iter().map(|d| (d, threads.spawn(|| alone(d)))).collect();
                    let same = |(device, task): (&Renderer, thread::ScopedJoinHandle<_>)| {
                        (model.is_some() && task.join().ok()? == model).then(|| device.clone())
                    };
                    tasks.into_iter().filter_map(same).collect()
                });
                (left.device, model.is_some(), found)
            },
            |w, (left, is_alone, found)| {
                w.done();
                let name = &left.name;
                if !is_alone {
                    w.say(&tf!(
                        "{name} hoort al bij een andere speaker.",
                        "{name} already works together with another speaker."
                    ));
                } else if found.is_empty() {
                    w.say(&tf!(
                        "Er is geen andere losse speaker van hetzelfde model als {name}.",
                        "There is no other separate speaker of the same model as {name}."
                    ));
                } else {
                    w.pick_right(left, &found);
                }
            },
        );
    }

    fn pick_right(&self, left: Renderer, found: &[Renderer]) {
        let title = t!("Stereopaar maken", "Make stereo pair");
        let name = left.name.clone();
        let names: Vec<&str> = found.iter().map(|d| d.name.as_str()).collect();
        let question = tf!(
            "{name} wordt de linkerspeaker. Welke wordt de rechterspeaker?",
            "{name} will be the left speaker. Which one will be the right speaker?"
        );
        let dialog = SingleChoiceDialog::builder(&self.frame, &question, title, &names).build();
        let picked = if dialog.show_modal() == ID_OK { dialog.get_selection() } else { -1 };
        let Some(right) = usize::try_from(picked).ok().and_then(|i| found.get(i)) else {
            return;
        };
        let other = right.name.clone();
        let question = tf!(
            "{name} en {other} worden samen een kamer met de naam {name}. {other} verdwijnt uit de lijst. Doorgaan?",
            "{name} and {other} will become one room called {name}. {other} will disappear from the list. Continue?"
        );
        if self.confirm_change(title, &question) {
            let id = right.uuid().to_owned();
            let message = tf!("{name} is nu een stereopaar.", "{name} is now a stereo pair.");
            self.manage(move || left.make_pair(&id), message);
        }
    }

    pub(super) fn separate_pair(&self) {
        let Some(speaker) = self.speaker_to_manage().filter(|_| self.begin()) else {
            return;
        };
        background(
            move || (speaker.device.bond(), speaker.device),
            |w, (bond, device)| {
                w.done();
                let name = device.name.clone();
                match bond {
                    Ok(Bond::Pair) => {
                        let question = tf!(
                            "Wil je het stereopaar {name} uit elkaar halen? Het worden dan twee kamers.",
                            "Do you want to separate the stereo pair {name}? It will become two rooms."
                        );
                        if w.confirm_change(t!("Stereopaar uit elkaar halen", "Separate stereo pair"), &question) {
                            let message = tf!("{name} is geen stereopaar meer.", "{name} is no longer a stereo pair.");
                            w.manage(move || device.separate_pair(), message);
                        }
                    }
                    Ok(Bond::Other) => w.say(&tf!(
                        "{name} heeft een sub of surrounds. Dat kun je alleen in de Sonos-app wijzigen.",
                        "{name} has a sub or surrounds. You can only change that in the Sonos app."
                    )),
                    Ok(Bond::Alone) => w.say(&tf!("{name} is geen stereopaar.", "{name} isn't a stereo pair.")),
                    Err(why) => w.say(&tf!("Dat lukte niet: {}.", "That didn't work: {}.", explain(&why))),
                }
            },
        );
    }
}
