// Sillon : ta musique Spotify, accrochée en haut de l'écran Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod accent;
mod audio;
mod config;
mod install;
mod media;
mod spotify;
mod update;
mod win;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use slint::{Color, ComponentHandle, Image, Model, ModelRc, Timer, TimerMode, VecModel};
use windows::Win32::Foundation::{HWND, RECT};

slint::include_modules!();

/// Fenêtre fixe (pixels logiques) : la pilule s'anime dedans, et seule la région cliquable
/// suit sa taille. Plus de redimensionnement de fenêtre, donc plus de saut en fin d'animation.
const WIN_W: f32 = 620.0;
const WIN_H: f32 = 680.0;
/// Marge de la région autour du panneau ouvert, pour son ombre portée.
const SHADOW: f32 = 44.0;
const SHADOW_FADE: Duration = Duration::from_millis(420);

const HOVER_OPEN: Duration = Duration::from_millis(120);
const LEAVE_CLOSE: Duration = Duration::from_millis(400);
const PEEK_FOR: Duration = Duration::from_secs(3);
const VOLUME_FOR: Duration = Duration::from_millis(1500);
const DEFAULT_ACCENT: [u8; 3] = [0xFF, 0x7A, 0x59];
const GET_SPOTIFY: &str = "https://www.spotify.com/download/windows/";

struct App {
    media: mpsc::Sender<media::Cmd>,
    web: mpsc::Sender<spotify::Cmd>,
    updater: Option<mpsc::Sender<update::Cmd>>,
    hwnd: Option<HWND>,
    monitor: RECT,
    placed: Option<(i32, i32, i32, i32)>,
    region: Option<(i32, i32, i32, i32)>,
    closed_at: Option<Instant>,

    has_session: bool,
    title_key: String,
    playing: bool,
    duration: f64,
    base_pos: f64,
    base_at: Instant,
    local_caps: (bool, bool, bool, bool), // précédent, suivant, aléatoire, répétition
    shuffle: bool,
    repeat: bool,
    volume: i32,
    volume_hold: Option<Instant>,
    spotify_installed: bool,

    connected: bool,
    remote: bool,
    remote_caps: (bool, bool, bool, bool),
    device_name: String,
    liked: bool,

    open: bool,
    view: String,
    pinned: bool,
    query: String,
    mode: &'static str,
    temp_mode: Option<(&'static str, Instant)>,
    fullscreen: bool,
    reveal_until: Option<Instant>,
    hover_since: Option<Instant>,
    leave_since: Option<Instant>,
    hold_until: Option<Instant>,
    activated_at: Option<Instant>,
    had_focus: bool,
    toast_until: Option<Instant>,
    start_view: Option<String>,
    /// Debug : ouvre et ferme la pilule en boucle pour contrôler l'animation image par image.
    demo: Option<Instant>,

    cfg: config::Config,
    pending_update: Option<PathBuf>,
    install_now: bool,

    eq: i32,
    last_eq: Instant,
    last_fs: Instant,
    last_refresh: Instant,
    shown: (String, String, i32),

    queue: Rc<VecModel<TrackItem>>,
    devices: Rc<VecModel<DeviceItem>>,
    results: Rc<VecModel<TrackItem>>,
}

impl App {
    // ---------- Données entrantes ----------

    fn on_media(&mut self, ui: &Dock, s: media::Snapshot, now: Instant) {
        let p = ui.global::<Player>();
        if s.spotify_running {
            self.spotify_installed = true;
            p.set_spotify_installed(true);
        }
        let empty = if !self.spotify_installed {
            "Spotify n'est pas installé"
        } else if s.spotify_running {
            "Rien en lecture"
        } else {
            "Spotify est fermé"
        };
        p.set_empty_text(empty.into());
        self.has_session = s.has_session;
        if !s.has_session {
            self.title_key.clear();
        } else {
            let key = format!("{}\u{1f}{}", s.title, s.artist);
            if key != self.title_key {
                let first = self.title_key.is_empty();
                self.title_key = key;
                p.set_title(s.title.as_str().into());
                p.set_artist(s.artist.as_str().into());
                p.set_album(s.album.as_str().into());
                if !first && !self.open {
                    self.temp_mode = Some(("peek", now + PEEK_FOR));
                }
                let _ = self.web.send(spotify::Cmd::Poll);
                if self.open && self.view == "queue" {
                    let _ = self.web.send(spotify::Cmd::Queue);
                }
            }
            let was_playing = self.playing;
            if s.playing != self.playing {
                self.playing = s.playing;
                p.set_playing(s.playing);
                self.set_status(ui);
            }
            if s.duration > 0.0 && !self.remote {
                let drift = (s.position - self.position(now)).abs();
                if drift > 1.5 || was_playing != s.playing || (s.duration - self.duration).abs() > 0.5 {
                    self.duration = s.duration;
                    self.base_pos = s.position;
                    self.base_at = s.sampled;
                }
            }
            self.local_caps = (s.can_prev, s.can_next, s.can_shuffle, s.can_repeat);
            if let Some(b) = s.shuffle {
                self.shuffle = b;
                p.set_shuffle(b);
            }
            if let Some(r) = s.repeat {
                self.repeat = r;
                p.set_repeat(r);
            }
            self.set_caps(ui);
        }
        if let Some(v) = s.volume {
            let held = self.volume_hold.is_some_and(|t| now < t);
            let v = (v * 100.0).round() as i32;
            if !self.remote && !held && v != self.volume {
                self.volume = v;
                p.set_volume(v);
            }
        }
        match s.cover {
            Some(media::CoverUpdate::Set { buf, accent }) => {
                p.set_cover(Image::from_rgba8(buf));
                p.set_has_cover(true);
                p.set_accent(Color::from_rgb_u8(accent[0], accent[1], accent[2]));
            }
            Some(media::CoverUpdate::Clear) => {
                p.set_has_cover(false);
                p.set_accent(Color::from_rgb_u8(DEFAULT_ACCENT[0], DEFAULT_ACCENT[1], DEFAULT_ACCENT[2]));
            }
            None => {}
        }
    }

