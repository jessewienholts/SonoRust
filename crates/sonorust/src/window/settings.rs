//! De instellingen van een speaker. Elke wijziging gaat meteen naar de speaker, zodat je het verschil hoort.

use airtandem_upnp::{
    Renderer,
    sonos::{Input, Setting},
};
use wxdragon::prelude::*;

use super::{Job, Window, background, with_window};
use crate::{
    lang::{t, tf},
    speakers::explain,
};

/// De tabbladen, op volgorde.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Sound,
    Tv,
    Theatre,
    LineIn,
    Speaker,
}

impl Page {
    const ALL: [Self; 5] = [Self::Sound, Self::Tv, Self::Theatre, Self::LineIn, Self::Speaker];

    fn of(setting: Setting) -> Self {
        use Setting::*;
        match setting {
            Bass | Treble | Balance | Loudness | Trueplay | VolumeLimit | FixedVolume => Self::Sound,
            NightMode | SpeechEnhancement | SpeechLevel | Height | TvDelay | RemoteRepeater | RemoteLight => Self::Tv,
            Sub
            | SubLevel
            | SubPhase
            | SubCrossover
            | Surrounds
            | SurroundTvLevel
            | SurroundMusicLevel
            | SurroundFull
            | LeftSurroundDistance
            | RightSurroundDistance => Self::Theatre,
            Autoplay(input) | AutoplayGroup(input) | AutoplayOwnVolume(input) | AutoplayVolume(input) => match input {
                Input::Tv => Self::Tv,
                Input::LineIn => Self::LineIn,
            },
            LineInLevel => Self::LineIn,
            StatusLight | ButtonLock => Self::Speaker,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Sound => t!("Geluid", "Sound"),
            Self::Tv => t!("Tv", "TV"),
            Self::Theatre => t!("Sub en surrounds", "Sub and surrounds"),
            Self::LineIn => t!("Lijningang", "Line-in"),
            Self::Speaker => "Speaker",
        }
    }
}

fn label(setting: Setting) -> &'static str {
    use Setting::*;
    match setting {
        Bass => t!("Bas, van -10 tot 10", "Bass, from -10 to 10"),
        Treble => t!("Hoge tonen, van -10 tot 10", "Treble, from -10 to 10"),
        Balance => t!("Balans, van -100 (links) tot 100 (rechts)", "Balance, from -100 (left) to 100 (right)"),
        Loudness => "Loudness",
        Trueplay => "Trueplay",
        VolumeLimit => t!("Volumegrens, van 1 tot 100 procent", "Volume limit, from 1 to 100 percent"),
        FixedVolume => t!("Vast volume", "Fixed volume"),
        NightMode => t!("Nachtgeluid", "Night sound"),
        SpeechEnhancement => t!("Spraakverbetering", "Speech enhancement"),
        SpeechLevel => t!("Sterkte van spraakverbetering, van 0 tot 4", "Speech enhancement level, from 0 to 4"),
        Height => t!("Hoogtekanaal, van -10 tot 10", "Height channel level, from -10 to 10"),
        TvDelay => t!("Tv-geluid vertragen, van 0 tot 5", "TV sound delay, from 0 to 5"),
        RemoteRepeater => t!("Signaal van de afstandsbediening doorgeven", "Pass on the remote control's signal"),
        RemoteLight => t!("Lampje knippert bij de afstandsbediening", "Light flashes when the remote is used"),
        Sub => "Sub",
        SubLevel => t!("Niveau van de sub, van -15 tot 15", "Sub level, from -15 to 15"),
        SubPhase => t!(
            "Fase van de sub omkeren (kan alleen zonder Trueplay)",
            "Invert sub phase (only possible without Trueplay)"
        ),
        SubCrossover => t!("Scheidingsfrequentie van de sub, van 50 tot 110 Hz", "Sub crossover, from 50 to 110 Hz"),
        Surrounds => "Surrounds",
        SurroundTvLevel => {
            t!("Niveau van de surrounds bij tv, van -15 tot 15", "Surround level for TV, from -15 to 15")
        }
        SurroundMusicLevel => {
            t!("Niveau van de surrounds bij muziek, van -15 tot 15", "Surround level for music, from -15 to 15")
        }
        SurroundFull => t!("Surrounds spelen muziek op vol volume", "Surrounds play music at full volume"),
        LeftSurroundDistance => t!("Afstand tot de linker surround", "Distance to the left surround"),
        RightSurroundDistance => t!("Afstand tot de rechter surround", "Distance to the right surround"),
        LineInLevel => t!("Niveau van de lijningang, van 0 tot 12", "Line-in level, from 0 to 12"),
        Autoplay(Input::Tv) => t!("Tv vanzelf afspelen", "Play TV sound automatically"),
        Autoplay(Input::LineIn) => t!("Lijningang vanzelf afspelen", "Play line-in automatically"),
        AutoplayGroup(_) => t!("Ook op de andere speakers in de groep", "Also on the other speakers in the group"),
        AutoplayOwnVolume(_) => t!("Dan met een eigen volume beginnen", "Start at a volume of its own"),
        AutoplayVolume(_) => t!("Eigen volume, van 0 tot 100", "Volume of its own, from 0 to 100"),
        StatusLight => t!("Statuslampje", "Status light"),
        ButtonLock => t!("Knoppen op de speaker blokkeren", "Lock the buttons on the speaker"),
    }
}

