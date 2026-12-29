//! Muziekdiensten zoals Spotify en Sonos Radio, via de Sonos Music API (SMAPI). Andere Sonos-apps,
//! zoals SoCo en Noson, doen dit net zo: de speaker zegt welke diensten er zijn, inloggen gaat in de
//! browser bij de dienst zelf, en de speaker speelt af met het account dat al aan Sonos gekoppeld is.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    io::Read,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, PoisonError},
    thread,
    time::{Duration, Instant},
};

use airtandem_upnp::{
    Renderer,
    sonos::{self, FAVOURITES, tags},
    xml::{Node, elements, escape},
};
use ureq::{
    Agent,
    tls::{RootCerts, TlsConfig, TlsProvider},
};

use crate::{
    lang::{self, t, tf},
    now, own, protect,
    speakers::explain,
};

const NAMESPACE: &str = "http://www.sonos.com/Services/1.1";
const PAGE: usize = 100;
const SPOTIFY: u32 = 9;
const DEEZER: u32 = 2;
const TIDAL: u32 = 174;
const APPLE_MUSIC: u32 = 204;
const SONOS_RADIO: u32 = 303;
const TUNEIN: u32 = 254;
const SONOS_RADIO_START: &str = "https://sali.sonos.superhi.fi/browse/v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Auth {
    Anonymous,
    DeviceLink,
    AppLink,
}

#[derive(Debug)]
pub struct Service {
    pub id: u32,
    pub name: String,
    url: String,
    auth: Auth,
    manifest: Option<String>,
    map: Option<String>,
    /// De zoeksoorten, zodra ze een keer zijn opgehaald.
    categories: OnceLock<Vec<(String, String)>>,
}

/// Wat de speaker over muziekdiensten weet.
pub struct Catalog {
    services: Vec<Arc<Service>>,
    /// Diensten die in de favorieten voorkomen, met het accountnummer als dat bekend is.
    used: BTreeMap<u32, Option<u32>>,
    household: String,
    serial: String,
}

/// Iets in een dienst: een map, of iets om af te spelen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub kind: String,
    mime: String,
    pub can_open: bool,
    pub can_play: bool,
}

#[derive(Debug)]
pub enum Fault {
    /// Er moet (opnieuw) worden ingelogd.
    Login,
    /// Het inloggen in de browser is nog niet klaar.
    Waiting,
    Other(String),
}

impl Fault {
    pub fn text(&self) -> String {
        match self {
            Self::Login => t!("je moet eerst inloggen", "you need to sign in first").into(),
            Self::Waiting => t!("het inloggen is nog niet afgerond", "signing in isn't finished yet").into(),
            Self::Other(why) => why.clone(),
        }
    }
}

type Tokens = BTreeMap<u32, (String, String)>;

/// Buiten AppData, omdat die map voor een app die door een andere app is gestart afgeschermd kan zijn.
fn token_file() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("USERPROFILE")?).join(".sonorust").join("diensten.dat"))
}

fn tokens() -> &'static Mutex<Tokens> {
    static TOKENS: OnceLock<Mutex<Tokens>> = OnceLock::new();
    TOKENS.get_or_init(|| {
        let saved = token_file()
            .and_then(|f| fs::read(f).ok())
            .and_then(|data| protect::open(&data))
            .and_then(|text| serde_json::from_str(&text).ok());
        Mutex::new(saved.unwrap_or_default())
    })
}

fn token(id: u32) -> Option<(String, String)> {
    tokens().lock().unwrap_or_else(PoisonError::into_inner).get(&id).cloned()
}

fn keep_token(id: u32, token: Option<(String, String)>) {
    let mut all = tokens().lock().unwrap_or_else(PoisonError::into_inner);
    match token {
        Some(token) => all.insert(id, token),
        None => all.remove(&id),
    };
    let saved = serde_json::to_string(&*all).ok().and_then(|text| protect::seal(&text)).and_then(|data| {
        let file = token_file()?;
        fs::create_dir_all(file.parent()?).ok()?;
        fs::write(file, data).ok()
    });
    if saved.is_none() {
        tracing::warn!("couldn't save the sign-in, so it lasts until the app closes");
    }
}

fn agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        Agent::config_builder()
            .http_status_as_error(false)
            .tls_config(
                TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build(),
            )
            .timeout_global(Some(Duration::from_secs(20)))
            // Sommige diensten antwoorden alleen als de vraag van Sonos-software lijkt te komen.
            .user_agent("Linux UPnP/1.0 Sonos/80.1-55014 (SonoRust)")
            .build()
            .into()
    })
}

fn get(url: &str) -> Option<String> {
    if !url.starts_with("https://") {
        return None;
    }
    agent().get(url).header("Accept-Language", lang::accept()).call().ok()?.body_mut().read_to_string().ok()
}

/// Wat er op een adres van een radiostream staat.
pub struct Page {
    /// De inhoud, als het een PLS- of M3U-lijst is.
    pub list: Option<String>,
    /// De naam die de stream zichzelf geeft.
    pub name: Option<String>,
}

/// Bekijkt een adres dat de gebruiker heeft ingevuld. Van een stream worden alleen de kopregels gelezen.
pub fn look(url: &str) -> Result<Page, String> {
    let mut answer =
        agent().get(url).call().map_err(|_| t!("het adres is niet bereikbaar", "the address can't be reached"))?;
    if !answer.status().is_success() {
        return Err(tf!("het adres gaf foutcode {}", "the address gave error code {}", answer.status().as_u16()));
    }
    let head = |name: &str| answer.headers().get(name).map(|v| String::from_utf8_lossy(v.as_bytes()).trim().to_owned());
    let (kind, name) = (head("content-type").unwrap_or_default().to_lowercase(), head("icy-name"));
    if kind.starts_with("text/html") {
        return Err(t!(
            "op dit adres staat een webpagina, geen radiostream",
            "this address has a web page, not a radio stream"
        )
        .into());
    }
    let path = url.split(['?', '#']).next().unwrap_or_default().to_lowercase();
    let sound = ["audio/mpeg", "audio/aac", "audio/ogg", "application/ogg"].iter().any(|k| kind.starts_with(k));
    let listed = ["scpls", "mpegurl", "pls+xml"].iter().any(|k| kind.contains(k))
        || !sound && [".pls", ".m3u", ".m3u8"].iter().any(|end| path.ends_with(end));
    let list = if listed {
        let body = answer.body_mut().with_config().limit(own::LIST_LIMIT);
        Some(
            body.read_to_string()
                .map_err(|_| t!("de lijst op dit adres is niet te lezen", "the list at this address can't be read"))?,
        )
    } else {
        None
    };
    Ok(Page { list, name })
}

/// De bitrate van het geluid op een adres, zoals de server die meldt of anders zoals hij in het geluid staat.
pub fn bitrate(url: &str, duration_ms: Option<u64>) -> Option<String> {
    rate_at(url, duration_ms, true)
}

