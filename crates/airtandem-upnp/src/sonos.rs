//! What Sonos adds to UPnP: groups of speakers, and sources to browse, search and play.
//!
//! Added for SonoRust; not part of AirTandem.

use std::collections::HashMap;

use quick_xml::{Reader, events::Event};

use crate::{
    Error, Renderer, Result, parse_time,
    xml::{elements, escape},
};

const CONTENT: (&str, &str) =
    ("urn:schemas-upnp-org:service:ContentDirectory:1", "/MediaServer/ContentDirectory/Control");
const TOPOLOGY: (&str, &str) = ("urn:schemas-upnp-org:service:ZoneGroupTopology:1", "/ZoneGroupTopology/Control");
const PAGE: usize = 100;

mod playback;
pub use playback::Repeat;

/// The places browsing starts from, by object id.
pub const FAVOURITES: &str = "FV:2";
pub const PLAYLISTS: &str = "SQ:";
pub const LIBRARY: &str = "A:";
pub const RADIO: &str = "R:0/0";
/// The queue of the speaker that is asked.
pub const QUEUE: &str = "Q:0";
/// What an error says when the queue isn't what it was when it was listed.
pub const QUEUE_CHANGED: &str = "the queue has changed";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Member {
    pub uuid: String,
    pub name: String,
    /// Where its description is.
    pub location: String,
    /// Only on speakers that have one.
    pub battery: Option<Battery>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
}

/// Reads something like `RawBattPct:70,BattPct:76,BattChg:NOT_CHARGING,BattTmp:34`.
fn parse_battery(info: &str) -> Option<Battery> {
    let field = |name: &str| info.split(',').find_map(|f| f.trim().strip_prefix(name)?.strip_prefix(':'));
    let percent = field("BattPct")?.parse::<u8>().ok().filter(|&p| p <= 100)?;
    Some(Battery { percent, charging: field("BattChg") == Some("CHARGING") })
}

/// What an error says when a favourite isn't what it was when it was listed.
pub const FAVOURITE_CHANGED: &str = "the favourites have changed";

/// Speakers that play the same thing in step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    /// The speaker that takes playback commands for the group.
    pub coordinator: String,
    pub members: Vec<Member>,
}

/// Every speaker a Sonos system knows of.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct System {
    pub groups: Vec<Group>,
    /// Speakers that are part of another, such as the second of a stereo pair.
    pub hidden: Vec<String>,
    /// Speakers that were there, but have been switched off or lost.
    pub vanished: Vec<String>,
}

/// Something in a source: a folder to open, or something to play.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub class: String,
    pub uri: String,
    /// The description to send along when playing it. Favourites carry their own.
    pub metadata: String,
    pub is_container: bool,
}

/// A signed-in account, with every value wrapped the way the speaker wants it.
pub struct Account {
    pub token: String,
    pub key: String,
    pub device: String,
    /// Which user it is, or empty if the service didn't say.
    pub user: String,
}

/// Whether an address is radio or another endless stream.
fn is_stream(uri: &str) -> bool {
    const STREAMS: [&str; 7] = [
        "x-sonosapi-stream:",
        "x-sonosapi-radio:",
        "x-sonosapi-hls:",
        "x-rincon-mp3radio:",
        "x-rincon-stream:",
        "hls-radio:",
        "aac:",
    ];
    STREAMS.iter().any(|s| uri.starts_with(s))
}

/// What a speaker says it is playing, as it says it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Playing {
    /// What it was told to play: a station, a queue, or an address.
    pub uri: String,
    /// The name that goes with `uri`.
    pub station: String,
    /// What it fetches now.
    pub track_uri: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// The text a radio station sends along.
    pub content: String,
    /// Bit depth and sample rate, on speakers that tell.
    pub info: String,
    pub duration_ms: Option<u64>,
}

impl Playing {
    pub fn is_stream(&self) -> bool {
        is_stream(&self.uri)
    }