/// Wat bij "herstellen" op nul komt te staan.
fn is_level(setting: Setting) -> bool {
    use Setting::*;
    matches!(setting, Bass | Treble | Balance | SubLevel | SurroundTvLevel | SurroundMusicLevel)
}

impl Window {
    pub(super) fn settings(&self) {
        let Some(index) = self.selected_speaker() else {
            self.say(t!("Selecteer eerst een speaker.", "Select a speaker first."));
            return;
        };
        let (device, online) = {
            let speaker = &self.state.borrow().speakers[index];
            (speaker.device.clone(), speaker.online)
        };
        if !online {
            self.say(&tf!("{} is niet bereikbaar.", "{} can't be reached.", device.name));
            return;
        }
        if !self.begin() {
            return;
        }
        background(
            move || {
                let found = device.settings();
                let line_in = match &found {
                    Ok(found) if found.iter().any(|(s, _)| *s == Setting::LineInLevel) => device.line_in_name().ok(),
                    _ => None,
                };
                (device, found, line_in)
            },
            |w, (device, found, line_in)| {
                w.done();
                match found {
                    Ok(found) if !found.is_empty() => w.settings_dialog(&device, &found, line_in),
                    _ => w.say(&tf!(
                        "De instellingen van {} zijn niet te lezen.",
                        "The settings of {} can't be read.",
                        device.name
                    )),
                }
            },
        );
    }

    fn settings_dialog(&self, device: &Renderer, found: &[(Setting, i32)], line_in: Option<String>) {
        let dialog = Dialog::builder(&self.frame, &tf!("Instellingen van {}", "Settings of {}", device.name)).build();
        let gap = dialog.from_dip_int(6);
        let all = BoxSizer::builder(Orientation::Vertical).build();
        let book = Notebook::builder(&dialog).build();
        let mut first = None;
        let mut name = None;
        for page in Page::ALL {
            let here: Vec<(Setting, i32)> = found.iter().copied().filter(|(s, _)| Page::of(*s) == page).collect();
            if here.is_empty() {
                continue;
            }
            let panel = Panel::builder(&book).build();
            let rows = BoxSizer::builder(Orientation::Vertical).build();
            if page == Page::LineIn
                && let Some(old) = &line_in
            {
                let text = StaticText::builder(&panel).with_label(t!("Naam", "Name")).build();
                rows.add(&text, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, gap);
                let field = TextCtrl::builder(&panel).with_value(old).build();
                field.set_name(t!("Naam", "Name"));
                rows.add(&field, 0, SizerFlag::Expand | SizerFlag::All, gap);
                name = Some((field, old.clone()));
            }
            let mut levels: Vec<(Setting, SpinCtrl)> = Vec::new();
            let mut loudness = None;
            for (setting, value) in here {
                match self.setting_control(device, &panel, &rows, setting, value) {
                    Control::Number(spin) => {
                        if is_level(setting) {
                            levels.push((setting, spin));
                        }
                        first = first.or(Some(spin));
                    }
                    Control::Check(check) if setting == Setting::Loudness => loudness = Some(check),
                    Control::Check(_) | Control::Choice => {}
                }
            }
            if !levels.is_empty() {
                let (label, message) = if page == Page::Sound {
                    (t!("&EQ herstellen", "&Reset EQ"), t!("EQ hersteld.", "EQ reset."))
                } else {
                    (t!("Niveaus &herstellen", "&Reset levels"), t!("Niveaus hersteld.", "Levels reset."))
                };
                let reset = Button::builder(&panel).with_label(label).build();
                rows.add(&reset, 0, SizerFlag::All, gap);
                let (jobs, target) = (self.state.borrow().jobs.clone(), device.clone());
                reset.on_click(move |_| {
                    for (setting, spin) in &levels {
                        spin.set_value(0);
                        let _ = jobs.send(Job::Setting(target.clone(), *setting, 0));
                    }
                    if let Some(check) = &loudness {
                        check.set_value(true);
                        let _ = jobs.send(Job::Setting(target.clone(), Setting::Loudness, 1));
                    }
                    with_window(|w| w.say(message));
                });
            }
            panel.set_sizer(rows, true);
            book.add_page(&panel, page.title(), false, None);
        }
        all.add(&book, 1, SizerFlag::Expand | SizerFlag::All, gap);
        let close = Button::builder(&dialog).with_id(ID_CANCEL).with_label(t!("Sluiten", "Close")).build();
        dialog.set_escape_id(ID_CANCEL);
        all.add(&close, 0, SizerFlag::AlignRight | SizerFlag::All, gap * 2);
        dialog.set_sizer_and_fit(all, true);
        dialog.centre();
        book.change_selection(0);
        if let Some(first) = first {
            first.set_focus();
        }
        dialog.show_modal();
        let renamed = name.and_then(|(field, old)| {
            let new = field.get_value().trim().to_owned();
            (!new.is_empty() && new != old).then_some(new)
        });
        dialog.destroy();
        if let Some(new) = renamed {
            self.rename_line_in(device.clone(), new);
        }
    }

