//! Wat SonoRust zelf onthoudt: hoe vaak je een bron gebruikt, en je eigen radiostreams.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, OnceLock, PoisonError},
};

use airtandem_upnp::sonos::Item;
use serde_json::{Value, json};

use crate::{lang::t, services};

/// Groter is een lijst met radiostreams nooit.
pub const LIST_LIMIT: u64 = 1_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stream {
    pub title: String,
    pub url: String,
}

impl Stream {
    /// Of de naam alleen het adres van de server is.
    pub fn is_unnamed(&self) -> bool {
        self.title == host(&self.url)
    }

    pub fn item(&self) -> Item {
        Item {
            id: "R:0/0/0".into(),
            title: self.title.clone(),
            class: "object.item.audioItem.audioBroadcast".into(),
            uri: format!("x-rincon-mp3radio://{}", self.url),
            ..Item::default()
        }
    }
}

/// Speakers om in een keer samen te zetten.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedGroup {
    pub name: String,
    /// De unieke namen van de speakers, want de naam van een kamer kan veranderen.
    pub speakers: Vec<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Own {
    uses: BTreeMap<String, u64>,
    streams: Vec<Stream>,
    /// Wat de gebruiker in de bronnenlijst heeft vastgezet (`true`) of eruit heeft gehaald (`false`).
    pins: BTreeMap<String, bool>,
    groups: Vec<SavedGroup>,
}

fn file() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("USERPROFILE")?).join(".sonorust").join("bronnen.json"))
}

fn own() -> MutexGuard<'static, Own> {
    static OWN: OnceLock<Mutex<Own>> = OnceLock::new();
    OWN.get_or_init(|| {
        let saved = file().and_then(|f| fs::read_to_string(f).ok()).and_then(|text| parse(&text));
        Mutex::new(saved.unwrap_or_default())
    })
    .lock()
    .unwrap_or_else(PoisonError::into_inner)
}

fn parse(text: &str) -> Option<Own> {
    let saved: Value = serde_json::from_str(text).ok()?;
    let uses = saved["gebruik"].as_object()?.iter().filter_map(|(k, v)| Some((k.clone(), v.as_u64()?))).collect();
    let streams = saved["streams"].as_array()?.iter();
    let streams = streams
        .filter_map(|s| Some(Stream { title: s["naam"].as_str()?.into(), url: s["adres"].as_str()?.into() }))
        .collect();
    // Bestanden van oudere versies hebben dit nog niet.
    let pins = saved["vast"].as_object().into_iter().flatten();
    let pins = pins.filter_map(|(k, v)| Some((k.clone(), v.as_bool()?))).collect();
    let groups = saved["groepen"].as_array().into_iter().flatten();
    let groups = groups
        .filter_map(|g| {
            let speakers = g["speakers"].as_array()?.iter().filter_map(|s| Some(s.as_str()?.to_owned())).collect();
            Some(SavedGroup { name: g["naam"].as_str()?.into(), speakers })
        })
        .collect();
    Some(Own { uses, streams, pins, groups })
}

fn write(own: &Own) -> String {
    let streams: Vec<Value> = own.streams.iter().map(|s| json!({"naam": s.title, "adres": s.url})).collect();
    let groups: Vec<Value> = own.groups.iter().map(|g| json!({"naam": g.name, "speakers": g.speakers})).collect();
    json!({"gebruik": own.uses, "streams": streams, "vast": own.pins, "groepen": groups}).to_string()
}

fn save(own: &Own) {
    let done = file().and_then(|file| {
        fs::create_dir_all(file.parent()?).ok()?;
        // Eerst ernaast schrijven, zodat het bestand nooit half is.
        let fresh = file.with_extension("nieuw");
        fs::write(&fresh, write(own)).ok()?;
        fs::rename(fresh, file).ok()
    });
    if done.is_none() {
        tracing::warn!("couldn't save the sources");
    }
}

pub fn uses(key: &str) -> u64 {
    own().uses.get(key).copied().unwrap_or(0)
}