    /// Descriptions that can't be read count as empty.
    fn describe(&mut self, media: &str, track: &str) {
        for node in elements(media).unwrap_or_default() {
            if node.path.len() == 3 && node.name() == "title" {
                self.station = node.text;
            }
        }
        for node in elements(track).unwrap_or_default().into_iter().filter(|n| n.path.len() == 3) {
            match node.name() {
                "title" => self.title = node.text,
                "creator" => self.artist = node.text,
                "album" => self.album = node.text,
                "streamContent" => self.content = node.text,
                "streamInfo" => self.info = node.text,
                _ => {}
            }
        }
    }
}

impl Item {
    /// Whether it can be opened to show what's in it. A favourite is always a single thing to play.
    pub fn can_open(&self) -> bool {
        self.is_container
    }

    pub fn can_play(&self) -> bool {
        !self.uri.is_empty()
    }

    /// Radio and other endless streams play directly, and can't go in the queue.
    pub fn is_stream(&self) -> bool {
        is_stream(&self.uri) || self.class.contains("audioBroadcast")
    }
}

fn unescape(text: &str) -> String {
    // Reading it as an element's text applies the same rules as everywhere else.
    elements(&format!("<a>{}</a>", text.replace('<', "&lt;")))
        .ok()
        .and_then(|n| n.into_iter().next())
        .map_or_else(|| text.to_owned(), |n| n.text)
}

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or_default()
}

/// Every start tag's name and attributes, in order.
pub fn tags(xml: &str) -> Result<Vec<(String, HashMap<String, String>)>> {
    let mut reader = Reader::from_str(xml);
    let mut found = Vec::new();
    loop {
        match reader.read_event().map_err(|_| Error::Invalid("badly formed XML".into()))? {
            Event::Start(e) | Event::Empty(e) => {
                let attributes = e
                    .attributes()
                    .flatten()
                    .map(|a| (local(a.key.as_ref()).to_owned(), unescape(a.value.as_ref())))
                    .collect();
                found.push((local(e.name().as_ref()).to_owned(), attributes));
            }
            Event::DocType(_) => return Err(Error::Invalid("a document type isn't allowed".into())),
            Event::Eof => return Ok(found),
            _ => {}
        }
    }
}

fn parse_system(xml: &str) -> Result<System> {
    let mut system = System::default();
    for (name, mut attributes) in tags(xml)? {
        let mut take = |key: &str| attributes.remove(key).unwrap_or_default();
        match name.as_str() {
            "ZoneGroup" => system.groups.push(Group { coordinator: take("Coordinator"), members: Vec::new() }),
            "ZoneGroupMember" if take("Invisible") != "1" => {
                if let Some(group) = system.groups.last_mut() {
                    let battery = parse_battery(&take("MoreInfo"));
                    let (uuid, name, location) = (take("UUID"), take("ZoneName"), take("Location"));
                    group.members.push(Member { uuid, name, location, battery });
                }
            }
            "ZoneGroupMember" | "Satellite" => system.hidden.push(take("UUID")),
            "Device" => system.vanished.push(take("UUID")),
            _ => {}
        }
    }
    system.groups.retain(|g| !g.members.is_empty());
    Ok(system)
}

fn parse_items(didl: &str) -> Result<Vec<Item>> {
    let heads = tags(didl)?.into_iter().filter(|(name, _)| name == "item" || name == "container");
    let mut items: Vec<Item> = heads
        .map(|(name, mut a)| Item {
            id: a.remove("id").unwrap_or_default(),
            is_container: name == "container",
            ..Item::default()
        })
        .collect();
    // `elements` lists children before their parent, so each item's own node ends its fields.
    let mut at = 0;
    for node in elements(didl)? {
        let Some(item) = items.get_mut(at) else { break };
        match (node.path.len(), node.name()) {
            (2, "item" | "container") => at += 1,
            (3, "title") => item.title = node.text,
            (3, "creator") => item.artist = node.text,
            (3, "class") => item.class = node.text,
            (3, "res") if item.uri.is_empty() => item.uri = node.text,
            (3, "resMD") => item.metadata = node.text,
            _ => {}
        }
    }
    Ok(items)
}

