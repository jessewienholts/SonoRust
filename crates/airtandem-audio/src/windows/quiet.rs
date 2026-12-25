//! Keeps apps from being heard on this computer while they're captured.
//!
//! Added for SonoRust; not part of AirTandem.
//!
//! Capturing hears an app after its volume in the Windows mixer, so muting it would silence the
//! capture too. Instead its volume is turned down by a fixed factor that makes it inaudible, and
//! the capture is turned up by the same factor. The samples are floating point, so nothing is lost.
//!
//! Windows remembers an app's volume. One at or below [`QUIET`] can only have come from here, as
//! the mixer works in whole percents, so it says by itself what to go back to. That lets [`heal`]
//! repair what a crash left behind.

use std::{
    collections::HashMap,
    sync::mpsc::{self, RecvTimeoutError},
    thread::{self, JoinHandle},
    time::Duration,
};

use windows::Win32::{
    Foundation::{CloseHandle, HANDLE},
    Media::Audio::{DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2, ISimpleAudioVolume, eRender},
    System::{
        Com::CLSCTX_ALL,
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
        },
        Threading::{CreateMutexW, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE},
    },
};
use windows_core::{Interface, PCWSTR, w};

use super::{Com, devices::enumerator};
use crate::format::{CHANNELS, SAMPLE_RATE};

/// How much an app is turned down: 70 dB.
const QUIET: f32 = 0.000_3;
/// Leaves room for rounding.
const QUIET_MAX: f32 = QUIET * 1.01;
/// Sound over full scale happens, but not by this much, so then something wasn't turned down.
const TOO_LOUD: f32 = QUIET * 1.5;
const LOOK_EVERY: Duration = Duration::from_millis(150);
/// Exists while a program of ours keeps something quiet.
const BUSY: PCWSTR = w!("Local\\SonoRust-stil");

/// Which apps to keep quiet: the same ones that are captured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// A process and what it started.
    Tree(u32),
    /// Everything but a process and what it started, and this program.
    AllBut(u32),
}

pub(crate) fn is_screen_reader(name: &str) -> bool {
    let name = name.to_lowercase();
    name.starts_with("nvda") || matches!(name.as_str(), "narrator" | "jfw")
}

/// Every process, as its parent and its name.
fn processes() -> HashMap<u32, (u32, String)> {
    let mut found = HashMap::new();
    // SAFETY: the entry has its size set, and the snapshot is closed once.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return found;
        };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let length = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..length]);
            found.insert(entry.th32ProcessID, (entry.th32ParentProcessID, name));
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    found
}

/// The process of the running screen reader.
pub fn screen_reader() -> Option<u32> {
    let all = processes();
    let is_reader = |pid: &u32| all.get(pid).is_some_and(|(_, n)| is_screen_reader(n.trim_end_matches(".exe")));
    // The one that started the others, so the whole tree is left out.
    all.keys().copied().filter(|pid| is_reader(pid)).find(|pid| !is_reader(&all[pid].0))
}

fn within(all: &HashMap<u32, (u32, String)>, mut pid: u32, root: u32) -> bool {
    // Parents can be reused numbers and so go in circles.
    for _ in 0..32 {
        if pid == root {
            return true;
        }
        match all.get(&pid) {
            Some((parent, _)) if *parent != 0 => pid = *parent,
            _ => return false,
        }
    }
    false
}

fn covers(scope: Scope, all: &HashMap<u32, (u32, String)>, pid: u32) -> bool {
    match scope {
        Scope::Tree(root) => within(all, pid, root),
        Scope::AllBut(root) => pid != std::process::id() && !within(all, pid, root),
    }
}

/// The process and volume of every session on every output device.
fn sessions() -> windows_core::Result<Vec<(u32, String, ISimpleAudioVolume)>> {
    let mut found = Vec::new();
    // SAFETY: COM calls on objects this function holds; the name is freed by its owner.
    unsafe {
        let devices = enumerator()?.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for index in 0..devices.GetCount()? {
            let Ok(device) = devices.Item(index) else { continue };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
            let Ok(list) = manager.GetSessionEnumerator() else { continue };
            for at in 0..list.GetCount().unwrap_or(0) {
                let Ok(control) = list.GetSession(at).and_then(|c| c.cast::<IAudioSessionControl2>()) else {
                    continue;
                };
                let Ok(volume) = control.cast::<ISimpleAudioVolume>() else { continue };
                let name = control.GetSessionInstanceIdentifier().map(|name| {
                    let text = name.to_string().unwrap_or_default();
                    windows::Win32::System::Com::CoTaskMemFree(Some(name.0.cast()));
                    text
                });
                found.push((control.GetProcessId().unwrap_or(0), name.unwrap_or_default(), volume));
            }
        }
    }
    Ok(found)
}

