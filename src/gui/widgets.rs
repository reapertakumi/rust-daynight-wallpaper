//! Reusable widgets: texture cache with a background decoder, the 24-hour
//! timeline, and image drawing helpers.

use super::theme;
use crate::engine;
use crate::schedule::{self, DayTimes};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, TextureHandle, Vec2};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

// ---------------------------------------------------------------------------
// Textures
// ---------------------------------------------------------------------------

type Key = (PathBuf, u32);

struct Loaded {
    key: Key,
    image: Option<egui::ColorImage>,
}

/// Loads images off the UI thread and keeps a bounded number of large
/// textures in memory (small thumbnails are cheap and kept).
pub struct Textures {
    ready: HashMap<Key, TextureHandle>,
    pending: HashSet<Key>,
    failed: HashSet<Key>,
    large_order: VecDeque<Key>,
    tx: Sender<Key>,
    rx: Receiver<Loaded>,
}

const MAX_LARGE: usize = 6;

impl Textures {
    pub fn new(ctx: &egui::Context) -> Textures {
        let (req_tx, req_rx) = channel::<Key>();
        let (res_tx, res_rx) = channel::<Loaded>();
        // A few decoder threads so scrolling a library of thumbnails never
        // queues behind one slow decode.
        let req_rx = std::sync::Arc::new(std::sync::Mutex::new(req_rx));
        let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(2, 4);
        for i in 0..workers {
            let (rx, tx, ctx) = (req_rx.clone(), res_tx.clone(), ctx.clone());
            std::thread::Builder::new()
                .name(format!("texture-loader-{i}"))
                .spawn(move || loop {
                    let key = match rx.lock() {
                        Ok(r) => match r.recv() {
                            Ok(k) => k,
                            Err(_) => break,
                        },
                        Err(_) => break,
                    };
                    let image = decode(&key.0, key.1);
                    if tx.send(Loaded { key, image }).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                })
                .ok();
        }
        Textures {
            ready: HashMap::new(),
            pending: HashSet::new(),
            failed: HashSet::new(),
            large_order: VecDeque::new(),
            tx: req_tx,
            rx: res_rx,
        }
    }

    /// Upload finished decodes. Call once per frame.
    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(l) = self.rx.try_recv() {
            self.pending.remove(&l.key);
            match l.image {
                Some(img) => {
                    let name = l.key.0.to_string_lossy().to_string();
                    let tex = ctx.load_texture(name, img, egui::TextureOptions::LINEAR);
                    if l.key.1 > 700 {
                        self.large_order.push_back(l.key.clone());
                        while self.large_order.len() > MAX_LARGE {
                            if let Some(old) = self.large_order.pop_front() {
                                self.ready.remove(&old);
                            }
                        }
                    }
                    self.ready.insert(l.key, tex);
                }
                None => {
                    self.failed.insert(l.key);
                }
            }
        }
    }

    /// Texture for `path` downscaled to at most `max_w` pixels wide.
    /// Returns None while it is loading.
    pub fn get(&mut self, path: &Path, max_w: u32) -> Option<TextureHandle> {
        let key = (path.to_path_buf(), max_w);
        if let Some(t) = self.ready.get(&key) {
            return Some(t.clone());
        }
        if !self.pending.contains(&key) && !self.failed.contains(&key) {
            self.pending.insert(key.clone());
            let _ = self.tx.send(key);
        }
        None
    }

    /// Forget everything (after frames were regenerated).
    pub fn clear(&mut self) {
        self.ready.clear();
        self.failed.clear();
        self.large_order.clear();
    }
}

fn decode(path: &Path, max_w: u32) -> Option<egui::ColorImage> {
    let img = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()?;
    let img = if img.width() > max_w {
        img.thumbnail(max_w, u32::MAX)
    } else {
        img
    };
    let rgb = img.to_rgb8();
    Some(egui::ColorImage::from_rgb([rgb.width() as usize, rgb.height() as usize], rgb.as_raw()))
}