pub fn count_use(key: &str) {
    let mut own = own();
    *own.uses.entry(key.to_owned()).or_insert(0) += 1;
    save(&own);
}

/// Of iets is vastgezet (`true`), weggehaald (`false`), of geen van beide.
pub fn pin(key: &str) -> Option<bool> {
    own().pins.get(key).copied()
}

pub fn set_pin(key: &str, pin: Option<bool>) {
    let mut own = own();
    match pin {
        Some(pin) => own.pins.insert(key.to_owned(), pin),
        None => own.pins.remove(key),
    };
    save(&own);
}

pub fn groups() -> Vec<SavedGroup> {
    own().groups.clone()
}

/// Bewaart een groep, in plaats van een met dezelfde naam.
pub fn save_group(group: SavedGroup) {
    let mut own = own();
    own.groups.retain(|g| g.name.to_lowercase() != group.name.to_lowercase());
    own.groups.push(group);
    own.groups.sort_by_key(|g| g.name.to_lowercase());
    save(&own);
}

pub fn remove_group(name: &str) {
    let mut own = own();
    own.groups.retain(|g| g.name != name);
    save(&own);
}

pub fn streams() -> Vec<Stream> {
    own().streams.clone()
}

/// Voegt streams toe die er nog niet zijn, en geeft de plek van de eerste.
pub fn add_streams(new: Vec<Stream>) -> usize {
    let mut own = own();
    let first = new.first().map(|s| s.url.clone());
    for stream in new {
        if !own.streams.iter().any(|s| s.url == stream.url) {
            own.streams.push(stream);
        }
    }
    save(&own);
    own.streams.iter().position(|s| Some(&s.url) == first.as_ref()).unwrap_or(0)
}

pub fn remove_stream(uri: &str) {
    let mut own = own();
    own.streams.retain(|s| s.item().uri != uri);
    save(&own);
}

fn is_web(url: &str) -> bool {
    url.parse::<url::Url>().is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.has_host())
}

/// De naam van de server, voor een stream die zelf geen naam geeft.
fn host(url: &str) -> String {
    url.parse::<url::Url>().ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_else(|| url.to_owned())
}

/// De naam zonder servernummer, zoals `(#1)` of `(#2 - 31/500)`.
fn plain_title(title: &str) -> String {
    let title = title.trim();
    let Some((before, rest)) = title.split_once("(#") else {
        return title.to_owned();
    };
    let Some((number, after)) = rest.split_once(')') else {
        return title.to_owned();
    };
    if !number.starts_with(|c: char| c.is_ascii_digit()) {
        return title.to_owned();
    }
    let (before, after) = (before.trim_end(), after.trim_start());
    let gap = if before.is_empty() || after.is_empty() || after.starts_with(':') { "" } else { " " };
    format!("{before}{gap}{after}")
}

/// Leest een PLS- of M3U-lijst. Streams met dezelfde naam zijn reserveservers, dus daarvan telt de eerste.
fn parse_list(text: &str) -> Vec<Stream> {
    let mut found: Vec<Stream> = Vec::new();
    let mut add = |title: &str, url: &str| {
        let title = Some(plain_title(title)).filter(|t| !t.is_empty()).unwrap_or_else(|| host(url));
        if is_web(url) && !found.iter().any(|s| s.title == title || s.url == url) {
            found.push(Stream { title, url: url.to_owned() });
        }
    };
    let lines = || text.trim_start_matches('\u{feff}').lines().map(str::trim);
    if lines().any(|l| l.eq_ignore_ascii_case("[playlist]")) {
        let fields: BTreeMap<String, &str> =
            lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim().to_lowercase(), v.trim())).collect();
        let mut numbers: Vec<u32> =
            fields.keys().filter_map(|k| k.strip_prefix("file")).filter_map(|n| n.parse().ok()).collect();
        numbers.sort_unstable();
        for number in numbers {
            let title = fields.get(&format!("title{number}")).copied().unwrap_or_default();
            add(title, fields[&format!("file{number}")]);
        }
    } else {
        let mut title = "";
        for line in lines() {
            if let Some(info) = line.strip_prefix("#EXTINF:") {
                title = info.split_once(',').map_or("", |(_, t)| t);
            } else if !line.is_empty() && !line.starts_with('#') {
                add(title, line);
                title = "";
            }
        }
    }
    found
}

