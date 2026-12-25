//! Versleutelt inloggegevens met de gegevensbeveiliging van Windows, zodat alleen dit
//! Windows-account op deze pc ze kan lezen. Overgenomen uit AirTandem (MIT).

use windows::Win32::{
    Foundation::{HLOCAL, LocalFree},
    Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData},
};

fn transform(data: &[u8], encrypt: bool) -> Option<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: u32::try_from(data.len()).ok()?, pbData: data.as_ptr().cast_mut() };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: de invoer blijft bestaan tijdens de aanroep; de uitvoer wordt gekopieerd en een keer vrijgegeven.
    unsafe {
        let done = if encrypt {
            let name = windows::core::w!("SonoRust");
            CryptProtectData(&input, name, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        };
        done.ok()?;
        let result = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
        Some(result)
    }
}

pub fn seal(text: &str) -> Option<Vec<u8>> {
    transform(text.as_bytes(), true)
}

pub fn open(data: &[u8]) -> Option<String> {
    String::from_utf8(transform(data, false)?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_round_trips_and_is_not_plain() {
        let sealed = seal("geheim é").unwrap();
        assert!(!sealed.windows(6).any(|w| w == b"geheim"));
        assert_eq!(open(&sealed).as_deref(), Some("geheim é"));
        assert_eq!(open(b"onzin"), None);
    }
}