    fn setting_control(
        &self,
        device: &Renderer,
        panel: &Panel,
        rows: &BoxSizer,
        setting: Setting,
        value: i32,
    ) -> Control {
        let gap = panel.from_dip_int(6);
        let (jobs, device) = (self.state.borrow().jobs.clone(), device.clone());
        let change = move |value: i32| {
            let _ = jobs.send(Job::Setting(device.clone(), setting, value));
        };
        let label = label(setting);
        let Some((least, most)) = setting.range() else {
            let check = CheckBox::builder(panel).with_label(label).build();
            check.set_value(value != 0);
            check.on_toggled(move |_| {
                let on = check.is_checked();
                if setting == Setting::FixedVolume && on && !sure_about_fixed_volume(&check) {
                    check.set_value(false);
                    return;
                }
                change(i32::from(on));
            });
            rows.add(&check, 0, SizerFlag::All, gap);
            return Control::Check(check);
        };
        let text = StaticText::builder(panel).with_label(label).build();
        rows.add(&text, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, gap);
        if matches!(setting, Setting::LeftSurroundDistance | Setting::RightSurroundDistance) {
            let choice = Choice::builder(panel).build();
            choice.set_name(label);
            for distance in [
                t!("Meer dan 3 meter", "More than 3 metres"),
                t!("Tussen 60 centimeter en 3 meter", "Between 60 centimetres and 3 metres"),
                t!("Minder dan 60 centimeter", "Less than 60 centimetres"),
            ] {
                choice.append(distance);
            }
            choice.set_selection(value.clamp(least, most) as u32);
            choice.on_selection_changed(move |_| {
                if let Some(index) = choice.get_selection() {
                    change(index as i32);
                }
            });
            rows.add(&choice, 0, SizerFlag::Expand | SizerFlag::All, gap);
            return Control::Choice;
        }
        // Geen schuifregelaar: daarvan leest een schermlezer een percentage voor, en niet de waarde.
        let spin = SpinCtrl::builder(panel).with_range(least, most).with_initial_value(value).build();
        spin.set_name(label);
        spin.on_value_changed(move |_| change(spin.value()));
        rows.add(&spin, 0, SizerFlag::Expand | SizerFlag::All, gap);
        Control::Number(spin)
    }

    fn rename_line_in(&self, device: Renderer, name: String) {
        background(
            move || device.set_line_in_name(&name).map(|()| name),
            |w, result| match result {
                Ok(name) => w.say(&tf!("De lijningang heet nu {name}.", "The line-in is now called {name}.")),
                Err(why) => w.say(&tf!(
                    "De naam van de lijningang is niet gewijzigd: {}.",
                    "The name of the line-in wasn't changed: {}.",
                    explain(&why)
                )),
            },
        );
    }
}

enum Control {
    Number(SpinCtrl),
    Check(CheckBox),
    Choice,
}

/// Met een vast volume gaat het geluid op volle sterkte naar de versterker.
fn sure_about_fixed_volume(parent: &CheckBox) -> bool {
    MessageDialog::builder(
        parent,
        t!(
            "Met een vast volume regel je de sterkte alleen nog op je versterker. Zet die eerst zacht, want het \
             geluid gaat er op volle sterkte naartoe. Wil je een vast volume?",
            "With a fixed volume, you can only change the volume on your amplifier. Turn that down first, as the \
             sound is sent to it at full level. Do you want a fixed volume?"
        ),
        t!("Vast volume", "Fixed volume"),
    )
    .with_style(MessageDialogStyle::YesNo | MessageDialogStyle::IconQuestion)
    .build()
    .show_modal()
        == ID_YES
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soundbar_settings_have_their_own_pages() {
        assert_eq!(Page::of(Setting::NightMode), Page::Tv);
        assert_eq!(Page::of(Setting::SubLevel), Page::Theatre);
        assert_eq!(Page::of(Setting::Autoplay(Input::Tv)), Page::Tv);
        assert_eq!(Page::of(Setting::Autoplay(Input::LineIn)), Page::LineIn);
    }
}
