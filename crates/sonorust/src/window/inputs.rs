//! Wat er met een kabel binnenkomt: de tv op een soundbar, en de lijningang.

use std::thread;

use airtandem_upnp::{Renderer, sonos::inputs::Input};

use super::{Level, Place, Thing, Window, background};
use crate::{
    lang::{t, tf},
    now::tv_text,
    own,
    speakers::{self, explain},
};

/// Een ingang, en de speaker waar hij op zit.
#[derive(Clone)]
pub(super) struct Connection {
    speaker: String,
    room: String,
    input: Input,
}

impl Connection {
    /// Zoals `Woonkamer, tv, Dolby 5.1`.
    pub(super) fn row(&self) -> String {
        let name = match &self.input {
            Input::Tv(sound) => {
                let sound = tv_text(sound.clone());
                if sound.is_empty() { t!("tv", "TV").to_owned() } else { tf!("tv, {sound}", "TV, {sound}") }
            }
            // "Line-In" is de naam die Sonos zelf geeft.
            Input::LineIn(name) if name.is_empty() || name.eq_ignore_ascii_case("line-in") => {
                t!("lijningang", "line-in").into()
            }
            Input::LineIn(name) => tf!("lijningang {name}", "line-in {name}"),
        };
        format!("{}, {name}", self.room)
    }

    /// Wat er gezegd wordt als hij speelt.
    fn title(&self) -> String {
        match &self.input {
            Input::Tv(_) => tf!("De tv van {}", "The TV in {}", self.room),
            Input::LineIn(_) => tf!("De lijningang van {}", "The line-in of {}", self.room),
        }
    }
}

impl Window {
    /// Vraagt elke speaker welke ingangen hij heeft, en toont ze.
    pub(super) fn open_inputs(&self) {
        let all: Vec<Renderer> =
            self.state.borrow().speakers.iter().filter(|s| s.online).map(|s| s.device.clone()).collect();
        // Zegt zelf dat er nog geen speakers zijn.
        if self.any_speaker().is_none() || !self.begin() {
            return;
        }
        background(
            move || {
                let found: Vec<_> = thread::scope(|threads| {
                    let tasks: Vec<_> = all.iter().map(|d| (d, threads.spawn(|| d.inputs()))).collect();
                    tasks.into_iter().filter_map(|(d, task)| Some((d, task.join().ok()?))).collect()
                });
                let trouble = found.iter().find_map(|(_, result)| result.as_ref().err()).map(explain);
                let things: Vec<Thing> = found
                    .into_iter()
                    .flat_map(|(device, inputs)| {
                        inputs.unwrap_or_default().into_iter().map(|input| {
                            Thing::Input(Connection {
                                speaker: device.uuid().to_owned(),
                                room: device.name.clone(),
                                input,
                            })
                        })
                    })
                    .collect();
                (things, trouble)
            },
            |w, (things, trouble)| {
                w.done();
                let title = t!("Tv en lijningang", "TV and line-in");
                match (things.len(), trouble) {
                    (0, Some(why)) => {
                        w.say(&tf!("{title} kon niet worden geopend: {why}.", "{title} couldn't be opened: {why}."))
                    }
                    (0, None) => w.say(t!(
                        "Geen van de speakers heeft een aansluiting voor de tv of een lijningang.",
                        "None of the speakers has a TV or line-in connection."
                    )),
                    (total, _) => {
                        own::count_use("ingangen");
                        w.enter(Level::new(title.into(), Place::Inputs, things, total));
                    }
                }
            },
        );
    }

    pub(super) fn play_input(&self, connection: Connection) {
        let title = connection.title();
        let Connection { speaker, input, .. } = connection;
        let tv = matches!(input, Input::Tv(_));
        let own_choice = {
            let state = self.state.borrow();
            state.own_choice && state.chosen.contains(&speaker)
        };
        let (all, chosen) = if tv && !own_choice {
            // Een tv hoort niet vanzelf in het hele huis te klinken.
            (self.state.borrow().speakers.clone(), vec![speaker.clone()])
        } else if let Some(targets) = self.targets() {
            targets
        } else {
            return;
        };
        if !self.begin() {
            return;
        }
        background(
            move || {
                let lead = speakers::gather_around(&all, tv.then_some(speaker.as_str()), &chosen)?;
                if tv { lead.play_tv() } else { lead.play_line_in(&speaker) }.map_err(|e| explain(&e))
            },
            move |w, result| {
                w.done();
                match result {
                    Ok(()) => {
                        w.state.borrow_mut().stations = None;
                        w.say(&tf!("{title} speelt.", "{title} is playing."));
                    }
                    Err(why) => w.say(&tf!("Afspelen lukte niet: {why}.", "Playing failed: {why}.")),
                }
                w.poll();
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use airtandem_upnp::sonos::inputs::TvSound;

    use super::*;

    #[test]
    fn inputs_have_a_name() {
        let row = |input| Connection { speaker: "A".into(), room: "Kamer".into(), input }.row();
        assert_eq!(row(Input::LineIn(String::new())), "Kamer, lijningang");
        assert_eq!(row(Input::LineIn("Line-In".into())), "Kamer, lijningang");
        assert_eq!(row(Input::LineIn("Platenspeler".into())), "Kamer, lijningang Platenspeler");
        assert_eq!(row(Input::Tv(TvSound::NoSignal)), "Kamer, tv, geen signaal");
        assert_eq!(row(Input::Tv(TvSound::Format("Dolby 5.1".into()))), "Kamer, tv, Dolby 5.1");
    }
}
