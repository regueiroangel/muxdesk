use crate::state::{AppState, SubtitleTarget, SyncDragMode};
use crate::ui::{
    ACCENT_VIOLET, BG_CANVAS, BG_CARD, BORDER_SUBTLE, COLOR_ERR, COLOR_INFO, COLOR_OK, COLOR_WARN,
    TEXT_MUTED,
};
use eframe::egui::{self, Align2, Color32, FontId, RichText, Stroke, StrokeKind};
use muxdesk_core::format_duration;
use std::sync::atomic::Ordering;

const CANVAS_HEIGHT: f32 = 158.0;
const RULER_H: f32 = 18.0;
const LANE_H: f32 = 28.0;

pub fn draw_audio_selector(ui: &mut egui::Ui, state: &mut AppState, width: f32) {
    let (labels, current_idx) = match state.active_entry() {
        Some(entry) => {
            let labels: Vec<String> = entry
                .media
                .audio_tracks
                .iter()
                .enumerate()
                .map(|(i, a)| {
                    let title = a
                        .title
                        .as_deref()
                        .map(|t| format!(" — {t}"))
                        .unwrap_or_default();
                    format!("a:{} {}{title}", i, a.short_label())
                })
                .collect();
            (labels, state.sync_audio_stream_index as usize)
        }
        None => (Vec::new(), 0),
    };

    if labels.is_empty() {
        ui.label(
            RichText::new("Sin pistas de audio")
                .color(TEXT_MUTED)
                .size(12.0),
        );
        return;
    }
    let selected_text = labels
        .get(current_idx)
        .cloned()
        .unwrap_or_else(|| labels[0].clone());
    let mut chosen = current_idx.min(labels.len() - 1);
    let mut changed = false;
    egui::ComboBox::from_id_salt("muxdesk_audio_stream_combo")
        .selected_text(selected_text)
        .width(width)
        .show_ui(ui, |ui| {
            for (i, label) in labels.iter().enumerate() {
                if ui.selectable_value(&mut chosen, i, label).changed() {
                    changed = true;
                }
            }
        });
    if changed && chosen != current_idx {
        state.set_sync_audio_index(chosen as u32);
    }
}

pub fn draw_subtitle_selector(ui: &mut egui::Ui, state: &mut AppState, width: f32) {
    let mut options: Vec<(String, SubtitleTarget)> = Vec::new();
    if let Some(entry) = state.active_entry() {
        for s in &entry.media.subtitle_tracks {
            let title = s
                .title
                .as_deref()
                .map(|t| format!(" — {t}"))
                .unwrap_or_default();
            let bitmap = if s.is_bitmap { " [BITMAP]" } else { "" };
            options.push((
                format!(
                    "Interno s:{} {}{bitmap}{title}",
                    s.stream_index,
                    s.short_label()
                ),
                SubtitleTarget::Internal {
                    sub_index: s.stream_index,
                },
            ));
        }
        for ext in &entry.media.external_subtitles {
            options.push((
                format!(
                    "Externo {} [{}]",
                    ext.file_name,
                    ext.detected_language.to_ascii_uppercase()
                ),
                SubtitleTarget::External {
                    path: ext.path.clone(),
                },
            ));
        }
    }

    if options.is_empty() {
        ui.label(
            RichText::new("Sin subtítulos internos ni externos emparejados")
                .color(TEXT_MUTED)
                .size(12.0),
        );
        return;
    }

    let current_idx = options
        .iter()
        .position(|(_, target)| Some(target) == state.sync_target.as_ref());
    let selected_text = current_idx
        .map(|i| options[i].0.clone())
        .unwrap_or_else(|| "Selecciona subtítulo…".to_string());
    let mut chosen = current_idx;
    let mut changed = false;
    egui::ComboBox::from_id_salt("muxdesk_subtitle_target_combo")
        .selected_text(selected_text)
        .width(width)
        .show_ui(ui, |ui| {
            for (i, (label, _)) in options.iter().enumerate() {
                if ui.selectable_value(&mut chosen, Some(i), label).changed() {
                    changed = true;
                }
            }
        });
    if changed
        && let Some(idx) = chosen
        && let Some((_, target)) = options.get(idx)
    {
        state.set_sync_target(Some(target.clone()));
    }
}

