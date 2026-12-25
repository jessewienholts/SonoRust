//! Lists the Sonos speakers, groups and sources on the network. It only reads.
use airtandem_upnp::{discover, sonos};
use std::time::Duration;

fn main() {
    let speakers: Vec<_> = discover(Duration::from_secs(4)).into_iter().filter(|r| r.is_sonos()).collect();
    for s in &speakers {
        println!("{} volume {:?} state {:?}", s.name, s.volume(), s.state().ok());
    }
    let Some(first) = speakers.first() else { return println!("no Sonos speakers found") };
    match first.groups() {
        Ok(groups) => groups.iter().for_each(|g| {
            println!("group: {}", g.members.iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join(" + "));
        }),
        Err(e) => println!("groups: {e}"),
    }
    for id in [sonos::FAVOURITES, sonos::PLAYLISTS, sonos::LIBRARY, sonos::RADIO] {
        match first.browse(id, 0) {
            Ok((items, total)) => {
                let playable = items.iter().filter(|i| i.can_play()).count();
                println!("{id}: {total} in total, {} read, {playable} playable", items.len());
            }
            Err(e) => println!("{id}: {e}"),
        }
    }
}