fn rate_at(url: &str, duration_ms: Option<u64>, follow: bool) -> Option<String> {
    let mut answer = agent().get(url).call().ok().filter(|a| a.status().is_success())?;
    let head = |name: &str| answer.headers().get(name).map(|v| String::from_utf8_lossy(v.as_bytes()).trim().to_owned());
    let number = |text: &str| text.split(',').next()?.trim().parse::<u64>().ok().filter(|&n| n > 0);
    let told = head("icy-br")
        .and_then(|t| number(&t))
        .or_else(|| head("ice-audio-info")?.split(';').find_map(|f| number(f.trim().strip_prefix("bitrate=")?)));
    // Een enkele server geeft bits in plaats van kilobits.
    if let Some(rate) = told {
        return Some(format!("{} kbps", if rate >= 8000 { rate / 1000 } else { rate }));
    }
    let kind = head("content-type").unwrap_or_default().to_lowercase();
    let size = head("content-length").and_then(|t| number(&t));
    if kind.contains("mpegurl")
        || kind.starts_with("text/plain")
        || url.split('?').next().is_some_and(|u| u.ends_with(".m3u8"))
    {
        let list = answer.body_mut().with_config().limit(own::LIST_LIMIT).read_to_string().ok()?;
        if follow && !list.contains("#EXT-X-") {
            // Een gewone lijst, zoals TuneIn die geeft, verwijst naar de stream zelf.
            let stream = list.lines().map(str::trim).find(|l| l.starts_with("http://") || l.starts_with("https://"))?;
            return rate_at(stream, duration_ms, false);
        }
        // De speaker kiest zelf uit wat er is, dus dit is het hoogste wat het kan zijn.
        return now::hls_rate(&list).map(|rate| tf!("tot {} kbps", "up to {} kbps", (rate + 500) / 1000));
    }
    // Een bestand kan met een grote hoes beginnen; een stream komt niet veel sneller dan hij klinkt.
    let limit = if size.is_some() { 512 * 1024 } else { 24 * 1024 };
    let mut start = Vec::new();
    // Wat er al is telt, ook als het lezen halverwege stopt.
    let _ = answer.body_mut().as_reader().take(limit).read_to_end(&mut start);
    let rate = now::frame_rate(&start).or_else(|| Some(size? * 8000 / duration_ms?))?;
    Some(format!("{} kbps", (rate + 500) / 1000))
}

impl Service {
    /// Waaronder het gebruik wordt geteld.
    pub fn key(&self) -> String {
        format!("dienst:{}", self.id)
    }

    pub fn needs_login(&self) -> bool {
        // Sonos Radio zegt dat inloggen nodig is, maar biedt het niet aan en vraagt er ook niet om.
        self.auth != Auth::Anonymous && self.id != SONOS_RADIO && token(self.id).is_none()
    }

    pub fn is_linked(&self) -> bool {
        token(self.id).is_some()
    }

    pub fn log_out(&self) {
        keep_token(self.id, None);
    }

    /// Hoe de speaker de dienst noemt in beschrijvingen.
    fn descriptor(&self) -> String {
        let kind = self.id * 256 + 7;
        match self.auth {
            Auth::Anonymous => format!("SA_RINCON{kind}_"),
            _ => format!("SA_RINCON{kind}_X_#Svc{kind}-0-Token"),
        }
    }

    /// De zoeksoorten van de dienst, zoals `artists` met de naam die de dienst ervoor gebruikt.
    fn search_kinds(&self) -> &[(String, String)] {
        self.categories.get_or_init(|| {
            if self.id == TUNEIN {
                return vec![("stations".into(), "search:station".into()), ("shows".into(), "search:show".into())];
            }
            let map = self.map.clone().or_else(|| {
                let manifest: serde_json::Value = serde_json::from_str(&get(self.manifest.as_deref()?)?).ok()?;
                Some(manifest["presentationMap"]["uri"].as_str()?.to_owned())
            });
            map.and_then(|url| get(&url)).map(|text| parse_kinds(&text)).unwrap_or_default()
        })
    }
}

fn parse_kinds(map: &str) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = Vec::new();
    for (name, mut a) in tags(map.trim_start_matches('\u{feff}')).unwrap_or_default() {
        if name != "Category" && name != "CustomCategory" {
            continue;
        }
        let id = a.remove("id").or_else(|| a.remove("stringId")).unwrap_or_default();
        let mapped = a.remove("mappedId").unwrap_or_else(|| id.clone());
        if !id.is_empty() && id != "all" && !found.iter().any(|(_, m)| *m == mapped) {
            found.push((id, mapped));
        }
    }
    found
}

fn parse_services(list: &str) -> Vec<Arc<Service>> {
    let mut found: Vec<Service> = Vec::new();
    for (name, mut a) in tags(list).unwrap_or_default() {
        match (name.as_str(), found.last_mut()) {
            ("Service", _) => found.push(Service {
                id: a.get("Id").and_then(|id| id.parse().ok()).unwrap_or(0),
                name: a.remove("Name").unwrap_or_default(),
                url: a.remove("SecureUri").unwrap_or_default(),
                auth: Auth::Anonymous,
                manifest: None,
                map: None,
                categories: OnceLock::new(),
            }),
            ("Policy", Some(service)) => {
                service.auth = match a.get("Auth").map(String::as_str) {
                    Some("AppLink") => Auth::AppLink,
                    Some("Anonymous") => Auth::Anonymous,
                    _ => Auth::DeviceLink,
                }
            }
            ("Manifest", Some(service)) => service.manifest = a.remove("Uri"),
            ("PresentationMap", Some(service)) => service.map = a.remove("Uri"),
            _ => {}
        }
    }
    // Inloggegevens gaan alleen versleuteld over het internet.
    found.retain(|s| s.id != 0 && s.url.starts_with("https://"));
    found.sort_by_key(|s| s.name.to_lowercase());
    found.into_iter().map(Arc::new).collect()
}

/// De diensten die in favorieten voorkomen: uit het adres (`sid`, `sn`) of uit de beschrijving.
fn parse_used(items: &[sonos::Item]) -> BTreeMap<u32, Option<u32>> {
    let mut used = BTreeMap::new();
    let number = |text: &str| -> Option<u32> {
        text.split(|c: char| !c.is_ascii_digit()).next().and_then(|digits| digits.parse().ok())
    };
    for item in items {
        let field = |name: &str| item.uri.split(['?', '&']).find_map(|p| p.strip_prefix(name)).and_then(number);
        if let Some(id) = field("sid=") {
            used.insert(id, field("sn="));
        }
        if let Some(kind) = item.metadata.split("SA_RINCON").nth(1).and_then(number).filter(|k| k % 256 == 7) {
            used.entry(kind / 256).or_insert(None);
        }
    }
    used
}

fn child<'a>(nodes: &'a [Node], name: &str) -> Option<&'a str> {
    nodes.iter().find(|n| n.name() == name).map(|n| n.text.as_str()).filter(|t| !t.is_empty())
}

