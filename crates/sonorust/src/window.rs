//! Het venster: bronnen, zoeken, speakers met volume, en geluid van deze pc.

use std::{
    cell::{Cell, RefCell},
    cmp::Reverse,
    collections::HashMap,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use airtandem_audio::windows::{self as audio, Source};
use airtandem_upnp::{
    Error, Renderer, TransportState,
    sonos::{FAVOURITES, Item, LIBRARY, PLAYLISTS, QUEUE, RADIO, Setting},
};
use wx_utils::{menu_label, post_to_ui, window_geometry};
use wxdragon::{prelude::*, utils::BrowserLaunchFlags};

use crate::{
    instance,
    lang::{t, tf},
    live::{self, Live},
    now::{self, Now},
    own::{self, Stream},
    rank,
    services::{Catalog, Entry, Fault, Login, Service},
    speakers::{self, Speaker, explain},
    update::{self, Release},
};

const ID_PLAY: i32 = 10_001;
const ID_NEXT: i32 = 10_002;
const ID_PREVIOUS: i32 = 10_003;
const ID_LOUDER: i32 = 10_004;
const ID_SOFTER: i32 = 10_005;
const ID_REFRESH: i32 = 10_006;
const ID_CHOOSE: i32 = 10_007;
const ID_STREAM: i32 = 10_008;
const ID_SOURCES: i32 = 10_009;
const ID_SEARCH: i32 = 10_010;
const ID_SPEAKERS: i32 = 10_011;
const ID_APPS: i32 = 10_012;
const ID_KEYS: i32 = 10_013;
const ID_PLAY_FOLDER: i32 = 10_014;
const ID_GROUP_LOUDER: i32 = 10_015;
const ID_GROUP_SOFTER: i32 = 10_016;
const ID_SETTINGS: i32 = 10_017;
const ID_LOG_OUT: i32 = 10_018;
const ID_QUEUE: i32 = 10_019;
const ID_ENQUEUE: i32 = 10_020;
const ID_REMOVE: i32 = 10_021;
const ID_SHUFFLE: i32 = 10_022;
const ID_REPEAT: i32 = 10_201;
const ID_CROSSFADE: i32 = 10_202;
const ID_FORWARD: i32 = 10_203;
const ID_BACK: i32 = 10_204;
const ID_GO_TO: i32 = 10_205;
const ID_SLEEP: i32 = 10_206;
const ID_PAUSE_ALL: i32 = 10_207;
const ID_MUTE: i32 = 10_208;
const ID_GROUP_MUTE: i32 = 10_209;
const ID_FADE: i32 = 10_210;
const ID_OPEN_FILE: i32 = 10_023;
const ID_OPEN_ADDRESS: i32 = 10_024;
const ID_NOW: i32 = 10_025;
const ID_TELL_NOW: i32 = 10_026;
const ID_KEEP: i32 = 10_027;
const ID_KEEP_NOW: i32 = 10_028;
const ID_PIN: i32 = 10_029;
const ID_OPEN_SOURCE: i32 = 10_030;

const TICK_MS: i32 = 2_500;
/// Zo lang blijft een app in de lijst nadat hij stil werd.
const KEEP_APP: Duration = Duration::from_secs(30);
/// Zo lang na een eigen wijziging telt het volume dat de speaker meldt niet.
const SETTLE: Duration = Duration::from_secs(4);

fn paused() -> &'static str {
    t!("Gepauzeerd.", "Paused.")
}

fn keys() -> &'static str {
    t!(
        "Bronnen: Enter opent een map of speelt iets af. Backspace gaat terug. \
Control+Enter speelt een hele map af. Control+Shift+Enter zet iets achteraan in de wachtrij. Wat je vaak gebruikt komt bovenaan.\n\n\
Muziekdiensten vastzetten: Control+K zet een dienst vast bovenaan de bronnen, of haalt hem er weer uit. \
Dat kan ook in Alle muziekdiensten. Delete haalt een dienst uit de bronnen. Zoeken in al je bronnen gebruikt dezelfde diensten.\n\n\
Sonos-favorieten: Control+D zet wat je geselecteerd hebt bij je favorieten, Control+Shift+D wat er nu speelt. \
Delete haalt in de map Sonos-favorieten een favoriet weg. Elke Sonos-app ziet dezelfde favorieten.\n\n\
Radiostreams: Control+O opent een PLS- of M3U-bestand, Control+L een internetadres. Ze komen in de map Mijn radiostreams. Delete haalt een stream daar weg.\n\n\
Wachtrij: Control+4 toont wat er klaarstaat op de gekozen speakers. Enter start een nummer, Delete haalt het weg.\n\n\
Speakers: wat speelt wordt vanzelf gekozen, en speelt er niets, dan alle speakers. Spatie kiest een speaker of laat hem los. \
Daarna blijft jouw keuze staan, tot je F5 drukt. Wat je afspeelt klinkt op alle gekozen speakers.\n\n\
Speelt nu: Control+T leest titel, artiest, zender en bitrate voor. Control+5 gaat naar de lijst, waar je ze regel voor regel leest.\n\n\
Control+1: bronnen\nControl+F: zoeken in al je bronnen\nControl+2: speakers\nControl+3: geluid van deze pc\nControl+4: wachtrij\nControl+5: speelt nu\nControl+T: voorlezen wat er speelt\n\
Control+R: herhalen uit, alles of een nummer\nControl+Shift+rechts en Control+Shift+links: 10 seconden vooruit of terug\nControl+J: naar een tijd in het nummer\n\
Control+Shift+P: alles pauzeren, in elke kamer\nControl+E: slaaptimer\nControl+M: de geselecteerde speaker dempen\nControl+Shift+M: de hele groep dempen\n\
Control+spatie of Control+P: afspelen of pauzeren\nControl+rechts of Control+N: volgende\nControl+links of Control+B: vorige\nControl+H: shuffle aan of uit\n\
Control+omhoog en Control+omlaag: volume van de geselecteerde speaker\nControl+Shift+omhoog en Control+Shift+omlaag: volume van de hele groep\nControl+I: instellingen van de geselecteerde speaker\n\
Control+S: stream starten of stoppen\nF5: opnieuw zoeken naar speakers en ze weer vanzelf laten kiezen\nF1: deze uitleg\n\n\
Geluid van deze pc: de lijst toont vanzelf de apps die geluid maken. Tijdens een stream klinkt de app alleen op de speakers. \
Je schermlezer blijft altijd op de pc.\n\n\
Afspelen uit een bron vervangt de wachtrij van de speaker. Radio laat de wachtrij staan. \
Bij radio starten vorige en volgende de zender ervoor of erna uit de lijst waaruit je de zender startte.",
        "Sources: Enter opens a folder or plays something. Backspace goes back. \
Control+Enter plays a whole folder. Control+Shift+Enter adds something to the end of the queue. What you use often comes first.\n\n\
Pinning music services: Control+K pins a service at the top of the sources, or takes it out again. \
This also works in All music services. Delete takes a service out of the sources. Searching all your sources uses the same services.\n\n\
Sonos favorites: Control+D adds what you have selected to your favorites, Control+Shift+D what is playing now. \
In the Sonos favorites folder, Delete removes a favorite. Every Sonos app sees the same favorites.\n\n\
Radio streams: Control+O opens a PLS or M3U file, Control+L an internet address. They go in the My radio streams folder. Delete removes a stream there.\n\n\
Queue: Control+4 shows what is lined up on the chosen speakers. Enter starts a track, Delete removes it.\n\n\
Speakers: what is playing is chosen automatically, and if nothing is playing, all speakers are. Space chooses a speaker or releases it. \
After that your choice stays until you press F5. What you play is heard on all chosen speakers.\n\n\
Now playing: Control+T reads the title, artist, station and bitrate. Control+5 goes to the list, where you can read them line by line.\n\n\
Control+1: sources\nControl+F: search all your sources\nControl+2: speakers\nControl+3: sound from this PC\nControl+4: queue\nControl+5: now playing\nControl+T: read what is playing\n\
Control+R: repeat off, all or one track\nControl+Shift+Right and Control+Shift+Left: 10 seconds forward or back\nControl+J: go to a time in the track\n\
Control+Shift+P: pause everything, in every room\nControl+E: sleep timer\nControl+M: mute the selected speaker\nControl+Shift+M: mute the whole group\n\
Control+Space or Control+P: play or pause\nControl+Right or Control+N: next\nControl+Left or Control+B: previous\nControl+H: shuffle on or off\n\
Control+Up and Control+Down: volume of the selected speaker\nControl+Shift+Up and Control+Shift+Down: volume of the whole group\nControl+I: settings of the selected speaker\n\
Control+S: start or stop the stream\nF5: search for speakers again and let them be chosen automatically\nF1: this help\n\n\
Sound from this PC: the list shows the apps that make sound by itself. During a stream the app is only heard on the speakers. \
Your screen reader always stays on the PC.\n\n\
Playing from a source replaces the speaker's queue. Radio leaves the queue as it is. \
With radio, previous and next start the station before or after it in the list you started it from."
    )
}

mod playback;

/// Een regel in de bronnen.
#[derive(Clone)]
enum Thing {
    Sonos(Item),
    Service(Arc<Service>),
    In(Arc<Service>, Entry),
    AllServices,
    /// De map met eigen radiostreams.
    Streams,
    /// Een nummer in de wachtrij. De plek volgt uit de plek in de lijst.
    Queued(Item),
}

/// Waar een lijst vandaan komt, om er meer van te kunnen laden.
#[derive(Clone)]
enum Place {
    Fixed,
    Results,
    Streams,
    Sonos(String),
    Service(Arc<Service>, String),
    /// De wachtrij van de speaker die een groep leidt.
    Queue(Box<Renderer>),
}

/// Een geopende map in de bronnen.
struct Level {
    title: String,
    place: Place,
    things: Vec<Thing>,
    total: usize,
    selected: u32,
}

impl Level {
    fn new(title: String, place: Place, things: Vec<Thing>, total: usize) -> Self {
        Self { title, place, things, total, selected: 0 }
    }

    fn has_more(&self) -> bool {
        matches!(self.place, Place::Sonos(_) | Place::Service(..) | Place::Queue(_)) && self.things.len() < self.total
    }

    fn rows(&self) -> Vec<String> {
        let results = matches!(self.place, Place::Results);
        let mut rows: Vec<String> = self.things.iter().map(|t| thing_row(t, results)).collect();
        if matches!(self.place, Place::Queue(_)) {
            for (index, row) in rows.iter_mut().enumerate() {
                *row = format!("{}. {row}", index + 1);
            }
        }
        if matches!(self.place, Place::Fixed) {
            for (thing, row) in self.things.iter().zip(&mut rows) {
                if pinned(thing) {
                    *row += t!(", vastgezet", ", pinned");
                }
            }
        }
        if self.has_more() {
            rows.push(t!("Meer laden", "Load more").into());
        }
        rows
    }
}

fn home(catalog: Option<&Catalog>) -> Level {
    let mut things: Vec<Thing> = [
        (t!("Sonos-favorieten", "Sonos favorites"), FAVOURITES),
        (t!("Sonos-afspeellijsten", "Sonos playlists"), PLAYLISTS),
        (t!("Muziekbibliotheek", "Music library"), LIBRARY),
        (t!("Radiozenders", "Radio stations"), RADIO),
    ]
    .map(|(title, id)| Thing::Sonos(Item { id: id.into(), title: title.into(), is_container: true, ..Item::default() }))
    .into();
    if let Some(catalog) = catalog {
        things.extend(catalog.mine().into_iter().map(Thing::Service));
    }
    if !own::streams().is_empty() {
        things.push(Thing::Streams);
    }
    // Eerst wat is vastgezet, dan wat vaak gebruikt is; de rest houdt zijn volgorde.
    things.sort_by_key(|t| Reverse((pinned(t), thing_key(t).map_or(0, |k| own::uses(&k)))));
    if catalog.is_some() {
        things.push(Thing::AllServices);
    }
    let total = things.len();
    Level::new(t!("Bronnen", "Sources").into(), Place::Fixed, things, total)
}

fn pinned(thing: &Thing) -> bool {
    thing_key(thing).is_some_and(|key| own::pin(&key) == Some(true))
}

/// Waaronder het gebruik van een bron aan het begin wordt geteld.
fn thing_key(thing: &Thing) -> Option<String> {
    match thing {
        Thing::Sonos(item) => Some(item.id.clone()),
        Thing::Service(service) | Thing::In(service, _) => Some(service.key()),
        Thing::Streams => Some("streams".into()),
        Thing::AllServices | Thing::Queued(_) => None,
    }
}

fn thing_row(thing: &Thing, results: bool) -> String {
    match thing {
        Thing::Sonos(item) => {
            let row = item_row(item);
            if results { tf!("{row}, Muziekbibliotheek", "{row}, Music library") } else { row }
        }
        Thing::Queued(item) => item_row(item),
        Thing::Service(service) if service.needs_login() => {
            tf!("{}, inloggen nodig", "{}, sign-in needed", service.name)
        }
        Thing::Service(service) => tf!("{}, map", "{}, folder", service.name),
        Thing::AllServices => t!("Alle muziekdiensten, map", "All music services, folder").into(),
        Thing::Streams => t!("Mijn radiostreams, map", "My radio streams, folder").into(),
        Thing::In(service, entry) => {
            let mut row =
                if entry.title.is_empty() { t!("Zonder titel", "Untitled").to_owned() } else { entry.title.clone() };
            if !entry.artist.is_empty() && entry.artist != entry.title {
                row += &format!(", {}", entry.artist);
            }
            let kind = match entry.kind.as_str() {
                "track" => t!("nummer", "track"),
                "album" => "album",
                "artist" => t!("artiest", "artist"),
                "playlist" => t!("afspeellijst", "playlist"),
                "program" | "stream" => t!("zender", "station"),
                "show" => "podcast",
                "episode" => t!("aflevering", "episode"),
                _ if entry.can_open => t!("map", "folder"),
                _ => "",
            };
            if !kind.is_empty() && (results || entry.can_open) {
                row += &format!(", {kind}");
            }
            if results {
                row += &format!(", {}", service.name);
            }
            row
        }
    }
}

