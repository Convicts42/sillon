//! Lecture locale via les contrôles média de Windows (GSMTC) : titre, pochette,
//! progression et commandes, sans compte. Tourne dans son propre thread COM.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use slint::{Rgba8Pixel, SharedPixelBuffer};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionMediaProperties as Props,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Media::MediaPlaybackAutoRepeatMode;
use windows::Storage::Streams::DataReader;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

use crate::{accent, audio};

pub enum Cmd {
    TogglePlay,
    Next,
    Prev,
    Shuffle(bool),
    Repeat(bool),
    Volume(f32),
}

pub enum CoverUpdate {
    Set { buf: SharedPixelBuffer<Rgba8Pixel>, accent: [u8; 3] },
    Clear,
}

pub struct Snapshot {
    pub has_session: bool,
    pub spotify_running: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: f64,
    pub position: f64,
    pub sampled: Instant,
    pub playing: bool,
    pub shuffle: Option<bool>,
    pub repeat: Option<bool>,
    pub can_prev: bool,
    pub can_next: bool,
    pub can_shuffle: bool,
    pub can_repeat: bool,
    pub volume: Option<f32>,
    pub cover: Option<CoverUpdate>,
}

impl Snapshot {
    fn empty() -> Self {
        Self {
            has_session: false,
            spotify_running: false,
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            duration: 0.0,
            position: 0.0,
            sampled: Instant::now(),
            playing: false,
            shuffle: None,
            repeat: None,
            can_prev: true,
            can_next: true,
            can_shuffle: false,
            can_repeat: false,
            volume: None,
            cover: None,
        }
    }
}

pub fn spawn(tx: Sender<Snapshot>) -> Sender<Cmd> {
    let (ctx, crx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("media".into())
        .spawn(move || Worker::default().run(tx, crx))
        .expect("thread média");
    ctx
}

#[derive(Default)]
struct Worker {
    manager: Option<Manager>,
    volume: audio::AppVolume,
    cover_key: String,
    cover_sig: u64,
    cover_check: Option<Instant>,
    cover_tries: u8,
    spotify_running: bool,
    proc_check: Option<Instant>,
}

impl Worker {
    fn run(&mut self, tx: Sender<Snapshot>, rx: Receiver<Cmd>) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        loop {
            let mut cmds = Vec::new();
            match rx.recv_timeout(Duration::from_millis(350)) {
                Ok(c) => cmds.push(c),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            while let Ok(c) = rx.try_recv() {
                cmds.push(c);
            }
            if self.manager.is_none() {
                self.manager = Manager::RequestAsync().and_then(|op| op.join()).ok();
            }
            let session = self.manager.as_ref().and_then(pick_session);
            let mut volume = None;
            for c in cmds {
                match c {
                    Cmd::Volume(v) => volume = Some(v),
                    other => {
                        if let Some(s) = &session {
                            exec(s, other);
                        }
                    }
                }
            }
            if let Some(v) = volume {
                self.volume.set(v);
            }
            let snap = self.snapshot(session.as_ref());
            if tx.send(snap).is_err() {
                return;
            }
        }
    }

    fn snapshot(&mut self, session: Option<&Session>) -> Snapshot {
        let now = Instant::now();
        let mut snap = Snapshot::empty();
        if self.proc_check.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
            self.spotify_running = audio::process_running("spotify.exe");
            self.proc_check = Some(now);
        }
        snap.spotify_running = self.spotify_running;
        snap.volume = self.volume.get();

        let props = session.and_then(|s| s.TryGetMediaPropertiesAsync().and_then(|op| op.join()).ok());
        let (Some(s), Some(props)) = (session, props) else {
            self.clear_cover(&mut snap);
            return snap;
        };
        snap.title = props.Title().map(|h| h.to_string_lossy()).unwrap_or_default();
        snap.artist = props.Artist().map(|h| h.to_string_lossy()).unwrap_or_default();
        snap.album = props.AlbumTitle().map(|h| h.to_string_lossy()).unwrap_or_default();
        if snap.title.is_empty() && snap.artist.is_empty() {
            self.clear_cover(&mut snap);
            return snap;
        }
        snap.has_session = true;

        if let Ok(info) = s.GetPlaybackInfo() {
            snap.playing = info.PlaybackStatus().map(|st| st == Status::Playing).unwrap_or(false);
            snap.shuffle = info.IsShuffleActive().ok().and_then(|r| r.Value().ok());
            snap.repeat = info
                .AutoRepeatMode()
                .ok()
                .and_then(|r| r.Value().ok())
                .map(|m| m != MediaPlaybackAutoRepeatMode::None);
            if let Ok(c) = info.Controls() {
                snap.can_prev = c.IsPreviousEnabled().unwrap_or(true);
                snap.can_next = c.IsNextEnabled().unwrap_or(true);
                snap.can_shuffle = c.IsShuffleEnabled().unwrap_or(false);
                snap.can_repeat = c.IsRepeatEnabled().unwrap_or(false);
            }
        }

        if let Ok(tl) = s.GetTimelineProperties() {
            let start = tl.StartTime().map(|t| t.duration).unwrap_or(0);
            let end = tl.EndTime().map(|t| t.duration).unwrap_or(0);
            let pos = tl.Position().map(|t| t.duration).unwrap_or(0);
            let updated = tl.LastUpdatedTime().map(|t| t.universal_time).unwrap_or(0);
            snap.duration = (end - start).max(0) as f64 / 1e7;
            let mut p = (pos - start).max(0) as f64 / 1e7;
            if snap.playing && updated > 0 {
                let elapsed = (filetime_now() - updated) as f64 / 1e7;
                if (0.0..3600.0).contains(&elapsed) {
                    p += elapsed;
                }
            }
            snap.position = if snap.duration > 0.0 { p.min(snap.duration) } else { p };
        }
        snap.sampled = now;

        // Pochette : lue au changement de titre, puis relue deux fois (Spotify la publie parfois en retard).
        let key = format!("{}|{}|{}", snap.title, snap.artist, snap.album);
        if key != self.cover_key {
            self.cover_key = key;
            self.cover_tries = 0;
            self.cover_check = Some(now);
        }
        if self.cover_check.is_some_and(|t| now >= t) {
            match read_thumbnail(&props) {
                Some(bytes) => {
                    let sig = fnv(&bytes);
                    if sig != self.cover_sig {
                        if let Some((buf, accent)) = accent::decode_cover(&bytes, 192) {
                            self.cover_sig = sig;
                            snap.cover = Some(CoverUpdate::Set { buf, accent });
                        }
                    }
                }
                None => {
                    if self.cover_sig != 0 {
                        self.cover_sig = 0;
                        snap.cover = Some(CoverUpdate::Clear);
                    }
                }
            }
            self.cover_tries += 1;
            self.cover_check = (self.cover_tries < 3).then(|| now + Duration::from_millis(1200));
        }
        snap
    }

    fn clear_cover(&mut self, snap: &mut Snapshot) {
        if !self.cover_key.is_empty() || self.cover_sig != 0 {
            self.cover_key.clear();
            self.cover_sig = 0;
            snap.cover = Some(CoverUpdate::Clear);
        }
    }
}

