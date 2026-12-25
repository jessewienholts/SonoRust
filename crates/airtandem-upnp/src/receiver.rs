//! Being a player: lets other computers find this one and send it audio, as UPnP media renderers
//! do. Another copy of AirTandem, or any UPnP app that sends WAV or raw 16-bit audio, can use it.
//!
//! This only handles the network side. What to do with the audio is up to the [`Handler`], which
//! is told when to play an address, when to stop and what volume to use. [`AudioStream`] reads
//! the address as samples.

use std::{
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use socket2::{Domain, Protocol, Socket, Type};
use url::Url;

use crate::{
    Error, Result, is_local,
    xml::{elements, escape},
};

const AV: &str = "urn:schemas-upnp-org:service:AVTransport:1";
const RC: &str = "urn:schemas-upnp-org:service:RenderingControl:1";
const CM: &str = "urn:schemas-upnp-org:service:ConnectionManager:1";
const DEVICE: &str = "urn:schemas-upnp-org:device:MediaRenderer:1";
const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
const SSDP_PORT: u16 = 1900;
/// How long others may remember this player without hearing from it again.
const MAX_AGE_SECONDS: u64 = 1800;
/// How often this player reminds the network it's here.
const ANNOUNCE_EVERY: Duration = Duration::from_secs(300);
/// How often this player looks for networks joined since it started.
const NETWORKS_EVERY: Duration = Duration::from_secs(10);
/// The formats a sender may use.
const SINK: &str = "http-get:*:audio/wav:*,http-get:*:audio/x-wav:*,http-get:*:audio/wave:*,http-get:*:audio/L16:*";
/// How many senders may be talking to this player at once.
const MAX_CONNECTIONS: usize = 16;
/// How long a sender has to send a whole request.
const REQUEST_TIME: Duration = Duration::from_secs(10);
/// The sample rates a sender may use. Anything else is refused, since a tiny rate would make
/// converting it to this computer's rate take vast amounts of memory.
const RATES: std::ops::RangeInclusive<u32> = 8_000..=192_000;
/// The most channels a sender may use. Only the first two are played.
const MAX_CHANNELS: u16 = 8;
/// The longest request this player reads.
const REQUEST_LIMIT: usize = 64 * 1024;
/// A WAV file claiming at least this many bytes of audio is a live stream.
const ENDLESS: u32 = 0x7FFF_0000;
/// How long the audio may stop arriving before playing it ends.
const READ_TIMEOUT: Duration = Duration::from_secs(5);

/// What a sender asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Start playing this address.
    Play(String),
    Stop,
    /// The volume, from 0 to 100, and whether it's muted.
    Volume(u8, bool),
}

/// Told about each command in the order they came, on a thread of the receiver's own.
pub type Handler = Arc<dyn Fn(Command) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Transport {
    Stopped,
    Playing,
}

struct State {
    uri: String,
    transport: Transport,
    volume: u8,
    muted: bool,
    /// Commands on their way to the handler. Sent while the state is locked, so they arrive in
    /// the order they took effect. Taken away when the receiver is dropped.
    commands: Option<mpsc::Sender<Command>>,
}

impl State {
    fn tell(&self, command: Command) {
        if let Some(commands) = &self.commands {
            let _ = commands.send(command);
        }
    }
}

