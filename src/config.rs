//! Réglages et jetons Spotify, rangés dans %APPDATA%\Sillon.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone)]
pub struct Config {
    #[serde(default = "yes")]
    pub auto_update: bool,
    /// Client ID d'une app Spotify personnelle ; vide = app Sillon intégrée.
    #[serde(default)]
    pub client_id: String,
}

impl Default for Config {
    fn default() -> Self {
        Self { auto_update: true, client_id: String::new() }
    }
}

fn yes() -> bool {
    true
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    /// Secondes Unix.
    pub expires_at: u64,
}

pub fn dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Sillon")
}

fn read<T: for<'de> Deserialize<'de>>(name: &str) -> Option<T> {
    let text = std::fs::read_to_string(dir().join(name)).ok()?;
    serde_json::from_str(&text).ok()
}

fn write<T: Serialize>(name: &str, value: &T) {
    let d = dir();
    let _ = std::fs::create_dir_all(&d);
    if let Ok(text) = serde_json::to_string_pretty(value) {
        let _ = std::fs::write(d.join(name), text);
    }
}

pub fn load() -> Config {
    read("config.json").unwrap_or_default()
}

pub fn save(c: &Config) {
    write("config.json", c)
}

pub fn load_tokens() -> Option<Tokens> {
    read("tokens.json")
}

pub fn save_tokens(t: &Tokens) {
    write("tokens.json", t)
}

pub fn clear_tokens() {
    let _ = std::fs::remove_file(dir().join("tokens.json"));
}
