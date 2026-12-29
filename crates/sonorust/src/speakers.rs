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
    for id in joining_order(&groups, &joins) {
        let member = device(&id)?;
        bring_in(member, lead.uuid(), &groups, chosen)?;
    }
    Ok(lead)
}

/// Wie een groep leidt komt als laatste, zodat de rest van die groep al over is.
fn joining_order(groups: &[Group], joins: &[String]) -> Vec<String> {
    let mut order = joins.to_vec();
    order.sort_by_key(|id| leader(groups, id) == *id);
    order
}

/// Laat een speaker meedoen met `lead`. Leidt hij een groep met speakers die niet meegaan, dan stapt
/// hij daar eerst uit, zodat die hun muziek houden.
fn bring_in(member: &Renderer, lead: &str, groups: &[Group], staying: &[String]) -> Result<(), String> {
    let led = groups.iter().find(|g| g.coordinator == member.uuid());
    let leaves_others = led.is_some_and(|g| g.members.iter().any(|m| !staying.contains(&m.uuid)));
    if leaves_others { member.leave_group() } else { Ok(()) }
        .and_then(|()| member.join(lead))
        .map_err(|e| tf!("{} kon niet meedoen: {}", "{} couldn't join: {}", member.name, explain(&e)))
}

/// Wat er moet gebeuren om van een groep een andere te maken.
#[derive(Debug, PartialEq, Eq)]
struct Change {
    lead: String,
    joins: Vec<String>,
    /// De leider als laatste. Dan neemt een van de anderen de muziek over.
    leaves: Vec<String>,
}

fn change(groups: &[Group], around: &str, wanted: &[String]) -> Change {
    let lead = leader(groups, around);
    let now: Vec<String> = groups
        .iter()
        .find(|g| g.coordinator == lead)
        .map_or_else(|| vec![lead.clone()], |g| g.members.iter().map(|m| m.uuid.clone()).collect());
    let joins: Vec<String> = wanted.iter().filter(|id| !now.contains(id)).cloned().collect();
    let mut leaves: Vec<String> = now.into_iter().filter(|id| !wanted.contains(id)).collect();
    leaves.sort_by_key(|id| *id == lead);
    Change { joins: joining_order(groups, &joins), leaves, lead }
}

/// Verandert de groep waar `around` in zit, zodat precies `wanted` erin zit. De muziek van die groep
/// speelt door. Daarom komt er eerst bij wie erbij moet, en gaat er dan pas uit wie eruit moet.
pub fn regroup(speakers: &[Speaker], around: &str, wanted: &[String]) -> Result<(), String> {
    if wanted.is_empty() {
        return Err(t!("er is geen speaker gekozen", "no speaker is chosen").into());
    }
    apply(speakers, &groups_of(speakers, around)?, around, wanted)
}

/// Zet alle speakers die er zijn bij de groep van `around`, en geeft terug welke dat zijn.
pub fn group_all(speakers: &[Speaker], around: &str) -> Result<Vec<String>, String> {
    let groups = groups_of(speakers, around)?;
    let there: Vec<String> = speakers.iter().map(|s| s.id().to_owned()).filter(|id| is_there(&groups, id)).collect();
    apply(speakers, &groups, around, &there).map(|()| there)
}

fn groups_of(speakers: &[Speaker], id: &str) -> Result<Vec<Group>, String> {
    let speaker = speakers.iter().find(|s| s.id() == id);
    let speaker = speaker.ok_or(t!("een speaker is verdwenen", "a speaker has disappeared"))?;
    speaker.device.groups().map_err(|e| explain(&e))
}

/// Of Sonos de speaker ziet. Staat hij uit, dan hoeven we niet te wachten tot hij niet antwoordt.
fn is_there(groups: &[Group], id: &str) -> bool {
    groups.iter().any(|g| g.members.iter().any(|m| m.uuid == id))
}

fn apply(speakers: &[Speaker], groups: &[Group], around: &str, wanted: &[String]) -> Result<(), String> {
    let device = |id: &str| {
        let found = speakers.iter().find(|s| s.id() == id).map(|s| &s.device);
        let found = found.ok_or_else(|| t!("een speaker is verdwenen", "a speaker has disappeared").to_owned())?;
        if is_there(groups, id) {
            Ok(found)
        } else {
            Err(tf!("{} is niet bereikbaar", "{} can't be reached", found.name))
        }
    };
    let Change { lead, joins, leaves } = change(groups, around, wanted);
    let mut trouble = Vec::new();
    let mut joined = 0;
    for id in &joins {
        match device(id).and_then(|d| bring_in(d, &lead, groups, wanted)) {
            Ok(()) => joined += 1,
            Err(why) => trouble.push(why),
        }
    }
    // Kon niemand erbij, dan zou de muziek stoppen als iedereen eruit gaat.
    let stays = groups.iter().any(|g| g.coordinator == lead && g.members.iter().any(|m| wanted.contains(&m.uuid)));
    if stays || joined > 0 {
        for id in &leaves {
            let result = device(id).and_then(|d| {
                d.leave_group()
                    .map_err(|e| tf!("{} bleef in de groep: {}", "{} stayed in the group: {}", d.name, explain(&e)))
            });
            trouble.extend(result.err());
        }
    }
    if trouble.is_empty() { Ok(()) } else { Err(trouble.join(". ")) }
}

/// Haalt alle groepen uit elkaar. Wat er speelt blijft klinken op de speaker die de groep leidde.
pub fn ungroup_all(speakers: &[Speaker]) -> Result<(), String> {
    // De eerste kan uit staan, en dan weet een andere het ook.
    let groups = speakers.iter().find_map(|s| s.device.groups().ok());
    let groups = groups.ok_or(t!("geen enkele speaker is bereikbaar", "none of the speakers can be reached"))?;
    let mut trouble = Vec::new();
    for speaker in speakers.iter().filter(|s| leader(&groups, s.id()) != s.id()) {
        if let Err(error) = speaker.device.leave_group() {
            let name = &speaker.device.name;
            trouble.push(tf!("{name} bleef in de groep: {}", "{name} stayed in the group: {}", explain(&error)));
        }
    }
    if trouble.is_empty() { Ok(()) } else { Err(trouble.join(". ")) }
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
    fn a_change_keeps_the_music_going() {
        let groups = [group(&["A", "B"]), group(&["C", "D"]), group(&["E"])];
        // B eruit en E erbij: A blijft leiden.
        let found = change(&groups, "B", &ids(&["A", "E"]));
        assert_eq!(found, Change { lead: "A".into(), joins: ids(&["E"]), leaves: ids(&["B"]) });
        // Alles naar een andere kamer: de leider gaat er als laatste uit.
        let found = change(&groups, "A", &ids(&["E"]));
        assert_eq!(found, Change { lead: "A".into(), joins: ids(&["E"]), leaves: ids(&["B", "A"]) });
        // Van een andere groep komt de leider als laatste.
        let found = change(&groups, "A", &ids(&["A", "B", "C", "D"]));
        assert_eq!(found, Change { lead: "A".into(), joins: ids(&["D", "C"]), leaves: vec![] });
    }

    #[test]
    fn separate_speakers_are_joined() {
        assert_eq!(plan(&[group(&["A"]), group(&["B"])], &ids(&["A", "B"])), Some(("A".into(), false, ids(&["B"]))));
        assert_eq!(plan(&[], &[]), None);
    }
}
