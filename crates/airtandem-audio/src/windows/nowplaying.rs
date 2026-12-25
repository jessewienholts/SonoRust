//! What an app is playing: title, artist, album and cover art, for speakers that can show them.
//!
//! Most current players publish this to Windows' media sessions, the panel behind the volume
//! flyout, so that is asked first. Players that don't are read from their window title, using
//! each one's usual title format, and iTunes is asked through its own COM interface. Failing
//! all that, the app's name is used.

use windows::{
    Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session,
        GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    },
    Storage::Streams::DataReader,
    Win32::{
        Foundation::{HWND, LPARAM},
        UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible},
    },
    core::BOOL,
};

use super::{Com, sessions::process_name};

/// The most cover art we pass on. Bigger images are left out.
const MAX_ARTWORK: u32 = 2 * 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NowPlaying {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// The image's type, such as `image/jpeg`, and its bytes.
    pub artwork: Option<(String, Vec<u8>)>,
    /// Whether it's playing, if the app says.
    pub playing: Option<bool>,
}

impl NowPlaying {
    fn named(title: &str) -> Self {
        Self { title: title.to_owned(), ..Self::default() }
    }

    /// The same track, ignoring cover art and whether it's paused.
    pub fn same_track(&self, other: &Self) -> bool {
        self.title == other.title && self.artist == other.artist && self.album == other.album
    }

    /// "Title by Artist", or as much of it as is known.
    pub fn describe(&self) -> String {
        match (self.title.is_empty(), self.artist.is_empty()) {
            (false, false) => format!("{} by {}", self.title, self.artist),
            (false, true) => self.title.clone(),
            (true, false) => self.artist.clone(),
            (true, true) => String::new(),
        }
    }
}

/// Media session ids that don't contain the program's name.
fn session_aliases(app: &str) -> &'static [&'static str] {
    match app {
        "firefox" => &["firefox", "308046b0af4a39cb"],
        "msedge" => &["msedge", "microsoftedge"],
        "applemusic" => &["applemusic"],
        "spotify" => &["spotify"],
        "chrome" => &["chrome"],
        _ => &[],
    }
}

fn session_matches(session: &Session, app: &str) -> bool {
    let Ok(id) = session.SourceAppUserModelId() else { return false };
    let id = id.to_string().to_lowercase();
    id.contains(app) || session_aliases(app).iter().any(|alias| id.contains(alias))
}

fn read_session(session: &Session, with_artwork: bool) -> Option<NowPlaying> {
    let properties = session.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
    let text = |value: windows_core::Result<windows_core::HSTRING>| value.map(|v| v.to_string()).unwrap_or_default();
    let mut now = NowPlaying {
        title: text(properties.Title()),
        artist: text(properties.Artist()),
        album: text(properties.AlbumTitle()),
        artwork: None,
        playing: session
            .GetPlaybackInfo()
            .and_then(|info| info.PlaybackStatus())
            .ok()
            .map(|status| status == Status::Playing),
    };
    if now.title.is_empty() && now.artist.is_empty() {
        return None;
    }
    if with_artwork {
        now.artwork = properties.Thumbnail().ok().and_then(|thumbnail| {
            let stream = thumbnail.OpenReadAsync().ok()?.join().ok()?;
            let size = u32::try_from(stream.Size().ok()?).ok().filter(|s| *s > 0 && *s <= MAX_ARTWORK)?;
            let kind = stream.ContentType().map(|t| t.to_string()).unwrap_or_default();
            let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
            reader.LoadAsync(size).ok()?.join().ok()?;
            let mut bytes = vec![0u8; size as usize];
            reader.ReadBytes(&mut bytes).ok()?;
            Some((if kind.is_empty() { image_type(&bytes).to_owned() } else { kind }, bytes))
        });
    }
    Some(now)
}

/// The type of an image, from its first bytes.
fn image_type(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) { "image/png" } else { "image/jpeg" }
}