fn item_row(item: &Item) -> String {
    let title = match item.id.as_str() {
        // Sonos geeft de vaste mappen van de bibliotheek Engelse namen.
        "A:ARTIST" => t!("Uitvoerende artiesten", "Performing artists"),
        "A:ALBUMARTIST" => t!("Artiesten", "Artists"),
        "A:ALBUM" => "Albums",
        "A:GENRE" => "Genres",
        "A:COMPOSER" => t!("Componisten", "Composers"),
        "A:TRACKS" => t!("Nummers", "Tracks"),
        "A:PLAYLISTS" => t!("Afspeellijsten", "Playlists"),
        _ if item.title.is_empty() => t!("Zonder titel", "Untitled"),
        _ => &item.title,
    };
    let mut row = title.to_owned();
    if !item.artist.is_empty() {
        row += &format!(", {}", item.artist);
    }
    if item.can_open() {
        row += t!(", map", ", folder");
    } else if item.metadata.contains("SA_RINCON") && !item.can_play() {
        row += t!(", map van een muziekdienst", ", folder of a music service");
    } else if !item.can_play() {
        row += t!(", alleen te openen in de Sonos-app", ", can only be opened in the Sonos app");
    }
    row
}

fn count(number: usize, one: &str, many: &str) -> String {
    if number == 1 { format!("1 {one}") } else { format!("{number} {many}") }
}

/// Waar in gezocht wordt.
#[derive(Clone)]
enum Scope {
    All,
    Library,
    Service(Arc<Service>),
}

/// Werk dat in volgorde naar de speakers gaat.
enum Job {
    Volume(Renderer, u8),
    /// Verandering, en of dit een nieuwe reeks begint.
    Group(Renderer, i32, bool),
    Setting(Renderer, Setting, i32),
}

struct AppEntry {
    /// Leeg voor al het geluid van de pc.
    name: String,
    source: Source,
    heard: Instant,
}

impl AppEntry {
    fn label(&self) -> &str {
        if self.name.is_empty() {
            t!("Alle geluid van deze pc, behalve je schermlezer", "All sound from this PC, except your screen reader")
        } else {
            &self.name
        }
    }
}

/// De zenders uit de lijst waaruit het laatst een zender is gestart, voor vorige en volgende.
#[derive(Clone)]
struct Stations {
    items: Vec<Item>,
    index: usize,
    /// Wat de speaker dan als adres meldt. Klopt dat niet meer, dan speelt er iets anders.
    uri: String,
}

impl Stations {
    /// De plek van de vorige of volgende zender, of `None` aan het eind van de lijst.
    fn beside(&self, forward: bool) -> Option<usize> {
        let index = if forward { self.index + 1 } else { self.index.checked_sub(1)? };
        (index < self.items.len()).then_some(index)
    }
}

struct State {
    stations: Option<Stations>,
    speakers: Vec<Speaker>,
    chosen: Vec<String>,
    /// Of de gebruiker zelf speakers koos. Dan verandert de keuze niet meer vanzelf.
    own_choice: bool,
    /// Na pauzeren in SonoRust blijft de keuze staan tot er weer iets speelt.
    paused: bool,
    /// Hoe vaak achter elkaar er niets speelde. Tussen twee zenders is het ook even stil.
    silent: u32,
    /// De leider van de gekozen groep die het laatst speelde.
    last_lead: Option<String>,
    /// Bitrates van wat er speelt. `None` als hij nog wordt opgehaald, leeg als hij niet bekend is.
    rates: HashMap<now::Source, Option<String>>,
    levels: Vec<Level>,
    apps: Vec<AppEntry>,
    live: Option<Live>,
    /// Er loopt iets waarop gewacht moet worden voordat het volgende kan.
    busy: bool,
    polling: bool,
    touched: HashMap<String, Instant>,
    jobs: mpsc::Sender<Job>,
    /// Wanneer het groepsvolume voor het laatst veranderde.
    group_changed: Option<Instant>,
    catalog: Option<Arc<Catalog>>,
    scopes: Vec<Scope>,
    timer: Option<Timer<Frame>>,
}

pub struct Window {
    frame: Frame,
    sources: ListBox,
    query: TextCtrl,
    scope: Choice,
    speakers: ListBox,
    volume: Slider,
    apps: Choice,
    stream: Button,
    now: ListBox,
    live: StaticText,
    state: RefCell<State>,
}

thread_local! {
    static WINDOW: RefCell<Option<Rc<Window>>> = const { RefCell::new(None) };
}

fn with_window(f: impl FnOnce(&Rc<Window>)) {
    let window = WINDOW.with_borrow(Clone::clone);
    if let Some(window) = window {
        f(&window);
    }
}

/// Doet `work` op een eigen thread en geeft het resultaat aan `then` in het venster.
fn background<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    then: impl FnOnce(&Rc<Window>, T) + Send + 'static,
) {
    thread::spawn(move || {
        let result = work();
        post_to_ui(move || with_window(|w| then(w, result)));
    });
}

/// Het nummer van de laatste inlogpoging. Een nieuwe poging laat de vorige stoppen met wachten.
static LOGIN: AtomicU32 = AtomicU32::new(0);

/// Stuurt wijzigingen naar de speakers. Van een reeks snelle wijzigingen telt alleen het resultaat.
fn job_worker() -> mpsc::Sender<Job> {
    let (send, receive) = mpsc::channel::<Job>();
    thread::spawn(move || {
        while let Ok(first) = receive.recv() {
            let mut volumes: HashMap<String, (Renderer, u8)> = HashMap::new();
            let mut groups: HashMap<String, (Renderer, i32, bool)> = HashMap::new();
            let mut settings: HashMap<(String, Setting), (Renderer, i32)> = HashMap::new();
            for job in std::iter::once(first).chain(receive.try_iter()) {
                match job {
                    Job::Volume(device, volume) => {
                        volumes.insert(device.uuid().to_owned(), (device, volume));
                    }
                    Job::Group(device, by, start) => {
                        let sum = groups.entry(device.uuid().to_owned()).or_insert((device, 0, false));
                        sum.1 += by;
                        sum.2 |= start;
                    }
                    Job::Setting(device, setting, value) => {
                        settings.insert((device.uuid().to_owned(), setting), (device, value));
                    }
                }
            }
            let tell = |message: String| post_to_ui(move || with_window(|w| w.say(&message)));
            for (device, volume) in volumes.into_values() {
                if let Err(error) = device.set_volume(volume) {
                    tell(tf!(
                        "Volume van {} niet gewijzigd: {}.",
                        "Volume of {} not changed: {}.",
                        device.name,
                        explain(&error)
                    ));
                }
            }
            for (device, by, start) in groups.into_values() {
                match device.change_group_volume(by, start) {
                    Ok(volume) => {
                        tell(tf!("Groepsvolume {volume}", "Group volume {volume}"));
                        post_to_ui(|| with_window(|w| w.poll()));
                    }
                    Err(error) => {
                        tell(tf!("Groepsvolume niet gewijzigd: {}.", "Group volume not changed: {}.", explain(&error)))
                    }
                }
            }
            for ((_, setting), (device, value)) in settings {
                if let Err(error) = device.change_setting(setting, value) {
                    tell(tf!(
                        "Instelling van {} niet gewijzigd: {}.",
                        "Setting of {} not changed: {}.",
                        device.name,
                        explain(&error)
                    ));
                }
            }
        }
    });
    send
}

fn menu_bar() -> MenuBar {
    let item = |menu: &Menu, id: i32, label: &str, key: &str| {
        menu.append(id, &menu_label(label, key), "", ItemKind::Normal);
    };
    let play = Menu::builder().build();
    item(&play, ID_PLAY, t!("Afspelen of pauzeren", "Play or pause"), "Ctrl+P");
    item(&play, ID_NEXT, t!("Volgende", "Next"), "Ctrl+N");
    item(&play, ID_PREVIOUS, t!("Vorige", "Previous"), "Ctrl+B");
    play.append(ID_FORWARD, t!("10 seconden vooruit", "Forward 10 seconds"), "", ItemKind::Normal);
    play.append(ID_BACK, t!("10 seconden terug", "Back 10 seconds"), "", ItemKind::Normal);
    item(&play, ID_GO_TO, t!("Naar een tijd in het nummer...", "Go to a time in the track..."), "Ctrl+J");
    item(&play, ID_PAUSE_ALL, t!("Alles pauzeren", "Pause everything"), "Ctrl+Shift+P");
    item(&play, ID_SLEEP, t!("Slaaptimer...", "Sleep timer..."), "Ctrl+E");
    item(&play, ID_TELL_NOW, t!("Voorlezen wat er speelt", "Read what is playing"), "Ctrl+T");
    play.append(ID_OPEN_SOURCE, t!("Geselecteerde bron openen", "Open selected source"), "", ItemKind::Normal);
    item(&play, ID_PLAY_FOLDER, t!("Geselecteerde bron afspelen", "Play selected source"), "Ctrl+Enter");
    item(&play, ID_OPEN_FILE, t!("Radiobestand openen...", "Open radio file..."), "Ctrl+O");
    item(&play, ID_OPEN_ADDRESS, t!("Adres van radiostream openen...", "Open radio stream address..."), "Ctrl+L");
    item(&play, ID_ENQUEUE, t!("Toevoegen aan wachtrij", "Add to queue"), "Ctrl+Shift+Enter");
    item(&play, ID_PIN, t!("Bron vastzetten of losmaken", "Pin or unpin source"), "Ctrl+K");
    item(&play, ID_KEEP, t!("Selectie toevoegen aan Sonos-favorieten", "Add selection to Sonos favorites"), "Ctrl+D");
    item(
        &play,
        ID_KEEP_NOW,
        t!("Wat nu speelt toevoegen aan Sonos-favorieten", "Add what is playing to Sonos favorites"),
        "Ctrl+Shift+D",
    );
    play.append(ID_REMOVE, t!("Verwijderen", "Remove"), "", ItemKind::Normal);
    item(&play, ID_SHUFFLE, t!("Shuffle aan of uit", "Shuffle on or off"), "Ctrl+H");
    item(&play, ID_REPEAT, t!("Herhalen: uit, alles of een nummer", "Repeat: off, all or one track"), "Ctrl+R");
    play.append(ID_CROSSFADE, t!("Crossfade aan of uit", "Crossfade on or off"), "", ItemKind::Normal);
    item(&play, ID_STREAM, t!("Stream starten of stoppen", "Start or stop stream"), "Ctrl+S");
    play.append(
        ID_LOG_OUT,
        t!("Uitloggen bij geselecteerde dienst", "Sign out of selected service"),
        "",
        ItemKind::Normal,
    );
    item(&play, ID_EXIT, t!("Afsluiten", "Exit"), "Alt+F4");
    let speakers = Menu::builder().build();
    speakers.append(ID_CHOOSE, t!("Speaker kiezen of loslaten", "Choose or release speaker"), "", ItemKind::Normal);
    item(&speakers, ID_LOUDER, t!("Harder", "Louder"), "Ctrl+Up");
    item(&speakers, ID_SOFTER, t!("Zachter", "Softer"), "Ctrl+Down");
    item(&speakers, ID_GROUP_LOUDER, t!("Hele groep harder", "Whole group louder"), "Ctrl+Shift+Up");
    item(&speakers, ID_GROUP_SOFTER, t!("Hele groep zachter", "Whole group softer"), "Ctrl+Shift+Down");
    item(&speakers, ID_MUTE, t!("Dempen aan of uit", "Mute or unmute"), "Ctrl+M");
    item(&speakers, ID_GROUP_MUTE, t!("Hele groep dempen aan of uit", "Mute or unmute whole group"), "Ctrl+Shift+M");
    speakers.append(ID_FADE, t!("Langzaam naar een volume...", "Fade to a volume..."), "", ItemKind::Normal);
    item(&speakers, ID_SETTINGS, t!("Instellingen van speaker...", "Speaker settings..."), "Ctrl+I");
    item(&speakers, ID_REFRESH, t!("Opnieuw zoeken", "Search again"), "F5");
    let go = Menu::builder().build();
    item(&go, ID_SOURCES, t!("Bronnen", "Sources"), "Ctrl+1");
    item(&go, ID_SPEAKERS, "Speakers", "Ctrl+2");
    item(&go, ID_APPS, t!("Geluid van deze pc", "Sound from this PC"), "Ctrl+3");
    item(&go, ID_QUEUE, t!("Wachtrij", "Queue"), "Ctrl+4");
    item(&go, ID_NOW, t!("Speelt nu", "Now playing"), "Ctrl+5");
    item(&go, ID_SEARCH, t!("Zoeken", "Search"), "Ctrl+F");
    let help = Menu::builder().build();
    item(&help, ID_KEYS, t!("Sneltoetsen", "Keyboard shortcuts"), "F1");
    MenuBar::builder()
        .append(play, t!("&Afspelen", "&Playback"))
        .append(speakers, "&Speakers")
        .append(go, t!("&Ga naar", "&Go to"))
        .append(help, "&Help")
        .build()
}

