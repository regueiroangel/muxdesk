use crate::state::AppState;
use crate::ui::muted_note;
use crate::ui::waveform_sync::{draw_audio_selector, draw_subtitle_selector};
use eframe::egui::{self, Align, Color32, ColorImage, Layout, RichText, Stroke};
use muxdesk_core::format_timecode;
use muxdesk_core::{tr, ts};
use tokito_ui::Tokens;
use tokito_ui::components::{
    ActionSize, ActionVariant, Button, Control, Dialog, DialogSize, FieldSize, SliderOptions,
    TooltipExt, slider_field,
};
use tokito_ui::icons::ph;

/// Height the dialog needs for everything except the frame.
const PREVIEW_CONTROLS_H: f32 = 390.0;

pub fn show_preview_modal(ui: &mut egui::Ui, state: &mut AppState) {
    if !state.show_preview {
        return;
    }
    // Only the subtitle: the waveform means decoding the whole audio track.
    state.ensure_sync_subtitle();
    upload_pending_frame(ui.ctx(), state);

    let ctx = ui.ctx().clone();
    let t = tokito_ui::theme::tokens(&ctx);
    let mut open = state.show_preview;
    let out = Dialog::new("preview_dialog", ts!("Vista previa", "Preview"))
        .labels(crate::ui::dialog_labels())
        .size(DialogSize::Xl)
        .open(&mut open)
        .show(&ctx, &t, |ui| {
            show_preview_contents(ui, state, &t);
        });
    if out.closed.is_some() {
        open = false;
    }
    if !open && state.show_preview {
        state.toggle_preview();
    }
    state.ensure_preview_frame();
    if state.show_preview && state.has_background_work() {
        ctx.request_repaint_after(std::time::Duration::from_millis(60));
    }
}

fn upload_pending_frame(ctx: &egui::Context, state: &mut AppState) {
    let Some(frame) = state.preview_frame.take() else {
        return;
    };
    let expected = frame.width as usize * frame.height as usize * 4;
    if frame.width == 0 || frame.height == 0 || frame.rgba.len() != expected {
        return;
    }
    let image = ColorImage::from_rgba_unmultiplied(
        [frame.width as usize, frame.height as usize],
        &frame.rgba,
    );
    let texture = ctx.load_texture(
        format!("muxdesk_preview_{}", frame.timestamp_ms),
        image,
        egui::TextureOptions::LINEAR,
    );
    state.preview_frame_tex = Some(texture);
    state.preview_tex_ms = frame.timestamp_ms;
    state.preview_tex_path = state.active_file_path.clone();
}