fn lowered(volume: f32) -> Option<f32> {
    (volume > QUIET_MAX).then_some(volume * QUIET)
}

/// What a volume was before it was lowered, or `None` if it isn't.
fn raised(volume: f32) -> Option<f32> {
    (volume > 0.0 && volume <= QUIET_MAX).then(|| ((volume / QUIET * 1000.0).round() / 1000.0).clamp(0.0, 1.0))
}

fn change(volume: &ISimpleAudioVolume, to: fn(f32) -> Option<f32>) {
    // SAFETY: plain COM calls on a session we hold.
    unsafe {
        if let Some(new) = volume.GetMasterVolume().ok().and_then(to) {
            let _ = volume.SetMasterVolume(new, std::ptr::null());
        }
    }
}

/// Keeps apps quiet on this computer until dropped, and then gives them back their volume.
pub struct Quiet {
    stop: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Quiet {
    /// Returns once the apps are quiet.
    pub fn start(scope: Scope) -> Self {
        let (stop, stopped) = mpsc::channel::<()>();
        let (ready, is_ready) = mpsc::channel::<()>();
        let thread = thread::Builder::new().name("quiet".into()).spawn(move || {
            let _com = Com::init();
            // SAFETY: closed below, on this thread.
            let busy: Option<HANDLE> = unsafe { CreateMutexW(None, false, BUSY).ok() };
            // Held even after an app closes, as its volume is remembered for next time.
            let mut held: HashMap<String, ISimpleAudioVolume> = HashMap::new();
            let mut known: HashMap<u32, bool> = HashMap::new();
            loop {
                let all = sessions().unwrap_or_default();
                if all.iter().any(|(pid, ..)| !known.contains_key(pid)) {
                    let processes = processes();
                    known = all.iter().map(|(pid, ..)| (*pid, covers(scope, &processes, *pid))).collect();
                }
                for (pid, name, volume) in all {
                    if known.get(&pid) == Some(&true) {
                        change(&volume, lowered);
                        held.insert(name, volume);
                    }
                }
                let _ = ready.send(());
                if stopped.recv_timeout(LOOK_EVERY) != Err(RecvTimeoutError::Timeout) {
                    break;
                }
            }
            for volume in held.values() {
                change(volume, raised);
            }
            if let Some(busy) = busy {
                // SAFETY: ours, and still open.
                let _ = unsafe { CloseHandle(busy) };
            }
        });
        let _ = is_ready.recv_timeout(Duration::from_secs(3));
        Self { stop: Some(stop), thread: thread.ok() }
    }
}

impl Drop for Quiet {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Gives back the volume of apps that were left quiet, such as after a crash. Does nothing while
/// a program of ours is keeping something quiet.
pub fn heal() {
    // SAFETY: the handle is closed at once.
    unsafe {
        if let Ok(busy) = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, BUSY) {
            let _ = CloseHandle(busy);
            return;
        }
    }
    let _com = Com::init();
    for (_, _, volume) in sessions().unwrap_or_default() {
        change(&volume, raised);
    }
}

/// Turns captured sound back up. What wasn't turned down passes as it is, so a sound that starts
/// before it could be turned down never comes out many times too loud.
pub(crate) struct Booster {
    /// Frames to pass unchanged after something was too loud.
    hold: usize,
}

impl Booster {
    const HOLD: usize = SAMPLE_RATE as usize * 3 / 10;

    pub(crate) fn new() -> Self {
        Self { hold: Self::HOLD }
    }