fn parse_entries(nodes: Vec<Node>) -> (Vec<Entry>, usize) {
    let mut entries = Vec::new();
    let mut total = None;
    let mut fields: HashMap<String, String> = HashMap::new();
    for node in nodes {
        let name = node.name().to_owned();
        let holder = node.path.iter().position(|p| p == "mediaCollection" || p == "mediaMetadata");
        match holder {
            Some(at) if at + 1 == node.path.len() => {
                let collection = name == "mediaCollection";
                let mut take = |key: &str| fields.remove(key).unwrap_or_default();
                let kind = take("itemType");
                let (play, open) = (take("canPlay"), take("canEnumerate"));
                let artist = [take("trackMetadata/artist"), take("artist"), take("author"), take("summary")]
                    .into_iter()
                    .find(|a| !a.is_empty())
                    .unwrap_or_default();
                entries.push(Entry {
                    id: take("id"),
                    title: take("title"),
                    artist,
                    mime: take("mimeType"),
                    can_open: collection && open != "false" && !matches!(kind.as_str(), "program" | "stream"),
                    can_play: if collection { play == "true" } else { play != "false" },
                    kind,
                });
                fields.clear();
            }
            // Velden van het item zelf, en een niveau dieper met de naam van hun groep ervoor.
            Some(at) => {
                fields.entry(node.path[at + 1..].join("/")).or_insert(node.text);
            }
            None if name == "total" => total = node.text.parse().ok(),
            None => {}
        }
    }
    entries.retain(|e| !e.id.is_empty() && (e.can_open || e.can_play));
    let total = total.unwrap_or(entries.len());
    (entries, total)
}

/// Leest een foutmelding van een dienst. Diensten gebruiken twee versies van SOAP door elkaar.
fn parse_fault(nodes: &[Node]) -> Option<Fault> {
    nodes.iter().find(|n| n.name() == "Fault")?;
    let code = child(nodes, "faultcode").or_else(|| child(nodes, "Value")).unwrap_or_default();
    let text = child(nodes, "faultstring").or_else(|| child(nodes, "Text")).unwrap_or_default();
    let all = format!("{code} {text}");
    let has = |options: &[&str]| options.iter().any(|o| all.contains(o));
    Some(if has(&["NOT_LINKED_RETRY"]) {
        Fault::Waiting
    } else if has(&["AuthTokenExpired", "LoginInvalid", "LoginUnauthorized", "LoginDisabled", "SessionIdInvalid"]) {
        Fault::Login
    } else if has(&["NOT_LINKED_FAILURE"]) {
        Fault::Other(t!("de dienst heeft het inloggen afgebroken", "the service cancelled the sign-in").into())
    } else {
        tracing::warn!(code, text, "a music service refused a request");
        Fault::Other(t!("de dienst weigerde de vraag", "the service refused the request").into())
    })
}

/// Wat een deellink van een muziekdienst aanwijst.
#[derive(Debug, PartialEq, Eq)]
pub struct Shared {
    service: u32,
    /// Zoals de dienst het noemt: `track`, `album` of `playlist`.
    kind: &'static str,
    id: String,
}