struct Shared {
    name: String,
    udn: String,
    port: u16,
    state: Mutex<State>,
    stopped: AtomicBool,
    connections: AtomicUsize,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A player others can find and send audio to, until it's dropped.
pub struct Receiver {
    shared: Arc<Shared>,
}

impl Receiver {
    /// Starts listening. `udn` identifies this player, as `uuid:` and a UUID, and should stay the
    /// same between runs. `volume` is where the volume starts.
    pub fn start(name: &str, udn: &str, volume: u8, handler: Handler) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        let port = listener.local_addr()?.port();
        let listening = ssdp_socket()?;
        let (commands, waiting) = mpsc::channel();
        // Apart from the requests, so a slow start doesn't make the sender give up.
        thread::Builder::new().name("receiver commands".into()).spawn(move || {
            for command in waiting {
                handler(command);
            }
        })?;
        let shared = Arc::new(Shared {
            name: name.to_owned(),
            udn: udn.to_owned(),
            port,
            state: Mutex::new(State {
                uri: String::new(),
                transport: Transport::Stopped,
                volume,
                muted: false,
                commands: Some(commands),
            }),
            stopped: AtomicBool::new(false),
            connections: AtomicUsize::new(0),
        });
        // Dropped if anything below fails, which stops what has started.
        let receiver = Self { shared: Arc::clone(&shared) };
        let serving = Arc::clone(&shared);
        thread::Builder::new().name("receiver http".into()).spawn(move || {
            for stream in listener.incoming() {
                if serving.stopped.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                // Only computers on the local network may use it.
                if !stream.peer_addr().is_ok_and(|a| is_local(a.ip())) {
                    continue;
                }
                if serving.connections.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
                    serving.connections.fetch_sub(1, Ordering::AcqRel);
                    continue;
                }
                let shared = Arc::clone(&serving);
                let spawned = thread::Builder::new().name("receiver request".into()).spawn(move || {
                    if let Err(error) = serve(stream, &shared) {
                        tracing::debug!(%error, "a request to the receiver failed");
                    }
                    shared.connections.fetch_sub(1, Ordering::AcqRel);
                });
                if spawned.is_err() {
                    serving.connections.fetch_sub(1, Ordering::AcqRel);
                }
            }
        })?;
        let answering = Arc::clone(&shared);
        thread::Builder::new().name("receiver ssdp".into()).spawn(move || answer_searches(&listening, &answering))?;
        let announcing = Arc::clone(&shared);
        thread::Builder::new().name("receiver notify".into()).spawn(move || {
            let mut last: Option<Instant> = None;
            while !announcing.stopped.load(Ordering::Relaxed) {
                if last.is_none_or(|at| at.elapsed() >= ANNOUNCE_EVERY) {
                    announce(&announcing, "ssdp:alive");
                    last = Some(Instant::now());
                }
                thread::sleep(Duration::from_millis(500));
            }
        })?;
        tracing::info!(port, "the receiver is listening");
        Ok(receiver)
    }

    /// Lets another thread say when the audio stops.
    pub fn status(&self) -> Status {
        Status(Arc::clone(&self.shared))
    }

    /// Where the description is, on this computer.
    pub fn port(&self) -> u16 {
        self.shared.port
    }
}

/// Tells senders that check whether audio is still playing.
#[derive(Clone)]
pub struct Status(Arc<Shared>);

impl Status {
    /// Marks the audio as stopped, if `uri` is still the address being played.
    pub fn stopped(&self, uri: &str) {
        let mut state = self.0.lock();
        if state.uri == uri {
            state.transport = Transport::Stopped;
        }
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::Relaxed);
        self.shared.lock().commands = None;
        announce(&self.shared, "ssdp:byebye");
        // Wakes the HTTP thread, so it sees it should stop.
        let _ = TcpStream::connect_timeout(
            &SocketAddr::from((Ipv4Addr::LOCALHOST, self.shared.port)),
            Duration::from_millis(200),
        );
    }
}

/// Listens for searches on the shared SSDP port, alongside anything else on this computer.
fn ssdp_socket() -> io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    socket.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, SSDP_PORT)).into())?;
    let socket: UdpSocket = socket.into();
    join_networks(&socket);
    socket.set_read_timeout(Some(Duration::from_millis(500)))?;
    Ok(socket)
}

/// Listens for searches on every network this computer is on now. Joining one again is refused,
/// which does no harm.
fn join_networks(socket: &UdpSocket) {
    for address in own_addresses() {
        if socket.join_multicast_v4(&GROUP, &address).is_ok() {
            tracing::debug!(%address, "listening for searches");
        }
    }
}

fn own_addresses() -> Vec<Ipv4Addr> {
    let mut found: Vec<Ipv4Addr> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|interface| match interface.ip() {
            IpAddr::V4(a) if !a.is_loopback() && (a.is_private() || a.is_link_local()) => Some(a),
            _ => None,
        })
        .collect();
    found.sort();
    found.dedup();
    found
}

/// This computer's address as `peer` would reach it.
fn address_towards(peer: IpAddr) -> Option<IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((peer, 9)).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

/// Each kind of thing this player is, as searches and announcements name them.
fn targets(shared: &Shared) -> [String; 6] {
    ["upnp:rootdevice".into(), shared.udn.clone(), DEVICE.into(), AV.into(), RC.into(), CM.into()]
}

fn usn(shared: &Shared, target: &str) -> String {
    if target == shared.udn { target.to_owned() } else { format!("{}::{target}", shared.udn) }
}

