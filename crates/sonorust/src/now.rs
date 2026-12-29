//! Wat er nu speelt: titel, artiest, zender en bitrate.
//!
//! Sonos meldt de bitrate niet. Die komt daarom van de zender zelf, of uit het begin van het geluid.

use airtandem_upnp::sonos::{Playing, inputs::TvSound};

use crate::{
    lang::{self, t},
    services::{self, Catalog},
};

/// Wat er op een groep speakers speelt, klaar om te tonen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Now {
    pub title: String,
    pub artist: String,
    /// Leeg als het geen radio is.
    pub station: String,
    pub radio: bool,
    /// Bitdiepte en samplefrequentie, als de speaker die meldt.
    pub quality: String,
    /// Waar de bitrate bij hoort.
    pub source: Source,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Source {
    /// Wat de speaker moest afspelen.
    pub asked: String,
    /// Wat hij daarvoor ophaalt.
    pub track: String,
    pub duration_ms: Option<u64>,
}

impl Now {
    pub fn new(playing: Playing) -> Self {
        let radio = playing.is_stream();
        let mut now = Self {
            radio,
            quality: quality(&playing.info),
            source: Source {
                asked: playing.uri.clone(),
                track: playing.track_uri.clone(),
                duration_ms: playing.duration_ms.filter(|&d| d > 0),
            },
            ..Self::default()
        };
        if playing.uri.starts_with("x-sonos-htastream:") {
            now.title = t!("Geluid van de tv", "TV sound").into();
            return now;
        }
        if playing.uri.starts_with("x-rincon-stream:") {
            now.title = t!("Lijningang", "Line-in").into();
            return now;
        }
        if radio {
            now.station = playing.station.trim().to_owned();
        }
        // Bij veel radio is de "titel" alleen het laatste stuk van het adres.
        let file_name = radio && (playing.title.is_empty() || playing.track_uri.contains(&playing.title));
        if !file_name && playing.title != now.station {
            now.title = playing.title;
            now.artist = playing.artist;
        }
        if now.title.is_empty() {
            (now.title, now.artist) = split_content(&playing.content, &now.station);
        }
        now
    }
}

/// Wat er van de tv binnenkomt, klaar om te tonen. Leeg als dat niet bekend is.
pub fn tv_text(sound: TvSound) -> String {
    match sound {
        TvSound::NoSignal => t!("geen signaal", "no signal").into(),
        TvSound::Silent => t!("geen geluid", "no sound").into(),
        TvSound::Format(name) => name,
    }
}

/// Haalt titel en artiest uit de tekst die een radiozender meestuurt.
fn split_content(content: &str, station: &str) -> (String, String) {
    let content = content.trim();
    // Zo meldt de speaker dat hij nog verbinding maakt.
    if content.starts_with("ZPSTR_") {
        return Default::default();
    }
    if content.contains('|') {
        let field = |name: &str| {
            content.split('|').find_map(|part| part.trim().strip_prefix(name)).unwrap_or_default().trim().to_owned()
        };
        let title = field("TITLE ");
        if !title.is_empty() {
            return (title, field("ARTIST "));
        }
    }
    // Begint de tekst met de naam van de zender, dan volgt het programma en geen artiest.
    if !station.is_empty() && content.get(..station.len()).is_some_and(|start| start.eq_ignore_ascii_case(station)) {
        let rest = &content[station.len()..];
        if rest.is_empty() {
            return Default::default();
        }
        if let Some(rest) = rest.strip_prefix(" - ") {
            return (rest.trim().to_owned(), String::new());
        }
    }
    match content.split_once(" - ") {
        Some((artist, title)) if !artist.trim().is_empty() && !title.trim().is_empty() => {
            (title.trim().to_owned(), artist.trim().to_owned())
        }
        _ => (content.trim_matches([' ', '-']).to_owned(), String::new()),
    }
}

