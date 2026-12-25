//! Shows what every Sonos speaker is doing. With `join A B`, speaker A joins B's group first.
use airtandem_upnp::{Renderer, discover};

fn main() {
    let all: Vec<Renderer> =
        discover(std::time::Duration::from_secs(3)).into_iter().filter(Renderer::is_sonos).collect();
    let groups = || all.first().and_then(|s| s.groups().ok()).unwrap_or_default();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [command, a, b] = args.as_slice()
        && command == "join"
    {
        let find = |name: &str| all.iter().find(|s| s.name == name).expect("no such speaker");
        let lead = groups().into_iter().find(|g| g.members.iter().any(|m| m.uuid == find(b).uuid())).expect("no group");
        println!("join: {:?}", find(a).join(&lead.coordinator));
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
    for s in &all {
        let p = s.position().unwrap_or_default();
        println!("{} | volume {:?} | {:?} | {} | {:?}", s.name, s.volume(), s.state().ok(), p.uri, p.position_ms);
    }
    for g in groups() {
        let names: Vec<_> = g.members.iter().map(|m| m.name.as_str()).collect();
        let lead = g.members.iter().find(|m| m.uuid == g.coordinator).map_or("?", |m| &m.name);
        println!("group led by {lead}: {}", names.join(" + "));
    }
}
