//! Visual identity: a calm dark UI with warm-to-cool accents.

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle};

pub const BG: Color32 = Color32::from_rgb(11, 13, 18);
pub const PANEL: Color32 = Color32::from_rgb(16, 19, 26);
pub const CARD: Color32 = Color32::from_rgb(22, 26, 35);
pub const CARD_HI: Color32 = Color32::from_rgb(30, 35, 47);
pub const BORDER: Color32 = Color32::from_rgb(38, 44, 58);
pub const TEXT: Color32 = Color32::from_rgb(230, 233, 240);
pub const MUTED: Color32 = Color32::from_rgb(140, 148, 165);
pub const ACCENT: Color32 = Color32::from_rgb(245, 166, 90);
pub const OK: Color32 = Color32::from_rgb(98, 204, 150);
pub const WARN: Color32 = Color32::from_rgb(240, 120, 110);

pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Heading, FontId::new(24.0, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(14.5, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(14.5, FontFamily::Proportional)),
            (TextStyle::Small, FontId::new(12.0, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(13.5, FontFamily::Monospace)),
        ]
        .into();
        style.spacing.item_spacing = egui::vec2(10.0, 10.0);
        style.spacing.button_padding = egui::vec2(14.0, 7.0);
        style.spacing.interact_size.y = 32.0;
        style.spacing.slider_width = 220.0;

        let v = &mut style.visuals;
        *v = egui::Visuals::dark();
        v.panel_fill = BG;
        v.window_fill = CARD;
        v.extreme_bg_color = Color32::from_rgb(9, 11, 15);
        v.faint_bg_color = CARD;
        v.override_text_color = Some(TEXT);
        v.hyperlink_color = ACCENT;
        v.selection.bg_fill = ACCENT.linear_multiply(0.55);
        v.selection.stroke = Stroke::new(1.0, ACCENT);
        v.window_corner_radius = CornerRadius::same(14);
        v.window_stroke = Stroke::new(1.0, BORDER);
        let r = CornerRadius::same(9);
        for w in [
            &mut v.widgets.noninteractive,
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.corner_radius = r;
        }
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, MUTED);
        v.widgets.inactive.bg_fill = CARD_HI;
        v.widgets.inactive.weak_bg_fill = CARD_HI;
        v.widgets.inactive.bg_stroke = Stroke::NONE;
        v.widgets.hovered.bg_fill = Color32::from_rgb(40, 46, 62);
        v.widgets.hovered.weak_bg_fill = Color32::from_rgb(40, 46, 62);
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(70, 78, 98));
        v.widgets.active.bg_fill = Color32::from_rgb(52, 58, 78);
        v.widgets.active.weak_bg_fill = Color32::from_rgb(52, 58, 78);
    });
}

pub fn card() -> egui::Frame {
    egui::Frame::NONE
        .fill(CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(18))
}

pub fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

/// A filled accent button.
pub fn primary(text: &str) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(text.to_string()).color(Color32::from_rgb(25, 18, 10)).strong())
        .fill(ACCENT)
}

pub fn section_title(ui: &mut egui::Ui, title: &str, subtitle: &str) {
    // Left-aligned even inside justified column layouts (which would
    // otherwise stretch the words of wrapped text apart).
    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.label(egui::RichText::new(title).size(17.0).strong());
        if !subtitle.is_empty() {
            ui.add(egui::Label::new(egui::RichText::new(subtitle).color(MUTED).size(13.0)).wrap());
        }
    });
    ui.add_space(4.0);
}

pub fn page_header(ui: &mut egui::Ui, title: &str, subtitle: &str) {
    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.label(egui::RichText::new(title).size(26.0).strong());
        ui.add(egui::Label::new(egui::RichText::new(subtitle).color(MUTED)).wrap());
    });
    ui.add_space(10.0);
}

/// Draws the LumaCycle logo (split day / night disc) at `rect`.
pub fn logo(painter: &egui::Painter, center: egui::Pos2, r: f32) {
    use egui::epaint::{Mesh, Vertex, WHITE_UV};
    let n = 48;
    for (half, top, bottom) in [
        (0, Color32::from_rgb(255, 206, 120), Color32::from_rgb(239, 96, 110)),
        (1, Color32::from_rgb(70, 72, 170), Color32::from_rgb(18, 22, 64)),
    ] {
        let mut mesh = Mesh::default();
        mesh.vertices.push(Vertex { pos: center, uv: WHITE_UV, color: lerp_color(top, bottom, 0.5) });
        for i in 0..=n {
            let a = std::f32::consts::PI * (0.5 + half as f32 + i as f32 / n as f32);
            let p = center + egui::vec2(a.cos(), -a.sin()) * r;
            let t = ((p.y - (center.y - r)) / (2.0 * r)).clamp(0.0, 1.0);
            mesh.vertices.push(Vertex { pos: p, uv: WHITE_UV, color: lerp_color(top, bottom, t) });
        }
        for i in 1..=n as u32 {
            mesh.add_triangle(0, i, i + 1);
        }
        painter.add(mesh);
    }
    painter.circle_stroke(center, r, Stroke::new(1.0, Color32::from_white_alpha(50)));
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// Small rounded label, e.g. "ACTIVE".
pub fn badge(ui: &mut egui::Ui, text: &str, color: Color32) {
    egui::Frame::NONE
        .fill(color.gamma_multiply(0.18))
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).size(10.5).strong().color(color));
        });
}