pub fn show_sync_panel(ui: &mut egui::Ui, state: &mut AppState) {
    state.ensure_sync_data();

    let Some(file_name) = state.active_entry().map(|e| e.media.file_name.clone()) else {
        ui.vertical_centered(|ui| {
            ui.add_space(24.0);
            ui.label(
                RichText::new("Selecciona un vídeo para sincronizar sus subtítulos.")
                    .color(TEXT_MUTED),
            );
        });
        return;
    };

    // Header row
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("🎵 Sincronizar subtítulo")
                .size(14.5)
                .strong(),
        );
        ui.label(
            RichText::new(format!("· {file_name}"))
                .size(12.0)
                .color(TEXT_MUTED),
        );
        if let Some(entry) = state.active_entry()
            && let Some(dur) = entry.media.duration_ms
        {
            ui.label(
                RichText::new(format!("· {}", format_duration(Some(dur))))
                    .size(12.0)
                    .color(TEXT_MUTED),
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("✕")
                .on_hover_text("Ocultar panel (Ctrl+Shift+S)")
                .clicked()
            {
                state.show_sync_panel = false;
            }
            if ui
                .small_button("↻ Reintentar cargas")
                .on_hover_text("Reintentar carga de forma de onda / subtítulo")
                .clicked()
            {
                state.retry_sync_loads();
            }
        });
    });
    ui.add_space(2.0);

    // Selectors row
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Audio:").color(TEXT_MUTED).size(12.0));
        draw_audio_selector(ui, state, 240.0);
        ui.separator();
        ui.label(RichText::new("Subtítulo:").color(TEXT_MUTED).size(12.0));
        draw_subtitle_selector(ui, state, 300.0);
    });

    // Loading / errors
    if let Some(key) = state.waveform_loading_key.clone() {
        ui.horizontal(|ui| {
            ui.spinner();
            let pct = (state.waveform_progress * 100.0).round();
            ui.add(
                egui::ProgressBar::new(state.waveform_progress.clamp(0.0, 1.0))
                    .text(format!("Forma de onda {pct:.0}%"))
                    .animate(true)
                    .desired_width(220.0),
            );
            if ui.small_button("Cancelar").clicked() {
                if let Some(cancel) = &state.waveform_cancel {
                    cancel.store(true, Ordering::Relaxed);
                }
                state.waveform_loading_key = None;
                state.waveform_cancel = None;
                state.waveform_error = Some("Cálculo de forma de onda cancelado.".to_string());
                state.waveform_failed_key = Some(key);
            }
        });
    }
    if state.sync_doc_loading_key.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(
                RichText::new("Cargando subtítulo…")
                    .size(12.0)
                    .color(TEXT_MUTED),
            );
        });
    }
    if let Some(err) = state.waveform_error.clone() {
        ui.label(
            RichText::new(format!("⚠ Forma de onda: {err}"))
                .size(12.0)
                .color(COLOR_WARN),
        );
    }
    if let Some(err) = state.sync_doc_error.clone() {
        ui.label(
            RichText::new(format!("⚠ Subtítulo: {err}"))
                .size(12.0)
                .color(COLOR_WARN),
        );
    }

    // Interactive GPU-painted waveform canvas
    draw_waveform_canvas(ui, state);

    ui.add_space(4.0);

    // Controls bar: nudges + numeric offset + zoom + auto/apply
    let total_ms = state.sync_total_ms() as f64;
    let min_span = 500.0_f64.min(total_ms.max(1.0));
    let max_span = total_ms.max(1000.0);
    let mut offset_changed = false;
    ui.horizontal_wrapped(|ui| {
        if ui.small_button("-500ms").clicked() {
            state.sync_offset_ms = state.sync_offset_ms.saturating_sub(500);
            offset_changed = true;
        }
        if ui.small_button("-50ms").clicked() {
            state.sync_offset_ms = state.sync_offset_ms.saturating_sub(50);
            offset_changed = true;
        }
        let drag_resp = ui.add(
            egui::DragValue::new(&mut state.sync_offset_ms)
                .speed(5.0)
                .suffix(" ms")
                .range(-3_600_000..=3_600_000),
        );
        if drag_resp.changed() {
            offset_changed = true;
        }
        if ui.small_button("+50ms").clicked() {
            state.sync_offset_ms = state.sync_offset_ms.saturating_add(50);
            offset_changed = true;
        }
        if ui.small_button("+500ms").clicked() {
            state.sync_offset_ms = state.sync_offset_ms.saturating_add(500);
            offset_changed = true;
        }
        if ui
            .small_button("Reset (0ms)")
            .on_hover_text("Desplazamiento 0 ms")
            .clicked()
        {
            state.sync_offset_ms = 0;
            offset_changed = true;
        }

        ui.separator();

        // Zoom slider
        let current_span = state.sync_view_span_ms.clamp(min_span, max_span);
        let max_zoom = (total_ms / min_span).max(1.0);
        let mut zoom = (total_ms / current_span).clamp(1.0, max_zoom);
        if ui
            .add(
                egui::Slider::new(&mut zoom, 1.0..=max_zoom)
                    .logarithmic(true)
                    .show_value(false),
            )
            .on_hover_text("Zoom de la línea de tiempo (o rueda del ratón sobre la onda)")
            .changed()
        {
            let new_span = (total_ms / zoom.max(1.0)).clamp(min_span, max_span);
            let center = state.sync_view_start_ms + current_span * 0.5;
            let new_start = (center - new_span * 0.5).clamp(0.0, (total_ms - new_span).max(0.0));
            state.sync_view_span_ms = new_span;
            state.sync_view_start_ms = new_start;
        }
        ui.label(
            RichText::new(format!("{zoom:.1}×"))
                .monospace()
                .size(11.5)
                .color(TEXT_MUTED),
        );

        ui.separator();

        let can_auto = !state.sync_auto_running
            && !state.sync_apply_running
            && state.sync_doc.is_some()
            && state.waveform.is_some();
        if state.sync_auto_running {
            ui.spinner();
            ui.label(
                RichText::new("Auto-alineando…")
                    .size(12.0)
                    .color(TEXT_MUTED),
            );
        } else {
            let resp = ui.add_enabled(can_auto, egui::Button::new("✨ Auto-alinear"));
            if !can_auto {
                resp.on_disabled_hover_text(
                    "Requiere forma de onda y subtítulo cargados (y sin aplicar en curso)",
                );
            } else if resp.clicked() {
                state.start_auto_align();
            }
        }

        let can_apply = !state.sync_apply_running
            && !state.sync_auto_running
            && state.sync_doc.is_some()
            && state.sync_target.is_some()
            && state.sync_offset_ms != 0;
        if state.sync_apply_running {
            ui.spinner();
            ui.label(
                RichText::new("Aplicando offset…")
                    .size(12.0)
                    .color(TEXT_MUTED),
            );
        } else {
            let apply_btn = egui::Button::new(
                RichText::new(format!("💾 Aplicar offset ({:+} ms)", state.sync_offset_ms))
                    .color(Color32::WHITE),
            )
            .fill(if can_apply {
                ACCENT_VIOLET
            } else {
                Color32::from_rgb(60, 64, 78)
            });
            let resp = ui.add_enabled(can_apply, apply_btn);
            if !can_apply {
                resp.on_disabled_hover_text(
                    "Ajusta un offset distinto de 0 y espera a que cargue el subtítulo",
                );
            } else if resp.clicked() {
                state.start_apply_sync_offset();
            }
        }
    });
    if offset_changed {
        state.sync_auto_proposal = None;
    }

    // Auto-align proposal banner (preview only, never applied until accepted + Aplicar offset)
    if let Some(proposal) = state.sync_auto_proposal.clone() {
        let mut accept = false;
        let mut discard = false;
        egui::Frame::new()
            .fill(BG_CARD)
            .stroke(Stroke::new(1.0, COLOR_INFO))
            .corner_radius(8.0)
            .inner_margin(8.0)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("✨ Propuesta de auto-alineación").strong());
                    ui.label(
                        RichText::new(format!("{:+} ms", proposal.offset_ms))
                            .monospace()
                            .strong()
                            .color(COLOR_INFO),
                    );
                    ui.label(
                        RichText::new(format!(
                            "· Confianza {:.0}% · Método: {}",
                            proposal.confidence * 100.0,
                            proposal.method
                        ))
                        .size(12.0)
                        .color(TEXT_MUTED),
                    );
                });
                if !proposal.notes.is_empty() {
                    ui.label(
                        RichText::new(&proposal.notes)
                            .size(11.5)
                            .color(TEXT_MUTED),
                    );
                }
                ui.horizontal(|ui| {
                    if ui
                        .button(RichText::new("✓ Aceptar propuesta").color(COLOR_OK))
                        .on_hover_text("Fija el offset propuesto en la línea de tiempo (luego pulsa Aplicar offset)")
                        .clicked()
                    {
                        accept = true;
                    }
                    if ui.button("Descartar").clicked() {
                        discard = true;
                    }
                });
            });
        if accept {
            state.sync_offset_ms = proposal.offset_ms;
            state.sync_auto_proposal = None;
            state.toast_message = Some((
                format!(
                    "Propuesta aceptada: {:+} ms (pulsa Aplicar offset para escribir el archivo)",
                    proposal.offset_ms
                ),
                false,
            ));
        } else if discard {
            state.sync_auto_proposal = None;
        }
        ui.add_space(2.0);
    }
    if let Some(err) = state.sync_auto_error.clone() {
        ui.label(
            RichText::new(format!("⚠ Auto-alineación: {err}"))
                .size(12.0)
                .color(COLOR_ERR),
        );
    }
    if let Some((msg, is_err)) = state.sync_last_result.clone() {
        ui.label(
            RichText::new(msg)
                .size(11.5)
                .color(if is_err { COLOR_ERR } else { COLOR_OK }),
        );
    }

    ui.add_space(4.0);

    // Nearby subtitle lines with live shifted timestamps
    let offset = state.sync_offset_ms;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("Líneas cercanas (desplazamiento {offset:+} ms)"))
                .size(12.5)
                .strong(),
        );
        ui.label(
            RichText::new("· Tiempos ya desplazados")
                .size(11.0)
                .color(TEXT_MUTED),
        );
    });
    if state.sync_doc.is_none() {
        ui.label(
            RichText::new("Cargando o sin subtítulos disponibles…")
                .size(12.0)
                .color(TEXT_MUTED),
        );
        return;
    }
    let cursor = state.sync_cursor_ms;
    let mut seek_to: Option<i64> = None;
    egui::ScrollArea::vertical()
        .id_salt("muxdesk_sync_near_cues")
        .max_height(110.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            if state.sync_near_cues.is_empty() {
                ui.label(
                    RichText::new("No hay líneas de subtítulo cercanas.")
                        .size(12.0)
                        .color(TEXT_MUTED),
                );
                return;
            }
            for cue in &state.sync_near_cues {
                let active = cursor >= cue.start_ms && cursor <= cue.end_ms;
                let row = ui.horizontal(|ui| {
                    let ts = RichText::new(format!(
                        "{} → {}",
                        format_hms_comma(cue.start_ms),
                        format_hms_comma(cue.end_ms)
                    ))
                    .monospace()
                    .size(11.5)
                    .color(if active { COLOR_INFO } else { TEXT_MUTED });
                    ui.label(ts);
                    let one_line = cue.text.replace(['\n', '\r'], " ");
                    ui.label(RichText::new(one_line).size(12.0).color(if active {
                        Color32::WHITE
                    } else {
                        TEXT_MUTED
                    }));
                });
                if row.response.interact(egui::Sense::click()).clicked() {
                    seek_to = Some(cue.start_ms);
                }
            }
        });
    if let Some(t) = seek_to {
        state.sync_cursor_ms = t;
    }
}

