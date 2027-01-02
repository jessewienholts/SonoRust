//! De speakers, hun groepen, en foutmeldingen in gewone taal. Alles hier wacht op het netwerk en
//! hoort dus op een eigen thread.

use std::{collections::HashSet, time::Duration};

use airtandem_upnp::{
    Error, Renderer, TransportState, discover,
    sonos::{Battery, FAVOURITE_CHANGED, Group, QUEUE_CHANGED},
};

use crate::{
    lang::{t, tf},
    now::Now,
};

#[derive(Clone)]
pub struct Speaker {
    pub device: Renderer,
    pub volume: Option<u8>,
    pub playing: bool,
    /// De speaker die deze groep leidt.
    pub coordinator: String,
    /// Wat er speelt, alleen bij de leider van een groep die speelt.
    pub now: Option<Now>,
    /// Alleen bij speakers met een batterij.
    pub battery: Option<Battery>,
}

impl Speaker {
    pub fn id(&self) -> &str {
        self.device.uuid()
    }
}

pub fn explain(error: &Error) -> String {
    match error {
        Error::Network(_) => t!("de speaker is niet bereikbaar", "the speaker can't be reached").into(),
        Error::Rejected(701, _) => t!("dat kan de speaker nu niet doen", "the speaker can't do that right now").into(),
        Error::Rejected(712, _) => {
            t!("dat kan niet bij wat er nu speelt", "that isn't possible with what is playing now").into()
        }
        Error::Rejected(code, _) => {
            tf!("de speaker weigerde de opdracht, foutcode {code}", "the speaker refused, error code {code}")
        }
        Error::Invalid(why) if why.as_str() == QUEUE_CHANGED => t!(
            "de wachtrij is intussen veranderd, open hem opnieuw met Control+4",
            "the queue has changed in the meantime, open it again with Control+4"
        )
        .into(),
        Error::Invalid(why) if why.as_str() == airtandem_upnp::sonos::lists::PLAYLIST_CHANGED => t!(
            "de afspeellijst is intussen veranderd, open hem opnieuw",
            "the playlist has changed in the meantime, open it again"
        )
        .into(),
        Error::Invalid(why) if why.as_str() == FAVOURITE_CHANGED => t!(
            "je favorieten zijn intussen veranderd, open de map opnieuw",
            "your favorites have changed in the meantime, open the folder again"
        )
        .into(),
        Error::Invalid(_) => {
            t!("de speaker gaf een onverwacht antwoord", "the speaker gave an unexpected answer").into()
        }
        Error::NotLocal => {
            t!("dat adres hoort niet bij je eigen netwerk", "that address isn't on your own network").into()
        }
    }
}

pub fn find() -> Vec<Speaker> {
    let found: Vec<Renderer> = discover(Duration::from_secs(4)).into_iter().filter(Renderer::is_sonos).collect();
    read(found)
}

/// Leest volume, groep en afspeelstatus opnieuw.
pub fn read(devices: Vec<Renderer>) -> Vec<Speaker> {
    let groups = devices.iter().find_map(|d| d.groups().ok()).unwrap_or_default();
    let mut speakers: Vec<Speaker> = devices
        .into_iter()
        .map(|device| {
            let coordinator = leader(&groups, device.uuid());
            let mut members = groups.iter().flat_map(|g| &g.members);
            let battery = members.find(|m| m.uuid == device.uuid()).and_then(|m| m.battery);
            Speaker { volume: device.volume(), playing: false, coordinator, now: None, battery, device }
        })
        .collect();
    // Alleen de leider van een groep weet of er iets speelt.
    let playing: HashSet<String> = speakers
        .iter()
        .filter(|s| s.coordinator == s.id())
        .filter(|s| matches!(s.device.state(), Ok(TransportState::Playing | TransportState::Transitioning)))
        .map(|s| s.id().to_owned())
        .collect();
    for speaker in &mut speakers {
        speaker.playing = playing.contains(&speaker.coordinator);
        if playing.contains(speaker.device.uuid()) {
            speaker.now = speaker.device.playing().ok().map(Now::new);
        }
    }
    speakers
}

/// De speakers die vanzelf gekozen worden: alles wat speelt, en anders alles.
pub fn automatic(speakers: &[Speaker]) -> Vec<String> {
    let any = speakers.iter().any(|s| s.playing);
    speakers.iter().filter(|s| s.playing || !any).map(|s| s.id().to_owned()).collect()
}

