//! Watches network speakers for a while and prints each change in what they're playing. Only
//! reads; changes nothing.
//! `cargo run -p airtandem-audio --example watch -- 60 "Kitchen" "Living Room"`

use std::time::{Duration, Instant};

fn main() {
    let mut args = std::env::args().skip(1);
    let seconds: u64 = args.next().and_then(|s| s.parse().ok()).expect("seconds to watch");
    let names: Vec<String> = args.collect();
    let renderers: Vec<_> =
        airtandem_upnp::discover(Duration::from_secs(4)).into_iter().filter(|r| names.contains(&r.name)).collect();
    println!("watching {}", renderers.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", "));
    let started = Instant::now();
    let mut last = vec![String::new(); renderers.len()];
    while started.elapsed() < Duration::from_secs(seconds) {
        for (renderer, last) in renderers.iter().zip(&mut last) {
            let state = renderer.state().map(|s| format!("{s:?}")).unwrap_or_else(|e| e.to_string());
            let uri = renderer.position().map(|p| p.uri).unwrap_or_default();
            let now = format!("{state} {uri}");
            if now != *last {
                println!("{:>5.1} s  {}: {now}", started.elapsed().as_secs_f32(), renderer.name);
                *last = now;
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}
