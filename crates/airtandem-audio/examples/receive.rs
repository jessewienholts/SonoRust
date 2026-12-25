//! Runs a receiver that other computers can find and send audio to, without playing anything.
//! Prints how much audio arrives each second and how loud it is.
//!
//! `cargo run -p airtandem-audio --example receive -- 30` listens for 30 seconds.

use std::{
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use airtandem_upnp::{AudioStream, Receiver, ReceiverCommand, ReceiverHandler};

fn main() {
    let seconds: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(30);
    let handler: ReceiverHandler = Arc::new(|command| {
        println!("asked: {command:?}");
        if let ReceiverCommand::Play(uri) = command {
            thread::spawn(move || {
                let mut stream = match AudioStream::open(&uri) {
                    Ok(stream) => stream,
                    Err(error) => return println!("couldn't open the stream: {error}"),
                };
                println!("receiving at {} Hz", stream.rate());
                let mut samples = Vec::new();
                let (mut frames, mut peak, mut since) = (0usize, 0f32, Instant::now());
                loop {
                    match stream.read(&mut samples) {
                        Ok(0) | Err(_) => return println!("the stream ended"),
                        Ok(n) => {
                            frames += n / 2;
                            peak = samples.iter().fold(peak, |m, s| m.max(s.abs()));
                        }
                    }
                    if since.elapsed() >= Duration::from_secs(1) {
                        println!("{frames} frames, peak {peak:.2}");
                        (frames, peak, since) = (0, 0.0, Instant::now());
                    }
                }
            });
        }
    });
    let receiver = Receiver::start("AirTandem test receiver", "uuid:airtandem-test-receiver", 50, handler)
        .expect("the receiver should start");
    println!("listening on port {} for {seconds} seconds", receiver.port());
    thread::sleep(Duration::from_secs(seconds));
}
