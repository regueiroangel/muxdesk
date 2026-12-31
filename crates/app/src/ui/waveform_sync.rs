use crate::state::{AppState, SubtitleTarget, SyncDragMode};
use crate::ui::muted_note;
use eframe::egui::{self, Align2, Color32, FontId, RichText, Stroke, StrokeKind};
use muxdesk_core::format_duration;
use muxdesk_core::{tr, ts};
use std::sync::atomic::Ordering;
use tokito_ui::Tokens;
use tokito_ui::components::{
    ActionSize, ActionVariant, BannerActions, BannerKind, Button, Control, FieldSize, InputOptions,
    PickerSize, Progress, Select, TooltipExt, action_banner_with, input, list_row,
};
use tokito_ui::icons::ph;

const CANVAS_HEIGHT: f32 = 158.0;
const RULER_H: f32 = 18.0;
const LANE_H: f32 = 28.0;

fn set_offset(state: &mut AppState, value: i64) {
    state.sync_offset_ms = value;
    state.sync_offset_text = value.to_string();
    state.sync_auto_proposal = None;
}

pub fn draw_audio_selector(ui: &mut egui::Ui, state: &mut AppState, width: f32) {
    let t = tokito_ui::theme::tokens(ui.ctx());
    let labels: Vec<String> = match state.active_entry() {
        Some(entry) => entry
            .media
            .audio_tracks
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let title = a
                    .title
                    .as_deref()
                    .map(|t| format!(", {t}"))
                    .unwrap_or_default();
                format!(
                    "{}. {} {}{title}",
                    i + 1,
                    muxdesk_core::language_name(&a.language),
                    a.codec.to_ascii_uppercase()
                )
            })
            .collect(),
        None => Vec::new(),
    };
    if labels.is_empty() {
        muted_note(ui, &t, ts!("Sin pistas de audio", "No audio tracks"));
        return;
    }
    let current_idx = (state.sync_audio_stream_index as usize).min(labels.len().saturating_sub(1));
    let mut chosen = Some(current_idx);
    let resp = Select::new("muxdesk_audio_stream_combo", &mut chosen)
        .label("Audio")
        .size(PickerSize::Sm)
        .width(width)
        .show(ui, &t, |s| {
            for (i, label) in labels.iter().enumerate() {
                let _ = s.option(i, label);
            }
        });
    if resp.changed
        && let Some(idx) = chosen
        && idx != current_idx
    {
        state.set_sync_audio_index(idx as u32);
    }
}

pub fn draw_subtitle_selector(ui: &mut egui::Ui, state: &mut AppState, width: f32) {
    let t = tokito_ui::theme::tokens(ui.ctx());
    let mut labels: Vec<String> = Vec::new();
    let mut targets: Vec<SubtitleTarget> = Vec::new();
    if let Some(entry) = state.active_entry() {
        for s in &entry.media.subtitle_tracks {
            let title = s
                .title
                .as_deref()
                .map(|t| format!(", {t}"))
                .unwrap_or_default();
            let bitmap = if s.is_bitmap {
                ts!(" (de imagen)", " (image-based)")
            } else {
                ""
            };
            labels.push(format!(
                "{}. {}{bitmap}{title}",
                s.stream_index + 1,
                muxdesk_core::language_name(&s.language)
            ));
            targets.push(SubtitleTarget::Internal {
                sub_index: s.stream_index,
            });
        }
        for ext in &entry.media.external_subtitles {
            labels.push(tr!(
                "{}, en {}",
                "{}, in {}",
                muxdesk_core::language_name(&ext.detected_language),
                ext.file_name
            ));
            targets.push(SubtitleTarget::External {
                path: ext.path.clone(),
            });
        }
    }
    if labels.is_empty() {
        muted_note(
            ui,
            &t,
            ts!(
                "Sin subtítulos internos ni externos emparejados",
                "No internal or matching external subtitles"
            ),
        );
        return;
    }
    let mut selected = state.sync_target.clone();
    let resp = Select::new("muxdesk_subtitle_target_combo", &mut selected)
        .label(ts!("Subtítulo", "Subtitle"))
        .placeholder(ts!("Selecciona subtítulo…", "Choose a subtitle…"))
        .size(PickerSize::Sm)
        .width(width)
        .show(ui, &t, |s| {
            for (i, label) in labels.iter().enumerate() {
                let _ = s.option(targets[i].clone(), label);
            }
        });
    if resp.changed
        && let Some(target) = selected
        && Some(&target) != state.sync_target.as_ref()
    {
        state.set_sync_target(Some(target));
    }
}

