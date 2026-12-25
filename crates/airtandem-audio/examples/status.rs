//! Prints what one network speaker says it is doing. Only reads; changes nothing.
//! `cargo run -p airtandem-audio --example status -- "<speaker name>"`

fn main() {
    let name = std::env::args().nth(1).expect("a speaker name");
    let renderers = airtandem_upnp::discover(std::time::Duration::from_secs(4));
    let Some(renderer) = renderers.into_iter().find(|r| r.name == name) else {
        println!("not found");
        return;
    };
    println!("state: {:?}", renderer.state());
    match renderer.position() {
        Ok(p) => println!("uri: {:?}\nposition: {:?} of {:?}", p.uri, p.position_ms, p.duration_ms),
        Err(e) => println!("position: {e}"),
    }
    println!("volume: {:?}", renderer.volume());
}
