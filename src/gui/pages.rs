//! The individual screens of the window.

use super::theme::{self, ACCENT, MUTED};
use super::widgets::{self, paint_cover, paint_placeholder, stage_chip, time_edit, timeline};
use super::{App, Page};
use crate::config::{MonitorMode, INTERVALS};
use crate::cycle;
use crate::engine::{self, Intensity, Stage};
use crate::library::{self, GenerationSettings, Quality, WallpaperSet};
use crate::platform;
use crate::schedule::{self, DayTimes, FIELD_NAMES};
use crate::sun::SunTimes;
use chrono::{Local, Timelike};
use eframe::egui::{self, Color32, RichText, Stroke, Vec2};
use std::sync::mpsc::channel;
use std::sync::Arc;

/// Minute of the day whose cycle position is closest to `pos`.
fn minute_for_pos(times: &DayTimes, pos: f32) -> f32 {
    let mut best = (f32::MAX, 0.0);
    for m in (0..1440).step_by(2) {
        let p = times.position_at(m as f32);
        let d = (p - pos).rem_euclid(8.0);
        let d = d.min(8.0 - d);
        if d < best.0 {
            best = (d, m as f32);
        }
    }
    best.1
}

fn pick_image() -> Option<std::path::PathBuf> {
    rfd::FileDialog::new()
        .set_title("Choose a wallpaper image")
        .add_filter("Images", &library::SUPPORTED_EXTENSIONS)
        .pick_file()
}

fn greeting() -> &'static str {
    match Local::now().hour() {
        5..=11 => "Good morning",
        12..=17 => "Good afternoon",
        18..=21 => "Good evening",
        _ => "Good night",
    }
}

// ---------------------------------------------------------------------------
// Dashboard
// ---------------------------------------------------------------------------