    fn on_web(&mut self, ui: &Dock, e: spotify::Event, now: Instant) {
        let p = ui.global::<Player>();
        match e {
            spotify::Event::Account { connected, text } => {
                // Debug : SILLON_FAKE_CONNECTED affiche l'interface connectée sans compte.
                let connected = connected || (cfg!(debug_assertions) && std::env::var_os("SILLON_FAKE_CONNECTED").is_some());
                self.connected = connected;
                p.set_connected(connected);
                p.set_account_text(text.into());
                if connected {
                    self.refresh_view();
                } else {
                    self.queue.set_vec(Vec::new());
                    self.devices.set_vec(Vec::new());
                    self.results.set_vec(Vec::new());
                    self.remote = false;
                    self.liked = false;
                    p.set_liked(false);
                    self.device_name.clear();
                    if matches!(self.view.as_str(), "queue" | "devices" | "search") {
                        self.set_view(ui, "now", now);
                    }
                    self.set_status(ui);
                }
                self.set_caps(ui);
            }
            spotify::Event::Player(Some(info)) => {
                self.remote = !info.is_local;
                self.device_name = info.device_name;
                self.remote_caps = (info.can_prev, info.can_next, info.can_shuffle, info.can_repeat);
                if self.remote || self.duration <= 0.0 {
                    self.duration = info.duration_ms as f64 / 1000.0;
                    self.base_pos = info.progress_ms as f64 / 1000.0;
                    self.base_at = now;
                    if info.is_playing != self.playing {
                        self.playing = info.is_playing;
                        p.set_playing(info.is_playing);
                    }
                }
                if self.remote || !self.local_caps.2 {
                    self.shuffle = info.shuffle;
                    p.set_shuffle(info.shuffle);
                }
                if self.remote || !self.local_caps.3 {
                    self.repeat = info.repeat;
                    p.set_repeat(info.repeat);
                }
                if self.remote && !self.volume_hold.is_some_and(|t| now < t) {
                    if let Some(v) = info.volume {
                        self.volume = v as i32;
                        p.set_volume(self.volume);
                    }
                }
                self.set_status(ui);
                self.set_caps(ui);
            }
            spotify::Event::Player(None) => {
                self.remote = false;
                self.device_name.clear();
                self.set_status(ui);
                self.set_caps(ui);
            }
            spotify::Event::Liked(b) => {
                self.liked = b;
                p.set_liked(b);
            }
            spotify::Event::Queue { source, items } => {
                p.set_queue_source(source.into());
                self.queue.set_vec(items.into_iter().map(track_item).collect::<Vec<_>>());
            }
            spotify::Event::Devices(list) => {
                let rows: Vec<DeviceItem> = list
                    .into_iter()
                    .map(|d| DeviceItem {
                        id: d.id.into(),
                        name: d.name.into(),
                        sub: d.sub.into(),
                        kind: d.kind.into(),
                        active: d.active,
                    })
                    .collect();
                self.devices.set_vec(rows);
            }
            spotify::Event::Results { title, items } => {
                p.set_results_title(title.into());
                self.results.set_vec(items.into_iter().map(track_item).collect::<Vec<_>>());
            }
            spotify::Event::Toast(text) => self.toast(ui, &text, now),
        }
    }

    fn on_update(&mut self, ui: &Dock, e: update::Event) {
        let p = ui.global::<Player>();
        match e {
            update::Event::Checking => {
                p.set_update_busy(true);
                p.set_update_text("Recherche d'une mise à jour…".into());
            }
            update::Event::UpToDate => {
                p.set_update_busy(false);
                p.set_update_available(false);
                p.set_update_text("Sillon est à jour.".into());
            }
            update::Event::Available(v) => {
                p.set_update_busy(false);
                p.set_update_available(true);
                p.set_update_text(format!("La version {v} est disponible.").into());
            }
            update::Event::Downloading(v) => {
                p.set_update_busy(true);
                p.set_update_text(format!("Téléchargement de la version {v}…").into());
            }
            update::Event::Ready { version, path } => {
                p.set_update_busy(false);
                p.set_update_available(true);
                p.set_update_text(format!("Version {version} prête : installée dès que le panneau sera fermé.").into());
                self.pending_update = Some(path);
            }
            update::Event::Failed(msg) => {
                p.set_update_busy(false);
                self.install_now = false;
                p.set_update_text(format!("Mise à jour impossible : {msg}.").into());
            }
        }
    }