/// The document that adds `item` to the favourites, laid out as the Sonos app does. `from` says where it's from.
fn favourite(item: &Item, from: &str) -> String {
    let scheme = item.uri.split(':').next().unwrap_or_default();
    format!(
        "<DIDL-Lite xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
         xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\" \
         xmlns:r=\"urn:schemas-rinconnetworks-com:metadata-1-0/\" \
         xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\">\
         <item id=\"\" parentID=\"{FAVOURITES}\" restricted=\"false\"><dc:title>{}</dc:title>\
         <upnp:class>object.itemobject.item.sonos-favorite</upnp:class>\
         <res protocolInfo=\"{}:*:*:*\">{}</res><r:type>instantPlay</r:type>\
         <r:description>{}</r:description><r:resMD>{}</r:resMD></item></DIDL-Lite>",
        escape(&item.title),
        escape(scheme),
        escape(&item.uri),
        escape(from),
        escape(&describe(item))
    )
}

/// Whether two addresses play the same. What follows the question mark only says through which account.
fn same_source(a: &str, b: &str) -> bool {
    let plain = |uri: &str| uri.split('?').next().unwrap_or_default().to_lowercase();
    let service = |uri: &str| uri.split(['?', '&']).find(|f| f.starts_with("sid=")).map(str::to_owned);
    // Only a service's own addresses have such a tail; a web address may need all of it.
    if service(a).is_some() { plain(a) == plain(b) && service(a) == service(b) } else { a == b }
}

/// The least description Sonos accepts for something in its own library.
fn describe(item: &Item) -> String {
    if !item.metadata.is_empty() {
        return item.metadata.clone();
    }
    let tag = if item.is_container { "container" } else { "item" };
    format!(
        "<DIDL-Lite xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
         xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\" \
         xmlns:r=\"urn:schemas-rinconnetworks-com:metadata-1-0/\" \
         xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\">\
         <{tag} id=\"{}\" parentID=\"-1\" restricted=\"true\"><dc:title>{}</dc:title>\
         <upnp:class>{}</upnp:class><desc id=\"cdudn\" nameSpace=\"urn:schemas-rinconnetworks-com:metadata-1-0/\">\
         RINCON_AssociatedZPUDN</desc></{tag}></DIDL-Lite>",
        escape(&item.id),
        escape(&item.title),
        escape(&item.class)
    )
}

impl Renderer {
    /// How the speakers in this one's system are grouped now.
    pub fn groups(&self) -> Result<Vec<Group>> {
        Ok(self.system()?.groups)
    }

    /// Every speaker in this one's system.
    pub fn system(&self) -> Result<System> {
        let answer = self.send(&self.service_at(TOPOLOGY.0, TOPOLOGY.1)?, "GetZoneGroupState", "", &[])?;
        parse_system(answer.get("ZoneGroupState").map_or("", String::as_str))
    }

    /// Whether the volume is fixed, for an amplifier behind it to change. Such a speaker says it's at 100.
    pub fn has_fixed_volume(&self) -> Result<bool> {
        let service = self.service_at(RENDERING.0, RENDERING.1)?;
        let answer = self.send(&service, "GetOutputFixed", "<InstanceID>0</InstanceID>", &[])?;
        Ok(answer.get("CurrentFixed").is_some_and(|v| v.trim() == "1"))
    }

    /// Every music service Sonos knows, as the document the speaker keeps.
    pub fn service_list(&self) -> Result<String> {
        let service = self.service_at("urn:schemas-upnp-org:service:MusicServices:1", "/MusicServices/Control")?;
        let mut answer = self.send(&service, "ListAvailableServices", "", &[])?;
        answer
            .remove("AvailableServiceDescriptorList")
            .ok_or_else(|| Error::Invalid("it didn't list the music services".into()))
    }

    /// The names a music service knows this system by: its household and a serial number.
    pub fn household(&self) -> Result<(String, String)> {
        let device = self.service_at("urn:schemas-upnp-org:service:DeviceProperties:1", "/DeviceProperties/Control")?;
        let system = self.service_at("urn:schemas-upnp-org:service:SystemProperties:1", "/SystemProperties/Control")?;
        let household = self.send(&device, "GetHouseholdID", "", &[])?.remove("CurrentHouseholdID");
        let serial = self
            .send(&system, "GetString", "", &[("VariableName", "R_TrialZPSerial".to_owned())])?
            .remove("StringValue");
        household.zip(serial).ok_or_else(|| Error::Invalid("it didn't say which system it is".into()))
    }

