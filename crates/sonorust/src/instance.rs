//! Zorgt dat SonoRust maar een keer draait. Wie de app nog eens opent, krijgt het bestaande venster.

use std::{
    ffi::c_void,
    thread,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM},
        System::Threading::CreateMutexW,
        UI::WindowsAndMessaging::{
            EnumWindows, GetLastActivePopup, GetPropW, IsIconic, SW_RESTORE, SetForegroundWindow, SetPropW,
            ShowWindowAsync,
        },
    },
    core::{BOOL, PCWSTR, w},
};

/// Geldt per aangemelde Windows-sessie.
const LOCK: PCWSTR = w!(r"Local\SonoRust.Instance");
/// Hieraan is het hoofdvenster te herkennen. De titel kan ook van een map in de Verkenner zijn.
const MARK: PCWSTR = w!("SonoRust.MainWindow");
/// Zo lang wachten we op een andere SonoRust die nog opstart of juist afsluit.
const PATIENCE: Duration = Duration::from_secs(5);

/// Geeft `true` als dit de enige SonoRust is. Anders krijgt het venster van de andere de focus.
pub fn claim() -> bool {
    let start = Instant::now();
    loop {
        if lock() {
            return true;
        }
        if focus_other() || start.elapsed() > PATIENCE {
            return false;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// Maakt het hoofdvenster vindbaar voor een volgende start.
pub fn mark(window: *mut c_void) {
    // SAFETY: het venster is van dit proces, en de waarde is alleen een kenmerk en geen echte handle.
    let _ = unsafe { SetPropW(HWND(window), MARK, Some(HANDLE(std::ptr::dangling_mut()))) };
}

fn lock() -> bool {
    // SAFETY: gewone aanroepen; een handle die we niet houden wordt een keer gesloten.
    unsafe {
        match CreateMutexW(None, false, LOCK) {
            Ok(handle) if GetLastError() == ERROR_ALREADY_EXISTS => {
                let _ = CloseHandle(handle);
                false
            }
            // De handle blijft open tot het proces stopt. Zonder slot is starten beter dan niets doen.
            _ => true,
        }
    }
}

fn focus_other() -> bool {
    let mut found = HWND::default();
    // SAFETY: `found` bestaat tot EnumWindows klaar is; de andere aanroepen kunnen tegen een verdwenen venster.
    unsafe {
        // Een fout betekent hier ook dat het zoeken is gestopt omdat het venster gevonden is.
        let _ = EnumWindows(Some(find), LPARAM((&raw mut found) as isize));
        if found.is_invalid() {
            return false;
        }
        if IsIconic(found).as_bool() {
            let _ = ShowWindowAsync(found, SW_RESTORE);
        }
        // Staat er een dialoogvenster open, dan hoort de focus daar.
        let _ = SetForegroundWindow(GetLastActivePopup(found));
    }
    true
}

unsafe extern "system" fn find(window: HWND, found: LPARAM) -> BOOL {
    // SAFETY: `found` wijst naar de variabele in `focus_other`.
    unsafe {
        if GetPropW(window, MARK).is_invalid() {
            return true.into();
        }
        *(found.0 as *mut HWND) = window;
    }
    false.into()
}