    // ---------- Boucle (toutes les 30 ms) ----------

    fn tick(&mut self, ui: &Dock, now: Instant) {
        let p = ui.global::<Player>();
        if self.hwnd.is_none() {
            let Some(h) = win::hwnd_of(ui.window()) else { return };
            self.hwnd = Some(h);
            win::suppress_frame(h);
            win::set_styles(h, true);
            win::refresh_taskbar(h);
            self.update_window(ui, ui.window().scale_factor(), now);
            match self.start_view.take().as_deref() {
                None => {}
                Some("peek") => self.temp_mode = Some(("peek", now + Duration::from_secs(60))),
                Some("volume") => self.temp_mode = Some(("volume", now + Duration::from_secs(60))),
                Some("welcome") => {
                    self.open_panel(ui, Some("settings"), now);
                    self.hold_until = Some(now + Duration::from_secs(6));
                    self.toast(ui, "Sillon est installé et se lancera avec Windows.", now);
                }
                Some("settings-app") => {
                    self.pinned = true;
                    p.set_pinned(true);
                    p.set_client_editing(true);
                    self.open_panel(ui, Some("settings"), now);
                }
                Some(v) => {
                    self.pinned = true;
                    p.set_pinned(true);
                    self.open_panel(ui, Some(v), now);
                }
            }
        }
        if now.duration_since(self.last_fs) > Duration::from_millis(500) {
            self.last_fs = now;
            self.monitor = win::primary_monitor();
            self.fullscreen = !self.open && win::fullscreen_on(self.hwnd, &self.monitor);
        }
        let scale = ui.window().scale_factor();
        let cursor = win::cursor();
        let (l, t, r, b) = self.pill_rect(ui, scale);
        let hovered = cursor.is_some_and(|(x, y)| x >= l - 2 && x <= r + 2 && y >= t && y <= b + 3);

        // Plein écran : la pilule revient quand la souris touche le bord haut, au centre.
        if self.fullscreen {
            if let Some((x, y)) = cursor {
                let cx = (self.monitor.left + self.monitor.right) / 2;
                let near_edge = y <= self.monitor.top + 1 && (x - cx).abs() <= (220.0 * scale) as i32;
                if near_edge || (hovered && self.reveal_until.is_some()) {
                    self.reveal_until = Some(now + Duration::from_secs(2));
                }
            }
        }

        let mode = self.compute_mode(now);
        if mode != self.mode {
            self.mode = mode;
            p.set_mode(mode.into());
        }

        if !self.open {
            if hovered && matches!(mode, "normal" | "peek" | "volume") {
                let since = *self.hover_since.get_or_insert(now);
                if now.duration_since(since) >= HOVER_OPEN {
                    self.open_panel(ui, None, now);
                }
            } else {
                self.hover_since = None;
            }
        } else {
            // Vues avec saisie : on reste ouvert tant que Sillon a le focus.
            // Si Windows ne nous l'a jamais donné, on retombe sur le comportement au survol.
            if let Some(at) = self.activated_at {
                let ours = self.hwnd == Some(win::foreground());
                if ours {
                    self.had_focus = true;
                } else if self.had_focus {
                    if self.pinned {
                        self.deactivate();
                    } else {
                        self.close_panel(ui, now);
                    }
                } else if now.duration_since(at) > Duration::from_millis(800) {
                    self.deactivate();
                }
            }
            if self.open {
                let keep = self.pinned || self.activated_at.is_some() || self.hold_until.is_some_and(|h| now < h);
                if hovered || keep {
                    self.leave_since = None;
                } else {
                    let since = *self.leave_since.get_or_insert(now);
                    if now.duration_since(since) >= LEAVE_CLOSE {
                        self.close_panel(ui, now);
                    }
                }
            }
        }

        if let Some(t) = self.demo {
            if now.duration_since(t) > Duration::from_millis(2500) {
                self.demo = Some(now);
                if self.open {
                    self.close_panel(ui, now);
                } else {
                    let view = std::env::var("SILLON_DEMO").ok().filter(|v| v.len() > 1).unwrap_or_else(|| "now".into());
                    self.open_panel(ui, Some(&view), now);
                    self.pinned = true;
                }
            }
        }

        self.update_progress(ui, now);

        let eq_visible = (!self.open && matches!(self.mode, "normal" | "peek")) || (self.open && self.view == "queue");
        if self.playing && eq_visible && now.duration_since(self.last_eq) >= Duration::from_millis(66) {
            self.eq = self.eq.wrapping_add(1);
            self.last_eq = now;
            ui.global::<Anim>().set_tick(self.eq);
        }

        if self.toast_until.is_some_and(|t| now > t) {
            self.toast_until = None;
            p.set_toast("".into());
        }

        if self.open && self.connected && now.duration_since(self.last_refresh) > Duration::from_secs(5) {
            self.last_refresh = now;
            if matches!(self.view.as_str(), "queue" | "devices") {
                self.refresh_view();
            }
        }

        // Mise à jour prête : on l'installe quand le panneau est fermé (ou tout de suite sur demande).
        if self.pending_update.is_some() && (self.install_now || !self.open) {
            let path = self.pending_update.take().unwrap_or_default();
            match update::apply(&path) {
                Ok(()) => {
                    let _ = slint::quit_event_loop();
                    return;
                }
                Err(e) => {
                    self.install_now = false;
                    p.set_update_busy(false);
                    p.set_update_text(format!("Mise à jour impossible : {e}.").into());
                }
            }
        }

        self.update_window(ui, scale, now);
    }