    /// Adds an account of a music service to the whole Sonos system. `service` is the type the speaker
    /// uses for it. A service that needs no sign-in has no `account`; its values come already wrapped.
    pub fn add_account(&self, service: u32, account: Option<&Account>) -> Result<()> {
        let system = self.service_at("urn:schemas-upnp-org:service:SystemProperties:1", "/SystemProperties/Control")?;
        let kind = ("AccountType", service.to_string());
        let Some(account) = account else {
            let args = [kind, ("AccountID", String::new()), ("AccountPassword", String::new())];
            return self.send(&system, "AddAccountX", "", &args).map(drop);
        };
        let args = [
            kind,
            ("AccountToken", account.token.clone()),
            ("AccountKey", account.key.clone()),
            ("OAuthDeviceID", account.device.clone()),
            ("AuthorizationCode", String::new()),
            ("RedirectURI", String::new()),
            ("UserIdHashCode", account.user.clone()),
            ("AccountTier", "1".to_owned()),
        ];
        self.send(&system, "AddOAuthAccountX", "", &args).map(drop)
    }

    /// Changes the volume of the whole group this speaker leads, keeping the balance between its
    /// speakers, and returns the new volume. `snapshot` marks the start of a run of changes.
    pub fn change_group_volume(&self, by: i32, snapshot: bool) -> Result<u8> {
        let service = self.service_at(
            "urn:schemas-upnp-org:service:GroupRenderingControl:1",
            "/MediaRenderer/GroupRenderingControl/Control",
        )?;
        let instance = "<InstanceID>0</InstanceID>";
        if snapshot {
            self.send(&service, "SnapshotGroupVolume", instance, &[])?;
        }
        let answer = self.send(&service, "SetRelativeGroupVolume", instance, &[("Adjustment", by.to_string())])?;
        answer
            .get("NewVolume")
            .and_then(|v| v.trim().parse().ok())
            .ok_or_else(|| Error::Invalid("it didn't give the new volume".into()))
    }

    /// Makes this speaker play along with the group `coordinator` leads.
    pub fn join(&self, coordinator: &str) -> Result<()> {
        self.set_uri(&format!("x-rincon:{coordinator}"), "")
    }

    /// Takes this speaker out of its group.
    pub fn leave_group(&self) -> Result<()> {
        self.av("BecomeCoordinatorOfStandaloneGroup", &[]).map(drop)
    }

    pub fn pause(&self) -> Result<()> {
        self.av("Pause", &[]).map(drop)
    }

    pub fn next_track(&self) -> Result<()> {
        self.av("Next", &[]).map(drop)
    }

    pub fn previous_track(&self) -> Result<()> {
        self.av("Previous", &[]).map(drop)
    }

    /// Part of what's in a source, from `start`, and how many things it holds altogether.
    pub fn browse(&self, id: &str, start: usize) -> Result<(Vec<Item>, usize)> {
        let answer = self.send(
            &self.service_at(CONTENT.0, CONTENT.1)?,
            "Browse",
            "",
            &[
                ("ObjectID", id.to_owned()),
                ("BrowseFlag", "BrowseDirectChildren".to_owned()),
                ("Filter", "*".to_owned()),
                ("StartingIndex", start.to_string()),
                ("RequestedCount", PAGE.to_string()),
                ("SortCriteria", String::new()),
            ],
        )?;
        let items = parse_items(answer.get("Result").map_or("", String::as_str))?;
        let total = answer.get("TotalMatches").and_then(|t| t.parse().ok()).unwrap_or(items.len());
        Ok((items, total))
    }

    /// Adds something to the favourites, which every Sonos app shows. `false` if it was there already.
    pub fn add_favourite(&self, item: &Item, from: &str) -> Result<bool> {
        if !item.can_play() {
            return Err(Error::Invalid("there is nothing to play in it".into()));
        }
        if self.browse(FAVOURITES, 0)?.0.iter().any(|f| same_source(&item.uri, &f.uri)) {
            return Ok(false);
        }
        let args = [("ContainerID", FAVOURITES.to_owned()), ("Elements", favourite(item, from))];
        self.send(&self.service_at(CONTENT.0, CONTENT.1)?, "CreateObject", "", &args)?;
        Ok(true)
    }

