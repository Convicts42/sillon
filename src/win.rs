//! Petites aides Win32 : style de la fenêtre, placement, curseur, plein écran.

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::core::HSTRING;
use windows::Win32::Graphics::Gdi::{
    CreateRectRgn, GetMonitorInfoW, MonitorFromPoint, SetWindowRgn, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::Registry::{RegCloseKey, RegOpenKeyExW, HKEY, HKEY_CLASSES_ROOT, KEY_READ};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetCursorPos, GetDesktopWindow, GetForegroundWindow, GetShellWindow, GetWindowLongPtrW,
    GetWindowRect, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_EXSTYLE, GWL_STYLE,
    HWND_TOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE,
    WS_CAPTION, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP,
    WS_SYSMENU, WS_THICKFRAME,
};

pub fn hwnd_of(window: &slint::Window) -> Option<HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = window.window_handle();
    let wh = handle.window_handle().ok()?;
    match wh.as_raw() {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut core::ffi::c_void)),
        _ => None,
    }
}

/// Empêche Windows de peindre un cadre classique (barre de titre blanche « Sillon ») dans la fenêtre :
/// avec une région de fenêtre, le rendu du cadre par DWM est coupé et Windows le dessine lui-même,
/// par-dessus le contenu que Slint ne repeint pas forcément.
pub fn suppress_frame(hwnd: HWND) {
    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
        const WM_NCPAINT: u32 = 0x0085;
        const WM_NCACTIVATE: u32 = 0x0086;
        unsafe {
            match msg {
                WM_NCPAINT => LRESULT(0),
                // lParam = -1 : traiter l'activation sans repeindre le cadre.
                WM_NCACTIVATE => DefSubclassProc(hwnd, msg, wp, LPARAM(-1)),
                _ => DefSubclassProc(hwnd, msg, wp, lp),
            }
        }
    }
    unsafe {
        let _ = SetWindowSubclass(hwnd, Some(proc), 0x5111, 0);
    }
}

/// Fenêtre outil (hors barre des tâches). `noactivate` : ne vole jamais le focus au clic.
pub fn set_styles(hwnd: HWND, noactivate: bool) {
    unsafe {
        // Aucun cadre : avec une région de fenêtre, Windows dessinerait sinon une barre de titre
        // classique (blanche, avec ×) dès que la fenêtre prend le focus.
        let frame = (WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX).0 as isize;
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        SetWindowLongPtrW(hwnd, GWL_STYLE, (style & !frame) | WS_POPUP.0 as isize);
        let mut ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        ex |= WS_EX_TOOLWINDOW.0 as isize;
        ex &= !(WS_EX_APPWINDOW.0 as isize);
        if noactivate {
            ex |= WS_EX_NOACTIVATE.0 as isize;
        } else {
            ex &= !(WS_EX_NOACTIVATE.0 as isize);
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

/// Masquer puis réafficher pour que la barre des tâches oublie le bouton.
pub fn refresh_taskbar(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
}

pub fn place(hwnd: HWND, x: i32, y: i32, w: i32, h: i32) {
    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE);
    }
}

pub fn activate(hwnd: HWND) {
    unsafe {
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn foreground() -> HWND {
    unsafe { GetForegroundWindow() }
}

pub fn cursor() -> Option<(i32, i32)> {
    unsafe {
        let mut p = POINT::default();
        GetCursorPos(&mut p).ok()?;
        Some((p.x, p.y))
    }
}

pub fn primary_monitor() -> RECT {
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut info).as_bool() {
            info.rcMonitor
        } else {
            RECT { left: 0, top: 0, right: 1920, bottom: 1080 }
        }
    }
}

/// Vrai si la fenêtre au premier plan couvre tout l'écran (jeu, vidéo).
pub fn fullscreen_on(own: Option<HWND>, mon: &RECT) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() || Some(fg) == own || fg == GetShellWindow() || fg == GetDesktopWindow() {
            return false;
        }
        let mut class = [0u16; 64];
        let n = GetClassNameW(fg, &mut class).max(0) as usize;
        let name = String::from_utf16_lossy(&class[..n]);
        if matches!(
            name.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "XamlExplorerHostIslandWindow"
        ) {
            return false;
        }
        let mut r = RECT::default();
        if GetWindowRect(fg, &mut r).is_err() {
            return false;
        }
        r.left <= mon.left && r.top <= mon.top && r.right >= mon.right && r.bottom >= mon.bottom
    }
}

pub fn open_url(url: &str) {
    let _ = std::process::Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn();
}

/// Limite la zone visible et cliquable de la fenêtre : hors de ce rectangle, les clics
/// traversent vers les fenêtres en dessous. Coordonnées en pixels, relatives à la fenêtre.
pub fn set_region(hwnd: HWND, x0: i32, y0: i32, x1: i32, y1: i32) {
    unsafe {
        let rgn = CreateRectRgn(x0, y0, x1, y1);
        // Le système prend possession de la région.
        SetWindowRgn(hwnd, Some(rgn), true);
    }
}

/// Spotify est-il installé ? (protocole spotify:, version classique ou version Microsoft Store)
pub fn spotify_installed() -> bool {
    let protocol = unsafe {
        let mut key = HKEY::default();
        let ok = RegOpenKeyExW(HKEY_CLASSES_ROOT, &HSTRING::from("spotify"), None, KEY_READ, &mut key).is_ok();
        if ok {
            let _ = RegCloseKey(key);
        }
        ok
    };
    let classic = std::env::var_os("APPDATA")
        .map(|a| std::path::Path::new(&a).join("Spotify").join("Spotify.exe").exists())
        .unwrap_or(false);
    protocol || classic
}
