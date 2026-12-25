use crate::library::{self, Game};
use crate::steam::Achievement;
use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke, Vec2};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
use crate::quiet;
use crate::tray;
use crate::win::{self, HIDE_TOASTS};

/// Present once the user ticked "Don't show this again" on the tray notice.
fn tray_notice_flag() -> std::path::PathBuf {
    crate::data_dir().join("no_tray_notice")
}

fn hide_toasts_flag() -> std::path::PathBuf {
    crate::data_dir().join("hide_toasts")
}
const MAX_IDLE: usize = 32; // Steam only counts 32 games at once
const BG: Color32 = Color32::from_rgb(17, 17, 19);
const PANEL: Color32 = Color32::from_rgb(24, 24, 27);
const CARD: Color32 = Color32::from_rgb(32, 32, 36);
const ACCENT: Color32 = Color32::from_rgb(138, 190, 164); // soft sage
const MUTED: Color32 = Color32::from_rgb(142, 142, 150);
const DANGER: Color32 = Color32::from_rgb(222, 112, 112);

enum Msg {
    Name(u32, String),
    IdleFailed(u32, String),
    Launching(u32),
    Achievements(u32, Result<Vec<Achievement>, String>),
    Applied(u32, Result<String, String>),
    Cover(u32, Option<egui::ColorImage>),
    UnlockedAll(u32, Result<String, String>),
    Bulk { done: usize, total: usize, unlocked: u64, failed: usize },
}

struct Idle {
    child: Option<Child>,         // None while Steam has stopped it (paused)
    since: Instant,
    paused: Option<Instant>,      // when the idle stopped without us
    game_seen: Option<Instant>,   // last time the real game was running
    game_dir: Option<String>,     // install folder, to spot the real game
    resumed: bool,
}

impl Idle {
    /// Stops the idle process but keeps the game listed: `watch_idles` resumes it later.
    fn step_aside(&mut self) {
        if let Some(mut c) = self.child.take() {
            drop(c.stdin.take());
            let _ = c.kill();
            let _ = c.wait();
        }
        self.paused = Some(Instant::now());
    }
}

const RESUME_AFTER: u64 = 30;
const GAME_GONE_FOR: u64 = 15;

fn farm_file() -> std::path::PathBuf {
    crate::data_dir().join("farm.txt")
}

enum AchState {
    Loading,
    Failed(String),
    Ready { list: Vec<Achievement>, wanted: Vec<bool> },
}

pub struct App {
    games: Vec<Game>,
    names: BTreeMap<u32, String>,
    idling: HashMap<u32, Idle>,
    selected: Option<u32>,
    ach: Option<(u32, AchState)>,
    applying: bool,
    search: String,
    add_id: String,
    toast: Option<(String, bool, Instant)>,
    confirm_bulk: bool,
    tray_notice: Option<bool>,
    tray_notice_last: bool,
    close_apps_open: bool,
    shown_at: Option<Instant>,  // window content fades in from here
    hiding_at: Option<Instant>, // window content fades out, then the window hides
    detail_at: (Option<u32>, Instant), // details panel content fades in on a new game
    close_apps: Option<Vec<(quiet::OpenApp, bool)>>,
    awake: bool,
    last_watch: Instant,
    saved: Vec<u32>,
    tray_rx: Receiver<tray::TrayEvent>,
    offscreen: bool,
    hide_frames: u8, // eframe shows the window after its first frame: hide it again when started in the tray
    bulk: Option<(usize, usize, u64, usize)>, // done, total, unlocked, failed
    covers: HashMap<u32, Option<egui::TextureHandle>>, // None = decoding
    cover_tx: Sender<(u32, Option<std::path::PathBuf>)>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    ctx: egui::Context,
}