fn pick_session(mgr: &Manager) -> Option<Session> {
    if let Ok(list) = mgr.GetSessions() {
        let n = list.Size().unwrap_or(0);
        for i in 0..n {
            if let Ok(s) = list.GetAt(i) {
                let id = s.SourceAppUserModelId().map(|h| h.to_string_lossy().to_lowercase()).unwrap_or_default();
                if id.contains("spotify") {
                    return Some(s);
                }
            }
        }
    }
    mgr.GetCurrentSession().ok()
}

fn exec(s: &Session, cmd: Cmd) {
    let op = match cmd {
        Cmd::TogglePlay => s.TryTogglePlayPauseAsync(),
        Cmd::Next => s.TrySkipNextAsync(),
        Cmd::Prev => s.TrySkipPreviousAsync(),
        Cmd::Shuffle(b) => s.TryChangeShuffleActiveAsync(b),
        Cmd::Repeat(b) => s.TryChangeAutoRepeatModeAsync(if b {
            MediaPlaybackAutoRepeatMode::List
        } else {
            MediaPlaybackAutoRepeatMode::None
        }),
        Cmd::Volume(_) => return,
    };
    if let Ok(op) = op {
        let _ = op.join();
    }
}

fn read_thumbnail(props: &Props) -> Option<Vec<u8>> {
    let r = props.Thumbnail().ok()?;
    let stream = r.OpenReadAsync().ok()?.join().ok()?;
    let size = stream.Size().ok()? as u32;
    if size == 0 {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream).ok()?;
    reader.LoadAsync(size).ok()?.join().ok()?;
    let mut buf = vec![0u8; size as usize];
    reader.ReadBytes(&mut buf).ok()?;
    Some(buf)
}

fn filetime_now() -> i64 {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    (d.as_nanos() / 100) as i64 + 116_444_736_000_000_000
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h.max(1)
}
