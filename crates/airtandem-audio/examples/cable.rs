//! Plays a tone into VB-Audio's virtual cable and captures it from the cable's other end, which
//! tests local playback and input capture without making a sound anyone can hear.
//! `cargo run -p airtandem-audio --example cable`

#[cfg(windows)]
fn main() {
    use std::time::Duration;

    use airtandem_audio::{Hub, windows};
    let find = |direction, name: &str| {
        windows::devices(direction).unwrap().into_iter().find(|d| d.name.starts_with(name)).map(|d| d.id)
    };
    let (Some(cable_in), Some(cable_out)) =
        (find(windows::Direction::Output, "CABLE Input"), find(windows::Direction::Input, "CABLE Output"))
    else {
        println!("VB-Audio Virtual Cable isn't installed");
        return;
    };
    let tone = Hub::new();
    let output = windows::LocalOutput::start(Some(cable_in), tone.tap(0), windows::Gain::new(0.5), 0).unwrap();
    let heard = Hub::new();
    let mut tap = heard.tap(0);
    let capture =
        windows::Capture::start(windows::Source::Input { device: Some(cable_out) }, false, heard.clone()).unwrap();
    // A second of 440 Hz, pushed in real time.
    for block in 0..50 {
        let samples: Vec<f32> = (0..882)
            .flat_map(|i| {
                let t = (block * 882 + i) as f32 / 44_100.0;
                let s = (t * 440.0 * std::f32::consts::TAU).sin();
                [s, s]
            })
            .collect();
        tone.push(&samples);
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(300));
    drop((output, capture));
    let mut buffer = vec![0.0; 44_100 * 2 * 3];
    let got = tap.take(&mut buffer);
    let peak = buffer[..got].iter().fold(0.0f32, |p, s| p.max(s.abs()));
    println!("captured {} ms from the cable, peak {peak:.3} (sent at 0.5)", got / 2 * 1000 / 44_100);
}

#[cfg(not(windows))]
fn main() {}
