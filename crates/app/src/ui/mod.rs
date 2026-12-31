pub mod batch;
pub mod clips;
pub mod detail;
pub mod preview_modal;
pub mod table;
pub mod topbar;
pub mod waveform_sync;

use eframe::egui::{self, Color32, Response, RichText, Ui};
use muxdesk_core::{CompatStatus, DirectPlayReport};
use muxdesk_core::{tr, ts};
use tokito_ui::icons::ph;
use tokito_ui::{Tokens, components as c, theme};

pub const TABLE_RECT_KEY: &str = "muxdesk_table_rect";
pub const TABLE_CONTROL_FOCUS_KEY: &str = "muxdesk_table_control_focus";

fn key(name: &str) -> egui::Id {
    egui::Id::unique(name)
}

/// Window background, behind the panels. The greys are the neutral mid greys of
/// an editing room: calm for long sessions and with no tint next to a frame.
pub const ROOM: Color32 = Color32::from_rgb(0x26, 0x28, 0x2d);
/// Raised panels: file list, details, subtitle sync.
pub const SURFACE: Color32 = Color32::from_rgb(0x32, 0x35, 0x3b);
/// Sunken areas inside a panel: track lists, planned changes, the waveform.
pub const WELL: Color32 = Color32::from_rgb(0x29, 0x2b, 0x30);

/// The kit's dark theme on mid greys with the muxdesk accent.
pub fn app_tokens() -> Tokens {
    let mut t = Tokens::dark().with_quiet_surfaces();
    let c = &mut t.colors;
    c.background = SURFACE;
    c.card = Color32::from_rgb(0x3c, 0x40, 0x47);
    c.card_hover = Color32::from_rgb(0x47, 0x4b, 0x53);
    c.popover = Color32::from_rgb(0x39, 0x3c, 0x43);
    c.muted = Color32::from_rgb(0x43, 0x47, 0x4f);
    c.foreground = Color32::from_rgb(0xf1, 0xf0, 0xee);
    c.subtle_foreground = Color32::from_rgb(0xd1, 0xd2, 0xd5);
    c.muted_foreground = Color32::from_rgb(0xb0, 0xb3, 0xba);
    c.disabled_foreground = Color32::from_rgb(0x74, 0x78, 0x80);
    c.border = Color32::from_rgb(0x64, 0x69, 0x73);
    c.border_strong = Color32::from_rgb(0x8b, 0x90, 0x9a);
    if let Some(edges) = &mut c.surface_edges {
        edges.normal = Color32::from_rgb(0x43, 0x46, 0x4d);
        edges.raised = Color32::from_rgb(0x56, 0x5a, 0x63);
    }
    // Accent. White text on it is above 4.5:1.
    c.primary = Color32::from_rgb(0x7f, 0x56, 0xe0);
    c.primary_hover = Color32::from_rgb(0x72, 0x49, 0xd1);
    c.primary_foreground = Color32::WHITE;
    c.ring = Color32::from_rgb(0xb9, 0x9c, 0xff);
    c.violet = Color32::from_rgb(0xb9, 0x9c, 0xff);
    c.violet_soft = Color32::from_rgba_unmultiplied(0x7f, 0x56, 0xe0, 0x33);
    c.primary_soft = Color32::from_rgba_unmultiplied(0x7f, 0x56, 0xe0, 0x3a);
    c.row_selected = Color32::from_rgba_unmultiplied(0x7f, 0x56, 0xe0, 0x3a);
    c.slider_fill = c.primary;
    c.slider_track = c.border;
    // Verdicts, softened to sit on grey.
    c.success = Color32::from_rgb(0x6f, 0xcf, 0x97);
    c.warning = Color32::from_rgb(0xec, 0xb8, 0x5a);
    c.destructive = Color32::from_rgb(0xff, 0x8f, 0x86);
    c.info = Color32::from_rgb(0xa6, 0xa9, 0xb0);
    t.opacity.selection = 1.0;
    t.sizes.table_header_height = 36.0;
    t
}