pub fn show_sync_panel(ui: &mut egui::Ui, state: &mut AppState) {
    state.ensure_sync_data();
    let t = tokito_ui::theme::tokens(ui.ctx());

    let Some(file_name) = state.active_entry().map(|e| e.media.file_name.clone()) else {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new(ts!(
                    "Selecciona un vídeo para sincronizar sus subtítulos.",
                    "Select a video to sync its subtitles."
                ))
                .color(t.colors.muted_foreground),
            );
        });
        return;
    };

    let duration = state.active_entry().and_then(|e| e.media.duration_ms);
    crate::ui::control_row(ui, t.sizes.control_sm, false, |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add(
            egui::Label::new(
                RichText::new(ts!("Sincronizar subtítulos", "Sync subtitles"))
                    .size(t.typography.subtitle)
                    .color(t.colors.foreground),
            )
            .extend(),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let close = Button::icon(ph::X)
                .variant(ActionVariant::Ghost)
                .size(ActionSize::Sm)
                .name(ts!("Ocultar panel", "Hide panel"))
                .show(ui, &t)
                .tooltip(
                    &t,
                    ts!("Ocultar panel (Ctrl+Shift+S)", "Hide panel (Ctrl+Shift+S)"),
                );
            if close.clicked() {
                state.show_sync_panel = false;
            }
            if Button::new(ts!("Reintentar", "Retry"))
                .variant(ActionVariant::Ghost)
                .size(ActionSize::Sm)
                .leading_icon(ph::ARROWS_CLOCKWISE)
                .show(ui, &t)
                .tooltip(
                    &t,
                    ts!(
                        "Reintentar carga de forma de onda y subtítulo",
                        "Retry loading the waveform and the subtitle"
                    ),
                )
                .clicked()
            {
                state.retry_sync_loads();
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let detail = match duration {
                    Some(ms) => format!("{file_name} · {}", format_duration(Some(ms))),
                    None => file_name.clone(),
                };
                ui.add(
                    egui::Label::new(
                        RichText::new(detail)
                            .size(t.typography.small)
                            .color(t.colors.muted_foreground),
                    )
                    .truncate(),
                );
            });
        });
    });
    ui.add_space(4.0);

    crate::ui::control_row(ui, t.sizes.control_sm, true, |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(
            RichText::new("Audio")
                .size(t.typography.small)
                .color(t.colors.subtle_foreground),
        );
        draw_audio_selector(ui, state, 230.0);
        ui.add_space(6.0);
        ui.label(
            RichText::new(ts!("Subtítulo", "Subtitle"))
                .size(t.typography.small)
                .color(t.colors.subtle_foreground),
        );
        draw_subtitle_selector(ui, state, 290.0);
    });

    if let Some(key) = state.waveform_loading_key.clone() {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let pct = (state.waveform_progress * 100.0).round();
            ui.allocate_ui_with_layout(
                egui::vec2(220.0, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    let _ = Progress::determinate(state.waveform_progress.clamp(0.0, 1.0))
                        .label(ts!("Cálculo de forma de onda", "Waveform computation"))
                        .show(ui, &t);
                },
            );
            ui.label(
                RichText::new(tr!("Forma de onda {pct:.0}%", "Waveform {pct:.0}%"))
                    .size(t.typography.small)
                    .color(t.colors.muted_foreground),
            );
            if Button::new(ts!("Cancelar", "Cancel"))
                .variant(ActionVariant::Ghost)
                .size(ActionSize::Sm)
                .show(ui, &t)
                .clicked()
            {
                if let Some(cancel) = &state.waveform_cancel {
                    cancel.store(true, Ordering::Relaxed);
                }
                state.waveform_loading_key = None;
                state.waveform_cancel = None;
                state.waveform_error = Some(
                    ts!(
                        "Cálculo de forma de onda cancelado.",
                        "Waveform computation cancelled."
                    )
                    .to_string(),
                );
                state.waveform_failed_key = Some(key);
            }
        });
    }
    if state.sync_doc_loading_key.is_some() {
        ui.label(
            RichText::new(ts!("Cargando subtítulo…", "Loading subtitle…"))
                .size(t.typography.small)
                .color(t.colors.muted_foreground),
        );
    }
    if let Some(err) = state.waveform_error.clone() {
        ui.add(
            egui::Label::new(
                RichText::new(tr!("Forma de onda: {err}", "Waveform: {err}"))
                    .size(t.typography.small)
                    .color(t.colors.destructive),
            )
            .wrap(),
        );
    }
    if let Some(err) = state.sync_doc_error.clone() {
        ui.add(
            egui::Label::new(
                RichText::new(tr!("Subtítulo: {err}", "Subtitle: {err}"))
                    .size(t.typography.small)
                    .color(t.colors.destructive),
            )
            .wrap(),
        );
    }

    // Interaction hint lives off the waveform itself.
    muted_note(
        ui,
        &t,
        ts!(
            "Arrastra la franja de subtítulos hasta que coincida con las voces. Rueda para zoom, arrastra la onda para moverte.",
            "Drag the subtitle strip until it lines up with the voices. Scroll to zoom, drag the waveform to move around."
        ),
    );
    ui.add_space(2.0);

    draw_waveform_canvas(ui, state, &t);
    ui.add_space(6.0);

    // One wrapping row: offset, fine nudges, auto-align and primary save.
    let total_ms = state.sync_total_ms() as f64;
    let min_span = 500.0_f64.min(total_ms.max(1.0));
    let max_span = total_ms.max(1000.0);
    let mut offset_changed = false;
    let mut new_offset: Option<i64> = None;
    crate::ui::control_row(ui, t.sizes.control_sm, true, |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(
            RichText::new(ts!("Desplazamiento", "Offset"))
                .size(t.typography.small)
                .color(t.colors.subtle_foreground),
        );
        let off_resp = input(
            ui,
            &t,
            InputOptions::new(
                Control::new(
                    egui::Id::unique("sync_offset_field"),
                    ts!("Desplazamiento en milisegundos", "Offset in milliseconds"),
                )
                .size(FieldSize::Small)
                .width(92.0),
            )
            .suffix(" ms")
            .hint("0"),
            &mut state.sync_offset_text,
        );
        if off_resp.changed()
            && let Ok(v) = state.sync_offset_text.trim().parse::<i64>()
        {
            new_offset = Some(v.clamp(-3_600_000, 3_600_000));
        }
        for delta in [-500_i64, -50_i64, 50_i64, 500_i64] {
            let label = format!("{}{} ms", if delta > 0 { "+" } else { "" }, delta);
            if Button::new(&label)
                .variant(ActionVariant::Secondary)
                .size(ActionSize::Sm)
                .show(ui, &t)
                .clicked()
            {
                new_offset = Some(
                    state
                        .sync_offset_ms
                        .saturating_add(delta)
                        .clamp(-3_600_000, 3_600_000),
                );
            }
        }
        if Button::new(ts!("Restablecer", "Reset"))
            .variant(ActionVariant::Ghost)
            .size(ActionSize::Sm)
            .show(ui, &t)
            .tooltip(&t, ts!("Desplazamiento 0 ms", "Offset 0 ms"))
            .clicked()
        {
            new_offset = Some(0);
        }

        ui.add_space(4.0);

        // Zoom control stays available without taking focus from the offset row.
        let current_span = state.sync_view_span_ms.clamp(min_span, max_span);
        let max_zoom = (total_ms / min_span).max(1.0);
        let mut zoom = (total_ms / current_span).clamp(1.0, max_zoom);
        let _ = ui
            .add(
                egui::Slider::new(&mut zoom, 1.0..=max_zoom)
                    .logarithmic(true)
                    .show_value(false),
            )
            .tooltip(
                &t,
                ts!(
                    "Zoom de la línea de tiempo (o rueda del ratón sobre la onda)",
                    "Timeline zoom (or scroll over the waveform)"
                ),
            );
        let center = state.sync_view_start_ms + current_span * 0.5;
        let new_span = (total_ms / zoom.max(1.0)).clamp(min_span, max_span);
        if (new_span - current_span).abs() > 0.5 {
            let new_start = (center - new_span * 0.5).clamp(0.0, (total_ms - new_span).max(0.0));
            state.sync_view_span_ms = new_span;
            state.sync_view_start_ms = new_start;
        }
        ui.label(
            RichText::new(format!("{zoom:.1}×"))
                .monospace()
                .size(t.typography.small)
                .color(t.colors.muted_foreground),
        );

        ui.add_space(4.0);

        let can_auto = !state.sync_auto_running
            && !state.sync_apply_running
            && state.sync_doc.is_some()
            && state.waveform.is_some();
        let auto_btn = Button::new(if state.sync_auto_running {
            ts!("Alineando…", "Aligning…")
        } else {
            ts!("Alinear automáticamente", "Align automatically")
        })
        .variant(ActionVariant::Secondary)
        .size(ActionSize::Sm)
        .leading_icon(ph::MAGIC_WAND)
        .disabled(!can_auto)
        .show(ui, &t);
        if !can_auto {
            let _ = auto_btn.tooltip(
                &t,
                ts!(
                    "Requiere forma de onda y subtítulo cargados (y sin aplicar en curso)",
                    "Needs the waveform and a subtitle loaded (and nothing being applied)"
                ),
            );
        } else if auto_btn.clicked() {
            state.start_auto_align();
        }

        let can_apply = !state.sync_apply_running
            && !state.sync_auto_running
            && state.sync_doc.is_some()
            && state.sync_target.is_some()
            && state.sync_offset_ms != 0;
        let save_label = tr!(
            "Guardar desplazamiento de {:+} ms",
            "Save {:+} ms offset",
            state.sync_offset_ms
        );
        if state.sync_apply_running {
            ui.label(
                RichText::new(ts!("Aplicando desplazamiento…", "Applying offset…"))
                    .size(t.typography.small)
                    .color(t.colors.muted_foreground),
            );
        } else {
            let save_btn = Button::new(&save_label)
                .size(ActionSize::Sm)
                .leading_icon(ph::CHECK)
                .disabled(!can_apply)
                .show(ui, &t);
            if !can_apply {
                let _ = save_btn.tooltip(
                    &t,
                    ts!(
                        "Ajusta un desplazamiento distinto de 0 y espera a que cargue el subtítulo",
                        "Set an offset other than 0 and wait for the subtitle to load"
                    ),
                );
            } else if save_btn.clicked() {
                state.start_apply_sync_offset();
            }
        }
    });
    if let Some(value) = new_offset {
        set_offset(state, value);
        offset_changed = true;
    }
    if offset_changed {
        state.sync_auto_proposal = None;
    }
    if let Some(tools) = &state.tools
        && !tools.alass.available
    {
        muted_note(
            ui,
            &t,
            ts!(
                "La alineación automática es aproximada. Con alass instalado es más precisa.",
                "Automatic alignment is approximate. It is more accurate with alass installed."
            ),
        );
    }

    if let Some(proposal) = state.sync_auto_proposal.clone() {
        let body = tr!(
            "{:+} ms · Confianza {:.0}% · Método: {}{}",
            "{:+} ms · Confidence {:.0}% · Method: {}{}",
            proposal.offset_ms,
            proposal.confidence * 100.0,
            proposal.method,
            if proposal.notes.is_empty() {
                String::new()
            } else {
                format!("\n{}", proposal.notes)
            }
        );
        let mut actions = BannerActions::default();
        actions.primary = Some((ph::CHECK, ts!("Aceptar propuesta", "Accept proposal")));
        actions.secondary = Some(ts!("Descartar", "Discard"));
        let out = action_banner_with(
            ui,
            &t,
            BannerKind::Info,
            ph::MAGIC_WAND,
            ts!(
                "Propuesta de alineación automática",
                "Automatic alignment proposal"
            ),
            &body,
            actions,
        );
        if out.primary {
            let offset = proposal.offset_ms;
            state.sync_offset_ms = offset;
            state.sync_offset_text = offset.to_string();
            state.sync_auto_proposal = None;
            state.toast_message = Some((
                tr!(
                    "Propuesta aceptada: {offset:+} ms. Guarda el desplazamiento para aplicarla.",
                    "Proposal accepted: {offset:+} ms. Save the offset to apply it."
                ),
                false,
            ));
        } else if out.secondary {
            state.sync_auto_proposal = None;
        }
        ui.add_space(2.0);
    }
    if let Some(err) = state.sync_auto_error.clone() {
        ui.add(
            egui::Label::new(
                RichText::new(tr!("Auto-alineación: {err}", "Auto-align: {err}"))
                    .size(t.typography.small)
                    .color(t.colors.destructive),
            )
            .wrap(),
        );
    }
    if let Some((msg, is_err)) = state.sync_last_result.clone() {
        ui.add(
            egui::Label::new(
                RichText::new(msg)
                    .size(t.typography.small)
                    .color(if is_err {
                        t.colors.destructive
                    } else {
                        t.colors.subtle_foreground
                    }),
            )
            .wrap(),
        );
    }

    ui.add_space(6.0);

    let offset = state.sync_offset_ms;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(
            RichText::new(tr!(
                "Líneas cercanas, con {offset:+} ms ya aplicados",
                "Nearby lines, with {offset:+} ms applied"
            ))
            .size(t.typography.small)
            .color(t.colors.foreground),
        );
    });
    if state.sync_doc.is_none() {
        muted_note(
            ui,
            &t,
            ts!(
                "Cargando o sin subtítulos disponibles…",
                "Loading, or no subtitles available…"
            ),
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
                muted_note(
                    ui,
                    &t,
                    ts!(
                        "No hay líneas de subtítulo cercanas.",
                        "No nearby subtitle lines."
                    ),
                );
                return;
            }
            for cue in &state.sync_near_cues {
                let active = cursor >= cue.start_ms && cursor <= cue.end_ms;
                let one_line = cue.text.replace(['\n', '\r'], " ");
                let text = format!(
                    "{} → {}  {}",
                    format_hms_comma(cue.start_ms),
                    format_hms_comma(cue.end_ms),
                    one_line
                );
                let job = egui::text::LayoutJob::simple(
                    text,
                    FontId::proportional(t.typography.small),
                    if active {
                        t.colors.foreground
                    } else {
                        t.colors.subtle_foreground
                    },
                    ui.available_width(),
                );
                let row = list_row(ui, &t, job, active);
                if row.clicked() {
                    seek_to = Some(cue.start_ms);
                }
            }
        });
    if let Some(t) = seek_to {
        state.sync_cursor_ms = t;
    }
}