/// Paint `tex` to cover `rect` (cropping to keep aspect ratio).
pub fn paint_cover(ui: &egui::Ui, rect: Rect, tex: &TextureHandle, radius: u8) {
    let ts = tex.size_vec2();
    let (ra, ta) = (rect.width() / rect.height(), ts.x / ts.y.max(1.0));
    let uv = if ta > ra {
        let w = ra / ta;
        Rect::from_min_max(egui::pos2((1.0 - w) / 2.0, 0.0), egui::pos2((1.0 + w) / 2.0, 1.0))
    } else {
        let h = ta / ra;
        Rect::from_min_max(egui::pos2(0.0, (1.0 - h) / 2.0), egui::pos2(1.0, (1.0 + h) / 2.0))
    };
    egui::Image::from_texture(tex)
        .uv(uv)
        .corner_radius(egui::CornerRadius::same(radius))
        .paint_at(ui, rect);
}

/// Placeholder while an image loads.
pub fn paint_placeholder(ui: &egui::Ui, rect: Rect, radius: u8, text: &str) {
    ui.painter().rect_filled(rect, radius, theme::CARD_HI);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::proportional(13.0),
        theme::MUTED,
    );
}

// ---------------------------------------------------------------------------
// Timeline
// ---------------------------------------------------------------------------

/// A 24-hour bar coloured by lighting stage. Click or drag to scrub the
/// preview time; double-click to return to "now".
pub fn timeline(ui: &mut egui::Ui, times: &DayTimes, now: f32, preview: &mut Option<f32>, height: f32) -> egui::Response {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height + 62.0), Sense::click_and_drag());
    let bar = Rect::from_min_size(rect.min + egui::vec2(0.0, 18.0), Vec2::new(width, height));
    let painter = ui.painter_at(rect.expand(2.0));
    let x_of = |m: f32| bar.left() + bar.width() * (m / 1440.0);

    // Gradient bar (vertex-coloured mesh, 5-minute resolution).
    use egui::epaint::{Mesh, Vertex, WHITE_UV};
    let mut mesh = Mesh::default();
    let steps = 288;
    for i in 0..=steps {
        let m = i as f32 * 1440.0 / steps as f32;
        let c = theme::rgb(engine::ui_color_at(times.position_at(m)));
        let x = x_of(m);
        mesh.vertices.push(Vertex { pos: egui::pos2(x, bar.top()), uv: WHITE_UV, color: c });
        mesh.vertices.push(Vertex { pos: egui::pos2(x, bar.bottom()), uv: WHITE_UV, color: c.linear_multiply(0.8) });
        if i > 0 {
            let b = (i as u32) * 2;
            mesh.add_triangle(b - 2, b - 1, b);
            mesh.add_triangle(b - 1, b, b + 1);
        }
    }
    painter.add(mesh);
    painter.rect_stroke(bar, 6, Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Outside);

    // Hour ticks.
    for h in (0..=24).step_by(3) {
        let x = x_of(h as f32 * 60.0);
        painter.line_segment([egui::pos2(x, bar.bottom()), egui::pos2(x, bar.bottom() + 5.0)], Stroke::new(1.0, theme::MUTED));
        painter.text(
            egui::pos2(x, bar.bottom() + 8.0),
            if h == 0 { egui::Align2::LEFT_TOP } else if h == 24 { egui::Align2::RIGHT_TOP } else { egui::Align2::CENTER_TOP },
            format!("{h:02}:00"),
            egui::FontId::proportional(11.0),
            theme::MUTED,
        );
    }

    // Sunrise / sunset markers above the bar.
    for (m, label, col) in [
        (times.sunrise, "Sunrise", Color32::from_rgb(255, 200, 110)),
        (times.sunset, "Sunset", Color32::from_rgb(255, 130, 100)),
    ] {
        let x = x_of(m as f32);
        painter.circle_filled(egui::pos2(x, bar.top() - 9.0), 4.0, col);
        // Flip the label to the left of the dot near the right edge.
        let flip = x > bar.right() - 90.0;
        painter.text(
            egui::pos2(if flip { x - 8.0 } else { x + 8.0 }, bar.top() - 9.0),
            if flip { egui::Align2::RIGHT_CENTER } else { egui::Align2::LEFT_CENTER },
            format!("{label} {}", schedule::fmt_minutes(m)),
            egui::FontId::proportional(11.0),
            theme::MUTED,
        );
    }

    // Now marker.
    let xn = x_of(now);
    painter.line_segment([egui::pos2(xn, bar.top() - 2.0), egui::pos2(xn, bar.bottom() + 2.0)], Stroke::new(2.5, Color32::WHITE));
    // "Now" pill below the hour labels (hidden while the preview knob is
    // right next to it, whose own time pill takes the spot).
    let near_preview = preview.map(|p| (x_of(p) - xn).abs() < 48.0).unwrap_or(false);
    if !near_preview {
        pill(&painter, egui::pos2(xn.clamp(rect.left() + 20.0, rect.right() - 20.0), bar.bottom() + 27.0), "Now", Color32::WHITE, Color32::from_rgb(44, 47, 58));
    }

    // Preview marker.
    if let Some(p) = *preview {
        let xp = x_of(p);
        painter.line_segment([egui::pos2(xp, bar.top() - 4.0), egui::pos2(xp, bar.bottom() + 4.0)], Stroke::new(2.0, theme::ACCENT));
        let knob = Pos2::new(xp, bar.center().y);
        painter.circle_filled(knob, 7.0, theme::ACCENT);
        painter.circle_stroke(knob, 7.0, Stroke::new(2.0, Color32::from_rgb(30, 20, 10)));
        pill(
            &painter,
            egui::pos2(xp.clamp(rect.left() + 24.0, rect.right() - 24.0), bar.bottom() + 27.0),
            &schedule::fmt_minutes(p as u32),
            Color32::from_rgb(30, 20, 10),
            theme::ACCENT,
        );
    }

    if resp.double_clicked() {
        *preview = None;
    } else if resp.dragged() || resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let m = ((pos.x - bar.left()) / bar.width()).clamp(0.0, 0.9999) * 1440.0;
            *preview = Some(m);
        }
    }
    resp.on_hover_text("Click or drag to preview any time of day. Double-click to return to now.")
}