/// Colour of a verdict, the same in the bar, the list and the details.
pub fn verdict_color(t: &Tokens, status: CompatStatus) -> Color32 {
    match status {
        CompatStatus::DirectPlay => t.colors.success,
        CompatStatus::DirectStream => t.colors.warning,
        CompatStatus::Transcode => t.colors.destructive,
        CompatStatus::Unknown => t.colors.info,
    }
}

/// A raised panel floating on the window background.
pub fn panel_frame(outer: egui::Margin) -> egui::Frame {
    egui::Frame::new()
        .fill(SURFACE)
        .corner_radius(10)
        .inner_margin(egui::Margin::symmetric(14, 12))
        .outer_margin(outer)
}

/// A sunken area inside a panel.
pub fn well_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(WELL)
        .corner_radius(7)
        .inner_margin(egui::Margin::symmetric(12, 10))
}

pub struct Chip {
    pub text: String,
    /// Filled brighter: the track that plays by default.
    pub strong: bool,
    /// Only outlined: a subtitle in its own file next to the video.
    pub outside: bool,
}

/// Language chips on one line. Those that do not fit become "+N".
pub fn chips(ui: &mut Ui, t: &Tokens, chips: &[Chip]) -> Response {
    const H: f32 = 20.0;
    const PAD: f32 = 6.0;
    const GAP: f32 = 4.0;
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), H), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let font = egui::FontId::proportional(t.typography.caption);
    if chips.is_empty() {
        painter.text(
            rect.left_center(),
            egui::Align2::LEFT_CENTER,
            ts!("Ninguno", "None"),
            egui::FontId::proportional(t.typography.small),
            t.colors.muted_foreground,
        );
        return response;
    }
    let widths: Vec<f32> = chips
        .iter()
        .map(|c| text_width(ui, &c.text, font.size) + 2.0 * PAD)
        .collect();
    let more_w = text_width(ui, "+99", font.size) + GAP;
    let mut x = rect.left();
    for (i, (chip, w)) in chips.iter().zip(&widths).enumerate() {
        let is_last = i + 1 == chips.len();
        if x + w + if is_last { 0.0 } else { more_w } > rect.right() + 0.5 {
            painter.text(
                egui::pos2(x + 1.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                format!("+{}", chips.len() - i),
                font,
                t.colors.muted_foreground,
            );
            break;
        }
        let r = egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(*w, H));
        if chip.outside {
            painter.rect_stroke(
                r,
                5.0,
                egui::Stroke::new(1.0, t.colors.border),
                egui::StrokeKind::Inside,
            );
        } else {
            let fill = if chip.strong {
                Color32::from_white_alpha(52)
            } else {
                Color32::from_white_alpha(20)
            };
            painter.rect_filled(r, 5.0, fill);
        }
        painter.text(
            r.center(),
            egui::Align2::CENTER_CENTER,
            &chip.text,
            font.clone(),
            if chip.strong {
                t.colors.foreground
            } else {
                t.colors.subtle_foreground
            },
        );
        x += w + GAP;
    }
    response
}

/// Short chip text for a language: its code, or "?" when the file has none.
pub fn chip_code(language: &str) -> String {
    match muxdesk_core::normalize_language(language).as_str() {
        "und" => "?".to_string(),
        code => code.to_ascii_uppercase(),
    }
}

/// "1080p HEVC 10 bits HDR" instead of raw pixels and codec tags.
pub fn video_summary(v: &muxdesk_core::VideoTrack) -> String {
    let mut parts = Vec::new();
    if let (Some(w), Some(h)) = (v.width, v.height) {
        // Films are cropped, so the width says more than the height.
        let class = match (w, h) {
            (w, h) if w >= 3200 || h >= 1800 => "4K".to_string(),
            (w, h) if w >= 2300 || h >= 1300 => "1440p".to_string(),
            (w, h) if w >= 1700 || h >= 900 => "1080p".to_string(),
            (w, h) if w >= 1100 || h >= 650 => "720p".to_string(),
            (_, h) => format!("{h}p"),
        };
        parts.push(class);
    }
    parts.push(match v.codec.as_str() {
        "h264" => "H.264".to_string(),
        "mpeg4" => "MPEG-4".to_string(),
        other => other.to_ascii_uppercase(),
    });
    if let Some(bits) = v.bit_depth.filter(|b| *b > 8) {
        parts.push(tr!("{bits} bits", "{bits}-bit"));
    }
    if v.hdr {
        parts.push("HDR".to_string());
    }
    parts.join(" ")
}

