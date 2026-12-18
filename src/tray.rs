//! Tray icon (Shell_NotifyIcon on its own thread) and "start with Windows" (HKCU Run key).

use eframe::egui;
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIcon, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW, GetCursorPos,
    GetMessageW, HICON, MF_SEPARATOR, MF_STRING, MSG, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenu, WINDOW_EX_STYLE, WM_APP, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW, WS_OVERLAPPED,
};
use windows::core::{HSTRING, w};

pub enum TrayEvent {
    Show,
    Quit,
}

const WM_TRAY: u32 = WM_APP + 1;
/// Sent by a second SteamLarp started while this one runs: bring the window up.
pub const WM_SHOW_EXISTING: u32 = WM_APP + 2;
pub const TRAY_CLASS: windows::core::PCWSTR = w!("SteamLarpTray");
const ID_OPEN: usize = 1;
const ID_QUIT: usize = 2;
const SIZE: usize = 32;

struct Shared {
    tx: Mutex<Sender<TrayEvent>>,
    ctx: egui::Context,
    nid: Mutex<Option<NOTIFYICONDATAW>>,
    taskbar_created: u32,
}
// NOTIFYICONDATAW holds raw handles; they are only used with the shell API.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

static SHARED: OnceLock<Shared> = OnceLock::new();

/// The app icon, 32x32 RGBA: a sage rounded square with a dark "play" triangle.
pub fn icon_rgba() -> Vec<u8> {
    let (g, d) = ([138u8, 190, 164], [17u8, 17, 19]);
    let mut px = Vec::with_capacity(SIZE * SIZE * 4);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            // Rounded square, corner radius 7.
            let cx = fx.clamp(7.0, SIZE as f32 - 7.0);
            let cy = fy.clamp(7.0, SIZE as f32 - 7.0);
            let inside = (fx - cx).powi(2) + (fy - cy).powi(2) <= 49.0;
            // Triangle pointing right: x from 12 to 23, y between the two edges.
            let tri = (12.0..=23.0).contains(&fx) && (fy - 16.0).abs() <= (23.0 - fx) * 0.62;
            let c = if tri { d } else { g };
            px.extend_from_slice(&[c[0], c[1], c[2], if inside { 255 } else { 0 }]);
        }
    }
    px
}

fn make_hicon() -> HICON {
    // CreateIcon wants BGRA rows and an AND mask; alpha in the colour bits does the shape.
    let bgra: Vec<u8> = icon_rgba().chunks(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
    let and = vec![0u8; SIZE * SIZE / 8];
    unsafe {
        let inst = GetModuleHandleW(None).ok().map(|m| m.into());
        CreateIcon(inst, SIZE as i32, SIZE as i32, 1, 32, and.as_ptr(), bgra.as_ptr()).unwrap_or_default()
    }
}

fn send(ev: TrayEvent) {
    if let Some(s) = SHARED.get() {
        let _ = s.tx.lock().unwrap().send(ev);
        s.ctx.request_repaint();
    }
}

fn add_icon() -> bool {
    let Some(s) = SHARED.get() else { return false };
    let nid = s.nid.lock().unwrap();
    nid.as_ref().is_some_and(|n| unsafe { Shell_NotifyIconW(NIM_ADD, n).as_bool() })
}

unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if m == WM_TRAY {
            match l.0 as u32 {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => send(TrayEvent::Show),
                WM_RBUTTONUP => {
                    if let Ok(menu) = CreatePopupMenu() {
                        let _ = AppendMenuW(menu, MF_STRING, ID_OPEN, w!("Open SteamLarp"));
                        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
                        let _ = AppendMenuW(menu, MF_STRING, ID_QUIT, w!("Quit (stops farming)"));
                        let mut pt = POINT::default();
                        let _ = GetCursorPos(&mut pt);
                        let _ = SetForegroundWindow(h); // so the menu closes when clicking elsewhere
                        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, None, h, None).0 as usize;
                        let _ = DestroyMenu(menu);
                        match cmd {
                            ID_OPEN => send(TrayEvent::Show),
                            ID_QUIT => send(TrayEvent::Quit),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            return LRESULT(0);
        }
        if m == WM_SHOW_EXISTING {
            send(TrayEvent::Show);
            return LRESULT(0);
        }
        if SHARED.get().is_some_and(|s| s.taskbar_created != 0 && m == s.taskbar_created) {
            add_icon(); // Explorer restarted: put the icon back
        }
        DefWindowProcW(h, m, w, l)
    }
}

/// Creates the tray icon on a thread with its own message loop.
pub fn start(tx: Sender<TrayEvent>, ctx: egui::Context) {
    std::thread::spawn(move || unsafe {
        let inst = GetModuleHandleW(None).ok().map(|m| m.into());
        let class = TRAY_CLASS;
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst.unwrap_or_default(), lpszClassName: class, ..Default::default() };
        RegisterClassW(&wc);
        let Ok(hwnd) = CreateWindowExW(WINDOW_EX_STYLE(0), class, w!("SteamLarp"), WS_OVERLAPPED, 0, 0, 0, 0, None, None, inst, None) else {
            return;
        };
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: make_hicon(),
            ..Default::default()
        };
        for (d, s) in nid.szTip.iter_mut().zip("SteamLarp".encode_utf16()) {
            *d = s;
        }
        let _ = SHARED.set(Shared {
            tx: Mutex::new(tx),
            ctx,
            nid: Mutex::new(Some(nid)),
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
        });
        // At logon the taskbar may not exist yet: keep trying for two minutes.
        for _ in 0..120 {
            if add_icon() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    });
}

/// Shows a Windows notification from the tray icon. Windows drops it silently when
/// notifications are turned off, so it is never the only notice.
pub fn notify(title: &str, text: &str) {
    let Some(s) = SHARED.get() else { return };
    let Some(mut n) = *s.nid.lock().unwrap() else { return };
    n.uFlags = NIF_INFO;
    n.dwInfoFlags = NIIF_INFO;
    for (d, c) in n.szInfoTitle.iter_mut().zip(title.encode_utf16().take(63)) {
        *d = c;
    }
    for (d, c) in n.szInfo.iter_mut().zip(text.encode_utf16().take(255)) {
        *d = c;
    }
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &n);
    }
}

/// Removes the icon now, so it does not linger in the tray after exit.
pub fn remove() {
    if let Some(s) = SHARED.get() {
        if let Some(n) = s.nid.lock().unwrap().as_ref() {
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, n);
            }
        }
    }
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "SteamLarp";

fn run_command() -> Option<String> {
    Some(format!("\"{}\" --tray", crate::stable_exe().display()))
}

pub fn autostart_enabled() -> bool {
    crate::win::reg_string(RUN_KEY, RUN_VALUE).is_some()
}

/// Adds or removes SteamLarp from the programs Windows starts at logon.
pub fn set_autostart(on: bool) -> bool {
    unsafe {
        if !on {
            return RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(RUN_KEY), &HSTRING::from(RUN_VALUE)).is_ok();
        }
        let Some(cmd) = run_command() else { return false };
        let data: Vec<u16> = cmd.encode_utf16().chain([0]).collect();
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(RUN_KEY),
            &HSTRING::from(RUN_VALUE),
            REG_SZ.0,
            Some(data.as_ptr() as _),
            (data.len() * 2) as u32,
        )
        .is_ok()
    }
}

/// If the exe was moved, point the startup entry at the new path.
pub fn refresh_autostart() {
    if autostart_enabled() && crate::win::reg_string(RUN_KEY, RUN_VALUE) != run_command() {
        set_autostart(true);
    }
}