pub fn dashboard(app: &mut App, ui: &mut egui::Ui) {
    let now = schedule::now_minutes();
    let times = schedule::effective_times(&app.cfg);

    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new(greeting()).size(26.0).strong());
            ui.label(
                RichText::new(Local::now().format("%A, %d %B  -  %H:%M").to_string()).color(MUTED),
            );
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let live_pos = cycle::position(&app.cfg, now);
            let stage = engine::stage_at(live_pos);
            let col = theme::rgb(stage.ui_color());
            egui::Frame::NONE
                .fill(col.linear_multiply(0.25))
                .stroke(Stroke::new(1.0, col))
                .corner_radius(20)
                .inner_margin(egui::Margin::symmetric(14, 6))
                .show(ui, |ui| {
                    let state = if !app.cfg.enabled {
                        "Off"
                    } else if app.cfg.paused {
                        "Paused"
                    } else if app.cfg.manual_pos.is_some() {
                        "Pinned"
                    } else {
                        "Live"
                    };
                    ui.label(RichText::new(format!("{state}  -  {}", stage.name())).strong());
                });
        });
    });
    ui.add_space(8.0);

    let Some(set) = app.active_set().cloned() else {
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Start with one photo").size(22.0).strong());
                ui.label(
                    RichText::new(
                        "LumaCycle turns a single image into a full day: morning, golden hour, sunset, dusk, twilight and night.",
                    )
                    .color(MUTED),
                );
                ui.add_space(12.0);
                if ui.add(theme::primary("Import an image...")).clicked() {
                    if let Some(p) = pick_image() {
                        app.page = Page::Library;
                        app.start_import(p);
                    }
                }
                ui.label(RichText::new("You can also drag and drop a JPG, PNG or WebP onto this window.").size(12.0).color(MUTED));
            });
            ui.add_space(30.0);
        });
        return;
    };

    // Animate the preview clock: a whole day in 16 seconds.
    if app.playing {
        let dt = ui.input(|i| i.stable_dt).min(0.1);
        let m = app.preview_minute.unwrap_or(now) + dt * 1440.0 / 16.0;
        app.preview_minute = Some(m.rem_euclid(1440.0));
    }
    let previewing = app.preview_minute.is_some();
    let (pos, shown_minute) = match app.preview_minute {
        Some(m) => (times.position_at(m), m),
        None => (cycle::position(&app.cfg, now), now),
    };
    let idx = set.frame_for_pos(pos);

    // Hero preview.
    let w = ui.available_width();
    let h = (w * set.height as f32 / set.width.max(1) as f32).clamp(240.0, 470.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), egui::Sense::hover());
    let fast = app.playing;
    // Frames come with 1280 px previews; only sets made by older versions
    // (640 px previews) fall back to decoding the full-size frame.
    let thumb = set.thumb_path(idx).and_then(|p| app.tex.get(&p, 1280));
    let small_thumb = thumb.as_ref().map(|t| t.size()[0] < 1000).unwrap_or(false);
    let full = if fast || !small_thumb { None } else { set.frame_path(idx).and_then(|p| app.tex.get(&p, 1600)) };
    match full.or(thumb) {
        Some(t) => paint_cover(ui, rect, &t, 14),
        None => paint_placeholder(ui, rect, 14, "Loading preview..."),
    }
    // Bottom shade with caption.
    {
        use egui::epaint::{Mesh, Vertex, WHITE_UV};
        let shade = egui::Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - 110.0), rect.max);
        let mut mesh = Mesh::default();
        let top = Color32::from_black_alpha(0);
        let bot = Color32::from_black_alpha(190);
        for (p, c) in [
            (shade.left_top(), top),
            (shade.right_top(), top),
            (shade.right_bottom(), bot),
            (shade.left_bottom(), bot),
        ] {
            mesh.vertices.push(Vertex { pos: p, uv: WHITE_UV, color: c });
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        ui.painter().add(mesh);
        let stage = engine::stage_at(pos);
        ui.painter().text(
            egui::pos2(rect.left() + 22.0, rect.bottom() - 46.0),
            egui::Align2::LEFT_BOTTOM,
            stage.name(),
            egui::FontId::proportional(30.0),
            Color32::WHITE,
        );
        ui.painter().text(
            egui::pos2(rect.left() + 22.0, rect.bottom() - 20.0),
            egui::Align2::LEFT_BOTTOM,
            format!(
                "{}  -  frame {} of {}  -  {}",
                schedule::fmt_minutes(shown_minute as u32),
                idx + 1,
                set.frames.len(),
                set.name
            ),
            egui::FontId::proportional(13.5),
            Color32::from_white_alpha(210),
        );
        let badge = if previewing { "PREVIEW" } else { "ON YOUR DESKTOP" };
        let galley_rect = egui::Rect::from_min_size(rect.min + egui::vec2(16.0, 16.0), egui::vec2(if previewing { 84.0 } else { 136.0 }, 26.0));
        ui.painter().rect_filled(galley_rect, 13, if previewing { ACCENT } else { Color32::from_black_alpha(150) });
        ui.painter().text(
            galley_rect.center(),
            egui::Align2::CENTER_CENTER,
            badge,
            egui::FontId::proportional(11.5),
            if previewing { Color32::from_rgb(30, 20, 10) } else { Color32::WHITE },
        );
    }
    ui.add_space(10.0);

    // Timeline + playback.
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            theme::section_title(ui, "Day-to-night timeline", "Drag across the bar to preview any moment.");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(previewing, egui::Button::new("Back to now")).clicked() {
                    app.preview_minute = None;
                    app.playing = false;
                }
                let label = if app.playing { "Pause preview" } else { "Play the day" };
                if ui.button(label).clicked() {
                    app.playing = !app.playing;
                }
            });
        });
        timeline(ui, &times, now, &mut app.preview_minute, 28.0);
    });
    ui.add_space(10.0);

    // Controls.
    ui.columns(2, |cols| {
        theme::card().show(&mut cols[0], |ui| {
            ui.set_width(ui.available_width());
            theme::section_title(ui, "Controls", "");
            ui.checkbox(&mut app.cfg.enabled, "Change my wallpaper automatically");
            ui.horizontal_wrapped(|ui| {
                let pause_label = if app.cfg.paused { "Resume cycle" } else { "Pause cycle" };
                if ui.add_enabled(app.cfg.enabled, egui::Button::new(pause_label)).clicked() {
                    app.cfg.paused = !app.cfg.paused;
                }
                if ui.add_enabled(app.cfg.manual_pos.is_some(), egui::Button::new("Follow the clock")).clicked() {
                    app.cfg.manual_pos = None;
                    app.cfg.paused = false;
                    app.preview_minute = None;
                }
                if ui
                    .add_enabled(!app.cfg.original_wallpapers.is_empty(), egui::Button::new("Restore original wallpaper"))
                    .clicked()
                {
                    app.restore_original();
                }
            });
            if let Some(p) = app.cfg.manual_pos {
                ui.label(
                    RichText::new(format!("Pinned to {} until you choose \"Follow the clock\".", engine::stage_at(p).name()))
                        .size(12.5)
                        .color(ACCENT),
                );
            } else {
                ui.label(
                    RichText::new(format!("Updates every {} min, following your timeline.", app.cfg.interval_minutes))
                        .size(12.5)
                        .color(MUTED),
                );
            }
        });
        theme::card().show(&mut cols[1], |ui| {
            ui.set_width(ui.available_width());
            theme::section_title(ui, "Lighting stages", "Click a stage to preview it, then show it on your desktop.");
            ui.horizontal_wrapped(|ui| {
                let current = engine::stage_at(pos);
                for s in Stage::ALL {
                    if stage_chip(ui, s, current == s && previewing).clicked() {
                        app.playing = false;
                        app.preview_minute = Some(minute_for_pos(&times, s.index() as f32));
                    }
                }
            });
            ui.add_space(2.0);
            let frame_pos = set.frames.get(idx).map(|f| f.pos).unwrap_or(pos);
            if ui
                .add_enabled(previewing && app.cfg.enabled, theme::primary("Show this on my desktop"))
                .on_disabled_hover_text("Pick a stage or a time on the timeline first.")
                .clicked()
            {
                app.cfg.manual_pos = Some(frame_pos);
                app.cfg.paused = false;
                app.playing = false;
                app.save_now();
                app.notify(format!("Desktop pinned to {}.", engine::stage_at(frame_pos).name()), false);
            }
        });
    });
    ui.add_space(10.0);

    // Filmstrip.
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        theme::section_title(ui, "Full sequence", &format!("{} frames generated from one photo.", set.frames.len()));
        filmstrip(app, ui, &set, Some(idx), |app, i, times_pos| {
            app.playing = false;
            app.preview_minute = Some(minute_for_pos(&times, times_pos));
            let _ = i;
        });
    });
}

fn filmstrip(
    app: &mut App,
    ui: &mut egui::Ui,
    set: &WallpaperSet,
    current: Option<usize>,
    mut on_click: impl FnMut(&mut App, usize, f32),
) {
    egui::ScrollArea::horizontal().id_salt(("strip", &set.id)).show(ui, |ui| {
        ui.horizontal(|ui| {
            for (i, f) in set.frames.iter().enumerate() {
                let tw = 150.0;
                let th = (tw * set.height as f32 / set.width.max(1) as f32).clamp(60.0, 110.0);
                let (r, resp) = ui.allocate_exact_size(Vec2::new(tw, th + 22.0), egui::Sense::click());
                let img = egui::Rect::from_min_size(r.min, Vec2::new(tw, th));
                match set.thumb_path(i).and_then(|p| app.tex.get(&p, 320)) {
                    Some(t) => paint_cover(ui, img, &t, 8),
                    None => paint_placeholder(ui, img, 8, ""),
                }
                if current == Some(i) {
                    ui.painter().rect_stroke(img, 8, Stroke::new(2.5, ACCENT), egui::StrokeKind::Outside);
                } else if resp.hovered() {
                    ui.painter().rect_stroke(img, 8, Stroke::new(1.5, Color32::WHITE), egui::StrokeKind::Outside);
                }
                ui.painter().text(
                    egui::pos2(img.left() + 2.0, img.bottom() + 4.0),
                    egui::Align2::LEFT_TOP,
                    format!("{:02}  {}", i + 1, engine::stage_at(f.pos).name()),
                    egui::FontId::proportional(11.5),
                    if current == Some(i) { ACCENT } else { MUTED },
                );
                if resp.clicked() {
                    on_click(app, i, f.pos);
                }
            }
        });
    });
}

