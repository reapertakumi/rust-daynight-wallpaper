//! The LumaCycle window. It only edits settings and wallpaper sets; the
//! wallpaper itself is changed by the separate background engine process, so
//! closing this window frees all of its memory.

mod pages;
mod theme;
mod widgets;

use crate::config::Config;
use crate::library::{self, GenerationSettings, Progress, WallpaperSet};
use crate::platform::{self, MonitorInfo};
use eframe::egui;
use image::RgbImage;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Dashboard,
    Library,
    Lighting,
    Schedule,
    Monitors,
    Settings,
}

impl Page {
    const ALL: [Page; 6] = [Page::Dashboard, Page::Library, Page::Lighting, Page::Schedule, Page::Monitors, Page::Settings];
    fn label(self) -> &'static str {
        match self {
            Page::Dashboard => "Dashboard",
            Page::Library => "Wallpapers",
            Page::Lighting => "Lighting engine",
            Page::Schedule => "Day & night timeline",
            Page::Monitors => "Monitors",
            Page::Settings => "Settings",
        }
    }
}

/// In-app updater state.
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Available(crate::updater::Release),
    Installing(crate::updater::Release),
    Failed(String),
}

pub struct UpdateUi {
    pub state: UpdateState,
    check_rx: Option<Receiver<Result<Option<crate::updater::Release>, String>>>,
    install_rx: Option<Receiver<Result<(), String>>>,
    pub progress: Arc<std::sync::atomic::AtomicU32>,
    pub cancel: Arc<std::sync::atomic::AtomicBool>,
}

/// Time-lapse export running in the background.
pub struct Export {
    pub progress: Arc<Progress>,
    rx: Receiver<Result<PathBuf, String>>,
}

pub struct Job {
    pub title: String,
    pub progress: Arc<Progress>,
    pub result: Arc<Mutex<Option<Result<WallpaperSet, String>>>>,
    pub make_active: bool,
}

/// Live, low-resolution preview of the lighting engine with unsaved settings.
#[derive(Default)]
pub struct TunePreview {
    pub source_set: Option<String>,
    pub source: Option<Arc<RgbImage>>,
    pub loading_source: Option<Receiver<Option<(String, RgbImage)>>>,
    pub pos: f32,
    pub rendered_for: Option<(f32, GenerationSettings, String)>,
    pub rendering: Option<Receiver<(f32, GenerationSettings, String, RgbImage)>>,
    pub texture: Option<egui::TextureHandle>,
    pub original_tex: Option<egui::TextureHandle>,
    /// Scene analysis of `source`, computed once (not on every slider move).
    pub scene: Option<Arc<crate::engine::Scene>>,
}

pub struct App {
    logo: Option<egui::TextureHandle>,
    /// Cached once a second: (running, checked at).
    engine_state: std::cell::Cell<(bool, Option<Instant>)>,
    /// Cached missing-frame counts per set: (count, checked at).
    missing_cache: HashMap<String, (usize, Instant)>,
    pub cfg: Config,
    saved_cfg: Config,
    cfg_mtime: Option<SystemTime>,
    dirty_since: Option<Instant>,
    last_poll: Instant,

    pub page: Page,
    pub sets: Vec<WallpaperSet>,
    pub tex: widgets::Textures,
    pub job: Option<Job>,
    pub update: UpdateUi,
    pub export: Option<Export>,
    pub preview_minute: Option<f32>,
    pub playing: bool,
    pub library_selected: Option<String>,
    pub draft: GenerationSettings,
    pub tune: TunePreview,
    pub monitors: Vec<MonitorInfo>,
    pub location_job: Option<Receiver<Result<(f64, f64), String>>>,
    pub toast: Option<(String, Instant, bool)>,
    pub confirm_delete: Option<String>,
    pub autostart_on: bool,
}

pub fn run() {
    if !platform::acquire_gui_instance() {
        return;
    }
    let icon = image::load_from_memory(include_bytes!("../../assets/icon-256.png"))
        .ok()
        .map(|i| {
            let i = i.to_rgba8();
            egui::IconData { width: i.width(), height: i.height(), rgba: i.into_raw() }
        });
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("LumaCycle")
        .with_app_id("lumacycle")
        .with_inner_size(
            std::env::var("LUMACYCLE_SIZE")
                .ok()
                .and_then(|v| v.split_once('x').and_then(|(w, h)| Some([w.parse().ok()?, h.parse().ok()?])))
                .unwrap_or([1200.0, 800.0]),
        )
        .with_min_inner_size([980.0, 660.0]);
    if let Some(icon) = icon {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    if let Err(e) = eframe::run_native("LumaCycle", options, Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx))))) {
        platform::log(&format!("window failed: {e}"));
    }
}