fn child(mode: &str, appid: u32) -> std::io::Result<Child> {
    Command::new(crate::stable_exe())
        .arg(mode)
        .env("SteamAppId", appid.to_string())
        .env("SteamGameId", appid.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
}

/// Runs a short-lived child, feeds it `input`, returns its stdout lines or its ERR text.
fn run_once(mode: &str, appid: u32, input: String) -> Result<Vec<String>, String> {
    if library::game_running(appid) {
        // A second process acting as a running game makes Steam log the game out.
        return Err("The game is running. Close it first.".into());
    }
    let mut c = child(mode, appid).map_err(|e| e.to_string())?;
    let mut stdin = c.stdin.take().unwrap();
    let _ = stdin.write_all(input.as_bytes());
    drop(stdin);
    let out = c.wait_with_output().map_err(|e| e.to_string())?;
    let lines: Vec<String> = String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect();
    match lines.iter().find_map(|l| l.strip_prefix("ERR\t")) {
        Some(e) => Err(e.to_string()),
        None => Ok(lines),
    }
}

fn fmt_dur(secs: u64) -> String {
    format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

fn fmt_date(unix: u32) -> String {
    // Civil date from days since 1970 (Howard Hinnant's algorithm), UTC.
    let z = unix as i64 / 86400 + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!("{d:02}/{m:02}/{y}")
}

pub fn run() {
    let hidden = std::env::args().any(|a| a == "--tray");
    let icon = egui::IconData { rgba: tray::icon_rgba(), width: 32, height: 32 };
    let mut viewport = egui::ViewportBuilder::default();
    if hidden {
        viewport = viewport.with_position([-32000.0, -32000.0]); // off screen for the one frame eframe insists on showing
    }
    let options = eframe::NativeOptions {
        viewport: viewport.with_inner_size([1180.0, 760.0]).with_min_inner_size([820.0, 520.0]).with_title("SteamLarp").with_visible(!hidden).with_icon(icon),
        ..Default::default()
    };
    let _ = eframe::run_native("SteamLarp", options, Box::new(|cc| Ok(Box::new(App::new(cc)))));
}

impl App {
    fn new(cc: &eframe::CreationContext) -> App {
        style(&cc.egui_ctx);
        HIDE_TOASTS.store(hide_toasts_flag().exists(), std::sync::atomic::Ordering::Relaxed);
        win::start_toast_hider();
        quiet::set_cpu_cap(false); // undo a cap left by a crash
        let (tx, rx) = channel();
        let (tray_tx, tray_rx) = channel();
        tray::start(tray_tx, cc.egui_ctx.clone());
        tray::refresh_autostart();
        // While hidden in the tray eframe only runs `logic` when asked: tick it.
        let tick = cc.egui_ctx.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(2));
            tick.request_repaint();
        });
        let (launch_tx, launch_ctx) = (tx.clone(), cc.egui_ctx.clone());
        std::thread::spawn(move || {
            library::watch_launches(|id| {
                let _ = launch_tx.send(Msg::Launching(id));
                launch_ctx.request_repaint();
            })
        });
        let names = library::load_names();
        let games = library::scan(&names);
        let cover_tx = cover_worker(tx.clone(), cc.egui_ctx.clone());
        let mut app = App {
            games,
            names,
            idling: HashMap::new(),
            selected: None,
            ach: None,
            applying: false,
            search: String::new(),
            add_id: String::new(),
            toast: None,
            confirm_bulk: false,
            tray_notice: None,
            tray_notice_last: false,
            close_apps_open: false,
            shown_at: Some(Instant::now()),
            hiding_at: None,
            detail_at: (None, Instant::now()),
            close_apps: None,
            awake: false,
            last_watch: Instant::now(),
            saved: Vec::new(),
            tray_rx,
            offscreen: std::env::args().any(|a| a == "--tray"),
            hide_frames: if std::env::args().any(|a| a == "--tray") { 3 } else { 0 },
            bulk: None,
            covers: HashMap::new(),
            cover_tx,
            tx,
            rx,
            ctx: cc.egui_ctx.clone(),
        };
        app.fetch_missing_names();
        let saved: Vec<u32> = std::fs::read_to_string(farm_file()).unwrap_or_default().lines().filter_map(|l| l.trim().parse().ok()).collect();
        for id in &saved {
            app.start_idle_with(*id, true);
        }
        app.saved = saved;
        app
    }

    fn fetch_missing_names(&self) {
        let missing: Vec<u32> = self.games.iter().filter(|g| g.name.is_empty()).map(|g| g.appid).collect();
        if missing.is_empty() {
            return;
        }
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            for chunk in missing.chunks(50) {
                for (id, n) in library::fetch_names(chunk) {
                    let _ = tx.send(Msg::Name(id, n));
                }
                ctx.request_repaint();
            }
        });
    }

    fn notify(&mut self, text: impl Into<String>, ok: bool) {
        self.toast = Some((text.into(), ok, Instant::now()));
    }

    fn start_idle(&mut self, appid: u32) {
        self.start_idle_with(appid, false);
    }

    /// `auto`: started by SteamLarp (saved list), so failures retry instead of dropping the game.
    fn start_idle_with(&mut self, appid: u32, auto: bool) {
        if self.idling.contains_key(&appid) {
            return;
        }
        if self.idling.len() >= MAX_IDLE {
            return self.notify(format!("Steam counts at most {MAX_IDLE} games at once"), false);
        }
        let game_dir = library::game_dir(appid);
        let now = Instant::now();
        // Never act as a game that is really running: Steam would log the game out.
        if game_dir.as_ref().is_some_and(|d| win::process_paths().iter().any(|p| p.starts_with(d.as_str()))) {
            self.idling.insert(appid, Idle { child: None, since: now, paused: Some(now), game_seen: Some(now), game_dir, resumed: true });
            return;
        }
        match self.spawn_idle(appid) {
            Ok(c) => {
                self.idling.insert(appid, Idle { child: Some(c), since: now, paused: None, game_seen: None, game_dir, resumed: auto });
            }
            Err(_) if auto => {
                self.idling.insert(appid, Idle { child: None, since: now, paused: Some(now), game_seen: None, game_dir, resumed: true });
            }
            Err(e) => self.notify(format!("Could not start: {e}"), false),
        }
    }

    fn spawn_idle(&self, appid: u32) -> std::io::Result<Child> {
        let mut c = child("--idle", appid)?;
        let out = c.stdout.take().unwrap();
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(out).read_line(&mut line);
            if !line.starts_with("OK") {
                let e = line.strip_prefix("ERR\t").unwrap_or("process exited").trim().to_string();
                let _ = tx.send(Msg::IdleFailed(appid, e));
                ctx.request_repaint();
            }
        });
        Ok(c)
    }

    fn stop_idle(&mut self, appid: u32) {
        if let Some(mut i) = self.idling.remove(&appid) {
            if let Some(mut c) = i.child.take() {
                drop(c.stdin.take()); // child exits on stdin EOF
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }

    /// Steam stops an idle when you press Stop or launch the real game. Notice that,
    /// keep out of the way while the game runs, then idle again once it is closed.
    fn watch_idles(&mut self) {
        if self.last_watch.elapsed().as_secs() < 2 || self.idling.is_empty() {
            return;
        }
        self.last_watch = Instant::now();
        let procs = win::process_paths();
        let running = |dir: &Option<String>| dir.as_ref().is_some_and(|d| procs.iter().any(|p| p.starts_with(d.as_str())));
        let mut resume = Vec::new();
        for (&appid, i) in self.idling.iter_mut() {
            let game_on = running(&i.game_dir);
            if game_on {
                i.game_seen = Some(Instant::now());
            }
            if let Some(c) = i.child.as_mut() {
                // Steam stopped it, or the real game started next to our idle: step aside at once.
                if game_on || matches!(c.try_wait(), Ok(Some(_))) {
                    i.step_aside();
                }
                continue;
            }
            let Some(paused) = i.paused else { continue };
            // Give the game time to start after Stop, and Steam time to see it closed.
            if !game_on && paused.elapsed().as_secs() >= RESUME_AFTER && i.game_seen.is_none_or(|t| t.elapsed().as_secs() >= GAME_GONE_FOR) {
                resume.push(appid);
            }
        }
        for appid in resume {
            match self.spawn_idle(appid) {
                Ok(c) => {
                    if let Some(i) = self.idling.get_mut(&appid) {
                        *i = Idle { child: Some(c), since: Instant::now(), paused: None, game_seen: None, game_dir: i.game_dir.take(), resumed: true };
                    }
                }
                Err(_) => {
                    if let Some(i) = self.idling.get_mut(&appid) {
                        i.paused = Some(Instant::now()); // try again later
                    }
                }
            }
        }
    }

    /// Keeps farm.txt equal to the games being idled, so they come back on the next start.
    fn save_farm_list(&mut self) {
        let mut ids: Vec<u32> = self.idling.keys().copied().collect();
        ids.sort();
        if ids != self.saved {
            let text: String = ids.iter().map(|i| format!("{i}\n")).collect();
            let _ = std::fs::write(farm_file(), text);
            self.saved = ids;
        }
    }

    fn show_window(&mut self) {
        if self.offscreen {
            self.offscreen = false;
            self.ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(120.0, 80.0)));
        }
        self.hiding_at = None;
        self.shown_at = Some(Instant::now());
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// Restores everything SteamLarp changed and stops idling, without touching the saved list.
    fn shutdown(&mut self) {
        win::restore_audio_now();
        quiet::set_cpu_cap(false);
        let ids: Vec<u32> = self.idling.keys().copied().collect();
        ids.into_iter().for_each(|id| self.stop_idle(id));
        tray::remove();
    }

    fn load_achievements(&mut self, appid: u32) {
        self.ach = Some((appid, AchState::Loading));
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let r = run_once("--ach-list", appid, String::new()).map(|l| l.iter().filter_map(|l| Achievement::from_line(l)).collect());
            let _ = tx.send(Msg::Achievements(appid, r));
            ctx.request_repaint();
        });
    }

    fn apply(&mut self) {
        let Some((appid, AchState::Ready { list, wanted })) = &self.ach else { return };
        let input: String = list
            .iter()
            .zip(wanted)
            .filter(|(a, w)| a.unlocked != **w)
            .map(|(a, w)| format!("{} {}\n", *w as u8, a.api))
            .collect();
        if input.is_empty() {
            return self.notify("Nothing to change", true);
        }
        self.applying = true;
        win::expect_toasts();
        let (appid, tx, ctx) = (*appid, self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let r = run_once("--ach-apply", appid, input).map(|l| l.iter().find_map(|l| l.strip_prefix("OK\t")).unwrap_or("0").to_string());
            let _ = tx.send(Msg::Applied(appid, r));
            ctx.request_repaint();
        });
    }

    fn handle_messages(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Cover(id, img) => {
                    if let Some(i) = img {
                        let tex = self.ctx.load_texture(format!("cover{id}"), i, egui::TextureOptions::LINEAR);
                        self.covers.insert(id, Some(tex));
                    }
                }
                Msg::Name(id, n) => {
                    self.names.insert(id, n.clone());
                    library::save_names(&self.names);
                    if n.starts_with('\u{0}') {
                        if self.selected != Some(id) {
                            self.games.retain(|g| g.appid != id);
                        }
                    } else if let Some(g) = self.games.iter_mut().find(|g| g.appid == id) {
                        g.name = n;
                    }
                    self.games.sort_by_key(|g| (g.name.is_empty(), g.name.to_lowercase()));
                }
                Msg::IdleFailed(id, e) => match self.idling.get_mut(&id).filter(|i| i.resumed) {
                    // An automatic restart failed (Steam busy or offline): stay paused and retry.
                    Some(i) => i.step_aside(),
                    None => {
                        self.stop_idle(id);
                        self.notify(format!("{id}: {e}"), false);
                    }
                },
                // Steam waits about 5 seconds for the idle to exit, then opens the game.
                // If the idle stays, it refuses with "already running" (AppError_16).
                Msg::Launching(id) => {
                    if let Some(i) = self.idling.get_mut(&id) {
                        i.step_aside();
                    }
                }
                Msg::Achievements(id, r) => {
                    if self.ach.as_ref().is_some_and(|(a, _)| *a == id) {
                        self.ach = Some((
                            id,
                            match r {
                                Ok(list) => AchState::Ready { wanted: list.iter().map(|a| a.unlocked).collect(), list },
                                Err(e) => AchState::Failed(e),
                            },
                        ));
                    }
                }
                Msg::UnlockedAll(id, r) => {
                    self.applying = false;
                    match r {
                        Ok(n) => self.notify(format!("{n} achievement(s) unlocked"), true),
                        Err(e) => self.notify(e, false),
                    }
                    if self.selected == Some(id) {
                        self.load_achievements(id);
                    }
                }
                Msg::Bulk { done, total, unlocked, failed } => {
                    if done == total {
                        self.bulk = None;
                        self.notify(format!("{unlocked} achievement(s) unlocked across {total} games ({failed} without achievements or failed)"), true);
                        if let Some(id) = self.selected {
                            self.load_achievements(id);
                        }
                    } else {
                        self.bulk = Some((done, total, unlocked, failed));
                    }
                }
                Msg::Applied(id, r) => {
                    self.applying = false;
                    match r {
                        Ok(n) => self.notify(format!("{n} achievement(s) changed"), true),
                        Err(e) => self.notify(e, false),
                    }
                    self.load_achievements(id);
                }
            }
        }
    }

    fn name_of(&self, appid: u32) -> String {
        self.games.iter().find(|g| g.appid == appid).map(|g| g.name.clone()).filter(|n| !n.is_empty()).unwrap_or(format!("App {appid}"))
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        // Row 1: brand and credits on the left, search and add on the right.
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new("SteamLarp").size(22.0).strong().color(ACCENT));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(RichText::new("by").size(11.0).color(MUTED));
                    ui.label(RichText::new("mzeera").size(11.0).strong().color(Color32::from_gray(210)));
                    ui.label(RichText::new("   Discord").size(11.0).color(MUTED));
                    ui.label(RichText::new("8gwg").size(11.0).strong().color(Color32::from_gray(210)));
                });
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let add = ui.button("Add").clicked();
                ui.add(egui::TextEdit::singleline(&mut self.add_id).hint_text("AppID").desired_width(80.0));
                ui.add_space(8.0);
                let w = ui.available_width().clamp(120.0, 320.0);
                ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search games").desired_width(w));
                if add {
                    match self.add_id.trim().parse::<u32>() {
                        Ok(id) if !self.games.iter().any(|g| g.appid == id) => {
                            self.games.insert(0, Game { appid: id, name: String::new(), cover: None });
                            self.fetch_missing_names();
                            self.selected = Some(id);
                            self.add_id.clear();
                        }
                        Ok(id) => self.selected = Some(id),
                        Err(_) => self.notify("Invalid AppID", false),
                    }
                }
            });
        });
        ui.add_space(8.0);
        // Row 2: actions, left to right, wrapping instead of overlapping on narrow windows.
        ui.horizontal_wrapped(|ui| {
            let color = if self.idling.is_empty() { MUTED } else { ACCENT };
            ui.label(RichText::new(format!("Idling {}/{MAX_IDLE}", self.idling.len())).color(color));
            if ui.button("Idle all").clicked() {
                self.idle_all();
            }
            if ui.add_enabled(!self.idling.is_empty(), egui::Button::new(RichText::new("Stop all").color(DANGER))).clicked() {
                self.stop_all();
            }
            ui.separator();
            if ui.add_enabled(self.bulk.is_none(), egui::Button::new("Unlock achievements in every game")).clicked() {
                self.confirm_bulk = true;
            }
            if let Some((done, total, _, _)) = self.bulk {
                ui.spinner();
                ui.label(RichText::new(format!("Unlocking {done}/{total}")).color(ACCENT));
            }
            ui.separator();
            ui.menu_button("Startup", |ui| {
                let mut on = tray::autostart_enabled();
                if ui.checkbox(&mut on, "Start with Windows, in the tray").changed() && !tray::set_autostart(on) {
                    self.notify("Could not change the Windows startup list", false);
                }
                ui.label(RichText::new("The games you idle are saved and start idling again
when SteamLarp opens. Closing the window while
farming keeps SteamLarp in the tray.").size(11.0).color(MUTED));
            });
            ui.menu_button("Quiet mode", |ui| {
                let mut cap = quiet::cpu_capped();
                if ui.checkbox(&mut cap, format!("Limit CPU to {}% (slower fans)", quiet::CPU_CAP)).changed() && !quiet::set_cpu_cap(cap) {
                    self.notify("Could not change the power plan", false);
                }
                if ui.button("Close other apps...").clicked() {
                    self.close_apps = Some(quiet::open_apps().into_iter().map(|a| (a, true)).collect());
                    self.close_apps_open = true;
                    ui.close();
                }
                if ui.button("Turn screen off").clicked() {
                    quiet::screen_off();
                    ui.close();
                }
                ui.label(RichText::new("While games idle, the PC does not go to sleep.").size(11.0).color(MUTED));
            });
            let mut hide = HIDE_TOASTS.load(std::sync::atomic::Ordering::Relaxed);
            if ui.checkbox(&mut hide, "Hide achievement popups").changed() {
                HIDE_TOASTS.store(hide, std::sync::atomic::Ordering::Relaxed);
                let _ = if hide { std::fs::write(hide_toasts_flag(), "") } else { std::fs::remove_file(hide_toasts_flag()) };
            }
        });
    }

    fn grid(&mut self, ui: &mut egui::Ui) {
        let q = self.search.to_lowercase();
        let shown: Vec<Game> = self
            .games
            .iter()
            .filter(|g| q.is_empty() || g.name.to_lowercase().contains(&q) || g.appid.to_string().contains(&q))
            .cloned()
            .collect();
        let card = Vec2::new(132.0, 236.0);
        let cols = ((ui.available_width() + 12.0) / (card.x + 12.0)).floor().max(1.0) as usize;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for row in shown.chunks(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    for g in row {
                        self.card(ui, g, card);
                    }
                });
                ui.add_space(12.0);
            }
            if shown.is_empty() {
                ui.label(RichText::new("No games found. Add one by AppID.").color(MUTED));
            }
        });
    }

    fn card(&mut self, ui: &mut egui::Ui, g: &Game, size: Vec2) {
        let idle = self.idling.get(&g.appid).map(|i| i.since.elapsed().as_secs());
        let paused = self.idling.get(&g.appid).is_some_and(|i| i.child.is_none());
        let selected = self.selected == Some(g.appid);
        let (slot, resp) = ui.allocate_exact_size(size, egui::Sense::click());
        // Hover lifts the card with a soft shadow; hover and selection colours blend in.
        let ctx = ui.ctx().clone();
        let th = ctx.animate_bool_with_time_and_easing(resp.id.with("hover"), resp.hovered(), 0.16, egui::emath::easing::cubic_out);
        let ts = ctx.animate_bool_with_time_and_easing(resp.id.with("sel"), selected, 0.2, egui::emath::easing::cubic_out);
        let rect = slot.translate(Vec2::new(0.0, -4.0 * th));
        if th > 0.0 {
            let shadow = egui::epaint::Shadow { offset: [0, 8], blur: 20, spread: 0, color: Color32::from_black_alpha((120.0 * th) as u8) };
            ui.painter().add(shadow.as_shape(rect, CornerRadius::same(10)));
        }
        let painter = ui.painter_at(slot.expand2(Vec2::new(0.0, 4.0)));
        let border = Color32::TRANSPARENT.lerp_to_gamma(MUTED, th * 0.8).lerp_to_gamma(ACCENT, ts);
        painter.rect_filled(rect, CornerRadius::same(10), CARD);
        let cover = egui::Rect::from_min_size(rect.min, Vec2::new(size.x, size.x * 1.5));
        if !self.covers.contains_key(&g.appid) {
            self.covers.insert(g.appid, None);
            let _ = self.cover_tx.send((g.appid, g.cover.clone()));
        }
        match self.covers.get(&g.appid) {
            Some(Some(tex)) => {
                egui::Image::from_texture(tex)
                    .corner_radius(CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 })
                    .paint_at(ui, cover);
            }
            _ => {
                painter.rect_filled(cover, CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 }, PANEL);
                painter.text(cover.center(), egui::Align2::CENTER_CENTER, g.appid.to_string(), egui::FontId::monospace(13.0), MUTED);
            }
        }
        if let Some(secs) = idle {
            let badge = egui::Rect::from_min_size(cover.min + Vec2::new(6.0, 6.0), Vec2::new(78.0, 20.0));
            let (fill, text) = if paused { (MUTED, "PAUSED".to_string()) } else { (ACCENT, fmt_dur(secs)) };
            painter.rect_filled(badge, CornerRadius::same(6), fill);
            painter.text(badge.center(), egui::Align2::CENTER_CENTER, text, egui::FontId::monospace(12.0), BG);
        }
        let name = if g.name.is_empty() { format!("App {}", g.appid) } else { g.name.clone() };
        let text_rect = egui::Rect::from_min_max(egui::pos2(rect.min.x + 8.0, cover.max.y + 6.0), rect.max - Vec2::new(8.0, 4.0));
        let galley = painter.layout(name, egui::FontId::proportional(13.0), Color32::from_gray(225), text_rect.width());
        painter.with_clip_rect(text_rect).galley(text_rect.min, galley, Color32::WHITE);
        painter.rect_stroke(rect, CornerRadius::same(10), Stroke::new(2.0, border), egui::StrokeKind::Inside);
        if resp.clicked() {
            self.selected = Some(g.appid);
            if !self.ach.as_ref().is_some_and(|(a, _)| *a == g.appid) {
                self.load_achievements(g.appid);
            }
        }
        if resp.double_clicked() {
            if idle.is_some() { self.stop_idle(g.appid) } else { self.start_idle(g.appid) }
        }
    }

    fn details(&mut self, ui: &mut egui::Ui, appid: u32) {
        ui.add_space(8.0);
        ui.label(RichText::new(self.name_of(appid)).size(22.0).strong());
        ui.label(RichText::new(format!("AppID {appid}")).color(MUTED));
        ui.add_space(10.0);

        let idle = self.idling.get(&appid).map(|i| i.since.elapsed().as_secs());
        let paused = self.idling.get(&appid).is_some_and(|i| i.child.is_none());
        let (label, fill) = match idle {
            Some(_) if paused => ("Stop idling   (paused)".to_string(), DANGER),
            Some(s) => (format!("Stop idling   {}", fmt_dur(s)), DANGER),
            None => ("Idle this game".to_string(), ACCENT),
        };
        let btn = egui::Button::new(RichText::new(label).size(16.0).color(BG).strong()).fill(fill).corner_radius(8);
        if ui.add_sized([ui.available_width(), 40.0], btn).clicked() {
            if idle.is_some() { self.stop_idle(appid) } else { self.start_idle(appid) }
        }
        if paused {
            ui.label(RichText::new("Steam stopped this idle, or the game is running. It starts again by itself after the game is closed.").color(MUTED));
        }
        ui.add_space(14.0);
        ui.separator();

        let mut reload = false;
        let mut apply = false;
        let mut unlock_all = false;
        let applying = self.applying;
        match self.ach.as_mut().filter(|(a, _)| *a == appid).map(|(_, s)| s) {
            None => {
                if ui.button("Load achievements").clicked() {
                    reload = true;
                }
            }
            Some(AchState::Loading) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Loading achievements...");
                });
            }
            Some(AchState::Failed(e)) => {
                ui.label(RichText::new(format!("Error: {e}")).color(DANGER));
                reload = ui.button("Retry").clicked();
            }
            Some(AchState::Ready { list, wanted }) if list.is_empty() => {
                ui.label(RichText::new("This game has no achievements.").color(MUTED));
                let _ = wanted;
            }
            Some(AchState::Ready { list, wanted }) => {
                let done = list.iter().filter(|a| a.unlocked).count();
                let locked_protected = list.iter().filter(|a| a.protected && !a.unlocked).count();
                let unlockable = list.len() - done - locked_protected;
                let pending = list.iter().zip(wanted.iter()).filter(|(a, w)| a.unlocked != **w).count();
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Achievements").size(16.0).strong());
                    ui.label(RichText::new(format!("{done}/{}", list.len())).color(ACCENT));
                });
                ui.add(egui::ProgressBar::new(done as f32 / list.len() as f32).fill(ACCENT).desired_height(6.0));
                ui.add_space(6.0);
                if locked_protected > 0 {
                    ui.label(
                        RichText::new(format!("{locked_protected} locked achievement(s) are protected: Steam only lets the game itself unlock them."))
                            .size(12.0)
                            .color(DANGER),
                    );
                    ui.add_space(4.0);
                }
                if unlockable > 0 {
                    let b = egui::Button::new(RichText::new(format!("Unlock all {unlockable} remaining")).color(BG).strong()).fill(ACCENT).corner_radius(6);
                    if ui.add_enabled_ui(!applying, |ui| ui.add_sized([ui.available_width(), 30.0], b)).inner.clicked() {
                        unlock_all = true;
                    }
                    ui.add_space(4.0);
                }
                ui.horizontal(|ui| {
                    if ui.button("Check all").clicked() {
                        wanted.iter_mut().zip(list.iter()).filter(|(_, a)| !a.protected).for_each(|(w, _)| *w = true);
                    }
                    if ui.button("Uncheck all").clicked() {
                        wanted.iter_mut().zip(list.iter()).filter(|(_, a)| !a.protected).for_each(|(w, _)| *w = false);
                    }
                    if ui.button("Reset").clicked() {
                        wanted.iter_mut().zip(list.iter()).for_each(|(w, a)| *w = a.unlocked);
                    }
                });
                let text = if applying { "Applying...".to_string() } else { format!("Apply {pending} change(s)") };
                let fill = if pending > 0 { ACCENT } else { CARD };
                let b = egui::Button::new(RichText::new(text).color(if pending > 0 { BG } else { MUTED }).strong()).fill(fill).corner_radius(6);
                if ui.add_enabled_ui(pending > 0 && !applying, |ui| ui.add_sized([ui.available_width(), 30.0], b)).inner.clicked() {
                    apply = true;
                }
                ui.add_space(6.0);
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    for (a, w) in list.iter().zip(wanted.iter_mut()) {
                        let changed = a.unlocked != *w;
                        let frame = egui::Frame::new()
                            .fill(if changed { Color32::from_rgb(36, 44, 40) } else { CARD })
                            .corner_radius(6)
                            .inner_margin(8);
                        frame.show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.add_enabled(!a.protected, egui::Checkbox::without_text(w));
                                ui.vertical(|ui| {
                                    let title = if a.title.is_empty() { &a.api } else { &a.title };
                                    let hidden = if a.hidden { "  (hidden)" } else { "" };
                                    ui.label(RichText::new(format!("{title}{hidden}")).strong().color(if *w { Color32::WHITE } else { MUTED }));
                                    if !a.desc.is_empty() {
                                        ui.label(RichText::new(&a.desc).size(12.0).color(MUTED));
                                    }
                                    if a.protected {
                                        ui.label(RichText::new("Protected").size(11.0).color(DANGER));
                                    }
                                    if a.unlocked && a.time > 0 {
                                        ui.label(RichText::new(format!("Unlocked {}", fmt_date(a.time))).size(11.0).color(ACCENT));
                                    }
                                });
                            });
                        });
                        ui.add_space(4.0);
                    }
                });
            }
        }
        if reload {
            self.load_achievements(appid);
        }
        if apply {
            self.apply();
        }
        if unlock_all {
            self.unlock_all(appid);
        }
    }

    fn stop_all(&mut self) {
        let ids: Vec<u32> = self.idling.keys().copied().collect();
        ids.into_iter().for_each(|id| self.stop_idle(id));
    }

    fn idle_all(&mut self) {
        let ids: Vec<u32> = self.games.iter().map(|g| g.appid).filter(|id| !self.idling.contains_key(id)).collect();
        let room = MAX_IDLE - self.idling.len();
        ids.iter().take(room).for_each(|&id| self.start_idle(id));
        if ids.len() > room {
            self.notify(format!("Steam counts at most {MAX_IDLE} games at once; idling the first {MAX_IDLE}"), true);
        }
    }

    fn unlock_all(&mut self, appid: u32) {
        self.applying = true;
        win::expect_toasts();
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let r = run_once("--ach-unlock-all", appid, String::new()).map(|l| l.iter().find_map(|l| l.strip_prefix("OK\t")).unwrap_or("0").to_string());
            let _ = tx.send(Msg::UnlockedAll(appid, r));
            ctx.request_repaint();
        });
    }

    /// One game at a time: each needs its own Steam process, and running them in
    /// parallel would show dozens of games as "playing" for no gain.
    fn unlock_everything(&mut self) {
        let ids: Vec<u32> = self.games.iter().map(|g| g.appid).collect();
        let total = ids.len();
        self.bulk = Some((0, total, 0, 0));
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let (mut unlocked, mut failed) = (0u64, 0usize);
            for (i, id) in ids.into_iter().enumerate() {
                win::expect_toasts();
                match run_once("--ach-unlock-all", id, String::new()) {
                    Ok(l) => unlocked += l.iter().find_map(|l| l.strip_prefix("OK\t")?.parse::<u64>().ok()).unwrap_or(0),
                    Err(_) => failed += 1,
                }
                let _ = tx.send(Msg::Bulk { done: i + 1, total, unlocked, failed });
                ctx.request_repaint();
            }
        });
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let open = self.confirm_bulk;
        let Some(t) = dialog_t(ctx, "confirm_bulk", open) else { return };
        let resp = dialog(ctx, "confirm_bulk", t, 380.0, |ui| {
            ui.label(RichText::new("Unlock every achievement?").size(18.0).strong());
            ui.add_space(6.0);
            ui.label(format!(
                "This unlocks all achievements in all {} games in the list. Unlocks show on your public profile, and achievement sites can flag mass unlocks. You can relock them per game later, but the original unlock dates are kept only for achievements you already had.",
                self.games.len()
            ));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let go = ui.add(egui::Button::new(RichText::new("Unlock everything").color(BG).strong()).fill(DANGER)).clicked();
                let cancel = ui.button("Cancel").clicked();
                (go, cancel)
            })
            .inner
        });
        if !open {
            return; // fading out: show only, no input
        }
        let (go, cancel) = resp.inner;
        if go {
            self.confirm_bulk = false;
            self.unlock_everything();
        } else if cancel || resp.should_close() {
            self.confirm_bulk = false;
        }
    }

    /// Fades the window content out; `window_fade` hides the window when done.
    fn hide_to_tray(&mut self, ctx: &egui::Context) {
        self.hiding_at = Some(Instant::now());
        ctx.request_repaint();
    }

    /// Paints the show/hide fade over everything, and finishes a hide.
    fn window_fade(&mut self, ctx: &egui::Context) {
        let cover = if let Some(at) = self.hiding_at {
            let t = ease(at, 0.16);
            if t >= 1.0 {
                self.hiding_at = None;
                self.hide_now(ctx);
            }
            t
        } else if let Some(at) = self.shown_at {
            let t = 1.0 - ease(at, 0.28);
            if t <= 0.0 {
                self.shown_at = None;
            }
            t
        } else {
            0.0
        };
        if cover > 0.0 {
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Debug, egui::Id::unique("window_fade")));
            painter.rect_filled(ctx.content_rect(), 0, BG.gamma_multiply(cover));
            ctx.request_repaint();
        }
    }

    fn hide_now(&mut self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        let n = self.idling.len();
        crate::tray::notify(
            "SteamLarp is still farming",
            &format!("Idling {n} game{} in the tray. Click the icon to open, right-click it to quit.", if n == 1 { "" } else { "s" }),
        );
    }

    /// Tells the user, on close, that farming goes on in the tray. Some(checked) = open.
    fn tray_notice_dialog(&mut self, ctx: &egui::Context) {
        let open = self.tray_notice.is_some();
        let Some(t) = dialog_t(ctx, "tray_notice", open) else { return };
        let mut dont_show = self.tray_notice.unwrap_or(self.tray_notice_last);
        let n = self.idling.len();
        let resp = dialog(ctx, "tray_notice", t, 380.0, |ui| {
            ui.label(RichText::new("SteamLarp keeps farming in the tray").size(18.0).strong());
            ui.add_space(6.0);
            ui.label(format!(
                "Closing the window does not stop the {n} game{} being idled. SteamLarp moves to the tray, next to the clock. Click its icon to open it again, or right-click it and choose Quit to stop farming.",
                if n == 1 { "" } else { "s" }
            ));
            ui.add_space(8.0);
            ui.checkbox(&mut dont_show, "Don't show this again");
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let ok = ui.add(egui::Button::new(RichText::new("OK, hide to tray").color(BG).strong()).fill(ACCENT)).clicked();
                let cancel = ui.button("Keep window open").clicked();
                (ok, cancel)
            })
            .inner
        });
        if !open {
            return;
        }
        let (ok, cancel) = resp.inner;
        self.tray_notice = Some(dont_show);
        self.tray_notice_last = dont_show;
        if ok {
            if dont_show {
                let _ = std::fs::write(tray_notice_flag(), "");
            }
            self.tray_notice = None;
            self.hide_to_tray(ctx);
        } else if cancel || resp.should_close() {
            self.tray_notice = None;
        }
    }

    fn close_apps_dialog(&mut self, ctx: &egui::Context) {
        let open = self.close_apps_open;
        let Some(t) = dialog_t(ctx, "close_apps", open) else {
            self.close_apps = None; // fully faded out: drop the list
            return;
        };
        let Some(apps) = self.close_apps.as_mut() else { return };
        let resp = dialog(ctx, "close_apps", t, 420.0, |ui| {
            ui.label(RichText::new("Close other apps").size(18.0).strong());
            ui.add_space(4.0);
            ui.label(RichText::new("Each app closes as if you clicked X, so it can still ask to save. Steam keeps running.").color(MUTED));
            ui.add_space(8.0);
            if apps.is_empty() {
                ui.label("No other apps are open.");
            }
            egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                for (a, on) in apps.iter_mut() {
                    ui.checkbox(on, format!("{}  -  {}", a.exe.trim_end_matches(".exe"), a.title));
                }
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let n = apps.iter().filter(|(_, on)| *on).count();
                let go = ui.add_enabled(n > 0, egui::Button::new(RichText::new(format!("Close {n} app(s)")).color(BG).strong()).fill(DANGER)).clicked();
                (go, ui.button("Cancel").clicked())
            })
            .inner
        });
        if !open {
            return;
        }
        let (go, cancel) = resp.inner;
        if go {
            let wins: Vec<isize> = apps.iter().filter(|(_, on)| *on).flat_map(|(a, _)| a.windows.clone()).collect();
            quiet::close(&wins);
            self.close_apps_open = false;
        } else if cancel || resp.should_close() {
            self.close_apps_open = false;
        }
    }
}

