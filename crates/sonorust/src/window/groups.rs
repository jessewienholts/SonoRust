//! Speakers samen zetten en uit elkaar halen, zonder dat de muziek stopt.

use std::{cell::RefCell, rc::Rc};

use wxdragon::prelude::*;

use super::{Window, background, with_window};
use crate::{
    lang::{t, tf},
    own::{self, SavedGroup},
    speakers::{self, Speaker},
};

/// "A, B en C".
fn list_names(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [start @ .., last] => tf!("{} en {last}", "{} and {last}", start.join(", ")),
    }
}

/// De naam van een speaker, met wat hij doet als hij niet bij de groep van `lead` hoort.
fn describe(speaker: &Speaker, all: &[Speaker], lead: &str) -> String {
    let mut row = speaker.device.name.clone();
    if speaker.coordinator == lead {
        return row;
    }
    let mates: Vec<&str> = all
        .iter()
        .filter(|s| s.coordinator == speaker.coordinator && s.id() != speaker.id())
        .map(|s| s.device.name.as_str())
        .collect();
    if !mates.is_empty() {
        row += &tf!(", nu samen met {}", ", now together with {}", list_names(&mates));
    }
    if speaker.playing {
        row += t!(", speelt iets anders", ", playing something else");
    }
    row
}

/// Wiens groep de basis is voor een groep van `wanted`. Dat is de geselecteerde speaker, maar speelt
/// die niets, dan een die wel speelt. Anders zou die muziek stoppen.
fn music_of(base: &Speaker, all: &[Speaker], wanted: &[String]) -> String {
    let is_wanted = |s: &&Speaker| wanted.iter().any(|w| w == s.id());
    let playing = if base.playing { Some(base) } else { all.iter().find(|s| s.playing && is_wanted(s)) };
    let found = playing.or(Some(base).filter(is_wanted));
    found.map(|s| s.id().to_owned()).or_else(|| wanted.first().cloned()).unwrap_or_default()
}

impl Window {
    /// De geselecteerde speaker en alle speakers.
    fn group_base(&self) -> Option<(Speaker, Vec<Speaker>)> {
        let Some(index) = self.selected_speaker() else {
            self.say(t!("Selecteer eerst een speaker.", "Select a speaker first."));
            return None;
        };
        let all = self.state.borrow().speakers.clone();
        Some((all[index].clone(), all))
    }

    /// Kiest alleen de geselecteerde speaker, met de speakers waarmee hij in een groep zit.
    pub(super) fn choose_only(&self) {
        let Some((base, all)) = self.group_base() else {
            return;
        };
        let group: Vec<&Speaker> = all.iter().filter(|s| s.coordinator == base.coordinator).collect();
        let names: Vec<&str> = group.iter().map(|s| s.device.name.as_str()).collect();
        self.choose(group.iter().map(|s| s.id().to_owned()).collect());
        self.say(&tf!("Alleen {} gekozen.", "Only {} chosen.", list_names(&names)));
    }

    /// Vanaf nu klinkt wat je afspeelt op precies deze speakers.
    fn choose(&self, chosen: Vec<String>) {
        let count = {
            let mut state = self.state.borrow_mut();
            state.own_choice = true;
            state.chosen = chosen;
            state.speakers.len()
        };
        for index in 0..count {
            self.refresh_row(index);
        }
        self.load_rates();
        self.show_now();
    }

    /// Verandert de groep rond `around` en vertelt hoe het ging.
    fn regroup(&self, all: Vec<Speaker>, around: String, wanted: Vec<String>, message: String) {
        self.change_groups(move || speakers::regroup(&all, &around, &wanted).map(|()| wanted), message);
    }

    /// Doet `work`, dat teruggeeft welke speakers er nu bij elkaar horen.
    fn change_groups(&self, work: impl FnOnce() -> Result<Vec<String>, String> + Send + 'static, message: String) {
        if !self.begin() {
            return;
        }
        background(work, move |w, result| {
            w.done();
            match result {
                Ok(wanted) => {
                    w.choose(wanted);
                    w.say(&message);
                }
                Err(why) => w.say(&tf!("Dat lukte niet helemaal: {why}.", "Not everything worked: {why}.")),
            }
            w.poll();
        });
    }

    pub(super) fn edit_group(&self) {
        let Some((base, all)) = self.group_base() else {
            return;
        };
        let Some(wanted) = self.group_dialog(&base, &all) else {
            return;
        };
        let names: Vec<&str> =
            all.iter().filter(|s| wanted.iter().any(|w| w == s.id())).map(|s| s.device.name.as_str()).collect();
        let message = match names.as_slice() {
            [] => {
                self.say(t!("Er is geen speaker aangevinkt.", "No speaker was checked."));
                return;
            }
            [one] => tf!("{one} speelt nu alleen.", "{one} is now on its own."),
            names => tf!("{} horen nu bij elkaar.", "{} are now grouped.", list_names(names)),
        };
        let around = music_of(&base, &all, &wanted);
        self.regroup(all, around, wanted, message);
    }

