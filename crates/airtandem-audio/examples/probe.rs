//! Lists apps and devices, then captures a source for two seconds and prints how loud it was.
//! Nothing is played or sent anywhere. `cargo run -p airtandem-audio --example probe [pid]`

#[cfg(windows)]
fn main() {
    use airtandem_audio::{Hub, windows};
    println!("apps: {:?}", windows::apps());
    for app in windows::apps().unwrap_or_default() {
        let now = windows::now_playing(&app.name, app.pid, true);
        let art = now.artwork.as_ref().map(|(kind, bytes)| format!("{kind}, {} bytes", bytes.len()));
        println!(
            "  {}: {:?} / {:?} / {:?}, playing {:?}, art {art:?}",
            app.name, now.title, now.artist, now.album, now.playing
        );
    }
    println!("system: {:?}", windows::system_now_playing(false).map(|n| n.describe()));
    println!("outputs: {:?}", windows::devices(windows::Direction::Output).map(|d| d.len()));
    println!("inputs: {:?}", windows::devices(windows::Direction::Input).map(|d| d.len()));
    let source = match std::env::args().nth(1).and_then(|p| p.parse().ok()) {
        Some(pid) => windows::Source::App { pid },
        None => windows::Source::System,
    };
    let hub = Hub::new();
    let mut tap = hub.tap(0);
    let capture = windows::Capture::start(source.clone(), false, hub.clone());
    println!("capture {source:?}: {:?}", capture.as_ref().map(|_| "running"));
    std::thread::sleep(std::time::Duration::from_secs(2));
    drop(capture);
    let mut buffer = vec![0.0; 44_100 * 2 * 3];
    let got = tap.take(&mut buffer);
    let peak = buffer[..got].iter().fold(0.0f32, |p, s| p.max(s.abs()));
    println!("captured {} ms, peak {peak:.3}", got / 2 * 1000 / 44_100);
}

#[cfg(not(windows))]
fn main() {}