fn answer_searches(socket: &UdpSocket, shared: &Shared) {
    let mut buffer = [0u8; 2048];
    let mut joined = Instant::now();
    while !shared.stopped.load(Ordering::Relaxed) {
        // Windows forgets a network once it's left, such as when Wi-Fi drops out for a moment.
        if joined.elapsed() >= NETWORKS_EVERY {
            join_networks(socket);
            joined = Instant::now();
        }
        let Ok((length, from)) = socket.recv_from(&mut buffer) else { continue };
        if !is_local(from.ip()) {
            continue;
        }
        let text = String::from_utf8_lossy(&buffer[..length]);
        if !text.starts_with("M-SEARCH") {
            continue;
        }
        let Some(wanted) = header(&text, "st") else { continue };
        let Some(own) = address_towards(from.ip()) else { continue };
        let matches: Vec<String> = if wanted == "ssdp:all" {
            targets(shared).to_vec()
        } else {
            targets(shared).into_iter().filter(|t| t.eq_ignore_ascii_case(&wanted)).collect()
        };
        for target in matches {
            let reply = format!(
                "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age={MAX_AGE_SECONDS}\r\nEXT:\r\nLOCATION: \
                 http://{own}:{}/description.xml\r\nSERVER: Windows UPnP/1.0 AirTandem/{}\r\nST: {target}\r\n\
                 USN: {}\r\nContent-Length: 0\r\n\r\n",
                shared.port,
                env!("CARGO_PKG_VERSION"),
                usn(shared, &target)
            );
            let _ = socket.send_to(reply.as_bytes(), from);
        }
    }
}

/// Tells every network this player is here, or is leaving.
fn announce(shared: &Shared, kind: &str) {
    for own in own_addresses() {
        let Ok(socket) = UdpSocket::bind((own, 0)) else { continue };
        let _ = socket.set_multicast_ttl_v4(2);
        for target in targets(shared) {
            let message = format!(
                "NOTIFY * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nCACHE-CONTROL: max-age={MAX_AGE_SECONDS}\r\n\
                 LOCATION: http://{own}:{}/description.xml\r\nNT: {target}\r\nNTS: {kind}\r\n\
                 SERVER: Windows UPnP/1.0 AirTandem/{}\r\nUSN: {}\r\n\r\n",
                shared.port,
                env!("CARGO_PKG_VERSION"),
                usn(shared, &target)
            );
            let _ = socket.send_to(message.as_bytes(), SocketAddrV4::new(GROUP, SSDP_PORT));
        }
    }
}

fn header(head: &str, name: &str) -> Option<String> {
    head.lines().skip(1).find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim().to_owned())
    })
}

fn respond(stream: &mut TcpStream, status: &str, content_type: &str, body: &str) -> io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\
         Server: Windows UPnP/1.0 AirTandem/{}\r\n\r\n{body}",
        body.len(),
        env!("CARGO_PKG_VERSION")
    )
}

fn envelope(inner: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
         s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>{inner}</s:Body></s:Envelope>"
    )
}

fn fault(code: u16, description: &str) -> String {
    envelope(&format!(
        "<s:Fault><faultcode>s:Client</faultcode><faultstring>UPnPError</faultstring><detail>\
         <UPnPError xmlns=\"urn:schemas-upnp-org:control-1-0\"><errorCode>{code}</errorCode>\
         <errorDescription>{description}</errorDescription></UPnPError></detail></s:Fault>"
    ))
}

fn description(shared: &Shared) -> String {
    let service = |kind: &str, short: &str| {
        format!(
            "<service><serviceType>{kind}</serviceType><serviceId>urn:upnp-org:serviceId:{}</serviceId>\
             <SCPDURL>/{short}.xml</SCPDURL><controlURL>/{short}/control</controlURL>\
             <eventSubURL>/{short}/event</eventSubURL></service>",
            kind.split(':').nth(3).unwrap_or(short)
        )
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><root xmlns=\"urn:schemas-upnp-org:device-1-0\">\
         <specVersion><major>1</major><minor>0</minor></specVersion><device><deviceType>{DEVICE}</deviceType>\
         <friendlyName>{}</friendlyName><manufacturer>AirTandem</manufacturer><modelName>AirTandem</modelName>\
         <modelNumber>{}</modelNumber><UDN>{}</UDN><serviceList>{}{}{}</serviceList></device></root>",
        escape(&shared.name),
        env!("CARGO_PKG_VERSION"),
        escape(&shared.udn),
        service(AV, "avt"),
        service(RC, "rc"),
        service(CM, "cm")
    )
}

