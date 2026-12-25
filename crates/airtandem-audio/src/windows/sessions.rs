//! The apps that have opened a sound session, which are the ones that can be captured.

use std::path::Path;

use windows::Win32::{
    Foundation::{CloseHandle, MAX_PATH},
    Media::Audio::{
        AudioSessionStateActive, DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2, eRender,
    },
    System::{
        Com::CLSCTX_ALL,
        Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    },
};
use windows_core::Interface;

use super::{Com, describe, devices::enumerator, quiet::is_screen_reader};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioApp {
    pub pid: u32,
    /// The program's file name without `.exe`, such as `Spotify`.
    pub name: String,
    /// Whether it is making sound right now.
    pub playing: bool,
}

/// The file name of a process, without its extension.
pub(crate) fn process_name(pid: u32) -> Option<String> {
    // SAFETY: the handle is checked and closed; the buffer is as long as we say.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buffer = [0u16; MAX_PATH as usize * 2];
        let mut length = buffer.len() as u32;
        let found = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            windows_core::PWSTR(buffer.as_mut_ptr()),
            &mut length,
        );
        let _ = CloseHandle(process);
        found.ok()?;
        let path = String::from_utf16_lossy(&buffer[..length as usize]);
        Path::new(&path).file_stem().map(|s| s.to_string_lossy().into_owned())
    }
}

/// Every app with a sound session on any output device, playing ones first, then by name. Leaves
/// out system sounds and this program.
pub fn apps() -> Result<Vec<AudioApp>, String> {
    let _com = Com::init();
    let own = std::process::id();
    let list = || -> windows_core::Result<Vec<AudioApp>> {
        let mut found: Vec<AudioApp> = Vec::new();
        // SAFETY: COM calls on objects this function holds.
        unsafe {
            let devices = enumerator()?.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            for index in 0..devices.GetCount()? {
                let Ok(device) = devices.Item(index) else { continue };
                let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
                let Ok(sessions) = manager.GetSessionEnumerator() else { continue };
                for at in 0..sessions.GetCount().unwrap_or(0) {
                    let Ok(control) = sessions.GetSession(at) else { continue };
                    let Ok(control) = control.cast::<IAudioSessionControl2>() else { continue };
                    let pid = control.GetProcessId().unwrap_or(0);
                    if pid == 0 || pid == own {
                        continue;
                    }
                    let playing = control.GetState().is_ok_and(|s| s == AudioSessionStateActive);
                    if let Some(app) = found.iter_mut().find(|a| a.pid == pid) {
                        app.playing |= playing;
                        continue;
                    }
                    if let Some(name) = process_name(pid).filter(|n| !is_screen_reader(n)) {
                        found.push(AudioApp { pid, name, playing });
                    }
                }
            }
        }
        found.sort_by(|a, b| b.playing.cmp(&a.playing).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        Ok(found)
    };
    list().map_err(|e| describe(&e))
}