// ---------------------------------------------------------------------------
// Library
// ---------------------------------------------------------------------------

pub fn library(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| theme::page_header(ui, "Wallpapers", "Import one photo and LumaCycle generates its entire day."));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add_enabled(app.job.is_none(), theme::primary("Import image...")).clicked() {
                if let Some(p) = pick_image() {
                    app.start_import(p);
                }
            }
        });
    });

    if let Some(job) = &app.job {
        let frac = job.progress.fraction();
        let done = job.progress.done.load(std::sync::atomic::Ordering::Relaxed);
        let total = job.progress.total.load(std::sync::atomic::Ordering::Relaxed);
        let title = job.title.clone();
        let progress = job.progress.clone();
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new());
                ui.label(RichText::new(title).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Cancel").clicked() {
                        progress.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                });
            });
            ui.add(
                egui::ProgressBar::new(frac)
                    .text(format!("{done} of {} frames", total.max(1)))
                    .fill(ACCENT)
                    .animate(true),
            );
        });
        ui.add_space(8.0);
    }

    let g = app.cfg.generation;
    ui.label(
        RichText::new(format!(
            "New imports: {} frames, {}. Change this under Lighting engine. Drag and drop works too.",
            g.total_frames(),
            g.quality.label()
        ))
        .size(12.5)
        .color(MUTED),
    );
    ui.add_space(6.0);

    if app.sets.is_empty() {
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("No wallpapers yet").size(18.0).strong());
                ui.label(RichText::new("Supported formats: JPG, JPEG, PNG and WebP, at any resolution (4K, 5K, ultrawide).").color(MUTED));
            });
            ui.add_space(20.0);
        });
        return;
    }

    // Card grid: as many columns as fit, cards share the width evenly.
    let gap = 12.0;
    let avail = ui.available_width();
    let cols = ((avail + gap) / (250.0 + gap)).floor().clamp(1.0, 4.0) as usize;
    let card_w = ((avail - gap * (cols as f32 - 1.0)) / cols as f32).floor();
    let sets = app.sets.clone();
    for row in sets.chunks(cols) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for set in row {
                ui.allocate_ui_with_layout(Vec2::new(card_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    set_card(app, ui, set, card_w);
                });
            }
        });
        ui.add_space(gap);
    }

    if let Some(sel) = app.library_selected.clone().and_then(|id| app.set_by_id(&id).cloned()) {
        ui.add_space(8.0);
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            theme::section_title(
                ui,
                &format!("{} - all frames", sel.name),
                &format!(
                    "{} x {} px, {} frames, {}. Generated once and cached on disk.",
                    sel.width,
                    sel.height,
                    sel.frames.len(),
                    sel.settings.quality.label()
                ),
            );
            if let Some((ew, eh)) = sel.enhanced {
                ui.label(
                    RichText::new(format!("AI-enhanced from {} x {} to {ew} x {eh} for your screen.", sel.width, sel.height))
                        .size(12.5)
                        .color(theme::OK),
                );
            }
            ui.horizontal_wrapped(|ui| {
                match &app.export {
                    Some(ex) => {
                        ui.add(egui::Spinner::new());
                        ui.label(format!("Exporting time-lapse... {:.0}%", ex.progress.fraction() * 100.0));
                        if ui.button("Cancel").clicked() {
                            ex.progress.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                    None => {
                        if ui
                            .button("Export time-lapse (GIF)")
                            .on_hover_text("Save the whole day as a short looping animation to share")
                            .clicked()
                        {
                            let ctx = ui.ctx().clone();
                            app.start_export(&ctx, &sel);
                        }
                    }
                }
            });
            let missing = app.missing_frames(&sel);
            if missing > 0 {
                ui.colored_label(theme::WARN, format!("{missing} frame files are missing - they will be regenerated automatically, or click Regenerate."));
            }
            filmstrip(app, ui, &sel, None, |app, _i, pos| {
                app.page = Page::Dashboard;
                let times = schedule::effective_times(&app.cfg);
                app.preview_minute = Some(minute_for_pos(&times, pos));
            });
        });
    }
}