    fn compute_mode(&mut self, now: Instant) -> &'static str {
        if !self.has_session {
            return "empty";
        }
        if self.fullscreen && !self.reveal_until.is_some_and(|t| now < t) {
            return "hidden";
        }
        if let Some((m, until)) = self.temp_mode {
            if now < until {
                return m;
            }
            self.temp_mode = None;
        }
        "normal"
    }

    fn pill_rect(&self, ui: &Dock, scale: f32) -> (i32, i32, i32, i32) {
        let pw = (ui.get_pill_width() * scale).round() as i32;
        let ph = (ui.get_pill_height() * scale).round() as i32;
        let cx = (self.monitor.left + self.monitor.right) / 2;
        (cx - pw / 2, self.monitor.top, cx + pw / 2, self.monitor.top + ph)
    }

    /// Place la fenêtre (fixe) et ajuste sa région cliquable à la pilule.
    fn update_window(&mut self, ui: &Dock, scale: f32, now: Instant) {
        let Some(h) = self.hwnd else { return };
        let w = (WIN_W * scale).round() as i32;
        let hh = (WIN_H * scale).round() as i32;
        let x = (self.monitor.left + self.monitor.right - w) / 2;
        let placed = (x, self.monitor.top, w, hh);
        if self.placed != Some(placed) {
            win::place(h, placed.0, placed.1, placed.2, placed.3);
            self.placed = Some(placed);
            self.region = None;
        }
        // La plus grande des deux tailles (animée / cible) : rien n'est jamais rogné.
        let pw = ui.get_pill_width().max(ui.get_target_width());
        let ph = ui.get_pill_height().max(ui.get_target_height());
        let shadow = self.open || self.closed_at.is_some_and(|t| now.duration_since(t) < SHADOW_FADE);
        let m = if shadow { SHADOW } else { 0.0 };
        let rw = (((pw + 2.0 * m) * scale).ceil() as i32).min(w);
        let rh = (((ph + m) * scale).ceil() as i32).min(hh);
        let x0 = (w - rw) / 2;
        let region = (x0, 0, x0 + rw, rh.max(1));
        if self.region != Some(region) {
            win::set_region(h, region.0, region.1, region.2, region.3);
            self.region = Some(region);
        }
    }

    fn position(&self, now: Instant) -> f64 {
        let mut pos = self.base_pos;
        if self.playing {
            pos += now.duration_since(self.base_at).as_secs_f64();
        }
        if self.duration > 0.0 {
            pos = pos.min(self.duration);
        }
        pos.max(0.0)
    }

    fn update_progress(&mut self, ui: &Dock, now: Instant) {
        let p = ui.global::<Player>();
        let pos = self.position(now);
        let (pt, rt, prog) = if self.duration > 0.0 {
            (fmt(pos), fmt(self.duration - pos), (pos / self.duration * 1000.0).round() as i32)
        } else {
            ("0:00".to_string(), "0:00".to_string(), 0)
        };
        if pt != self.shown.0 {
            p.set_pos_text(pt.as_str().into());
            self.shown.0 = pt;
        }
        if rt != self.shown.1 {
            p.set_rem_text(rt.as_str().into());
            self.shown.1 = rt;
        }
        if prog != self.shown.2 {
            p.set_progress(prog as f32 / 1000.0);
            self.shown.2 = prog;
        }
    }

    fn set_status(&self, ui: &Dock) {
        let device = if self.connected && self.remote && !self.device_name.is_empty() {
            self.device_name.to_uppercase()
        } else {
            "CE PC".to_string()
        };
        let state = if self.playing { "EN LECTURE" } else { "EN PAUSE" };
        ui.global::<Player>().set_status(format!("{state} · {device}").into());
    }