pub fn read_file(path: &Path) -> Result<Vec<Stream>, String> {
    let size = fs::metadata(path).map_err(|_| t!("het bestand is niet te lezen", "the file can't be read"))?.len();
    if size > LIST_LIMIT {
        return Err(t!(
            "het bestand is te groot voor een lijst met radiostreams",
            "the file is too big for a list of radio streams"
        )
        .into());
    }
    let data = fs::read(path).map_err(|_| t!("het bestand is niet te lezen", "the file can't be read"))?;
    // Oudere lijsten staan vaak nog in de tekencodering van voor UTF-8.
    let text = String::from_utf8(data).unwrap_or_else(|e| e.into_bytes().into_iter().map(char::from).collect());
    let found = parse_list(&text);
    if found.is_empty() {
        Err(t!("er staat geen radiostream in dit bestand", "there is no radio stream in this file").into())
    } else {
        Ok(found)
    }
}

/// Kijkt wat er op een adres staat: een lijst met streams, of een stream zelf.
pub fn read_address(address: &str) -> Result<Vec<Stream>, String> {
    let address = address.trim();
    let url = if address.contains("://") { address.to_owned() } else { format!("http://{address}") };
    if address.is_empty() || !is_web(&url) {
        return Err(t!("dit is geen geldig internetadres", "this isn't a valid internet address").into());
    }
    let page = services::look(&url)?;
    if let Some(text) = page.list.filter(|t| !t.contains("#EXT-X-")) {
        let found = parse_list(&text);
        return if found.is_empty() {
            Err(t!("er staat geen radiostream op dit adres", "there is no radio stream at this address").into())
        } else {
            Ok(found)
        };
    }
    let title = page.name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| host(&url));
    Ok(vec![Stream { title, url }])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_pls_and_m3u() {
        let pls = "[playlist]\r\nNumberOfEntries=3\r\nFile1=http://a.nl/1\r\nTitle1=Een\r\nFile2=http://b.nl/1\r\n\
                   Title2=Een\r\nFile10=https://c.nl/x?y=z\r\n";
        let found = parse_list(pls);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0], Stream { title: "Een".into(), url: "http://a.nl/1".into() });
        assert_eq!(found[1], Stream { title: "c.nl".into(), url: "https://c.nl/x?y=z".into() });
        let m3u = "#EXTM3U\n#EXTINF:-1,Zender, live\nhttp://a.nl/live\nC:\\muziek\\lied.mp3\n";
        assert_eq!(parse_list(m3u), [Stream { title: "Zender, live".into(), url: "http://a.nl/live".into() }]);
        assert!(parse_list("<html>").is_empty());
    }

    #[test]
    fn leaves_out_server_numbers() {
        assert_eq!(plain_title("SomaFM: Groove (#1): Beats"), "SomaFM: Groove: Beats");
        assert_eq!(plain_title("(#2 - 31/500) Zender"), "Zender");
        assert_eq!(plain_title("Zender (#een)"), "Zender (#een)");
    }

    #[test]
    fn saved_sources_come_back() {
        let own = Own {
            uses: BTreeMap::from([("dienst:9".into(), 3)]),
            streams: vec![Stream { title: "É".into(), url: "http://a".into() }],
            pins: BTreeMap::from([("dienst:9".into(), true), ("dienst:2".into(), false)]),
            groups: vec![SavedGroup { name: "Beneden".into(), speakers: vec!["A".into(), "B".into()] }],
        };
        assert_eq!(parse(&write(&own)), Some(own));
        let older = parse(r#"{"gebruik":{"FV:2":4},"streams":[]}"#).unwrap();
        assert_eq!((older.uses.len(), older.pins.len(), older.groups.len()), (1, 0, 0));
    }

    #[test]
    fn refuses_what_is_no_web_address() {
        assert!(read_address("").is_err());
        assert!(read_address("file:///c:/x.pls").is_err());
    }
}
