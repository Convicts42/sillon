//! API Web Spotify : connexion OAuth (PKCE, sans secret), file d'attente, appareils,
//! recherche, titres likés. Tourne dans son propre thread ; tout est bloquant ici.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use slint::{Rgba8Pixel, SharedPixelBuffer};

use crate::config::{self, Tokens};
use crate::{accent, win};

/// Client ID de l'app Spotify « Sillon » : public par nature avec PKCE, il n'y a aucun secret.
/// Au niveau « Personal » de Spotify, elle n'accepte que quelques comptes : chacun peut donc
/// renseigner le Client ID de sa propre app dans les réglages.
const BUILT_IN_CLIENT_ID: &str = "2d13de773c4642afbdd7dd1183089879";
/// La variable SILLON_SPOTIFY_CLIENT_ID, à la compilation, remplace l'app intégrée.
const DEFAULT_CLIENT_ID: &str = match option_env!("SILLON_SPOTIFY_CLIENT_ID") {
    Some(id) if !id.is_empty() => id,
    _ => BUILT_IN_CLIENT_ID,
};
pub const DASHBOARD: &str = "https://developer.spotify.com/dashboard";
pub const REDIRECT: &str = "http://127.0.0.1:8898/callback";
const SCOPES: &str = "user-read-playback-state user-modify-playback-state user-read-currently-playing \
                      user-library-read user-library-modify user-read-recently-played";
/// Le statut « liké » est revérifié au plus toutes les 15 s (il peut changer depuis Spotify).
const LIKE_RECHECK: Duration = Duration::from_secs(15);

/// Un Client ID Spotify : 32 caractères hexadécimaux.
pub fn valid_client_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn effective(custom: &str) -> String {
    if valid_client_id(custom) { custom.to_lowercase() } else { DEFAULT_CLIENT_ID.to_string() }
}
const API: &str = "https://api.spotify.com/v1";
const TOKEN_URL: &str = "https://accounts.spotify.com/api/token";

pub enum Cmd {
    /// Client ID d'une app Spotify personnelle ; vide pour revenir à l'app intégrée.
    SetClientId(String),
    Connect,
    Disconnect,
    Poll,
    Queue,
    Devices,
    Search(String),
    PlayUri(String),
    QueueUri(String, String),
    Transfer(String),
    SkipForward(u32),
    ToggleLike,
    Shuffle(bool),
    Repeat(bool),
    Volume(u8),
}

pub struct Track {
    pub title: String,
    pub artist: String,
    pub duration_ms: u64,
    pub uri: String,
    pub cover: Option<SharedPixelBuffer<Rgba8Pixel>>,
}

pub struct Device {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub sub: String,
    pub active: bool,
}

pub struct PlayerInfo {
    pub device_name: String,
    pub is_local: bool,
    pub is_playing: bool,
    pub progress_ms: u64,
    pub duration_ms: u64,
    pub shuffle: bool,
    pub repeat: bool,
    pub volume: Option<u8>,
    pub can_prev: bool,
    pub can_next: bool,
    pub can_shuffle: bool,
    pub can_repeat: bool,
}

pub enum Event {
    Account { connected: bool, text: String },
    Player(Option<PlayerInfo>),
    Liked(bool),
    Queue { source: String, items: Vec<Track> },
    Devices(Vec<Device>),
    Results { title: String, items: Vec<Track> },
    Toast(String),
}