    pub(crate) fn apply(&mut self, samples: &mut [f32]) {
        if samples.iter().any(|s| s.abs() > TOO_LOUD) {
            self.hold = Self::HOLD;
        } else if self.hold > 0 {
            self.hold = self.hold.saturating_sub(samples.len() / CHANNELS);
        } else {
            for sample in samples {
                *sample = (*sample / QUIET).clamp(-1.0, 1.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volumes_go_down_and_back() {
        for volume in [1.0, 0.5, 0.01] {
            let low = lowered(volume).unwrap();
            assert!(lowered(low).is_none(), "lowered twice");
            assert!((raised(low).unwrap() - volume).abs() < 0.001);
        }
        assert!(raised(0.01).is_none() && raised(0.0).is_none() && lowered(0.0).is_none());
    }

    #[test]
    fn boosts_only_what_was_turned_down() {
        let mut booster = Booster::new();
        let quiet = || vec![0.5 * QUIET; SAMPLE_RATE as usize];
        booster.apply(&mut quiet());
        let mut samples = quiet();
        booster.apply(&mut samples);
        assert!((samples[0] - 0.5).abs() < 0.001);
        // Something loud passes as it is, and what comes right after isn't boosted yet.
        let mut loud = vec![0.4; 100];
        booster.apply(&mut loud);
        assert!((loud[0] - 0.4).abs() < f32::EPSILON);
        let mut after = vec![0.5 * QUIET; 100];
        booster.apply(&mut after);
        assert!(after[0] < 0.001);
    }

    #[test]
    fn finds_what_a_process_started() {
        let all =
            HashMap::from([(5, (1, "a".into())), (6, (5, "b".into())), (7, (6, "c".into())), (8, (8, "d".into()))]);
        assert!(covers(Scope::Tree(5), &all, 7) && !covers(Scope::Tree(6), &all, 5) && !within(&all, 8, 5));
        assert!(!covers(Scope::AllBut(5), &all, 7) && covers(Scope::AllBut(5), &all, 0));
    }

    /// Needs `TONE`, the process of a tone that plays. Prints how loud the capture is.
    #[test]
    #[ignore = "makes sound"]
    fn a_quiet_app_is_captured_as_loud_as_before() {
        use crate::{
            Hub,
            windows::{Capture, Source},
        };
        let _com = Com::init();
        let pid: u32 = std::env::var("TONE").unwrap().parse().unwrap();
        let volume = || {
            let all = sessions().unwrap();
            all.iter().filter(|s| s.0 == pid).map(|s| unsafe { s.2.GetMasterVolume().unwrap() }).collect::<Vec<_>>()
        };
        let peak = |quiet: bool| {
            let hub = Hub::new();
            let mut tap = hub.tap(0);
            let _capture = Capture::start(Source::App { pid }, quiet, hub.clone()).unwrap();
            thread::sleep(Duration::from_millis(1000));
            tap.trim_to(0);
            thread::sleep(Duration::from_millis(400));
            let mut out = vec![0.0; 40_000];
            let n = tap.take(&mut out);
            out[..n].iter().fold(0f32, |a, b| a.max(b.abs()))
        };
        println!("gewoon: volume {:?}, piek {:.5}", volume(), peak(false));
        let quiet = Quiet::start(Scope::Tree(pid));
        println!("stil: volume {:?}, piek {:.5}", volume(), peak(true));
        drop(quiet);
        println!("daarna: volume {:?}", volume());
        for v in sessions().unwrap().iter().filter(|s| s.0 == pid) {
            change(&v.2, lowered);
        }
        println!("na een crash: volume {:?}", volume());
        heal();
        println!("hersteld: volume {:?}, schermlezer gevonden {}", volume(), screen_reader().is_some());
    }

    /// Needs `TONE_SCRIPT`, a script that plays a tone.
    #[test]
    #[ignore = "makes sound"]
    fn an_app_that_closed_while_quiet_is_heard_again() {
        let _com = Com::init();
        let script = std::env::var("TONE_SCRIPT").unwrap();
        let tone = || {
            let mut start = std::process::Command::new("powershell");
            let child = start.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", &script]).spawn().unwrap();
            thread::sleep(Duration::from_secs(4));
            child
        };
        let volume = |pid: u32| {
            let all = sessions().unwrap();
            all.iter().filter(|s| s.0 == pid).map(|s| unsafe { s.2.GetMasterVolume().unwrap() }).collect::<Vec<_>>()
        };
        let mut first = tone();
        let quiet = Quiet::start(Scope::Tree(first.id()));
        println!("stil: volume {:?}", volume(first.id()));
        first.kill().unwrap();
        first.wait().unwrap();
        thread::sleep(Duration::from_secs(2));
        drop(quiet);
        let mut second = tone();
        println!("opnieuw geopend: volume {:?}", volume(second.id()));
        heal();
        println!("na herstel: volume {:?}", volume(second.id()));
        let start = std::time::Instant::now();
        for _ in 0..20 {
            sessions().unwrap();
        }
        println!("volume opvragen kost {:?}", start.elapsed() / 20);
        second.kill().unwrap();
        second.wait().unwrap();
    }
}
