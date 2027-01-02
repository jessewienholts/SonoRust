//! De wachtrij en Sonos-afspeellijsten veranderen.

use airtandem_upnp::{
    Error, Renderer,
    sonos::{FAVOURITES, Item, PLAYLISTS, QUEUE, lists::can_reorder},
};
use wxdragon::prelude::*;

use super::{Place, Thing, Window, background};
use crate::{
    lang::{t, tf},
    speakers::explain,
};

/// De plek waar een nummer naartoe gaat, of `None` aan het einde van de lijst. Vanaf 0.
fn beside(index: usize, count: usize, down: bool) -> Option<usize> {
    if down { Some(index + 1).filter(|&to| to < count) } else { index.checked_sub(1) }
}

impl Window {
    /// Het nummer van de map van Sonos die nu open is, zoals `SQ:` of `SQ:3`.
    fn open_id(&self) -> Option<String> {
        match &self.state.borrow().levels.last()?.place {
            Place::Sonos(id) => Some(id.clone()),
            Place::Queue(_) => Some(QUEUE.to_owned()),
            _ => None,
        }
    }

    /// Wat er geselecteerd is in een map van Sonos of de wachtrij, met de plek in de lijst.
    fn listed(&self) -> Option<(usize, Item)> {
        let index = self.sources.get_selection()? as usize;
        // Rechtstreeks uit de lijst: een favoriete map van een dienst wordt anders als die map gezien.
        match self.state.borrow().levels.last()?.things.get(index)? {
            Thing::Sonos(item) | Thing::Queued(item) => Some((index, item.clone())),
            _ => None,
        }
    }

    /// Een speaker om afspeellijsten mee te veranderen. Een lid van een groep weigert dat.
    fn any_lead(&self) -> Option<Renderer> {
        let any = self.any_speaker()?;
        let state = self.state.borrow();
        let lead = &state.speakers.iter().find(|s| s.id() == any.uuid())?.coordinator;
        let found = state.speakers.iter().find(|s| s.id() == lead).map(|s| s.device.clone());
        found.or(Some(any))
    }

    /// Vraagt een naam, of geeft `None` na Annuleren of zonder tekst.
    fn ask_name(&self, title: &str, question: &str, now: &str) -> Option<String> {
        let dialog = TextEntryDialog::builder(&self.frame, question, title).with_default_value(now).build();
        if dialog.show_modal() != ID_OK {
            return None;
        }
        dialog.get_value().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
    }

    fn confirm(&self, title: &str, question: &str) -> bool {
        MessageDialog::builder(&self.frame, question, title)
            .with_style(MessageDialogStyle::YesNo | MessageDialogStyle::IconQuestion)
            .build()
            .show_modal()
            == ID_YES
    }

    /// Doet iets op een eigen thread en zegt hoe het ging.
    fn tell(
        &self,
        work: impl FnOnce() -> Result<(), Error> + Send + 'static,
        message: String,
        after: impl FnOnce(&Window) + Send + 'static,
    ) {
        if !self.begin() {
            return;
        }
        background(work, move |w, result| {
            w.done();
            match result {
                Ok(()) => {
                    after(w);
                    w.say(&message);
                }
                Err(why) => w.say(&tf!("Dat lukte niet: {}.", "That didn't work: {}.", explain(&why))),
            }
        });
    }

    pub(super) fn play_next(&self) {
        let Some((item, _)) = self.selected_item() else {
            return;
        };
        if item.is_stream() {
            self.say(t!("Een radiozender kan niet in de wachtrij.", "A radio station can't go in the queue."));
            return;
        }
        let Some(lead) = self.lead() else {
            return;
        };
        let message = tf!("{} komt hierna.", "{} is up next.", item.title);
        self.tell(move || lead.play_next(&item), message, |_| {});
    }

    pub(super) fn clear_queue(&self) {
        let Some(lead) = self.lead() else {
            return;
        };
        let question =
            tf!("Wil je de hele wachtrij van {} leegmaken?", "Do you want to clear the whole queue of {}?", lead.name);
        if !self.confirm(t!("Wachtrij leegmaken", "Clear queue"), &question) {
            return;
        }
        self.tell(
            move || lead.clear_queue(),
            t!("De wachtrij is leeg.", "The queue is empty.").into(),
            |w| {
                // Een geopende wachtrij klopt nu niet meer.
                if w.open_id().as_deref() == Some(QUEUE) {
                    w.go_back();
                }
                w.poll();
            },
        );
    }

    pub(super) fn save_queue(&self) {
        let Some(lead) = self.lead() else {
            return;
        };
        let title = t!("Wachtrij bewaren", "Save queue");
        let Some(name) = self.ask_name(title, t!("Naam van de afspeellijst:", "Name of the playlist:"), "") else {
            return;
        };
        let message = tf!("Wachtrij bewaard als {name}.", "Queue saved as {name}.");
        self.tell(move || lead.save_queue(&name), message, |w| w.refresh_place(PLAYLISTS));
    }