/// Gaat verder met wat er het laatst speelde, op alle gekozen speakers samen. `last` is de leider van toen.
pub fn resume(speakers: &[Speaker], chosen: &[String], last: Option<&str>) -> Result<(), String> {
    let mut leads: Vec<&Speaker> = speakers
        .iter()
        .filter(|s| s.coordinator == s.id())
        .filter(|s| speakers.iter().any(|o| o.coordinator == s.id() && chosen.iter().any(|c| c == o.id())))
        .collect();
    leads.sort_by_key(|s| Some(s.id()) != last);
    let alone = leads.len() == 1;
    let mut trouble = t!("er is niets om verder mee te gaan", "there is nothing to resume").to_owned();
    for lead in leads {
        if !alone && lead.device.current_uri().is_ok_and(|uri| uri.is_empty()) {
            continue;
        }
        match lead.device.play() {
            Ok(()) if alone => return Ok(()),
            Ok(()) => {
                // De leider voorop, zodat de rest bij zijn muziek komt.
                let mut order = vec![lead.id().to_owned()];
                order.extend(chosen.iter().filter(|c| *c != lead.id()).cloned());
                return gather(speakers, &order).map(drop);
            }
            Err(error) => trouble = explain(&error),
        }
    }
    Err(trouble)
}

fn leader(groups: &[Group], uuid: &str) -> String {
    groups
        .iter()
        .find(|g| g.members.iter().any(|m| m.uuid == uuid))
        .map_or_else(|| uuid.to_owned(), |g| g.coordinator.clone())
}

/// Wie een nieuwe groep leidt, of die eerst zijn oude groep uit moet, en wie er nog bij moet.
fn plan(groups: &[Group], chosen: &[String]) -> Option<(String, bool, Vec<String>)> {
    let lead = chosen.iter().find(|id| leader(groups, id) == **id).or_else(|| chosen.first())?.clone();
    let mates: Vec<String> = groups
        .iter()
        .find(|g| g.members.iter().any(|m| m.uuid == lead))
        .map(|g| g.members.iter().map(|m| m.uuid.clone()).collect())
        .unwrap_or_default();
    // Wie niet gekozen is houdt zijn muziek: dan stapt de leider uit de groep, niet de rest.
    let leaves = leader(groups, &lead) != lead || mates.iter().any(|m| !chosen.contains(m));
    let joins = chosen.iter().filter(|id| **id != lead && (leaves || !mates.contains(id))).cloned().collect();
    Some((lead, leaves, joins))
}

/// Zet precies de gekozen speakers samen in een groep, en geeft de leider terug.
pub fn gather(speakers: &[Speaker], chosen: &[String]) -> Result<Renderer, String> {
    let device = |id: &str| {
        speakers
            .iter()
            .find(|s| s.id() == id)
            .map(|s| &s.device)
            .ok_or_else(|| t!("een speaker is verdwenen", "a speaker has disappeared").to_owned())
    };
    let first = chosen.first().ok_or(t!("er is geen speaker gekozen", "no speaker is chosen"))?;
    let groups = device(first)?.groups().map_err(|e| explain(&e))?;
    let (lead, leaves, joins) =
        plan(&groups, chosen).ok_or(t!("er is geen speaker gekozen", "no speaker is chosen"))?;
    let lead = device(&lead)?.clone();
    if leaves {
        lead.leave_group().map_err(|e| explain(&e))?;
    }
    for id in joins {
        let member = device(&id)?;
        member
            .join(lead.uuid())
            .map_err(|e| tf!("{} kon niet meedoen: {}", "{} couldn't join: {}", member.name, explain(&e)))?;
    }
    Ok(lead)
}

#[cfg(test)]
mod tests {
    use airtandem_upnp::sonos::Member;

    use super::*;

    fn group(ids: &[&str]) -> Group {
        let members = ids.iter().map(|id| Member { uuid: (*id).into(), name: (*id).into(), battery: None }).collect();
        Group { coordinator: ids[0].into(), members }
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn an_existing_group_is_left_as_it_is() {
        assert_eq!(plan(&[group(&["A", "B"])], &ids(&["B", "A"])), Some(("A".into(), false, vec![])));
    }

    #[test]
    fn speakers_not_chosen_keep_their_music() {
        assert_eq!(plan(&[group(&["A", "B", "C"])], &ids(&["A", "B"])), Some(("A".into(), true, ids(&["B"]))));
        assert_eq!(plan(&[group(&["A", "B"])], &ids(&["B"])), Some(("B".into(), true, vec![])));
    }

    #[test]
    fn separate_speakers_are_joined() {
        assert_eq!(plan(&[group(&["A"]), group(&["B"])], &ids(&["A", "B"])), Some(("A".into(), false, ids(&["B"]))));
        assert_eq!(plan(&[], &[]), None);
    }
}