/// The media session for `app`, or for `None` the one Windows thinks is current.
fn find_session(app: Option<&str>) -> Option<Session> {
    let manager = Manager::RequestAsync().ok()?.join().ok()?;
    match app {
        None => manager.GetCurrentSession().ok(),
        Some(app) => {
            let sessions = manager.GetSessions().ok()?;
            let mut matching: Vec<Session> = sessions.into_iter().filter(|s| session_matches(s, app)).collect();
            // A browser can have several; a playing one is the likelier.
            let playing = matching.iter().position(|s| {
                s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).is_ok_and(|status| status == Status::Playing)
            });
            let index = playing.unwrap_or(0);
            (index < matching.len()).then(|| matching.swap_remove(index))
        }
    }
}

fn from_sessions(app: Option<&str>, with_artwork: bool) -> Option<NowPlaying> {
    read_session(&find_session(app)?, with_artwork)
}

/// What a speaker's remote can ask the source to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaCommand {
    PlayPause,
    Play,
    Pause,
    Stop,
    Next,
    Previous,
}

/// Asks an app to play, pause or skip, through its media session. `app` is its program name
/// without `.exe`, or `None` for whichever app Windows thinks is current. Apps without a media
/// session get the matching media key, which Windows passes to whichever app takes them.
pub fn control(app: Option<&str>, command: MediaCommand) -> bool {
    let _com = Com::init();
    let key = app.map(str::to_lowercase);
    if let Some(session) = find_session(key.as_deref()) {
        let playing = session.GetPlaybackInfo().and_then(|info| info.PlaybackStatus()).map(|s| s == Status::Playing);
        if already_done(command, playing.ok()) {
            return true;
        }
        let operation = match command {
            MediaCommand::PlayPause => session.TryTogglePlayPauseAsync(),
            MediaCommand::Play => session.TryPlayAsync(),
            MediaCommand::Pause => session.TryPauseAsync(),
            MediaCommand::Stop => session.TryStopAsync(),
            MediaCommand::Next => session.TrySkipNextAsync(),
            MediaCommand::Previous => session.TrySkipPreviousAsync(),
        };
        if operation.and_then(|o| o.join()).unwrap_or(false) {
            return true;
        }
    }
    press_media_key(command)
}

/// Whether the app is already doing as it's asked. An app may turn the request down then, and the
/// media key sent instead would do the opposite, as it plays and pauses in turn.
fn already_done(command: MediaCommand, playing: Option<bool>) -> bool {
    matches!((command, playing), (MediaCommand::Play, Some(true)) | (MediaCommand::Pause, Some(false)))
}

fn press_media_key(command: MediaCommand) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY,
        VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK, VK_MEDIA_STOP,
    };
    let key: VIRTUAL_KEY = match command {
        // There are no separate play and pause keys.
        MediaCommand::PlayPause | MediaCommand::Play | MediaCommand::Pause => VK_MEDIA_PLAY_PAUSE,
        MediaCommand::Stop => VK_MEDIA_STOP,
        MediaCommand::Next => VK_MEDIA_NEXT_TRACK,
        MediaCommand::Previous => VK_MEDIA_PREV_TRACK,
    };
    let input = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: key, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    };
    let inputs = [input(KEYBD_EVENT_FLAGS(0)), input(KEYEVENTF_KEYUP)];
    // SAFETY: `inputs` is a valid array of keyboard inputs, and the size given is that of INPUT.
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    sent == 2
}

/// The titles of a process's visible top-level windows.
fn window_titles(pid: u32) -> Vec<String> {
    struct Search {
        pid: u32,
        titles: Vec<String>,
    }
    unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the `Search` passed below, alive for the whole enumeration.
        let search = unsafe { &mut *(data.0 as *mut Search) };
        let mut owner = 0;
        // SAFETY: reading a window that Windows just handed us.
        unsafe {
            GetWindowThreadProcessId(window, Some(&mut owner));
            if owner == search.pid && IsWindowVisible(window).as_bool() {
                let mut buffer = [0u16; 512];
                let length = GetWindowTextW(window, &mut buffer);
                if length > 0 {
                    search.titles.push(String::from_utf16_lossy(&buffer[..length as usize]));
                }
            }
        }
        BOOL(1)
    }
    let mut search = Search { pid, titles: Vec::new() };
    // SAFETY: the callback only touches `search` through the pointer, during this call.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&raw mut search as isize)) };
    search.titles
}

