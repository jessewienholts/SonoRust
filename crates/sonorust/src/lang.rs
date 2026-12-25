//! De taal van de app: Nederlands als Windows in het Nederlands staat, en anders Engels.
//! Elke tekst staat in de code met beide talen naast elkaar.

use std::sync::OnceLock;

/// Kiest tussen de Nederlandse en de Engelse tekst.
macro_rules! t {
    ($nl:literal, $en:literal $(,)?) => {
        if $crate::lang::dutch() { $nl } else { $en }
    };
}

/// Als `t!`, maar dan met waarden erin zoals bij `format!`.
macro_rules! tf {
    ($nl:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $crate::lang::dutch() { format!($nl $(, $arg)*) } else { format!($en $(, $arg)*) }
    };
}

pub(crate) use {t, tf};

pub fn dutch() -> bool {
    static DUTCH: OnceLock<bool> = OnceLock::new();
    // De tests vergelijken met de Nederlandse teksten, op elke pc.
    *DUTCH.get_or_init(|| cfg!(test) || is_dutch(std::env::var("SONORUST_LANG").ok().as_deref(), system()))
}

/// De weergavetaal van Windows.
fn system() -> u16 {
    // SAFETY: de aanroep heeft geen invoer en geeft alleen een getal terug.
    unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() }
}

/// `asked` gaat voor, bijvoorbeeld `nl` of `en`.
fn is_dutch(asked: Option<&str>, system: u16) -> bool {
    match asked.map(str::trim).filter(|a| !a.is_empty()) {
        Some(asked) => asked.get(..2).is_some_and(|a| a.eq_ignore_ascii_case("nl")),
        // De onderste tien bits zijn de taal, zonder het land.
        None => system & 0x3FF == 0x13,
    }
}

/// Welke taal we aan een dienst vragen.
pub fn accept() -> &'static str {
    t!("nl-NL,nl;q=0.9,en;q=0.5", "en-US,en;q=0.9")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_windows_unless_asked() {
        // Nederland, België, Verenigde Staten, Duitsland.
        assert_eq!([0x0413, 0x0813, 0x0409, 0x0407].map(|id| is_dutch(None, id)), [true, true, false, false]);
        assert!(is_dutch(Some("NL-be"), 0x0409));
        assert!(!is_dutch(Some("en"), 0x0413));
        assert!(is_dutch(Some(""), 0x0413));
    }
}