/// Leest iets als `bd:16,sr:44100,c:3,l:1,d:0`.
fn quality(info: &str) -> String {
    let field = |name: &str| {
        let value = info.split(',').find_map(|f| f.trim().strip_prefix(name)?.strip_prefix(':'))?;
        value.parse::<u32>().ok().filter(|&v| v > 0)
    };
    match (field("bd"), field("sr")) {
        (Some(bits), Some(rate)) => {
            format!(
                "{bits} bit, {} kHz",
                (f64::from(rate) / 1000.0).to_string().replace('.', if lang::dutch() { "," } else { "." })
            )
        }
        _ => String::new(),
    }
}

/// Het webadres in het adres dat de speaker afspeelt, als dat erin staat.
fn web_address(uri: &str) -> Option<String> {
    if uri.starts_with("http://") || uri.starts_with("https://") {
        return Some(uri.to_owned());
    }
    let rest = ["x-rincon-mp3radio://", "hls-radio://", "aac://"].iter().find_map(|p| uri.strip_prefix(p))?;
    Some(if rest.starts_with("http://") || rest.starts_with("https://") {
        rest.to_owned()
    } else {
        format!("http://{rest}")
    })
}

/// De bitrate, bijvoorbeeld "192 kbps". Wacht op het internet, dus hoort op een eigen thread.
pub fn bitrate(source: &Source, catalog: Option<&Catalog>) -> Option<String> {
    let address = [&source.track, &source.asked]
        .into_iter()
        .find_map(|uri| web_address(uri))
        .or_else(|| [&source.track, &source.asked].into_iter().find_map(|uri| catalog?.address_of(uri)))?;
    services::bitrate(web_address(&address)?.as_str(), source.duration_ms)
}

/// De hoogste bitrate in een HLS-lijst, in bits per seconde.
pub fn hls_rate(list: &str) -> Option<u64> {
    list.lines()
        .filter_map(|l| l.trim().strip_prefix("#EXT-X-STREAM-INF:"))
        .filter_map(|l| {
            let field = |name: &str| l.split(',').find_map(|f| f.trim().strip_prefix(name)?.parse::<u64>().ok());
            field("AVERAGE-BANDWIDTH=").or_else(|| field("BANDWIDTH="))
        })
        .max()
}

