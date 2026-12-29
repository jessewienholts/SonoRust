//! De speakers, hun groepen, en foutmeldingen in gewone taal. Alles hier wacht op het netwerk en
//! hoort dus op een eigen thread.

use std::{thread, time::Duration};

use airtandem_upnp::{
    Error, Renderer, TransportState, discover,
    sonos::{Battery, FAVOURITE_CHANGED, Group, Member, QUEUE_CHANGED, System},
};

use crate::{
    lang::{t, tf},
    now::{Now, tv_text},
};

#[derive(Clone)]
pub struct Speaker {
    pub device: Renderer,
    /// Of Sonos hem nu ziet. Een draagbare speaker die uit staat blijft wel in de lijst.
    pub online: bool,
    pub volume: Option<u8>,
    /// Of het volume vaststaat, omdat een versterker erachter het regelt.
    pub fixed: bool,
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

fn members(system: &System) -> impl Iterator<Item = &Member> {
    system.groups.iter().flat_map(|g| &g.members)
}

fn knows(system: &System, uuid: &str) -> bool {
    members(system).any(|m| m.uuid == uuid) || system.hidden.iter().chain(&system.vanished).any(|id| id == uuid)
}

/// De Sonos-systemen waar deze speakers bij horen. Meestal is dat er een, maar oude en nieuwe
/// speakers kunnen ook los van elkaar in huis staan.
fn systems(devices: &[Renderer]) -> Vec<System> {
    let mut found: Vec<System> = devices.iter().find_map(|d| d.system().ok()).into_iter().collect();
    let strangers: Vec<&Renderer> = devices.iter().filter(|d| !found.iter().any(|s| knows(s, d.uuid()))).collect();
    let others: Vec<(&str, System)> = thread::scope(|threads| {
        let tasks: Vec<_> =
            strangers.into_iter().map(|d| threads.spawn(|| Some((d.uuid(), d.system().ok()?)))).collect();
        tasks.into_iter().filter_map(|t| t.join().ok().flatten()).collect()
    });
    for (uuid, system) in others {
        if !found.iter().any(|s| knows(s, uuid)) {
            found.push(system);
        }
    }
    found
}

/// Haalt op welke speakers wel bij het systeem horen, maar bij het zoeken niet antwoordden.
fn missing(systems: &[System], devices: &[Renderer]) -> Vec<Renderer> {
    let missed = systems.iter().flat_map(members).filter(|m| !devices.iter().any(|d| d.uuid() == m.uuid));
    let places: Vec<url::Url> = missed.filter_map(|m| m.location.parse().ok()).collect();
    thread::scope(|threads| {
        let tasks: Vec<_> = places.iter().map(|p| threads.spawn(|| Renderer::from_location(p).ok())).collect();
        tasks.into_iter().filter_map(|t| t.join().ok().flatten()).collect()
    })
}

/// Leest volume, groep en afspeelstatus opnieuw. Speakers die er zijn bijgekomen komen er ook in.
/// Leeg als geen enkele speaker antwoordt. Zet speakers die er zijn voorop, dan gaat het het snelst.
pub fn read(mut devices: Vec<Renderer>) -> Vec<Speaker> {
    let systems = systems(&devices);
    if systems.is_empty() {
        return Vec::new();
    }
    let new = missing(&systems, &devices);
    devices.extend(new);
    // Een speaker kan intussen de tweede van een stereopaar zijn geworden.
    devices.retain(|d| !systems.iter().any(|s| s.hidden.iter().any(|id| id == d.uuid())));
    let groups: Vec<Group> = systems.into_iter().flat_map(|s| s.groups).collect();
    let mut speakers: Vec<Speaker> = thread::scope(|threads| {
        let tasks: Vec<_> = devices.into_iter().map(|device| threads.spawn(|| read_one(device, &groups))).collect();
        tasks.into_iter().filter_map(|t| t.join().ok()).collect()
    });
    // Alleen de leider van een groep weet of er iets speelt.
    let playing: Vec<String> = speakers.iter().filter(|s| s.playing).map(|s| s.id().to_owned()).collect();
    for speaker in &mut speakers {
        speaker.playing = playing.contains(&speaker.coordinator);
        if let Some(now) = speaker.now.as_mut().filter(|n| airtandem_upnp::sonos::inputs::is_tv(&n.source.asked)) {
            now.quality = speaker.device.tv_sound().map(tv_text).unwrap_or_default();
        }
    }
    speakers.sort_by_cached_key(|s| (s.device.name.to_lowercase(), s.device.id.clone()));
    speakers
}

fn read_one(mut device: Renderer, groups: &[Group]) -> Speaker {
    let coordinator = leader(groups, device.uuid());
    let member = groups.iter().flat_map(|g| &g.members).find(|m| m.uuid == device.uuid());
    let Some(member) = member else {
        return Speaker {
            online: false,
            volume: None,
            fixed: false,
            playing: false,
            coordinator,
            now: None,
            battery: None,
            device,
        };
    };
    if !member.name.is_empty() {
        device.name.clone_from(&member.name);
    }
    let volume = device.volume();
    // Een vast volume meldt de speaker altijd als 100, dus anders hoeft de vraag niet.
    let fixed = volume == Some(100) && device.has_fixed_volume().unwrap_or(false);
    let leads = coordinator == device.uuid();
    let playing = leads && matches!(device.state(), Ok(TransportState::Playing | TransportState::Transitioning));
    let now = if playing { device.playing().ok().map(Now::new) } else { None };
    Speaker { online: true, volume, fixed, playing, coordinator, now, battery: member.battery, device }
}

/// De speakers die vanzelf gekozen worden: alles wat speelt, en anders alles wat aan staat.
pub fn automatic(speakers: &[Speaker]) -> Vec<String> {
    let any = speakers.iter().any(|s| s.playing);
    speakers.iter().filter(|s| s.playing || !any && s.online).map(|s| s.id().to_owned()).collect()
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
    let lead = chosen.iter().find(|id| leader(groups, id) == **id).or_else(|| chosen.first())?;
    Some(plan_around(groups, lead, chosen))
}

/// Als [`plan`], met een vaste leider.
fn plan_around(groups: &[Group], lead: &str, chosen: &[String]) -> (String, bool, Vec<String>) {
    let mates: Vec<String> = groups
        .iter()
        .find(|g| g.members.iter().any(|m| m.uuid == lead))
        .map(|g| g.members.iter().map(|m| m.uuid.clone()).collect())
        .unwrap_or_default();
    // Wie niet gekozen is houdt zijn muziek: dan stapt de leider uit de groep, niet de rest.
    let leaves = leader(groups, lead) != lead || mates.iter().any(|m| !chosen.contains(m));
    let joins = chosen.iter().filter(|id| **id != lead && (leaves || !mates.contains(id))).cloned().collect();
    (lead.to_owned(), leaves, joins)
}

/// Zet precies de gekozen speakers samen in een groep, en geeft de leider terug.
pub fn gather(speakers: &[Speaker], chosen: &[String]) -> Result<Renderer, String> {
    gather_around(speakers, None, chosen)
}

/// Als [`gather`]. Met een `lead` leidt die speaker de groep.
pub fn gather_around(speakers: &[Speaker], lead: Option<&str>, chosen: &[String]) -> Result<Renderer, String> {
    let device = |id: &str| {
        speakers
            .iter()
            .find(|s| s.id() == id)
            .map(|s| &s.device)
            .ok_or_else(|| t!("een speaker is verdwenen", "a speaker has disappeared").to_owned())
    };
    let first = chosen.first().ok_or(t!("er is geen speaker gekozen", "no speaker is chosen"))?;
    let groups = device(first)?.groups().map_err(|e| explain(&e))?;
    let (lead, leaves, joins) = match lead {
        Some(lead) => plan_around(&groups, lead, chosen),
        None => plan(&groups, chosen).ok_or(t!("er is geen speaker gekozen", "no speaker is chosen"))?,
    };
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
    use super::*;

    fn group(ids: &[&str]) -> Group {
        let members =
            ids.iter().map(|id| Member { uuid: (*id).into(), name: (*id).into(), ..Member::default() }).collect();
        Group { coordinator: ids[0].into(), members }
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn a_system_knows_speakers_it_lost() {
        let system = System { groups: vec![group(&["A", "B"])], hidden: ids(&["C"]), vanished: ids(&["D"]) };
        assert_eq!(["A", "B", "C", "D", "E"].map(|id| knows(&system, id)), [true, true, true, true, false]);
    }

    #[test]
    fn a_soundbar_leads_when_it_plays_the_tv() {
        let groups = [group(&["A", "TV"]), group(&["B"])];
        assert_eq!(plan_around(&groups, "TV", &ids(&["B", "TV"])), ("TV".into(), true, ids(&["B"])));
        assert_eq!(plan_around(&groups, "TV", &ids(&["TV", "A"])), ("TV".into(), true, ids(&["A"])));
        assert_eq!(plan_around(&[group(&["TV", "A"])], "TV", &ids(&["A", "TV"])), ("TV".into(), false, vec![]));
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