/// The actions each service offers, with their arguments, for apps that read them first.
fn scpd(short: &str) -> Option<String> {
    let actions: &[(&str, &[&str], &[&str])] = match short {
        "avt" => &[
            ("SetAVTransportURI", &["InstanceID", "CurrentURI", "CurrentURIMetaData"], &[]),
            ("Play", &["InstanceID", "Speed"], &[]),
            ("Stop", &["InstanceID"], &[]),
            ("Pause", &["InstanceID"], &[]),
            ("GetTransportInfo", &["InstanceID"], &["CurrentTransportState", "CurrentTransportStatus", "CurrentSpeed"]),
            ("GetMediaInfo", &["InstanceID"], &["NrTracks", "MediaDuration", "CurrentURI", "CurrentURIMetaData"]),
            ("GetPositionInfo", &["InstanceID"], &["Track", "TrackDuration", "TrackURI", "RelTime", "AbsTime"]),
        ],
        "rc" => &[
            ("GetVolume", &["InstanceID", "Channel"], &["CurrentVolume"]),
            ("SetVolume", &["InstanceID", "Channel", "DesiredVolume"], &[]),
            ("GetMute", &["InstanceID", "Channel"], &["CurrentMute"]),
            ("SetMute", &["InstanceID", "Channel", "DesiredMute"], &[]),
        ],
        "cm" => &[("GetProtocolInfo", &[], &["Source", "Sink"])],
        _ => return None,
    };
    let mut body = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><scpd xmlns=\"urn:schemas-upnp-org:service-1-0\">\
         <specVersion><major>1</major><minor>0</minor></specVersion><actionList>",
    );
    let mut variables: Vec<&str> = Vec::new();
    for (name, inputs, outputs) in actions {
        body += &format!("<action><name>{name}</name><argumentList>");
        for (direction, args) in [("in", inputs), ("out", outputs)] {
            for arg in *args {
                let variable = format!("A_ARG_TYPE_{arg}");
                body += &format!(
                    "<argument><name>{arg}</name><direction>{direction}</direction>\
                     <relatedStateVariable>{variable}</relatedStateVariable></argument>"
                );
                if !variables.contains(arg) {
                    variables.push(arg);
                }
            }
        }
        body += "</argumentList></action>";
    }
    body += "</actionList><serviceStateTable>";
    for variable in variables {
        let kind = match variable {
            "InstanceID" | "NrTracks" | "Track" => "ui4",
            "CurrentVolume" | "DesiredVolume" => "ui2",
            "CurrentMute" | "DesiredMute" => "boolean",
            _ => "string",
        };
        body += &format!(
            "<stateVariable sendEvents=\"no\"><name>A_ARG_TYPE_{variable}</name><dataType>{kind}</dataType>\
             </stateVariable>"
        );
    }
    body += "</serviceStateTable></scpd>";
    Some(body)
}

fn serve(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    stream.set_read_timeout(Some(REQUEST_TIME))?;
    // The whole request must arrive in time, not just each byte of it.
    let deadline = Instant::now() + REQUEST_TIME;
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > REQUEST_LIMIT || Instant::now() > deadline {
            return Ok(());
        }
        stream.read_exact(&mut byte)?;
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let request = head.lines().next().unwrap_or_default().to_owned();
    let mut parts = request.split_whitespace();
    let (method, path) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    match (method, path) {
        ("GET", "/description.xml") => {
            return respond(&mut stream, "200 OK", "text/xml; charset=\"utf-8\"", &description(shared));
        }
        ("GET", path) if path.ends_with(".xml") => {
            let short = path.trim_start_matches('/').trim_end_matches(".xml");
            return match scpd(short) {
                Some(body) => respond(&mut stream, "200 OK", "text/xml; charset=\"utf-8\"", &body),
                None => respond(&mut stream, "404 Not Found", "text/plain", ""),
            };
        }
        // Nothing here sends events, so a subscription is refused politely.
        ("SUBSCRIBE" | "UNSUBSCRIBE", _) => return respond(&mut stream, "412 Precondition Failed", "text/plain", ""),
        ("POST", _) => {}
        _ => return respond(&mut stream, "404 Not Found", "text/plain", ""),
    }
    let length: usize = header(&head, "content-length").and_then(|l| l.parse().ok()).unwrap_or(0);
    if length > REQUEST_LIMIT {
        return respond(&mut stream, "413 Payload Too Large", "text/plain", "");
    }
    let mut body = vec![0u8; length];
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Ok(());
    }
    stream.set_read_timeout(Some(left))?;
    stream.read_exact(&mut body)?;
    let action = header(&head, "soapaction")
        .unwrap_or_default()
        .trim_matches('"')
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_owned();
    let nodes = elements(&String::from_utf8_lossy(&body)).unwrap_or_default();
    let arg = |name: &str| nodes.iter().find(|n| n.name() == name).map(|n| n.text.clone()).unwrap_or_default();
    let service = match path {
        p if p.starts_with("/rc") => RC,
        p if p.starts_with("/cm") => CM,
        _ => AV,
    };
    let out = match control(shared, &action, &arg) {
        Ok(out) => out,
        Err((code, description)) => {
            return respond(
                &mut stream,
                "500 Internal Server Error",
                "text/xml; charset=\"utf-8\"",
                &fault(code, description),
            );
        }
    };
    respond(
        &mut stream,
        "200 OK",
        "text/xml; charset=\"utf-8\"",
        &envelope(&format!("<u:{action}Response xmlns:u=\"{service}\">{out}</u:{action}Response>")),
    )
}

