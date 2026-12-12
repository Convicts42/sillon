//! Installation par utilisateur, sans droits administrateur :
//! %LOCALAPPDATA%\Programs\Sillon\sillon.exe, démarrage avec Windows (clé Run),
//! entrée dans « Applications installées », désinstallation et instance unique.

use std::path::{Path, PathBuf};

use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD, REG_SZ,
    RRF_RT_REG_SZ,
};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDYES, MB_ICONINFORMATION, MB_ICONQUESTION, MB_YESNO};

pub const EXE: &str = "sillon.exe";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Sillon";
const VALUE: &str = "Sillon";

pub fn dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Programs")
        .join("Sillon")
}

pub fn exe() -> PathBuf {
    dir().join(EXE)
}

pub fn current_exe() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}

fn same(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").to_lowercase();
    norm(a) == norm(b)
}

/// Vrai quand l'exe tourne depuis son emplacement d'installation.
pub fn is_installed_copy() -> bool {
    same(&current_exe(), &exe())
}

/// Copie de développement (cargo run, dossier target) : ni installation ni mise à jour.
pub fn is_dev_copy() -> bool {
    cfg!(debug_assertions) || current_exe().components().any(|c| c.as_os_str().eq_ignore_ascii_case("target"))
}

// ---------- Registre (HKCU) ----------

fn set_string(key: &str, name: &str, value: &str) -> bool {
    let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            &HSTRING::from(name),
            REG_SZ.0,
            Some(wide.as_ptr() as *const _),
            (wide.len() * 2) as u32,
        )
        .is_ok()
    }
}

fn set_dword(key: &str, name: &str, value: u32) {
    unsafe {
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            &HSTRING::from(name),
            REG_DWORD.0,
            Some(&value as *const u32 as *const _),
            4,
        );
    }
}

fn get_string(key: &str, name: &str) -> Option<String> {
    unsafe {
        let mut buf = vec![0u16; 1024];
        let mut len = (buf.len() * 2) as u32;
        let r = RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            &HSTRING::from(name),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut len),
        );
        if r.is_err() {
            return None;
        }
        let n = (len as usize / 2).saturating_sub(1);
        Some(String::from_utf16_lossy(&buf[..n]))
    }
}

pub fn autostart_enabled() -> bool {
    get_string(RUN_KEY, VALUE).is_some()
}

pub fn set_autostart(on: bool) -> bool {
    if on {
        set_string(RUN_KEY, VALUE, &format!("\"{}\"", current_exe().display()))
    } else {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(RUN_KEY), &HSTRING::from(VALUE)).is_ok() }
    }
}

fn write_uninstall_entry() {
    let exe = exe();
    let k = UNINSTALL_KEY;
    set_string(k, "DisplayName", "Sillon");
    set_string(k, "DisplayVersion", env!("CARGO_PKG_VERSION"));
    set_string(k, "Publisher", "Sillon");
    set_string(k, "DisplayIcon", &format!("{},0", exe.display()));
    set_string(k, "InstallLocation", &dir().display().to_string());
    set_string(k, "UninstallString", &format!("\"{}\" --uninstall", exe.display()));
    set_string(k, "QuietUninstallString", &format!("\"{}\" --uninstall --quiet", exe.display()));
    set_string(k, "URLInfoAbout", "https://github.com/Convicts42/sillon");
    set_dword(k, "NoModify", 1);
    set_dword(k, "NoRepair", 1);
    let size_kb = std::fs::metadata(&exe).map(|m| (m.len() / 1024) as u32).unwrap_or(0);
    set_dword(k, "EstimatedSize", size_kb);
}

/// Met à jour la version affichée dans « Applications installées » après une mise à jour.
pub fn refresh_uninstall_entry() {
    if is_installed_copy() {
        write_uninstall_entry();
    }
}

// ---------- Processus ----------