fn draw_waveform_canvas(ui: &mut egui::Ui, state: &mut AppState) {
    let total_ms = state.sync_total_ms() as f64;
    let min_span = 500.0_f64.min(total_ms.max(1.0));
    let max_span = total_ms.max(1000.0);

    state.sync_view_span_ms = state.sync_view_span_ms.clamp(min_span, max_span);
    let max_start = (total_ms - state.sync_view_span_ms).max(0.0);
    state.sync_view_start_ms = state.sync_view_start_ms.clamp(0.0, max_start);

    let width = ui.available_width().max(140.0);
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(width, CANVAS_HEIGHT),
        egui::Sense::click_and_drag(),
    );
    let painter = ui.painter_at(rect);

    let ruler_rect =
        egui::Rect::from_min_max(rect.min, egui::pos2(rect.right(), rect.top() + RULER_H));
    let lane_rect =
        egui::Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - LANE_H), rect.max);
    let wave_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left(), rect.top() + RULER_H),
        egui::pos2(rect.right(), rect.bottom() - LANE_H),
    );

    // Pointer interactions -------------------------------------------------
    let view_start = state.sync_view_start_ms;
    let view_span = state.sync_view_span_ms;
    let ms_per_px = view_span / rect.width().max(1.0) as f64;

    if response.hovered() {
        let scroll_y = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll_y.abs() > 0.01 {
            let pointer = ui.input(|i| i.pointer.hover_pos()).unwrap_or(rect.center());
            let frac = ((pointer.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0) as f64;
            let t_cursor = view_start + frac * view_span;
            let factor = (-scroll_y as f64 * 0.0025).exp();
            let new_span = (view_span * factor).clamp(min_span, max_span);
            let new_max_start = (total_ms - new_span).max(0.0);
            state.sync_view_span_ms = new_span;
            state.sync_view_start_ms = (t_cursor - frac * new_span).clamp(0.0, new_max_start);
        }
    }

    if response.drag_started() {
        let pointer = response
            .interact_pointer_pos()
            .unwrap_or_else(|| rect.center());
        let shift = ui.input(|i| i.modifiers.shift);
        let in_ruler = pointer.y <= rect.top() + RULER_H;
        let in_lane = pointer.y >= rect.bottom() - LANE_H;
        let mode = if in_ruler {
            SyncDragMode::Pan
        } else if in_lane || shift {
            SyncDragMode::Offset
        } else {
            SyncDragMode::Pan
        };
        state.sync_drag_mode = Some(mode);
        state.sync_drag_remainder_ms = 0.0;
    }

    if response.dragged() {
        let delta_x = response.drag_delta().x as f64;
        match state.sync_drag_mode {
            Some(SyncDragMode::Offset) => {
                let total_delta = state.sync_drag_remainder_ms + delta_x * ms_per_px;
                let rounded = total_delta.round() as i64;
                state.sync_drag_remainder_ms = total_delta - rounded as f64;
                if rounded != 0 {
                    state.sync_offset_ms = state.sync_offset_ms.saturating_add(rounded);
                    state.sync_auto_proposal = None;
                }
            }
            Some(SyncDragMode::Pan) => {
                let max_start = (total_ms - state.sync_view_span_ms).max(0.0);
                state.sync_view_start_ms =
                    (state.sync_view_start_ms - delta_x * ms_per_px).clamp(0.0, max_start);
            }
            None => {}
        }
    } else if response.drag_stopped() {
        state.sync_drag_mode = None;
        state.sync_drag_remainder_ms = 0.0;
    }

    if response.clicked()
        && let Some(pointer) = response.interact_pointer_pos()
    {
        let frac = ((pointer.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0) as f64;
        state.sync_cursor_ms =
            (state.sync_view_start_ms + frac * state.sync_view_span_ms).round() as i64;
    }

    let view_start = state.sync_view_start_ms;
    let view_span = state.sync_view_span_ms;
    let x_for_time = |t_ms: f64| -> f32 {
        rect.left() + ((t_ms - view_start) / view_span.max(1.0)) as f32 * rect.width()
    };
    let time_for_x = |x: f32| -> f64 {
        view_start + ((x - rect.left()) / rect.width().max(1.0)) as f64 * view_span
    };

    // Background layers ---------------------------------------------------
    painter.rect_filled(rect, 6.0, BG_CANVAS);
    painter.rect_stroke(
        rect,
        6.0,
        Stroke::new(1.0, BORDER_SUBTLE),
        StrokeKind::Inside,
    );
    painter.rect_filled(ruler_rect, 0.0, Color32::from_rgb(20, 23, 32));
    painter.rect_filled(
        lane_rect,
        0.0,
        Color32::from_rgba_unmultiplied(24, 27, 40, 235),
    );
    painter.line_segment(
        [
            egui::pos2(rect.left(), rect.top() + RULER_H),
            egui::pos2(rect.right(), rect.top() + RULER_H),
        ],
        Stroke::new(1.0, BORDER_SUBTLE),
    );
    painter.line_segment(
        [
            egui::pos2(rect.left(), rect.bottom() - LANE_H),
            egui::pos2(rect.right(), rect.bottom() - LANE_H),
        ],
        Stroke::new(1.0, BORDER_SUBTLE),
    );

    // Time ruler ticks ----------------------------------------------------
    let steps: [f64; 12] = [
        500.0,
        1_000.0,
        2_000.0,
        5_000.0,
        10_000.0,
        15_000.0,
        30_000.0,
        60_000.0,
        120_000.0,
        300_000.0,
        600_000.0,
        1_800_000.0,
    ];
    let step = steps
        .iter()
        .copied()
        .find(|s| *s >= view_span / 8.0)
        .unwrap_or(3_600_000.0);
    let first_tick = (view_start / step).floor() as i64;
    let last_tick = ((view_start + view_span) / step).ceil() as i64;
    for i in first_tick..=last_tick {
        let t = i as f64 * step;
        if t < view_start - 0.5 || t > view_start + view_span + 0.5 {
            continue;
        }
        let x = x_for_time(t);
        painter.line_segment(
            [
                egui::pos2(x, rect.top() + RULER_H),
                egui::pos2(x, rect.bottom()),
            ],
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(148, 163, 184, 26)),
        );
        painter.line_segment(
            [
                egui::pos2(x, rect.top() + RULER_H - 5.0),
                egui::pos2(x, rect.top() + RULER_H),
            ],
            Stroke::new(1.0, Color32::from_rgb(100, 112, 140)),
        );
        let label = format_ruler_tick(t as i64, step);
        painter.text(
            egui::pos2(x + 3.0, rect.top() + 2.0),
            Align2::LEFT_TOP,
            label,
            FontId::monospace(9.5),
            Color32::from_rgb(130, 142, 168),
        );
    }

    // Waveform peaks ------------------------------------------------------
    let center_y = wave_rect.center().y;
    let max_half = (wave_rect.height() * 0.47).max(10.0);
    painter.line_segment(
        [
            egui::pos2(wave_rect.left(), center_y),
            egui::pos2(wave_rect.right(), center_y),
        ],
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(148, 163, 184, 36)),
    );

    if let Some(waveform) = state.waveform.as_ref()
        && waveform.sample_rate_hz > 0
        && !waveform.peaks.is_empty()
    {
        let base_bin_ms = 1000.0 / waveform.sample_rate_hz as f64;
        let cols = rect.width().floor().max(1.0) as usize;
        let bins_per_col = (view_span / base_bin_ms) / cols as f64;
        // Pick the coarsest-needed max-pool LOD (2x, 4x, 8x…) so each pixel
        // column scans at most ~2-3 bins even for multi-hour zoomed-out files.
        let mut lod_idx: Option<usize> = None;
        if bins_per_col > 2.0 && !state.waveform_lod.is_empty() {
            let last = state.waveform_lod.len() - 1;
            for idx in 0..=last {
                let factor = 1u64 << (idx + 1).min(62);
                if factor as f64 * 2.0 >= bins_per_col || idx == last {
                    lod_idx = Some(idx);
                    break;
                }
            }
        }
        let (peaks, bin_ms) = match lod_idx {
            Some(idx) => {
                let factor = 1u64 << (idx + 1).min(62);
                (
                    state.waveform_lod[idx].as_slice(),
                    base_bin_ms * factor as f64,
                )
            }
            None => (waveform.peaks.as_slice(), base_bin_ms),
        };
        let peak_count = peaks.len() as i64;
        let cyan = Color32::from_rgb(56, 189, 248);
        let violet = Color32::from_rgb(167, 139, 250);
        for col in 0..cols {
            let t0 = view_start + (col as f64 / cols as f64) * view_span;
            let t1 = view_start + ((col + 1) as f64 / cols as f64) * view_span;
            let b0 = (t0 / bin_ms).floor() as i64;
            let b1 = ((t1 / bin_ms).ceil() as i64).max(b0 + 1);
            let start_bin = b0.max(0);
            let end_bin = b1.min(peak_count);
            if start_bin >= end_bin {
                continue;
            }
            let mut peak = 0.0_f32;
            for b in start_bin..end_bin {
                peak = peak.max(peaks[b as usize]);
            }
            if peak <= 0.001 {
                continue;
            }
            let h = (peak.max(0.0).powf(0.72) * max_half).clamp(0.7, max_half);
            let x = rect.left() + col as f32 + 0.5;
            let color = if peak > 0.72 { violet } else { cyan };
            painter.line_segment(
                [egui::pos2(x, center_y - h), egui::pos2(x, center_y + h)],
                Stroke::new(1.0, color),
            );
        }
    } else {
        let msg = if state.waveform_loading_key.is_some() {
            "Calculando forma de onda en segundo plano…"
        } else {
            "Sin forma de onda disponible"
        };
        painter.text(
            wave_rect.center(),
            Align2::CENTER_CENTER,
            msg,
            FontId::proportional(12.0),
            TEXT_MUTED,
        );
    }

    // Subtitle cue blocks overlaid on waveform + lane ----------------------
    if let Some(doc) = state.sync_doc.as_ref() {
        let offset = state.sync_offset_ms;
        let view_end = view_start + view_span;
        let lane_painter = painter.with_clip_rect(lane_rect);
        for cue in &doc.cues {
            let start = (cue.start_ms.saturating_add(offset)).max(0) as f64;
            let end = (cue.end_ms.saturating_add(offset)).max(0) as f64;
            let end = end.max(start + 10.0);
            if end < view_start || start > view_end {
                continue;
            }
            let x0 = x_for_time(start.max(view_start));
            let x1 = x_for_time(end.min(view_end)).max(x0 + 2.0);
            // Subtle band over the waveform
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x0, wave_rect.top()),
                    egui::pos2(x1, wave_rect.bottom()),
                ),
                0.0,
                Color32::from_rgba_unmultiplied(147, 51, 234, 18),
            );
            // Solid cue block in the subtitle lane
            let block = egui::Rect::from_min_max(
                egui::pos2(x0, lane_rect.top() + 4.0),
                egui::pos2(x1, lane_rect.bottom() - 4.0),
            );
            lane_painter.rect_filled(
                block,
                3.0,
                Color32::from_rgba_unmultiplied(147, 51, 234, 110),
            );
            lane_painter.rect_stroke(
                block,
                3.0,
                Stroke::new(1.0, Color32::from_rgb(167, 139, 250)),
                StrokeKind::Inside,
            );
            if block.width() > 36.0 {
                let snippet: String = cue
                    .text
                    .replace(['\n', '\r'], " ")
                    .chars()
                    .take(((block.width() / 6.5) as usize).max(1))
                    .collect();
                if !snippet.trim().is_empty() {
                    lane_painter.text(
                        egui::pos2(block.left() + 4.0, block.center().y),
                        Align2::LEFT_CENTER,
                        snippet,
                        FontId::proportional(9.5),
                        Color32::from_rgb(233, 213, 255),
                    );
                }
            }
        }
    }

    // Cursor / playhead ----------------------------------------------------
    let cursor = state.sync_cursor_ms as f64;
    if cursor >= view_start && cursor <= view_start + view_span {
        let x = x_for_time(cursor);
        let cursor_color = Color32::from_rgb(245, 158, 11);
        painter.line_segment(
            [
                egui::pos2(x, rect.top() + RULER_H),
                egui::pos2(x, rect.bottom()),
            ],
            Stroke::new(1.5, cursor_color),
        );
        painter.circle_filled(egui::pos2(x, rect.top() + RULER_H), 3.5, cursor_color);
    }

    // Lane label + interaction hint ---------------------------------------
    painter.with_clip_rect(lane_rect).text(
        egui::pos2(rect.left() + 4.0, lane_rect.top() + 2.0),
        Align2::LEFT_TOP,
        "SUBS",
        FontId::monospace(8.5),
        Color32::from_rgba_unmultiplied(167, 139, 250, 170),
    );
    painter.text(
        egui::pos2(rect.right() - 5.0, rect.top() + RULER_H + 3.0),
        Align2::RIGHT_TOP,
        "arrastra pista SUBS o Shift+arrastra = offset · rueda = zoom · arrastra regla = pan",
        FontId::proportional(9.0),
        Color32::from_rgba_unmultiplied(148, 163, 184, 130),
    );

    response.on_hover_cursor(egui::CursorIcon::Grab);
    let _ = time_for_x;
}

fn format_hms_comma(ms: i64) -> String {
    let ms = ms.max(0) as u64;
    let hours = ms / 3_600_000;
    let minutes = (ms % 3_600_000) / 60_000;
    let seconds = (ms % 60_000) / 1000;
    let millis = ms % 1000;
    format!("{hours:02}:{minutes:02}:{seconds:02},{millis:03}")
}

fn format_ruler_tick(t_ms: i64, step_ms: f64) -> String {
    let ms = t_ms.max(0) as u64;
    let hours = ms / 3_600_000;
    let minutes = (ms % 3_600_000) / 60_000;
    let seconds = (ms % 60_000) / 1000;
    let millis = ms % 1000;
    if step_ms < 1000.0 {
        format!("{minutes:02}:{seconds:02}.{millis:03}")
    } else if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}