impl Window {
    pub fn open() {
        let frame = Frame::builder().with_title("SonoRust").build();
        window_geometry::apply_defaults(&frame, Size::new(700, 740), Size::new(480, 560));
        frame.set_menu_bar(menu_bar());
        frame.create_status_bar(1, 0, -1, "status");
        let panel = Panel::builder(&frame).build();
        let gap = panel.from_dip_int(6);
        let all = BoxSizer::builder(Orientation::Vertical).build();
        // Het label komt steeds vlak voor het besturingselement, zodat NVDA het daarbij voorleest.
        let label = |text: &str| {
            let label = StaticText::builder(&panel).with_label(text).build();
            all.add(&label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, gap);
        };

        label(t!("&Bronnen", "S&ources"));
        let sources = ListBox::builder(&panel).build();
        sources.set_name(t!("Bronnen", "Sources"));
        all.add(&sources, 2, SizerFlag::Expand | SizerFlag::All, gap);
        label(t!("&Zoeken", "S&earch"));
        let query = TextCtrl::builder(&panel).with_style(TextCtrlStyle::ProcessEnter).build();
        query.set_name(t!("Zoeken", "Search"));
        all.add(&query, 0, SizerFlag::Expand | SizerFlag::All, gap);
        label(t!("Zoeken &in", "Search &in"));
        let scope = Choice::builder(&panel).build();
        scope.set_name(t!("Zoeken in", "Search in"));
        all.add(&scope, 0, SizerFlag::Expand | SizerFlag::All, gap);
        label(t!("S&peakers", "Spea&kers"));
        let list = ListBox::builder(&panel).build();
        list.set_name("Speakers");
        all.add(&list, 1, SizerFlag::Expand | SizerFlag::All, gap);
        label(t!("&Volume van geselecteerde speaker", "&Volume of selected speaker"));
        let volume = Slider::builder(&panel).with_value(0).with_natural_keys(true).build();
        volume.set_name(t!("Volume van geselecteerde speaker", "Volume of selected speaker"));
        volume.enable(false);
        all.add(&volume, 0, SizerFlag::Expand | SizerFlag::All, gap);
        let settings = Button::builder(&panel).with_label(t!("I&nstellingen van speaker", "Speaker se&ttings")).build();
        settings.on_click(|_| with_window(|w| w.command(ID_SETTINGS)));
        all.add(&settings, 0, SizerFlag::All, gap);
        let buttons = BoxSizer::builder(Orientation::Horizontal).build();
        for (text, id) in [
            (t!("Vo&rige", "P&revious"), ID_PREVIOUS),
            (t!("&Afspelen of pauzeren", "Play or p&ause"), ID_PLAY),
            (t!("V&olgende", "&Next"), ID_NEXT),
        ] {
            let button = Button::builder(&panel).with_label(text).build();
            button.on_click(move |_| with_window(|w| w.command(id)));
            buttons.add(&button, 0, SizerFlag::Right, gap);
        }
        all.add_sizer(&buttons, 0, SizerFlag::All, gap);
        label(t!("Speelt n&u", "No&w playing"));
        let now = ListBox::builder(&panel).build();
        now.set_name(t!("Speelt nu", "Now playing"));
        all.add(&now, 1, SizerFlag::Expand | SizerFlag::All, gap);
        label(t!("&Geluid van deze pc", "Sound from this P&C"));
        let apps = Choice::builder(&panel).build();
        apps.set_name(t!("Geluid van deze pc", "Sound from this PC"));
        all.add(&apps, 0, SizerFlag::Expand | SizerFlag::All, gap);
        let stream = Button::builder(&panel).with_label(t!("S&tream starten", "Start strea&m")).build();
        all.add(&stream, 0, SizerFlag::All, gap);
        let live = StaticText::builder(&panel).with_label("").build();
        live_region::set_live_region(&live);
        all.add(&live, 0, SizerFlag::Expand, 0);
        panel.set_sizer(all, true);

        let state = State {
            speakers: Vec::new(),
            chosen: Vec::new(),
            own_choice: false,
            paused: false,
            silent: 0,
            last_lead: None,
            rates: HashMap::new(),
            levels: vec![home(None)],
            apps: Vec::new(),
            live: None,
            busy: false,
            polling: false,
            touched: HashMap::new(),
            jobs: job_worker(),
            group_changed: None,
            catalog: None,
            scopes: Vec::new(),
            stations: None,
            timer: None,
        };
        let window = Rc::new(Self {
            frame,
            sources,
            query,
            scope,
            speakers: list,
            volume,
            apps,
            stream,
            now,
            live,
            state: RefCell::new(state),
        });
        WINDOW.with_borrow_mut(|slot| *slot = Some(Rc::clone(&window)));
        window.bind();
        window.show_level();
        window.show_scopes();
        window.list_apps();
        window.show_now();
        window.frame.show(true);
        instance::mark(window.frame.get_handle());
        window.sources.set_focus();
        window.find_speakers();
        let timer = Timer::new(&window.frame);
        // Apps bij elke tik, de speakers om en om.
        let even = Cell::new(false);
        timer.on_tick(move |_| {
            with_window(|w| {
                w.list_apps();
                if even.replace(!even.get()) {
                    w.poll();
                }
            });
        });
        timer.start(TICK_MS, false);
        window.state.borrow_mut().timer = Some(timer);
        background(update::check, |w, found| {
            if let Some(release) = found {
                w.offer_update(release);
            }
        });
    }

    fn bind(&self) {
        self.frame.on_menu_selected(|event| {
            let id = event.get_id();
            with_window(|w| w.command(id));
        });
        self.frame.bind_internal(EventType::CLOSE_WINDOW, |event| {
            with_window(|w| w.closing());
            event.skip(true);
        });
        self.sources.on_item_double_clicked(|_| with_window(|w| w.open_selected()));
        // CHAR_HOOK in plaats van KEY_DOWN: Enter wordt anders al verbruikt door de dialoognavigatie.
        self.sources.bind_internal(EventType::CHAR_HOOK, |event| {
            on_key(event, |code| match code {
                WXK_RETURN | WXK_NUMPAD_ENTER => Some(Window::open_selected),
                WXK_BACK => Some(Window::go_back),
                WXK_DELETE | WXK_NUMPAD_DELETE => Some(Window::remove_selected),
                _ => None,
            });
        });
        self.query.on_text_enter(|_| with_window(|w| w.search()));
        self.query.on_text_changed(|_| with_window(|w| w.query_changed()));
        self.speakers.on_selection_changed(|_| with_window(|w| w.show_volume()));
        self.speakers.bind_internal(EventType::CHAR_HOOK, |event| {
            on_key(event, |code| match code {
                WXK_SPACE | WXK_RETURN | WXK_NUMPAD_ENTER => Some(Window::toggle_speaker),
                _ => None,
            });
        });
        // Overal behalve in het zoekveld, waar deze toetsen bij het typen horen.
        self.frame.bind_internal(EventType::CHAR_HOOK, |event| {
            let control = event.control_down() && !event.alt_down();
            let (only_control, with_shift) = (control && !event.shift_down(), control && event.shift_down());
            let id = match event.get_key_code().unwrap_or(0) {
                WXK_LEFT if only_control => Some(ID_PREVIOUS),
                WXK_RIGHT if only_control => Some(ID_NEXT),
                WXK_LEFT if with_shift => Some(ID_BACK),
                WXK_RIGHT if with_shift => Some(ID_FORWARD),
                WXK_SPACE if only_control => Some(ID_PLAY),
                _ => None,
            };
            let mut used = false;
            if let Some(id) = id {
                with_window(|w| {
                    if !w.query.has_focus() {
                        used = true;
                        w.command(id);
                    }
                });
            }
            event.skip(!used);
        });
        self.volume.on_slider(|_| {
            with_window(|w| {
                let value = u8::try_from(w.volume.value().clamp(0, 100)).unwrap_or(0);
                w.set_volume(value);
            });
        });
        self.stream.on_click(|_| with_window(|w| w.toggle_stream()));
    }

    fn command(&self, id: i32) {
        match id {
            ID_EXIT => {
                self.frame.close(false);
            }
            ID_PLAY => self.transport(ID_PLAY),
            ID_NEXT => self.transport(ID_NEXT),
            ID_PREVIOUS => self.transport(ID_PREVIOUS),
            ID_LOUDER => self.nudge(2),
            ID_SOFTER => self.nudge(-2),
            ID_GROUP_LOUDER => self.nudge_group(2),
            ID_GROUP_SOFTER => self.nudge_group(-2),
            ID_SETTINGS => self.settings(),
            ID_LOG_OUT => self.log_out(),
            ID_QUEUE => self.open_queue(),
            ID_ENQUEUE => self.enqueue_selected(),
            ID_REMOVE => self.remove_selected(),
            ID_OPEN_SOURCE => self.open_selected(),
            ID_PIN => self.toggle_pin(),
            ID_KEEP => self.keep_selected(),
            ID_KEEP_NOW => self.keep_playing(),
            ID_OPEN_FILE => self.open_file(),
            ID_OPEN_ADDRESS => self.open_address(),
            ID_SHUFFLE => self.toggle_shuffle(),
            ID_REPEAT => self.change_repeat(),
            ID_CROSSFADE => self.toggle_crossfade(),
            ID_FORWARD => self.skip(10),
            ID_BACK => self.skip(-10),
            ID_GO_TO => self.go_to_time(),
            ID_SLEEP => self.sleep_timer(),
            ID_PAUSE_ALL => self.pause_all(),
            ID_MUTE => self.toggle_mute(),
            ID_GROUP_MUTE => self.toggle_group_mute(),
            ID_FADE => self.fade(),
            ID_REFRESH => {
                self.list_apps();
                {
                    let mut state = self.state.borrow_mut();
                    state.own_choice = false;
                    state.paused = false;
                }
                self.find_speakers();
            }
            ID_CHOOSE => self.toggle_speaker(),
            ID_STREAM => self.toggle_stream(),
            ID_SOURCES => self.sources.set_focus(),
            ID_SPEAKERS => self.speakers.set_focus(),
            ID_APPS => self.apps.set_focus(),
            ID_NOW => self.now.set_focus(),
            ID_TELL_NOW => self.tell_now(),
            ID_SEARCH => self.query.set_focus(),
            ID_PLAY_FOLDER => self.play_selected(),
            ID_KEYS => {
                MessageDialog::builder(
                    &self.frame,
                    keys(),
                    t!("Sneltoetsen van SonoRust", "SonoRust keyboard shortcuts"),
                )
                .with_style(MessageDialogStyle::OK)
                .build()
                .show_modal();
            }
            _ => {}
        }
    }

    /// Laat de schermlezer iets zeggen en zet het in de statusbalk.
    fn say(&self, message: &str) {
        self.frame.set_status_text(message, 0);
        live_region::announce(self.live, message);
    }

    /// Of er iets nieuws kan beginnen. Zo niet, dan wordt dat gezegd.
    fn begin(&self) -> bool {
        let busy = std::mem::replace(&mut self.state.borrow_mut().busy, true);
        if busy {
            self.say(t!("Nog even bezig met de vorige opdracht.", "Still busy with the previous command."));
        }
        !busy
    }

    fn done(&self) {
        self.state.borrow_mut().busy = false;
    }

    /// Vraagt iets met Ja en Nee.
    fn ask(&self, title: &str, question: &str) -> bool {
        MessageDialog::builder(&self.frame, question, title)
            .with_style(MessageDialogStyle::YesNo | MessageDialogStyle::IconQuestion)
            .build()
            .show_modal()
            == ID_YES
    }

    fn offer_update(&self, release: Release) {
        let question = tf!(
            "SonoRust {} is beschikbaar. Je hebt nu versie {}. Wil je de nieuwe versie downloaden en installeren? \
             SonoRust start daarna opnieuw.",
            "SonoRust {} is available. You now have version {}. Do you want to download and install the new version? SonoRust restarts afterwards.",
            release.version,
            env!("CARGO_PKG_VERSION")
        );
        if !self.ask(t!("Nieuwe versie", "New version"), &question) {
            return;
        }
        self.say(t!("Nieuwe versie downloaden.", "Downloading the new version."));
        background(
            move || update::install(&release),
            |w, result| match result {
                Ok(()) => {
                    w.say(t!("SonoRust start opnieuw.", "SonoRust is restarting."));
                    w.frame.close(true);
                }
                Err(why) => w.say(&tf!("Bijwerken lukte niet: {why}.", "Updating failed: {why}.")),
            },
        );
    }

    // Speakers

    fn find_speakers(&self) {
        if !self.begin() {
            return;
        }
        self.say(t!("Speakers zoeken.", "Searching for speakers."));
        background(speakers::find, |w, found| {
            w.done();
            w.show_speakers(found, true);
            let state = w.state.borrow();
            let chosen = state.chosen.len();
            let message = if state.speakers.is_empty() {
                t!(
                    "Geen Sonos-speakers gevonden. Druk op F5 om opnieuw te zoeken.",
                    "No Sonos speakers found. Press F5 to search again."
                )
                .to_owned()
            } else {
                tf!(
                    "{} gevonden, {chosen} gekozen.",
                    "{} found, {chosen} chosen.",
                    count(state.speakers.len(), "speaker", "speakers")
                )
            };
            drop(state);
            w.say(&message);
            w.load_services();
        });
    }

    fn poll(&self) {
        let (devices, stream, capturing) = {
            let mut state = self.state.borrow_mut();
            if state.polling || state.busy || state.speakers.is_empty() {
                return;
            }
            state.polling = true;
            let (on, off): (Vec<&Speaker>, Vec<&Speaker>) = state.speakers.iter().partition(|s| s.online);
            let devices: Vec<Renderer> = on.into_iter().chain(off).map(|s| s.device.clone()).collect();
            (devices, state.live.as_ref().map(Live::check), state.live.as_ref().is_none_or(Live::is_capturing))
        };
        background(
            move || (speakers::read(devices), capturing && stream.as_ref().is_none_or(live::still_plays), stream),
            |w, (found, plays, stream)| {
                w.state.borrow_mut().polling = false;
                if w.state.borrow().busy {
                    return;
                }
                // Als niets antwoordt ligt het netwerk er even uit. Dan blijft staan wat er stond.
                if !found.is_empty() {
                    w.show_speakers(found, false);
                }
                let same = w.state.borrow().live.as_ref().map(|l| l.check().1) == stream.map(|s| s.1);
                if !plays && same {
                    let ended = w.state.borrow_mut().live.take();
                    if let Some(live) = ended {
                        thread::spawn(move || live.stop());
                    }
                    w.stream.set_label(t!("S&tream starten", "Start strea&m"));
                    w.say(t!("De stream is gestopt.", "The stream has stopped."));
                }
            },
        );
    }