    pub(super) fn leave_group(&self) {
        let Some((base, all)) = self.group_base() else {
            return;
        };
        let name = &base.device.name;
        let rest: Vec<String> = all
            .iter()
            .filter(|s| s.coordinator == base.coordinator && s.id() != base.id())
            .map(|s| s.id().to_owned())
            .collect();
        if rest.is_empty() {
            self.say(&tf!("{name} zit niet in een groep.", "{name} isn't in a group."));
            return;
        }
        let message = tf!("{name} is uit de groep gehaald.", "{name} was taken out of the group.");
        self.regroup(all, base.id().to_owned(), rest, message);
    }

    pub(super) fn group_all(&self) {
        let Some((base, all)) = self.group_base() else {
            return;
        };
        // Speelt de geselecteerde speaker niets, dan gaat het om de muziek die wel speelt.
        let around = if base.playing { &base } else { all.iter().find(|s| s.playing).unwrap_or(&base) };
        let around = around.id().to_owned();
        self.change_groups(
            move || speakers::group_all(&all, &around),
            t!("Alle speakers horen nu bij elkaar.", "All speakers are now grouped.").into(),
        );
    }

    pub(super) fn ungroup_all(&self) {
        let all = self.state.borrow().speakers.clone();
        if !self.begin() {
            return;
        }
        background(
            move || speakers::ungroup_all(&all),
            |w, result| {
                w.done();
                w.say(&match result {
                    Ok(()) => t!("Alle speakers zijn nu los van elkaar.", "All speakers are now separate.").to_owned(),
                    Err(why) => tf!("Dat lukte niet helemaal: {why}.", "Not everything worked: {why}."),
                });
                w.poll();
            },
        );
    }

    /// Laat de muziek van de geselecteerde speaker verder spelen in een andere kamer.
    pub(super) fn move_music(&self) {
        let Some((base, all)) = self.group_base() else {
            return;
        };
        let name = &base.device.name;
        if !base.playing {
            self.say(&tf!("Op {name} speelt niets.", "Nothing is playing on {name}."));
            return;
        }
        let others: Vec<&Speaker> = all.iter().filter(|s| s.id() != base.id()).collect();
        if others.is_empty() {
            self.say(t!("Er is geen andere speaker.", "There is no other speaker."));
            return;
        }
        let rows: Vec<String> = others.iter().map(|s| describe(s, &all, &base.coordinator)).collect();
        let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
        let dialog = SingleChoiceDialog::builder(
            &self.frame,
            &tf!("De muziek van {name} gaat verder in:", "Move the music from {name} to:"),
            t!("Muziek verplaatsen", "Move music"),
            &rows,
        )
        .build();
        let picked = if dialog.show_modal() == ID_OK { dialog.get_selection() } else { -1 };
        let Some(target) = usize::try_from(picked).ok().and_then(|i| others.get(i)) else {
            return;
        };
        let message = tf!("De muziek speelt nu in {}.", "The music now plays in {}.", target.device.name);
        let wanted = vec![target.id().to_owned()];
        self.regroup(all.clone(), base.id().to_owned(), wanted, message);
    }