/// Covers decoded (and downloaded when missing) at once: first open downloads many.
const COVER_WORKERS: usize = 8;

/// Decodes covers off the UI thread, shrunk to card size so 100+ games stay light on memory.
/// Several workers share the queue, so one slow download does not hold up the rest.
fn cover_worker(tx: Sender<Msg>, ctx: egui::Context) -> Sender<(u32, Option<std::path::PathBuf>)> {
    let (req_tx, req_rx) = channel::<(u32, Option<std::path::PathBuf>)>();
    let req_rx = std::sync::Arc::new(std::sync::Mutex::new(req_rx));
    for _ in 0..COVER_WORKERS {
        let (rx, tx, ctx) = (req_rx.clone(), tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            loop {
                let Ok((id, local)) = rx.lock().unwrap().recv() else { break };
                let decoded = local.and_then(|p| image::open(p).ok());
                let img = decoded.or_else(|| library::download_cover(id).and_then(|p| image::open(p).ok())).map(|i| {
                    let rgba = i.resize_to_fill(264, 396, image::imageops::FilterType::Triangle).to_rgba8();
                    egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], &rgba)
                });
                let _ = tx.send(Msg::Cover(id, img));
                ctx.request_repaint();
            }
        });
    }
    req_tx
}

fn style(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = PANEL;
    v.extreme_bg_color = BG;
    v.text_edit_bg_color = Some(CARD);
    v.selection.bg_fill = ACCENT.linear_multiply(0.5);
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = CornerRadius::same(8);
    }
    v.widgets.inactive.weak_bg_fill = CARD;
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(44, 44, 49);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(52, 52, 58);
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(10);
    v.window_stroke = Stroke::new(1.0, Color32::from_gray(44));
    v.popup_shadow = egui::epaint::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(110) };
    v.window_shadow = egui::epaint::Shadow { offset: [0, 10], blur: 28, spread: 0, color: Color32::from_black_alpha(130) };
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.spacing.button_padding = Vec2::new(11.0, 5.0);
        s.spacing.item_spacing = Vec2::new(8.0, 6.0);
        s.animation_time = 0.18; // menus, popups, collapsing parts
    });
    // Rounded UI font (Varela Round, SIL OFL 1.1, see assets/OFL-VarelaRound.txt); the default fonts stay as fallback.
    let mut fonts = egui::FontDefinitions::default();
    fonts
        .font_data
        .insert("round".into(), std::sync::Arc::new(egui::FontData::from_static(include_bytes!("../assets/VarelaRound-Regular.ttf"))));
    if let Some(f) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        f.insert(0, "round".into());
    }
    ctx.set_fonts(fonts);
}

