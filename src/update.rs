//! Mises à jour via les releases GitHub : vérification, téléchargement, contrôle SHA-256,
//! remplacement de l'exe (renommer l'exe en cours est permis sous Windows) et relance.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::install;

const LATEST: &str = "https://api.github.com/repos/Convicts42/sillon/releases/latest";
const ASSET: &str = "sillon.exe";
const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);
const FIRST_CHECK: Duration = Duration::from_secs(15);

pub enum Cmd {
    Check,
    Download,
    SetAuto(bool),
}

pub enum Event {
    Checking,
    UpToDate,
    Available(String),
    Downloading(String),
    /// Nouvel exe vérifié, prêt à remplacer l'actuel.
    Ready { version: String, path: PathBuf },
    Failed(String),
}

struct Release {
    version: String,
    exe_url: String,
    sha_url: Option<String>,
}

pub fn current() -> &'static str {
    // Debug : SILLON_PRETEND_VERSION simule une version plus ancienne pour tester la mise à jour.
    #[cfg(debug_assertions)]
    {
        static PRETEND: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
        if let Some(v) = PRETEND.get_or_init(|| std::env::var("SILLON_PRETEND_VERSION").ok()) {
            return v.as_str();
        }
    }
    env!("CARGO_PKG_VERSION")
}

pub fn spawn(tx: Sender<Event>, auto: bool) -> Sender<Cmd> {
    let (ctx, crx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("update".into())
        .spawn(move || run(tx, crx, auto))
        .expect("thread mise à jour");
    ctx
}

fn run(tx: Sender<Event>, rx: Receiver<Cmd>, mut auto: bool) {
    let mut next_check = Instant::now() + FIRST_CHECK;
    let mut found: Option<Release> = None;
    loop {
        let wait = next_check.saturating_duration_since(Instant::now());
        let cmd = match rx.recv_timeout(wait) {
            Ok(c) => Some(c),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let manual = cmd.is_some();
        match cmd {
            Some(Cmd::SetAuto(a)) => {
                auto = a;
                continue;
            }
            Some(Cmd::Download) => {
                if found.is_none() {
                    found = check(&tx, true);
                }
                if let Some(r) = &found {
                    download(&tx, r);
                }
                continue;
            }
            Some(Cmd::Check) | None => {}
        }
        next_check = Instant::now() + CHECK_EVERY;
        found = check(&tx, manual);
        // La vérification automatique télécharge d'elle-même ; l'installation attend un moment calme.
        if let (Some(r), false, true) = (&found, manual, auto) {
            download(&tx, r);
        }
    }
}

fn check(tx: &Sender<Event>, verbose: bool) -> Option<Release> {
    if verbose {
        let _ = tx.send(Event::Checking);
    }
    match latest() {
        Ok(Some(r)) if newer(&r.version, current()) => {
            let _ = tx.send(Event::Available(r.version.clone()));
            Some(r)
        }
        Ok(_) => {
            let _ = tx.send(Event::UpToDate);
            None
        }
        Err(e) => {
            if verbose {
                let _ = tx.send(Event::Failed(e));
            }
            None
        }
    }
}

fn agent() -> String {
    format!("Sillon/{} (+https://github.com/Convicts42/sillon)", current())
}

fn latest() -> Result<Option<Release>, String> {
    let resp = ureq::get(LATEST)
        .header("User-Agent", agent().as_str())
        .header("Accept", "application/vnd.github+json")
        .call();
    let mut resp = match resp {
        Ok(r) => r,
        Err(ureq::Error::StatusCode(404)) => return Ok(None),
        Err(_) => return Err("GitHub injoignable".into()),
    };
    let v: Value = resp.body_mut().read_json().map_err(|_| "réponse GitHub illisible".to_string())?;
    let tag = v["tag_name"].as_str().unwrap_or("");
    let version = tag.trim_start_matches('v').to_string();
    let assets = v["assets"].as_array().cloned().unwrap_or_default();
    let url = |name: &str| {
        assets
            .iter()
            .find(|a| a["name"].as_str() == Some(name))
            .and_then(|a| a["browser_download_url"].as_str())
            .map(String::from)
    };
    let Some(exe_url) = url(ASSET) else { return Ok(None) };
    Ok(Some(Release { version, exe_url, sha_url: url(&format!("{ASSET}.sha256")) }))
}

fn parse(v: &str) -> (u64, u64, u64) {
    let mut it = v.split(['.', '-', '+']).map(|p| p.parse::<u64>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

pub fn newer(candidate: &str, current: &str) -> bool {
    parse(candidate) > parse(current)
}

fn download(tx: &Sender<Event>, r: &Release) {
    let _ = tx.send(Event::Downloading(r.version.clone()));
    match fetch_verified(r) {
        Ok(path) => {
            let _ = tx.send(Event::Ready { version: r.version.clone(), path });
        }
        Err(e) => {
            let _ = tx.send(Event::Failed(e));
        }
    }
}

fn fetch_verified(r: &Release) -> Result<PathBuf, String> {
    let get = |url: &str| -> Result<Vec<u8>, String> {
        let mut resp = ureq::get(url)
            .header("User-Agent", agent().as_str())
            .call()
            .map_err(|_| "téléchargement impossible".to_string())?;
        resp.body_mut()
            .with_config()
            .limit(128 * 1024 * 1024)
            .read_to_vec()
            .map_err(|_| "téléchargement interrompu".to_string())
    };
    let bytes = get(&r.exe_url)?;
    if bytes.len() < 1024 * 1024 || &bytes[..2] != b"MZ" {
        return Err("fichier téléchargé invalide".into());
    }
    let sha_url = r.sha_url.as_ref().ok_or("empreinte SHA-256 absente de la release")?;
    let expected = String::from_utf8_lossy(&get(sha_url)?)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_lowercase();
    let actual: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    if expected.len() != 64 || expected != actual {
        return Err("empreinte SHA-256 incorrecte, mise à jour refusée".into());
    }
    let dir = install::current_exe().parent().map(PathBuf::from).unwrap_or_default();
    let path = dir.join("sillon.new.exe");
    std::fs::write(&path, &bytes).map_err(|_| "écriture du nouvel exe impossible".to_string())?;
    Ok(path)
}

/// Remplace l'exe en cours par `new` puis lance la nouvelle version. L'appelant doit ensuite quitter.
pub fn apply(new: &PathBuf) -> Result<(), String> {
    let exe = install::current_exe();
    let dir = exe.parent().map(PathBuf::from).unwrap_or_default();
    let old = dir.join("sillon.old.exe");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&exe, &old).map_err(|_| "remplacement impossible".to_string())?;
    if std::fs::rename(new, &exe).is_err() {
        let _ = std::fs::rename(&old, &exe);
        return Err("remplacement impossible".into());
    }
    if install::spawn(&exe, &["--updated"]) {
        Ok(())
    } else {
        let _ = std::fs::rename(&exe, new);
        let _ = std::fs::rename(&old, &exe);
        Err("relance impossible".into())
    }
}

#[cfg(test)]
mod tests {
    use super::newer;

    #[test]
    fn compare() {
        assert!(newer("0.1.1", "0.1.0"));
        assert!(newer("0.2.0", "0.1.9"));
        assert!(newer("1.0.0", "0.99.99"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.0.9", "0.1.0"));
    }
}