/// Small coloured chip used for stage selection.
pub fn stage_chip(ui: &mut egui::Ui, stage: engine::Stage, selected: bool) -> egui::Response {
    let text = egui::RichText::new(stage.name()).size(13.0);
    let col = theme::rgb(stage.ui_color());
    let btn = egui::Button::new(text)
        .fill(if selected { col.linear_multiply(0.45) } else { theme::CARD_HI })
        .stroke(Stroke::new(if selected { 1.5 } else { 1.0 }, if selected { col } else { theme::BORDER }));
    let r = ui.add(btn);
    let dot = Pos2::new(r.rect.left() + 8.0, r.rect.center().y);
    ui.painter().circle_filled(dot, 3.0, col);
    r
}

/// Hours:minutes editor. Returns true if changed.
pub fn time_edit(ui: &mut egui::Ui, minutes: &mut u32, enabled: bool) -> bool {
    let mut h = (*minutes / 60) % 24;
    let mut m = *minutes % 60;
    let mut changed = false;
    ui.add_enabled_ui(enabled, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            changed |= ui
                .add(egui::DragValue::new(&mut h).range(0..=23).custom_formatter(|v, _| format!("{:02}", v as u32)))
                .changed();
            ui.label(":");
            changed |= ui
                .add(
                    egui::DragValue::new(&mut m)
                        .range(0..=59)
                        .speed(0.5)
                        .custom_formatter(|v, _| format!("{:02}", v as u32)),
                )
                .changed();
        });
    });
    if changed {
        *minutes = h * 60 + m;
    }
    changed
}

/// Small rounded label centred horizontally at `top_center`.
fn pill(painter: &egui::Painter, top_center: Pos2, text: &str, fg: Color32, bg: Color32) {
    let galley = painter.layout_no_wrap(text.to_owned(), egui::FontId::proportional(11.0), fg);
    let size = galley.size() + Vec2::new(12.0, 4.0);
    let r = Rect::from_min_size(Pos2::new(top_center.x - size.x / 2.0, top_center.y), size);
    painter.rect_filled(r, 7.0, bg);
    painter.galley(r.min + Vec2::new(6.0, 2.0), galley, fg);
}