fn draw_waveform_canvas(ui: &mut egui::Ui, state: &mut AppState, t: &Tokens) {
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
    tokito_ui::focus::ring(ui, &response);
    let painter = ui.painter_at(rect);

    let lane_rect =
        egui::Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - LANE_H), rect.max);
    let wave_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left(), rect.top() + RULER_H),
        egui::pos2(rect.right(), rect.bottom() - LANE_H),
    );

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
            // The wheel zooms here; do not also scroll the panel around it.
            ui.input_mut(|i| i.smooth_scroll_delta.y = 0.0);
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
                    let next = state
                        .sync_offset_ms
                        .saturating_add(rounded)
                        .clamp(-3_600_000, 3_600_000);
                    set_offset(state, next);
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

    // Background layers.
    painter.rect_filled(rect, t.radius.rounding_sm(), crate::ui::WELL);
    painter.rect_stroke(
        rect,
        t.radius.rounding_sm(),
        Stroke::new(t.sizes.stroke, t.colors.surface_edge()),
        StrokeKind::Inside,
    );

    painter.rect_filled(
        lane_rect,
        egui::CornerRadius {
            sw: 7,
            se: 7,
            ..Default::default()
        },
        t.colors.card,
    );
    painter.line_segment(
        [
            egui::pos2(rect.left(), rect.top() + RULER_H),
            egui::pos2(rect.right(), rect.top() + RULER_H),
        ],
        Stroke::new(t.sizes.stroke, t.colors.surface_edge()),
    );
    painter.line_segment(
        [
            egui::pos2(rect.left(), rect.bottom() - LANE_H),
            egui::pos2(rect.right(), rect.bottom() - LANE_H),
        ],
        Stroke::new(t.sizes.stroke, t.colors.surface_edge()),
    );

    // Time ruler ticks.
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
        let t_ms = i as f64 * step;
        if t_ms < view_start - 0.5 || t_ms > view_start + view_span + 0.5 {
            continue;
        }
        let x = x_for_time(t_ms);
        painter.line_segment(
            [
                egui::pos2(x, rect.top() + RULER_H),
                egui::pos2(x, rect.bottom()),
            ],
            Stroke::new(
                1.0,
                Color32::from_rgba_unmultiplied(
                    t.colors.muted_foreground.r(),
                    t.colors.muted_foreground.g(),
                    t.colors.muted_foreground.b(),
                    40,
                ),
            ),
        );
        painter.line_segment(
            [
                egui::pos2(x, rect.top() + RULER_H - 5.0),
                egui::pos2(x, rect.top() + RULER_H),
            ],
            Stroke::new(1.0, t.colors.border),
        );
        let label = format_ruler_tick(t_ms as i64, step);
        painter.text(
            egui::pos2(x + 3.0, rect.top() + 2.0),
            Align2::LEFT_TOP,
            label,
            FontId::monospace(9.5),
            t.colors.muted_foreground,
        );
    }

    // Waveform peaks.
    let center_y = wave_rect.center().y;
    let max_half = (wave_rect.height() * 0.47).max(10.0);
    painter.line_segment(
        [
            egui::pos2(wave_rect.left(), center_y),
            egui::pos2(wave_rect.right(), center_y),
        ],
        Stroke::new(1.0, t.colors.surface_edge()),
    );

    if let Some(waveform) = state.waveform.as_ref()
        && waveform.sample_rate_hz > 0
        && !waveform.peaks.is_empty()
    {
        let base_bin_ms = 1000.0 / waveform.sample_rate_hz as f64;
        let cols = rect.width().floor().max(1.0) as usize;
        let bins_per_col = (view_span / base_bin_ms) / cols as f64;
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
            let color = if peak > 0.72 {
                t.colors.violet.gamma_multiply(0.8)
            } else {
                t.colors.violet.gamma_multiply(0.55)
            };
            painter.line_segment(
                [egui::pos2(x, center_y - h), egui::pos2(x, center_y + h)],
                Stroke::new(1.0, color),
            );
        }
    } else {
        let msg = if state.waveform_loading_key.is_some() {
            ts!(
                "Calculando forma de onda en segundo plano…",
                "Computing the waveform in the background…"
            )
        } else {
            ts!("Sin forma de onda disponible", "No waveform available")
        };
        painter.text(
            wave_rect.center(),
            Align2::CENTER_CENTER,
            msg,
            FontId::proportional(12.0),
            t.colors.muted_foreground,
        );
    }

    // Subtitle cues: selection marks in the accent, over a neutral waveform.
    if let Some(doc) = state.sync_doc.as_ref() {
        let offset = state.sync_offset_ms;
        let view_end = view_start + view_span;
        let lane_painter = painter.with_clip_rect(lane_rect);
        let primary = t.colors.primary;
        for cue in &doc.cues {
            let start = (cue.start_ms.saturating_add(offset)).max(0) as f64;
            let end = (cue.end_ms.saturating_add(offset)).max(0) as f64;
            let end = end.max(start + 10.0);
            if end < view_start || start > view_end {
                continue;
            }
            let x0 = x_for_time(start.max(view_start));
            let x1 = x_for_time(end.min(view_end)).max(x0 + 2.0);
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x0, wave_rect.top()),
                    egui::pos2(x1, wave_rect.bottom()),
                ),
                0.0,
                Color32::from_rgba_unmultiplied(primary.r(), primary.g(), primary.b(), 34),
            );
            let block = egui::Rect::from_min_max(
                egui::pos2(x0, lane_rect.top() + 4.0),
                egui::pos2(x1, lane_rect.bottom() - 4.0),
            );
            lane_painter.rect_filled(
                block,
                3.0,
                Color32::from_rgba_unmultiplied(primary.r(), primary.g(), primary.b(), 110),
            );
            lane_painter.rect_stroke(block, 3.0, Stroke::new(1.0, primary), StrokeKind::Inside);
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
                        t.colors.foreground,
                    );
                }
            }
        }
    }

    let cursor = state.sync_cursor_ms as f64;
    if cursor >= view_start && cursor <= view_start + view_span {
        let x = x_for_time(cursor);
        let cursor_color = t.colors.foreground;
        painter.line_segment(
            [
                egui::pos2(x, rect.top() + RULER_H),
                egui::pos2(x, rect.bottom()),
            ],
            Stroke::new(1.5, cursor_color),
        );
        painter.circle_filled(egui::pos2(x, rect.top() + RULER_H), 3.5, cursor_color);
    }

    painter.with_clip_rect(lane_rect).text(
        egui::pos2(rect.left() + 4.0, lane_rect.top() + 2.0),
        Align2::LEFT_TOP,
        "",
        FontId::monospace(8.5),
        t.colors.muted_foreground,
    );

    response.on_hover_cursor(egui::CursorIcon::Grab);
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
