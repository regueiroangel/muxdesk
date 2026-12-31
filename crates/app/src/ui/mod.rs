pub mod batch;
pub mod clips;
pub mod detail;
pub mod preview_modal;
pub mod table;
pub mod topbar;
pub mod waveform_sync;

use eframe::egui::{self, Color32, Stroke, Visuals};
use muxdesk_core::CompatStatus;

pub const BG_CANVAS: Color32 = Color32::from_rgb(16, 18, 24);
pub const BG_PANEL: Color32 = Color32::from_rgb(22, 25, 34);
pub const BG_CARD: Color32 = Color32::from_rgb(30, 34, 46);
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(48, 54, 72);
pub const ACCENT_VIOLET: Color32 = Color32::from_rgb(147, 51, 234);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(154, 163, 184);

pub const COLOR_OK: Color32 = Color32::from_rgb(34, 197, 94);
pub const COLOR_WARN: Color32 = Color32::from_rgb(245, 158, 11);
pub const COLOR_ERR: Color32 = Color32::from_rgb(239, 68, 68);
pub const COLOR_INFO: Color32 = Color32::from_rgb(56, 189, 248);

pub fn apply_studio_theme(ctx: &egui::Context) {
    let mut visuals = Visuals::dark();
    visuals.panel_fill = BG_PANEL;
    visuals.window_fill = BG_CANVAS;
    visuals.extreme_bg_color = BG_CANVAS;
    visuals.faint_bg_color = Color32::from_rgb(26, 30, 41);
    visuals.widgets.noninteractive.bg_fill = BG_PANEL;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER_SUBTLE);
    visuals.widgets.inactive.bg_fill = BG_CARD;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER_SUBTLE);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(42, 48, 66);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_VIOLET);
    visuals.widgets.active.bg_fill = Color32::from_rgb(65, 36, 108);
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(147, 51, 234, 90);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT_VIOLET);
    ctx.set_visuals_of(egui::Theme::Dark, visuals);
    ctx.set_theme(egui::Theme::Dark);

    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
    });
}

pub fn status_color(status: CompatStatus) -> Color32 {
    match status {
        CompatStatus::DirectPlay => COLOR_OK,
        CompatStatus::DirectStream => COLOR_WARN,
        CompatStatus::Transcode => COLOR_ERR,
    }
}

pub fn status_pill(ui: &mut egui::Ui, status: CompatStatus) {
    let color = status_color(status);
    let bg = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 36);
    egui::Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0, color))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let (dot_rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 4.0, color);
                ui.label(
                    egui::RichText::new(status.label())
                        .size(11.5)
                        .strong()
                        .color(color),
                );
            });
        });
}
