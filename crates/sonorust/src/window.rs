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
    live::{self, Live},
    now::{self, Now},
    own::{self, Stream},
    services::{Catalog, Entry, Fault, Login, Service},
    speakers::{self, Speaker, explain},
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
const ID_OPEN_FILE: i32 = 10_023;
const ID_OPEN_ADDRESS: i32 = 10_024;
const ID_NOW: i32 = 10_025;
const ID_TELL_NOW: i32 = 10_026;
const ID_KEEP: i32 = 10_027;
const ID_KEEP_NOW: i32 = 10_028;
const ID_PIN: i32 = 10_029;
const ID_OPEN_SOURCE: i32 = 10_030;

const PAUSED: &str = "Gepauzeerd.";
const TICK_MS: i32 = 2_500;
/// Zo lang blijft een app in de lijst nadat hij stil werd.
const KEEP_APP: Duration = Duration::from_secs(30);
/// Zo lang na een eigen wijziging telt het volume dat de speaker meldt niet.
const SETTLE: Duration = Duration::from_secs(4);

const KEYS: &str = "Bronnen: Enter opent een map of speelt iets af. Backspace gaat terug. \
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
Control+spatie of Control+P: afspelen of pauzeren\nControl+rechts of Control+N: volgende\nControl+links of Control+B: vorige\nControl+H: shuffle aan of uit\n\
Control+omhoog en Control+omlaag: volume van de geselecteerde speaker\nControl+Shift+omhoog en Control+Shift+omlaag: volume van de hele groep\nControl+I: instellingen van de geselecteerde speaker\n\
Control+S: stream starten of stoppen\nF5: opnieuw zoeken naar speakers en ze weer vanzelf laten kiezen\nF1: deze uitleg\n\n\
Geluid van deze pc: de lijst toont vanzelf de apps die geluid maken. Tijdens een stream klinkt de app alleen op de speakers. \
Je schermlezer blijft altijd op de pc.\n\n\
Afspelen uit een bron vervangt de wachtrij van de speaker. Radio laat de wachtrij staan. \
Bij radio starten vorige en volgende de zender ervoor of erna uit de lijst waaruit je de zender startte.";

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
                    *row += ", vastgezet";
                }
            }
        }
        if self.has_more() {
            rows.push("Meer laden".into());
        }
        rows
    }
}

