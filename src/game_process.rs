//! Finds and closes a Fortnite client running on this PC.
//!
//! The game uploads its own `ClientSettings.Sav` when it exits normally, which would overwrite a
//! file the app just copied. So before any write the client is *terminated* (not asked to close):
//! a terminated process gets no chance to upload.

use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameProcess {
    pub pid: u32,
    pub name: String,
}

/// `FortniteClient-Win64-Shipping.exe` and its anti-cheat variants (`_EAC`, `_BE`, `_EAC_EOS`, …),
/// plus `FortniteLauncher.exe` / `FortniteBootstrapper.exe`, which can start the client again.
pub fn is_fortnite_exe(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    is_game_client(&n) || n == "fortnitelauncher.exe" || n == "fortnitebootstrapper.exe"
}

/// The game itself (the process that uploads settings on exit), incl. anti-cheat stubs.
fn is_game_client(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("fortniteclient-") && n.ends_with(".exe")
}

/// Fortnite processes currently running on this PC.
pub fn find_running() -> Vec<GameProcess> {
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e);
        while ok != 0 {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(260);
            let name = String::from_utf16_lossy(&e.szExeFile[..len]);
            if is_fortnite_exe(&name) {
                out.push(GameProcess {
                    pid: e.th32ProcessID,
                    name,
                });
            }
            ok = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    out
}

fn terminate(pid: u32) -> Result<HANDLE, String> {
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, pid);
        if h.is_null() {
            return Err(format!(
                "no permission to close process {pid} (Fortnite may be running as administrator)"
            ));
        }
        if TerminateProcess(h, 1) == 0 {
            CloseHandle(h);
            return Err(format!("could not close process {pid}"));
        }
        Ok(h)
    }
}

/// Terminates every Fortnite process and waits until they are gone. Returns how many were
/// closed. On failure nothing should be written to the cloud: the game may still upload.
pub fn close_all(timeout: Duration) -> Result<Vec<GameProcess>, String> {
    let running = find_running();
    if running.is_empty() {
        return Ok(running);
    }
    // Launcher/bootstrapper first, so they can't start a new client while we close the old one.
    let mut order = running.clone();
    order.sort_by_key(|p| is_game_client(&p.name));
    let mut handles = Vec::new();
    let mut errors = Vec::new();
    for p in &order {
        match terminate(p.pid) {
            Ok(h) => handles.push(h),
            Err(e) => errors.push(format!("{}: {e}", p.name)),
        }
    }
    let deadline = Instant::now() + timeout;
    for h in handles {
        let left = deadline
            .saturating_duration_since(Instant::now())
            .as_millis() as u32;
        unsafe {
            WaitForSingleObject(h, left);
            CloseHandle(h);
        }
    }
    // Trust the process list, not the return codes. Anti-cheat stubs we may not be allowed to
    // kill exit on their own once the game is gone, so wait for the game to disappear.
    let clients = || -> Vec<GameProcess> {
        find_running()
            .into_iter()
            .filter(|p| is_game_client(&p.name))
            .collect()
    };
    let mut still = clients();
    while !still.is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(250));
        still = clients();
    }
    if !still.is_empty() {
        let names: Vec<_> = still.iter().map(|p| p.name.as_str()).collect();
        let why = if errors.is_empty() {
            String::new()
        } else {
            format!(" ({})", errors.join("; "))
        };
        return Err(format!(
            "Fortnite is still running ({}){why}. Close it yourself and try again; nothing was changed.",
            names.join(", ")
        ));
    }
    Ok(running)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_fortnite_processes() {
        for yes in [
            "FortniteClient-Win64-Shipping.exe",
            "FortniteClient-Win64-Shipping_EAC.exe",
            "FortniteClient-Win64-Shipping_BE.exe",
            "FortniteClient-Win64-Shipping_EAC_EOS.exe",
            "fortniteclient-win64-shipping.EXE",
            "FortniteLauncher.exe",
            "FortniteBootstrapper.exe",
        ] {
            assert!(is_fortnite_exe(yes), "{yes}");
        }
        for no in [
            "FortniteSettingsTransfer.exe",
            "FortniteFriendCleaner.exe",
            "EpicGamesLauncher.exe",
            "EasyAntiCheat.exe",
            "FortniteClient",
            "notepad.exe",
        ] {
            assert!(!is_fortnite_exe(no), "{no}");
        }
        assert!(is_game_client("FortniteClient-Win64-Shipping_EAC_EOS.exe"));
        assert!(!is_game_client("FortniteLauncher.exe"));
    }

    /// Read-only: lists processes, never closes anything.
    #[test]
    fn process_list_does_not_include_this_test() {
        assert!(find_running().iter().all(|p| is_fortnite_exe(&p.name)));
    }
}
