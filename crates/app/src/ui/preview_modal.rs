use crate::state::AppState;
use crate::ui::waveform_sync::{draw_audio_selector, draw_subtitle_selector};
use crate::ui::{
    ACCENT_VIOLET, BG_CANVAS, BORDER_SUBTLE, COLOR_INFO, COLOR_OK, COLOR_WARN, TEXT_MUTED,
};
use eframe::egui::{self, Color32, ColorImage, RichText, Stroke};
use muxdesk_core::format_timecode;

pub fn show_preview_modal(ui: &mut egui::Ui, state: &mut AppState) {
    if !state.show_preview {
        return;
    }
    state.ensure_sync_data();
    upload_pending_frame(ui.ctx(), state);

    let ctx = ui.ctx().clone();
    let mut open = state.show_preview;
    egui::Window::new("🎬 Vista previa rápida")
        .open(&mut open)
        .default_size([760.0, 620.0])
        .min_size([520.0, 420.0])
        .resizable(true)
        .collapsible(false)
        .show(&ctx, |ui| {
            show_preview_contents(ui, state);
        });

    if !open {
        state.toggle_preview();
    }
    state.ensure_preview_frame();
    if state.show_preview {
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

fn show_preview_contents(ui: &mut egui::Ui, state: &mut AppState) {
    let Some(entry) = state.active_entry() else {
        ui.label(
            RichText::new("Selecciona un vídeo para abrir la vista previa.").color(TEXT_MUTED),
        );
        return;
    };
    let file_name = entry.media.file_name.clone();
    let duration = state.preview_duration_ms();

    // Header
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(&file_name).strong().size(13.5));
        ui.label(
            RichText::new(format!(
                "· {} / {}",
                format_timecode(state.preview_ms),
                format_timecode(duration)
            ))
            .monospace()
            .size(12.0)
            .color(TEXT_MUTED),
        );
        if state.preview_in_flight {
            ui.spinner();
            ui.label(
                RichText::new("Extrayendo fotograma…")
                    .size(11.5)
                    .color(TEXT_MUTED),
            );
        }
    });
    ui.add_space(4.0);

    // Frame + subtitle overlay
    let subtitle_text = state.active_subtitle_text(state.preview_ms);
    let texture = state.preview_frame_tex.clone();
    let max_image_height = 330.0;
    let avail_width = ui.available_width().max(240.0);

    if let Some(tex) = texture {
        let [tw, th] = tex.resolution();
        let tw = tw.max(1) as f32;
        let th = th.max(1) as f32;
        let aspect = tw / th;
        let mut disp_w = avail_width;
        let mut disp_h = disp_w / aspect;
        if disp_h > max_image_height {
            disp_h = max_image_height;
            disp_w = disp_h * aspect;
        }
        let disp_size = egui::vec2(disp_w.max(120.0), disp_h.max(68.0));
        let img = egui::Image::new(&tex)
            .fit_to_exact_size(disp_size)
            .corner_radius(6.0);
        let frame_resp = ui
            .with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
                ui.add(img)
            })
            .inner;
        let rect = frame_resp.rect;
        ui.painter().rect_stroke(
            rect,
            6.0,
            Stroke::new(1.0, BORDER_SUBTLE),
            egui::StrokeKind::Outside,
        );
        if let Some(text) = subtitle_text
            && !text.trim().is_empty()
        {
            let strip_h = (rect.height() * 0.30).clamp(36.0, 100.0);
            let strip = egui::Rect::from_min_max(
                egui::pos2(rect.left() + 8.0, rect.bottom() - strip_h - 8.0),
                egui::pos2(rect.right() - 8.0, rect.bottom() - 8.0),
            );
            ui.painter()
                .rect_filled(strip, 4.0, Color32::from_rgba_unmultiplied(0, 0, 0, 185));
            let inner = strip.shrink2(egui::vec2(8.0, 4.0));
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(inner)
                    .layout(egui::Layout::top_down(egui::Align::Center)),
                |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(text)
                                .size(17.0)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .wrap(),
                    );
                },
            );
        }
    } else {
        egui::Frame::new()
            .fill(BG_CANVAS)
            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
            .corner_radius(6.0)
            .inner_margin(24.0)
            .show(ui, |ui| {
                ui.set_min_height(210.0);
                ui.vertical_centered(|ui| {
                    ui.add_space(70.0);
                    if let Some(err) = state.preview_error.clone() {
                        ui.label(RichText::new(format!("⚠ {err}")).color(COLOR_WARN));
                    } else if state.tools.is_none() {
                        ui.spinner();
                        ui.label(RichText::new("Esperando detección de ffmpeg…").color(TEXT_MUTED));
                    } else {
                        ui.spinner();
                        ui.label(
                            RichText::new("Extrayendo fotograma en segundo plano…")
                                .color(TEXT_MUTED),
                        );
                    }
                });
            });
    }
    if state.preview_frame_tex.is_some()
        && let Some(err) = state.preview_error.clone()
    {
        ui.label(
            RichText::new(format!("⚠ Último fotograma falló: {err}"))
                .size(11.5)
                .color(COLOR_WARN),
        );
    }

    ui.add_space(4.0);

    // Timeline scrubber
    let mut ms = state.preview_ms.min(duration);
    let slider_resp = ui.add(
        egui::Slider::new(&mut ms, 0..=duration)
            .show_value(false)
            .trailing_fill(true),
    );
    let holding = slider_resp.dragged() || slider_resp.is_pointer_button_down_on();
    state.preview_scrubbing = holding;
    if slider_resp.changed() {
        state.preview_ms = ms;
        state.preview_last_scrub_at = Some(std::time::Instant::now());
        state.preview_error = None;
        state.preview_error_ms = None;
    }

    ui.horizontal_wrapped(|ui| {
        for (label, delta) in [
            ("-5s", -5000_i64),
            ("-1s", -1000_i64),
            ("+1s", 1000_i64),
            ("+5s", 5000_i64),
        ] {
            if ui.small_button(label).clicked() {
                let target = (state.preview_ms as i64 + delta).clamp(0, duration as i64) as u64;
                state.preview_ms = target;
                state.request_preview_now();
            }
        }
        ui.separator();
        ui.label(
            RichText::new(format!("t = {}", format_timecode(state.preview_ms)))
                .monospace()
                .size(12.0)
                .color(COLOR_INFO),
        );
    });

    ui.add_space(2.0);

    // Audio + subtitle selectors
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Audio:").color(TEXT_MUTED).size(12.0));
        draw_audio_selector(ui, state, 190.0);
        ui.separator();
        ui.label(
            RichText::new("Subtítulo overlay:")
                .color(TEXT_MUTED)
                .size(12.0),
        );
        draw_subtitle_selector(ui, state, 250.0);
    });

    // Audio preview
    ui.horizontal_wrapped(|ui| {
        let can_listen = !state.preview_audio_running
            && state.tools.as_ref().is_some_and(|t| t.ffmpeg.available);
        if state.preview_audio_running {
            ui.spinner();
            ui.label(
                RichText::new("Reproduciendo 3s…")
                    .size(12.0)
                    .color(TEXT_MUTED),
            );
        } else {
            let resp = ui.add_enabled(can_listen, egui::Button::new("🔊 Escuchar 3s"));
            if !can_listen {
                resp.on_disabled_hover_text("Requiere ffmpeg disponible");
            } else if resp.clicked() {
                state.play_preview_audio();
            }
        }
        if let Some((msg, is_err)) = state.preview_audio_msg.clone() {
            ui.label(RichText::new(msg).size(11.5).color(if is_err {
                COLOR_WARN
            } else {
                TEXT_MUTED
            }));
        }
    });

    ui.add_space(4.0);
    ui.separator();

    // I / O markers
    let mut set_in: Option<u64> = None;
    let mut set_out: Option<u64> = None;
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("[I] Inicio")
            .on_hover_text("Marca el inicio del clip en el tiempo actual (tecla I)")
            .clicked()
        {
            set_in = Some(state.preview_ms);
        }
        if ui
            .button("[O] Fin")
            .on_hover_text("Marca el fin del clip en el tiempo actual (tecla O)")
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
            RichText::new(format!("I: {in_label}  ·  O: {out_label}"))
                .monospace()
                .size(11.5)
                .color(TEXT_MUTED),
        );
        if let (Some(a), Some(b)) = (in_ms, out_ms)
            && b > a
        {
            ui.label(
                RichText::new(format!("· Duración clip: {:.2} s", (b - a) as f64 / 1000.0))
                    .strong()
                    .size(12.0)
                    .color(COLOR_OK),
            );
        }
    });
    if let Some(ms) = set_in {
        state.set_clip_in(ms);
    }
    if let Some(ms) = set_out {
        state.set_clip_out(ms);
    }

    // Footer hint + open clips shortcut
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(
                "Espacio: cerrar · I / O: marcar In/Out · Arrastra el timeline para buscar",
            )
            .size(11.0)
            .color(TEXT_MUTED),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(
                    egui::Button::new(RichText::new("✂ Ir a Clips").color(Color32::WHITE))
                        .fill(ACCENT_VIOLET),
                )
                .clicked()
            {
                state.right_tab = crate::state::RightTab::Clips;
                state.clip_in_text = state
                    .clip_in_ms
                    .map(format_timecode)
                    .unwrap_or_else(|| format_timecode(0));
                state.clip_out_text = state
                    .clip_out_ms
                    .map(format_timecode)
                    .unwrap_or_else(|| format_timecode(duration));
            }
        });
    });
}