/// Eased 0..1 progress of an animation that started at `since`.
fn ease(since: Instant, secs: f32) -> f32 {
    let t = (since.elapsed().as_secs_f32() / secs).min(1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Open/close progress of a dialog, eased. None once it is fully closed.
/// Called every frame (also while closed) so the first opening animates too.
fn dialog_t(ctx: &egui::Context, name: &str, open: bool) -> Option<f32> {
    let t = ctx.animate_bool_with_time_and_easing(egui::Id::unique(name).with("anim"), open, 0.2, egui::emath::easing::cubic_out);
    (t > 0.0).then_some(t)
}

/// A dialog that fades and slides in: backdrop and card follow `t`.
fn dialog<T>(ctx: &egui::Context, name: &str, t: f32, width: f32, content: impl FnOnce(&mut egui::Ui) -> T) -> egui::ModalResponse<T> {
    let resp = egui::Modal::new(egui::Id::unique(name))
        .backdrop_color(Color32::from_black_alpha((140.0 * t) as u8))
        .frame(egui::Frame::NONE)
        .show(ctx, |ui| {
            ui.multiply_opacity(t);
            egui::Frame::new()
                .fill(PANEL)
                .stroke(Stroke::new(1.0, Color32::from_gray(44)))
                .corner_radius(14)
                .inner_margin(18)
                .shadow(egui::epaint::Shadow { offset: [0, 12], blur: 32, spread: 0, color: Color32::from_black_alpha(140) })
                .show(ui, |ui| {
                    ui.set_width(width);
                    content(ui)
                })
                .inner
        });
    if t < 1.0 {
        let lift = egui::emath::TSTransform::from_translation(Vec2::new(0.0, (1.0 - t) * 16.0));
        ctx.transform_layer_shapes(resp.response.layer_id, lift);
    }
    resp
}

impl eframe::App for App {
    // Runs before every frame, and also while the window is hidden in the tray.
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_messages();
        self.watch_idles();
        self.save_farm_list();
        if self.awake != !self.idling.is_empty() {
            self.awake = !self.idling.is_empty();
            quiet::keep_awake(self.awake);
        }
        while let Ok(ev) = self.tray_rx.try_recv() {
            match ev {
                tray::TrayEvent::Show => self.show_window(),
                tray::TrayEvent::Quit => {
                    self.shutdown();
                    std::process::exit(0);
                }
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        if self.hide_frames > 0 {
            self.hide_frames -= 1;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        // While farming, the close button hides to the tray instead of stopping everything.
        if ctx.input(|i| i.viewport().close_requested()) && !self.idling.is_empty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if tray_notice_flag().exists() {
                self.hide_to_tray(ctx);
            } else {
                self.tray_notice = Some(false);
            }
        }
        if !self.idling.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
        egui::Panel::top("top").frame(egui::Frame::new().fill(BG).inner_margin(12)).show(ui, |ui| self.top_bar(ui));
        // Details panel slides in the first time; switching games fades the new content in.
        if self.detail_at.0 != self.selected {
            self.detail_at = (self.selected, Instant::now());
        }
        let mut open = self.selected.is_some();
        egui::Panel::right("details")
            .exact_size(380.0)
            .frame(egui::Frame::new().fill(PANEL).inner_margin(14))
            .show_collapsible(ui, &mut open, |ui| {
                if let Some(id) = self.selected {
                    let t = ease(self.detail_at.1, 0.22);
                    if t < 1.0 {
                        ui.multiply_opacity(t);
                        ui.ctx().request_repaint();
                    }
                    self.details(ui, id);
                }
            });
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(14)).show(ui, |ui| self.grid(ui));
        self.confirm_dialog(ctx);
        self.close_apps_dialog(ctx);
        self.tray_notice_dialog(ctx);

        if let Some((text, ok, at)) = &self.toast {
            const LIFE: f32 = 4.0;
            let age = at.elapsed().as_secs_f32();
            if age < LIFE {
                // Slide up and fade in, then fade out at the end.
                let t = ease(*at, 0.22).min(((LIFE - age) / 0.3).min(1.0));
                egui::Area::new(egui::Id::unique("toast"))
                    .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -24.0 + (1.0 - t) * 18.0])
                    .fade_in(false)
                    .show(ctx, |ui| {
                        ui.multiply_opacity(t);
                        egui::Frame::new()
                            .fill(if *ok { ACCENT } else { DANGER })
                            .corner_radius(10)
                            .inner_margin(egui::Margin::symmetric(16, 10))
                            .shadow(egui::epaint::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(100) })
                            .show(ui, |ui| ui.label(RichText::new(text).color(BG).strong()));
                    });
                if t < 1.0 {
                    ctx.request_repaint();
                } else {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                }
            } else {
                self.toast = None;
            }
        }
        self.window_fade(ctx);
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.shutdown();
    }
}