    fn show_speakers(&self, mut found: Vec<Speaker>, new: bool) {
        let selected = self.speakers.get_selection();
        let old = self.selected_speaker().map(|i| self.state.borrow().speakers[i].id().to_owned());
        let place = found.iter().position(|s| Some(s.id()) == old.as_deref()).map(|i| i as u32);
        {
            let mut state = self.state.borrow_mut();
            for speaker in found.iter_mut().filter(|s| s.online) {
                let recent = state.touched.get(speaker.id()).is_some_and(|t| t.elapsed() < SETTLE);
                if let Some(old) = state.speakers.iter().find(|s| s.id() == speaker.id())
                    && (recent || speaker.volume.is_none())
                {
                    speaker.volume = old.volume;
                    speaker.muted = old.muted;
                }
            }
            if found.iter().any(|s| s.playing) {
                state.silent = 0;
                state.paused = false;
            } else {
                state.silent += 1;
            }
            if !state.own_choice && !state.paused && (state.silent == 0 || state.silent > 1 || new) {
                state.chosen = speakers::automatic(&found);
            } else if new {
                state.chosen.retain(|id| found.iter().any(|s| s.id() == id));
            }
            if let Some(lead) = found.iter().find(|s| s.playing && state.chosen.iter().any(|c| c == s.id())) {
                state.last_lead = Some(lead.coordinator.clone());
            }
            state.speakers = found;
        }
        let rows = self.speaker_rows();
        if self.speakers.get_count() as usize == rows.len() {
            for index in 0..rows.len() {
                self.refresh_row(index);
            }
        } else {
            self.speakers.clear();
            for row in &rows {
                self.speakers.append(row);
            }
        }
        // Een speaker die erbij komt schuift de rest op. De selectie blijft op dezelfde speaker.
        let place = place.or(selected).unwrap_or(0);
        if !rows.is_empty() && self.speakers.get_selection() != Some(place) {
            self.speakers.set_selection(place.min(rows.len() as u32 - 1), true);
        }
        self.show_volume();
        self.load_rates();
        self.show_now();
    }

    // Speelt nu

    /// Wat er op de gekozen speakers speelt, met de namen van de speakers.
    fn playing_now(&self) -> Vec<(String, Now)> {
        let state = self.state.borrow();
        let chosen = |lead: &str| {
            state.speakers.iter().any(|s| s.coordinator == lead && state.chosen.iter().any(|c| c == s.id()))
        };
        let leads = state.speakers.iter().filter(|s| chosen(s.id()));
        leads
            .filter_map(|lead| {
                let members = state.speakers.iter().filter(|s| s.coordinator == lead.id());
                let names: Vec<&str> = members.map(|s| s.device.name.as_str()).collect();
                Some((names.join(t!(" en ", " and ")), lead.now.clone()?))
            })
            .collect()
    }

    /// Haalt de bitrate op van wat er nieuw is. Dat gaat een keer per zender of nummer.
    fn load_rates(&self) {
        let playing = self.playing_now();
        let mut state = self.state.borrow_mut();
        state.rates.retain(|source, _| playing.iter().any(|(_, now)| now.source == *source));
        for (_, now) in playing {
            if state.rates.contains_key(&now.source) {
                continue;
            }
            // Zonder diensten is het adres soms nog niet te vinden. De volgende keer dan.
            let Some(catalog) = state.catalog.clone() else {
                continue;
            };
            // Het geluid van deze pc gaat ongecomprimeerd: 44.100 keer per seconde, stereo, 16 bit.
            if state.live.as_ref().is_some_and(|l| l.check().1 == now.source.track) {
                state.rates.insert(now.source, Some("1411 kbps".into()));
                continue;
            }
            state.rates.insert(now.source.clone(), None);
            background(
                move || {
                    let rate = now::bitrate(&now.source, Some(&catalog)).unwrap_or_default();
                    (now.source, rate)
                },
                |w, (source, rate)| {
                    if let Some(known) = w.state.borrow_mut().rates.get_mut(&source) {
                        *known = Some(rate);
                    }
                    w.show_now();
                },
            );
        }
    }

    fn now_rows(&self) -> Vec<String> {
        let playing = self.playing_now();
        let state = self.state.borrow();
        let several = playing.len() > 1;
        let mut rows = Vec::new();
        for (names, now) in playing {
            if several {
                rows.push(tf!("Op {names}", "On {names}"));
            }
            let or_unknown =
                |text: &str| if text.is_empty() { t!("niet bekend", "unknown").to_owned() } else { text.to_owned() };
            rows.push(tf!("Titel: {}", "Title: {}", or_unknown(&now.title)));
            rows.push(tf!("Artiest: {}", "Artist: {}", or_unknown(&now.artist)));
            if !now.album.is_empty() {
                rows.push(format!("Album: {}", now.album));
            }
            if !now.station.is_empty() {
                rows.push(tf!("Zender: {}", "Station: {}", now.station));
            }
            rows.push(match state.rates.get(&now.source) {
                Some(Some(rate)) => format!("Bitrate: {}", or_unknown(rate)),
                _ => t!("Bitrate: wordt opgehaald", "Bitrate: checking").into(),
            });
            if !now.quality.is_empty() {
                rows.push(tf!("Kwaliteit: {}", "Quality: {}", now.quality));
            }
        }
        if rows.is_empty() {
            rows.push(t!("Er speelt niets op de gekozen speakers", "Nothing is playing on the chosen speakers").into());
        }
        rows
    }

    /// Past alleen aan wat anders is, zodat een schermlezer niet steeds opnieuw begint.
    fn show_now(&self) {
        let rows = self.now_rows();
        let selected = self.now.get_selection();
        if self.now.get_count() as usize == rows.len() {
            for (index, row) in (0u32..).zip(&rows) {
                if self.now.get_string(index).as_ref() != Some(row) {
                    self.now.set_string(index, row);
                }
            }
            if self.now.get_selection() == selected {
                return;
            }
        } else {
            self.now.clear();
            for row in &rows {
                self.now.append(row);
            }
        }
        self.now.set_selection(selected.unwrap_or(0).min(rows.len() as u32 - 1), true);
    }

    fn speaker_rows(&self) -> Vec<String> {
        let state = self.state.borrow();
        state
            .speakers
            .iter()
            .map(|s| {
                let chosen = state.chosen.iter().any(|id| id == s.id());
                let mates: Vec<&str> = state
                    .speakers
                    .iter()
                    .filter(|o| o.coordinator == s.coordinator && o.id() != s.id())
                    .map(|o| o.device.name.as_str())
                    .collect();
                let mut row = format!(
                    "{}, {}",
                    s.device.name,
                    if chosen { t!("gekozen", "chosen") } else { t!("niet gekozen", "not chosen") }
                );
                if !s.online {
                    row += t!(", niet bereikbaar", ", can't be reached");
                } else if s.fixed {
                    row += t!(", vast volume", ", fixed volume");
                } else if let Some(volume) = s.volume {
                    row += &format!(", volume {volume}");
                }
                if s.muted {
                    row += t!(", gedempt", ", muted");
                }
                if s.playing {
                    row += t!(", speelt", ", playing");
                }
                if let Some(battery) = s.battery {
                    let charging = if battery.charging {
                        t!("aan het laden", "charging")
                    } else {
                        t!("niet aan het laden", "not charging")
                    };
                    row +=
                        &tf!(", batterij {} procent, {charging}", ", battery {} percent, {charging}", battery.percent);
                }
                if !mates.is_empty() {
                    row += &tf!(", samen met {}", ", together with {}", mates.join(t!(" en ", " and ")));
                }
                row
            })
            .collect()
    }

    /// Past een regel aan zonder de lijst opnieuw op te bouwen, en alleen als er iets verandert.
    fn refresh_row(&self, index: usize) {
        if let Some(row) = self.speaker_rows().get(index)
            && self.speakers.get_string(index as u32).as_ref() != Some(row)
        {
            let selected = self.speakers.get_selection();
            self.speakers.set_string(index as u32, row);
            if selected == Some(index as u32) && self.speakers.get_selection() != selected {
                self.speakers.set_selection(index as u32, true);
            }
        }
    }

    fn selected_speaker(&self) -> Option<usize> {
        let index = self.speakers.get_selection()? as usize;
        (index < self.state.borrow().speakers.len()).then_some(index)
    }

    fn toggle_speaker(&self) {
        let Some(index) = self.selected_speaker() else {
            return;
        };
        let message = {
            let mut state = self.state.borrow_mut();
            state.own_choice = true;
            let (id, name) = (state.speakers[index].id().to_owned(), state.speakers[index].device.name.clone());
            if let Some(at) = state.chosen.iter().position(|c| *c == id) {
                state.chosen.remove(at);
                tf!("{name} niet gekozen", "{name} not chosen")
            } else {
                state.chosen.push(id);
                tf!("{name} gekozen", "{name} chosen")
            }
        };
        self.refresh_row(index);
        self.load_rates();
        self.show_now();
        self.say(&message);
    }

    fn show_volume(&self) {
        let volume = self.selected_speaker().and_then(|i| {
            let speaker = &self.state.borrow().speakers[i];
            speaker.volume.filter(|_| !speaker.fixed)
        });
        self.volume.enable(volume.is_some());
        if let Some(volume) = volume
            && self.volume.value() != i32::from(volume)
        {
            self.volume.set_value(i32::from(volume));
        }
    }

    fn set_volume(&self, volume: u8) {
        let Some(index) = self.selected_speaker() else {
            return;
        };
        {
            let mut state = self.state.borrow_mut();
            let speaker = &mut state.speakers[index];
            speaker.volume = Some(volume);
            let device = speaker.device.clone();
            state.touched.insert(device.uuid().to_owned(), Instant::now());
            let _ = state.jobs.send(Job::Volume(device, volume));
        }
        self.refresh_row(index);
    }

    fn nudge(&self, by: i16) {
        let Some(index) = self.selected_speaker() else {
            self.say(t!("Selecteer eerst een speaker.", "Select a speaker first."));
            return;
        };
        let (name, volume, fixed) = {
            let speaker = &self.state.borrow().speakers[index];
            (speaker.device.name.clone(), speaker.volume, speaker.fixed)
        };
        if fixed {
            self.say(&tf!("{name} heeft een vast volume.", "{name} has a fixed volume."));
            return;
        }
        let Some(volume) = volume else {
            self.say(&tf!("Het volume van {name} is niet te lezen.", "The volume of {name} can't be read."));
            return;
        };
        let volume = (i16::from(volume) + by).clamp(0, 100) as u8;
        self.set_volume(volume);
        self.show_volume();
        self.say(&format!("{name}, volume {volume}"));
    }

    fn nudge_group(&self, by: i32) {
        let Some(index) = self.selected_speaker() else {
            self.say(t!("Selecteer eerst een speaker.", "Select a speaker first."));
            return;
        };
        let mut state = self.state.borrow_mut();
        let coordinator = state.speakers[index].coordinator.clone();
        let Some(lead) = state.speakers.iter().find(|s| s.id() == coordinator).map(|s| s.device.clone()) else {
            return;
        };
        let start = state.group_changed.is_none_or(|t| t.elapsed() > SETTLE);
        state.group_changed = Some(Instant::now());
        // De speakers verdelen het volume zelf, dus wat ze daarna melden klopt.
        state.touched.clear();
        let _ = state.jobs.send(Job::Group(lead, by, start));
    }

    fn settings(&self) {
        let Some(index) = self.selected_speaker() else {
            self.say(t!("Selecteer eerst een speaker.", "Select a speaker first."));
            return;
        };
        let (device, online) = {
            let speaker = &self.state.borrow().speakers[index];
            (speaker.device.clone(), speaker.online)
        };
        if !online {
            self.say(&tf!("{} is niet bereikbaar.", "{} can't be reached.", device.name));
            return;
        }
        if !self.begin() {
            return;
        }
        background(
            move || {
                let found: Vec<(Setting, i32)> =
                    Setting::ALL.into_iter().filter_map(|s| Some((s, device.setting(s).ok()?))).collect();
                (device, found)
            },
            |w, (device, found)| {
                w.done();
                if found.is_empty() {
                    w.say(&tf!(
                        "De instellingen van {} zijn niet te lezen.",
                        "The settings of {} can't be read.",
                        device.name
                    ));
                } else {
                    w.settings_dialog(&device, &found);
                }
            },
        );
    }