    /// Alle speakers met een selectievakje. Geeft terug wie er bij elkaar moeten, of `None` na Annuleren.
    fn group_dialog(&self, base: &Speaker, all: &[Speaker]) -> Option<Vec<String>> {
        let dialog = Dialog::builder(&self.frame, &tf!("Groep van {}", "Group of {}", base.device.name)).build();
        let gap = dialog.from_dip_int(6);
        let rows = BoxSizer::builder(Orientation::Vertical).build();
        let label = |text: &str| {
            let label = StaticText::builder(&dialog).with_label(text).build();
            rows.add(&label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, gap);
        };
        label(t!("Welke speakers moeten samen spelen?", "Which speakers should play together?"));
        let checks: Vec<(String, CheckBox)> = all
            .iter()
            .map(|speaker| {
                let row = describe(speaker, all, &base.coordinator);
                let check = CheckBox::builder(&dialog).with_label(&row.replace('&', "&&")).build();
                check.set_value(speaker.coordinator == base.coordinator);
                rows.add(&check, 0, SizerFlag::All, gap);
                (speaker.id().to_owned(), check)
            })
            .collect();
        let checks = Rc::new(checks);

        let button = |sizer: &BoxSizer, text: &str| {
            let button = Button::builder(&dialog).with_label(text).build();
            sizer.add(&button, 0, SizerFlag::Right, gap);
            button
        };
        let line = BoxSizer::builder(Orientation::Horizontal).build();
        for (text, on) in [(t!("&Alles aanvinken", "Check &all"), true), (t!("Alles &uit", "&Uncheck all"), false)] {
            let checks = Rc::clone(&checks);
            button(&line, text).on_click(move |_| checks.iter().for_each(|(_, check)| check.set_value(on)));
        }
        rows.add_sizer(&line, 0, SizerFlag::All, gap);

        label(t!("&Bewaarde groepen", "&Saved groups"));
        let saved = Rc::new(RefCell::new(own::groups()));
        let choice = Choice::builder(&dialog).build();
        choice.set_name(t!("Bewaarde groepen", "Saved groups"));
        rows.add(&choice, 0, SizerFlag::Expand | SizerFlag::All, gap);
        let line = BoxSizer::builder(Orientation::Horizontal).build();
        let keep = button(&line, t!("Groep be&waren...", "Sa&ve group..."));
        let forget = button(&line, t!("Bewaarde groep &verwijderen", "&Delete saved group"));
        rows.add_sizer(&line, 0, SizerFlag::All, gap);

        // Zet de lijst opnieuw neer, met de groep van deze naam geselecteerd.
        let list = saved.clone();
        let show = Rc::new(move |name: Option<&str>| {
            *list.borrow_mut() = own::groups();
            choice.clear();
            for group in list.borrow().iter() {
                choice.append(&group.name);
            }
            if let Some(place) = list.borrow().iter().position(|g| Some(g.name.as_str()) == name) {
                choice.set_selection(place as u32);
            }
            let any = !list.borrow().is_empty();
            choice.enable(any);
            forget.enable(any);
        });
        show(None);

        let picked = {
            let saved = Rc::clone(&saved);
            move || choice.get_selection().and_then(|i| saved.borrow().get(i as usize).cloned())
        };
        let pick = picked.clone();
        let boxes = Rc::clone(&checks);
        choice.on_selection_changed(move |_| {
            if let Some(group) = pick() {
                for (id, check) in boxes.iter() {
                    check.set_value(group.speakers.contains(id));
                }
            }
        });
        let (boxes, refresh) = (Rc::clone(&checks), Rc::clone(&show));
        keep.on_click(move |_| {
            let speakers: Vec<String> =
                boxes.iter().filter(|(_, check)| check.is_checked()).map(|(id, _)| id.clone()).collect();
            if speakers.is_empty() {
                with_window(|w| w.say(t!("Er is geen speaker aangevinkt.", "No speaker was checked.")));
                return;
            }
            let question = TextEntryDialog::builder(
                &dialog,
                t!("Naam van de groep:", "Name of the group:"),
                t!("Groep bewaren", "Save group"),
            )
            .build();
            if question.show_modal() == ID_OK
                && let Some(name) = question.get_value().map(|n| n.trim().to_owned()).filter(|n| !n.is_empty())
            {
                own::save_group(SavedGroup { name: name.clone(), speakers });
                refresh(Some(&name));
                with_window(|w| w.say(&tf!("Groep {name} bewaard.", "Group {name} saved.")));
            }
        });
        let refresh = Rc::clone(&show);
        forget.on_click(move |_| {
            let Some(group) = picked() else {
                with_window(|w| w.say(t!("Kies eerst een bewaarde groep.", "Choose a saved group first.")));
                return;
            };
            own::remove_group(&group.name);
            refresh(None);
            choice.set_focus();
            with_window(|w| {
                w.say(&tf!("Bewaarde groep {} verwijderd.", "Saved group {} deleted.", group.name));
            });
        });

        let line = BoxSizer::builder(Orientation::Horizontal).build();
        let ok = Button::builder(&dialog).with_id(ID_OK).with_label("OK").build();
        let cancel = Button::builder(&dialog).with_id(ID_CANCEL).with_label(t!("Annuleren", "Cancel")).build();
        ok.set_default();
        dialog.set_affirmative_id(ID_OK);
        dialog.set_escape_id(ID_CANCEL);
        line.add(&ok, 0, SizerFlag::Right, gap);
        line.add(&cancel, 0, SizerFlag::empty(), 0);
        rows.add_sizer(&line, 0, SizerFlag::AlignRight | SizerFlag::All, gap * 2);
        dialog.set_sizer_and_fit(rows, true);
        dialog.centre();
        if let Some((_, first)) = checks.first() {
            first.set_focus();
        }
        let answer = dialog.show_modal();
        let wanted = checks.iter().filter(|(_, check)| check.is_checked()).map(|(id, _)| id.clone()).collect();
        dialog.destroy();
        (answer == ID_OK).then_some(wanted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_read_as_a_sentence() {
        assert_eq!(list_names(&["A"]), "A");
        assert_eq!(list_names(&["A", "B", "C"]), "A, B en C");
    }
}