/// Fonts, icons and palette shared by the real window and the headless harness.
pub fn apply_studio_theme(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "Inter".into(),
        egui::FontData::from_static(include_bytes!("../assets/InterVar.ttf")).into(),
    );
    fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .insert(0, "Inter".into());
    theme::add_phosphor(&mut fonts);
    ctx.set_fonts(fonts);
    theme::apply(ctx, &app_tokens());
}

pub fn status_kind(status: CompatStatus) -> c::BannerKind {
    match status {
        CompatStatus::DirectPlay => c::BannerKind::Success,
        CompatStatus::DirectStream => c::BannerKind::Warning,
        CompatStatus::Transcode => c::BannerKind::Danger,
        CompatStatus::Unknown => c::BannerKind::Info,
    }
}

/// Spanish verdict label used in the table, tabs and details panel.
pub fn verdict_label(status: CompatStatus) -> &'static str {
    match status {
        CompatStatus::DirectPlay => ts!("Directo", "Direct"),
        CompatStatus::DirectStream => ts!("Conversión ligera", "Light conversion"),
        CompatStatus::Transcode => ts!("Transcodifica", "Transcode"),
        CompatStatus::Unknown => ts!("Sin verificar", "Unverified"),
    }
}

/// A verdict dot followed by its word, never truncated.
pub fn verdict_cell(ui: &mut Ui, t: &Tokens, status: CompatStatus) -> Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let dot = c::status_dot(ui, t, status_kind(status), 8.0);
        let _ = dot;
        ui.add(
            egui::Label::new(
                RichText::new(verdict_label(status))
                    .size(t.typography.small)
                    .color(t.colors.foreground),
            )
            .extend(),
        );
    })
    .response
}