fn show_preview_contents(ui: &mut egui::Ui, state: &mut AppState, t: &Tokens) {
    let Some(entry) = state.active_entry() else {
        ui.add(
            egui::Label::new(
                RichText::new(ts!(
                    "Selecciona un vídeo para abrir la vista previa.",
                    "Select a video to open the preview."
                ))
                .size(t.typography.body)
                .color(t.colors.muted_foreground),
            )
            .wrap(),
        );
        return;
    };
    let file_name = entry.media.file_name.clone();
    let duration = state.preview_duration_ms();

    ui.set_width(ui.available_width());
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add(
            egui::Label::new(
                RichText::new(&file_name)
                    .size(t.typography.label)
                    .color(t.colors.foreground),
            )
            .truncate(),
        );
        ui.label(
            RichText::new(format!(
                "{} / {}",
                format_timecode(state.preview_ms),
                format_timecode(duration)
            ))
            .monospace()
            .size(t.typography.small)
            .color(t.colors.muted_foreground),
        );
        if state.preview_in_flight {
            ui.label(
                RichText::new(ts!("Extrayendo fotograma…", "Extracting frame…"))
                    .size(t.typography.small)
                    .color(t.colors.muted_foreground),
            );
        }
    });
    ui.add_space(6.0);

    // Frame: keeps its aspect ratio and fits, with all controls below it.
    let subtitle_text = state.active_subtitle_text(state.preview_ms);
    let texture = state.preview_frame_tex.clone();
    let screen_h = ui.ctx().content_rect().height();
    let max_image_h = (screen_h - PREVIEW_CONTROLS_H).clamp(140.0, 640.0);
    let avail_width = ui.available_width().max(200.0);
    let fallback_aspect = 16.0 / 9.0;
    let (aspect, frame_resp) = if let Some(tex) = texture.clone() {
        let [tw, th] = tex.resolution();
        let aspect = (tw.max(1) as f32) / (th.max(1) as f32);
        let mut disp_w = avail_width;
        let mut disp_h = disp_w / aspect;
        if disp_h > max_image_h {
            disp_h = max_image_h;
            disp_w = disp_h * aspect;
        }
        let disp_size = egui::vec2(disp_w.max(1.0), disp_h.max(1.0));
        let resp = ui
            .allocate_ui_with_layout(
                egui::vec2(ui.available_width(), disp_size.y),
                Layout::top_down(Align::Center),
                |ui| ui.add(egui::Image::new(&tex).fit_to_exact_size(disp_size)),
            )
            .inner;
        (aspect, resp)
    } else {
        let mut disp_w = avail_width;
        let mut disp_h = disp_w / fallback_aspect;
        if disp_h > max_image_h {
            disp_h = max_image_h;
            disp_w = disp_h * fallback_aspect;
        }
        let resp = ui
            .allocate_ui_with_layout(
                egui::vec2(ui.available_width(), disp_h),
                Layout::top_down(Align::Center),
                |ui| {
                    let (rect, resp) =
                        ui.allocate_exact_size(egui::vec2(disp_w, disp_h), egui::Sense::hover());
                    ui.painter()
                        .rect_filled(rect, t.radius.rounding_sm(), t.colors.card);
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        if let Some(err) = state.preview_error.clone() {
                            tr!(
                                "No se pudo extraer el fotograma: {err}",
                                "Could not extract the frame: {err}"
                            )
                        } else if state.tools.is_none() {
                            ts!(
                                "Esperando detección de herramientas…",
                                "Waiting for tool detection…"
                            )
                            .to_string()
                        } else {
                            ts!(
                                "Extrayendo fotograma en segundo plano…",
                                "Extracting frame in the background…"
                            )
                            .to_string()
                        },
                        egui::FontId::proportional(t.typography.small),
                        if state.preview_error.is_some() {
                            t.colors.destructive
                        } else {
                            t.colors.muted_foreground
                        },
                    );
                    resp
                },
            )
            .inner;
        (fallback_aspect, resp)
    };
    let _ = aspect;
    let rect = frame_resp.rect;
    ui.painter().rect_stroke(
        rect,
        t.radius.rounding_sm(),
        Stroke::new(t.sizes.stroke, t.colors.surface_edge()),
        egui::StrokeKind::Outside,
    );
    if texture.is_some()
        && let Some(text) = subtitle_text
        && !text.trim().is_empty()
    {
        // Painted over the frame, like a player does: it takes no layout space.
        let painter = ui.painter_at(rect);
        let font = egui::FontId::proportional((rect.height() * 0.05).clamp(13.0, 22.0));
        let mut job = egui::text::LayoutJob::simple(
            text.trim().to_owned(),
            font,
            Color32::WHITE,
            rect.width() * 0.86,
        );
        job.halign = Align::Center;
        let galley = painter.layout_job(job);
        let anchor = egui::pos2(
            rect.center().x,
            rect.bottom() - galley.size().y - rect.height() * 0.06,
        );
        painter.rect_filled(
            galley
                .rect
                .translate(anchor.to_vec2())
                .expand2(egui::vec2(10.0, 5.0)),
            4.0,
            Color32::from_black_alpha(170),
        );
        painter.galley(anchor, galley, Color32::WHITE);
    }

    if state.preview_frame_tex.is_some()
        && let Some(err) = state.preview_error.clone()
    {
        muted_note(
            ui,
            t,
            &tr!("Último fotograma falló: {err}", "Last frame failed: {err}"),
        );
    }

    ui.add_space(4.0);

    // Timeline scrubber (kit slider).
    let mut ms = state.preview_ms.min(duration) as f64;
    let slider = slider_field(
        ui,
        t,
        SliderOptions::new(
            Control::new(
                egui::Id::unique("preview_timeline"),
                ts!("Posición en el vídeo", "Position in the video"),
            )
            .size(FieldSize::Small),
            0.0..=duration.max(1) as f64,
        )
        .step(100.0),
        &mut ms,
    );
    let holding = slider.dragged() || slider.is_pointer_button_down_on();
    state.preview_scrubbing = holding;
    if slider.changed() {
        state.preview_ms = ms.round().max(0.0) as u64;
        state.preview_last_scrub_at = Some(std::time::Instant::now());
        state.preview_error = None;
        state.preview_error_ms = None;
    }

    let mut audio_preview_action = false;
    crate::ui::control_row(ui, t.sizes.control_sm, true, |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (label, delta) in [
            ("-5 s", -5000_i64),
            ("-1 s", -1000_i64),
            ("+1 s", 1000_i64),
            ("+5 s", 5000_i64),
        ] {
            if Button::new(label)
                .variant(ActionVariant::Secondary)
                .size(ActionSize::Sm)
                .show(ui, t)
                .clicked()
            {
                let target = (state.preview_ms as i64 + delta).clamp(0, duration as i64) as u64;
                state.preview_ms = target;
                state.request_preview_now();
            }
        }
        let can_listen = !state.preview_audio_running
            && state
                .tools
                .as_ref()
                .is_some_and(|tool| tool.ffmpeg.available);
        if state.preview_audio_running {
            ui.label(
                RichText::new(ts!("Reproduciendo 3 s…", "Playing 3 s…"))
                    .size(t.typography.small)
                    .color(t.colors.muted_foreground),
            );
        } else {
            let listen = Button::new(ts!("Escuchar 3 s", "Listen to 3 s"))
                .variant(ActionVariant::Secondary)
                .size(ActionSize::Sm)
                .leading_icon(ph::SPEAKER_HIGH)
                .disabled(!can_listen)
                .show(ui, t);
            if !can_listen {
                let _ = listen.tooltip(t, ts!("Requiere ffmpeg disponible", "Needs ffmpeg"));
            } else if listen.clicked() {
                audio_preview_action = true;
            }
        }
        if let Some((msg, is_err)) = state.preview_audio_msg.clone() {
            ui.add(
                egui::Label::new(
                    RichText::new(msg)
                        .size(t.typography.small)
                        .color(if is_err {
                            t.colors.destructive
                        } else {
                            t.colors.muted_foreground
                        }),
                )
                .wrap(),
            );
        }
    });
    if audio_preview_action {
        state.play_preview_audio();
    }

    ui.add_space(4.0);

    // Audio + subtitle selectors below the frame.
    crate::ui::control_row(ui, t.sizes.control_sm, true, |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(
            RichText::new("Audio")
                .size(t.typography.small)
                .color(t.colors.subtle_foreground),
        );
        draw_audio_selector(ui, state, "preview", 180.0);
        ui.add_space(4.0);
        ui.label(
            RichText::new(ts!("Subtítulo", "Subtitle"))
                .size(t.typography.small)
                .color(t.colors.subtle_foreground),
        );
        draw_subtitle_selector(ui, state, "preview", 220.0);
    });

    ui.add_space(4.0);
    let _ = tokito_ui::components::Separator::new().show(ui, t);
    ui.add_space(4.0);

    // I / O markers.
    let mut set_in: Option<u64> = None;
    let mut set_out: Option<u64> = None;
    let mut go_to_clip = false;
    crate::ui::control_row(ui, t.sizes.control_sm, true, |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if Button::new(ts!("Inicio (I)", "Start (I)"))
            .variant(ActionVariant::Secondary)
            .size(ActionSize::Sm)
            .leading_icon(ph::ARROW_LINE_LEFT)
            .show(ui, t)
            .tooltip(
                t,
                ts!(
                    "Marca el inicio del clip en el tiempo actual (tecla I)",
                    "Set the clip start at the current time (I key)"
                ),
            )
            .clicked()
        {
            set_in = Some(state.preview_ms);
        }
        if Button::new(ts!("Fin (O)", "End (O)"))
            .variant(ActionVariant::Secondary)
            .size(ActionSize::Sm)
            .leading_icon(ph::ARROW_LINE_RIGHT)
            .show(ui, t)
            .tooltip(
                t,
                ts!(
                    "Marca el fin del clip en el tiempo actual (tecla O)",
                    "Set the clip end at the current time (O key)"
                ),
            )
            .clicked()
        {
            set_out = Some(state.preview_ms);
        }
        let in_ms = state.clip_in_ms;
        let out_ms = state.clip_out_ms;
        let in_label = in_ms
            .map(format_timecode)
            .unwrap_or_else(|| "—".to_string());
        let out_label = out_ms
            .map(format_timecode)
            .unwrap_or_else(|| "—".to_string());
        ui.label(
            RichText::new(format!("{in_label} – {out_label}"))
                .monospace()
                .size(t.typography.small)
                .color(t.colors.muted_foreground),
        );
        if let (Some(a), Some(b)) = (in_ms, out_ms)
            && b > a
        {
            ui.label(
                RichText::new(tr!(
                    "Clip de {:.1} s",
                    "{:.1} s clip",
                    (b - a) as f64 / 1000.0
                ))
                .size(t.typography.small)
                .color(t.colors.subtle_foreground),
            );
        }
        go_to_clip = Button::new(ts!("Exportar clip…", "Export clip…"))
            .size(ActionSize::Sm)
            .leading_icon(ph::SCISSORS)
            .show(ui, t)
            .clicked();
    });
    if let Some(ms) = set_in {
        state.set_clip_in(ms);
    }
    if let Some(ms) = set_out {
        state.set_clip_out(ms);
    }
    if go_to_clip {
        state.right_tab = crate::state::RightTab::Clips;
        state.clip_in_text = state
            .clip_in_ms
            .map(format_timecode)
            .unwrap_or_else(|| format_timecode(0));
        state.clip_out_text = state
            .clip_out_ms
            .map(format_timecode)
            .unwrap_or_else(|| format_timecode(duration));
        state.toggle_preview();
    }
}