    /// Commandes permises : celles de Windows en local, celles de l'API Spotify à distance.
    fn set_caps(&self, ui: &Dock) {
        let p = ui.global::<Player>();
        let (prev, next, shuffle, repeat) = if self.remote && self.connected {
            self.remote_caps
        } else {
            let (a, b, c, d) = self.local_caps;
            (a, b, c || self.connected, d || self.connected)
        };
        p.set_can_prev(prev);
        p.set_can_next(next);
        p.set_can_shuffle(shuffle);
        p.set_can_repeat(repeat);
    }

    fn toast(&mut self, ui: &Dock, text: &str, now: Instant) {
        ui.global::<Player>().set_toast(text.into());
        self.toast_until = Some(now + Duration::from_secs(4));
    }

    // ---------- Ouverture, vues, focus ----------

    fn open_panel(&mut self, ui: &Dock, view: Option<&str>, now: Instant) {
        let v = match view {
            Some(v) => v.to_string(),
            None if matches!(self.view.as_str(), "search" | "settings") => "now".to_string(),
            None => self.view.clone(),
        };
        self.open = true;
        self.fullscreen = false;
        self.temp_mode = None;
        self.hover_since = None;
        self.leave_since = None;
        ui.global::<Player>().set_open(true);
        self.set_view(ui, &v, now);
        self.update_window(ui, ui.window().scale_factor(), now);
    }

    fn close_panel(&mut self, ui: &Dock, now: Instant) {
        let p = ui.global::<Player>();
        self.open = false;
        self.closed_at = Some(now);
        self.leave_since = None;
        self.hover_since = None;
        self.hold_until = None;
        p.set_open(false);
        if self.activated_at.is_some() {
            self.deactivate();
        }
        if matches!(self.view.as_str(), "search" | "settings") {
            self.view = "now".into();
            p.set_view("now".into());
        }
        p.set_client_editing(false);
        p.set_client_error("".into());
    }

    fn set_view(&mut self, ui: &Dock, v: &str, now: Instant) {
        // Sans compte Spotify, seules la lecture et les réglages existent.
        let v = if !self.connected && matches!(v, "queue" | "devices" | "search") { "now" } else { v };
        if v == "search" && self.view != "search" {
            self.query.clear();
        }
        self.view = v.to_string();
        ui.global::<Player>().set_view(v.into());
        if matches!(v, "search" | "settings") {
            self.activate(now);
        } else if self.activated_at.is_some() {
            self.deactivate();
        }
        self.last_refresh = now;
        self.refresh_view();
    }

    fn refresh_view(&self) {
        if !self.connected {
            return;
        }
        let cmd = match self.view.as_str() {
            "queue" => spotify::Cmd::Queue,
            "devices" => spotify::Cmd::Devices,
            "search" => spotify::Cmd::Search(self.query.clone()),
            _ => spotify::Cmd::Poll,
        };
        let _ = self.web.send(cmd);
    }

    fn activate(&mut self, now: Instant) {
        if let Some(h) = self.hwnd {
            win::set_styles(h, false);
            win::activate(h);
            self.activated_at = Some(now);
            self.had_focus = false;
        }
    }

    fn deactivate(&mut self) {
        if let Some(h) = self.hwnd {
            win::set_styles(h, true);
        }
        self.activated_at = None;
    }

    // ---------- Actions ----------

    fn open_spotify(&self) {
        win::open_url(if self.spotify_installed { "spotify:" } else { GET_SPOTIFY });
    }

    fn toggle_play(&mut self, ui: &Dock, now: Instant) {
        if !self.has_session {
            self.open_spotify();
            return;
        }
        self.base_pos = self.position(now);
        self.base_at = now;
        self.playing = !self.playing;
        ui.global::<Player>().set_playing(self.playing);
        self.set_status(ui);
        let _ = self.media.send(media::Cmd::TogglePlay);
    }

    fn set_volume(&mut self, ui: &Dock, v: i32, now: Instant) {
        let v = v.clamp(0, 100);
        self.volume = v;
        self.volume_hold = Some(now + Duration::from_millis(1200));
        ui.global::<Player>().set_volume(v);
        if self.remote && self.connected {
            let _ = self.web.send(spotify::Cmd::Volume(v as u8));
        } else {
            let _ = self.media.send(media::Cmd::Volume(v as f32 / 100.0));
        }
    }

    fn wheel(&mut self, ui: &Dock, steps: i32, now: Instant) {
        self.set_volume(ui, self.volume + 5 * steps, now);
        if !self.open && self.has_session {
            self.temp_mode = Some(("volume", now + VOLUME_FOR));
        }
    }

    fn toggle_shuffle(&mut self, ui: &Dock) {
        let next = !self.shuffle;
        if self.local_caps.2 && !self.remote {
            let _ = self.media.send(media::Cmd::Shuffle(next));
        } else if self.connected {
            let _ = self.web.send(spotify::Cmd::Shuffle(next));
        } else {
            return;
        }
        self.shuffle = next;
        ui.global::<Player>().set_shuffle(next);
    }