fn set_card(app: &mut App, ui: &mut egui::Ui, set: &WallpaperSet, w: f32) {
    let active = app.active_set().map(|s| s.id == set.id).unwrap_or(false);
    let selected = app.library_selected.as_deref() == Some(set.id.as_str());
    let inner = w - 22.0; // margins + stroke
    egui::Frame::NONE
        .fill(theme::CARD)
        .stroke(Stroke::new(if selected { 1.5 } else { 1.0 }, if selected { ACCENT } else { theme::BORDER }))
        .corner_radius(14)
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_width(inner);
            ui.vertical(|ui| {
                let th = (inner * 9.0 / 16.0).round();
                let (r, resp) = ui.allocate_exact_size(Vec2::new(inner, th), egui::Sense::click());
                // Split preview: day on the left, night on the right.
                let day = set.thumb_path(set.frame_for_pos(1.0)).and_then(|p| app.tex.get(&p, 480));
                let night = set.thumb_path(set.frame_for_pos(7.0)).and_then(|p| app.tex.get(&p, 480));
                match (day, night) {
                    (Some(d), Some(n)) => {
                        let left = egui::Rect::from_min_max(r.min, egui::pos2(r.center().x, r.bottom()));
                        let right = egui::Rect::from_min_max(egui::pos2(r.center().x, r.top()), r.max);
                        egui::Image::from_texture(&d)
                            .uv(egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(0.5, 1.0)))
                            .corner_radius(egui::CornerRadius { nw: 10, sw: 10, ne: 0, se: 0 })
                            .paint_at(ui, left);
                        egui::Image::from_texture(&n)
                            .uv(egui::Rect::from_min_max(egui::pos2(0.5, 0.0), egui::pos2(1.0, 1.0)))
                            .corner_radius(egui::CornerRadius { nw: 0, sw: 0, ne: 10, se: 10 })
                            .paint_at(ui, right);
                    }
                    _ => paint_placeholder(ui, r, 10, "Loading..."),
                }
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    app.library_selected = Some(set.id.clone());
                }
                ui.add_space(6.0);
                // Name (shortened with ... when long; full name on hover) + badge.
                ui.horizontal(|ui| {
                    let badge_w = if active { 58.0 } else { 0.0 };
                    ui.allocate_ui_with_layout(
                        Vec2::new((inner - badge_w).max(40.0), 20.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.add(egui::Label::new(RichText::new(&set.name).strong()).truncate())
                                .on_hover_text(&set.name);
                        },
                    );
                    if active {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            theme::badge(ui, if app.cfg.rotate_daily { "TODAY" } else { "ACTIVE" }, theme::OK);
                        });
                    }
                });
                ui.add(
                    egui::Label::new(
                        RichText::new(match set.enhanced {
                            Some((w, h)) => format!("{w} x {h} (AI)  ·  {} frames", set.frames.len()),
                            None => format!("{} x {}  ·  {} frames", set.width, set.height, set.frames.len()),
                        })
                            .size(12.0)
                            .color(MUTED),
                    )
                    .truncate(),
                );
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    if ui.add_enabled(!active, egui::Button::new(if active { "In use" } else { "Use" })).clicked() {
                        app.cfg.active_set = Some(set.id.clone());
                        app.cfg.manual_pos = None;
                        app.library_selected = Some(set.id.clone());
                    }
                    if ui
                        .add_enabled(app.job.is_none(), egui::Button::new("Regenerate"))
                        .on_hover_text("Re-create every frame with the current Lighting engine settings")
                        .clicked()
                    {
                        app.start_regenerate(&set.id);
                    }
                    if ui.button("Folder").on_hover_text("Open the generated files").clicked() {
                        platform::open_folder(&set.dir());
                    }
                    if ui.button("Delete").clicked() {
                        app.confirm_delete = Some(set.id.clone());
                    }
                });
            });
        });
}

// ---------------------------------------------------------------------------
// Lighting engine
// ---------------------------------------------------------------------------

fn update_tune(app: &mut App, ctx: &egui::Context) {
    let Some(id) = app.library_selected.clone().or(app.cfg.active_set.clone()) else { return };
    // Load (and downscale) the original of the selected set.
    if app.tune.source_set.as_deref() != Some(id.as_str()) && app.tune.loading_source.is_none() {
        if let Some(set) = app.set_by_id(&id).cloned() {
            let (tx, rx) = channel();
            let c = ctx.clone();
            std::thread::spawn(move || {
                // Preview from the (AI-enhanced, if any) source at 800 px.
                let path = if set.enhanced.is_some() { set.dir().join("enhanced.jpg") } else { set.original_path() };
                let img = library::load_rgb(&path)
                    .or_else(|_| library::load_rgb(&set.original_path()))
                    .ok()
                    .map(|i| (set.id.clone(), library::downscale(&i, 800)));
                let _ = tx.send(img);
                c.request_repaint();
            });
            app.tune.loading_source = Some(rx);
        }
    }
    if let Some(rx) = &app.tune.loading_source {
        if let Ok(res) = rx.try_recv() {
            app.tune.loading_source = None;
            if let Some((sid, img)) = res {
                app.tune.original_tex = Some(ctx.load_texture(
                    "tune-original",
                    egui::ColorImage::from_rgb([img.width() as usize, img.height() as usize], img.as_raw()),
                    egui::TextureOptions::LINEAR,
                ));
                app.tune.scene = Some(Arc::new(crate::engine::Scene::analyse(&img)));
                app.tune.source = Some(Arc::new(img));
                app.tune.source_set = Some(sid);
                app.tune.rendered_for = None;
            }
        }
    }
    // Render the preview whenever settings or stage change.
    if let Some(rx) = &app.tune.rendering {
        if let Ok((pos, s, sid, img)) = rx.try_recv() {
            app.tune.rendering = None;
            app.tune.texture = Some(ctx.load_texture(
                "tune-preview",
                egui::ColorImage::from_rgb([img.width() as usize, img.height() as usize], img.as_raw()),
                egui::TextureOptions::LINEAR,
            ));
            app.tune.rendered_for = Some((pos, s, sid));
        }
    }
    let want = (app.tune.pos, app.draft, app.tune.source_set.clone().unwrap_or_default());
    if app.tune.rendering.is_none() && app.tune.rendered_for.as_ref() != Some(&want) {
        if let (Some(src), Some(scene)) = (app.tune.source.clone(), app.tune.scene.clone()) {
            let (tx, rx) = channel();
            let c = ctx.clone();
            let (pos, s, sid) = want;
            std::thread::spawn(move || {
                let img = crate::engine::render_scene(&src, &scene, &crate::engine::grade_at(pos, &s.intensity));
                let _ = tx.send((pos, s, sid, img));
                c.request_repaint();
            });
            app.tune.rendering = Some(rx);
        }
    }
}