/// Arrête les autres instances de Sillon (même nom d'exe), pour pouvoir remplacer le fichier.
pub fn stop_other_instances() {
    let me = unsafe { GetCurrentProcessId() };
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut pids = Vec::new();
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                if e.th32ProcessID != me && String::from_utf16_lossy(&e.szExeFile[..len]).eq_ignore_ascii_case(EXE) {
                    pids.push(e.th32ProcessID);
                }
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        for pid in pids {
            if let Ok(h) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                if image_path(h).is_some_and(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(EXE))) {
                    let _ = TerminateProcess(h, 0);
                    let _ = WaitForSingleObject(h, 3000);
                }
                let _ = CloseHandle(h);
            }
        }
    }
}

unsafe fn image_path(h: HANDLE) -> Option<PathBuf> {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    unsafe { QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len).ok()? };
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
}

/// Instance unique : renvoie `None` si Sillon tourne déjà. Garder le jeton pendant toute la vie de l'app.
pub struct InstanceGuard(#[allow(dead_code)] HANDLE);

/// `wait` : délai pendant lequel on attend que l'instance précédente se ferme (après une mise à jour).
pub fn single_instance(wait: std::time::Duration) -> Option<InstanceGuard> {
    let until = std::time::Instant::now() + wait;
    loop {
        unsafe {
            let h = CreateMutexW(None, true, &HSTRING::from("Local\\Sillon.Instance")).ok()?;
            if GetLastError() != ERROR_ALREADY_EXISTS {
                return Some(InstanceGuard(h));
            }
            let _ = CloseHandle(h);
        }
        if std::time::Instant::now() >= until {
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

pub fn spawn(path: &Path, args: &[&str]) -> bool {
    std::process::Command::new(path).args(args).spawn().is_ok()
}

// ---------- Installation / désinstallation ----------

/// Copie l'exe courant à son emplacement d'installation, l'inscrit et le lance. Renvoie vrai si
/// l'instance courante doit s'arrêter (l'exemplaire installé a pris le relais).
pub fn install_from_download() -> bool {
    let first_install = get_string(UNINSTALL_KEY, "DisplayName").is_none();
    stop_other_instances();
    let target = exe();
    if std::fs::create_dir_all(dir()).is_err() {
        return false;
    }
    // Un exe en cours d'exécution ne peut être écrasé, mais il peut être renommé.
    let old = dir().join("sillon.old.exe");
    if target.exists() {
        let _ = std::fs::remove_file(&old);
        let _ = std::fs::rename(&target, &old);
    }
    if std::fs::copy(current_exe(), &target).is_err() {
        return false;
    }
    write_uninstall_entry();
    if first_install || autostart_enabled() {
        set_string(RUN_KEY, VALUE, &format!("\"{}\"", target.display()));
    }
    spawn(&target, &["--welcome"])
}

/// Supprime les restes d'une mise à jour (l'ancien exe renommé).
pub fn cleanup_old() {
    let old = dir().join("sillon.old.exe");
    for _ in 0..10 {
        if !old.exists() || std::fs::remove_file(&old).is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
}

fn message(text: &str, flags: windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_STYLE) -> bool {
    unsafe { MessageBoxW(None, &HSTRING::from(text), &HSTRING::from("Sillon"), flags) == IDYES }
}

pub fn uninstall(quiet: bool) {
    if !quiet && !message("Désinstaller Sillon ?\n\nTes réglages et ta connexion Spotify seront supprimés.", MB_YESNO | MB_ICONQUESTION) {
        return;
    }
    stop_other_instances();
    unsafe {
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(RUN_KEY), &HSTRING::from(VALUE));
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(UNINSTALL_KEY));
    }
    let _ = std::fs::remove_dir_all(crate::config::dir());
    // Le dossier contient l'exe en cours : on le supprime juste après la fin du processus.
    let d = dir();
    if d.exists() {
        let cmd = format!("ping 127.0.0.1 -n 3 > nul & rmdir /s /q \"{}\"", d.display());
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = std::process::Command::new("cmd").args(["/c", &cmd]).creation_flags(CREATE_NO_WINDOW).spawn();
    }
    if !quiet {
        message("Sillon a été désinstallé.", MB_ICONINFORMATION);
    }
}