/// Carries out one action and says what to answer.
fn control(
    shared: &Shared,
    action: &str,
    arg: &dyn Fn(&str) -> String,
) -> std::result::Result<String, (u16, &'static str)> {
    let mut state = shared.lock();
    let answer = match action {
        "SetAVTransportURI" => {
            let uri = arg("CurrentURI");
            let usable = Url::parse(&uri).is_ok_and(|url| {
                url.scheme() == "http"
                    && match url.host() {
                        Some(url::Host::Ipv4(a)) => is_local(IpAddr::V4(a)),
                        Some(url::Host::Ipv6(a)) => is_local(IpAddr::V6(a)),
                        _ => false,
                    }
            });
            if !usable {
                return Err((714, "Illegal MIME-type"));
            }
            state.uri = uri.clone();
            // A new address while playing switches straight to it, as most players do.
            if state.transport == Transport::Playing {
                state.tell(Command::Play(uri));
            }
            String::new()
        }
        "Play" => {
            if state.uri.is_empty() {
                return Err((701, "Transition not available"));
            }
            // Senders often ask for this after giving an address that is already playing.
            if state.transport != Transport::Playing {
                state.transport = Transport::Playing;
                state.tell(Command::Play(state.uri.clone()));
            }
            String::new()
        }
        "Stop" | "Pause" => {
            state.transport = Transport::Stopped;
            state.tell(Command::Stop);
            String::new()
        }
        "GetTransportInfo" => {
            let current = match state.transport {
                Transport::Playing => "PLAYING",
                Transport::Stopped => "STOPPED",
            };
            format!(
                "<CurrentTransportState>{current}</CurrentTransportState>\
                 <CurrentTransportStatus>OK</CurrentTransportStatus><CurrentSpeed>1</CurrentSpeed>"
            )
        }
        "GetMediaInfo" => format!(
            "<NrTracks>{}</NrTracks><MediaDuration>NOT_IMPLEMENTED</MediaDuration><CurrentURI>{}</CurrentURI>\
             <CurrentURIMetaData></CurrentURIMetaData><NextURI></NextURI><NextURIMetaData></NextURIMetaData>\
             <PlayMedium>NETWORK</PlayMedium><RecordMedium>NOT_IMPLEMENTED</RecordMedium>\
             <WriteStatus>NOT_IMPLEMENTED</WriteStatus>",
            u8::from(!state.uri.is_empty()),
            escape(&state.uri)
        ),
        "GetPositionInfo" => format!(
            "<Track>{}</Track><TrackDuration>NOT_IMPLEMENTED</TrackDuration><TrackMetaData></TrackMetaData>\
             <TrackURI>{}</TrackURI><RelTime>NOT_IMPLEMENTED</RelTime><AbsTime>NOT_IMPLEMENTED</AbsTime>\
             <RelCount>2147483647</RelCount><AbsCount>2147483647</AbsCount>",
            u8::from(!state.uri.is_empty()),
            escape(&state.uri)
        ),
        "GetVolume" => format!("<CurrentVolume>{}</CurrentVolume>", state.volume),
        "SetVolume" => {
            let volume = arg("DesiredVolume").trim().parse::<u32>().map_err(|_| (402, "Invalid Args"))?.min(100) as u8;
            state.volume = volume;
            state.tell(Command::Volume(volume, state.muted));
            String::new()
        }
        "GetMute" => format!("<CurrentMute>{}</CurrentMute>", u8::from(state.muted)),
        "SetMute" => {
            let wanted = arg("DesiredMute");
            state.muted = matches!(wanted.trim(), "1" | "true" | "True");
            state.tell(Command::Volume(state.volume, state.muted));
            String::new()
        }
        "GetProtocolInfo" => format!("<Source></Source><Sink>{}</Sink>", escape(SINK)),
        _ => return Err((401, "Invalid Action")),
    };
    Ok(answer)
}