    /// Elke wijziging gaat meteen naar de speaker, zodat je het verschil hoort.
    fn settings_dialog(&self, device: &Renderer, found: &[(Setting, i32)]) {
        let dialog = Dialog::builder(&self.frame, &tf!("Instellingen van {}", "Settings of {}", device.name)).build();
        let gap = dialog.from_dip_int(6);
        let all = BoxSizer::builder(Orientation::Vertical).build();
        let jobs = self.state.borrow().jobs.clone();
        let mut sliders: Vec<Slider> = Vec::new();
        let mut loudness: Option<CheckBox> = None;
        let mut checks: Vec<CheckBox> = Vec::new();
        for &(setting, value) in found {
            let label = match setting {
                Setting::Bass => t!("Bas, van -10 tot 10", "Bass, from -10 to 10"),
                Setting::Treble => t!("Hoge tonen, van -10 tot 10", "Treble, from -10 to 10"),
                Setting::Loudness => "Loudness",
                Setting::NightMode => t!("Nachtgeluid", "Night sound"),
                Setting::SpeechEnhancement => t!("Spraakverbetering", "Speech enhancement"),
                Setting::StatusLight => t!("Statuslampje", "Status light"),
                Setting::ButtonLock => t!("Knoppen op de speaker blokkeren", "Lock the buttons on the speaker"),
            };
            let (jobs, device) = (jobs.clone(), device.clone());
            if matches!(setting, Setting::Bass | Setting::Treble) {
                let text = StaticText::builder(&dialog).with_label(label).build();
                let slider = Slider::builder(&dialog)
                    .with_min_value(-10)
                    .with_max_value(10)
                    .with_value(value)
                    .with_size(dialog.from_dip(Size::new(260, -1)))
                    .with_natural_keys(true)
                    .build();
                slider.set_name(label);
                slider.on_slider(move |_| {
                    let _ = jobs.send(Job::Setting(device.clone(), setting, slider.value().clamp(-10, 10)));
                });
                all.add(&text, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, gap);
                all.add(&slider, 0, SizerFlag::Expand | SizerFlag::All, gap);
                sliders.push(slider);
            } else {
                let check = CheckBox::builder(&dialog).with_label(label).build();
                check.set_value(value != 0);
                check.on_toggled(move |_| {
                    let _ = jobs.send(Job::Setting(device.clone(), setting, i32::from(check.is_checked())));
                });
                all.add(&check, 0, SizerFlag::All, gap);
                if setting == Setting::Loudness {
                    loudness = Some(check);
                }
                checks.push(check);
            }
        }
        let reset = Button::builder(&dialog).with_label(t!("&EQ herstellen", "&Reset EQ")).build();
        let target = device.clone();
        let reset_sliders = sliders.clone();
        reset.on_click(move |_| {
            for slider in &reset_sliders {
                slider.set_value(0);
            }
            for setting in [Setting::Bass, Setting::Treble] {
                let _ = jobs.send(Job::Setting(target.clone(), setting, 0));
            }
            if let Some(check) = &loudness {
                check.set_value(true);
                let _ = jobs.send(Job::Setting(target.clone(), Setting::Loudness, 1));
            }
            with_window(|w| w.say(t!("EQ hersteld.", "EQ reset.")));
        });
        let close = Button::builder(&dialog).with_id(ID_CANCEL).with_label(t!("Sluiten", "Close")).build();
        dialog.set_escape_id(ID_CANCEL);
        let buttons = BoxSizer::builder(Orientation::Horizontal).build();
        buttons.add(&reset, 0, SizerFlag::Right, gap);
        buttons.add(&close, 0, SizerFlag::empty(), 0);
        all.add_sizer(&buttons, 0, SizerFlag::AlignRight | SizerFlag::All, gap * 2);
        dialog.set_sizer_and_fit(all, true);
        dialog.centre();
        if let Some(first) = sliders.first() {
            first.set_focus();
        } else if let Some(first) = checks.first() {
            first.set_focus();
        }
        dialog.show_modal();
        dialog.destroy();
    }

    /// De speakers en welke gekozen zijn, of een melding dat er nog geen gekozen is. Een gekozen
    /// speaker die niet bereikbaar is houdt de rest niet tegen.
    fn targets(&self) -> Option<(Vec<Speaker>, Vec<String>)> {
        let (speakers, chosen) = {
            let state = self.state.borrow();
            (state.speakers.clone(), state.chosen.clone())
        };
        let ready: Vec<String> =
            chosen.iter().filter(|c| speakers.iter().any(|s| s.online && s.id() == *c)).cloned().collect();
        if !ready.is_empty() {
            return Some((speakers, ready));
        }
        self.say(if chosen.is_empty() {
            t!(
                "Kies eerst een speaker in de lijst Speakers, met de spatiebalk.",
                "Choose a speaker in the Speakers list first, with the space bar."
            )
        } else {
            t!("De gekozen speakers zijn niet bereikbaar.", "The chosen speakers can't be reached.")
        });
        None
    }

    fn transport(&self, action: i32) {
        let Some((all, chosen)) = self.targets() else {
            return;
        };
        if !self.begin() {
            return;
        }
        let stations = self.state.borrow().stations.clone().filter(|_| action != ID_PLAY);
        let last = self.state.borrow().last_lead.clone();
        background(
            move || -> Result<(String, Option<Stations>), String> {
                let mut leads: Vec<&str> =
                    all.iter().filter(|s| chosen.iter().any(|c| c == s.id())).map(|s| s.coordinator.as_str()).collect();
                leads.sort_unstable();
                leads.dedup();
                let leads: Vec<&Renderer> = all.iter().filter(|s| leads.contains(&s.id())).map(|s| &s.device).collect();
                let pausing =
                    action == ID_PLAY && leads.iter().any(|l| l.state().is_ok_and(|s| s == TransportState::Playing));
                if let Some(mut stations) = stations {
                    let on_radio: Vec<&&Renderer> =
                        leads.iter().filter(|l| l.current_uri().is_ok_and(|uri| uri == stations.uri)).collect();
                    if let Some(first) = on_radio.first() {
                        let Some(index) = stations.beside(action == ID_NEXT) else {
                            let end = if action == ID_NEXT { t!("laatste", "last") } else { t!("eerste", "first") };
                            return Ok((
                                tf!("Dit is de {end} zender in de lijst.", "This is the {end} station in the list."),
                                None,
                            ));
                        };
                        let item = stations.items[index].clone();
                        let result = on_radio.iter().try_for_each(|lead| lead.play_item(&item));
                        // Ook na een zender die niet werkt moet de volgende bereikbaar zijn.
                        stations.index = index;
                        stations.uri = first.current_uri().unwrap_or(stations.uri);
                        let message = match result {
                            Ok(()) => tf!("{} speelt.", "{} is playing.", item.title),
                            Err(why) => {
                                tf!("{} afspelen lukte niet: {}.", "Couldn't play {}: {}.", item.title, explain(&why))
                            }
                        };
                        return Ok((message, Some(stations)));
                    }
                }
                if action == ID_PLAY && !pausing {
                    return speakers::resume(&all, &chosen, last.as_deref())
                        .map(|()| (t!("Speelt.", "Playing.").to_owned(), None));
                }
                for lead in leads {
                    match action {
                        ID_NEXT => lead.next_track(),
                        ID_PREVIOUS => lead.previous_track(),
                        _ => match lead.state() {
                            Ok(TransportState::Playing) => lead.pause(),
                            other => other.map(drop),
                        },
                    }
                    .map_err(|e| match e {
                        Error::Rejected(..) if action != ID_PLAY => t!(
                            "bij wat er nu speelt is er geen vorige of volgende",
                            "there is no previous or next with what is playing now"
                        )
                        .to_owned(),
                        e => explain(&e),
                    })?;
                }
                let message = match action {
                    ID_NEXT => t!("Volgende.", "Next."),
                    ID_PREVIOUS => t!("Vorige.", "Previous."),
                    _ => paused(),
                };
                Ok((message.to_owned(), None))
            },
            |w, result| {
                w.done();
                match result {
                    Ok((message, stations)) => {
                        if stations.is_some() {
                            w.state.borrow_mut().stations = stations;
                        }
                        if message == paused() {
                            w.state.borrow_mut().paused = true;
                        }
                        w.say(&message);
                    }
                    Err(why) => w.say(&tf!("Dat lukte niet: {why}.", "That didn't work: {why}.")),
                }
                w.poll();
            },
        );
    }

    // Bronnen

    fn show_level(&self) {
        let (rows, selected) = {
            let state = self.state.borrow();
            let Some(level) = state.levels.last() else {
                return;
            };
            (level.rows(), level.selected)
        };
        self.sources.clear();
        for row in &rows {
            self.sources.append(row);
        }
        if !rows.is_empty() {
            self.sources.set_selection(selected.min(rows.len() as u32 - 1), true);
        }
    }

    /// Haalt op welke muziekdiensten er zijn, en zet ze bij de bronnen.
    fn load_services(&self) {
        let device = self.state.borrow().speakers.iter().find(|s| s.online).map(|s| s.device.clone());
        let Some(device) = device else {
            return;
        };
        background(
            move || Catalog::load(&device),
            |w, result| match result {
                Ok(catalog) => {
                    w.state.borrow_mut().catalog = Some(Arc::new(catalog));
                    w.refresh_home();
                    w.load_rates();
                }
                Err(why) => w.say(&tf!(
                    "De muziekdiensten konden niet worden opgehaald: {why}.",
                    "The music services couldn't be loaded: {why}."
                )),
            },
        );
    }

    /// Bouwt het begin van de bronnen opnieuw op, met behoud van de plek in de lijst.
    fn refresh_home(&self) {
        let at_home = {
            let mut state = self.state.borrow_mut();
            let at_home = state.levels.len() == 1;
            let old = &state.levels[0];
            let index = if at_home { self.sources.get_selection().unwrap_or(0) } else { old.selected };
            let row = old.things.get(index as usize).map(|t| (thing_key(t), matches!(t, Thing::AllServices)));
            let mut fresh = home(state.catalog.as_deref());
            let same = fresh.things.iter().position(|t| Some((thing_key(t), matches!(t, Thing::AllServices))) == row);
            fresh.selected = same.map_or(index, |i| i as u32);
            state.levels[0] = fresh;
            at_home
        };
        if at_home {
            self.show_level();
        }
        self.show_scopes();
    }

    fn show_scopes(&self) {
        let chosen = self.scope.get_selection().and_then(|i| self.scope.get_string(i));
        let mut scopes = vec![Scope::All, Scope::Library];
        if let Some(catalog) = &self.state.borrow().catalog {
            scopes.extend(catalog.mine().into_iter().filter(|s| !s.needs_login()).map(Scope::Service));
        }
        self.scope.clear();
        for scope in &scopes {
            self.scope.append(match scope {
                Scope::All => t!("Al je bronnen", "All your sources"),
                Scope::Library => t!("Muziekbibliotheek", "Music library"),
                Scope::Service(service) => &service.name,
            });
        }
        let index = (0..scopes.len() as u32).find(|&i| self.scope.get_string(i) == chosen).unwrap_or(0);
        self.scope.set_selection(index);
        self.state.borrow_mut().scopes = scopes;
    }

    /// Onthoudt de plek in de lijst en geeft wat daar staat. `None` in het resultaat is "Meer laden".
    fn selected_thing(&self) -> Option<Option<Thing>> {
        let index = self.sources.get_selection()?;
        let mut state = self.state.borrow_mut();
        let catalog = state.catalog.clone();
        let level = state.levels.last_mut()?;
        level.selected = index;
        let thing = level.things.get(index as usize).cloned();
        Some(match thing {
            // Een favoriet kan een map van een dienst zijn.
            Some(Thing::Sonos(item)) if !item.can_open() => Some(
                catalog
                    .and_then(|c| c.folder_behind(&item))
                    .map_or(Thing::Sonos(item), |(service, entry)| Thing::In(service, entry)),
            ),
            other => other,
        })
    }

    fn any_speaker(&self) -> Option<Renderer> {
        let found = self.state.borrow().speakers.iter().find(|s| s.online).map(|s| s.device.clone());
        if found.is_none() {
            self.say(t!("Er zijn nog geen speakers gevonden.", "No speakers have been found yet."));
        }
        found
    }

    fn catalog(&self) -> Option<Arc<Catalog>> {
        let found = self.state.borrow().catalog.clone();
        if found.is_none() {
            self.say(t!("De muziekdiensten zijn nog niet geladen.", "The music services haven't loaded yet."));
        }
        found
    }

    fn open_selected(&self) {
        match self.selected_thing() {
            Some(Some(Thing::Streams)) => {
                own::count_use("streams");
                self.show_streams(0);
            }
            Some(Some(Thing::Sonos(item))) if item.can_open() => {
                let title = item_row(&item).trim_end_matches(t!(", map", ", folder")).to_owned();
                self.open_place(title, Place::Sonos(item.id));
            }
            Some(Some(Thing::Service(service))) => {
                self.open_place(service.name.clone(), Place::Service(service, String::new()));
            }
            Some(Some(Thing::In(service, entry))) if entry.can_open => {
                self.open_place(entry.title, Place::Service(service, entry.id));
            }
            Some(Some(Thing::AllServices)) => {
                if let Some(catalog) = self.catalog() {
                    let things: Vec<Thing> = catalog.all().iter().cloned().map(Thing::Service).collect();
                    let total = things.len();
                    self.enter(Level::new(
                        t!("Alle muziekdiensten", "All music services").into(),
                        Place::Fixed,
                        things,
                        total,
                    ));
                }
            }
            Some(Some(Thing::Queued(item))) => self.play_queued(item),
            Some(Some(_)) => self.play_selected(),
            Some(None) => self.load_more(),
            None => {}
        }
    }

    /// Haalt een deel van een map op, op een eigen thread, en geeft het aan `then`.
    fn fetch(
        &self,
        place: Place,
        from: usize,
        then: impl FnOnce(&Rc<Self>, Result<(Vec<Thing>, usize), Fault>) + Send + 'static,
    ) {
        match place {
            Place::Sonos(id) => {
                let Some(device) = self.any_speaker() else {
                    return;
                };
                if self.begin() {
                    background(
                        move || {
                            let (items, total) = device.browse(&id, from).map_err(|e| Fault::Other(explain(&e)))?;
                            Ok((items.into_iter().map(Thing::Sonos).collect(), total))
                        },
                        then,
                    );
                }
            }
            Place::Service(service, id) => {
                let Some(catalog) = self.catalog() else {
                    return;
                };
                if self.begin() {
                    background(
                        move || {
                            let (entries, total) = catalog.browse(&service, &id, from)?;
                            let things = entries.into_iter().map(|e| Thing::In(Arc::clone(&service), e)).collect();
                            Ok((things, total))
                        },
                        then,
                    );
                }
            }
            Place::Queue(lead) => {
                if self.begin() {
                    background(
                        move || {
                            let (items, total) = lead.browse(QUEUE, from).map_err(|e| Fault::Other(explain(&e)))?;
                            Ok((items.into_iter().map(Thing::Queued).collect(), total))
                        },
                        then,
                    );
                }
            }
            Place::Fixed | Place::Results | Place::Streams => {}
        }
    }

