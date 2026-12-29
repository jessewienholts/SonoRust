//! Houdt SonoRust bij via GitHub Releases. Zonder een ja van de gebruiker wordt er niets gedownload.

use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
    time::Duration,
};

use crate::{lang::t, protect, services};

const LATEST: &str = "https://api.github.com/repos/jessewienholts/SonoRust/releases/latest";
/// Alleen een download van dit project telt.
const DOWNLOADS: &str = "https://github.com/jessewienholts/SonoRust/releases/download/";
const FILE: &str = "SonoRust.exe";
/// Groter wordt de app niet. Zo loopt een verkeerd bestand niet uit de hand.
const LIMIT: u64 = 100_000_000;

/// Wat er na het afsluiten gestart moet worden.
static NEXT: OnceLock<PathBuf> = OnceLock::new();

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    url: String,
    /// De SHA-256 die GitHub van het bestand geeft, als hexadecimale tekst.
    hash: String,
}

/// Zoekt een nieuwere versie. Zonder internet of bij een onverwacht antwoord is er gewoon niets nieuws.
pub fn check() -> Option<Release> {
    // Tijdens het ontwikkelen moet een eigen build niet worden vervangen.
    if cfg!(debug_assertions) {
        return None;
    }
    let mut answer = services::plain_get(LATEST, Duration::from_secs(20)).ok()?;
    let text = answer.body_mut().read_to_string().ok()?;
    newer(&text, env!("CARGO_PKG_VERSION"))
}

fn newer(answer: &str, current: &str) -> Option<Release> {
    let release: serde_json::Value = serde_json::from_str(answer).ok()?;
    let version = release["tag_name"].as_str()?.trim_start_matches('v');
    if numbers(version)? <= numbers(current)? {
        return None;
    }
    let file = release["assets"].as_array()?.iter().find(|a| a["name"] == FILE)?;
    let url = file["browser_download_url"].as_str().filter(|u| u.starts_with(DOWNLOADS))?;
    let hash = file["digest"].as_str()?.strip_prefix("sha256:").filter(|h| h.len() == 64)?;
    Some(Release { version: version.to_owned(), url: url.to_owned(), hash: hash.to_lowercase() })
}

fn numbers(version: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> = version.split('.').map(str::parse).collect::<Result<_, _>>().ok()?;
    parts.try_into().ok()
}

/// Downloadt de nieuwe versie, controleert hem en zet hem op de plek van deze. Daarna moet de app opnieuw starten.
pub fn install(release: &Release) -> Result<(), String> {
    let unreachable = || t!("de download is afgebroken", "the download was interrupted").to_owned();
    let mut answer =
        services::plain_get(&release.url, Duration::from_secs(600)).ok().filter(|a| a.status().is_success());
    let answer = answer.as_mut().ok_or_else(unreachable)?;
    let data = answer.body_mut().with_config().limit(LIMIT).read_to_vec().map_err(|_| unreachable())?;
    if protect::sha256(&data).as_deref() != Some(release.hash.as_str()) {
        return Err(t!("het gedownloade bestand klopt niet", "the downloaded file isn't right").into());
    }
    let app = std::env::current_exe().ok();
    let done = app.as_ref().is_some_and(|app| replace(app, &data).is_ok());
    let app = app.filter(|_| done).ok_or_else(|| {
        t!(
            "SonoRust mag niet schrijven in de map waarin het staat",
            "SonoRust isn't allowed to write in the folder it is in"
        )
        .to_owned()
    })?;
    let _ = NEXT.set(app);
    Ok(())
}

/// `app` met iets achter de naam, in dezelfde map.
fn beside(app: &Path, ending: &str) -> PathBuf {
    let mut name = OsString::from(app);
    name.push(ending);
    name.into()
}

/// Een draaiend programma kan niet worden overschreven, maar wel een andere naam krijgen.
fn replace(app: &Path, data: &[u8]) -> std::io::Result<()> {
    let (fresh, old) = (beside(app, ".nieuw"), beside(app, ".oud"));
    let result = fs::write(&fresh, data).and_then(|()| fs::rename(app, &old)).and_then(|()| {
        // Lukt het laatste niet, dan komt de oude versie terug.
        fs::rename(&fresh, app).inspect_err(|_| {
            let _ = fs::rename(&old, app);
        })
    });
    if result.is_err() {
        let _ = fs::remove_file(&fresh);
    }
    result
}

/// Ruimt de vorige versie op die na het bijwerken is blijven staan.
pub fn clean() {
    if let Ok(app) = std::env::current_exe() {
        let _ = fs::remove_file(beside(&app, ".oud"));
    }
}

/// Start de nieuwe versie, als die net is geplaatst. Die wacht zelf tot deze helemaal is afgesloten.
pub fn restart() {
    if let Some(app) = NEXT.get()
        && let Err(error) = Command::new(app).spawn()
    {
        tracing::warn!(%error, "couldn't start the new version");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(tag: &str, url: &str, digest: &str) -> String {
        serde_json::json!({"tag_name": tag, "assets": [
            {"name": "AirTandem-MIT.txt", "browser_download_url": "x"},
            {"name": FILE, "browser_download_url": url, "digest": digest},
        ]})
        .to_string()
    }

    #[test]
    fn only_a_newer_version_with_a_checksum_counts() {
        let url = format!("{DOWNLOADS}v0.10.0/SonoRust.exe");
        let digest = format!("sha256:{}", "AB".repeat(32));
        let good = answer("v0.10.0", &url, &digest);
        let found = newer(&good, "0.9.1").unwrap();
        assert_eq!((found.version.as_str(), found.hash), ("0.10.0", "ab".repeat(32)));
        assert_eq!(newer(&good, "0.10.0"), None);
        assert_eq!(newer(&good, "1.0.0"), None);
        assert_eq!(newer(&answer("v0.10.0", &url, ""), "0.9.1"), None);
        assert_eq!(newer(&answer("v0.10.0", "https://example.com/SonoRust.exe", &digest), "0.9.1"), None);
        assert_eq!(newer(&answer("proef", &url, &digest), "0.9.1"), None);
        assert_eq!(newer("geen json", "0.9.1"), None);
    }

    #[test]
    fn replacing_keeps_the_old_one_until_the_next_start() {
        let folder = std::env::temp_dir().join(format!("sonorust-proef-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let app = folder.join("app.exe");
        fs::write(&app, "oud").unwrap();
        replace(&app, b"nieuw").unwrap();
        assert_eq!(fs::read(&app).unwrap(), b"nieuw");
        assert_eq!(fs::read(beside(&app, ".oud")).unwrap(), b"oud");
        assert!(!beside(&app, ".nieuw").exists());
        fs::remove_dir_all(&folder).unwrap();
    }

    /// Haalt de laatste release echt op, controleert het controlegetal en plaatst hem in een tijdelijke map.
    #[test]
    #[ignore = "heeft internet nodig"]
    fn the_real_release_can_be_downloaded() {
        let mut answer = services::plain_get(LATEST, Duration::from_secs(20)).unwrap();
        let release = newer(&answer.body_mut().read_to_string().unwrap(), "0.0.1").unwrap();
        println!("{release:?}");
        let mut file = services::plain_get(&release.url, Duration::from_secs(600)).unwrap();
        let data = file.body_mut().with_config().limit(LIMIT).read_to_vec().unwrap();
        assert_eq!(protect::sha256(&data).unwrap(), release.hash);
    }
}
