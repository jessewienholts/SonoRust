//! Versleutelt inloggegevens met de gegevensbeveiliging van Windows, zodat alleen dit
//! Windows-account op deze pc ze kan lezen. Overgenomen uit AirTandem (MIT).
//! Ook de verpakking waarin een speaker accountgegevens aanneemt staat hier.

use base64::{Engine, prelude::BASE64_STANDARD};
use windows::Win32::{
    Foundation::{HLOCAL, LocalFree},
    Security::Cryptography::{
        BCRYPT_AES_CBC_ALG_HANDLE, BCRYPT_ALG_HANDLE, BCRYPT_BLOCK_PADDING, BCRYPT_KEY_HANDLE, BCRYPT_MD5_ALG_HANDLE,
        BCRYPT_SHA256_ALG_HANDLE, BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptDestroyKey, BCryptEncrypt, BCryptGenRandom,
        BCryptGenerateSymmetricKey, BCryptHash, CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
        CryptUnprotectData,
    },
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

fn hash<const N: usize>(kind: BCRYPT_ALG_HANDLE, data: &[u8]) -> Option<[u8; N]> {
    let mut result = [0; N];
    // SAFETY: beide buffers bestaan tijdens de aanroep, en `N` is de lengte van dit soort hash.
    unsafe { BCryptHash(kind, None, data, &mut result) }.ok().ok()?;
    Some(result)
}

/// De SHA-256 als hexadecimale tekst.
pub fn sha256(data: &[u8]) -> Option<String> {
    let result: [u8; 32] = hash(BCRYPT_SHA256_ALG_HANDLE, data)?;
    Some(result.iter().map(|b| format!("{b:02x}")).collect())
}

/// Hoort bij de verpakking van Sonos en is overal gelijk.
const SALT: [u8; 16] = [0x1a, 0x01, 0xa7, 0x31, 0xc9, 0x6e, 0x9e, 0xbd, 0xe8, 0x47, 0x51, 0x82, 0xb2, 0x74, 0xb7, 0x0e];

/// Verpakt een accountgegeven zoals een speaker het aanneemt: AES-128-CBC, met een sleutel die uit het
/// nummer van het huishouden volgt. In gewone tekst weigert de speaker het.
pub fn wrap(text: &str, household: &str) -> Option<String> {
    let mut start = [0; 16];
    // SAFETY: de buffer bestaat tijdens de aanroep.
    unsafe { BCryptGenRandom(None, &mut start, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok().ok()?;
    wrap_from(text, household, start)
}

fn wrap_from(text: &str, household: &str, start: [u8; 16]) -> Option<String> {
    let md5 = |data: &[u8]| hash::<16>(BCRYPT_MD5_ALG_HANDLE, data);
    let shared = md5(&[household.as_bytes(), &SALT].concat())?;
    let secret = md5(&[start, shared].concat())?;
    let check = md5(text.as_bytes())?;
    let plain = [text.as_bytes(), &check[..4]].concat();
    // Er komt altijd opvulling bij, tot een veelvoud van zestien.
    let mut sealed = vec![0; (plain.len() / 16 + 1) * 16];
    let (mut key, mut size, mut chain) = (BCRYPT_KEY_HANDLE::default(), 0, start);
    // SAFETY: alle buffers bestaan tijdens de aanroepen, en de sleutel wordt een keer vrijgegeven.
    let done = unsafe {
        BCryptGenerateSymmetricKey(BCRYPT_AES_CBC_ALG_HANDLE, &mut key, None, &secret, 0).ok().ok()?;
        let done = BCryptEncrypt(
            key,
            Some(&plain),
            None,
            Some(&mut chain),
            Some(&mut sealed),
            &mut size,
            BCRYPT_BLOCK_PADDING,
        );
        let _ = BCryptDestroyKey(key);
        done
    };
    done.ok().ok()?;
    sealed.truncate(size as usize);
    Some(format!("2:{}", BASE64_STANDARD.encode([&start[..], &sealed].concat())))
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

    #[test]
    fn hashes_and_wrapping_match_other_implementations() {
        assert_eq!(sha256(b"abc").unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        // Berekend met OpenSSL.
        assert_eq!(
            wrap_from("geheim é", "Sonos_x", [7; 16]).unwrap(),
            "2:BwcHBwcHBwcHBwcHBwcHB32fgKiD5dOWr18GzMS9g/U="
        );
        // Precies een blok, dus met een heel blok opvulling.
        assert_eq!(wrap_from("123456789012", "h", [0; 16]).unwrap().len(), 2 + 64);
        assert_ne!(wrap("a", "h"), wrap("a", "h"));
    }
}