/// Leest een link uit het deelmenu van Spotify, Tidal, Deezer of Apple Music. De nummers volgen SoCo.
pub fn shared(address: &str) -> Option<Shared> {
    const KINDS: [&str; 6] = ["track", "album", "playlist", "episode", "show", "song"];
    let kind_of = |text: &str| KINDS.into_iter().find(|k| *k == text);
    let is_id = |id: &&str| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    let address = address.trim();
    let spotify = |kind, id: &str| Shared {
        service: SPOTIFY,
        // Een podcast gaat zoals een afspeellijst, en een aflevering zoals een nummer.
        kind: match kind {
            "show" => "playlist",
            "episode" => "track",
            kind => kind,
        },
        id: format!("spotify:{kind}:{id}"),
    };
    if let Some(rest) = address.strip_prefix("spotify:") {
        let (kind, id) = rest.split_once(':')?;
        return Some(spotify(kind_of(kind)?, Some(id).filter(is_id)?));
    }
    let url = url::Url::parse(address).ok().filter(|u| matches!(u.scheme(), "http" | "https"))?;
    let parts: Vec<&str> = url.path_segments()?.filter(|p| !p.is_empty()).collect();
    let at = parts.iter().position(|p| kind_of(p).is_some())?;
    let kind = kind_of(parts[at])?;
    let next = parts.get(at + 1).copied().filter(is_id);
    match url.host_str()?.trim_start_matches("www.") {
        "open.spotify.com" | "play.spotify.com" if kind != "song" => Some(spotify(kind, next?)),
        "tidal.com" | "listen.tidal.com" if matches!(kind, "track" | "album" | "playlist") => {
            Some(Shared { service: TIDAL, kind, id: format!("{kind}/{}", next?) })
        }
        "deezer.com" if matches!(kind, "track" | "album" | "playlist") => {
            Some(Shared { service: DEEZER, kind, id: format!("{kind}-{}", next?) })
        }
        "music.apple.com" => {
            // Hier staat meestal eerst nog de naam. Een nummer kan ook in een album worden aangewezen.
            let id = parts.last().copied().filter(|_| parts.len() > at + 1).filter(is_id)?;
            let song = url.query_pairs().find(|(key, _)| key == "i").map(|(_, value)| value.into_owned());
            match (kind, song) {
                ("album", Some(song)) if is_id(&song.as_str()) => {
                    Some(Shared { service: APPLE_MUSIC, kind: "track", id: format!("song:{song}") })
                }
                ("song", _) => Some(Shared { service: APPLE_MUSIC, kind: "track", id: format!("song:{id}") }),
                ("album" | "playlist", _) => Some(Shared { service: APPLE_MUSIC, kind, id: format!("{kind}:{id}") }),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Een begonnen inlogpoging.
pub struct Login {
    pub page: String,
    /// De code die op de pagina moet worden ingevuld, als de dienst daarom vraagt.
    pub code: Option<String>,
    link: String,
    device: String,
}

impl Catalog {
    pub fn load(device: &Renderer) -> Result<Self, String> {
        let services = parse_services(&device.service_list().map_err(|e| explain(&e))?);
        let (household, serial) = device.household().map_err(|e| explain(&e))?;
        let used = parse_used(&device.browse(FAVOURITES, 0).map(|r| r.0).unwrap_or_default());
        Ok(Self { services, used, household, serial })
    }

    /// Diensten om meteen te tonen: waarop is ingelogd, wat in de favorieten staat, wat al is gebruikt, en
    /// een paar bekende. Wat de gebruiker vastzet of weghaalt gaat voor.
    pub fn mine(&self) -> Vec<Arc<Service>> {
        let fixed: BTreeSet<u32> = [SPOTIFY, SONOS_RADIO, TUNEIN].into();
        let shown = |s: &&Arc<Service>| {
            own::pin(&s.key()).unwrap_or_else(|| {
                s.is_linked() || self.used.contains_key(&s.id) || fixed.contains(&s.id) || own::uses(&s.key()) > 0
            })
        };
        self.services.iter().filter(shown).cloned().collect()
    }

    pub fn all(&self) -> &[Arc<Service>] {
        &self.services
    }

    /// Maakt van een deellink iets om af te spelen, met de dienst waar het vandaan komt.
    pub fn open_shared(&self, link: &Shared) -> Result<(sonos::Item, Arc<Service>), String> {
        let service = self
            .services
            .iter()
            .find(|s| s.id == link.service)
            .ok_or(t!("Sonos biedt deze muziekdienst hier niet aan", "Sonos doesn't offer this music service here"))?;
        let kind = match link.kind {
            "track" => t!("Nummer", "Track"),
            "album" => "Album",
            _ => t!("Afspeellijst", "Playlist"),
        };
        let entry = Entry {
            id: link.id.clone(),
            title: tf!("{kind} van {}", "{kind} from {}", service.name),
            kind: link.kind.into(),
            can_play: true,
            can_open: link.kind != "track",
            ..Entry::default()
        };
        let mut item = self.playable(service, &entry);
        if link.kind == "track" && service.id != SPOTIFY {
            // Welk soort bestand het is staat niet in de link. Zonder soort zoekt de speaker het zelf op.
            item.uri = url::form_urlencoded::byte_serialize(link.id.as_bytes()).collect();
        }
        Ok((item, Arc::clone(service)))
    }

    /// De dienst in een adres van de speaker, en het nummer dat iets daar heeft.
    fn origin(&self, uri: &str) -> Option<(&Arc<Service>, String)> {
        let (kind, rest) = uri.split_once(':')?;
        let (id, query) = rest.split_once('?')?;
        if !kind.starts_with("x-sonos") {
            return None;
        }
        let number: u32 = query.split('&').find_map(|f| f.strip_prefix("sid="))?.parse().ok()?;
        let service = self.services.iter().find(|s| s.id == number)?;
        // Het einde hoort bij het adres voor de speaker, niet bij het nummer.
        let id = if kind == "x-sonos-http" { id.rsplit_once('.').map_or(id, |(id, _)| id) } else { id };
        let id = format!("x={}", id.replace('+', "%2B"));
        Some((service, url::form_urlencoded::parse(id.as_bytes()).next()?.1.into_owned()))
    }

    /// Maakt van een adres dat een speaker afspeelt iets om te bewaren, met de naam van waar het vandaan komt.
    /// `None` als het niet te bewaren is, zoals het geluid van deze pc.
    pub fn keepable(&self, uri: &str, title: &str) -> Option<(sonos::Item, String)> {
        let item = |id: String, class: &str| sonos::Item {
            id,
            title: title.to_owned(),
            class: class.to_owned(),
            uri: uri.to_owned(),
            ..sonos::Item::default()
        };
        if let Some(file) = uri.strip_prefix("x-file-cifs:") {
            return Some((
                item(format!("S:{file}"), "object.item.audioItem.musicTrack"),
                t!("Muziekbibliotheek", "Music library").into(),
            ));
        }
        if ["x-rincon-mp3radio:", "aac:", "hls-radio:"].iter().any(|p| uri.starts_with(p)) {
            return Some((
                item("R:0/0/0".into(), "object.item.audioItem.audioBroadcast"),
                t!("Radiostream", "Radio stream").into(),
            ));
        }
        let (service, id) = self.origin(uri)?;
        let kind = match uri.split(':').next()? {
            "x-sonosapi-stream" | "x-sonosapi-hls" => "stream",
            "x-sonosapi-radio" => "program",
            _ => "track",
        };
        let entry = Entry { id, title: title.to_owned(), kind: kind.into(), ..Entry::default() };
        let item = sonos::Item { uri: uri.to_owned(), ..self.playable(service, &entry) };
        Some((item, service.name.clone()))
    }

    /// Waar een dienst het geluid van iets heeft staan. Spotify vertelt dat alleen aan de speaker zelf.
    pub fn address_of(&self, uri: &str) -> Option<String> {
        let (service, id) = self.origin(uri).filter(|(s, _)| s.id != SPOTIFY && !s.needs_login())?;
        let nodes = self.call(service, "getMediaURI", &[("id", &id)]).ok()?;
        child(&nodes, "getMediaURIResult").map(str::to_owned)
    }

    fn call(&self, service: &Service, action: &str, args: &[(&str, &str)]) -> Result<Vec<Node>, Fault> {
        match self.send(service, action, args) {
            Err((Fault::Login, nodes)) => {
                // Een verlopen sleutel komt vaak met een nieuwe, waarmee het meteen nog een keer kan.
                let fresh = child(&nodes, "authToken")
                    .map(|t| (t.to_owned(), child(&nodes, "privateKey").unwrap_or_default().to_owned()));
                let Some(fresh) = fresh else {
                    return Err(Fault::Login);
                };
                keep_token(service.id, Some(fresh));
                self.send(service, action, args).map_err(|(fault, _)| fault)
            }
            other => other.map_err(|(fault, _)| fault),
        }
    }

    fn send(&self, service: &Service, action: &str, args: &[(&str, &str)]) -> Result<Vec<Node>, (Fault, Vec<Node>)> {
        let mut login = String::new();
        if service.auth != Auth::Anonymous
            && let Some((token, key)) = token(service.id)
        {
            login = format!(
                "<loginToken><token>{}</token><key>{}</key><householdId>{}</householdId></loginToken>",
                escape(&token),
                escape(&key),
                escape(&self.household)
            );
        }
        let args: String = args.iter().map(|(name, value)| format!("<{name}>{}</{name}>", escape(value))).collect();
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
             <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Header>\
             <credentials xmlns=\"{NAMESPACE}\"><deviceId>{}</deviceId><deviceProvider>Sonos</deviceProvider>{login}\
             </credentials></s:Header><s:Body><{action} xmlns=\"{NAMESPACE}\">{args}</{action}></s:Body></s:Envelope>",
            escape(&self.serial)
        );
        let other = |why: &str| (Fault::Other(why.to_owned()), Vec::new());
        let text = agent()
            .post(&service.url)
            .header("Content-Type", "text/xml; charset=\"utf-8\"")
            .header("SOAPACTION", format!("\"{NAMESPACE}#{action}\""))
            .header("X-Sonos-SWGen", "2")
            .header("Accept-Language", lang::accept())
            .send(body.as_str())
            .and_then(|mut answer| answer.body_mut().read_to_string())
            .map_err(|_| other(t!("de dienst is niet bereikbaar", "the service can't be reached")))?;
        let nodes = elements(text.trim_start_matches('\u{feff}').trim())
            .map_err(|_| other(t!("de dienst gaf een onleesbaar antwoord", "the service gave an unreadable answer")))?;
        // Een vernieuwde sleutel komt als fout met een andere naam, maar vraagt hetzelfde vervolg.
        if text.contains("TokenRefreshRequired") {
            return Err((Fault::Login, nodes));
        }
        match parse_fault(&nodes) {
            Some(fault) => Err((fault, nodes)),
            None => Ok(nodes),
        }
    }

    /// Wat er in een map van een dienst zit. Een lege `id` is het begin.
    pub fn browse(&self, service: &Service, id: &str, from: usize) -> Result<(Vec<Entry>, usize), Fault> {
        if service.needs_login() {
            return Err(Fault::Login);
        }
        if service.id == SONOS_RADIO && id.is_empty() {
            let text = get(SONOS_RADIO_START).ok_or_else(|| {
                Fault::Other(t!("de dienst is niet bereikbaar", "the service can't be reached").into())
            })?;
            let entries = parse_radio_start(&text);
            let total = entries.len();
            return Ok((entries, total));
        }
        let (from, count) = (from.to_string(), PAGE.to_string());
        let id = if id.is_empty() { "root" } else { id };
        // Zonder het veld `recursive`: dat hoeft niet, en sommige diensten weigeren het.
        let args = [("id", id), ("index", from.as_str()), ("count", count.as_str())];
        self.call(service, "getMetadata", &args).map(parse_entries)
    }

    /// Zoekt in elke soort die de dienst kent, en geeft van elke soort de eerste resultaten.
    pub fn search(&self, service: &Service, text: &str) -> Result<Vec<Entry>, Fault> {
        if service.needs_login() {
            return Err(Fault::Login);
        }
        let kinds = service.search_kinds();
        if kinds.is_empty() {
            return Err(Fault::Other(t!("deze dienst heeft geen zoekfunctie", "this service has no search").into()));
        }
        let answers: Vec<Result<Vec<Entry>, Fault>> = thread::scope(|scope| {
            let tasks: Vec<_> = kinds
                .iter()
                .take(8)
                .map(|(_, mapped)| {
                    scope.spawn(move || {
                        let args = [("id", mapped.as_str()), ("term", text), ("index", "0"), ("count", "20")];
                        self.call(service, "search", &args).map(|nodes| parse_entries(nodes).0)
                    })
                })
                .collect();
            tasks.into_iter().filter_map(|t| t.join().ok()).collect()
        });
        let mut found: Vec<Entry> = Vec::new();
        let (mut worked, mut problem) = (false, None);
        for answer in answers {
            match answer {
                Ok(entries) => {
                    worked = true;
                    for entry in entries {
                        if !found.iter().any(|f| f.id == entry.id) {
                            found.push(entry);
                        }
                    }
                }
                Err(fault) => problem = Some(fault),
            }
        }
        match problem {
            Some(fault) if !worked => Err(fault),
            _ => Ok(found),
        }
    }

    pub fn begin_login(&self, service: &Service) -> Result<Login, Fault> {
        let action = if service.auth == Auth::AppLink { "getAppLink" } else { "getDeviceLinkCode" };
        // Een oude sleutel zou het opnieuw inloggen in de weg zitten.
        service.log_out();
        let nodes = self.call(service, action, &[("householdId", &self.household)])?;
        let field = |name: &str| child(&nodes, name).unwrap_or_default().to_owned();
        let (page, link) = (field("regUrl"), field("linkCode"));
        if !page.starts_with("https://") || link.is_empty() {
            return Err(Fault::Other(
                t!(
                    "deze dienst biedt geen inloggen via de browser aan",
                    "this service doesn't offer signing in through the browser"
                )
                .into(),
            ));
        }
        let code = (field("showLinkCode") == "true").then(|| link.clone());
        Ok(Login { page, code, link, device: field("linkDeviceId") })
    }

    /// Wacht tot het inloggen in de browser klaar is. `wanted` zegt of het nog moet doorgaan.
    pub fn finish_login(&self, service: &Service, login: &Login, wanted: impl Fn() -> bool) -> Result<(), Fault> {
        let deadline = Instant::now() + Duration::from_secs(600);
        let device = if login.device.is_empty() { &self.serial } else { &login.device };
        while Instant::now() < deadline && wanted() {
            thread::sleep(Duration::from_secs(4));
            let args = [("householdId", self.household.as_str()), ("linkCode", &login.link), ("linkDeviceId", device)];
            match self.call(service, "getDeviceAuthToken", &args) {
                Ok(nodes) => {
                    if let Some(token) = child(&nodes, "authToken") {
                        let key = child(&nodes, "privateKey").unwrap_or_default();
                        keep_token(service.id, Some((token.to_owned(), key.to_owned())));
                        return Ok(());
                    }
                }
                Err(Fault::Waiting) => {}
                Err(fault) => return Err(fault),
            }
        }
        Err(Fault::Waiting)
    }

    /// De map in een dienst waar een favoriet zonder eigen adres naar wijst.
    pub fn folder_behind(&self, favourite: &sonos::Item) -> Option<(Arc<Service>, Entry)> {
        if favourite.can_play() || favourite.metadata.is_empty() {
            return None;
        }
        let kind = parse_used(std::slice::from_ref(favourite)).into_keys().next()?;
        let service = self.services.iter().find(|s| s.id == kind)?;
        let id = tags(&favourite.metadata).ok()?.into_iter().find(|(name, _)| name == "item")?.1.remove("id")?;
        // De eerste acht tekens zijn vlaggen van Sonos zelf.
        let id = format!("x={}", id.get(8..)?.replace('+', "%2B").replace('&', "%26"));
        let id = url::form_urlencoded::parse(id.as_bytes()).next()?.1.into_owned();
        let title = favourite.title.clone();
        Some((Arc::clone(service), Entry { id, title, kind: "container".into(), can_open: true, ..Entry::default() }))
    }

    /// Maakt van iets in een dienst iets wat de speaker kan afspelen.
    pub fn playable(&self, service: &Service, entry: &Entry) -> sonos::Item {
        let id: String =
            url::form_urlencoded::byte_serialize(entry.id.as_bytes()).collect::<String>().replace('+', "%20");
        let account = self.used.get(&service.id).copied().flatten().unwrap_or(0);
        let tail = |flags: u32| format!("?sid={}&flags={flags}&sn={account}", service.id);
        let (uri, item, class) = match entry.kind.as_str() {
            "stream" => (
                format!("x-sonosapi-stream:{id}{}", tail(8224)),
                format!("10092020{id}"),
                "object.item.audioItem.audioBroadcast",
            ),
            "program" => (
                format!("x-sonosapi-radio:{id}{}", tail(8300)),
                format!("100c206c{id}"),
                "object.item.audioItem.audioBroadcast.#programmed",
            ),
            "track" | "show" | "episode" if !entry.can_open => {
                let uri = if service.id == SPOTIFY {
                    format!("x-sonos-spotify:{id}{}", tail(8232))
                } else {
                    let ending = match entry.mime.as_str() {
                        "audio/mp4" | "audio/aac" => ".mp4",
                        "audio/flac" | "audio/x-flac" => ".flac",
                        _ => ".mp3",
                    };
                    if entry.mime.contains("mpegurl") {
                        format!("x-sonosapi-hls-static:{id}{}", tail(8232))
                    } else {
                        format!("x-sonos-http:{id}{ending}{}", tail(8232))
                    }
                };
                (uri, format!("10032020{id}"), "object.item.audioItem.musicTrack")
            }
            kind => {
                let (prefix, class) = match kind {
                    "album" => ("1004206c", "object.container.album.musicAlbum"),
                    "playlist" => ("1006206c", "object.container.playlistContainer"),
                    _ => ("100e206c", "object.container.playlistContainer"),
                };
                let item = format!("{prefix}{id}");
                (format!("x-rincon-cpcontainer:{item}{}", tail(8300)), item, class)
            }
        };
        let tag = if entry.can_open { "container" } else { "item" };
        let metadata = format!(
            "<DIDL-Lite xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
             xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\" \
             xmlns:r=\"urn:schemas-rinconnetworks-com:metadata-1-0/\" \
             xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\">\
             <item id=\"{}\" parentID=\"0\" restricted=\"true\"><dc:title>{}</dc:title>\
             <upnp:class>{class}</upnp:class>\
             <desc id=\"cdudn\" nameSpace=\"urn:schemas-rinconnetworks-com:metadata-1-0/\">{}</desc>\
             </item></DIDL-Lite>",
            escape(&item),
            escape(&entry.title),
            service.descriptor()
        );
        sonos::Item {
            id: item,
            title: entry.title.clone(),
            artist: entry.artist.clone(),
            class: class.to_owned(),
            uri,
            metadata,
            is_container: tag == "container",
        }
    }
}

/// Het begin van Sonos Radio staat niet in SMAPI, maar op de pagina die het manifest van de dienst noemt.
fn parse_radio_start(text: &str) -> Vec<Entry> {
    let page: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    let views = page["views"].as_array().cloned().unwrap_or_default();
    views
        .iter()
        .filter_map(|view| {
            Some(Entry {
                id: view["id"]["objectId"].as_str()?.to_owned(),
                title: view["content"]["container"]["name"].as_str()?.to_owned(),
                kind: "container".into(),
                can_open: true,
                ..Entry::default()
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"<Services><Service Id="9" Name="Spotify" SecureUri="https://a"><Policy Auth="AppLink"/>
        <Manifest Uri="https://m"/></Service><Service Id="254" Name="TuneIn" SecureUri="https://b">
        <Policy Auth="Anonymous"/></Service><Service Id="5" Name="Oud" SecureUri="http://c"/></Services>"#;

    fn catalog() -> Catalog {
        Catalog {
            services: parse_services(LIST),
            used: BTreeMap::from([(9, Some(3))]),
            household: "H".into(),
            serial: "S".into(),
        }
    }

    #[test]
    fn reads_services_and_skips_unencrypted_ones() {
        let services = parse_services(LIST);
        let names: Vec<_> = services.iter().map(|s| (s.name.as_str(), s.auth)).collect();
        assert_eq!(names, [("Spotify", Auth::AppLink), ("TuneIn", Auth::Anonymous)]);
        assert_eq!(services[0].manifest.as_deref(), Some("https://m"));
        assert_eq!(services[0].descriptor(), "SA_RINCON2311_X_#Svc2311-0-Token");
        assert_eq!(services[1].descriptor(), "SA_RINCON65031_");
    }

    #[test]
    fn finds_services_in_favourites() {
        let stream = sonos::Item { uri: "x-sonosapi-stream:r?sid=268&flags=8292&sn=11".into(), ..Default::default() };
        let folder = sonos::Item { metadata: "<desc>SA_RINCON2311_X_</desc>".into(), ..Default::default() };
        assert_eq!(parse_used(&[stream, folder]), BTreeMap::from([(9, None), (268, Some(11))]));
    }

    #[test]
    fn reads_folders_tracks_and_stations() {
        let xml = r#"<Envelope><Body><r><getMetadataResult><total>3</total>
            <mediaCollection><id>a</id><title>Map</title><itemType>container</itemType></mediaCollection>
            <mediaMetadata><id>b</id><title>Lied</title><itemType>track</itemType><mimeType>audio/x-spotify</mimeType>
            <trackMetadata><artist>Zangeres</artist><album>X</album></trackMetadata></mediaMetadata>
            <mediaMetadata><id>c</id><title>Zender</title><itemType>program</itemType><canEnumerate>true</canEnumerate>
            <streamMetadata><title>Niet deze</title></streamMetadata></mediaMetadata>
            </getMetadataResult></r></Body></Envelope>"#;
        let (entries, total) = parse_entries(elements(xml).unwrap());
        assert_eq!(total, 3);
        assert!(entries[0].can_open && !entries[0].can_play);
        assert_eq!((entries[1].artist.as_str(), entries[1].can_open, entries[1].can_play), ("Zangeres", false, true));
        assert_eq!((entries[2].title.as_str(), entries[2].can_open, entries[2].can_play), ("Zender", false, true));
    }

    #[test]
    fn tells_faults_apart() {
        let fault = |code: &str| {
            parse_fault(&elements(&format!("<e><Fault><faultcode>{code}</faultcode></Fault></e>")).unwrap()).unwrap()
        };
        assert!(matches!(fault("Client.NOT_LINKED_RETRY"), Fault::Waiting));
        assert!(matches!(fault("s:Client.AuthTokenExpired"), Fault::Login));
        assert!(matches!(fault("Server"), Fault::Other(_)));
        assert!(parse_fault(&elements("<e><ok/></e>").unwrap()).is_none());
    }

    #[test]
    fn builds_addresses_the_speaker_understands() {
        let catalog = catalog();
        let entry = |kind: &str, can_open| Entry {
            id: "spotify:x:1".into(),
            title: "A & B".into(),
            kind: kind.into(),
            can_open,
            can_play: true,
            ..Entry::default()
        };
        let track = catalog.playable(&catalog.services[0], &entry("track", false));
        assert_eq!(track.uri, "x-sonos-spotify:spotify%3Ax%3A1?sid=9&flags=8232&sn=3");
        let album = catalog.playable(&catalog.services[0], &entry("album", true));
        assert_eq!(album.uri, "x-rincon-cpcontainer:1004206cspotify%3Ax%3A1?sid=9&flags=8300&sn=3");
        assert!(elements(&album.metadata).is_ok());
        let station = catalog.playable(&catalog.services[1], &entry("stream", false));
        assert!(station.uri.starts_with("x-sonosapi-stream:spotify%3Ax%3A1?sid=254&"));
    }

    #[test]
    fn reads_share_links() {
        let read = |text: &str| shared(text).map(|s| (s.service, s.kind, s.id));
        let found = |service, kind, id: &str| Some((service, kind, id.to_owned()));
        let track = found(SPOTIFY, "track", "spotify:track:4uLU6h");
        assert_eq!(read("https://open.spotify.com/track/4uLU6h?si=abc"), track);
        assert_eq!(read(" https://open.spotify.com/intl-nl/track/4uLU6h "), track);
        assert_eq!(read("spotify:track:4uLU6h"), track);
        assert_eq!(read("https://open.spotify.com/show/x1"), found(SPOTIFY, "playlist", "spotify:show:x1"));
        assert_eq!(read("https://tidal.com/browse/album/157273956"), found(TIDAL, "album", "album/157273956"));
        assert_eq!(
            read("https://www.deezer.com/en/playlist/5390258182"),
            found(DEEZER, "playlist", "playlist-5390258182")
        );
        let album = "https://music.apple.com/dk/album/black-velvet/217502930";
        assert_eq!(read(album), found(APPLE_MUSIC, "album", "album:217502930"));
        assert_eq!(read(&format!("{album}?l=en&i=217503142")), found(APPLE_MUSIC, "track", "song:217503142"));
        let list = "https://music.apple.com/de/playlist/mine/pl.u-rR2PCrLdLJk";
        assert_eq!(read(list), found(APPLE_MUSIC, "playlist", "playlist:pl.u-rR2PCrLdLJk"));
        for other in
            ["https://example.com/track/1", "http://radio.example/stream.mp3", "https://open.spotify.com/", "x"]
        {
            assert_eq!(read(other), None, "{other}");
        }
    }

    #[test]
    fn a_share_link_becomes_something_to_play() {
        let catalog = catalog();
        let (album, _) = catalog.open_shared(&shared("spotify:album:1").unwrap()).unwrap();
        assert_eq!(album.uri, "x-rincon-cpcontainer:1004206cspotify%3Aalbum%3A1?sid=9&flags=8300&sn=3");
        assert_eq!(album.title, "Album van Spotify");
        assert!(catalog.open_shared(&shared("https://tidal.com/track/1").unwrap()).is_err());
    }

    #[test]
    fn reads_the_start_of_sonos_radio_and_search_kinds() {
        let page = r#"{"views":[{"id":{"objectId":"/s/1"},"content":{"container":{"name":"Focus"}}},{}]}"#;
        assert_eq!(parse_radio_start(page).len(), 1);
        let map = r#"<P><Category id="all" mappedId="all"/><Category id="artists" mappedId="artist"/>
            <CustomCategory stringId="Blogs" mappedId="SBLG"/></P>"#;
        assert_eq!(parse_kinds(map), [("artists".into(), "artist".into()), ("Blogs".into(), "SBLG".into())]);
    }

    /// Vraagt alleen dingen op; speelt niets af en verandert niets.
    #[test]
    #[ignore = "heeft speakers en internet nodig"]
    fn talks_to_the_real_services() {
        let address = std::env::var("SONOS").expect("zet SONOS op het ip-adres van een speaker");
        let device =
            Renderer::from_location(&format!("http://{address}:1400/xml/device_description.xml").parse().unwrap())
                .unwrap();
        let catalog = Catalog::load(&device).unwrap();
        println!("huishouden bekend: {}, diensten: {}", !catalog.household.is_empty(), catalog.all().len());
        for service in catalog.mine() {
            println!("* {} (login nodig: {})", service.name, service.needs_login());
            match catalog.browse(&service, "", 0) {
                Ok((entries, total)) => {
                    println!("  begin: {total}: {:?}", entries.iter().take(3).map(|e| &e.title).collect::<Vec<_>>());
                    if let Some(folder) = entries.iter().find(|e| e.can_open) {
                        let inner = catalog.browse(&service, &folder.id, 0);
                        println!("  {}: {:?}", folder.title, inner.map(|(e, t)| (t, e.into_iter().next())));
                    }
                }
                Err(fault) => println!("  begin: {}", fault.text()),
            }
            if service.needs_login() {
                let login = catalog.begin_login(&service).map_err(|f| f.text()).unwrap();
                let page: url::Url = login.page.parse().unwrap();
                let asked = std::cell::Cell::new(false);
                let result = catalog.finish_login(&service, &login, || !asked.replace(true));
                println!(
                    "  inlogpagina bij {:?}, code nodig: {}, daarna: {result:?}",
                    page.host_str(),
                    login.code.is_some()
                );
            }
            if !service.needs_login() {
                let start = Instant::now();
                match catalog.search(&service, "jazz") {
                    Ok(found) => println!("  zoeken: {} in {:?}", found.len(), start.elapsed()),
                    Err(fault) => println!("  zoeken: {}", fault.text()),
                }
            }
        }
        for favourite in device.browse(FAVOURITES, 0).unwrap().0 {
            if let Some((service, entry)) = catalog.folder_behind(&favourite) {
                let result = catalog.browse(&service, &entry.id, 0);
                println!(
                    "favoriet {} -> {} {}: {:?}",
                    favourite.title,
                    service.name,
                    entry.id,
                    result.map(|r| r.1).map_err(|f| f.text())
                );
            }
        }
        println!(
            "wachtrij: {:?}, plek {:?}, shuffle {:?}",
            device.browse(sonos::QUEUE, 0).map(|r| r.1),
            device.queue_position(),
            device.shuffle()
        );
    }

    /// Zet twee proeffavorieten in het systeem van `SONOS` en haalt ze weer weg. Speelt niets af.
    #[test]
    #[ignore = "wijzigt even de favorieten van een echt systeem"]
    fn adds_and_removes_favourites() {
        let address = std::env::var("SONOS").expect("zet SONOS op het ip-adres van een speaker");
        let device =
            Renderer::from_location(&format!("http://{address}:1400/xml/device_description.xml").parse().unwrap())
                .unwrap();
        let catalog = Catalog::load(&device).unwrap();
        let before = device.browse(FAVOURITES, 0).unwrap().0;
        let mut results = Vec::new();
        for uri in [
            "x-rincon-mp3radio://https://example.com/sonorust-proef?a=1&b=2",
            "x-sonosapi-stream:r%3a999999999?sid=268&flags=8232&sn=11",
        ] {
            let title = "SonoRust proef, mag weg";
            let (item, from) = catalog.keepable(uri, title).unwrap();
            let added = device.add_favourite(&item, &from);
            let again = device.add_favourite(&item, &from);
            let list = device.browse(FAVOURITES, 0).unwrap().0;
            let new: Vec<_> = list.into_iter().filter(|f| f.title == title && !before.contains(f)).collect();
            println!("{added:?} {again:?} {new:?}");
            let removed: Vec<_> = new.iter().map(|f| device.remove_favourite(f)).collect();
            results.push((
                added.is_ok_and(|a| a),
                again.is_ok_and(|a| !a),
                new.len(),
                removed.iter().all(Result::is_ok),
            ));
        }
        let after = device.browse(FAVOURITES, 0).unwrap().0;
        println!("voor {}, na {}", before.len(), after.len());
        assert_eq!(after, before);
        assert_eq!(results, [(true, true, 1, true); 2]);
        // Wat er al staat wordt herkend, ook met een ander account in het adres.
        if let Some(known) = before.iter().find(|f| f.uri.starts_with("x-sonosapi-stream:")) {
            let (item, from) = catalog.keepable(&known.uri.replace("%3A", "%3a"), &known.title).unwrap();
            assert!(!device.add_favourite(&item, &from).unwrap());
        }
    }

    /// Leest alleen wat de speaker uit `SONOS` nu speelt, en wat zenders als bitrate geven.
    #[test]
    #[ignore = "heeft een speaker en internet nodig"]
    fn tells_what_is_playing() {
        let address = std::env::var("SONOS").expect("zet SONOS op het ip-adres van een speaker");
        let device =
            Renderer::from_location(&format!("http://{address}:1400/xml/device_description.xml").parse().unwrap())
                .unwrap();
        let catalog = Catalog::load(&device).unwrap();
        let playing = device.playing().unwrap();
        println!("{playing:?}");
        let now = now::Now::new(playing);
        println!("{now:?}\nbitrate: {:?}", now::bitrate(&now.source, Some(&catalog)));
        for service in catalog.mine().into_iter().filter(|s| !s.needs_login()) {
            for entry in catalog.search(&service, "jazz").unwrap_or_default().iter().filter(|e| e.can_play).take(3) {
                let uri = catalog.playable(&service, entry).uri;
                let start = Instant::now();
                let source = now::Source { asked: uri.clone(), ..Default::default() };
                let rate = now::bitrate(&source, Some(&catalog));
                println!("{} {} {}: {rate:?} in {:?}", service.name, entry.kind, entry.title, start.elapsed());
                println!("    {:?}", catalog.address_of(&uri).map(|a| a.chars().take(60).collect::<String>()));
            }
        }
    }

    /// Speelt echt iets af op de speaker uit `KEUKEN`, en zet daarna alles terug.
    #[test]
    #[ignore = "speelt af op een echte speaker"]
    fn plays_on_a_real_speaker() {
        use airtandem_upnp::{TransportState, sonos::Setting};
        let Ok(name) = std::env::var("KEUKEN") else {
            return;
        };
        let all = airtandem_upnp::discover(Duration::from_secs(3));
        let device = all.iter().find(|s| s.is_sonos() && s.name == name).expect("speaker niet gevonden");
        let wait = |seconds| thread::sleep(Duration::from_secs(seconds));
        let group = |uuid: &str| {
            device.groups().unwrap().into_iter().find(|g| g.members.iter().any(|m| m.uuid == uuid)).unwrap()
        };
        let before = group(device.uuid());
        assert_ne!(before.coordinator, device.uuid(), "leidt nu zelf een groep, dus niet getest");
        let volume = device.volume().expect("volume onbekend");
        let sound = [Setting::Bass, Setting::Treble, Setting::Loudness].map(|s| (s, device.setting(s).unwrap()));
        println!("vooraf: groep van {}, volume {volume}, {sound:?}", before.members.len());
        device.leave_group().unwrap();
        wait(3);
        let run = || -> Result<(), String> {
            let text = |e: airtandem_upnp::Error| format!("{e:?}");
            if group(device.uuid()).members.len() != 1 {
                return Err("niet alleen in de groep".into());
            }
            let queued = device.browse(sonos::QUEUE, 0).map_err(text)?.1;
            if queued != 0 {
                return Err(format!("er staan al {queued} nummers in de wachtrij"));
            }
            let shuffled = device.shuffle();
            println!("alleen, wachtrij leeg, shuffle {shuffled:?}");
            device.set_volume(8).map_err(text)?;
            let catalog = Catalog::load(device)?;
            let plays = |what: &str| {
                let mut state = None;
                for _ in 0..10 {
                    wait(1);
                    state = device.state().ok();
                    if state == Some(TransportState::Playing) {
                        break;
                    }
                }
                println!("{what}: {state:?}");
            };
            let mut episodes = Vec::new();
            for service in catalog.mine().into_iter().filter(|s| !s.needs_login()) {
                let found = catalog.search(&service, "jazz").map_err(|f| f.text())?;
                if let Some(entry) = found.iter().find(|e| matches!(e.kind.as_str(), "program" | "stream")) {
                    let item = catalog.playable(&service, entry);
                    match device.play_item(&item) {
                        Ok(()) => plays(&format!("{} / {} ({})", service.name, entry.title, entry.kind)),
                        Err(e) => println!("{} / {}: {e:?} {}", service.name, entry.title, item.uri),
                    }
                }
                for folder in found.iter().filter(|e| e.can_open).take(6) {
                    if episodes.len() < 3
                        && let Ok((inner, _)) = catalog.browse(&service, &folder.id, 0)
                    {
                        let tracks = inner.iter().filter(|e| !e.can_open && e.can_play);
                        let tracks = tracks.filter(|e| !matches!(e.kind.as_str(), "program" | "stream"));
                        episodes.extend(tracks.take(3).map(|e| (e.kind.clone(), catalog.playable(&service, e))));
                    }
                }
            }
            println!("losse nummers gevonden: {}", episodes.len());
            for (kind, item) in episodes.iter().take(3) {
                println!("toevoegen {kind} {}: {:?}", item.title, device.enqueue(item));
            }
            let list = || device.browse(sonos::QUEUE, 0).map(|r| r.0).unwrap_or_default();
            let queue = list();
            println!("wachtrij: {:?}", queue.iter().map(|i| &i.title).collect::<Vec<_>>());
            if let Some(second) = queue.get(1) {
                println!("start nummer 2: {:?}", device.play_from_queue(2, &second.uri));
                plays("nummer 2");
                println!("plek: {:?}", device.queue_position());
                for on in [true, false] {
                    println!("shuffle {on}: {:?} -> {:?}", device.set_shuffle(on), device.shuffle());
                }
                println!("verkeerd nummer geweigerd: {}", device.remove_from_queue(1, "anders").is_err());
                println!("verwijder 1: {:?}, nog {}", device.remove_from_queue(1, &queue[0].uri), list().len());
                println!("pauze: {:?}", device.pause());
            }
            for (setting, value) in sound {
                let other = if setting == Setting::Loudness { 1 - value } else { value + 1 };
                device.change_setting(setting, other).map_err(text)?;
                println!("{setting:?} {value} -> {:?}", device.setting(setting));
            }
            println!("groepsvolume +2: {:?}", device.change_group_volume(2, true));
            println!("groepsvolume -2: {:?}", device.change_group_volume(-2, false));
            Ok(())
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run));
        // Alleen wat deze test in de wachtrij heeft gezet, want die was vooraf leeg.
        if matches!(result, Ok(Ok(()))) {
            for item in device.browse(sonos::QUEUE, 0).map(|r| r.0).unwrap_or_default() {
                let _ = device.remove_from_queue(1, &item.uri);
            }
        }
        for (setting, value) in sound {
            println!("terug {setting:?}: {:?}", device.change_setting(setting, value));
        }
        println!("terug volume: {:?}", device.set_volume(volume));
        println!("terug in groep: {:?}", device.join(&before.coordinator));
        wait(3);
        let sound_after = sound.map(|(s, _)| (s, device.setting(s).unwrap()));
        println!(
            "na: zelfde groep {}, volume {:?}, geluid gelijk {}, wachtrij {:?}",
            group(device.uuid()).coordinator == before.coordinator,
            device.volume(),
            sound == sound_after,
            device.browse(sonos::QUEUE, 0).map(|r| r.1)
        );
        println!("uitkomst: {result:?}");
    }

    /// Vraagt alleen het begin op van elke dienst zonder account.
    #[test]
    #[ignore = "heeft speakers en internet nodig"]
    fn opens_every_service_without_an_account() {
        let address = std::env::var("SONOS").expect("zet SONOS op het ip-adres van een speaker");
        let place = format!("http://{address}:1400/xml/device_description.xml").parse().unwrap();
        let catalog = Catalog::load(&Renderer::from_location(&place).unwrap()).unwrap();
        thread::scope(|scope| {
            for service in catalog.all().iter().filter(|s| !s.needs_login()) {
                let catalog = &catalog;
                scope.spawn(move || match catalog.browse(service, "", 0) {
                    Ok((entries, total)) => println!("goed {}: {total}, getoond {}", service.name, entries.len()),
                    Err(fault) => println!("FOUT {}: {}", service.name, fault.text()),
                });
            }
        });
    }

    /// De zenderwissel herkent aan het adres of de speaker nog dezelfde zender speelt.
    #[test]
    #[ignore = "speelt af op een echte speaker"]
    fn a_station_keeps_its_address() {
        let Ok(name) = std::env::var("KEUKEN") else {
            return;
        };
        let all = airtandem_upnp::discover(Duration::from_secs(3));
        let device = all.iter().find(|s| s.is_sonos() && s.name == name).expect("speaker niet gevonden");
        let groups = device.groups().unwrap();
        let before = groups.iter().find(|g| g.members.iter().any(|m| m.uuid == device.uuid())).unwrap();
        assert_ne!(before.coordinator, device.uuid(), "leidt nu zelf een groep, dus niet getest");
        device.leave_group().unwrap();
        thread::sleep(Duration::from_secs(2));
        let catalog = Catalog::load(device);
        for service in catalog.iter().flat_map(Catalog::mine).filter(|s| !s.needs_login()) {
            let found = catalog.as_ref().unwrap().search(&service, "jazz").unwrap_or_default();
            for entry in found.iter().filter(|e| matches!(e.kind.as_str(), "program" | "stream")).take(2) {
                let played = device.play_item(&catalog.as_ref().unwrap().playable(&service, entry));
                let first = device.current_uri().unwrap_or_default();
                thread::sleep(Duration::from_secs(4));
                let same = device.current_uri().is_ok_and(|uri| uri == first);
                println!("{} {}: {played:?}, {:?}, zelfde adres {same}", service.name, entry.title, device.state());
            }
        }
        println!("terug in groep: {:?}", device.join(&before.coordinator));
    }
}