    /// Removes a favourite, if it is still the one it was when it was listed.
    pub fn remove_favourite(&self, item: &Item) -> Result<()> {
        let now = self.browse(FAVOURITES, 0)?.0;
        if !now.iter().any(|f| f.id == item.id && f.title == item.title && f.uri == item.uri) {
            return Err(Error::Invalid(FAVOURITE_CHANGED.into()));
        }
        let args = [("ObjectID", item.id.clone())];
        self.send(&self.service_at(CONTENT.0, CONTENT.1)?, "DestroyObject", "", &args).map(drop)
    }

    /// The first artists, albums and tracks in the music library that match `text`.
    pub fn search_library(&self, text: &str) -> Result<Vec<Item>> {
        // The term is part of an address, so it's encoded like one.
        let term: String = url::form_urlencoded::byte_serialize(text.trim().as_bytes()).collect();
        let term = term.replace('+', "%20");
        let mut found = Vec::new();
        for kind in ["A:ARTIST", "A:ALBUM", "A:TRACKS"] {
            found.extend(self.browse(&format!("{kind}:{term}"), 0)?.0);
        }
        Ok(found)
    }

    /// Plays something from a source on this speaker's group, of which it must be the coordinator.
    /// Anything but a stream replaces the queue.
    pub fn play_item(&self, item: &Item) -> Result<()> {
        if !item.can_play() {
            return Err(Error::Invalid("there is nothing to play in it".into()));
        }
        let metadata = describe(item);
        if item.is_stream() {
            self.set_uri(&item.uri, &metadata)?;
            return self.play();
        }
        self.av("RemoveAllTracksFromQueue", &[])?;
        self.add_to_queue(item)?;
        self.set_uri(&format!("x-rincon-queue:{}#0", self.uuid()), "")?;
        self.play()
    }

    fn add_to_queue(&self, item: &Item) -> Result<()> {
        self.av(
            "AddURIToQueue",
            &[
                ("EnqueuedURI", item.uri.clone()),
                ("EnqueuedURIMetaData", describe(item)),
                ("DesiredFirstTrackNumberEnqueued", "0".to_owned()),
                ("EnqueueAsNext", "0".to_owned()),
            ],
        )
        .map(drop)
    }

    /// Adds something to the end of the queue. Streams can't be queued.
    pub fn enqueue(&self, item: &Item) -> Result<()> {
        if !item.can_play() || item.is_stream() {
            return Err(Error::Invalid("it can't go in a queue".into()));
        }
        self.add_to_queue(item)
    }

    /// The address of what this speaker was told to play, or empty if nothing.
    pub fn current_uri(&self) -> Result<String> {
        Ok(self.av("GetMediaInfo", &[])?.remove("CurrentURI").unwrap_or_default())
    }

    /// What this speaker is playing. Only the one that leads its group knows.
    pub fn playing(&self) -> Result<Playing> {
        let mut media = self.av("GetMediaInfo", &[])?;
        let mut track = self.av("GetPositionInfo", &[])?;
        let mut playing = Playing {
            uri: media.remove("CurrentURI").unwrap_or_default(),
            track_uri: track.remove("TrackURI").unwrap_or_default(),
            duration_ms: track.get("TrackDuration").and_then(|t| parse_time(t)),
            ..Playing::default()
        };
        let text = |map: &HashMap<String, String>, key: &str| map.get(key).cloned().unwrap_or_default();
        playing.describe(&text(&media, "CurrentURIMetaData"), &text(&track, "TrackMetaData"));
        Ok(playing)
    }

    /// The number of the track in the queue that is current, from 1, or `None` if the speaker
    /// isn't on its queue.
    pub fn queue_position(&self) -> Result<Option<usize>> {
        let media = self.av("GetMediaInfo", &[])?;
        if !media.get("CurrentURI").is_some_and(|uri| uri.starts_with("x-rincon-queue:")) {
            return Ok(None);
        }
        let track = self.av("GetPositionInfo", &[])?.get("Track").and_then(|t| t.trim().parse().ok());
        Ok(track.filter(|&t| t > 0))
    }