pub fn spawn(tx: Sender<Event>, custom_client_id: String) -> Sender<Cmd> {
    let (ctx, crx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("spotify".into())
        .spawn(move || {
            let mut w = Worker {
                custom: valid_client_id(&custom_client_id),
                client_id: effective(&custom_client_id),
                tokens: None,
                tx,
                images: HashMap::new(),
                contexts: HashMap::new(),
                context_uri: String::new(),
                track_id: String::new(),
                track_uri: String::new(),
                liked: false,
                liked_at: None,
                computer: std::env::var("COMPUTERNAME").unwrap_or_default(),
            };
            w.run(crx)
        })
        .expect("thread spotify");
    ctx
}

enum ApiError {
    Status(u16),
    Net,
    NoAuth,
}

struct Worker {
    client_id: String,
    custom: bool,
    tokens: Option<Tokens>,
    tx: Sender<Event>,
    images: HashMap<String, SharedPixelBuffer<Rgba8Pixel>>,
    contexts: HashMap<String, String>,
    context_uri: String,
    track_id: String,
    track_uri: String,
    liked: bool,
    liked_at: Option<Instant>,
    computer: String,
}

impl Worker {
    fn run(&mut self, rx: Receiver<Cmd>) {
        self.tokens = config::load_tokens();
        if self.tokens.is_some() {
            self.announce();
            self.poll();
        } else {
            self.account(false, "Non connecté");
        }
        loop {
            let cmd = match rx.recv_timeout(Duration::from_secs(4)) {
                Ok(c) => c,
                Err(RecvTimeoutError::Timeout) => {
                    if self.tokens.is_some() {
                        self.poll();
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            };
            self.handle(cmd, &rx);
        }
    }

    fn handle(&mut self, cmd: Cmd, rx: &Receiver<Cmd>) {
        match cmd {
            Cmd::SetClientId(id) => {
                let next = effective(&id);
                self.custom = valid_client_id(&id);
                if next != self.client_id {
                    // Les jetons sont liés à l'app qui les a délivrés.
                    self.client_id = next;
                    self.tokens = None;
                    config::clear_tokens();
                    self.account(false, "App Spotify changée : connecte-toi.");
                    self.send(Event::Player(None));
                }
            }
            Cmd::Connect => self.connect(),
            Cmd::Disconnect => {
                self.tokens = None;
                config::clear_tokens();
                self.account(false, "Non connecté");
                self.send(Event::Player(None));
            }
            _ if self.tokens.is_none() => {}
            Cmd::Poll => self.poll(),
            Cmd::Queue => self.queue(),
            Cmd::Devices => self.devices(),
            Cmd::Search(mut q) => {
                // Anti-rebond : on attend que la frappe se calme.
                let mut later = Vec::new();
                loop {
                    match rx.recv_timeout(Duration::from_millis(250)) {
                        Ok(Cmd::Search(n)) => q = n,
                        Ok(other) => {
                            later.push(other);
                            break;
                        }
                        Err(_) => break,
                    }
                }
                self.search(&q);
                for c in later {
                    self.handle(c, rx);
                }
            }
            Cmd::PlayUri(uri) => {
                if self.act("PUT", "/me/player/play", Some(json!({ "uris": [uri] }))) {
                    std::thread::sleep(Duration::from_millis(300));
                    self.poll();
                }
            }
            Cmd::QueueUri(uri, title) => {
                let path = format!("/me/player/queue?uri={}", urlencoding::encode(&uri));
                if self.act("POST", &path, None) {
                    self.toast(format!("« {title} » ajouté à la file"));
                }
            }
            Cmd::Transfer(id) => {
                if self.act("PUT", "/me/player", Some(json!({ "device_ids": [id], "play": true }))) {
                    std::thread::sleep(Duration::from_millis(600));
                    self.devices();
                    self.poll();
                }
            }
            Cmd::SkipForward(n) => {
                for _ in 0..n.min(20) {
                    if !self.act("POST", "/me/player/next", None) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(150));
                }
                std::thread::sleep(Duration::from_millis(300));
                self.poll();
                self.queue();
            }
            Cmd::ToggleLike => self.toggle_like(),
            Cmd::Shuffle(b) => {
                self.act("PUT", &format!("/me/player/shuffle?state={b}"), None);
            }
            Cmd::Repeat(b) => {
                let state = if b { "context" } else { "off" };
                self.act("PUT", &format!("/me/player/repeat?state={state}"), None);
            }
            Cmd::Volume(mut v) => {
                while let Ok(Cmd::Volume(n)) = rx.recv_timeout(Duration::from_millis(150)) {
                    v = n;
                }
                self.act("PUT", &format!("/me/player/volume?volume_percent={v}"), None);
            }
        }
    }

    // ---------- Événements vers l'interface ----------

    fn send(&self, e: Event) {
        let _ = self.tx.send(e);
    }

    fn toast(&self, text: impl Into<String>) {
        self.send(Event::Toast(text.into()));
    }

    fn account(&self, connected: bool, text: &str) {
        self.send(Event::Account { connected, text: text.to_string() });
    }

    fn announce(&mut self) {
        match self.request("GET", "/me", None) {
            Ok(Some(me)) => {
                let name = me["display_name"].as_str().or(me["id"].as_str()).unwrap_or("compte Spotify");
                self.account(true, &format!("Connecté : {name}"));
            }
            Ok(None) => self.account(true, "Connecté"),
            Err(ApiError::NoAuth) => {}
            // Niveau « Personal » de Spotify : seuls les comptes ajoutés à l'app peuvent l'utiliser.
            Err(ApiError::Status(403)) => {
                self.tokens = None;
                config::clear_tokens();
                let text = if self.custom {
                    "Spotify refuse ce compte pour ton app : connecte le compte propriétaire de l'app \
                     (Premium requis) ou ajoute ce compte dans User Management."
                } else {
                    "Ce compte n'est pas autorisé sur l'app Sillon intégrée : utilise ta propre app Spotify \
                     (App Spotify › Modifier). Tout le reste de Sillon marche sans compte."
                };
                self.account(false, text);
            }
            Err(_) => self.account(true, "Connecté (profil indisponible)"),
        }
    }

    // ---------- Lecture ----------

    fn poll(&mut self) {
        let v = match self.request("GET", "/me/player", None) {
            Ok(Some(v)) => v,
            Ok(None) => {
                self.send(Event::Player(None));
                return;
            }
            Err(_) => return,
        };
        let device = &v["device"];
        let device_name = device["name"].as_str().unwrap_or("").to_string();
        let is_local = device["type"].as_str() == Some("Computer")
            && (self.computer.is_empty() || device_name.eq_ignore_ascii_case(&self.computer));
        let item = &v["item"];
        self.context_uri = v["context"]["uri"].as_str().unwrap_or("").to_string();
        // Restrictions de lecture : la charte demande de désactiver ce qui n'est pas permis.
        let disallows = &v["actions"]["disallows"];
        let allowed = |k: &str| !disallows[k].as_bool().unwrap_or(false);
        let info = PlayerInfo {
            device_name,
            is_local,
            is_playing: v["is_playing"].as_bool().unwrap_or(false),
            progress_ms: v["progress_ms"].as_u64().unwrap_or(0),
            duration_ms: item["duration_ms"].as_u64().unwrap_or(0),
            shuffle: v["shuffle_state"].as_bool().unwrap_or(false),
            repeat: v["repeat_state"].as_str().is_some_and(|s| s != "off"),
            volume: device["volume_percent"].as_u64().map(|x| x.min(100) as u8),
            can_prev: allowed("skipping_prev"),
            can_next: allowed("skipping_next"),
            can_shuffle: allowed("toggling_shuffle"),
            can_repeat: allowed("toggling_repeat_context") || allowed("toggling_repeat_track"),
        };
        self.send(Event::Player(Some(info)));

        let id = item["id"].as_str().unwrap_or("").to_string();
        let changed = id != self.track_id;
        if changed {
            self.track_id = id;
            self.track_uri = item["uri"].as_str().unwrap_or("").to_string();
            self.liked = false;
            self.liked_at = None;
        }
        let stale = self.liked_at.is_none_or(|t| t.elapsed() >= LIKE_RECHECK);
        if !self.track_uri.is_empty() && stale {
            // Février 2026 : /me/tracks/contains a disparu au profit de /me/library/contains.
            let path = format!("/me/library/contains?uris={}", urlencoding::encode(&self.track_uri));
            if let Ok(Some(r)) = self.request("GET", &path, None) {
                let liked = r[0].as_bool().unwrap_or(false);
                if changed || liked != self.liked {
                    self.liked = liked;
                    self.send(Event::Liked(liked));
                }
                self.liked_at = Some(Instant::now());
            }
        } else if changed {
            self.send(Event::Liked(false));
        }
    }

    fn toggle_like(&mut self) {
        if self.track_uri.is_empty() {
            self.poll();
        }
        if self.track_uri.is_empty() {
            self.toast("Aucun titre Spotify à liker");
            self.send(Event::Liked(self.liked));
            return;
        }
        let path = format!("/me/library?uris={}", urlencoding::encode(&self.track_uri));
        let method = if self.liked { "DELETE" } else { "PUT" };
        if self.act(method, &path, None) {
            self.liked = !self.liked;
            self.liked_at = Some(Instant::now());
            // Libellés de la charte Spotify (« Added to / Removed from Liked Songs »).
            self.toast(if self.liked { "Ajouté aux Titres likés" } else { "Retiré des Titres likés" });
        }
        self.send(Event::Liked(self.liked));
    }

    fn queue(&mut self) {
        let Ok(Some(v)) = self.request("GET", "/me/player/queue", None) else {
            return;
        };
        let raw: Vec<Value> = v["queue"].as_array().cloned().unwrap_or_default();
        let items = raw.iter().take(5).filter_map(|t| self.track(t)).collect();
        let source = self.context_label();
        self.send(Event::Queue { source, items });
    }

    fn context_label(&mut self) -> String {
        let uri = self.context_uri.clone();
        if uri.is_empty() {
            return String::new();
        }
        if let Some(l) = self.contexts.get(&uri) {
            return l.clone();
        }
        let parts: Vec<&str> = uri.split(':').collect();
        let label = match parts.as_slice() {
            [_, "playlist", id] => self.name_of(&format!("/playlists/{id}?fields=name")).map(|n| format!("Playlist · {n}")),
            [_, "album", id] => self.name_of(&format!("/albums/{id}")).map(|n| format!("Album · {n}")),
            [_, "artist", id] => self.name_of(&format!("/artists/{id}")).map(|n| format!("Artiste · {n}")),
            _ if uri.ends_with(":collection") => Some("Titres likés".to_string()),
            _ => None,
        }
        .unwrap_or_default();
        self.contexts.insert(uri, label.clone());
        label
    }

    fn name_of(&mut self, path: &str) -> Option<String> {
        let v = self.request("GET", path, None).ok()??;
        v["name"].as_str().map(String::from)
    }

    fn devices(&mut self) {
        let Ok(Some(v)) = self.request("GET", "/me/player/devices", None) else {
            return;
        };
        let list = v["devices"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|d| {
                        let id = d["id"].as_str()?.to_string();
                        let t = d["type"].as_str().unwrap_or("");
                        let (kind, label) = match t {
                            "Computer" => ("computer", "Ordinateur"),
                            "Smartphone" => ("phone", "Téléphone"),
                            "Tablet" => ("phone", "Tablette"),
                            "TV" => ("tv", "TV"),
                            "CastVideo" => ("tv", "Chromecast"),
                            "CastAudio" => ("speaker", "Enceinte Cast"),
                            "Speaker" => ("speaker", "Enceinte"),
                            "AVR" => ("speaker", "Ampli"),
                            "GameConsole" => ("tv", "Console"),
                            "Automobile" => ("speaker", "Voiture"),
                            _ => ("speaker", "Appareil"),
                        };
                        let vol = d["volume_percent"].as_u64().map(|v| format!(" · {v} %")).unwrap_or_default();
                        Some(Device {
                            id,
                            name: d["name"].as_str().unwrap_or("Appareil").to_string(),
                            kind: kind.to_string(),
                            sub: format!("{label} · Spotify Connect{vol}"),
                            active: d["is_active"].as_bool().unwrap_or(false),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.send(Event::Devices(list));
    }

    fn search(&mut self, q: &str) {
        let q = q.trim();
        if q.is_empty() {
            let Ok(Some(v)) = self.request("GET", "/me/player/recently-played?limit=12", None) else {
                return;
            };
            let mut seen = Vec::new();
            let mut items = Vec::new();
            for it in v["items"].as_array().cloned().unwrap_or_default() {
                let uri = it["track"]["uri"].as_str().unwrap_or("").to_string();
                if uri.is_empty() || seen.contains(&uri) {
                    continue;
                }
                seen.push(uri);
                if let Some(t) = self.track(&it["track"]) {
                    items.push(t);
                }
                if items.len() == 5 {
                    break;
                }
            }
            self.send(Event::Results { title: "Écoutés récemment".into(), items });
            return;
        }
        let path = format!("/search?type=track&limit=5&q={}", urlencoding::encode(q));
        let Ok(Some(v)) = self.request("GET", &path, None) else {
            return;
        };
        let raw: Vec<Value> = v["tracks"]["items"].as_array().cloned().unwrap_or_default();
        let items = raw.iter().filter_map(|t| self.track(t)).collect();
        self.send(Event::Results { title: "Titres".into(), items });
    }

    fn track(&mut self, t: &Value) -> Option<Track> {
        let title = t["name"].as_str()?.to_string();
        let artist = t["artists"]
            .as_array()
            .map(|a| a.iter().filter_map(|x| x["name"].as_str()).collect::<Vec<_>>().join(", "))
            .filter(|s| !s.is_empty())
            .or_else(|| t["show"]["name"].as_str().map(String::from))
            .unwrap_or_default();
        let images = t["album"]["images"].as_array().or(t["images"].as_array()).cloned().unwrap_or_default();
        // La plus petite image d'au moins 64 px.
        let url = images
            .iter()
            .filter(|i| i["width"].as_u64().unwrap_or(0) >= 64)
            .min_by_key(|i| i["width"].as_u64().unwrap_or(u64::MAX))
            .or(images.last())
            .and_then(|i| i["url"].as_str())
            .map(String::from);
        let cover = url.and_then(|u| self.image(&u));
        Some(Track {
            title,
            artist,
            duration_ms: t["duration_ms"].as_u64().unwrap_or(0),
            uri: t["uri"].as_str().unwrap_or("").to_string(),
            cover,
        })
    }

    fn image(&mut self, url: &str) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
        if let Some(b) = self.images.get(url) {
            return Some(b.clone());
        }
        let bytes = ureq::get(url).call().ok()?.body_mut().read_to_vec().ok()?;
        let (buf, _) = accent::decode_cover(&bytes, 96)?;
        if self.images.len() > 300 {
            self.images.clear();
        }
        self.images.insert(url.to_string(), buf.clone());
        Some(buf)
    }

    // ---------- Connexion ----------

    fn connect(&mut self) {
        self.account(false, "Autorise l'accès dans ton navigateur…");
        match self.authorize() {
            Ok(t) => {
                config::save_tokens(&t);
                self.tokens = Some(t);
                self.announce();
                self.poll();
            }
            Err(msg) => self.account(false, &msg),
        }
    }

    fn authorize(&mut self) -> Result<Tokens, String> {
        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let verifier = b64.encode(random_bytes(64));
        let challenge = b64.encode(Sha256::digest(verifier.as_bytes()));
        let state = b64.encode(random_bytes(16));
        let server = tiny_http::Server::http("127.0.0.1:8898")
            .map_err(|_| "Le port 8898 est déjà pris : ferme l'autre programme et réessaie.".to_string())?;
        let url = format!(
            "https://accounts.spotify.com/authorize?client_id={}&response_type=code&redirect_uri={}\
             &code_challenge_method=S256&code_challenge={}&scope={}&state={}",
            urlencoding::encode(&self.client_id),
            urlencoding::encode(REDIRECT),
            challenge,
            urlencoding::encode(SCOPES),
            state
        );
        win::open_url(&url);

        let deadline = Instant::now() + Duration::from_secs(180);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("Délai dépassé : relance la connexion.".into());
            }
            let Ok(Some(req)) = server.recv_timeout(left) else {
                return Err("Délai dépassé : relance la connexion.".into());
            };
            let target = req.url().to_string();
            if !target.starts_with("/callback") {
                let _ = req.respond(tiny_http::Response::empty(404));
                continue;
            }
            let params = parse_query(&target);
            let ok = params.get("state") == Some(&state) && params.contains_key("code");
            let (title, text) = if ok {
                ("C'est fait.", "Sillon est connecté à ton compte Spotify. Tu peux fermer cet onglet.")
            } else {
                ("Connexion annulée.", "Retourne dans Sillon et relance la connexion.")
            };
            let html = format!(
                "<!doctype html><meta charset=utf-8><title>Sillon</title>\
                 <body style=\"margin:0;height:100vh;display:grid;place-items:center;background:#0b0c10;color:#F4F4F6;\
                 font-family:'Segoe UI Variable Text','Segoe UI',system-ui,sans-serif\">\
                 <main style=\"text-align:center\">\
                 <div style=\"width:220px;height:26px;margin:0 auto 28px;border-radius:0 0 13px 13px;\
                 background:linear-gradient(90deg,#FF8A4C,#FF4D7E,#9A6BFF)\"></div>\
                 <h1 style=\"font-weight:600;font-size:28px;margin:0 0 8px\">{title}</h1>\
                 <p style=\"color:#A9ACB6;margin:0\">{text}</p></main></body>"
            );
            let header = tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"text/html; charset=utf-8"[..]).unwrap();
            let _ = req.respond(tiny_http::Response::from_string(html).with_header(header));
            if !ok {
                let reason = params.get("error").cloned().unwrap_or_else(|| "réponse inattendue".into());
                return Err(format!("Connexion refusée ({reason})."));
            }
            let code = params["code"].clone();
            let res = ureq::post(TOKEN_URL).send_form([
                ("grant_type", "authorization_code"),
                ("code", code.as_str()),
                ("redirect_uri", REDIRECT),
                ("client_id", self.client_id.as_str()),
                ("code_verifier", verifier.as_str()),
            ]);
            let mut resp = res.map_err(|e| format!("Échange du code refusé ({e})."))?;
            let v: Value = resp.body_mut().read_json().map_err(|_| "Réponse de Spotify illisible.".to_string())?;
            return tokens_from(&v, None).ok_or_else(|| "Jetons Spotify manquants.".to_string());
        }
    }

    fn refresh(&mut self) -> Result<(), ApiError> {
        let rt = self.tokens.as_ref().ok_or(ApiError::NoAuth)?.refresh_token.clone();
        let res = ureq::post(TOKEN_URL).send_form([
            ("grant_type", "refresh_token"),
            ("refresh_token", rt.as_str()),
            ("client_id", self.client_id.as_str()),
        ]);
        match res {
            Ok(mut r) => {
                let v: Value = r.body_mut().read_json().map_err(|_| ApiError::Net)?;
                let t = tokens_from(&v, Some(&rt)).ok_or(ApiError::Net)?;
                config::save_tokens(&t);
                self.tokens = Some(t);
                Ok(())
            }
            Err(ureq::Error::StatusCode(400 | 401)) => {
                self.tokens = None;
                config::clear_tokens();
                self.account(false, "Session expirée : reconnecte-toi.");
                Err(ApiError::NoAuth)
            }
            Err(_) => Err(ApiError::Net),
        }
    }

    // ---------- Requêtes ----------

    /// Commande de lecture : affiche un message clair si Spotify refuse.
    fn act(&mut self, method: &str, path: &str, body: Option<Value>) -> bool {
        match self.request(method, path, body) {
            Ok(_) => true,
            Err(ApiError::Status(403)) => {
                self.toast("Spotify refuse (compte Premium requis ?)");
                false
            }
            Err(ApiError::Status(404)) => {
                self.toast("Aucun appareil Spotify actif");
                false
            }
            Err(ApiError::Status(429)) => {
                self.toast("Trop de requêtes, réessaie dans un instant");
                false
            }
            Err(ApiError::Status(c)) => {
                self.toast(format!("Spotify a répondu {c}"));
                false
            }
            Err(ApiError::Net) => {
                self.toast("Spotify injoignable");
                false
            }
            Err(ApiError::NoAuth) => false,
        }
    }

    fn request(&mut self, method: &str, path: &str, body: Option<Value>) -> Result<Option<Value>, ApiError> {
        let t = self.tokens.as_ref().ok_or(ApiError::NoAuth)?;
        if t.expires_at <= now_secs() + 60 {
            self.refresh()?;
        }
        match self.raw(method, path, body.clone()) {
            Err(ApiError::Status(401)) => {
                self.refresh()?;
                self.raw(method, path, body)
            }
            r => r,
        }
    }

    fn raw(&self, method: &str, path: &str, body: Option<Value>) -> Result<Option<Value>, ApiError> {
        let url = format!("{API}{path}");
        let auth = format!("Bearer {}", self.tokens.as_ref().ok_or(ApiError::NoAuth)?.access_token);
        let res = match method {
            "GET" => ureq::get(&url).header("Authorization", auth.as_str()).call(),
            "DELETE" => ureq::delete(&url).header("Authorization", auth.as_str()).call(),
            "POST" => {
                let r = ureq::post(&url).header("Authorization", auth.as_str());
                match body {
                    Some(b) => r.send_json(b),
                    None => r.header("Content-Length", "0").send_empty(),
                }
            }
            _ => {
                let r = ureq::put(&url).header("Authorization", auth.as_str());
                match body {
                    Some(b) => r.send_json(b),
                    None => r.header("Content-Length", "0").send_empty(),
                }
            }
        };
        match res {
            Ok(mut resp) => {
                if resp.status().as_u16() == 204 {
                    return Ok(None);
                }
                let text = resp.body_mut().read_to_string().unwrap_or_default();
                if text.trim().is_empty() {
                    Ok(None)
                } else {
                    Ok(serde_json::from_str(&text).ok())
                }
            }
            Err(ureq::Error::StatusCode(c)) => Err(ApiError::Status(c)),
            Err(_) => Err(ApiError::Net),
        }
    }
}

fn tokens_from(v: &Value, previous_refresh: Option<&str>) -> Option<Tokens> {
    Some(Tokens {
        access_token: v["access_token"].as_str()?.to_string(),
        refresh_token: v["refresh_token"].as_str().or(previous_refresh)?.to_string(),
        expires_at: now_secs() + v["expires_in"].as_u64().unwrap_or(3600),
    })
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn random_bytes(n: usize) -> Vec<u8> {
    let mut buf = vec![0u8; n];
    getrandom::fill(&mut buf).expect("générateur aléatoire");
    buf
}

fn parse_query(target: &str) -> HashMap<String, String> {
    let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
    query
        .split('&')
        .filter_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            Some((k.to_string(), urlencoding::decode(v).ok()?.into_owned()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{effective, valid_client_id, DEFAULT_CLIENT_ID};

    #[test]
    fn client_ids() {
        assert!(valid_client_id("2d13de773c4642afbdd7dd1183089879"));
        assert!(valid_client_id("2D13DE773C4642AFBDD7DD1183089879"));
        assert!(!valid_client_id(""));
        assert!(!valid_client_id("2d13de773c4642afbdd7dd118308987"));
        assert!(!valid_client_id("2d13de773c4642afbdd7dd118308987z"));
        assert!(!valid_client_id(" 2d13de773c4642afbdd7dd1183089879"));
        assert_eq!(effective(""), DEFAULT_CLIENT_ID);
        assert_eq!(effective("pas un id"), DEFAULT_CLIENT_ID);
        assert_eq!(effective("ABCDEF0123456789ABCDEF0123456789"), "abcdef0123456789abcdef0123456789");
    }
}