    pub(super) fn add_to_playlist(&self) {
        let Some((mut item, _)) = self.selected_item() else {
            return;
        };
        if item.is_stream() {
            self.say(t!(
                "Een radiozender kan niet in een afspeellijst. Maak er een favoriet van met Control+D.",
                "A radio station can't go in a playlist. Make it a favorite with Control+D."
            ));
            return;
        }
        // Een nummer in de wachtrij heeft alleen daar een plek, dus dat krijgt zijn eigen beschrijving.
        if self.open_id().as_deref() == Some(QUEUE) {
            let catalog = self.state.borrow().catalog.clone();
            if let Some((own, _)) = catalog.and_then(|c| c.keepable(&item.uri, &item.title)) {
                item = own;
            }
        }
        let Some(device) = self.any_lead() else {
            return;
        };
        if !self.begin() {
            return;
        }
        background(
            move || (device.playlists(), device),
            |w, (lists, device)| {
                w.done();
                match lists {
                    Ok(lists) => w.pick_playlist(device, &lists, item),
                    Err(why) => w.say(&tf!(
                        "De afspeellijsten konden niet worden opgehaald: {}.",
                        "The playlists couldn't be loaded: {}.",
                        explain(&why)
                    )),
                }
            },
        );
    }

    fn pick_playlist(&self, device: Renderer, lists: &[Item], item: Item) {
        let mut rows: Vec<&str> = lists.iter().map(|l| l.title.as_str()).collect();
        rows.push(t!("Nieuwe afspeellijst...", "New playlist..."));
        let title = t!("Toevoegen aan afspeellijst", "Add to playlist");
        let question =
            tf!("Aan welke afspeellijst wil je {} toevoegen?", "Which playlist do you want to add {} to?", item.title);
        let dialog = SingleChoiceDialog::builder(&self.frame, &question, title, &rows).build();
        if dialog.show_modal() != ID_OK {
            return;
        }
        let Ok(index) = usize::try_from(dialog.get_selection()) else {
            return;
        };
        let (id, name) = if let Some(list) = lists.get(index) {
            (Some(list.id.clone()), list.title.clone())
        } else {
            let question = t!("Naam van de afspeellijst:", "Name of the playlist:");
            let Some(name) = self.ask_name(t!("Nieuwe afspeellijst", "New playlist"), question, "") else {
                return;
            };
            (None, name)
        };
        let message = tf!("{} toegevoegd aan {name}.", "{} added to {name}.", item.title);
        let shown = id.clone().unwrap_or_else(|| PLAYLISTS.into());
        self.tell(
            move || {
                let id = id.map_or_else(|| device.new_playlist(&name), Ok)?;
                device.add_to_playlist(&id, &item)
            },
            message,
            move |w| w.refresh_place(&shown),
        );
    }

    /// Verplaatst het geselecteerde nummer in de wachtrij of een afspeellijst een plek.
    pub(super) fn move_selected(&self, down: bool) {
        let (Some(id), Some((index, item))) = (self.open_id().filter(|id| can_reorder(id)), self.listed()) else {
            self.say(t!(
                "Verplaatsen kan alleen met een nummer in de wachtrij of in een Sonos-afspeellijst.",
                "You can only move a track in the queue or in a Sonos playlist."
            ));
            return;
        };
        let (count, total) = {
            let state = self.state.borrow();
            state.levels.last().map_or((0, 0), |l| (l.things.len(), l.total))
        };
        let Some(to) = beside(index, count, down) else {
            self.say(if !down {
                t!("Dit is al het eerste nummer.", "This is already the first track.")
            } else if count < total {
                t!("Kies eerst Meer laden.", "Choose Load more first.")
            } else {
                t!("Dit is al het laatste nummer.", "This is already the last track.")
            });
            return;
        };
        let device = if id == QUEUE { self.queue_place().map(|(lead, _)| lead) } else { self.any_lead() };
        let Some(device) = device else {
            return;
        };
        let depth = self.state.borrow().levels.len();
        let message = tf!("{} van {total}.", "{} of {total}.", to + 1);
        self.tell(
            move || {
                if id == QUEUE {
                    device.move_in_queue(index + 1, &item.uri, to + 1)
                } else {
                    device.change_playlist(&id, index + 1, &item.uri, Some(to + 1))
                }
            },
            message,
            move |w| w.swap_rows(depth, index, to),
        );
    }