impl App {
    fn new(ctx: &egui::Context) -> App {
        theme::apply(ctx);
        let cfg = Config::load();
        let sets = library::list_sets();
        let autostart_on = platform::autostart_enabled();
        // Keep the registry in sync with the saved preference.
        if cfg.start_with_windows != autostart_on {
            let _ = platform::set_autostart(cfg.start_with_windows);
        }
        let logo = image::load_from_memory(include_bytes!("../../assets/icon-256.png")).ok().map(|i| {
            let i = i.resize(96, 96, image::imageops::FilterType::Lanczos3).to_rgba8();
            let ci = egui::ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], i.as_raw());
            ctx.load_texture("logo", ci, egui::TextureOptions::LINEAR)
        });
        let mut app = App {
            logo,
            engine_state: std::cell::Cell::new((false, None)),
            missing_cache: HashMap::new(),
            draft: cfg.generation,
            saved_cfg: cfg.clone(),
            cfg,
            cfg_mtime: Config::modified(),
            dirty_since: None,
            last_poll: Instant::now(),
            // LUMACYCLE_PAGE / LUMACYCLE_SIZE are for screenshot testing.
            page: std::env::var("LUMACYCLE_PAGE")
                .ok()
                .and_then(|n| Page::ALL.into_iter().find(|p| p.label().eq_ignore_ascii_case(&n)))
                .unwrap_or(Page::Dashboard),
            library_selected: None,
            sets,
            tex: widgets::Textures::new(ctx),
            job: None,
            update: UpdateUi {
                state: UpdateState::Idle,
                check_rx: None,
                install_rx: None,
                progress: Arc::new(Default::default()),
                cancel: Arc::new(Default::default()),
            },
            export: None,
            preview_minute: None,
            playing: false,
            tune: TunePreview { pos: 4.0, ..Default::default() },
            monitors: platform::monitors(),
            location_job: None,
            toast: None,
            confirm_delete: None,
            autostart_on: platform::autostart_enabled(),
        };
        // Drop references to sets that no longer exist.
        if let Some(id) = &app.cfg.active_set {
            if !app.sets.iter().any(|s| &s.id == id) {
                app.cfg.active_set = None;
            }
        }
        if app.cfg.active_set.is_none() {
            app.cfg.active_set = app.sets.first().map(|s| s.id.clone());
        }
        app.library_selected = app.cfg.active_set.clone();
        if app.sets.is_empty() {
            app.page = Page::Library;
        }
        // Automatic update check, at most once a day.
        let due = chrono::DateTime::parse_from_rfc3339(&app.cfg.last_update_check)
            .map(|t| chrono::Local::now().signed_duration_since(t) > chrono::Duration::hours(20))
            .unwrap_or(true);
        if app.cfg.check_updates && due && std::env::var_os("LUMACYCLE_NO_UPDATE_CHECK").is_none() {
            app.check_for_updates(ctx);
        }
        app
    }

    /// The wallpaper on the desktop today (follows daily rotation).
    pub fn active_set(&self) -> Option<&WallpaperSet> {
        if self.cfg.rotate_daily && self.sets.len() > 1 {
            use chrono::Datelike;
            let mut ids: Vec<&str> = self.sets.iter().map(|s| s.id.as_str()).collect();
            ids.sort();
            let day = chrono::Local::now().date_naive().num_days_from_ce().max(0) as usize;
            let id = ids[day % ids.len()];
            return self.sets.iter().find(|s| s.id == id);
        }
        let id = self.cfg.active_set.as_ref()?;
        self.sets.iter().find(|s| &s.id == id)
    }

    pub fn set_by_id(&self, id: &str) -> Option<&WallpaperSet> {
        self.sets.iter().find(|s| s.id == id)
    }

    pub fn notify(&mut self, msg: impl Into<String>, error: bool) {
        self.toast = Some((msg.into(), Instant::now(), error));
    }

    /// Persist settings (debounced) and tell the background engine.
    fn sync_config(&mut self) {
        if self.cfg != self.saved_cfg {
            if self.dirty_since.is_none() {
                self.dirty_since = Some(Instant::now());
            }
            if self.dirty_since.map(|t| t.elapsed() > Duration::from_millis(350)).unwrap_or(false) {
                self.save_now();
            }
        } else if self.last_poll.elapsed() > Duration::from_secs(1) {
            // Pick up changes made from the tray menu.
            self.last_poll = Instant::now();
            let m = Config::modified();
            if m != self.cfg_mtime {
                self.cfg = Config::load();
                self.saved_cfg = self.cfg.clone();
                self.cfg_mtime = m;
            }
        }
    }

    /// Look for a new version on GitHub (in the background).
    pub fn check_for_updates(&mut self, ctx: &egui::Context) {
        if self.update.check_rx.is_some() || matches!(self.update.state, UpdateState::Installing(_)) {
            return;
        }
        let (tx, rx) = channel();
        let c = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(crate::updater::check());
            c.request_repaint();
        });
        self.update.check_rx = Some(rx);
        self.update.state = UpdateState::Checking;
        self.cfg.last_update_check = chrono::Local::now().to_rfc3339();
    }

    /// Download, verify and install `rel`; LumaCycle restarts afterwards.
    pub fn install_update(&mut self, ctx: &egui::Context, rel: crate::updater::Release) {
        let (tx, rx) = channel();
        let c = ctx.clone();
        let (p, k) = (self.update.progress.clone(), self.update.cancel.clone());
        p.store(0, std::sync::atomic::Ordering::Relaxed);
        k.store(false, std::sync::atomic::Ordering::Relaxed);
        let r = rel.clone();
        std::thread::spawn(move || {
            let _ = tx.send(crate::updater::install(&r, &p, &k));
            c.request_repaint();
        });
        self.update.install_rx = Some(rx);
        self.update.state = UpdateState::Installing(rel);
    }

    fn poll_updates(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.update.check_rx {
            if let Ok(r) = rx.try_recv() {
                self.update.check_rx = None;
                self.update.state = match r {
                    Ok(Some(rel)) => UpdateState::Available(rel),
                    Ok(None) => UpdateState::UpToDate,
                    Err(e) => UpdateState::Failed(e),
                };
            }
        }
        if let Some(rx) = &self.update.install_rx {
            if let Ok(r) = rx.try_recv() {
                self.update.install_rx = None;
                match r {
                    Ok(()) => {
                        // The installer / new exe takes over and relaunches us.
                        if self.cfg != self.saved_cfg {
                            self.save_now();
                        }
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        std::process::exit(0);
                    }
                    Err(e) => {
                        let rel = match std::mem::replace(&mut self.update.state, UpdateState::Idle) {
                            UpdateState::Installing(r) => Some(r),
                            _ => None,
                        };
                        self.notify(format!("Update failed: {e}"), true);
                        self.update.state = rel.map(UpdateState::Available).unwrap_or(UpdateState::Failed(e));
                    }
                }
            }
        }
        if let Some(ex) = &self.export {
            if let Ok(r) = ex.rx.try_recv() {
                self.export = None;
                match r {
                    Ok(p) => {
                        self.notify(format!("Time-lapse saved: {}", p.display()), false);
                        if let Some(d) = p.parent() {
                            platform::open_folder(d);
                        }
                    }
                    Err(e) if e == "Cancelled" => {}
                    Err(e) => self.notify(format!("Export failed: {e}"), true),
                }
            }
        }
    }

    /// Export a set's day as an animated GIF chosen with a save dialog.
    pub fn start_export(&mut self, ctx: &egui::Context, set: &WallpaperSet) {
        if self.export.is_some() {
            return;
        }
        let Some(dest) = rfd::FileDialog::new()
            .set_title("Save time-lapse")
            .add_filter("Animated GIF", &["gif"])
            .set_file_name(format!("{} - day.gif", set.name))
            .save_file()
        else {
            return;
        };
        let dest = if dest.extension().is_none() { dest.with_extension("gif") } else { dest };
        let progress = Arc::new(Progress::default());
        let (tx, rx) = channel();
        let (p, s, c) = (progress.clone(), set.clone(), ctx.clone());
        std::thread::spawn(move || {
            let r = library::export_timelapse(&s, &dest, 720, &p).map(|_| dest);
            let _ = tx.send(r);
            c.request_repaint();
        });
        self.export = Some(Export { progress, rx });
    }

    /// Whether the background engine runs (checked at most once a second).
    pub fn engine_running(&self) -> bool {
        let (v, t) = self.engine_state.get();
        if t.map(|t| t.elapsed() < Duration::from_secs(1)).unwrap_or(false) {
            return v;
        }
        let v = platform::background_running();
        self.engine_state.set((v, Some(Instant::now())));
        v
    }

    /// Missing frame files of a set (disk checked at most every 3 seconds).
    pub fn missing_frames(&mut self, set: &WallpaperSet) -> usize {
        if let Some((n, t)) = self.missing_cache.get(&set.id) {
            if t.elapsed() < Duration::from_secs(3) {
                return *n;
            }
        }
        let n = set.missing_frames().len();
        self.missing_cache.insert(set.id.clone(), (n, Instant::now()));
        n
    }

    pub fn save_now(&mut self) {
        if let Err(e) = self.cfg.save() {
            self.notify(format!("Could not save settings: {e}"), true);
        }
        self.saved_cfg = self.cfg.clone();
        self.cfg_mtime = Config::modified();
        self.dirty_since = None;
        if self.cfg.enabled {
            if platform::background_running() {
                platform::notify_background_reload();
            } else {
                platform::spawn_background();
            }
        }
    }

    pub fn start_import(&mut self, path: PathBuf) {
        if self.job.is_some() {
            self.notify("Please wait for the current generation to finish.", true);
            return;
        }
        let progress = Arc::new(Progress::default());
        let result = Arc::new(Mutex::new(None));
        let (p, r) = (progress.clone(), result.clone());
        let settings = self.draft;
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        std::thread::spawn(move || {
            let res = library::import(&path, settings, &p);
            *r.lock().unwrap() = Some(res);
        });
        self.job = Some(Job { title: format!("Generating lighting sequence for {name}"), progress, result, make_active: true });
    }

    pub fn start_regenerate(&mut self, id: &str) {
        if self.job.is_some() {
            self.notify("Please wait for the current generation to finish.", true);
            return;
        }
        let Some(set) = self.set_by_id(id).cloned() else { return };
        let progress = Arc::new(Progress::default());
        let result = Arc::new(Mutex::new(None));
        let (p, r) = (progress.clone(), result.clone());
        let settings = self.draft;
        let title = format!("Regenerating {}", set.name);
        std::thread::spawn(move || {
            let mut set = set;
            let res = library::regenerate(&mut set, settings, &p).map(|_| set);
            *r.lock().unwrap() = Some(res);
        });
        self.job = Some(Job { title, progress, result, make_active: false });
    }

    fn poll_job(&mut self) {
        let Some(job) = &self.job else { return };
        let done = job.result.lock().unwrap().take();
        if let Some(res) = done {
            let make_active = job.make_active;
            self.job = None;
            self.tex.clear();
            self.sets = library::list_sets();
            match res {
                Ok(set) => {
                    self.notify(format!("{} is ready - {} frames generated.", set.name, set.frames.len()), false);
                    if make_active || self.cfg.active_set.is_none() {
                        self.cfg.active_set = Some(set.id.clone());
                    }
                    self.library_selected = Some(set.id.clone());
                    self.cfg.generation = set.settings;
                    // Make the engine re-apply the fresh files.
                    self.save_now();
                }
                Err(e) => self.notify(e, true),
            }
        }
    }

    fn poll_location(&mut self) {
        let Some(rx) = &self.location_job else { return };
        if let Ok(res) = rx.try_recv() {
            self.location_job = None;
            match res {
                Ok((lat, lon)) => {
                    self.cfg.latitude = (lat * 1e4).round() / 1e4;
                    self.cfg.longitude = (lon * 1e4).round() / 1e4;
                    self.cfg.auto_sun = true;
                    self.notify("Location detected. Sunrise and sunset now follow your position.", false);
                }
                Err(e) => self.notify(e, true),
            }
        }
    }

    pub fn detect_location(&mut self) {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(platform::detect_location());
        });
        self.location_job = Some(rx);
    }

    /// Put the user's previous wallpapers back and stop changing them.
    pub fn restore_original(&mut self) {
        let originals = self.cfg.original_wallpapers.clone();
        if originals.is_empty() {
            self.notify("No previous wallpaper was recorded.", true);
            return;
        }
        self.cfg.enabled = false;
        self.save_now();
        let mut errors = vec![];
        for (monitor, path) in &originals {
            let m = if monitor == "*" { None } else { Some(monitor.as_str()) };
            if let Err(e) = platform::set_wallpaper(m, std::path::Path::new(path)) {
                errors.push(e);
            }
        }
        if errors.is_empty() {
            self.notify("Original wallpaper restored. Automatic changes are off.", false);
        } else {
            self.notify(format!("Some wallpapers could not be restored: {}", errors.join("; ")), true);
        }
    }

    fn handle_drops(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| p.is_file()).collect());
        if let Some(p) = dropped.into_iter().next() {
            self.page = Page::Library;
            self.start_import(p);
        }
    }

    fn nav(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(34.0, 34.0), egui::Sense::hover());
            match &self.logo {
                Some(t) => {
                    egui::Image::from_texture(t).paint_at(ui, r);
                }
                None => theme::logo(ui.painter(), r.center(), 15.0),
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(egui::RichText::new("LumaCycle").size(18.0).strong());
                ui.label(egui::RichText::new("Dynamic Wallpaper Engine").size(11.0).color(theme::MUTED));
            });
        });
        ui.add_space(22.0);
        for p in Page::ALL {
            let selected = self.page == p;
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 38.0), egui::Sense::click());
            let fill = if selected {
                theme::CARD_HI
            } else if resp.hovered() {
                theme::CARD
            } else {
                egui::Color32::TRANSPARENT
            };
            ui.painter().rect_filled(rect, 9, fill);
            if selected {
                let bar = egui::Rect::from_min_size(rect.min + egui::vec2(0.0, 9.0), egui::vec2(3.0, 20.0));
                ui.painter().rect_filled(bar, 2, theme::ACCENT);
            }
            ui.painter().text(
                rect.left_center() + egui::vec2(16.0, 0.0),
                egui::Align2::LEFT_CENTER,
                p.label(),
                egui::FontId::proportional(14.5),
                if selected { theme::TEXT } else { theme::MUTED },
            );
            if resp.clicked() {
                self.page = p;
                if p == Page::Monitors {
                    self.monitors = platform::monitors();
                }
            }
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
            ui.add_space(8.0);
            ui.label(egui::RichText::new(format!("v{}", env!("CARGO_PKG_VERSION"))).size(11.0).color(theme::MUTED));
            if let UpdateState::Available(rel) = &self.update.state {
                let label = format!("Update to v{}", rel.version);
                if ui.add(theme::primary(&label)).on_hover_text("A new version of LumaCycle is available").clicked() {
                    self.page = Page::Settings;
                }
                ui.add_space(4.0);
            }
            let running = self.engine_running();
            let (dot, text) = if !self.cfg.enabled {
                (theme::MUTED, "Automatic changes off")
            } else if self.cfg.paused {
                (theme::ACCENT, "Paused")
            } else if running || !cfg!(windows) {
                (theme::OK, "Engine running")
            } else {
                (theme::WARN, "Engine starting...")
            };
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 4.0, dot);
                ui.label(egui::RichText::new(text).size(12.0).color(theme::MUTED));
            });
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.tex.poll(&ctx);
        self.poll_job();
        self.poll_location();
        self.poll_updates(&ctx);
        self.handle_drops(&ctx);

        egui::Panel::left("nav")
            .resizable(false)
            .exact_size(236.0)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(theme::PANEL).inner_margin(egui::Margin::symmetric(14, 16)))
            .show(ui, |ui| self.nav(ui));

        egui::CentralPanel::no_frame()
            .frame(egui::Frame::NONE.fill(theme::BG).inner_margin(egui::Margin { left: 28, right: 8, top: 22, bottom: 22 }))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    // Keep content clear of the scroll bar.
                    egui::Frame::NONE.inner_margin(egui::Margin { left: 0, right: 20, top: 0, bottom: 8 }).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        match self.page {
                            Page::Dashboard => pages::dashboard(self, ui),
                            Page::Library => pages::library(self, ui),
                            Page::Lighting => pages::lighting(self, ui),
                            Page::Schedule => pages::schedule(self, ui),
                            Page::Monitors => pages::monitors(self, ui),
                            Page::Settings => pages::settings(self, ui),
                        }
                    });
                });
            });

        pages::overlays(self, &ctx);
        self.sync_config();

        // Closing the window: optionally stop the background engine too.
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.cfg != self.saved_cfg {
                self.save_now();
            }
            if !self.cfg.keep_in_tray {
                platform::notify_background_quit();
            }
        }

        // Keep the clock ticking and animations smooth, without busy-looping.
        if self.playing
            || self.job.is_some()
            || self.location_job.is_some()
            || self.tune.rendering.is_some()
            || self.export.is_some()
            || matches!(self.update.state, UpdateState::Installing(_))
        {
            ctx.request_repaint_after(Duration::from_millis(33));
        } else {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }
}