fn home(catalog: Option<&Catalog>) -> Level {
    let mut things: Vec<Thing> = [
        ("Sonos-favorieten", FAVOURITES),
        ("Sonos-afspeellijsten", PLAYLISTS),
        ("Muziekbibliotheek", LIBRARY),
        ("Radiozenders", RADIO),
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
    Level::new("Bronnen".into(), Place::Fixed, things, total)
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
            if results { format!("{row}, Muziekbibliotheek") } else { row }
        }
        Thing::Queued(item) => item_row(item),
        Thing::Service(service) if service.needs_login() => format!("{}, inloggen nodig", service.name),
        Thing::Service(service) => format!("{}, map", service.name),
        Thing::AllServices => "Alle muziekdiensten, map".into(),
        Thing::Streams => "Mijn radiostreams, map".into(),
        Thing::In(service, entry) => {
            let mut row = if entry.title.is_empty() { "Zonder titel".to_owned() } else { entry.title.clone() };
            if !entry.artist.is_empty() && entry.artist != entry.title {
                row += &format!(", {}", entry.artist);
            }
            let kind = match entry.kind.as_str() {
                "track" => "nummer",
                "album" => "album",
                "artist" => "artiest",
                "playlist" => "afspeellijst",
                "program" | "stream" => "zender",
                "show" => "podcast",
                "episode" => "aflevering",
                _ if entry.can_open => "map",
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
        "A:ARTIST" => "Uitvoerende artiesten",
        "A:ALBUMARTIST" => "Artiesten",
        "A:ALBUM" => "Albums",
        "A:GENRE" => "Genres",
        "A:COMPOSER" => "Componisten",
        "A:TRACKS" => "Nummers",
        "A:PLAYLISTS" => "Afspeellijsten",
        _ if item.title.is_empty() => "Zonder titel",
        _ => &item.title,
    };
    let mut row = title.to_owned();
    if !item.artist.is_empty() {
        row += &format!(", {}", item.artist);
    }
    if item.can_open() {
        row += ", map";
    } else if item.metadata.contains("SA_RINCON") && !item.can_play() {
        row += ", map van een muziekdienst";
    } else if !item.can_play() {
        row += ", alleen te openen in de Sonos-app";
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
        if self.name.is_empty() { "Alle geluid van deze pc, behalve je schermlezer" } else { &self.name }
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
                    tell(format!("Volume van {} niet gewijzigd: {}.", device.name, explain(&error)));
                }
            }
            for (device, by, start) in groups.into_values() {
                match device.change_group_volume(by, start) {
                    Ok(volume) => {
                        tell(format!("Groepsvolume {volume}"));
                        post_to_ui(|| with_window(|w| w.poll()));
                    }
                    Err(error) => tell(format!("Groepsvolume niet gewijzigd: {}.", explain(&error))),
                }
            }
            for ((_, setting), (device, value)) in settings {
                if let Err(error) = device.change_setting(setting, value) {
                    tell(format!("Instelling van {} niet gewijzigd: {}.", device.name, explain(&error)));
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
    item(&play, ID_PLAY, "Afspelen of pauzeren", "Ctrl+P");
    item(&play, ID_NEXT, "Volgende", "Ctrl+N");
    item(&play, ID_PREVIOUS, "Vorige", "Ctrl+B");
    item(&play, ID_TELL_NOW, "Voorlezen wat er speelt", "Ctrl+T");
    play.append(ID_OPEN_SOURCE, "Geselecteerde bron openen", "", ItemKind::Normal);
    item(&play, ID_PLAY_FOLDER, "Geselecteerde bron afspelen", "Ctrl+Enter");
    item(&play, ID_OPEN_FILE, "Radiobestand openen...", "Ctrl+O");
    item(&play, ID_OPEN_ADDRESS, "Adres van radiostream openen...", "Ctrl+L");
    item(&play, ID_ENQUEUE, "Toevoegen aan wachtrij", "Ctrl+Shift+Enter");
    item(&play, ID_PIN, "Bron vastzetten of losmaken", "Ctrl+K");
    item(&play, ID_KEEP, "Selectie toevoegen aan Sonos-favorieten", "Ctrl+D");
    item(&play, ID_KEEP_NOW, "Wat nu speelt toevoegen aan Sonos-favorieten", "Ctrl+Shift+D");
    play.append(ID_REMOVE, "Verwijderen", "", ItemKind::Normal);
    item(&play, ID_SHUFFLE, "Shuffle aan of uit", "Ctrl+H");
    item(&play, ID_STREAM, "Stream starten of stoppen", "Ctrl+S");
    play.append(ID_LOG_OUT, "Uitloggen bij geselecteerde dienst", "", ItemKind::Normal);
    item(&play, ID_EXIT, "Afsluiten", "Alt+F4");
    let speakers = Menu::builder().build();
    speakers.append(ID_CHOOSE, "Speaker kiezen of loslaten", "", ItemKind::Normal);
    item(&speakers, ID_LOUDER, "Harder", "Ctrl+Up");
    item(&speakers, ID_SOFTER, "Zachter", "Ctrl+Down");
    item(&speakers, ID_GROUP_LOUDER, "Hele groep harder", "Ctrl+Shift+Up");
    item(&speakers, ID_GROUP_SOFTER, "Hele groep zachter", "Ctrl+Shift+Down");
    item(&speakers, ID_SETTINGS, "Instellingen van speaker...", "Ctrl+I");
    item(&speakers, ID_REFRESH, "Opnieuw zoeken", "F5");
    let go = Menu::builder().build();
    item(&go, ID_SOURCES, "Bronnen", "Ctrl+1");
    item(&go, ID_SPEAKERS, "Speakers", "Ctrl+2");
    item(&go, ID_APPS, "Geluid van deze pc", "Ctrl+3");
    item(&go, ID_QUEUE, "Wachtrij", "Ctrl+4");
    item(&go, ID_NOW, "Speelt nu", "Ctrl+5");
    item(&go, ID_SEARCH, "Zoeken", "Ctrl+F");
    let help = Menu::builder().build();
    item(&help, ID_KEYS, "Sneltoetsen", "F1");
    MenuBar::builder()
        .append(play, "&Afspelen")
        .append(speakers, "&Speakers")
        .append(go, "&Ga naar")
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

        label("&Bronnen");
        let sources = ListBox::builder(&panel).build();
        sources.set_name("Bronnen");
        all.add(&sources, 2, SizerFlag::Expand | SizerFlag::All, gap);
        label("&Zoeken");
        let query = TextCtrl::builder(&panel).with_style(TextCtrlStyle::ProcessEnter).build();
        query.set_name("Zoeken");
        all.add(&query, 0, SizerFlag::Expand | SizerFlag::All, gap);
        label("Zoeken &in");
        let scope = Choice::builder(&panel).build();
        scope.set_name("Zoeken in");
        all.add(&scope, 0, SizerFlag::Expand | SizerFlag::All, gap);
        label("S&peakers");
        let list = ListBox::builder(&panel).build();
        list.set_name("Speakers");
        all.add(&list, 1, SizerFlag::Expand | SizerFlag::All, gap);
        label("&Volume van geselecteerde speaker");
        let volume = Slider::builder(&panel).with_value(0).with_natural_keys(true).build();
        volume.set_name("Volume van geselecteerde speaker");
        volume.enable(false);
        all.add(&volume, 0, SizerFlag::Expand | SizerFlag::All, gap);
        let settings = Button::builder(&panel).with_label("I&nstellingen van speaker").build();
        settings.on_click(|_| with_window(|w| w.command(ID_SETTINGS)));
        all.add(&settings, 0, SizerFlag::All, gap);
        let buttons = BoxSizer::builder(Orientation::Horizontal).build();
        for (text, id) in [("Vo&rige", ID_PREVIOUS), ("&Afspelen of pauzeren", ID_PLAY), ("V&olgende", ID_NEXT)] {
            let button = Button::builder(&panel).with_label(text).build();
            button.on_click(move |_| with_window(|w| w.command(id)));
            buttons.add(&button, 0, SizerFlag::Right, gap);
        }
        all.add_sizer(&buttons, 0, SizerFlag::All, gap);
        label("Speelt n&u");
        let now = ListBox::builder(&panel).build();
        now.set_name("Speelt nu");
        all.add(&now, 1, SizerFlag::Expand | SizerFlag::All, gap);
        label("&Geluid van deze pc");
        let apps = Choice::builder(&panel).build();
        apps.set_name("Geluid van deze pc");
        all.add(&apps, 0, SizerFlag::Expand | SizerFlag::All, gap);
        let stream = Button::builder(&panel).with_label("S&tream starten").build();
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
        self.speakers.on_selection_changed(|_| with_window(|w| w.show_volume()));
        self.speakers.bind_internal(EventType::CHAR_HOOK, |event| {
            on_key(event, |code| match code {
                WXK_SPACE | WXK_RETURN | WXK_NUMPAD_ENTER => Some(Window::toggle_speaker),
                _ => None,
            });
        });
        // Overal behalve in het zoekveld, waar deze toetsen bij het typen horen.
        self.frame.bind_internal(EventType::CHAR_HOOK, |event| {
            let only_control = event.control_down() && !event.alt_down() && !event.shift_down();
            let id = match event.get_key_code().unwrap_or(0) {
                WXK_LEFT if only_control => Some(ID_PREVIOUS),
                WXK_RIGHT if only_control => Some(ID_NEXT),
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
                MessageDialog::builder(&self.frame, KEYS, "Sneltoetsen van SonoRust")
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
            self.say("Nog even bezig met de vorige opdracht.");
        }
        !busy
    }

    fn done(&self) {
        self.state.borrow_mut().busy = false;
    }

    // Speakers

    fn find_speakers(&self) {
        if !self.begin() {
            return;
        }
        self.say("Speakers zoeken.");
        background(speakers::find, |w, found| {
            w.done();
            w.show_speakers(found, true);
            let state = w.state.borrow();
            let chosen = state.chosen.len();
            let message = if state.speakers.is_empty() {
                "Geen Sonos-speakers gevonden. Druk op F5 om opnieuw te zoeken.".to_owned()
            } else {
                format!("{} gevonden, {chosen} gekozen.", count(state.speakers.len(), "speaker", "speakers"))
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
            let devices: Vec<Renderer> = state.speakers.iter().map(|s| s.device.clone()).collect();
            (devices, state.live.as_ref().map(Live::check), state.live.as_ref().is_none_or(Live::is_capturing))
        };
        background(
            move || (speakers::read(devices), capturing && stream.as_ref().is_none_or(live::still_plays), stream),
            |w, (found, plays, stream)| {
                w.state.borrow_mut().polling = false;
                if w.state.borrow().busy {
                    return;
                }
                w.show_speakers(found, false);
                let same = w.state.borrow().live.as_ref().map(|l| l.check().1) == stream.map(|s| s.1);
                if !plays && same {
                    let ended = w.state.borrow_mut().live.take();
                    if let Some(live) = ended {
                        thread::spawn(move || live.stop());
                    }
                    w.stream.set_label("S&tream starten");
                    w.say("De stream is gestopt.");
                }
            },
        );
    }

    fn show_speakers(&self, mut found: Vec<Speaker>, new: bool) {
        let selected = self.speakers.get_selection();
        {
            let mut state = self.state.borrow_mut();
            for speaker in &mut found {
                let recent = state.touched.get(speaker.id()).is_some_and(|t| t.elapsed() < SETTLE);
                if let Some(old) = state.speakers.iter().find(|s| s.id() == speaker.id())
                    && (recent || speaker.volume.is_none())
                {
                    speaker.volume = old.volume;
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
            if !rows.is_empty() {
                self.speakers.set_selection(selected.unwrap_or(0).min(rows.len() as u32 - 1), true);
            }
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
                Some((names.join(" en "), lead.now.clone()?))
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
                rows.push(format!("Op {names}"));
            }
            let or_unknown = |text: &str| if text.is_empty() { "niet bekend".to_owned() } else { text.to_owned() };
            rows.push(format!("Titel: {}", or_unknown(&now.title)));
            rows.push(format!("Artiest: {}", or_unknown(&now.artist)));
            if !now.station.is_empty() {
                rows.push(format!("Zender: {}", now.station));
            }
            rows.push(match state.rates.get(&now.source) {
                Some(Some(rate)) => format!("Bitrate: {}", or_unknown(rate)),
                _ => "Bitrate: wordt opgehaald".into(),
            });
            if !now.quality.is_empty() {
                rows.push(format!("Kwaliteit: {}", now.quality));
            }
        }
        if rows.is_empty() {
            rows.push("Er speelt niets op de gekozen speakers".into());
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

    fn tell_now(&self) {
        let rows = self.now_rows();
        let known: Vec<String> = rows.into_iter().filter(|r| !r.ends_with(": niet bekend")).collect();
        self.say(&format!("{}.", known.join(". ")));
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
                let mut row = format!("{}, {}", s.device.name, if chosen { "gekozen" } else { "niet gekozen" });
                if let Some(volume) = s.volume {
                    row += &format!(", volume {volume}");
                }
                if s.playing {
                    row += ", speelt";
                }
                if let Some(battery) = s.battery {
                    let charging = if battery.charging { "aan het laden" } else { "niet aan het laden" };
                    row += &format!(", batterij {} procent, {charging}", battery.percent);
                }
                if !mates.is_empty() {
                    row += &format!(", samen met {}", mates.join(" en "));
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
                format!("{name} niet gekozen")
            } else {
                state.chosen.push(id);
                format!("{name} gekozen")
            }
        };
        self.refresh_row(index);
        self.load_rates();
        self.show_now();
        self.say(&message);
    }

    fn show_volume(&self) {
        let volume = self.selected_speaker().and_then(|i| self.state.borrow().speakers[i].volume);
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
            self.say("Selecteer eerst een speaker.");
            return;
        };
        let (name, volume) = {
            let state = self.state.borrow();
            (state.speakers[index].device.name.clone(), state.speakers[index].volume)
        };
        let Some(volume) = volume else {
            return;
        };
        let volume = (i16::from(volume) + by).clamp(0, 100) as u8;
        self.set_volume(volume);
        self.show_volume();
        self.say(&format!("{name}, volume {volume}"));
    }

    fn nudge_group(&self, by: i32) {
        let Some(index) = self.selected_speaker() else {
            self.say("Selecteer eerst een speaker.");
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
            self.say("Selecteer eerst een speaker.");
            return;
        };
        if !self.begin() {
            return;
        }
        let device = self.state.borrow().speakers[index].device.clone();
        background(
            move || {
                let found: Vec<(Setting, i32)> =
                    Setting::ALL.into_iter().filter_map(|s| Some((s, device.setting(s).ok()?))).collect();
                (device, found)
            },
            |w, (device, found)| {
                w.done();
                if found.is_empty() {
                    w.say(&format!("De instellingen van {} zijn niet te lezen.", device.name));
                } else {
                    w.settings_dialog(&device, &found);
                }
            },
        );
    }

    /// Elke wijziging gaat meteen naar de speaker, zodat je het verschil hoort.
    fn settings_dialog(&self, device: &Renderer, found: &[(Setting, i32)]) {
        let dialog = Dialog::builder(&self.frame, &format!("Instellingen van {}", device.name)).build();
        let gap = dialog.from_dip_int(6);
        let all = BoxSizer::builder(Orientation::Vertical).build();
        let jobs = self.state.borrow().jobs.clone();
        let mut sliders: Vec<Slider> = Vec::new();
        let mut loudness: Option<CheckBox> = None;
        let mut checks: Vec<CheckBox> = Vec::new();
        for &(setting, value) in found {
            let label = match setting {
                Setting::Bass => "Bas, van -10 tot 10",
                Setting::Treble => "Hoge tonen, van -10 tot 10",
                Setting::Loudness => "Loudness",
                Setting::NightMode => "Nachtgeluid",
                Setting::SpeechEnhancement => "Spraakverbetering",
                Setting::StatusLight => "Statuslampje",
                Setting::ButtonLock => "Knoppen op de speaker blokkeren",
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
        let reset = Button::builder(&dialog).with_label("&EQ herstellen").build();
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
            with_window(|w| w.say("EQ hersteld."));
        });
        let close = Button::builder(&dialog).with_id(ID_CANCEL).with_label("Sluiten").build();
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

    /// De speakers en welke gekozen zijn, of een melding dat er nog geen gekozen is.
    fn targets(&self) -> Option<(Vec<Speaker>, Vec<String>)> {
        let state = self.state.borrow();
        let found = (!state.chosen.is_empty()).then(|| (state.speakers.clone(), state.chosen.clone()));
        drop(state);
        if found.is_none() {
            self.say("Kies eerst een speaker in de lijst Speakers, met de spatiebalk.");
        }
        found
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
                            let end = if action == ID_NEXT { "laatste" } else { "eerste" };
                            return Ok((format!("Dit is de {end} zender in de lijst."), None));
                        };
                        let item = stations.items[index].clone();
                        let result = on_radio.iter().try_for_each(|lead| lead.play_item(&item));
                        // Ook na een zender die niet werkt moet de volgende bereikbaar zijn.
                        stations.index = index;
                        stations.uri = first.current_uri().unwrap_or(stations.uri);
                        let message = match result {
                            Ok(()) => format!("{} speelt.", item.title),
                            Err(why) => format!("{} afspelen lukte niet: {}.", item.title, explain(&why)),
                        };
                        return Ok((message, Some(stations)));
                    }
                }
                if action == ID_PLAY && !pausing {
                    return speakers::resume(&all, &chosen, last.as_deref()).map(|()| ("Speelt.".to_owned(), None));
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
                        Error::Rejected(..) if action != ID_PLAY => {
                            "bij wat er nu speelt is er geen vorige of volgende".to_owned()
                        }
                        e => explain(&e),
                    })?;
                }
                let message = match action {
                    ID_NEXT => "Volgende.",
                    ID_PREVIOUS => "Vorige.",
                    _ => PAUSED,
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
                        if message == PAUSED {
                            w.state.borrow_mut().paused = true;
                        }
                        w.say(&message);
                    }
                    Err(why) => w.say(&format!("Dat lukte niet: {why}.")),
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
        let device = self.state.borrow().speakers.first().map(|s| s.device.clone());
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
                Err(why) => w.say(&format!("De muziekdiensten konden niet worden opgehaald: {why}.")),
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
                Scope::All => "Al je bronnen",
                Scope::Library => "Muziekbibliotheek",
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
        let found = self.state.borrow().speakers.first().map(|s| s.device.clone());
        if found.is_none() {
            self.say("Er zijn nog geen speakers gevonden.");
        }
        found
    }

    fn catalog(&self) -> Option<Arc<Catalog>> {
        let found = self.state.borrow().catalog.clone();
        if found.is_none() {
            self.say("De muziekdiensten zijn nog niet geladen.");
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
                let title = item_row(&item).trim_end_matches(", map").to_owned();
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
                    self.enter(Level::new("Alle muziekdiensten".into(), Place::Fixed, things, total));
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
                (Ok((things, _)), _) if things.is_empty() => w.say(&format!("{title} is leeg.")),
                (Ok((things, total)), place) => {
                    if let Some(key) = used {
                        own::count_use(&key);
                    }
                    w.enter(Level::new(title, place, things, total));
                }
                (Err(Fault::Login), Place::Service(service, _)) => w.ask_login(service),
                (Err(fault), _) => w.say(&format!("{title} kon niet worden geopend: {}.", fault.text())),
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
                    w.say(&format!("{} geladen.", count(added, "item", "items")));
                }
                Err(fault) => w.say(&format!("Laden lukte niet: {}.", fault.text())),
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
            None => self.say("Je bent al bij het begin."),
        }
    }

    // Eigen radiostreams

    fn show_streams(&self, selected: usize) {
        let things: Vec<Thing> = own::streams().iter().map(|s| Thing::Sonos(s.item())).collect();
        let total = things.len();
        let mut level = Level::new("Mijn radiostreams".into(), Place::Streams, things, total);
        level.selected = selected as u32;
        self.enter(level);
    }

    fn open_file(&self) {
        let dialog = FileDialog::builder(&self.frame)
            .with_message("Radiobestand openen")
            .with_wildcard("Radiobestanden (*.pls;*.m3u;*.m3u8)|*.pls;*.m3u;*.m3u8|Alle bestanden|*.*")
            .with_style(FileDialogStyle::Open | FileDialogStyle::FileMustExist)
            .build();
        if dialog.show_modal() == ID_OK
            && let Some(path) = dialog.get_path()
        {
            self.add_streams(own::read_file(path.as_ref()));
        }
    }

    fn open_address(&self) {
        let question = "Adres van de radiostream, of van een PLS- of M3U-lijst:";
        let dialog = TextEntryDialog::builder(&self.frame, question, "Radiostream openen").build();
        if dialog.show_modal() != ID_OK {
            return;
        }
        let address = dialog.get_value().unwrap_or_default();
        if self.begin() {
            self.say("Het adres wordt bekeken.");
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
            let dialog = TextEntryDialog::builder(&self.frame, "Naam voor deze radiostream:", "Radiostream benoemen")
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
                self.say(&format!("Openen lukte niet: {why}."));
                return;
            }
        };
        let message = match found.as_slice() {
            [one] => format!("{} staat in Mijn radiostreams. Enter speelt af.", one.title),
            all => format!("{} streams staan in Mijn radiostreams. Enter speelt af.", all.len()),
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
                _ => self.say("Alleen een muziekdienst kun je uit de bronnen halen."),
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
        self.say(&format!("{} verwijderd.", item.title));
    }

    // Vastzetten

    fn toggle_pin(&self) {
        let at_home = self.state.borrow().levels.len() == 1;
        let thing = self.selected_thing().flatten();
        let (key, name) = match &thing {
            Some(thing @ (Thing::Service(service) | Thing::In(service, _))) => (thing_key(thing), service.name.clone()),
            Some(thing @ Thing::Sonos(item)) if at_home => (thing_key(thing), item.title.clone()),
            Some(thing @ Thing::Streams) => (thing_key(thing), "Mijn radiostreams".to_owned()),
            _ => (None, String::new()),
        };
        let Some(key) = key else {
            self.say("Vastzetten kan met een muziekdienst of een bron uit het begin van de lijst.");
            return;
        };
        if own::pin(&key) != Some(true) {
            own::set_pin(&key, Some(true));
            self.show_pins();
            self.say(&format!("{name} vastgezet bovenaan de bronnen."));
        } else if let Some(Thing::Service(service) | Thing::In(service, _)) = &thing {
            self.hide_service(service);
        } else {
            // De vaste bronnen van Sonos blijven altijd in de lijst.
            own::set_pin(&key, None);
            self.show_pins();
            self.say(&format!("{name} losgemaakt."));
        }
    }

    fn hide_service(&self, service: &Service) {
        own::set_pin(&service.key(), Some(false));
        self.show_pins();
        self.say(&format!("{} uit de bronnen gehaald. Je vindt hem terug in Alle muziekdiensten.", service.name));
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
        const REFUSED: &str = "Dit kan geen favoriet worden. Kies een zender, nummer, album of afspeellijst.";
        let Some(catalog) = self.catalog() else {
            return;
        };
        let found = match self.selected_thing() {
            Some(Some(Thing::Sonos(item))) if item.id.starts_with("FV:2/") => {
                self.say(&format!("{} staat al bij je favorieten.", item.title));
                return;
            }
            Some(Some(Thing::In(service, entry))) if entry.can_play => {
                Some((catalog.playable(&service, &entry), service.name.clone()))
            }
            // Een nummer in de wachtrij heeft alleen daar een plek, dus dat krijgt zijn eigen beschrijving.
            Some(Some(Thing::Queued(item))) => catalog.keepable(&item.uri, &item.title),
            Some(Some(Thing::Sonos(item))) if item.can_play() => {
                let from = if item.id.starts_with("R:") {
                    "Radiostream"
                } else if item.id.starts_with(PLAYLISTS) {
                    "Sonos-afspeellijst"
                } else {
                    "Muziekbibliotheek"
                };
                Some((item, from.to_owned()))
            }
            _ => None,
        };
        match found {
            Some((item, from)) => self.keep(move || Ok((item, from))),
            None => self.say(REFUSED),
        }
    }

    fn keep_playing(&self) {
        let Some(catalog) = self.catalog() else {
            return;
        };
        let playing = self.playing_now();
        let now = match playing.as_slice() {
            [] => {
                self.say("Er speelt niets op de gekozen speakers.");
                return;
            }
            [(_, now)] => now.clone(),
            _ => {
                self.say("Er speelt meer dan een ding. Kies bij Speakers alleen de speaker waar het om gaat.");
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
            let title = if title.is_empty() { "Zonder titel" } else { title };
            catalog.keepable(uri, title).ok_or_else(|| "wat er nu speelt kan geen favoriet worden".to_owned())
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
                            format!("{title} toegevoegd aan je Sonos-favorieten.")
                        } else {
                            format!("{title} staat al bij je favorieten.")
                        });
                    }
                    Err(why) => w.say(&format!("Toevoegen aan favorieten lukte niet: {why}.")),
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
        let question =
            format!("Wil je {} uit je Sonos-favorieten verwijderen? Dat geldt ook voor de Sonos-app.", item.title);
        let answer = MessageDialog::builder(&self.frame, &question, "Favoriet verwijderen")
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
                        w.say(&format!("{title} verwijderd uit je favorieten."));
                    }
                    Err(why) => w.say(&format!("Verwijderen lukte niet: {why}.")),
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
        let question = format!(
            "Voor {0} moet je een keer inloggen. SonoRust opent daarvoor de inlogpagina van {0} in je browser. \
             Je wachtwoord komt niet bij SonoRust terecht. Wil je nu inloggen?",
            service.name
        );
        let answer = MessageDialog::builder(&self.frame, &question, &format!("Inloggen bij {}", service.name))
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
                    Err(fault) => w.say(&format!("Inloggen bij {} lukte niet: {}.", service.name, fault.text())),
                }
            },
        );
    }

    fn wait_for_login(&self, catalog: Arc<Catalog>, service: Arc<Service>, login: Login) {
        if let Some(code) = &login.code {
            let text =
                format!("Vul op de pagina van {} deze code in: {code}. Kies OK om de pagina te openen.", service.name);
            MessageDialog::builder(&self.frame, &text, "Code om in te loggen")
                .with_style(MessageDialogStyle::OK)
                .build()
                .show_modal();
        }
        if !wxdragon::utils::launch_default_browser(&login.page, BrowserLaunchFlags::Default) {
            self.say("Je browser kon niet worden geopend.");
            return;
        }
        self.say("De inlogpagina is geopend in je browser. Kom hier terug als je klaar bent.");
        let attempt = LOGIN.fetch_add(1, Ordering::AcqRel) + 1;
        let current = move || LOGIN.load(Ordering::Acquire) == attempt;
        let name = Arc::clone(&service);
        background(
            move || catalog.finish_login(&name, &login, current),
            move |w, result| match result {
                Ok(()) => {
                    w.refresh_home();
                    w.show_level();
                    w.say(&format!("Je bent ingelogd bij {}. Open de dienst bij Bronnen.", service.name));
                }
                Err(_) if !current() => {}
                Err(fault) => w.say(&format!("Inloggen bij {} lukte niet: {}.", service.name, fault.text())),
            },
        );
    }

    fn log_out(&self) {
        match self.selected_thing() {
            Some(Some(Thing::Service(service) | Thing::In(service, _))) if service.is_linked() => {
                service.log_out();
                self.refresh_home();
                self.say(&format!("Uitgelogd bij {}.", service.name));
            }
            _ => self.say("Selecteer eerst een dienst waarbij je bent ingelogd."),
        }
    }

    fn search(&self) {
        let text = self.query.get_value().trim().to_owned();
        if text.is_empty() {
            self.say("Typ eerst een zoekterm.");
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
        self.say("Zoeken.");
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
                        Some(Err(error)) => problems.push(format!("Muziekbibliotheek: {}", explain(&error))),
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
                (text, things, problems)
            },
            |w, (text, things, problems)| {
                w.done();
                let trouble = if problems.is_empty() { String::new() } else { format!(" {}.", problems.join(". ")) };
                if things.is_empty() {
                    w.say(&format!("Niets gevonden voor {text}.{trouble}"));
                    return;
                }
                w.state.borrow_mut().levels.truncate(1);
                let total = things.len();
                w.enter(Level::new(format!("Zoekresultaten voor {text}"), Place::Results, things, total));
                w.sources.set_focus();
                if !trouble.is_empty() {
                    w.say(&format!("{} gevonden.{trouble}", count(total, "resultaat", "resultaten")));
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
                self.say("Dit kan niet in een keer worden afgespeeld. Open het met Enter.");
                return None;
            }
            _ => return None,
        };
        if !item.can_play() {
            self.say(if item.can_open() {
                "Deze map kan niet in een keer worden afgespeeld. Open hem met Enter."
            } else {
                "Dit is alleen te openen in de Sonos-app."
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
                        w.say(&format!("De wachtrij kon niet worden opgehaald: {why}."));
                        return;
                    }
                };
                if items.is_empty() {
                    w.say("De wachtrij is leeg.");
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
                let mut title = "Wachtrij".to_owned();
                if let Some(current) = current {
                    title += &format!(", nummer {current} is aan de beurt");
                }
                let mut level = Level::new("Wachtrij".into(), Place::Queue(Box::new(lead)), things, total);
                level.selected = current.map_or(0, |c| c as u32 - 1);
                w.state.borrow_mut().levels.push(level);
                w.show_level();
                w.sources.set_focus();
                w.say(&format!("{title}, {}", count(total, "nummer", "nummers")));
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
                    Ok(title) => w.say(&format!("{title} speelt.")),
                    Err(why) => w.say(&format!("Afspelen lukte niet: {why}.")),
                }
                w.poll();
            },
        );
    }

    fn remove_queued(&self) {
        let (Some(Some(Thing::Queued(item))), Some((lead, number))) = (self.selected_thing(), self.queue_place())
        else {
            self.say(
                "Hier valt niets te verwijderen. Dat kan in de wachtrij, in Mijn radiostreams en in Sonos-favorieten.",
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
                        w.say(&format!("Verwijderen lukte niet: {why}."));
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
                w.say(&format!("{} verwijderd.", item.title));
            },
        );
    }

    fn enqueue_selected(&self) {
        let Some((item, _)) = self.selected_item() else {
            return;
        };
        if item.is_stream() {
            self.say("Een radiozender kan niet in de wachtrij.");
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
                    Ok(title) => w.say(&format!("{title} toegevoegd aan de wachtrij.")),
                    Err(why) => w.say(&format!("Toevoegen lukte niet: {why}.")),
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
                    Ok(true) => w.say("Shuffle aan."),
                    Ok(false) => w.say("Shuffle uit."),
                    Err(why) => w.say(&format!("Shuffle is niet gewijzigd: {}.", explain(&why))),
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
        let Some((item, service)) = self.selected_item() else {
            return;
        };
        let Some((all, chosen)) = self.targets() else {
            return;
        };
        if !self.begin() {
            return;
        }
        let title = item.title.clone();
        let mut stations = self.stations_around(&item);
        background(
            move || {
                let lead = speakers::gather(&all, &chosen)?;
                lead.play_item(&item).map_err(|e| explain(&e))?;
                if let Some(stations) = &mut stations
                    && let Ok(uri) = lead.current_uri()
                {
                    stations.uri = uri;
                }
                Ok(stations)
            },
            move |w, result: Result<Option<Stations>, String>| {
                w.done();
                let result = result.map(|stations| w.state.borrow_mut().stations = stations);
                match (result, service) {
                    (Ok(()), _) => w.say(&format!("{title} speelt.")),
                    (Err(why), Some(service)) => w.say(&format!(
                        "Afspelen lukte niet: {why}. Controleer of {} ook in de Sonos-app is toegevoegd.",
                        service.name
                    )),
                    (Err(why), None) => w.say(&format!("Afspelen lukte niet: {why}.")),
                }
                w.poll();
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
                    w.stream.set_label("S&tream starten");
                    w.say("Stream gestopt.");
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
                return Some((Source::AllBut { pid }, "Geluid van de pc".to_owned()));
            }
            Some((entry.source.clone(), entry.name.clone()))
        });
        let Some((source, title)) = picked else {
            self.say("Kies eerst een app bij Geluid van deze pc. Een app komt in de lijst zodra hij geluid maakt.");
            return;
        };
        let Some((all, chosen)) = self.targets() else {
            return;
        };
        if !self.begin() {
            return;
        }
        self.say("Stream starten.");
        let name = title.clone();
        background(
            move || speakers::gather(&all, &chosen).and_then(|lead| Live::start(source, &title, lead)),
            move |w, result| {
                w.done();
                match result {
                    Ok(live) => {
                        w.state.borrow_mut().live = Some(live);
                        w.stream.set_label("S&tream stoppen");
                        w.say(&format!("{name} klinkt nu op de gekozen speakers, en niet meer op deze pc."));
                    }
                    Err(why) => w.say(&format!("Streamen lukte niet: {why}.")),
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