/// Audio fetched from an address a sender gave, as 32-bit float stereo at `rate`.
pub struct AudioStream {
    reader: Box<dyn Read + Send>,
    format: PcmFormat,
    pending: Vec<u8>,
    /// The bytes of audio still to come, if the sender said how long it is.
    remaining: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PcmFormat {
    rate: u32,
    channels: u16,
    big_endian: bool,
}

impl AudioStream {
    /// Starts fetching `uri`, which must be on the local network, and reads its format.
    pub fn open(uri: &str) -> Result<Self> {
        let url = Url::parse(uri).map_err(|_| Error::Invalid("a bad address".into()))?;
        let local = match url.host() {
            Some(url::Host::Ipv4(a)) => is_local(IpAddr::V4(a)),
            Some(url::Host::Ipv6(a)) => is_local(IpAddr::V6(a)),
            _ => false,
        };
        if url.scheme() != "http" || !local {
            return Err(Error::NotLocal);
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            // A redirect could lead away from the local network, past the check above.
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(5)))
            // A sender that goes quiet without closing the connection ends the stream, rather
            // than leaving it waiting for ever.
            .timeout_per_read(Some(READ_TIMEOUT))
            .http_status_as_error(false)
            .build()
            .into();
        let response = agent.get(uri).call().map_err(|e| Error::Network(e.to_string()))?;
        if !response.status().is_success() {
            return Err(Error::Network(format!("HTTP {}", response.status().as_u16())));
        }
        let content_type =
            response.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or_default().to_owned();
        let length = response.headers().get("content-length").and_then(|v| v.to_str().ok()?.parse().ok());
        let mut reader: Box<dyn Read + Send> = Box::new(response.into_body().into_reader());
        let (format, remaining) = match l16_format(&content_type) {
            Some(format) => (format, length.filter(|length| (1..u64::from(ENDLESS)).contains(length))),
            None => read_wav_header(&mut reader)?,
        };
        Ok(Self { reader, format, pending: Vec::new(), remaining })
    }

    /// Whether this is something with an end, such as a file, which can arrive faster than it
    /// plays. A live stream comes at the speed it's played.
    pub fn is_finite(&self) -> bool {
        self.remaining.is_some()
    }

    pub fn rate(&self) -> u32 {
        self.format.rate
    }

    /// Reads the next stereo samples into `out`, waiting for them. `Ok(0)` when the stream ends.
    pub fn read(&mut self, out: &mut Vec<f32>) -> io::Result<usize> {
        out.clear();
        let mut buffer = [0u8; 8192];
        let frame = 2 * usize::from(self.format.channels);
        // One read can bring less than a frame, which isn't the end of the stream.
        while self.pending.len() < frame {
            // A WAV file can have more after its audio, which isn't to be played.
            let most = self.remaining.map_or(buffer.len(), |left| left.min(buffer.len() as u64) as usize);
            let n = self.reader.read(&mut buffer[..most])?;
            if n == 0 {
                return Ok(0);
            }
            if let Some(left) = &mut self.remaining {
                *left -= n as u64;
            }
            self.pending.extend_from_slice(&buffer[..n]);
        }
        let whole = self.pending.len() / frame * frame;
        for chunk in self.pending[..whole].chunks_exact(frame) {
            let sample = |i: usize| {
                let bytes = [chunk[i * 2], chunk[i * 2 + 1]];
                let value = if self.format.big_endian { i16::from_be_bytes(bytes) } else { i16::from_le_bytes(bytes) };
                f32::from(value) / 32768.0
            };
            let left = sample(0);
            let right = if self.format.channels > 1 { sample(1) } else { left };
            out.push(left);
            out.push(right);
        }
        self.pending.drain(..whole);
        Ok(out.len())
    }
}

fn usable(format: PcmFormat) -> bool {
    RATES.contains(&format.rate) && (1..=MAX_CHANNELS).contains(&format.channels)
}

/// The format of raw 16-bit audio, from a type such as `audio/L16;rate=44100;channels=2`.
fn l16_format(content_type: &str) -> Option<PcmFormat> {
    let mut parts = content_type.split(';').map(str::trim);
    if !parts.next()?.eq_ignore_ascii_case("audio/L16") {
        return None;
    }
    let mut format = PcmFormat { rate: 44_100, channels: 2, big_endian: true };
    for part in parts {
        match part.split_once('=') {
            Some((key, value)) if key.trim().eq_ignore_ascii_case("rate") => {
                format.rate = value.trim().parse().ok()?;
            }
            Some((key, value)) if key.trim().eq_ignore_ascii_case("channels") => {
                format.channels = value.trim().parse().ok()?;
            }
            _ => {}
        }
    }
    usable(format).then_some(format)
}