    /// Fails if the queue changed, so that `number` isn't the track it was when it was listed.
    fn check_queue(&self, number: usize, uri: &str) -> Result<()> {
        let found = self.browse(QUEUE, number.saturating_sub(1))?.0;
        match found.first() {
            Some(item) if item.uri == uri => Ok(()),
            _ => Err(Error::Invalid(QUEUE_CHANGED.into())),
        }
    }

    /// Plays the queue from track `number`, counted from 1. `uri` is what it was listed as.
    pub fn play_from_queue(&self, number: usize, uri: &str) -> Result<()> {
        self.check_queue(number, uri)?;
        if self.queue_position()?.is_none() {
            self.set_uri(&format!("x-rincon-queue:{}#0", self.uuid()), "")?;
        }
        self.av("Seek", &[("Unit", "TRACK_NR".to_owned()), ("Target", number.to_string())])?;
        self.play()
    }

    /// Takes track `number`, counted from 1, out of the queue. `uri` is what it was listed as.
    pub fn remove_from_queue(&self, number: usize, uri: &str) -> Result<()> {
        self.check_queue(number, uri)?;
        self.av("RemoveTrackFromQueue", &[("ObjectID", format!("{QUEUE}/{number}")), ("UpdateID", "0".to_owned())])
            .map(drop)
    }

    /// Whether the queue plays in random order.
    pub fn shuffle(&self) -> Result<bool> {
        Ok(self.play_mode()?.starts_with("SHUFFLE"))
    }

    fn play_mode(&self) -> Result<String> {
        self.av("GetTransportSettings", &[])?
            .remove("PlayMode")
            .ok_or_else(|| Error::Invalid("it didn't give the play mode".into()))
    }

    /// Turns random order on or off, and leaves repeating as it is.
    pub fn set_shuffle(&self, on: bool) -> Result<()> {
        let mode = with_shuffle(&self.play_mode()?, on);
        self.av("SetPlayMode", &[("NewPlayMode", mode.to_owned())]).map(drop)
    }
}

/// The play mode with random order on or off and the same repeating. `SHUFFLE` repeats everything.
fn with_shuffle(mode: &str, on: bool) -> &'static str {
    match (mode, on) {
        ("REPEAT_ONE" | "SHUFFLE_REPEAT_ONE", true) => "SHUFFLE_REPEAT_ONE",
        ("REPEAT_ONE" | "SHUFFLE_REPEAT_ONE", false) => "REPEAT_ONE",
        ("REPEAT_ALL" | "SHUFFLE", true) => "SHUFFLE",
        ("REPEAT_ALL" | "SHUFFLE", false) => "REPEAT_ALL",
        (_, true) => "SHUFFLE_NOREPEAT",
        (_, false) => "NORMAL",
    }
}

/// Settings of one speaker. On and off are 1 and 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Setting {
    /// From -10 to 10.
    Bass,
    /// From -10 to 10.
    Treble,
    Loudness,
    /// Soundbars only.
    NightMode,
    /// Soundbars only.
    SpeechEnhancement,
    StatusLight,
    ButtonLock,
}

impl Setting {
    pub const ALL: [Self; 7] = [
        Self::Bass,
        Self::Treble,
        Self::Loudness,
        Self::NightMode,
        Self::SpeechEnhancement,
        Self::StatusLight,
        Self::ButtonLock,
    ];
}

const DEVICE: (&str, &str) = ("urn:schemas-upnp-org:service:DeviceProperties:1", "/DeviceProperties/Control");
const RENDERING: (&str, &str) =
    ("urn:schemas-upnp-org:service:RenderingControl:1", "/MediaRenderer/RenderingControl/Control");