pub fn lighting(app: &mut App, ui: &mut egui::Ui) {
    theme::page_header(
        ui,
        "Lighting engine",
        "Re-lights one photo through the day: sky colour, sun direction, glowing lights, stars and night vision.",
    );
    update_tune(app, ui.ctx());

    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            theme::section_title(ui, "Sequence", "How many images make up one day.");
            labeled_slider(ui, "Frames per stage", egui::Slider::new(&mut app.draft.frames_per_stage, 1..=12));
            muted_wrap(
                ui,
                &format!(
                    "{} images per day - a new frame roughly every {} minutes on average.",
                    app.draft.total_frames(),
                    1440 / app.draft.total_frames()
                ),
            );
            ui.add_space(6.0);
            ui.checkbox(&mut app.draft.enhance, "AI-enhance photos smaller than my screen");
            muted_wrap(
                ui,
                "Small or low-resolution photos are upscaled once with an AI model (Real-ESRGAN) so the wallpaper stays crisp on large and 4K screens. Takes a little longer to generate.",
            );
            ui.add_space(6.0);
            egui::ComboBox::from_label("Image quality")
                .selected_text(app.draft.quality.label())
                .show_ui(ui, |ui| {
                    for q in Quality::ALL {
                        ui.selectable_value(&mut app.draft.quality, q, q.label());
                    }
                });
        });
        ui.add_space(8.0);
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            theme::section_title(ui, "Intensity", "Fine-tune the look, then regenerate.");
            let k = &mut app.draft.intensity;
            labeled_slider(ui, "Night darkness", egui::Slider::new(&mut k.darkness, 0.3..=1.6).fixed_decimals(2));
            labeled_slider(ui, "Colour grading", egui::Slider::new(&mut k.color, 0.0..=2.0).fixed_decimals(2));
            labeled_slider(ui, "Atmosphere", egui::Slider::new(&mut k.atmosphere, 0.0..=2.0).fixed_decimals(2));
            muted_wrap(
                ui,
                "Darkness: how dark evening and night get. Colour: sky colours, sun warmth and tints. Atmosphere: stars, sun glow, haze and vignette.",
            );
            if ui.button("Reset to defaults").clicked() {
                app.draft = GenerationSettings::default();
            }
        });
        ui.add_space(8.0);
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let target = app.library_selected.clone().or(app.cfg.active_set.clone());
            let name = target.as_ref().and_then(|id| app.set_by_id(id)).map(|s| s.name.clone());
            let changed = app.draft != app.cfg.generation;
            theme::section_title(
                ui,
                "Apply",
                if changed { "You have unsaved changes." } else { "These settings are used for new imports." },
            );
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(changed, egui::Button::new("Save as default")).clicked() {
                    app.cfg.generation = app.draft;
                }
                if let (Some(id), Some(name)) = (target, name) {
                    if ui
                        .add_enabled(app.job.is_none(), theme::primary(&format!("Regenerate \"{name}\"")))
                        .clicked()
                    {
                        app.cfg.generation = app.draft;
                        app.start_regenerate(&id);
                        app.page = Page::Library;
                    }
                }
            });
        });

        let ui = &mut cols[1];
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            theme::section_title(ui, "Live preview", "Rendered by the same engine at reduced size.");
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                let cur = engine::stage_at(app.tune.pos);
                for s in Stage::ALL {
                    if stage_chip(ui, s, cur == s && (app.tune.pos - s.index() as f32).abs() < 0.01).clicked() {
                        app.tune.pos = s.index() as f32;
                    }
                }
            });
            labeled_slider(ui, "Time of day", egui::Slider::new(&mut app.tune.pos, 0.0..=7.99).show_value(false));
            let w = ui.available_width();
            let aspect = app
                .tune
                .original_tex
                .as_ref()
                .map(|t| t.size_vec2().y / t.size_vec2().x.max(1.0))
                .unwrap_or(9.0 / 16.0);
            let h = w * aspect;
            for (label, tex) in [("Original", app.tune.original_tex.clone()), (engine::stage_at(app.tune.pos).name(), app.tune.texture.clone())] {
                ui.label(RichText::new(label).size(12.5).color(MUTED));
                let (r, _) = ui.allocate_exact_size(Vec2::new(w, h), egui::Sense::hover());
                match tex {
                    Some(t) => paint_cover(ui, r, &t, 10),
                    None => paint_placeholder(
                        ui,
                        r,
                        10,
                        if app.sets.is_empty() { "Import a wallpaper to preview" } else { "Rendering..." },
                    ),
                }
            }
            let g = engine::grade_at(app.tune.pos, &app.draft.intensity);
            ui.label(
                RichText::new(format!(
                    "Exposure {:+.2} EV  -  {:.0} K  -  saturation {:.2}  -  gamma {:.2}  -  night {:.0}%",
                    g.exposure,
                    g.temperature,
                    g.saturation,
                    g.gamma,
                    g.night * 100.0
                ))
                .size(12.0)
                .color(MUTED),
            );
        });
    });
    let _ = Intensity::default;
}

// ---------------------------------------------------------------------------
// Schedule
// ---------------------------------------------------------------------------

