//! Geluid van deze pc naar een groep speakers sturen. De leider van de groep haalt het op, en Sonos
//! houdt de andere speakers gelijk. Naar het voorbeeld van AirTandem (MIT).

use std::{
    sync::{Arc, Mutex, PoisonError},
    thread,
    time::{Duration, Instant},
};

use airtandem_audio::{
    Hub, TapCloser, WavStream,
    windows::{Capture, Quiet, Scope, Source},
};
use airtandem_upnp::{Body, Metadata, Open, Relay, Renderer, TransportState};

use crate::{lang::t, speakers::explain};

type Closers = Arc<Mutex<Option<Vec<TapCloser>>>>;

/// Zolang dit bestaat klinkt het geluid alleen op de speakers, en niet ook op deze pc.
pub struct Live {
    capture: Capture,
    relay: Relay,
    closers: Closers,
    url: String,
    lead: Renderer,
    /// Wordt als laatste opgeruimd, zodat de pc pas weer klinkt als de stream weg is.
    _quiet: Option<Quiet>,
}

impl Live {
    pub fn start(source: Source, title: &str, lead: Renderer) -> Result<Self, String> {
        // Eerst stil op de pc, zodat het nooit op twee plekken tegelijk klinkt.
        let scope = match source {
            Source::App { pid } => Some(Scope::Tree(pid)),
            Source::AllBut { pid } => Some(Scope::AllBut(pid)),
            _ => None,
        };
        let quiet = scope.map(Quiet::start);
        let hub = Hub::new();
        let capture = Capture::start(source, quiet.is_some(), Arc::clone(&hub)).map_err(|_| {
            t!("het geluid van die app kon niet worden opgevangen", "the sound of that app couldn't be captured")
                .to_owned()
        })?;
        let failed = |_| t!("de stream kon niet worden klaargezet", "the stream couldn't be set up").to_owned();
        let relay = Relay::start(lead.address).map_err(failed)?;
        let closers: Closers = Arc::new(Mutex::new(Some(Vec::new())));
        let opened = Arc::clone(&closers);
        let open: Open = Arc::new(move || {
            let tap = hub.tap(0);
            match opened.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
                Some(closers) => closers.push(tap.closer()),
                None => tap.closer().close(),
            }
            Ok(Body { reader: Box::new(WavStream::new(tap)), length: None })
        });
        let url = relay.publish("audio/wav", "wav", open).map_err(failed)?;
        // Vanaf hier ruimt `drop` op als het alsnog misgaat.
        let live = Self { capture, relay, closers, url, lead, _quiet: quiet };
        let didl = Metadata {
            title: title.to_owned(),
            artist: "SonoRust".into(),
            content_type: "audio/wav".into(),
            ..Metadata::default()
        }
        .didl(&live.url);
        for last in [false, true] {
            match live.lead.set_uri(&live.url, &didl).and_then(|()| live.lead.play()) {
                Ok(()) if live.took_over() => return Ok(live),
                Err(error) if last => return Err(explain(&error)),
                _ => thread::sleep(Duration::from_secs(1)),
            }
        }
        Err(t!(
            "de speaker begon niet met afspelen. Controleer of Windows Firewall SonoRust toestaat",
            "the speaker didn't start playing. Check that Windows Firewall allows SonoRust"
        )
        .into())
    }

    fn took_over(&self) -> bool {
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline {
            if self.relay.asked(&self.url) && self.lead.state().is_ok_and(|s| s == TransportState::Playing) {
                return true;
            }
            thread::sleep(Duration::from_millis(300));
        }
        false
    }

    /// Hoe de stream te herkennen is, om op een andere thread te vragen of hij nog speelt.
    pub fn check(&self) -> (Renderer, String) {
        (self.lead.clone(), self.url.clone())
    }

    pub fn is_capturing(&self) -> bool {
        self.capture.is_running()
    }

    /// Stopt de speaker, tenzij die inmiddels iets anders speelt.
    pub fn stop(self) {
        if self.lead.position().is_ok_and(|p| p.uri == self.url) {
            let _ = self.lead.stop();
        }
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.relay.withdraw(&self.url);
        for closer in self.closers.lock().unwrap_or_else(PoisonError::into_inner).take().into_iter().flatten() {
            closer.close();
        }
    }
}

/// Of de speaker onze stream nog speelt. Bij twijfel wel.
pub fn still_plays((lead, url): &(Renderer, String)) -> bool {
    match (lead.position(), lead.state()) {
        (Ok(position), Ok(state)) => position.uri == *url && state != TransportState::Stopped,
        _ => true,
    }
}