    fn open_place(&self, title: String, place: Place) {
        let kept = place.clone();
        // Een dienst telt overal mee voor de volgorde, een map van Sonos alleen aan het begin.
        let used = match &place {
            Place::Service(service, id) if id.is_empty() => Some(service.key()),
            Place::Sonos(id) if self.state.borrow().levels.len() == 1 => Some(id.clone()),
            _ => None,
        };
        self.fetch(place, 0, move |w, result| {
            w.done();
            match (result, kept) {
                (Ok((things, _)), _) if things.is_empty() => w.say(&tf!("{title} is leeg.", "{title} is empty.")),
                (Ok((things, total)), place) => {
                    if let Some(key) = used {
                        own::count_use(&key);
                    }
                    w.enter(Level::new(title, place, things, total));
                }
                (Err(Fault::Login), Place::Service(service, _)) => w.ask_login(service),
                (Err(fault), _) => {
                    w.say(&tf!("{title} kon niet worden geopend: {}.", "{title} couldn't be opened: {}.", fault.text()))
                }
            }
        });
    }

    fn enter(&self, level: Level) {
        let message = format!("{}, {}", level.title, count(level.total, "item", "items"));
        self.state.borrow_mut().levels.push(level);
        self.show_level();
        self.say(&message);
    }

    fn load_more(&self) {
        let Some((place, from)) = self.state.borrow().levels.last().map(|l| (l.place.clone(), l.things.len())) else {
            return;
        };
        let depth = self.state.borrow().levels.len();
        self.fetch(place, from, move |w, result| {
            w.done();
            match result {
                Ok((things, _)) => {
                    let added = things.len();
                    {
                        let mut state = w.state.borrow_mut();
                        // Er kan intussen teruggegaan zijn.
                        if state.levels.len() != depth {
                            return;
                        }
                        let level = &mut state.levels[depth - 1];
                        if level.things.len() != from {
                            return;
                        }
                        level.things.extend(things);
                        if added == 0 {
                            level.total = level.things.len();
                        }
                    }
                    w.show_level();
                    w.say(&tf!("{} geladen.", "{} loaded.", count(added, "item", "items")));
                }
                Err(fault) => w.say(&tf!("Laden lukte niet: {}.", "Loading failed: {}.", fault.text())),
            }
        });
    }

    fn go_back(&self) {
        let title = {
            let mut state = self.state.borrow_mut();
            if state.levels.len() > 1 {
                state.levels.pop();
                state.levels.last().map(|l| l.title.clone())
            } else {
                None
            }
        };
        match title {
            Some(title) => {
                self.show_level();
                if self.state.borrow().levels.len() == 1 {
                    self.refresh_home();
                }
                self.say(&title);
            }
            None => self.say(t!("Je bent al bij het begin.", "You are already at the start.")),
        }
    }

    // Eigen radiostreams

    fn show_streams(&self, selected: usize) {
        let things: Vec<Thing> = own::streams().iter().map(|s| Thing::Sonos(s.item())).collect();
        let total = things.len();
        let mut level = Level::new(t!("Mijn radiostreams", "My radio streams").into(), Place::Streams, things, total);
        level.selected = selected as u32;
        self.enter(level);
    }

    fn open_file(&self) {
        let dialog = FileDialog::builder(&self.frame)
            .with_message(t!("Radiobestand openen", "Open radio file"))
            .with_wildcard(t!(
                "Radiobestanden (*.pls;*.m3u;*.m3u8)|*.pls;*.m3u;*.m3u8|Alle bestanden|*.*",
                "Radio files (*.pls;*.m3u;*.m3u8)|*.pls;*.m3u;*.m3u8|All files|*.*"
            ))
            .with_style(FileDialogStyle::Open | FileDialogStyle::FileMustExist)
            .build();
        if dialog.show_modal() == ID_OK
            && let Some(path) = dialog.get_path()
        {
            self.add_streams(own::read_file(path.as_ref()));
        }
    }

    fn open_address(&self) {
        let question = t!(
            "Adres van de radiostream, of van een PLS- of M3U-lijst:",
            "Address of the radio stream, or of a PLS or M3U list:"
        );
        let dialog =
            TextEntryDialog::builder(&self.frame, question, t!("Radiostream openen", "Open radio stream")).build();
        if dialog.show_modal() != ID_OK {
            return;
        }
        let address = dialog.get_value().unwrap_or_default();
        if self.begin() {
            self.say(t!("Het adres wordt bekeken.", "Checking the address."));
            background(
                move || own::read_address(&address),
                |w, result| {
                    w.done();
                    w.add_streams(result.map(|found| w.name_stream(found)));
                },
            );
        }
    }

    /// Vraagt een naam als de stream die zelf niet geeft.
    fn name_stream(&self, mut found: Vec<Stream>) -> Vec<Stream> {
        if let [one] = found.as_mut_slice()
            && one.is_unnamed()
        {
            let dialog = TextEntryDialog::builder(
                &self.frame,
                t!("Naam voor deze radiostream:", "Name for this radio stream:"),
                t!("Radiostream benoemen", "Name radio stream"),
            )
            .with_default_value(&one.title)
            .build();
            if dialog.show_modal() == ID_OK
                && let Some(name) = dialog.get_value().map(|n| n.trim().to_owned()).filter(|n| !n.is_empty())
            {
                one.title = name;
            }
        }
        found
    }

    fn add_streams(&self, found: Result<Vec<Stream>, String>) {
        let found = match found {
            Ok(found) => found,
            Err(why) => {
                self.sources.set_focus();
                self.say(&tf!("Openen lukte niet: {why}.", "Opening failed: {why}."));
                return;
            }
        };
        let message = match found.as_slice() {
            [one] => tf!(
                "{} staat in Mijn radiostreams. Enter speelt af.",
                "{} is in My radio streams. Enter plays it.",
                one.title
            ),
            all => tf!(
                "{} streams staan in Mijn radiostreams. Enter speelt af.",
                "{} streams are in My radio streams. Enter plays one.",
                all.len()
            ),
        };
        let place = own::add_streams(found);
        self.state.borrow_mut().levels.truncate(1);
        self.refresh_home();
        self.show_streams(place);
        self.sources.set_focus();
        self.say(&message);
    }

    fn remove_selected(&self) {
        let in_favourites = matches!(
            self.state.borrow().levels.last().map(|l| &l.place),
            Some(Place::Sonos(id)) if id == FAVOURITES
        );
        if in_favourites {
            self.remove_favourite();
            return;
        }
        if self.state.borrow().levels.len() == 1 {
            match self.selected_thing() {
                Some(Some(Thing::Service(service))) => self.hide_service(&service),
                _ => self.say(t!(
                    "Alleen een muziekdienst kun je uit de bronnen halen.",
                    "Only a music service can be removed from the sources."
                )),
            }
            return;
        }
        let in_streams = matches!(self.state.borrow().levels.last().map(|l| &l.place), Some(Place::Streams));
        let (true, Some(Some(Thing::Sonos(item)))) = (in_streams, self.selected_thing()) else {
            self.remove_queued();
            return;
        };
        own::remove_stream(&item.uri);
        if let Some(level) = self.state.borrow_mut().levels.last_mut() {
            level.things.retain(|t| !matches!(t, Thing::Sonos(i) if i.uri == item.uri));
            level.total = level.things.len();
        }
        self.show_level();
        self.say(&tf!("{} verwijderd.", "{} removed.", item.title));
    }

    // Vastzetten

    fn toggle_pin(&self) {
        let at_home = self.state.borrow().levels.len() == 1;
        let thing = self.selected_thing().flatten();
        let (key, name) = match &thing {
            Some(thing @ (Thing::Service(service) | Thing::In(service, _))) => (thing_key(thing), service.name.clone()),
            Some(thing @ Thing::Sonos(item)) if at_home => (thing_key(thing), item.title.clone()),
            Some(thing @ Thing::Streams) => (thing_key(thing), t!("Mijn radiostreams", "My radio streams").to_owned()),
            _ => (None, String::new()),
        };
        let Some(key) = key else {
            self.say(t!(
                "Vastzetten kan met een muziekdienst of een bron uit het begin van de lijst.",
                "You can pin a music service, or a source from the first list."
            ));
            return;
        };
        if own::pin(&key) != Some(true) {
            own::set_pin(&key, Some(true));
            self.show_pins();
            self.say(&tf!("{name} vastgezet bovenaan de bronnen.", "{name} pinned at the top of the sources."));
        } else if let Some(Thing::Service(service) | Thing::In(service, _)) = &thing {
            self.hide_service(service);
        } else {
            // De vaste bronnen van Sonos blijven altijd in de lijst.
            own::set_pin(&key, None);
            self.show_pins();
            self.say(&tf!("{name} losgemaakt.", "{name} unpinned."));
        }
    }

    fn hide_service(&self, service: &Service) {
        own::set_pin(&service.key(), Some(false));
        self.show_pins();
        self.say(&tf!(
            "{} uit de bronnen gehaald. Je vindt hem terug in Alle muziekdiensten.",
            "{} removed from the sources. You can find it again in All music services.",
            service.name
        ));
    }

    fn show_pins(&self) {
        self.refresh_home();
        // In Alle muziekdiensten staat er ook bij wat vast staat.
        if self.state.borrow().levels.len() > 1 {
            self.show_level();
        }
    }

    // Sonos-favorieten

    fn keep_selected(&self) {
        let refused = t!(
            "Dit kan geen favoriet worden. Kies een zender, nummer, album of afspeellijst.",
            "This can't become a favorite. Choose a station, track, album or playlist."
        );
        let Some(catalog) = self.catalog() else {
            return;
        };
        let found = match self.selected_thing() {
            Some(Some(Thing::Sonos(item))) if item.id.starts_with("FV:2/") => {
                self.say(&tf!("{} staat al bij je favorieten.", "{} is already in your favorites.", item.title));
                return;
            }
            Some(Some(Thing::In(service, entry))) if entry.can_play => {
                Some((catalog.playable(&service, &entry), service.name.clone()))
            }
            // Een nummer in de wachtrij heeft alleen daar een plek, dus dat krijgt zijn eigen beschrijving.
            Some(Some(Thing::Queued(item))) => catalog.keepable(&item.uri, &item.title),
            Some(Some(Thing::Sonos(item))) if item.can_play() => {
                let from = if item.id.starts_with("R:") {
                    t!("Radiostream", "Radio stream")
                } else if item.id.starts_with(PLAYLISTS) {
                    t!("Sonos-afspeellijst", "Sonos playlist")
                } else {
                    t!("Muziekbibliotheek", "Music library")
                };
                Some((item, from.to_owned()))
            }
            _ => None,
        };
        match found {
            Some((item, from)) => self.keep(move || Ok((item, from))),
            None => self.say(refused),
        }
    }

    fn keep_playing(&self) {
        let Some(catalog) = self.catalog() else {
            return;
        };
        let playing = self.playing_now();
        let now = match playing.as_slice() {
            [] => {
                self.say(t!("Er speelt niets op de gekozen speakers.", "Nothing is playing on the chosen speakers."));
                return;
            }
            [(_, now)] => now.clone(),
            _ => {
                self.say(t!(
                    "Er speelt meer dan een ding. Kies bij Speakers alleen de speaker waar het om gaat.",
                    "More than one thing is playing. In Speakers, choose only the speaker you mean."
                ));
                return;
            }
        };
        self.keep(move || {
            // Bij radio de zender, en anders het nummer dat nu klinkt.
            let (uri, title) = if now.radio {
                (&now.source.asked, if now.station.is_empty() { &now.title } else { &now.station })
            } else {
                (&now.source.track, &now.title)
            };
            let title = if title.is_empty() { t!("Zonder titel", "Untitled") } else { title };
            catalog.keepable(uri, title).ok_or_else(|| {
                t!("wat er nu speelt kan geen favoriet worden", "what is playing now can't become a favorite")
                    .to_owned()
            })
        });
    }

    /// Zet iets bij de favorieten, waar elke Sonos-app het ziet.
    fn keep(&self, what: impl FnOnce() -> Result<(Item, String), String> + Send + 'static) {
        let Some(device) = self.any_speaker() else {
            return;
        };
        if !self.begin() {
            return;
        }
        background(
            move || {
                let (item, from) = what()?;
                let added = device.add_favourite(&item, &from).map_err(|e| explain(&e))?;
                Ok((item.title, added, device.browse(FAVOURITES, 0).ok()))
            },
            |w, result: Result<_, String>| {
                w.done();
                match result {
                    Ok((title, added, list)) => {
                        w.refresh_favourites(list);
                        w.say(&if added {
                            tf!("{title} toegevoegd aan je Sonos-favorieten.", "{title} added to your Sonos favorites.")
                        } else {
                            tf!("{title} staat al bij je favorieten.", "{title} is already in your favorites.")
                        });
                    }
                    Err(why) => {
                        w.say(&tf!("Toevoegen aan favorieten lukte niet: {why}.", "Adding to favorites failed: {why}."))
                    }
                }
            },
        );
    }