pub fn schedule(app: &mut App, ui: &mut egui::Ui) {
    theme::page_header(ui, "Day & night timeline", "When each lighting stage appears on your desktop.");
    let now = schedule::now_minutes();
    let times = schedule::effective_times(&app.cfg);

    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        let mut preview = None;
        timeline(ui, &times, now, &mut preview, 34.0);
        if let Some(m) = preview {
            app.preview_minute = Some(m);
            app.page = Page::Dashboard;
        }
    });
    ui.add_space(10.0);

    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            theme::section_title(ui, "Sunrise & sunset", "Set times yourself or calculate them from your location every day.");
            ui.radio_value(&mut app.cfg.auto_sun, false, "Use my own times");
            ui.radio_value(&mut app.cfg.auto_sun, true, "Calculate from my location");
            ui.add_enabled_ui(app.cfg.auto_sun, |ui| {
                egui::Grid::new("loc").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    ui.label("Latitude");
                    ui.add(egui::DragValue::new(&mut app.cfg.latitude).range(-90.0..=90.0).speed(0.05).max_decimals(4).suffix(" deg"));
                    ui.end_row();
                    ui.label("Longitude");
                    ui.add(egui::DragValue::new(&mut app.cfg.longitude).range(-180.0..=180.0).speed(0.05).max_decimals(4).suffix(" deg"));
                    ui.end_row();
                });
            });
            ui.horizontal(|ui| {
                if app.location_job.is_some() {
                    ui.add(egui::Spinner::new());
                    ui.label("Asking Windows for your location...");
                } else if ui.button("Detect my location").clicked() {
                    app.detect_location();
                }
            });
            match schedule::today_sun(&app.cfg) {
                Some(SunTimes::Normal { sunrise, noon, sunset }) => {
                    ui.label(
                        RichText::new(format!(
                            "Today: sunrise {}, solar noon {}, sunset {}",
                            schedule::fmt_minutes(sunrise as u32),
                            schedule::fmt_minutes(noon as u32),
                            schedule::fmt_minutes(sunset as u32)
                        ))
                        .color(theme::OK),
                    );
                }
                Some(SunTimes::AlwaysUp { .. }) => {
                    ui.colored_label(ACCENT, "Midnight sun today - using your own times instead.");
                }
                Some(SunTimes::AlwaysDown { .. }) => {
                    ui.colored_label(ACCENT, "Polar night today - using your own times instead.");
                }
                None => {}
            }
        });
        ui.add_space(8.0);
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            theme::section_title(ui, "Update interval", "How often the wallpaper may change.");
            ui.horizontal_wrapped(|ui| {
                for i in INTERVALS {
                    ui.selectable_value(&mut app.cfg.interval_minutes, i, format!("{i} min"));
                }
            });
            ui.label(
                RichText::new("The wallpaper is only replaced when the frame actually changes.").size(12.0).color(MUTED),
            );
        });

        let ui = &mut cols[1];
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let auto = app.cfg.auto_sun && matches!(schedule::today_sun(&app.cfg), Some(SunTimes::Normal { .. }));
            theme::section_title(
                ui,
                "Key times",
                if auto { "Calculated from today's sun position." } else { "Drag the numbers to adjust." },
            );
            let mut arr = if auto { times.to_array() } else { app.cfg.times.to_array() };
            let descriptions = [
                "Night look ends, dawn begins",
                "Half-way from night to morning",
                "Fresh morning light",
                "Full daylight, original colours",
                "Warm, low sun",
                "Orange, red and pink",
                "Dusk and twilight follow, then night",
            ];
            let mut changed = false;
            // Two columns so the card never overflows; each stage's
            // description is shown on hover.
            egui::Grid::new("times").num_columns(2).spacing([14.0, 6.0]).show(ui, |ui| {
                for i in 0..7 {
                    ui.label(FIELD_NAMES[i]).on_hover_text(descriptions[i]);
                    changed |= time_edit(ui, &mut arr[i], !auto);
                    ui.end_row();
                }
            });
            ui.add(
                egui::Label::new(
                    RichText::new("Hover a name to see what it changes.").size(12.0).color(MUTED),
                )
                .wrap(),
            );
            if changed {
                app.cfg.times = DayTimes::from_array(arr);
            }
            if !auto {
                if !app.cfg.times.is_ordered() {
                    ui.colored_label(theme::WARN, "Times are out of order - they will be adjusted automatically.");
                    if ui.button("Fix order").clicked() {
                        app.cfg.times = app.cfg.times.normalized();
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Derive the rest from sunrise & sunset").clicked() {
                        let t = app.cfg.times;
                        let noon = if t.sunset > t.sunrise { (t.sunrise + t.sunset) / 2 } else { 12 * 60 };
                        app.cfg.times = DayTimes::from_sun(t.sunrise, noon, t.sunset);
                    }
                    if ui.button("Defaults").clicked() {
                        app.cfg.times = DayTimes::default();
                    }
                });
            }
        });
    });
}

// ---------------------------------------------------------------------------
// Monitors
// ---------------------------------------------------------------------------