/// Splits "Artist - Title" into its parts.
fn artist_and_title(text: &str) -> NowPlaying {
    match text.split_once(" - ") {
        Some((artist, title)) if !artist.trim().is_empty() && !title.trim().is_empty() => {
            NowPlaying { title: title.trim().to_owned(), artist: artist.trim().to_owned(), ..NowPlaying::default() }
        }
        _ => NowPlaying::named(text.trim()),
    }
}

/// Reads what's playing from a window title, for players known to put it there. `None` if the
/// title doesn't hold a track, such as a player sitting idle.
pub fn from_title(app: &str, title: &str) -> Option<NowPlaying> {
    let title = title.trim();
    let strip = |suffix: &str| title.strip_suffix(suffix).map(str::trim);
    let found = match app {
        // "Artist - Title [foobar2000]", the default format; older versions use "[foobar2000 v1.6]".
        "foobar2000" => {
            let at = title.rfind(" [foobar2000")?;
            artist_and_title(&title[..at])
        }
        // "12. Artist - Title - Winamp", sometimes with "[Paused]" or "[Stopped]" after it.
        "winamp" => {
            let rest = strip("- Winamp")?;
            let rest = rest.trim_end_matches("[Paused]").trim_end_matches("[Stopped]").trim();
            let rest =
                rest.split_once(". ").filter(|(n, _)| n.chars().all(|c| c.is_ascii_digit())).map_or(rest, |(_, r)| r);
            artist_and_title(rest)
        }
        // "Title - VLC media player"; the title is the track's, or else its file name.
        "vlc" => NowPlaying::named(strip("- VLC media player")?),
        // "Artist - Title" while playing, and just the product name when paused.
        "spotify" => (title.contains(" - ")).then(|| artist_and_title(title))?,
        // "Artist - Title - MusicBee".
        "musicbee" => artist_and_title(strip("- MusicBee")?),
        // "Artist - Title".
        "aimp" | "aimp3" => (title.contains(" - ")).then(|| artist_and_title(title))?,
        // Browsers show the page, which for music sites is usually the track.
        "chrome" => NowPlaying::named(strip("- Google Chrome")?),
        "msedge" => NowPlaying::named(strip("- Microsoft\u{200b} Edge").or_else(|| strip("- Microsoft Edge"))?),
        "firefox" => NowPlaying::named(strip("— Mozilla Firefox").or_else(|| strip("- Mozilla Firefox"))?),
        _ => return None,
    };
    (!found.title.is_empty()).then_some(found)
}

/// What an app is playing. `app` is its program name without `.exe`, `pid` its process. Always
/// returns something: at worst the app's name.
pub fn now_playing(app: &str, pid: u32, with_artwork: bool) -> NowPlaying {
    let _com = Com::init();
    let key = app.to_lowercase();
    if let Some(found) = from_sessions(Some(&key), with_artwork) {
        return found;
    }
    // Asking an iTunes that has been closed would start it again.
    if key == "itunes"
        && process_name(pid).is_some_and(|name| name.eq_ignore_ascii_case(app))
        && let Some(found) = itunes::current_track()
    {
        return found;
    }
    window_titles(pid).iter().find_map(|title| from_title(&key, title)).unwrap_or_else(|| NowPlaying::named(app))
}

/// What the computer as a whole is playing, from the media session Windows thinks is current.
pub fn system_now_playing(with_artwork: bool) -> Option<NowPlaying> {
    let _com = Com::init();
    from_sessions(None, with_artwork)
}

mod itunes {
    //! iTunes for Windows doesn't publish a media session, but it has an automation interface.

    use windows::Win32::System::{
        Com::{CLSCTX_LOCAL_SERVER, CLSIDFromProgID, CoCreateInstance, DISPATCH_PROPERTYGET, DISPPARAMS, IDispatch},
        Variant::{VARIANT, VT_DISPATCH, VariantClear, VariantToStringAlloc},
    };
    use windows_core::{GUID, PCWSTR, w};

    use super::NowPlaying;

    fn get(object: &IDispatch, name: &str) -> Option<VARIANT> {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let names = [PCWSTR(wide.as_ptr())];
        let mut id = 0;
        let mut result = VARIANT::default();
        // SAFETY: plain IDispatch calls; the name and result outlive them.
        unsafe {
            object.GetIDsOfNames(&GUID::zeroed(), names.as_ptr(), 1, 0, &mut id).ok()?;
            object
                .Invoke(
                    id,
                    &GUID::zeroed(),
                    0,
                    DISPATCH_PROPERTYGET,
                    &DISPPARAMS::default(),
                    Some(&mut result),
                    None,
                    None,
                )
                .ok()?;
        }
        Some(result)
    }