    fn toggle_repeat(&mut self, ui: &Dock) {
        let next = !self.repeat;
        if self.local_caps.3 && !self.remote {
            let _ = self.media.send(media::Cmd::Repeat(next));
        } else if self.connected {
            let _ = self.web.send(spotify::Cmd::Repeat(next));
        } else {
            return;
        }
        self.repeat = next;
        ui.global::<Player>().set_repeat(next);
    }

    fn skip(&self, forward: bool) {
        if self.remote && self.connected {
            if forward {
                let _ = self.web.send(spotify::Cmd::SkipForward(1));
            }
            // Pas de « précédent » distant dans l'API utilisée : on passe par Windows.
            if !forward {
                let _ = self.media.send(media::Cmd::Prev);
            }
        } else {
            let _ = self.media.send(if forward { media::Cmd::Next } else { media::Cmd::Prev });
        }
    }

    fn toggle_like(&mut self, ui: &Dock) {
        if !self.connected {
            return;
        }
        self.liked = !self.liked;
        ui.global::<Player>().set_liked(self.liked);
        let _ = self.web.send(spotify::Cmd::ToggleLike);
    }

    fn pick_device(&mut self, id: &str) {
        for i in 0..self.devices.row_count() {
            if let Some(mut d) = self.devices.row_data(i) {
                let active = d.id == id;
                if d.active != active {
                    d.active = active;
                    self.devices.set_row_data(i, d);
                }
            }
        }
        let _ = self.web.send(spotify::Cmd::Transfer(id.to_string()));
    }

    /// Client ID d'une app Spotify personnelle ; vide pour revenir à l'app intégrée.
    fn save_client_id(&mut self, ui: &Dock, raw: &str, now: Instant) {
        let p = ui.global::<Player>();
        let id = raw.trim().to_lowercase();
        if !id.is_empty() && !spotify::valid_client_id(&id) {
            p.set_client_error("Un Client ID fait 32 caractères (chiffres et lettres de a à f).".into());
            return;
        }
        p.set_client_error("".into());
        if id == self.cfg.client_id {
            return;
        }
        self.cfg.client_id = id.clone();
        config::save(&self.cfg);
        p.set_client_id(id.as_str().into());
        p.set_client_label(client_label(&id).into());
        let _ = self.web.send(spotify::Cmd::SetClientId(id.clone()));
        let msg = if id.is_empty() { "App Sillon intégrée rétablie" } else { "Ton app Spotify est enregistrée" };
        self.toast(ui, msg, now);
    }

    fn set_autostart(&self, ui: &Dock, on: bool) {
        install::set_autostart(on);
        ui.global::<Player>().set_autostart(install::autostart_enabled());
    }

    fn set_auto_update(&mut self, ui: &Dock, on: bool) {
        self.cfg.auto_update = on;
        config::save(&self.cfg);
        ui.global::<Player>().set_auto_update(on);
        if let Some(u) = &self.updater {
            let _ = u.send(update::Cmd::SetAuto(on));
        }
    }
}

fn client_label(id: &str) -> String {
    if id.is_empty() {
        "App Sillon intégrée, ouverte à quelques comptes.".to_string()
    } else {
        format!("Ta propre app Spotify (Client ID …{}).", &id[id.len().saturating_sub(4)..])
    }
}

fn track_item(t: spotify::Track) -> TrackItem {
    let has_cover = t.cover.is_some();
    TrackItem {
        title: t.title.into(),
        artist: t.artist.into(),
        length: fmt(t.duration_ms as f64 / 1000.0).into(),
        cover: t.cover.map(Image::from_rgba8).unwrap_or_default(),
        has_cover,
        uri: t.uri.into(),
    }
}

