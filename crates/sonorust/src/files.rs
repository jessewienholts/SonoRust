//! Bestanden van deze pc op de speakers afspelen. De speaker haalt ze hier op, dus dat werkt zolang
//! SonoRust open is.

use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use airtandem_upnp::{Body, Metadata, Open, Relay, Renderer, sonos::Item};

use crate::{lang::t, speakers::explain};

/// Bestanden die een speaker kan afspelen, met hoe het soort heet.
const KINDS: [(&str, &str); 11] = [
    ("mp3", "audio/mpeg"),
    ("m4a", "audio/mp4"),
    ("mp4", "audio/mp4"),
    ("aac", "audio/aac"),
    ("flac", "audio/flac"),
    ("ogg", "audio/ogg"),
    ("oga", "audio/ogg"),
    ("wma", "audio/x-ms-wma"),
    ("wav", "audio/wav"),
    ("aif", "audio/aiff"),
    ("aiff", "audio/aiff"),
];

/// Zolang dit bestaat kan de speaker de bestanden ophalen.
pub struct Files {
    relay: Relay,
    urls: Vec<String>,
    lead: Renderer,
}

/// De filter voor het venster waarin je bestanden kiest, zoals `*.mp3;*.flac`.
pub fn pattern() -> String {
    KINDS.map(|(extension, _)| format!("*.{extension}")).join(";")
}

fn kind(path: &Path) -> Option<(&'static str, &'static str)> {
    let extension = path.extension()?.to_str()?;
    KINDS.into_iter().find(|(e, _)| e.eq_ignore_ascii_case(extension))
}

/// Zet nummer 2 voor nummer 10.
fn order(path: &Path) -> String {
    let mut key = String::new();
    let mut digits = String::new();
    for c in path.to_string_lossy().to_lowercase().chars().chain(['\0']) {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        if !digits.is_empty() {
            key += &format!("{digits:0>12}");
            digits.clear();
        }
        key.push(c);
    }
    key
}

impl Files {
    /// Vervangt de wachtrij van de groep die `lead` leidt door deze bestanden, en speelt ze af.
    /// Geeft ook terug hoeveel het er zijn.
    pub fn play(mut paths: Vec<PathBuf>, lead: Renderer) -> Result<(Self, usize), String> {
        paths.retain(|p| kind(p).is_some());
        paths.sort_by_cached_key(|p| order(p));
        if paths.is_empty() {
            return Err(t!("dit soort bestand kan Sonos niet afspelen", "Sonos can't play this kind of file").into());
        }
        let failed = |_| t!("de bestanden konden niet worden klaargezet", "the files couldn't be set up").to_owned();
        let relay = Relay::start(lead.address).map_err(failed)?;
        let mut files = Self { relay, urls: Vec::new(), lead };
        for (index, path) in paths.into_iter().enumerate() {
            let added = files.publish(path).map_err(failed).and_then(|item| {
                let result = if index == 0 { files.lead.play_item(&item) } else { files.lead.enqueue(&item) };
                result.map_err(|e| explain(&e))
            });
            if let Err(why) = added {
                files.stop();
                return Err(why);
            }
            if index == 0 && !files.is_fetched() {
                let _ = files.lead.stop();
                return Err(t!(
                    "de speaker haalde het bestand niet op. Controleer of Windows Firewall SonoRust toestaat",
                    "the speaker didn't fetch the file. Check that Windows Firewall allows SonoRust"
                )
                .into());
            }
        }
        let count = files.urls.len();
        Ok((files, count))
    }

    fn publish(&mut self, path: PathBuf) -> std::io::Result<Item> {
        let title = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let (extension, content_type) = kind(&path).unwrap_or_default();
        let open: Open = Arc::new(move || {
            let file = File::open(&path)?;
            let length = Some(file.metadata()?.len());
            Ok(Body { reader: Box::new(file), length })
        });
        let url = self.relay.publish(content_type, extension, open)?;
        let about = Metadata { title: title.clone(), content_type: content_type.into(), ..Metadata::default() };
        self.urls.push(url.clone());
        Ok(Item { title, metadata: about.didl(&url), uri: url, ..Item::default() })
    }

    /// Wacht tot de speaker het eerste bestand ophaalt.
    fn is_fetched(&self) -> bool {
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline {
            if self.urls.iter().any(|url| self.relay.asked(url)) {
                return true;
            }
            thread::sleep(Duration::from_millis(100));
        }
        false
    }

    /// Stopt de speaker als die nog een van de bestanden speelt.
    pub fn stop(self) {
        if self.lead.position().is_ok_and(|p| self.urls.contains(&p.uri)) {
            let _ = self.lead.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_go_in_the_order_people_expect() {
        let mut names = ["b.mp3", "10 x.mp3", "2 y.mp3", "A.mp3", "1.mp3"].map(PathBuf::from);
        names.sort_by_cached_key(|p| order(p));
        assert_eq!(names, ["1.mp3", "2 y.mp3", "10 x.mp3", "A.mp3", "b.mp3"].map(PathBuf::from));
    }

    #[test]
    fn only_sound_is_played() {
        assert_eq!(kind(Path::new("C:/x/Song.FLAC")), Some(("flac", "audio/flac")));
        assert_eq!((kind(Path::new("x.pdf")), kind(Path::new("mp3"))), (None, None));
        assert!(pattern().starts_with("*.mp3;*.m4a"));
    }
}