pub fn monitors(app: &mut App, ui: &mut egui::Ui) {
    theme::page_header(ui, "Monitors", "Use one cycle everywhere or give every display its own wallpaper.");
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.radio_value(&mut app.cfg.monitor_mode, MonitorMode::Same, "Same wallpaper on all monitors");
            ui.radio_value(&mut app.cfg.monitor_mode, MonitorMode::Individual, "Individual wallpaper per monitor");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Refresh").clicked() {
                    app.monitors = platform::monitors();
                }
            });
        });
        ui.add_space(6.0);

        // Layout drawing.
        let mons = app.monitors.clone();
        if !mons.is_empty() {
            let minx = mons.iter().map(|m| m.x).min().unwrap_or(0) as f32;
            let miny = mons.iter().map(|m| m.y).min().unwrap_or(0) as f32;
            let maxx = mons.iter().map(|m| m.x + m.width).max().unwrap_or(1) as f32;
            let maxy = mons.iter().map(|m| m.y + m.height).max().unwrap_or(1) as f32;
            let w = ui.available_width();
            let scale = ((w - 20.0) / (maxx - minx)).min(220.0 / (maxy - miny));
            let (area, _) = ui.allocate_exact_size(Vec2::new(w, (maxy - miny) * scale + 10.0), egui::Sense::hover());
            let ox = area.left() + (w - (maxx - minx) * scale) / 2.0;
            for (i, m) in mons.iter().enumerate() {
                let r = egui::Rect::from_min_size(
                    egui::pos2(ox + (m.x as f32 - minx) * scale, area.top() + (m.y as f32 - miny) * scale),
                    Vec2::new(m.width as f32 * scale, m.height as f32 * scale),
                )
                .shrink(3.0);
                let set_id = app.cfg.set_for_monitor(Some(&m.id));
                let set = set_id.and_then(|id| app.set_by_id(&id).cloned());
                let pos = cycle::position(&app.cfg, schedule::now_minutes());
                match set.and_then(|s| s.thumb_path(s.frame_for_pos(pos))).and_then(|p| app.tex.get(&p, 480)) {
                    Some(t) => paint_cover(ui, r, &t, 6),
                    None => paint_placeholder(ui, r, 6, ""),
                }
                ui.painter().rect_stroke(r, 6, Stroke::new(1.5, theme::BORDER), egui::StrokeKind::Outside);
                ui.painter().text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("{}", i + 1),
                    egui::FontId::proportional(26.0),
                    Color32::WHITE,
                );
            }
        }
    });
    ui.add_space(8.0);
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        if app.monitors.is_empty() {
            ui.label("No monitors reported by Windows. The wallpaper will be applied to the whole desktop.");
            return;
        }
        let set_names: Vec<(String, String)> = app.sets.iter().map(|s| (s.id.clone(), s.name.clone())).collect();
        egui::Grid::new("mons").num_columns(2).spacing([20.0, 10.0]).show(ui, |ui| {
            for m in app.monitors.clone() {
                ui.label(RichText::new(&m.label).strong());
                if app.cfg.monitor_mode == MonitorMode::Same {
                    let name = app.active_set().map(|s| s.name.clone()).unwrap_or("-".into());
                    ui.label(RichText::new(name).color(MUTED));
                } else {
                    let current = app.cfg.set_for_monitor(Some(&m.id));
                    let label = current
                        .as_ref()
                        .and_then(|id| set_names.iter().find(|(i, _)| i == id))
                        .map(|(_, n)| n.clone())
                        .unwrap_or("Choose...".into());
                    egui::ComboBox::from_id_salt(("mon", &m.id)).selected_text(label).width(260.0).show_ui(ui, |ui| {
                        for (id, name) in &set_names {
                            if ui.selectable_label(current.as_deref() == Some(id.as_str()), name).clicked() {
                                app.cfg.monitor_sets.insert(m.id.clone(), id.clone());
                            }
                        }
                    });
                }
                ui.end_row();
            }
        });
        ui.label(
            RichText::new("Each image keeps its own resolution and is scaled to fill its monitor, including ultrawide displays.")
                .size(12.0)
                .color(MUTED),
        );
    });
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

pub fn settings(app: &mut App, ui: &mut egui::Ui) {
    theme::page_header(ui, "Settings", "Startup, background behaviour and storage.");
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        theme::section_title(ui, "Startup & tray", "");
        let mut autostart = app.cfg.start_with_windows;
        if ui.checkbox(&mut autostart, "Start LumaCycle with Windows (runs quietly in the tray)").changed() {
            match platform::set_autostart(autostart) {
                Ok(()) => {
                    app.cfg.start_with_windows = autostart;
                    app.autostart_on = autostart;
                }
                Err(e) => app.notify(format!("Could not change startup setting: {e}"), true),
            }
        }
        ui.checkbox(
            &mut app.cfg.keep_in_tray,
            "Keep running in the system tray when this window is closed",
        );
        ui.label(
            RichText::new(
                "The background engine is a separate, tiny process (a few MB of RAM). Closing this window frees all of the window's memory.",
            )
            .size(12.0)
            .color(MUTED),
        );
    });
    ui.add_space(8.0);
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        theme::section_title(ui, "Background engine", "");
        let running = app.engine_running();
        ui.label(if running { "Status: running" } else { "Status: not running" });
        ui.horizontal(|ui| {
            if ui.add_enabled(!running, egui::Button::new("Start")).clicked() {
                platform::spawn_background();
            }
            if ui.add_enabled(running, egui::Button::new("Stop")).clicked() {
                platform::notify_background_quit();
            }
        });
        ui.add_space(4.0);
        egui::ComboBox::from_label("Update interval")
            .selected_text(format!("{} minutes", app.cfg.interval_minutes))
            .show_ui(ui, |ui| {
                for i in INTERVALS {
                    ui.selectable_value(&mut app.cfg.interval_minutes, i, format!("{i} minutes"));
                }
            });
    });
    ui.add_space(8.0);
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        theme::section_title(ui, "Wallpaper behaviour", "");
        ui.checkbox(&mut app.cfg.rotate_daily, "Show a different wallpaper from my library each day");
        muted_wrap(ui, "Every wallpaper in the Wallpapers page takes its turn, one per day, each with its own day-to-night cycle.");
        ui.add_space(4.0);
        ui.checkbox(&mut app.cfg.pause_on_battery_saver, "Don't change the wallpaper while battery saver is on");
    });
    ui.add_space(8.0);
    updates_card(app, ui);
    ui.add_space(8.0);
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        theme::section_title(ui, "Storage", "Generated wallpapers are cached here and reused; nothing is re-rendered when the wallpaper changes.");
        ui.label(RichText::new(crate::paths::data_dir().display().to_string()).monospace());
        ui.horizontal(|ui| {
            if ui.button("Open data folder").clicked() {
                platform::open_folder(&crate::paths::data_dir());
            }
            if ui.button("Open log").clicked() {
                platform::open_folder(&crate::paths::log_file());
            }
        });
    });
    ui.add_space(8.0);
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        theme::section_title(ui, "About", "");
        ui.label(format!("LumaCycle {} - dynamic day-to-night wallpapers for Windows 10 and 11.", env!("CARGO_PKG_VERSION")));
        ui.label(RichText::new("Written in Rust. MIT licensed. AI upscaling by Real-ESRGAN (BSD-3-Clause).").color(MUTED));
    });
}

