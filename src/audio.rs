//! Volume : celui de la session audio de Spotify dans le mixeur Windows,
//! ou à défaut le volume général. À appeler depuis un thread COM (MTA).

use std::time::{Duration, Instant};

use windows::core::Interface;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume,
    MMDeviceEnumerator,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};

#[derive(Default)]
pub struct AppVolume {
    session: Option<ISimpleAudioVolume>,
    endpoint: Option<IAudioEndpointVolume>,
    scanned: Option<Instant>,
}

impl AppVolume {
    fn ensure(&mut self) {
        let stale = match self.scanned {
            None => true,
            // Sans session Spotify, on recherche régulièrement (elle apparaît au premier son).
            Some(t) => self.session.is_none() && t.elapsed() > Duration::from_secs(4),
        };
        if stale {
            self.rescan();
        }
    }

    fn rescan(&mut self) {
        self.scanned = Some(Instant::now());
        self.session = None;
        self.endpoint = None;
        unsafe {
            let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else {
                return;
            };
            let Ok(dev) = en.GetDefaultAudioEndpoint(eRender, eConsole) else {
                return;
            };
            self.endpoint = dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok();
            let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                return;
            };
            let Ok(list) = mgr.GetSessionEnumerator() else {
                return;
            };
            let count = list.GetCount().unwrap_or(0);
            for i in 0..count {
                let Ok(ctl) = list.GetSession(i) else { continue };
                let Ok(c2) = ctl.cast::<IAudioSessionControl2>() else { continue };
                let pid = c2.GetProcessId().unwrap_or(0);
                if pid != 0 && process_name(pid).eq_ignore_ascii_case("spotify.exe") {
                    self.session = ctl.cast::<ISimpleAudioVolume>().ok();
                    break;
                }
            }
        }
    }

    pub fn get(&mut self) -> Option<f32> {
        self.ensure();
        unsafe {
            if let Some(s) = &self.session {
                match s.GetMasterVolume() {
                    Ok(v) => return Some(v),
                    Err(_) => self.scanned = None,
                }
            }
            self.endpoint.as_ref().and_then(|e| e.GetMasterVolumeLevelScalar().ok())
        }
    }

    pub fn set(&mut self, v: f32) {
        self.ensure();
        let v = v.clamp(0.0, 1.0);
        unsafe {
            if let Some(s) = &self.session {
                if s.SetMasterVolume(v, std::ptr::null()).is_ok() {
                    return;
                }
                self.scanned = None;
            }
            if let Some(e) = &self.endpoint {
                let _ = e.SetMasterVolumeLevelScalar(v, std::ptr::null());
            }
        }
    }
}

fn process_name(pid: u32) -> String {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if !ok {
            return String::new();
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit(['\\', '/']).next().unwrap_or_default().to_string()
    }
}

pub fn process_running(exe: &str) -> bool {
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return false;
        };
        let mut e = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = false;
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                if String::from_utf16_lossy(&e.szExeFile[..len]).eq_ignore_ascii_case(exe) {
                    found = true;
                    break;
                }
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        found
    }
}