fn fmt(secs: f64) -> String {
    let s = secs.max(0.0).floor() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Branche un callback Slint sur une méthode de `App`, avec l'interface et l'instant courant.
macro_rules! on {
    ($target:expr, $setter:ident, $app:expr, $ui:expr, |$a:ident, $u:ident, $now:ident $(, $arg:ident : $ty:ty)*| $body:block) => {{
        let app = $app.clone();
        let weak = $ui.as_weak();
        $target.$setter(move |$($arg: $ty),*| {
            if let Some($u) = weak.upgrade() {
                let $now = Instant::now();
                let mut guard = app.borrow_mut();
                #[allow(unused_variables)]
                let $a: &mut App = &mut guard;
                let _ = (&$u, $now);
                $body
            }
        });
    }};
}

fn main() -> Result<(), slint::PlatformError> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);

    if has("--uninstall") {
        install::uninstall(has("--quiet"));
        return Ok(());
    }
    // Un exe téléchargé s'installe dans %LOCALAPPDATA%\Programs\Sillon puis passe la main.
    if !install::is_dev_copy() && !install::is_installed_copy() && !has("--no-install") && install::install_from_download() {
        return Ok(());
    }
    // Après une mise à jour ou une installation, l'ancienne instance peut mettre un instant à se fermer.
    let patient = has("--updated") || has("--welcome");
    let Some(_instance) = install::single_instance(if patient { Duration::from_secs(8) } else { Duration::ZERO }) else {
        return Ok(());
    };
    if install::is_installed_copy() {
        std::thread::spawn(install::cleanup_old);
        if has("--updated") {
            install::refresh_uninstall_entry();
        }
    }

    // Le rendu OpenGL n'affiche pas les fenêtres transparentes sous Windows : rendu logiciel.
    if std::env::var_os("SLINT_BACKEND").is_none() {
        slint::BackendSelector::new()
            .backend_name("winit".into())
            .renderer_name("software".into())
            .select()?;
    }
    let cfg = config::load();
    let ui = Dock::new()?;
    let tray = Tray::new()?;

    let (media_tx, media_rx) = mpsc::channel();
    let (web_tx, web_rx) = mpsc::channel();
    let (upd_tx, upd_rx) = mpsc::channel();
    let media = media::spawn(media_tx);
    let web = spotify::spawn(web_tx, cfg.client_id.clone());
    let updater = (install::is_installed_copy() || std::env::var_os("SILLON_UPDATER").is_some())
        .then(|| update::spawn(upd_tx, cfg.auto_update));

    let queue = Rc::new(VecModel::<TrackItem>::default());
    let devices = Rc::new(VecModel::<DeviceItem>::default());
    let results = Rc::new(VecModel::<TrackItem>::default());
    let spotify_installed = win::spotify_installed();
    let p = ui.global::<Player>();
    p.set_queue(ModelRc::from(queue.clone()));
    p.set_devices(ModelRc::from(devices.clone()));
    p.set_results(ModelRc::from(results.clone()));
    p.set_mode("empty".into());
    p.set_version(update::current().into());
    p.set_can_connect(true);
    p.set_account_text("Non connecté".into());
    p.set_redirect_uri(spotify::REDIRECT.into());
    p.set_client_id(cfg.client_id.as_str().into());
    p.set_client_label(client_label(&cfg.client_id).into());
    p.set_spotify_installed(spotify_installed);
    p.set_autostart(install::autostart_enabled());
    p.set_auto_update(cfg.auto_update);
    p.set_update_text(
        if updater.is_some() {
            if has("--updated") {
                format!("Sillon a été mis à jour en version {}.", update::current())
            } else {
                "Vérification automatique toutes les 6 heures.".to_string()
            }
        } else {
            "Mises à jour désactivées pour une copie de développement.".to_string()
        }
        .into(),
    );

    let now = Instant::now();
    let start_view = if has("--welcome") {
        Some("welcome".to_string())
    } else if cfg!(debug_assertions) {
        std::env::var("SILLON_VIEW").ok()
    } else {
        None
    };
    let app = Rc::new(RefCell::new(App {
        media,
        web,
        updater,
        hwnd: None,
        monitor: win::primary_monitor(),
        placed: None,
        region: None,
        closed_at: None,
        has_session: false,
        title_key: String::new(),
        playing: false,
        duration: 0.0,
        base_pos: 0.0,
        base_at: now,
        local_caps: (true, true, false, false),
        shuffle: false,
        repeat: false,
        volume: 50,
        volume_hold: None,
        spotify_installed,
        connected: false,
        remote: false,
        remote_caps: (true, true, true, true),
        device_name: String::new(),
        liked: false,
        open: false,
        view: "now".into(),
        pinned: false,
        query: String::new(),
        mode: "empty",
        temp_mode: None,
        fullscreen: false,
        reveal_until: None,
        hover_since: None,
        leave_since: None,
        hold_until: None,
        activated_at: None,
        had_focus: false,
        toast_until: None,
        start_view,
        demo: (cfg!(debug_assertions) && std::env::var_os("SILLON_DEMO").is_some()).then_some(now),
        cfg,
        pending_update: None,
        install_now: false,
        eq: 0,
        last_eq: now,
        last_fs: now - Duration::from_secs(1),
        last_refresh: now,
        shown: (String::new(), String::new(), -1),
        queue,
        devices,
        results,
    }));

    on!(p, on_toggle_play, app, ui, |a, u, now| { a.toggle_play(&u, now); });
    on!(p, on_middle_click, app, ui, |a, u, now| { a.toggle_play(&u, now); });
    on!(p, on_next, app, ui, |a, u, now| { a.skip(true); });
    on!(p, on_prev, app, ui, |a, u, now| { a.skip(false); });
    on!(p, on_toggle_like, app, ui, |a, u, now| { a.toggle_like(&u); });
    on!(p, on_toggle_shuffle, app, ui, |a, u, now| { a.toggle_shuffle(&u); });
    on!(p, on_toggle_repeat, app, ui, |a, u, now| { a.toggle_repeat(&u); });
    on!(p, on_set_volume, app, ui, |a, u, now, v: i32| { a.set_volume(&u, v, now); });
    on!(p, on_wheel, app, ui, |a, u, now, steps: i32| { a.wheel(&u, steps, now); });
    on!(p, on_select_view, app, ui, |a, u, now, v: slint::SharedString| { a.set_view(&u, v.as_str(), now); });
    on!(p, on_toggle_pin, app, ui, |a, u, now| {
        a.pinned = !a.pinned;
        u.global::<Player>().set_pinned(a.pinned);
    });
    on!(p, on_open_spotify, app, ui, |a, u, now| { a.open_spotify(); });
    on!(p, on_play_queue, app, ui, |a, u, now, i: i32| {
        let _ = a.web.send(spotify::Cmd::SkipForward(i.max(0) as u32 + 1));
    });
    on!(p, on_pick_device, app, ui, |a, u, now, id: slint::SharedString| { a.pick_device(id.as_str()); });
    on!(p, on_search_changed, app, ui, |a, u, now, q: slint::SharedString| {
        a.query = q.to_string();
        if a.connected {
            let _ = a.web.send(spotify::Cmd::Search(a.query.clone()));
        }
    });
    on!(p, on_search_accepted, app, ui, |a, u, now| {
        if let Some(first) = a.results.row_data(0) {
            let _ = a.web.send(spotify::Cmd::PlayUri(first.uri.to_string()));
        }
    });
    on!(p, on_play_uri, app, ui, |a, u, now, uri: slint::SharedString| {
        let _ = a.web.send(spotify::Cmd::PlayUri(uri.to_string()));
    });
    on!(p, on_queue_uri, app, ui, |a, u, now, uri: slint::SharedString, title: slint::SharedString| {
        let _ = a.web.send(spotify::Cmd::QueueUri(uri.to_string(), title.to_string()));
    });
    on!(p, on_connect, app, ui, |a, u, now| { let _ = a.web.send(spotify::Cmd::Connect); });
    on!(p, on_disconnect, app, ui, |a, u, now| { let _ = a.web.send(spotify::Cmd::Disconnect); });
    on!(p, on_right_click, app, ui, |a, u, now| { a.open_panel(&u, Some("settings"), now); });
    on!(p, on_compact_clicked, app, ui, |a, u, now| {
        if a.has_session {
            a.open_panel(&u, None, now);
        } else {
            a.open_spotify();
        }
    });
    on!(p, on_escape, app, ui, |a, u, now| { a.close_panel(&u, now); });
    on!(p, on_quit, app, ui, |a, u, now| { let _ = slint::quit_event_loop(); });
    on!(p, on_save_client_id, app, ui, |a, u, now, id: slint::SharedString| { a.save_client_id(&u, id.as_str(), now); });
    on!(p, on_reset_client_id, app, ui, |a, u, now| { a.save_client_id(&u, "", now); });
    on!(p, on_open_dashboard, app, ui, |a, u, now| { win::open_url(spotify::DASHBOARD); });
    on!(p, on_set_autostart, app, ui, |a, u, now, on: bool| { a.set_autostart(&u, on); });
    on!(p, on_set_auto_update, app, ui, |a, u, now, on: bool| { a.set_auto_update(&u, on); });
    on!(p, on_check_update, app, ui, |a, u, now| {
        if let Some(t) = &a.updater {
            let _ = t.send(update::Cmd::Check);
        }
    });
    on!(p, on_install_update, app, ui, |a, u, now| {
        a.install_now = true;
        if a.pending_update.is_none() {
            if let Some(t) = &a.updater {
                let _ = t.send(update::Cmd::Download);
            }
        }
    });

    on!(tray, on_show_dock, app, ui, |a, u, now| {
        a.open_panel(&u, Some("now"), now);
        a.hold_until = Some(now + Duration::from_secs(4));
    });
    on!(tray, on_show_settings, app, ui, |a, u, now| { a.open_panel(&u, Some("settings"), now); });
    on!(tray, on_quit, app, ui, |a, u, now| { let _ = slint::quit_event_loop(); });

    // Ctrl + Alt + Espace : la recherche (ou les réglages tant que Spotify n'est pas connecté).
    let hotkeys = GlobalHotKeyManager::new().ok();
    let search_key = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::Space);
    if let Some(m) = &hotkeys {
        let _ = m.register(search_key);
    }
    let search_id = search_key.id();

    let timer = Timer::default();
    {
        let app = app.clone();
        let weak = ui.as_weak();
        timer.start(TimerMode::Repeated, Duration::from_millis(30), move || {
            let Some(ui) = weak.upgrade() else { return };
            let now = Instant::now();
            let mut a = app.borrow_mut();
            while let Ok(s) = media_rx.try_recv() {
                a.on_media(&ui, s, now);
            }
            while let Ok(e) = web_rx.try_recv() {
                a.on_web(&ui, e, now);
            }
            while let Ok(e) = upd_rx.try_recv() {
                a.on_update(&ui, e);
            }
            while let Ok(ev) = GlobalHotKeyEvent::receiver().try_recv() {
                if ev.id == search_id && ev.state == HotKeyState::Pressed {
                    let view = if a.connected { "search" } else { "settings" };
                    a.open_panel(&ui, Some(view), now);
                }
            }
            a.tick(&ui, now);
        });
    }

    ui.show()?;
    slint::run_event_loop()?;
    drop(hotkeys);
    drop(tray);
    Ok(())
}