/// Reads a WAV header up to the start of its audio, and returns how many bytes of audio follow,
/// or `None` if it's endless. Only 16-bit PCM is accepted.
fn read_wav_header(reader: &mut dyn Read) -> Result<(PcmFormat, Option<u64>)> {
    let unsupported = || Error::Invalid("only 16-bit WAV or L16 audio can be played".into());
    let mut riff = [0u8; 12];
    reader.read_exact(&mut riff).map_err(|e| Error::Network(e.to_string()))?;
    if &riff[..4] != b"RIFF" || &riff[8..] != b"WAVE" {
        return Err(unsupported());
    }
    let mut format = None;
    // A few chunks may come before the audio, but not many.
    for _ in 0..16 {
        let mut chunk = [0u8; 8];
        reader.read_exact(&mut chunk).map_err(|e| Error::Network(e.to_string()))?;
        let size = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        if &chunk[..4] == b"data" {
            // Live streams give a size of nothing, or about as much as fits.
            let length = (1..ENDLESS).contains(&size).then_some(u64::from(size));
            return format.map(|format| (format, length)).ok_or_else(unsupported);
        }
        if size > 1 << 16 {
            return Err(unsupported());
        }
        let mut body = vec![0u8; (size as usize).next_multiple_of(2)];
        reader.read_exact(&mut body).map_err(|e| Error::Network(e.to_string()))?;
        if &chunk[..4] == b"fmt " && body.len() >= 16 {
            let tag = u16::from_le_bytes([body[0], body[1]]);
            let channels = u16::from_le_bytes([body[2], body[3]]);
            let rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
            let bits = u16::from_le_bytes([body[14], body[15]]);
            // 1 is plain PCM; 0xFFFE is the extensible form, which holds PCM here too.
            let found = PcmFormat { rate, channels, big_endian: false };
            if !matches!(tag, 1 | 0xFFFE) || bits != 16 || !usable(found) {
                return Err(unsupported());
            }
            format = Some(found);
        }
    }
    Err(unsupported())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Renderer;

    fn receiver() -> (Receiver, Arc<Mutex<Vec<Command>>>) {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&heard);
        let handler: Handler = Arc::new(move |command| log.lock().unwrap().push(command));
        let udn = format!("uuid:test-{}", std::process::id());
        (Receiver::start("Test receiver", &udn, 40, handler).unwrap(), heard)
    }

    /// What the handler has been told, once there have been `count` commands and no more follow.
    fn wait_for(heard: &Mutex<Vec<Command>>, count: usize) -> Vec<Command> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while heard.lock().unwrap().len() < count && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        thread::sleep(Duration::from_millis(50));
        heard.lock().unwrap().clone()
    }

    #[test]
    fn a_sender_can_control_it() {
        let (receiver, heard) = receiver();
        let location = Url::parse(&format!("http://127.0.0.1:{}/description.xml", receiver.port())).unwrap();
        let renderer = Renderer::from_location(&location).unwrap();
        assert_eq!(renderer.name, "Test receiver");
        assert_eq!(renderer.volume(), Some(40));
        renderer.set_uri("http://192.168.1.2:8000/a.wav", "").unwrap();
        renderer.play().unwrap();
        assert_eq!(renderer.state().unwrap(), crate::TransportState::Playing);
        assert_eq!(renderer.position().unwrap().uri, "http://192.168.1.2:8000/a.wav");
        renderer.set_volume(25).unwrap();
        renderer.stop().unwrap();
        assert_eq!(renderer.state().unwrap(), crate::TransportState::Stopped);
        assert_eq!(
            wait_for(&heard, 3),
            vec![Command::Play("http://192.168.1.2:8000/a.wav".into()), Command::Volume(25, false), Command::Stop]
        );
        // Addresses away from the local network are refused.
        assert!(renderer.set_uri("http://example.com/a.wav", "").is_err());
    }

    #[test]
    fn an_address_given_while_playing_starts_once() {
        let (receiver, heard) = receiver();
        let nothing = |_: &str| String::new();
        let act = |action: &str, value: &str| {
            let value = value.to_owned();
            control(&receiver.shared, action, &move |_| value.clone()).unwrap();
        };
        act("SetAVTransportURI", "http://192.168.1.2:8000/a.wav");
        act("Play", "1");
        // As a second sender does when it takes over.
        act("SetAVTransportURI", "http://192.168.1.3:8000/b.wav");
        act("Play", "1");
        let told = wait_for(&heard, 2);
        assert_eq!(
            told,
            vec![
                Command::Play("http://192.168.1.2:8000/a.wav".into()),
                Command::Play("http://192.168.1.3:8000/b.wav".into())
            ]
        );
        assert!(control(&receiver.shared, "GetTransportInfo", &nothing).unwrap().contains("PLAYING"));
        // Once it has ended, Play starts it again.
        receiver.status().stopped("http://192.168.1.3:8000/b.wav");
        act("Play", "1");
        assert_eq!(wait_for(&heard, 3).len(), 3);
    }

    #[test]
    fn muting_leaves_the_volume_alone() {
        let (receiver, heard) = receiver();
        control(&receiver.shared, "SetMute", &|_| "1".into()).unwrap();
        control(&receiver.shared, "SetMute", &|_| "0".into()).unwrap();
        assert_eq!(wait_for(&heard, 2), vec![Command::Volume(40, true), Command::Volume(40, false)]);
    }

    #[test]
    fn a_sender_that_goes_quiet_ends_the_stream() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let sender = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request);
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: audio/L16;rate=44100;channels=2\r\n\r\n").unwrap();
            stream.write_all(&[0u8; 64]).unwrap();
            // Keeps the connection open without sending anything more.
            thread::sleep(READ_TIMEOUT * 2);
        });
        let mut stream = AudioStream::open(&format!("http://127.0.0.1:{port}/a")).unwrap();
        let started = Instant::now();
        let mut out = Vec::new();
        let result = loop {
            match stream.read(&mut out) {
                Ok(0) => break Ok(()),
                Ok(_) => {}
                Err(error) => break Err(error),
            }
        };
        assert!(result.is_err());
        assert!(started.elapsed() < READ_TIMEOUT * 2);
        drop(stream);
        sender.join().unwrap();
    }

    #[test]
    fn reads_wav_and_l16_formats() {
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF\xff\xff\xff\xffWAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&48_000u32.to_le_bytes());
        wav.extend_from_slice(&96_000u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"LIST\x02\x00\x00\x00ab");
        wav.extend_from_slice(b"data\xff\xff\xff\xff");
        wav.extend_from_slice(&16384i16.to_le_bytes());
        let mut reader = std::io::Cursor::new(wav);
        let (format, remaining) = read_wav_header(&mut reader).unwrap();
        assert_eq!(format, PcmFormat { rate: 48_000, channels: 1, big_endian: false });
        assert_eq!(remaining, None);
        let mut stream = AudioStream { reader: Box::new(reader), format, pending: Vec::new(), remaining };
        let mut out = Vec::new();
        assert_eq!(stream.read(&mut out).unwrap(), 2);
        assert_eq!(out, vec![0.5, 0.5]);

        assert_eq!(
            l16_format("audio/L16;rate=44100;channels=2"),
            Some(PcmFormat { rate: 44_100, channels: 2, big_endian: true })
        );
        assert_eq!(l16_format("audio/mpeg"), None);
        assert_eq!(l16_format("audio/L16;rate=1;channels=2"), None);
        assert_eq!(l16_format("audio/L16;rate=44100;channels=0"), None);
        assert_eq!(l16_format("audio/L16;rate=44100;channels=200"), None);
        let mut mp3: &[u8] = b"ID3\x04\x00\x00\x00\x00\x00\x00\x00\x00";
        assert!(read_wav_header(&mut mp3).is_err());
    }

    /// Gives one byte at a time, as a slow network can.
    struct Trickle(std::io::Cursor<Vec<u8>>);

    impl Read for Trickle {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let most = out.len().min(1);
            self.0.read(&mut out[..most])
        }
    }

    #[test]
    fn small_reads_do_not_end_the_audio_and_what_follows_it_is_not_played() {
        let mut bytes = Vec::new();
        for sample in [16384i16, -16384, 8192, -8192] {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        bytes.extend_from_slice(b"LIST\x04\x00\x00\x00abcd");
        let mut stream = AudioStream {
            reader: Box::new(Trickle(std::io::Cursor::new(bytes))),
            format: PcmFormat { rate: 44_100, channels: 2, big_endian: false },
            pending: Vec::new(),
            remaining: Some(8),
        };
        let mut out = Vec::new();
        let mut all = Vec::new();
        while stream.read(&mut out).unwrap() > 0 {
            all.extend_from_slice(&out);
        }
        assert_eq!(all, vec![0.5, -0.5, 0.25, -0.25]);
    }

    #[test]
    fn redirects_are_not_followed() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let sender = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request);
            let answer =
                format!("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{port}/b\r\nContent-Length: 0\r\n\r\n");
            stream.write_all(answer.as_bytes()).unwrap();
            drop(stream);
            // Following the redirect would come back here.
            listener.set_nonblocking(true).unwrap();
            let until = Instant::now() + Duration::from_secs(1);
            while Instant::now() < until {
                if listener.accept().is_ok() {
                    return true;
                }
                thread::sleep(Duration::from_millis(20));
            }
            false
        });
        assert!(AudioStream::open(&format!("http://127.0.0.1:{port}/a")).is_err());
        assert!(!sender.join().unwrap(), "the redirect was followed");
    }
}