impl Renderer {
    /// A setting as it is now, or an error if this speaker doesn't have it.
    pub fn setting(&self, setting: Setting) -> Result<i32> {
        let zero = "<InstanceID>0</InstanceID>";
        let (place, action, instance, args, field) = match setting {
            Setting::Bass => (RENDERING, "GetBass", zero, vec![], "CurrentBass"),
            Setting::Treble => (RENDERING, "GetTreble", zero, vec![], "CurrentTreble"),
            Setting::Loudness => (RENDERING, "GetLoudness", zero, vec![("Channel", "Master")], "CurrentLoudness"),
            Setting::NightMode => (RENDERING, "GetEQ", zero, vec![("EQType", "NightMode")], "CurrentValue"),
            Setting::SpeechEnhancement => (RENDERING, "GetEQ", zero, vec![("EQType", "DialogLevel")], "CurrentValue"),
            Setting::StatusLight => (DEVICE, "GetLEDState", "", vec![], "CurrentLEDState"),
            Setting::ButtonLock => (DEVICE, "GetButtonLockState", "", vec![], "CurrentButtonLockState"),
        };
        let args: Vec<(&str, String)> = args.into_iter().map(|(name, value)| (name, value.to_owned())).collect();
        let answer = self.send(&self.service_at(place.0, place.1)?, action, instance, &args)?;
        match answer.get(field).map(|v| v.trim()) {
            Some("On") => Ok(1),
            Some("Off") => Ok(0),
            Some(value) => value.parse().map_err(|_| Error::Invalid("an odd setting".into())),
            None => Err(Error::Invalid("it didn't give the setting".into())),
        }
    }