    /// Wisselt twee regels om zonder de lijst opnieuw op te bouwen, zodat een schermlezer alleen de
    /// verplaatste regel leest.
    fn swap_rows(&self, depth: usize, from: usize, to: usize) {
        let rows = {
            let mut state = self.state.borrow_mut();
            let on_top = state.levels.len() == depth;
            let Some(level) = state.levels.get_mut(depth - 1).filter(|l| l.things.len() > from.max(to)) else {
                return;
            };
            level.things.swap(from, to);
            level.selected = to as u32;
            if !on_top {
                return;
            }
            level.rows()
        };
        for index in [from, to] {
            self.sources.set_string(index as u32, &rows[index]);
        }
        self.sources.set_selection(to as u32, true);
    }

    /// Verwijdert een afspeellijst of een nummer daaruit. `false` als er iets anders open is.
    pub(super) fn remove_from_playlists(&self) -> bool {
        let Some(id) = self.open_id().filter(|id| id.starts_with(PLAYLISTS)) else {
            return false;
        };
        let (Some((index, item)), Some(device)) = (self.listed(), self.any_lead()) else {
            return true;
        };
        let title = item.title.clone();
        if id == PLAYLISTS {
            let question = tf!(
                "Wil je de afspeellijst {title} verwijderen? Dat geldt ook voor de Sonos-app, en je kunt het niet ongedaan maken.",
                "Do you want to delete the playlist {title}? This also applies to the Sonos app, and you can't undo it."
            );
            if self.confirm(t!("Afspeellijst verwijderen", "Delete playlist"), &question) {
                let message = tf!("Afspeellijst {title} verwijderd.", "Playlist {title} deleted.");
                self.tell(move || device.delete_playlist(&item), message, |w| w.refresh_place(PLAYLISTS));
            }
            return true;
        }
        let message = tf!("{title} verwijderd.", "{title} removed.");
        let depth = self.state.borrow().levels.len();
        self.tell(
            move || device.change_playlist(&id, index + 1, &item.uri, None),
            message,
            move |w| {
                let on_top = {
                    let mut state = w.state.borrow_mut();
                    let on_top = state.levels.len() == depth;
                    if let Some(level) = state.levels.get_mut(depth - 1).filter(|l| l.things.len() > index) {
                        level.things.remove(index);
                        level.total = level.total.saturating_sub(1);
                    }
                    on_top
                };
                if on_top {
                    w.show_level();
                }
            },
        );
        true
    }

    /// Geeft een favoriet of een afspeellijst een andere naam.
    pub(super) fn rename_selected(&self) {
        let open = self.open_id().filter(|id| id == FAVOURITES || id == PLAYLISTS);
        let (Some(open), Some((_, item))) = (open, self.listed()) else {
            self.say(t!(
                "Alleen de naam van een Sonos-favoriet of een Sonos-afspeellijst kun je wijzigen.",
                "You can only rename a Sonos favorite or a Sonos playlist."
            ));
            return;
        };
        let Some(device) = self.any_lead() else {
            return;
        };
        let question = tf!("Nieuwe naam voor {}:", "New name for {}:", item.title);
        let Some(name) = self.ask_name(t!("Naam wijzigen", "Rename"), &question, &item.title) else {
            return;
        };
        if name == item.title {
            return;
        }
        let message = tf!("{} heet nu {name}.", "{} is now called {name}.", item.title);
        self.tell(move || device.rename(&item.id, &name), message, move |w| w.refresh_place(&open));
    }

    /// Laadt een map van Sonos opnieuw als die open is, met behoud van de plek in de lijst.
    fn refresh_place(&self, id: &str) {
        let shown = {
            let state = self.state.borrow();
            let level = state.levels.iter().find(|l| matches!(&l.place, Place::Sonos(open) if open == id));
            level.map(|l| l.things.len())
        };
        let Some(shown) = shown else {
            return;
        };
        let Some(device) = self.any_speaker() else {
            return;
        };
        let id = id.to_owned();
        background(
            move || {
                let (mut items, total) = device.browse(&id, 0).ok()?;
                // Wat er al bij geladen was blijft geladen.
                while items.len() < shown.min(total) {
                    let more = device.browse(&id, items.len()).ok()?.0;
                    if more.is_empty() {
                        break;
                    }
                    items.extend(more);
                }
                Some((items, total, id))
            },
            |w, found| {
                let Some((items, total, id)) = found else {
                    return;
                };
                let on_top = {
                    let mut state = w.state.borrow_mut();
                    let last = state.levels.len() - 1;
                    let place = state.levels.iter().position(|l| matches!(&l.place, Place::Sonos(open) if *open == id));
                    let Some(place) = place else {
                        return;
                    };
                    let level = &mut state.levels[place];
                    level.things = items.into_iter().map(Thing::Sonos).collect();
                    level.total = total;
                    if place == last {
                        level.selected = w.sources.get_selection().unwrap_or(0);
                    }
                    place == last
                };
                if on_top {
                    w.show_level();
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_stops_at_the_ends() {
        assert_eq!((beside(0, 3, false), beside(0, 3, true)), (None, Some(1)));
        assert_eq!((beside(2, 3, false), beside(2, 3, true)), (Some(1), None));
    }
}