    fn text(object: &IDispatch, name: &str) -> String {
        let Some(mut value) = get(object, name) else { return String::new() };
        // SAFETY: the string is allocated for us and freed once read; the VARIANT is cleared.
        unsafe {
            let found = VariantToStringAlloc(&value).ok().map(|s| {
                let text = s.to_string().unwrap_or_default();
                windows::Win32::System::Com::CoTaskMemFree(Some(s.0 as *const _));
                text
            });
            let _ = VariantClear(&mut value);
            found.unwrap_or_default()
        }
    }

    pub fn current_track() -> Option<NowPlaying> {
        // SAFETY: COM is initialised by the caller, which has checked iTunes is running.
        unsafe {
            let class = CLSIDFromProgID(w!("iTunes.Application")).ok()?;
            let app: IDispatch = CoCreateInstance(&class, None, CLSCTX_LOCAL_SERVER).ok()?;
            let mut track = get(&app, "CurrentTrack")?;
            if track.Anonymous.Anonymous.vt != VT_DISPATCH {
                let _ = VariantClear(&mut track);
                return None;
            }
            let object = (*track.Anonymous.Anonymous.Anonymous.pdispVal).clone()?;
            let now = NowPlaying {
                title: text(&object, "Name"),
                artist: text(&object, "Artist"),
                album: text(&object, "Album"),
                ..NowPlaying::default()
            };
            let _ = VariantClear(&mut track);
            (!now.title.is_empty()).then_some(now)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(app: &str, title: &str) -> Option<(String, String)> {
        from_title(app, title).map(|n| (n.artist, n.title))
    }

    #[test]
    fn players_titles_are_read() {
        let pair = |a: &str, t: &str| Some((a.to_owned(), t.to_owned()));
        assert_eq!(read("foobar2000", "Low - Lullaby  [foobar2000]"), pair("Low", "Lullaby"));
        assert_eq!(read("foobar2000", "Low - Lullaby [foobar2000 v1.6.17]"), pair("Low", "Lullaby"));
        assert_eq!(read("foobar2000", "foobar2000 v2.1"), None);
        assert_eq!(read("winamp", "12. Low - Lullaby - Winamp"), pair("Low", "Lullaby"));
        assert_eq!(read("winamp", "12. Low - Lullaby - Winamp [Paused]"), None);
        assert_eq!(read("winamp", "Low - Lullaby [Paused] - Winamp"), pair("Low", "Lullaby"));
        assert_eq!(read("vlc", "Lullaby.flac - VLC media player"), pair("", "Lullaby.flac"));
        assert_eq!(read("vlc", "VLC media player"), None);
        assert_eq!(read("spotify", "Low - Lullaby"), pair("Low", "Lullaby"));
        assert_eq!(read("spotify", "Spotify Premium"), None);
        assert_eq!(read("musicbee", "Low - Lullaby - MusicBee"), pair("Low", "Lullaby"));
        assert_eq!(read("chrome", "Lullaby - YouTube - Google Chrome"), pair("", "Lullaby - YouTube"));
        assert_eq!(read("firefox", "Radio 3 — Mozilla Firefox"), pair("", "Radio 3"));
        assert_eq!(read("notepad", "Untitled - Notepad"), None);
    }

    #[test]
    fn play_and_pause_do_nothing_when_already_done() {
        assert!(already_done(MediaCommand::Play, Some(true)));
        assert!(already_done(MediaCommand::Pause, Some(false)));
        assert!(!already_done(MediaCommand::Pause, Some(true)));
        assert!(!already_done(MediaCommand::PlayPause, Some(true)));
        assert!(!already_done(MediaCommand::Play, None));
    }

    #[test]
    fn descriptions_read_naturally() {
        let now = NowPlaying { title: "Lullaby".into(), artist: "Low".into(), ..NowPlaying::default() };
        assert_eq!(now.describe(), "Lullaby by Low");
        assert_eq!(NowPlaying::named("VLC").describe(), "VLC");
    }
}
