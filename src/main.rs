#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod library;
mod quiet;
mod steam;
mod tray;
mod win;

use std::path::PathBuf;

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let dir = base.join("SteamLarp");
    if !dir.exists() {
        // Renamed from SteamFarm: keep the old settings, names and covers.
        let old = base.join("SteamFarm");
        if old.exists() && std::fs::rename(&old, &dir).is_err() {
            let _ = std::fs::create_dir_all(&dir);
            for f in ["names.json", "hide_toasts", "farm.txt"] {
                let _ = std::fs::copy(old.join(f), dir.join(f));
            }
        }
    }
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// The exe that idles and starts with Windows: a copy in the data folder, so the
/// downloaded exe can be moved or deleted while SteamLarp keeps farming.
pub fn stable_exe() -> PathBuf {
    static EXE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    EXE.get_or_init(|| {
        let dst = data_dir().join("SteamLarp.exe");
        let Ok(cur) = std::env::current_exe() else { return dst };
        if cur == dst {
            return dst;
        }
        // Old copies left by earlier swaps; ones still in use stay until next time.
        for e in std::fs::read_dir(data_dir()).into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().ends_with(".old") {
                let _ = std::fs::remove_file(e.path());
            }
        }
        let meta = |p: &PathBuf| std::fs::metadata(p).ok().map(|m| (m.len(), m.modified().ok()));
        if meta(&cur).map(|m| m.0) != meta(&dst).map(|m| m.0) || meta(&cur).and_then(|m| m.1) > meta(&dst).and_then(|m| m.1) {
            // Copy beside it, then swap: the current copy may be in use by running idles.
            let tmp = dst.with_extension("new");
            if std::fs::copy(&cur, &tmp).is_ok() {
                let _ = std::fs::rename(&dst, dst.with_extension(format!("{}.old", std::process::id())));
                let _ = std::fs::rename(&tmp, &dst);
            }
        }
        if dst.exists() { dst } else { cur }
    })
    .clone()
}

fn main() {
    if let Some(mode) = std::env::args().nth(1).filter(|a| a.starts_with("--") && a != "--tray") {
        std::process::exit(steam::run_child(&mode));
    }
    if !win::claim_single_instance() {
        // Already running: bring that window up instead of opening a second SteamLarp.
        // Started by Windows at logon (--tray) it stays quiet and just exits.
        if !std::env::args().any(|a| a == "--tray") {
            win::show_running_instance();
        }
        return;
    }
    app::run();
}

#[cfg(test)]
mod tests {
    use crate::library::launching;
    use crate::steam::Achievement;

    #[test]
    fn launch_lines_in_steam_log() {
        assert_eq!(launching("[2026-12-24 00:18:57] GameAction [AppID 730, ActionID 2] : LaunchApp changed task to UpdatingAppInfo with \"\""), Some(730));
        assert_eq!(launching("[2026-12-24 00:14:46] Game process added : AppID 730 \"SteamLarp.exe --idle\", ProcID 3292, IP 0.0.0.0:0"), None);
    }

    #[test]
    fn achievement_line_roundtrip() {
        let a = Achievement { api: "ACH_1".into(), title: "Tab\there".into(), desc: "d".into(), hidden: true, unlocked: true, time: 42, protected: true };
        let b = Achievement::from_line(&a.to_line()).unwrap();
        assert_eq!((b.api.as_str(), b.title.as_str(), b.hidden, b.unlocked, b.time, b.protected), ("ACH_1", "Tab here", true, true, 42, true));
    }
}