// ---------------------------------------------------------------------------
// Overlays: toasts and confirmation dialogs
// ---------------------------------------------------------------------------

pub fn overlays(app: &mut App, ctx: &egui::Context) {
    if let Some(id) = app.confirm_delete.clone() {
        let name = app.set_by_id(&id).map(|s| s.name.clone()).unwrap_or_default();
        let resp = egui::Modal::new(egui::Id::unique("confirm-delete")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.label(RichText::new(format!("Delete \"{name}\"?")).size(18.0).strong());
            ui.label(RichText::new("The imported original and all generated frames will be removed from LumaCycle's folder. Your source file is not touched.").color(MUTED));
            ui.add_space(8.0);
            let mut close = false;
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new("Delete").color(Color32::WHITE)).fill(theme::WARN)).clicked() {
                    match library::delete_set(&id) {
                        Ok(()) => {
                            if app.cfg.active_set.as_deref() == Some(id.as_str()) {
                                app.cfg.active_set = None;
                            }
                            app.cfg.monitor_sets.retain(|_, v| v != &id);
                            if app.library_selected.as_deref() == Some(id.as_str()) {
                                app.library_selected = None;
                            }
                            app.sets = library::list_sets();
                            if app.cfg.active_set.is_none() {
                                app.cfg.active_set = app.sets.first().map(|s| s.id.clone());
                            }
                            app.tex.clear();
                        }
                        Err(e) => app.notify(format!("Delete failed: {e}"), true),
                    }
                    close = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
            close
        });
        if resp.inner || resp.should_close() {
            app.confirm_delete = None;
        }
    }

    if let Some((msg, at, err)) = app.toast.clone() {
        if at.elapsed().as_secs_f32() > 6.0 {
            app.toast = None;
        } else {
            egui::Area::new(egui::Id::unique("toast"))
                .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-24.0, -24.0))
                .show(ctx, |ui| {
                    egui::Frame::NONE
                        .fill(theme::CARD_HI)
                        .stroke(Stroke::new(1.0, if err { theme::WARN } else { theme::OK }))
                        .corner_radius(12)
                        .inner_margin(egui::Margin::symmetric(16, 12))
                        .show(ui, |ui| {
                            ui.set_max_width(380.0);
                            ui.label(msg);
                        });
                });
        }
    }
    let _ = widgets::stage_chip;
}

/// A slider with its label on its own line, sized to the space available,
/// so neither the label nor the value is ever clipped in narrow columns.
fn labeled_slider(ui: &mut egui::Ui, label: &str, slider: egui::Slider<'_>) -> egui::Response {
    ui.label(RichText::new(label).size(13.0));
    let w = ui.available_width();
    ui.spacing_mut().slider_width = (w - 96.0).max(60.0);
    let r = ui.add(slider);
    ui.add_space(4.0);
    r
}

fn muted_wrap(ui: &mut egui::Ui, text: &str) {
    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.add(egui::Label::new(RichText::new(text).size(12.0).color(MUTED)).wrap());
    });
}

fn updates_card(app: &mut App, ui: &mut egui::Ui) {
    use crate::gui::UpdateState;
    let ctx = ui.ctx().clone();
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        theme::section_title(ui, "Updates", &format!("You have LumaCycle {}.", env!("CARGO_PKG_VERSION")));
        ui.checkbox(&mut app.cfg.check_updates, "Check for updates automatically (once a day)");
        ui.add_space(4.0);
        let mut install = None;
        match &app.update.state {
            UpdateState::Idle => {}
            UpdateState::Checking => {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new());
                    ui.label("Checking for updates...");
                });
            }
            UpdateState::UpToDate => {
                ui.colored_label(theme::OK, "You're up to date.");
            }
            UpdateState::Failed(e) => {
                ui.colored_label(theme::WARN, e);
            }
            UpdateState::Available(rel) => {
                ui.label(RichText::new(format!("LumaCycle {} is available.", rel.version)).strong());
                if !rel.notes.trim().is_empty() {
                    egui::ScrollArea::vertical().max_height(140.0).id_salt("notes").show(ui, |ui| {
                        muted_wrap(ui, rel.notes.trim());
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.add(theme::primary("Download and install")).clicked() {
                        install = Some(rel.clone());
                    }
                    if ui.button("Release page").clicked() {
                        platform::open_url(&rel.page);
                    }
                });
                muted_wrap(
                    ui,
                    if crate::updater::installed_copy() {
                        "The installer runs quietly and LumaCycle restarts by itself. Your wallpapers and settings are kept."
                    } else {
                        "This portable copy replaces its own program file and restarts. Your wallpapers and settings are kept."
                    },
                );
            }
            UpdateState::Installing(rel) => {
                let p = app.update.progress.load(std::sync::atomic::Ordering::Relaxed);
                ui.label(format!("Downloading LumaCycle {}...", rel.version));
                ui.add(egui::ProgressBar::new(p as f32 / 100.0).show_percentage().fill(ACCENT));
                if ui.button("Cancel").clicked() {
                    app.update.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
        }
        if let Some(rel) = install {
            app.install_update(&ctx, rel);
        }
        let busy = matches!(app.update.state, UpdateState::Checking | UpdateState::Installing(_));
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(!busy, egui::Button::new("Check now")).clicked() {
                app.check_for_updates(&ctx);
            }
            if ui.button("All releases").clicked() {
                platform::open_url(crate::updater::RELEASES_PAGE);
            }
        });
    });
}