    fn remove_favourite(&self) {
        // Rechtstreeks uit de lijst: een favoriete map van een dienst wordt anders als die map gezien.
        let item = self.sources.get_selection().and_then(|index| {
            match self.state.borrow().levels.last()?.things.get(index as usize)? {
                Thing::Sonos(item) => Some(item.clone()),
                _ => None,
            }
        });
        let (Some(item), Some(device)) = (item, self.any_speaker()) else {
            return;
        };
        let question = tf!(
            "Wil je {} uit je Sonos-favorieten verwijderen? Dat geldt ook voor de Sonos-app.",
            "Do you want to remove {} from your Sonos favorites? This also applies to the Sonos app.",
            item.title
        );
        let answer = MessageDialog::builder(&self.frame, &question, t!("Favoriet verwijderen", "Remove favorite"))
            .with_style(MessageDialogStyle::YesNo | MessageDialogStyle::IconQuestion)
            .build()
            .show_modal();
        if answer != ID_YES || !self.begin() {
            return;
        }
        background(
            move || {
                device.remove_favourite(&item).map_err(|e| explain(&e))?;
                Ok((item.title, device.browse(FAVOURITES, 0).ok()))
            },
            |w, result: Result<_, String>| {
                w.done();
                match result {
                    Ok((title, list)) => {
                        w.refresh_favourites(list);
                        w.say(&tf!("{title} verwijderd uit je favorieten.", "{title} removed from your favorites."));
                    }
                    Err(why) => w.say(&tf!("Verwijderen lukte niet: {why}.", "Removing failed: {why}.")),
                }
            },
        );
    }

    /// Werkt de map met favorieten bij als die open is, met behoud van de plek in de lijst.
    fn refresh_favourites(&self, list: Option<(Vec<Item>, usize)>) {
        let Some((items, total)) = list else {
            return;
        };
        let on_top = {
            let mut state = self.state.borrow_mut();
            let last = state.levels.len() - 1;
            let place = state.levels.iter().position(|l| matches!(&l.place, Place::Sonos(id) if id == FAVOURITES));
            let Some(place) = place else {
                return;
            };
            let level = &mut state.levels[place];
            level.things = items.into_iter().map(Thing::Sonos).collect();
            level.total = total;
            if place == last {
                level.selected = self.sources.get_selection().unwrap_or(0);
            }
            place == last
        };
        if on_top {
            self.show_level();
        }
    }

    // Inloggen

    fn ask_login(&self, service: Arc<Service>) {
        let question = tf!(
            "Voor {0} moet je een keer inloggen. SonoRust opent daarvoor de inlogpagina van {0} in je browser. \
             Je wachtwoord komt niet bij SonoRust terecht. Wil je nu inloggen?",
            "You need to sign in to {0} once. SonoRust opens the {0} sign-in page in your browser for that. SonoRust never sees your password. Do you want to sign in now?",
            service.name
        );
        let answer =
            MessageDialog::builder(&self.frame, &question, &tf!("Inloggen bij {}", "Sign in to {}", service.name))
                .with_style(MessageDialogStyle::YesNo | MessageDialogStyle::IconQuestion)
                .build()
                .show_modal();
        let Some(catalog) = self.catalog().filter(|_| answer == ID_YES) else {
            return;
        };
        if !self.begin() {
            return;
        }
        let (from, name) = (Arc::clone(&catalog), Arc::clone(&service));
        background(
            move || from.begin_login(&name),
            move |w, result| {
                w.done();
                match result {
                    Ok(login) => w.wait_for_login(catalog, service, login),
                    Err(fault) => w.say(&tf!(
                        "Inloggen bij {} lukte niet: {}.",
                        "Signing in to {} failed: {}.",
                        service.name,
                        fault.text()
                    )),
                }
            },
        );
    }

    fn wait_for_login(&self, catalog: Arc<Catalog>, service: Arc<Service>, login: Login) {
        if let Some(code) = &login.code {
            let text = tf!(
                "Vul op de pagina van {} deze code in: {code}. Kies OK om de pagina te openen.",
                "Enter this code on the {} page: {code}. Choose OK to open the page.",
                service.name
            );
            MessageDialog::builder(&self.frame, &text, t!("Code om in te loggen", "Sign-in code"))
                .with_style(MessageDialogStyle::OK)
                .build()
                .show_modal();
        }
        if !wxdragon::utils::launch_default_browser(&login.page, BrowserLaunchFlags::Default) {
            self.say(t!("Je browser kon niet worden geopend.", "Your browser couldn't be opened."));
            return;
        }
        self.say(t!(
            "De inlogpagina is geopend in je browser. Kom hier terug als je klaar bent.",
            "The sign-in page is open in your browser. Come back here when you are done."
        ));
        let attempt = LOGIN.fetch_add(1, Ordering::AcqRel) + 1;
        let current = move || LOGIN.load(Ordering::Acquire) == attempt;
        let name = Arc::clone(&service);
        background(
            move || catalog.finish_login(&name, &login, current),
            move |w, result| match result {
                Ok(()) => {
                    w.refresh_home();
                    w.show_level();
                    w.say(&tf!(
                        "Je bent ingelogd bij {}. Open de dienst bij Bronnen.",
                        "You are signed in to {}. Open the service in Sources.",
                        service.name
                    ));
                }
                Err(_) if !current() => {}
                Err(fault) => w.say(&tf!(
                    "Inloggen bij {} lukte niet: {}.",
                    "Signing in to {} failed: {}.",
                    service.name,
                    fault.text()
                )),
            },
        );
    }

    fn log_out(&self) {
        match self.selected_thing() {
            Some(Some(Thing::Service(service) | Thing::In(service, _))) if service.is_linked() => {
                service.log_out();
                self.refresh_home();
                self.say(&tf!("Uitgelogd bij {}.", "Signed out of {}.", service.name));
            }
            _ => self.say(t!(
                "Selecteer eerst een dienst waarbij je bent ingelogd.",
                "Select a service you are signed in to first."
            )),
        }
    }

    /// Haalt de zoekresultaten weg zodra het zoekveld leeg is. De focus blijft in het zoekveld.
    fn query_changed(&self) {
        if !self.query.get_value().trim().is_empty() {
            return;
        }
        {
            let mut state = self.state.borrow_mut();
            if !state.levels.iter().any(|l| matches!(l.place, Place::Results)) {
                return;
            }
            // De wachtrij kan boven de resultaten geopend zijn, en hoort er niet bij.
            if state.levels.last().is_some_and(|l| matches!(l.place, Place::Queue(_))) {
                let last = state.levels.len() - 1;
                state.levels.drain(1..last);
                return;
            }
            state.levels.truncate(1);
        }
        self.show_level();
        self.refresh_home();
        self.say(t!("Bronnen", "Sources"));
    }

    fn search(&self) {
        let text = self.query.get_value().trim().to_owned();
        if text.is_empty() {
            self.say(t!("Typ eerst een zoekterm.", "Type something to search for first."));
            return;
        }
        let Some(device) = self.any_speaker() else {
            return;
        };
        let (scope, catalog) = {
            let state = self.state.borrow();
            let index = self.scope.get_selection().unwrap_or(0) as usize;
            (state.scopes.get(index).cloned().unwrap_or(Scope::All), state.catalog.clone())
        };
        if !self.begin() {
            return;
        }
        self.say(t!("Zoeken.", "Searching."));
        background(
            move || {
                let services: Vec<Arc<Service>> = match (&scope, &catalog) {
                    (Scope::All, Some(c)) => c.mine().into_iter().filter(|s| !s.needs_login()).collect(),
                    (Scope::Service(service), _) => vec![Arc::clone(service)],
                    _ => Vec::new(),
                };
                let mut things: Vec<Thing> = Vec::new();
                let mut problems: Vec<String> = Vec::new();
                thread::scope(|threads| {
                    let library =
                        (!matches!(scope, Scope::Service(_))).then(|| threads.spawn(|| device.search_library(&text)));
                    let tasks: Vec<_> = services
                        .iter()
                        .filter_map(|s| Some((s, catalog.as_ref()?)))
                        .map(|(s, c)| (s, threads.spawn(|| c.search(s, &text))))
                        .collect();
                    match library.and_then(|l| l.join().ok()) {
                        Some(Ok(items)) => things.extend(items.into_iter().map(Thing::Sonos)),
                        Some(Err(error)) => {
                            problems.push(tf!("Muziekbibliotheek: {}", "Music library: {}", explain(&error)))
                        }
                        None => {}
                    }
                    for (service, task) in tasks {
                        match task.join() {
                            Ok(Ok(found)) => {
                                things.extend(found.into_iter().map(|e| Thing::In(Arc::clone(service), e)));
                            }
                            Ok(Err(fault)) => problems.push(format!("{}: {}", service.name, fault.text())),
                            Err(_) => {}
                        }
                    }
                });
                rank::sort(&mut things, &text, |thing| match thing {
                    Thing::Sonos(item) => (&item.title, &item.artist, false),
                    Thing::In(_, entry) => (&entry.title, &entry.artist, entry.is_podcast()),
                    _ => ("", "", false),
                });
                (text, things, problems)
            },
            |w, (text, things, problems)| {
                w.done();
                // Wie het zoekveld intussen leegmaakte, wil de resultaten niet meer.
                if w.query.get_value().trim().is_empty() {
                    return;
                }
                let trouble = if problems.is_empty() { String::new() } else { format!(" {}.", problems.join(". ")) };
                if things.is_empty() {
                    w.say(&tf!("Niets gevonden voor {text}.{trouble}", "Nothing found for {text}.{trouble}"));
                    return;
                }
                w.state.borrow_mut().levels.truncate(1);
                let total = things.len();
                w.enter(Level::new(
                    tf!("Zoekresultaten voor {text}", "Search results for {text}"),
                    Place::Results,
                    things,
                    total,
                ));
                w.sources.set_focus();
                if !trouble.is_empty() {
                    w.say(&tf!(
                        "{} gevonden.{trouble}",
                        "{} found.{trouble}",
                        count(total, t!("resultaat", "result"), t!("resultaten", "results"))
                    ));
                }
            },
        );
    }

    /// Wat er geselecteerd is, klaar om af te spelen, met de dienst waar het vandaan komt.
    fn selected_item(&self) -> Option<(Item, Option<Arc<Service>>)> {
        let (item, service) = match self.selected_thing() {
            Some(Some(Thing::Sonos(item) | Thing::Queued(item))) => (item, None),
            Some(Some(Thing::In(service, entry))) if entry.can_play => {
                let catalog = self.catalog()?;
                (catalog.playable(&service, &entry), Some(service))
            }
            Some(Some(_)) => {
                self.say(t!(
                    "Dit kan niet in een keer worden afgespeeld. Open het met Enter.",
                    "This can't be played all at once. Open it with Enter."
                ));
                return None;
            }
            _ => return None,
        };
        if !item.can_play() {
            self.say(if item.can_open() {
                t!(
                    "Deze map kan niet in een keer worden afgespeeld. Open hem met Enter.",
                    "This folder can't be played all at once. Open it with Enter."
                )
            } else {
                t!("Dit is alleen te openen in de Sonos-app.", "This can only be opened in the Sonos app.")
            });
            return None;
        }
        Some((item, service))
    }

    // Wachtrij

    /// De speaker die de groep van de eerste gekozen speaker leidt. Die heeft de wachtrij.
    fn lead(&self) -> Option<Renderer> {
        let (all, chosen) = self.targets()?;
        let coordinator = all.iter().find(|s| chosen.iter().any(|c| c == s.id()))?.coordinator.clone();
        all.iter().find(|s| s.id() == coordinator).map(|s| s.device.clone())
    }

    fn open_queue(&self) {
        let Some(lead) = self.lead() else {
            return;
        };
        if !self.begin() {
            return;
        }
        background(
            move || -> Result<_, String> {
                let current = lead.queue_position().map_err(|e| explain(&e))?;
                let (mut items, total) = lead.browse(QUEUE, 0).map_err(|e| explain(&e))?;
                // Het huidige nummer moet in de lijst staan om het te kunnen selecteren.
                while current.is_some_and(|c| c > items.len()) && items.len() < total {
                    let more = lead.browse(QUEUE, items.len()).map_err(|e| explain(&e))?.0;
                    if more.is_empty() {
                        break;
                    }
                    items.extend(more);
                }
                Ok((lead, current, items, total))
            },
            |w, result| {
                w.done();
                let (lead, current, items, total) = match result {
                    Ok(found) => found,
                    Err(why) => {
                        w.say(&tf!(
                            "De wachtrij kon niet worden opgehaald: {why}.",
                            "The queue couldn't be loaded: {why}."
                        ));
                        return;
                    }
                };
                if items.is_empty() {
                    w.say(t!("De wachtrij is leeg.", "The queue is empty."));
                    return;
                }
                {
                    let mut state = w.state.borrow_mut();
                    if state.levels.last().is_some_and(|l| matches!(l.place, Place::Queue(_))) {
                        state.levels.pop();
                    } else if let (Some(level), Some(index)) = (state.levels.last_mut(), w.sources.get_selection()) {
                        level.selected = index;
                    }
                }
                let things: Vec<Thing> = items.into_iter().map(Thing::Queued).collect();
                let mut title = t!("Wachtrij", "Queue").to_owned();
                if let Some(current) = current {
                    title += &tf!(", nummer {current} is aan de beurt", ", track {current} is up now");
                }
                let mut level = Level::new(t!("Wachtrij", "Queue").into(), Place::Queue(Box::new(lead)), things, total);
                level.selected = current.map_or(0, |c| c as u32 - 1);
                w.state.borrow_mut().levels.push(level);
                w.show_level();
                w.sources.set_focus();
                w.say(&format!("{title}, {}", count(total, t!("nummer", "track"), t!("nummers", "tracks"))));
            },
        );
    }

    /// De speaker met de geopende wachtrij, en de plek van het geselecteerde nummer, vanaf 1.
    fn queue_place(&self) -> Option<(Renderer, usize)> {
        let index = self.sources.get_selection()? as usize;
        match &self.state.borrow().levels.last()?.place {
            Place::Queue(lead) => Some((lead.as_ref().clone(), index + 1)),
            _ => None,
        }
    }

    fn play_queued(&self, item: Item) {
        let Some((lead, number)) = self.queue_place() else {
            return;
        };
        if !self.begin() {
            return;
        }
        background(
            move || lead.play_from_queue(number, &item.uri).map(|()| item.title).map_err(|e| explain(&e)),
            |w, result| {
                w.done();
                match result {
                    Ok(title) => w.say(&tf!("{title} speelt.", "{title} is playing.")),
                    Err(why) => w.say(&tf!("Afspelen lukte niet: {why}.", "Playing failed: {why}.")),
                }
                w.poll();
            },
        );
    }