/// Lengte in bytes, aantal samples en samplefrequentie van het MP3- of AAC-frame waar `data` mee begint.
fn frame(data: &[u8]) -> Option<(usize, u64, u64)> {
    const AAC: [u64; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];
    const V1: [usize; 15] = [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
    const V2: [usize; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    let &[a, b, c, d, e, f, ..] = data else {
        return None;
    };
    if a != 0xFF {
        return None;
    }
    if b & 0xF6 == 0xF0 {
        let rate = *AAC.get(usize::from(c >> 2 & 15))?;
        let length = usize::from(d & 3) << 11 | usize::from(e) << 3 | usize::from(f >> 5);
        return (length > 7).then_some((length, 1024, rate));
    }
    // Alleen laag 3, dus MP3.
    if b & 0xE6 != 0xE2 {
        return None;
    }
    let version = b >> 3 & 3;
    let rate = [44100, 48000, 32000].get(usize::from(c >> 2 & 3))?
        / match version {
            3 => 1,
            2 => 2,
            0 => 4,
            _ => return None,
        };
    let (kbps, samples) = if version == 3 { (V1, 1152) } else { (V2, 576) };
    let kbps = *kbps.get(usize::from(c >> 4)).filter(|&&k| k > 0)?;
    Some((samples / 8 * kbps * 1000 / rate + usize::from(c >> 1 & 1), samples as u64, rate as u64))
}

/// De gemiddelde bitrate van een stuk MP3 of AAC, in bits per seconde.
pub fn frame_rate(data: &[u8]) -> Option<u64> {
    let first = data.windows(2).enumerate().filter(|(_, w)| w[0] == 0xFF && w[1] & 0xE0 == 0xE0).map(|(i, _)| i);
    for start in first {
        let (mut at, mut frames, mut samples, mut rate) = (start, 0, 0, 0);
        while let Some((length, count, hz)) = data.get(at..).and_then(frame) {
            if at + length > data.len() || rate != 0 && rate != hz {
                break;
            }
            (at, frames, samples, rate) = (at + length, frames + 1, samples + count, hz);
        }
        // Een los frame kan toeval zijn.
        if frames >= 5 {
            return Some((at - start) as u64 * 8 * rate / samples);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn radio(content: &str) -> Now {
        Now::new(Playing {
            uri: "x-sonosapi-stream:r%3a1?sid=268".into(),
            station: "NPO Radio 2".into(),
            track_uri: "x-rincon-mp3radio://https://a.nl/radio2-bb-mp3".into(),
            title: "radio2-bb-mp3".into(),
            content: content.into(),
            ..Playing::default()
        })
    }

    #[test]
    fn reads_what_a_station_sends() {
        let now = radio("Queen - Bohemian Rhapsody");
        assert_eq!((now.title.as_str(), now.artist.as_str()), ("Bohemian Rhapsody", "Queen"));
        assert_eq!(now.station, "NPO Radio 2");
        let now = radio("NPO Radio 2 - NPO Radio 2 Top 2000 - NPO");
        assert_eq!((now.title.as_str(), now.artist.as_str()), ("NPO Radio 2 Top 2000 - NPO", ""));
        let now = radio("TYPE=SNG|TITLE Yesterday|ARTIST The Beatles|ALBUM Help!");
        assert_eq!((now.title.as_str(), now.artist.as_str()), ("Yesterday", "The Beatles"));
        assert_eq!(radio("ZPSTR_CONNECTING").title, "");
        assert_eq!(radio("NPO Radio 2").title, "");
    }

    #[test]
    fn a_track_has_no_station() {
        let now = Now::new(Playing {
            uri: "x-rincon-queue:R#0".into(),
            station: "x".into(),
            track_uri: "x-file-cifs://a/b.flac".into(),
            title: "Lied".into(),
            artist: "Zanger".into(),
            info: "bd:16,sr:44100,c:3,l:1,d:0".into(),
            ..Playing::default()
        });
        assert_eq!((now.title.as_str(), now.artist.as_str(), now.station.as_str()), ("Lied", "Zanger", ""));
        assert_eq!(now.quality, "16 bit, 44,1 kHz");
        assert_eq!(quality("bd:0,sr:0,c:0,l:0,d:0"), "");
    }

    #[test]
    fn finds_the_address_of_a_stream() {
        assert_eq!(web_address("x-rincon-mp3radio://https://a.nl/b").as_deref(), Some("https://a.nl/b"));
        assert_eq!(web_address("x-rincon-mp3radio://a.nl/b").as_deref(), Some("http://a.nl/b"));
        assert_eq!(web_address("x-sonos-spotify:x"), None);
    }

    #[test]
    fn works_out_the_rate_from_the_audio() {
        // MPEG 1 laag 3, 128 kbps, 44,1 kHz: 417 bytes per frame.
        let mut mp3 = vec![0xFF, 0xE3, 7];
        for _ in 0..10 {
            let mut one = vec![0u8; 417];
            one[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0]);
            mp3.extend(one);
        }
        assert_eq!(frame_rate(&mp3).map(|r| (r + 500) / 1000), Some(128));
        // AAC, 44,1 kHz, 372 bytes per frame.
        let mut one = vec![0u8; 372];
        one[..7].copy_from_slice(&[0xFF, 0xF1, 0x50, 0x80, 46, 128, 0xFC]);
        assert_eq!(frame_rate(&one.repeat(10)).map(|r| (r + 500) / 1000), Some(128));
        assert_eq!(frame_rate(&[0; 1000]), None);
    }

    #[test]
    fn takes_the_best_hls_rate() {
        let list = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=64000,CODECS=\"a\"\na\n\
                    #EXT-X-STREAM-INF:AVERAGE-BANDWIDTH=256000,BANDWIDTH=300000\nb\n";
        assert_eq!(hls_rate(list), Some(256_000));
        assert_eq!(hls_rate("#EXTM3U\n"), None);
    }
}