    pub fn change_setting(&self, setting: Setting, value: i32) -> Result<()> {
        let zero = "<InstanceID>0</InstanceID>";
        let state = if value == 0 { "Off" } else { "On" };
        let number = value.to_string();
        let (place, action, instance, args) = match setting {
            Setting::Bass => (RENDERING, "SetBass", zero, vec![("DesiredBass", number)]),
            Setting::Treble => (RENDERING, "SetTreble", zero, vec![("DesiredTreble", number)]),
            Setting::Loudness => {
                (RENDERING, "SetLoudness", zero, vec![("Channel", "Master".to_owned()), ("DesiredLoudness", number)])
            }
            Setting::NightMode => {
                (RENDERING, "SetEQ", zero, vec![("EQType", "NightMode".to_owned()), ("DesiredValue", number)])
            }
            Setting::SpeechEnhancement => {
                (RENDERING, "SetEQ", zero, vec![("EQType", "DialogLevel".to_owned()), ("DesiredValue", number)])
            }
            Setting::StatusLight => (DEVICE, "SetLEDState", "", vec![("DesiredLEDState", state.to_owned())]),
            Setting::ButtonLock => {
                (DEVICE, "SetButtonLockState", "", vec![("DesiredButtonLockState", state.to_owned())])
            }
        };
        self.send(&self.service_at(place.0, place.1)?, action, instance, &args).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shuffle_keeps_repeating_as_it_was() {
        for mode in ["NORMAL", "REPEAT_ALL", "REPEAT_ONE"] {
            let shuffled = with_shuffle(mode, true);
            assert!(shuffled.starts_with("SHUFFLE"));
            assert_eq!(with_shuffle(shuffled, true), shuffled);
            assert_eq!(with_shuffle(shuffled, false), mode);
        }
    }

    #[test]
    fn reads_groups_without_hidden_speakers() {
        let system = parse_system(
            r#"<ZoneGroupState><ZoneGroups><ZoneGroup Coordinator="A" ID="A:1">
            <ZoneGroupMember UUID="A" ZoneName="Eten &amp; drinken" Location="http://10.0.0.1:1400/xml/x.xml">
            <Satellite UUID="S" ZoneName="Sub" Invisible="1"/></ZoneGroupMember>
            <ZoneGroupMember UUID="B" ZoneName="Bed" Invisible="1"/>
            <ZoneGroupMember UUID="C" ZoneName="Keuken"/></ZoneGroup></ZoneGroups>
            <VanishedDevices><Device UUID="D" ZoneName="Bad" Reason="powered off"/></VanishedDevices></ZoneGroupState>"#,
        )
        .unwrap();
        assert_eq!((system.hidden, system.vanished), (vec!["S".to_owned(), "B".to_owned()], vec!["D".to_owned()]));
        let groups = system.groups;
        assert_eq!(groups[0].members[0].location, "http://10.0.0.1:1400/xml/x.xml");
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].coordinator, "A");
        let names: Vec<_> = groups[0].members.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["Eten & drinken", "Keuken"]);
    }

    #[test]
    fn reads_folders_and_favourites() {
        let items = parse_items(
            r#"<DIDL-Lite xmlns:dc="d" xmlns:upnp="u" xmlns:r="r"><container id="A:ALBUM/X"><dc:title>X</dc:title>
            <upnp:class>object.container.album.musicAlbum</upnp:class></container><item id="FV:2/1"><dc:title>Radio 1</dc:title>
            <res>x-sonosapi-stream:s1?sid=254</res><r:resMD>&lt;DIDL-Lite/&gt;</r:resMD></item></DIDL-Lite>"#,
        )
        .unwrap();
        assert_eq!(items.len(), 2);
        assert!(items[0].can_open() && !items[0].can_play());
        assert_eq!(items[1].id, "FV:2/1");
        assert_eq!(items[1].metadata, "<DIDL-Lite/>");
        assert!(items[1].is_stream());
    }

    #[test]
    fn a_favourite_reads_back_as_it_was() {
        let item = Item {
            id: "R:0/0/0".into(),
            title: "Rock & <Roll>".into(),
            uri: "x-rincon-mp3radio://http://a.nl/x?a=1&b=2".into(),
            class: "object.item.audioItem.audioBroadcast".into(),
            ..Item::default()
        };
        let found = parse_items(&favourite(&item, "Eigen")).unwrap().remove(0);
        assert_eq!((&found.title, &found.uri), (&item.title, &item.uri));
        assert_eq!(found.metadata, describe(&item));
    }

    #[test]
    fn knows_the_same_source_through_another_account() {
        let uri = "x-sonosapi-stream:r%3A400803?sid=268&flags=8292&sn=11";
        assert!(same_source(uri, "x-sonosapi-stream:r%3a400803?sid=268&flags=8232&sn=0"));
        assert!(!same_source(uri, "x-sonosapi-stream:r%3a400803?sid=254&flags=8232"));
        assert!(!same_source("x-rincon-mp3radio://http://a.nl/x?s=1", "x-rincon-mp3radio://http://a.nl/x?s=2"));
    }

    #[test]
    fn reads_the_battery() {
        let battery = parse_battery("RawBattPct:70,BattPct:76,BattChg:NOT_CHARGING,BattTmp:34");
        assert_eq!(battery, Some(Battery { percent: 76, charging: false }));
        let battery = parse_battery("BattPct:5,BattChg:CHARGING");
        assert_eq!(battery, Some(Battery { percent: 5, charging: true }));
        assert_eq!(parse_battery(""), None);
        assert_eq!(parse_battery("TargetRoomName:Keuken"), None);
        let xml = "<ZoneGroups><ZoneGroup Coordinator=\"A\"><ZoneGroupMember UUID=\"A\" ZoneName=\"Roam\" \
                   MoreInfo=\"BattPct:50,BattChg:CHARGING\"/><ZoneGroupMember UUID=\"B\" ZoneName=\"Keuken\" \
                   MoreInfo=\"\"/></ZoneGroup></ZoneGroups>";
        let members = parse_system(xml).unwrap().groups.remove(0).members;
        assert_eq!(members[0].battery, Some(Battery { percent: 50, charging: true }));
        assert_eq!(members[1].battery, None);
    }

    #[test]
    fn reads_what_is_playing() {
        let mut playing = Playing::default();
        playing.describe(
            "<DIDL-Lite xmlns:dc=\"d\"><item><dc:title>Zender</dc:title></item></DIDL-Lite>",
            "<DIDL-Lite xmlns:dc=\"d\" xmlns:r=\"r\"><item><res>u</res><r:streamContent>A &amp; B - C</r:streamContent>\
             <r:streamInfo>bd:16,sr:44100</r:streamInfo><dc:title>x</dc:title></item></DIDL-Lite>",
        );
        assert_eq!((playing.station.as_str(), playing.title.as_str()), ("Zender", "x"));
        assert_eq!((playing.content.as_str(), playing.info.as_str()), ("A & B - C", "bd:16,sr:44100"));
        playing.describe("NOT_IMPLEMENTED", "");
    }

    #[test]
    fn descriptions_are_well_formed() {
        let item = Item { id: "A:TRACKS/a&b".into(), title: "Q & <A>".into(), ..Item::default() };
        let nodes = elements(&describe(&item)).unwrap();
        assert_eq!(nodes.iter().find(|n| n.name() == "title").unwrap().text, "Q & <A>");
    }
}