    fn remove_queued(&self) {
        let (Some(Some(Thing::Queued(item))), Some((lead, number))) = (self.selected_thing(), self.queue_place())
        else {
            self.say(
                t!("Hier valt niets te verwijderen. Dat kan in de wachtrij, in Mijn radiostreams en in Sonos-favorieten.", "There is nothing to remove here. You can remove things in the queue, in My radio streams and in Sonos favorites."),
            );
            return;
        };
        if !self.begin() {
            return;
        }
        let depth = self.state.borrow().levels.len();
        background(
            move || lead.remove_from_queue(number, &item.uri).map(|()| item).map_err(|e| explain(&e)),
            move |w, result| {
                w.done();
                let item = match result {
                    Ok(item) => item,
                    Err(why) => {
                        w.say(&tf!("Verwijderen lukte niet: {why}.", "Removing failed: {why}."));
                        return;
                    }
                };
                let shown = {
                    let mut state = w.state.borrow_mut();
                    let on_top = state.levels.len() == depth;
                    match state.levels.get_mut(depth - 1) {
                        Some(level) if matches!(level.place, Place::Queue(_)) && level.things.len() >= number => {
                            level.things.remove(number - 1);
                            level.total = level.total.saturating_sub(1);
                            on_top
                        }
                        _ => false,
                    }
                };
                if shown {
                    w.show_level();
                }
                w.say(&tf!("{} verwijderd.", "{} removed.", item.title));
            },
        );
    }

    fn enqueue_selected(&self) {
        let Some((item, _)) = self.selected_item() else {
            return;
        };
        if item.is_stream() {
            self.say(t!("Een radiozender kan niet in de wachtrij.", "A radio station can't go in the queue."));
            return;
        }
        let Some(lead) = self.lead() else {
            return;
        };
        if !self.begin() {
            return;
        }
        background(
            move || lead.enqueue(&item).map(|()| item.title).map_err(|e| explain(&e)),
            |w, result| {
                w.done();
                match result {
                    Ok(title) => w.say(&tf!("{title} toegevoegd aan de wachtrij.", "{title} added to the queue.")),
                    Err(why) => w.say(&tf!("Toevoegen lukte niet: {why}.", "Adding failed: {why}.")),
                }
            },
        );
    }

    fn toggle_shuffle(&self) {
        let Some(lead) = self.lead() else {
            return;
        };
        if !self.begin() {
            return;
        }
        background(
            move || {
                let on = !lead.shuffle()?;
                lead.set_shuffle(on).map(|()| on)
            },
            |w, result| {
                w.done();
                match result {
                    Ok(true) => w.say(t!("Shuffle aan.", "Shuffle on.")),
                    Ok(false) => w.say(t!("Shuffle uit.", "Shuffle off.")),
                    Err(why) => {
                        w.say(&tf!("Shuffle is niet gewijzigd: {}.", "Shuffle not changed: {}.", explain(&why)))
                    }
                }
            },
        );
    }

    /// De zenders in de geopende lijst, met `item` als de huidige.
    fn stations_around(&self, item: &Item) -> Option<Stations> {
        if !item.is_stream() {
            return None;
        }
        let state = self.state.borrow();
        let things = &state.levels.last()?.things;
        let items: Vec<Item> = things
            .iter()
            .filter_map(|thing| match thing {
                Thing::Sonos(item) => Some(item.clone()),
                Thing::In(service, entry) if entry.can_play => Some(state.catalog.as_ref()?.playable(service, entry)),
                _ => None,
            })
            .filter(|i| i.can_play() && i.is_stream())
            .collect();
        let index = items.iter().position(|i| i.uri == item.uri)?;
        Some(Stations { items, index, uri: item.uri.clone() })
    }

    fn play_selected(&self) {
        if let Some(Some(Thing::Queued(item))) = self.selected_thing() {
            self.play_queued(item);
            return;
        }
        if let Some((item, service)) = self.selected_item() {
            self.play_item(item, service, true);
        }
    }

    /// Speelt iets af. Weigert de speaker het, dan komt met `offer` de vraag om de dienst toe te voegen.
    fn play_item(&self, item: Item, service: Option<Arc<Service>>, offer: bool) {
        let Some((all, chosen)) = self.targets() else {
            return;
        };
        if !self.begin() {
            return;
        }
        let title = item.title.clone();
        let mut stations = self.stations_around(&item);
        let again = item.clone();
        background(
            move || {
                let lead = speakers::gather(&all, &chosen).map_err(|why| (why, None))?;
                if let Err(error) = lead.play_item(&item) {
                    // Bij 701 en 712 ligt het aan wat de speaker nu doet, en niet aan de dienst.
                    let refused = matches!(error, Error::Rejected(code, _) if code != 701 && code != 712);
                    return Err((explain(&error), refused.then(|| Box::new(lead))));
                }
                if let Some(stations) = &mut stations
                    && let Ok(uri) = lead.current_uri()
                {
                    stations.uri = uri;
                }
                Ok(stations)
            },
            move |w, result: Result<Option<Stations>, (String, Option<Box<Renderer>>)>| {
                w.done();
                let result = result.map(|stations| w.state.borrow_mut().stations = stations);
                match (result, service) {
                    (Ok(()), _) => w.say(&tf!("{title} speelt.", "{title} is playing.")),
                    (Err((_, Some(lead))), Some(service)) if offer => w.offer_service(*lead, service, again),
                    (Err((why, _)), Some(service)) => w.say(&tf!(
                        "Afspelen lukte niet: {why}. Controleer of {} ook in de Sonos-app is toegevoegd.",
                        "Playing failed: {why}. Check that {} has also been added in the Sonos app.",
                        service.name
                    )),
                    (Err((why, _)), None) => w.say(&tf!("Afspelen lukte niet: {why}.", "Playing failed: {why}.")),
                }
                w.poll();
            },
        );
    }

    /// Vraagt of een dienst aan Sonos moet worden toegevoegd, en speelt daarna `item` alsnog af.
    fn offer_service(&self, device: Renderer, service: Arc<Service>, item: Item) {
        let name = &service.name;
        let question = tf!(
            "De speaker kan dit niet afspelen. Waarschijnlijk is {name} nog niet aan je Sonos-systeem toegevoegd. \
             Wil je {name} nu toevoegen? De dienst staat dan ook in de Sonos-app, voor iedereen in huis.",
            "The speaker can't play this. {name} has probably not been added to your Sonos system yet. Do you want to add {name} now? The service will then also be in the Sonos app, for everyone at home."
        );
        if !self.ask(&tf!("{name} toevoegen", "Add {name}"), &question) {
            return;
        }
        let Some(catalog) = self.catalog() else {
            return;
        };
        if !self.begin() {
            return;
        }
        self.say(&tf!("{name} toevoegen.", "Adding {name}."));
        let added = Arc::clone(&service);
        background(
            move || catalog.add_to_sonos(&device, &added),
            move |w, result| {
                w.done();
                match result {
                    Ok(()) => {
                        w.say(&tf!("{} is toegevoegd.", "{} has been added.", service.name));
                        w.play_item(item, Some(service), false);
                    }
                    Err(why) => w.say(&tf!(
                        "{} toevoegen lukte niet: {why}. Voeg de dienst toe in de Sonos-app.",
                        "Adding {} failed: {why}. Add the service in the Sonos app.",
                        service.name
                    )),
                }
            },
        );
    }

    // Geluid van deze pc

    /// Werkt bij welke apps geluid maken.
    fn list_apps(&self) {
        let streaming = self.state.borrow().live.is_some();
        background(
            move || {
                if !streaming {
                    audio::heal();
                }
                audio::apps()
            },
            |w, apps| {
                if let Ok(apps) = apps {
                    w.show_apps(apps);
                }
            },
        );
    }

    fn show_apps(&self, found: Vec<audio::AudioApp>) {
        let now = Instant::now();
        let selected = self.apps.get_selection().map(|i| i as usize);
        let mut state = self.state.borrow_mut();
        let entries = &mut state.apps;
        if entries.is_empty() {
            let entry = AppEntry { name: String::new(), source: Source::System, heard: now };
            self.apps.append(entry.label());
            entries.push(entry);
        }
        // Een app met meerdere processen staat er een keer in, met het proces dat geluid maakt.
        let mut done: Vec<&str> = Vec::new();
        for app in found.iter().filter(|a| a.playing) {
            if done.contains(&app.name.as_str()) {
                continue;
            }
            done.push(&app.name);
            let source = Source::App { pid: app.pid };
            if let Some(entry) = entries.iter_mut().find(|e| e.name == app.name) {
                let still = found.iter().any(|a| a.playing && entry.source == Source::App { pid: a.pid });
                if !still {
                    entry.source = source;
                }
                entry.heard = now;
            } else {
                // Achteraan, zodat de plek in de lijst niet verspringt terwijl je erin zit.
                let entry = AppEntry { name: app.name.clone(), source, heard: now };
                self.apps.append(entry.label());
                entries.push(entry);
            }
        }
        if self.apps.has_focus() {
            return;
        }
        let picked = selected.and_then(|i| entries.get(i)).map(|e| e.name.clone());
        let before = entries.len();
        entries.retain(|e| {
            e.name.is_empty() || picked.as_ref() == Some(&e.name) || now.duration_since(e.heard) < KEEP_APP
        });
        if entries.len() == before {
            return;
        }
        self.apps.clear();
        for entry in entries.iter() {
            self.apps.append(entry.label());
        }
        if let Some(index) = picked.and_then(|name| entries.iter().position(|e| e.name == name)) {
            self.apps.set_selection(index as u32);
        }
    }

    fn toggle_stream(&self) {
        if self.state.borrow().live.is_some() {
            if !self.begin() {
                return;
            }
            let live = self.state.borrow_mut().live.take();
            background(
                move || live.map(Live::stop),
                |w, _| {
                    w.done();
                    w.stream.set_label(t!("S&tream starten", "Start strea&m"));
                    w.say(t!("Stream gestopt.", "Stream stopped."));
                    w.poll();
                },
            );
            return;
        }
        let picked = self.apps.get_selection().and_then(|i| {
            let state = self.state.borrow();
            let entry = state.apps.get(i as usize)?;
            if entry.name.is_empty() {
                // De schermlezer blijft op de pc. Zonder schermlezer valt alleen SonoRust zelf erbuiten.
                let pid = audio::screen_reader().unwrap_or_else(std::process::id);
                return Some((Source::AllBut { pid }, t!("Geluid van de pc", "Sound from the PC").to_owned()));
            }
            Some((entry.source.clone(), entry.name.clone()))
        });
        let Some((source, title)) = picked else {
            self.say(t!(
                "Kies eerst een app bij Geluid van deze pc. Een app komt in de lijst zodra hij geluid maakt.",
                "Choose an app in Sound from this PC first. An app appears in the list as soon as it makes sound."
            ));
            return;
        };
        let Some((all, chosen)) = self.targets() else {
            return;
        };
        if !self.begin() {
            return;
        }
        self.say(t!("Stream starten.", "Starting stream."));
        let name = title.clone();
        background(
            move || speakers::gather(&all, &chosen).and_then(|lead| Live::start(source, &title, lead)),
            move |w, result| {
                w.done();
                match result {
                    Ok(live) => {
                        w.state.borrow_mut().live = Some(live);
                        w.stream.set_label(t!("S&tream stoppen", "Stop strea&m"));
                        w.say(&tf!(
                            "{name} klinkt nu op de gekozen speakers, en niet meer op deze pc.",
                            "{name} now plays on the chosen speakers, and no longer on this PC."
                        ));
                    }
                    Err(why) => w.say(&tf!("Streamen lukte niet: {why}.", "Streaming failed: {why}.")),
                }
                w.poll();
            },
        );
    }

    fn closing(&self) {
        // Hierna mag niets het venster nog aanraken.
        let timer = self.state.borrow_mut().timer.take();
        drop(timer);
        WINDOW.with_borrow_mut(|slot| *slot = None);
        let live = self.state.borrow_mut().live.take();
        if let Some(live) = live {
            live.stop();
        }
    }
}

/// Voert uit wat bij een toets zonder Control, Alt of Shift hoort. De rest gaat gewoon door.
fn on_key(event: Event, action: impl Fn(i32) -> Option<fn(&Window)>) {
    let plain = !event.control_down() && !event.alt_down() && !event.shift_down();
    let found = if plain { action(event.get_key_code().unwrap_or(0)) } else { None };
    if let Some(run) = found {
        with_window(|w| run(w));
    }
    event.skip(found.is_none());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_say_what_enter_does() {
        let folder = Item { title: "X".into(), is_container: true, ..Item::default() };
        assert_eq!(item_row(&folder), "X, map");
        let track = Item { title: "X".into(), artist: "Y".into(), uri: "u".into(), ..Item::default() };
        assert_eq!(item_row(&track), "X, Y");
        let service = Item { title: "X".into(), ..Item::default() };
        assert_eq!(item_row(&service), "X, alleen te openen in de Sonos-app");
    }

    #[test]
    fn stations_stop_at_the_ends() {
        let mut stations = Stations { items: vec![Item::default(); 2], index: 0, uri: String::new() };
        assert_eq!((stations.beside(false), stations.beside(true)), (None, Some(1)));
        stations.index = 1;
        assert_eq!((stations.beside(false), stations.beside(true)), (Some(0), None));
    }

    #[test]
    fn only_folders_can_have_more() {
        assert!(!home(None).has_more());
        assert!(Level::new(String::new(), Place::Sonos("A:".into()), vec![], 3).has_more());
        assert!(!Level::new(String::new(), Place::Results, vec![], 3).has_more());
    }
}