pub fn report_tooltip(report: &DirectPlayReport) -> String {
    if report.reasons.is_empty() {
        match report.status {
            CompatStatus::DirectPlay => ts!(
                "Se reproduce directamente sin recodificar.",
                "Plays directly, no re-encoding."
            )
            .to_string(),
            _ => verdict_label(report.status).to_string(),
        }
    } else {
        report
            .reasons
            .iter()
            .map(|r| r.message.clone())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn text_width(ui: &Ui, text: &str, size: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(
            text.to_owned(),
            egui::FontId::proportional(size),
            Color32::PLACEHOLDER,
        )
        .size()
        .x
}

fn episode_marker_byte(lower: &str) -> Option<usize> {
    let bytes = lower.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b's'
            && i + 5 < bytes.len()
            && bytes[i + 1].is_ascii_digit()
            && bytes[i + 2].is_ascii_digit()
            && bytes[i + 3] == b'e'
            && bytes[i + 4].is_ascii_digit()
            && bytes[i + 5].is_ascii_digit()
        {
            return Some(i);
        }
        if bytes[i].is_ascii_digit()
            && i + 2 < bytes.len()
            && bytes[i + 1] == b'x'
            && bytes[i + 2].is_ascii_digit()
            && (i == 0 || !bytes[i - 1].is_ascii_digit())
        {
            return Some(i);
        }
    }
    None
}

/// Shorten text in the middle with an ellipsis, keeping an episode marker
/// (`S01E01`, `1x02`) and the extension when one is present.
pub fn elide_middle(ui: &Ui, text: &str, max_width: f32, size: f32) -> String {
    if text.is_empty() || max_width <= 0.0 {
        return String::new();
    }
    if text_width(ui, text, size) <= max_width {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    if n <= 1 {
        return "…".to_string();
    }
    let lower = text.to_ascii_lowercase();
    if let Some(bidx) = episode_marker_byte(&lower) {
        let marker_char = lower[..bidx].chars().count();
        if marker_char > 0 && marker_char < n {
            let tail: String = chars[marker_char..].iter().collect();
            let full_tail = format!("…{tail}");
            if text_width(ui, &full_tail, size) <= max_width {
                let mut head = String::new();
                for c in chars.iter().take(marker_char) {
                    let candidate = format!("{head}{c}{full_tail}");
                    if text_width(ui, &candidate, size) > max_width {
                        break;
                    }
                    head.push(*c);
                }
                return format!("{head}{full_tail}");
            }
            // Keep the episode marker (and extension) when the rest of the tail is too wide.
            let marker_tail: String = chars[marker_char..]
                .iter()
                .take_while(|c| **c != ' ' && **c != '[')
                .collect();
            let ext: String = text
                .rfind('.')
                .map(|dot| text[dot..].to_string())
                .unwrap_or_default();
            for compact_tail in [format!("{marker_tail}{ext}"), marker_tail.clone()] {
                if compact_tail.is_empty() || compact_tail == tail {
                    continue;
                }
                let suffix = format!("…{compact_tail}");
                if text_width(ui, &suffix, size) > max_width {
                    continue;
                }
                let mut head = String::new();
                for c in chars.iter().take(marker_char) {
                    let candidate = format!("{head}{c}{suffix}");
                    if text_width(ui, &candidate, size) > max_width {
                        break;
                    }
                    head.push(*c);
                }
                return format!("{head}{suffix}");
            }
        }
    }
    // Generic middle elision: binary search how many characters fit.
    let mut best = "…".to_string();
    let mut lo = 1usize;
    let mut hi = n.saturating_sub(1);
    while lo <= hi {
        let mid = (lo + hi) / 2;
        let head_len = (mid / 2).max(1).min(n.saturating_sub(1));
        let tail_len = mid.saturating_sub(head_len).min(n.saturating_sub(head_len));
        let head: String = chars[..head_len].iter().collect();
        let tail: String = chars[n - tail_len..].iter().collect();
        let candidate = format!("{head}…{tail}");
        if text_width(ui, &candidate, size) <= max_width {
            best = candidate;
            lo = mid + 1;
        } else if mid == 0 {
            break;
        } else {
            hi = mid - 1;
        }
    }
    best
}

/// Track whether a checkbox/control inside the table currently owns focus, so
/// the Space preview shortcut stays out of its way.
pub fn note_table_control_focus(ui: &Ui, response: &Response) {
    if response.has_focus() {
        ui.ctx()
            .data_mut(|d| d.insert_temp(key(TABLE_CONTROL_FOCUS_KEY), true));
    }
}

/// Space must not preview while a button, checkbox, select, tab or text field
/// has focus. A table row focus without a control inside the table is allowed.
pub fn shortcut_blocks_preview(ctx: &egui::Context) -> bool {
    if ctx.text_edit_focused() {
        return true;
    }
    let Some(focused) = ctx.memory(|m| m.focused()) else {
        return false;
    };
    let Some(resp) = ctx.read_response(focused) else {
        return true;
    };
    let table_rect = ctx.data(|d| d.get_temp::<egui::Rect>(key(TABLE_RECT_KEY)));
    if let Some(rect) = table_rect
        && rect.contains_rect(resp.rect)
    {
        return ctx
            .data(|d| d.get_temp::<bool>(key(TABLE_CONTROL_FOCUS_KEY)))
            .unwrap_or(false);
    }
    true
}

pub fn begin_frame_data(ctx: &egui::Context) {
    ctx.data_mut(|d| {
        d.insert_temp(key(TABLE_CONTROL_FOCUS_KEY), false);
    });
}

pub fn dialog_labels() -> c::overlays::DialogLabels {
    let mut labels = c::overlays::DialogLabels::default();
    labels.close = ts!("Cerrar", "Close").to_string();
    labels.sheet = ts!("Hoja", "Sheet").to_string();
    labels.drawer = ts!("Panel", "Panel").to_string();
    labels.resize_drawer = ts!("Cambiar tamaño del panel", "Resize panel").to_string();
    labels
}

/// A compact labelled text input with the kit's field chrome.
pub fn labeled_input(
    ui: &mut Ui,
    t: &Tokens,
    id: &str,
    label: &str,
    value: &mut String,
    hint: &str,
    width: f32,
) -> Response {
    let control = c::Control::new(egui::Id::unique(id), label).width(width);
    c::field(ui, t, c::FieldOptions::new(control), |ui, control| {
        c::input(ui, t, c::InputOptions::new(control).hint(hint), value)
    })
    .inner
}

/// A row of controls and labels centred on one line. egui centres on the row's
/// starting height, so it has to be the controls' height from the start.
pub fn control_row<R>(ui: &mut Ui, height: f32, wrap: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    let previous = ui.spacing().interact_size.y;
    ui.spacing_mut().interact_size.y = height;
    let out = if wrap {
        ui.horizontal_wrapped(add).inner
    } else {
        ui.horizontal(add).inner
    };
    ui.spacing_mut().interact_size.y = previous;
    out
}

/// "1 correcto", "3 correctos".
pub fn count_of(n: usize, singular: &str, plural: &str) -> String {
    format!("{n} {}", if n == 1 { singular } else { plural })
}

/// Small muted note used for optional tool dependencies and constraints.
pub fn muted_note(ui: &mut Ui, t: &Tokens, text: &str) {
    ui.add(
        egui::Label::new(
            RichText::new(text)
                .size(t.typography.small)
                .color(t.colors.muted_foreground),
        )
        .wrap(),
    );
}

pub fn track_icon(kind: TrackIcon) -> &'static str {
    match kind {
        TrackIcon::Video => ph::FILM_STRIP,
        TrackIcon::Audio => ph::SPEAKER_HIGH,
        TrackIcon::Subtitle => ph::CLOSED_CAPTIONING,
        TrackIcon::Attachment => ph::PAPERCLIP,
    }
}

#[derive(Clone, Copy)]
pub enum TrackIcon {
    Video,
    Audio,
    Subtitle,
    Attachment,
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{CentralPanel, RawInput, Sense, vec2};

    fn frame(ctx: &egui::Context, mut add: impl FnMut(&mut Ui)) {
        let input = RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(920.0, 560.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            CentralPanel::default().show(ui, |ui| add(ui));
        });
        output.textures_delta.clear();
    }

    #[test]
    fn shortcut_guard_blocks_preview_for_focused_controls() {
        let ctx = egui::Context::default();
        apply_studio_theme(&ctx);
        let t = theme::tokens(&ctx);

        // Nothing focused: Space may toggle the preview.
        frame(&ctx, |ui| {
            ui.label("sin foco");
        });
        assert!(!shortcut_blocks_preview(&ctx));

        // Focused kit Button.
        frame(&ctx, |ui| {
            let resp = c::Button::new("Abrir carpeta").show(ui, &t);
            ui.memory_mut(|m| m.request_focus(resp.id));
        });
        assert!(shortcut_blocks_preview(&ctx));

        // Focused kit checkbox.
        frame(&ctx, |ui| {
            let mut checked = false;
            let resp = c::checkbox(ui, &t, &mut checked, "Ruso, en 24 archivos", None);
            ui.memory_mut(|m| m.request_focus(resp.id));
        });
        assert!(shortcut_blocks_preview(&ctx));

        // Focused text field.
        frame(&ctx, |ui| {
            let mut query = String::new();
            let resp = c::text_input(ui, &t, "guard_text", &mut query, "Buscar", 160.0);
            ui.memory_mut(|m| m.request_focus(resp.id));
        });
        assert!(shortcut_blocks_preview(&ctx));

        // A focused table row without a control inside the table stays allowed.
        let ctx = egui::Context::default();
        apply_studio_theme(&ctx);
        let mut row_rect = egui::Rect::NOTHING;
        frame(&ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(vec2(240.0, 32.0), Sense::click());
            row_rect = rect;
            ui.memory_mut(|m| m.request_focus(resp.id));
        });
        ctx.data_mut(|d| {
            d.insert_temp(egui::Id::unique(TABLE_RECT_KEY), row_rect);
            d.insert_temp(egui::Id::unique(TABLE_CONTROL_FOCUS_KEY), false);
        });
        assert!(!shortcut_blocks_preview(&ctx));
        ctx.data_mut(|d| {
            d.insert_temp(egui::Id::unique(TABLE_CONTROL_FOCUS_KEY), true);
        });
        assert!(shortcut_blocks_preview(&ctx));
    }
}
