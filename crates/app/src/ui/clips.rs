use crate::state::{AppState, JellyfinOperation};
use crate::ui::{labeled_input, muted_note};
use eframe::egui::{self, RichText};
use muxdesk_core::{
    ClipPreset, discord_bitrates, format_bytes, format_duration, format_timecode, parse_timecode,
};
use muxdesk_core::{tr, ts};
use tokito_ui::components::{ActionVariant, Button, Collapsible, Progress, Select, TooltipExt};
use tokito_ui::icons::ph;

fn preset_description(preset: ClipPreset) -> &'static str {
    match preset {
        ClipPreset::LosslessCopy => ts!(
            "Copia directa de vídeo, audio y subtítulos sin recodificar.",
            "Straight copy of video, audio and subtitles, no re-encoding."
        ),
        ClipPreset::Discord10Mb => ts!(
            "H.264 + AAC ajustado para caber bajo 10 MB.",
            "H.264 + AAC sized to fit under 10 MB."
        ),
        ClipPreset::Shorts9x16 => ts!(
            "1080×1920 vertical con recorte y escalado + faststart.",
            "Vertical 1080×1920, cropped and scaled + faststart."
        ),
        ClipPreset::H264VaapiSafe => ts!(
            "8-bit yuv420p compatible; VAAPI si hay GPU, si no libx264.",
            "Compatible 8-bit yuv420p; VAAPI when there is a GPU, otherwise libx264."
        ),
    }
}

pub fn show_clips_tab(ui: &mut egui::Ui, state: &mut AppState) {
    let t = tokito_ui::theme::tokens(ui.ctx());
    egui::ScrollArea::vertical()
        .id_salt("muxdesk_clip_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let Some((file_name, duration_ms)) = state
                .active_entry()
                .map(|e| (e.media.file_name.clone(), e.media.duration_ms))
            else {
                ui.add_space(30.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(ts!("Selecciona un vídeo para recortar un clip.", "Select a video to cut a clip."))
                            .size(t.typography.body)
                            .color(t.colors.muted_foreground),
                    );
                });
                return;
            };

            ui.add(
                egui::Label::new(
                    RichText::new(&file_name)
                        .size(t.typography.subtitle)
                        .color(t.colors.foreground),
                )
                .wrap(),
            );
            ui.add_space(2.0);
            ui.add(
                egui::Label::new(
                    RichText::new(match duration_ms {
                        Some(dur) => tr!("Duración {}", "Length {}", format_duration(Some(dur))),
                        None => ts!("Duración desconocida", "Unknown length").to_string(),
                    })
                    .size(t.typography.small)
                    .color(t.colors.muted_foreground),
                )
                .wrap(),
            );
            ui.add_space(12.0);

            if state.clip_in_text.trim().is_empty() && state.clip_out_text.trim().is_empty() {
                state.clip_in_ms = Some(0);
                state.clip_in_text = format_timecode(0);
                if let Some(dur) = duration_ms {
                    state.clip_out_ms = Some(dur);
                    state.clip_out_text = format_timecode(dur);
                }
            }

            let field_w = ui.available_width().clamp(80.0, 520.0);
            if labeled_input(
                ui,
                &t,
                "clip_in_field",
                ts!("Inicio (I)", "Start (I)"),
                &mut state.clip_in_text,
                "00:00:00.000",
                field_w,
            )
            .changed()
            {
                state.clip_in_ms = parse_timecode(&state.clip_in_text).ok();
            }
            ui.add_space(6.0);
            if labeled_input(
                ui,
                &t,
                "clip_out_field",
                ts!("Fin (O)", "End (O)"),
                &mut state.clip_out_text,
                "00:00:00.000",
                field_w,
            )
            .changed()
            {
                state.clip_out_ms = parse_timecode(&state.clip_out_text).ok();
            }

            let range = state.parse_clip_range();
            match &range {
                Ok((start, end)) => {
                    let clip_ms = end - start;
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(tr!(
                                "El clip dura {} s.", "The clip lasts {} s.",
                                format!("{:.1}", clip_ms as f64 / 1000.0)
                                    .replace('.', ts!(",", "."))
                            ))
                            .size(t.typography.small)
                            .color(t.colors.subtle_foreground),
                        )
                        .wrap(),
                    );
                }
                Err(err) => {
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(err)
                                .size(t.typography.small)
                                .color(t.colors.destructive),
                        )
                        .wrap(),
                    );
                }
            }

            ui.add_space(10.0);

            // Audio track selector (single column).
            let audio_labels: Vec<(u32, String)> = state
                .active_entry()
                .map(|entry| {
                    entry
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
                            (i as u32, format!("a:{} {}{title}", i, a.short_label()))
                        })
                        .collect()
                })
                .unwrap_or_default();
            if !audio_labels.is_empty() {
                ui.label(
                    RichText::new("Audio")
                        .size(t.typography.small)
                        .color(t.colors.subtle_foreground),
                );
                let automatic = u32::MAX;
                let mut chosen = Some(state.clip_audio_idx.unwrap_or(automatic));
                let resp = Select::new("muxdesk_clip_audio", &mut chosen)
                    .label(ts!("Audio del clip", "Clip audio"))
                    .width(ui.available_width().clamp(120.0, 520.0))
                    .show(ui, &t, |s| {
                        let _ = s.option(automatic, ts!("Automática (primera)", "Automatic (first)"));
                        for (idx, label) in &audio_labels {
                            let _ = s.option(*idx, label);
                        }
                    });
                if resp.changed
                    && let Some(value) = chosen
                {
                    state.clip_audio_idx = if value == automatic { None } else { Some(value) };
                }
                ui.add_space(10.0);
            }

            // Export preset (single column select with description).
            let presets = [
                ClipPreset::LosslessCopy,
                ClipPreset::Discord10Mb,
                ClipPreset::Shorts9x16,
                ClipPreset::H264VaapiSafe,
            ];
            ui.label(
                RichText::new(ts!("Formato", "Format"))
                    .size(t.typography.small)
                    .color(t.colors.subtle_foreground),
            );
            let mut chosen = Some(state.clip_preset);
            let resp = Select::new("muxdesk_clip_preset", &mut chosen)
                .label(ts!("Formato", "Format"))
                .width(ui.available_width().clamp(120.0, 520.0))
                .show(ui, &t, |s| {
                    for preset in presets {
                        s.option_with(
                            preset,
                            tokito_ui::components::SelectOption::new(preset.label())
                                .description(preset_description(preset)),
                        );
                    }
                });
            if resp.changed
                && let Some(preset) = chosen
                && preset != state.clip_preset
            {
                state.clip_preset = preset;
                state.on_clip_preset_changed();
            }
            ui.add_space(3.0);
            ui.add(
                egui::Label::new(
                    RichText::new(preset_description(state.clip_preset))
                        .size(t.typography.small)
                        .color(t.colors.muted_foreground),
                )
                .wrap(),
            );
            if state.clip_preset == ClipPreset::Discord10Mb {
                ui.add_space(2.0);
                match state.parse_clip_range() {
                    Ok((start, end)) => {
                        let (vkbps, akbps) = discord_bitrates(end - start);
                        muted_note(
                            ui,
                            &t,
                            &tr!(
                                "Bitrates estimados: ≈ {vkbps} kbps vídeo + {akbps} kbps audio (objetivo <10 MB).", "Estimated bitrates: ≈ {vkbps} kbps video + {akbps} kbps audio (target <10 MB)."
                            ),
                        );
                    }
                    Err(_) => muted_note(
                        ui,
                        &t,
                        ts!("Indica un rango válido para calcular el bitrate Discord.", "Enter a valid range to compute the Discord bitrate."),
                    ),
                }
            }
            ui.add_space(10.0);

            // Output path in a single column.
            if labeled_input(
                ui,
                &t,
                "clip_output_field",
                ts!("Archivo de salida", "Output file"),
                &mut state.clip_output_path,
                ts!("Ruta del clip de salida…", "Output clip path…"),
                field_w,
            )
            .changed()
            {
                state.clip_output_auto = false;
            }
            ui.add_space(4.0);
            if Button::new(ts!("Volver a sugerir nombre", "Suggest a name again"))
                .variant(ActionVariant::Secondary)
                .leading_icon(ph::ARROWS_CLOCKWISE)
                .show(ui, &t)
                .tooltip(&t, ts!("Calcula otra vez la ruta a partir del vídeo y el formato", "Work out the path again from the video and the format"))
                .clicked()
            {
                state.clip_output_auto = true;
                state.update_clip_output_suggestion();
            }
            if state.clip_output_auto {
                muted_note(ui, &t, ts!("Nombre sugerido. Puedes cambiarlo.", "Suggested name. You can change it."));
            }
            ui.add_space(12.0);

            // Export / progress / cancel.
            let ffmpeg_ok = state
                .tools
                .as_ref()
                .is_some_and(|tools| tools.ffmpeg.available);
            let range_ok = state.parse_clip_range().is_ok();
            let output_ok = !state.clip_output_path.trim().is_empty();

            if state.clip_exporting {
                let _ = Progress::determinate(state.clip_progress.clamp(0.0, 1.0))
                    .label(ts!("Exportando clip", "Exporting clip"))
                    .show(ui, &t);
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(if state.clip_stage.is_empty() {
                            ts!("Exportando clip…", "Exporting clip…")
                        } else {
                            state.clip_stage.as_str()
                        })
                        .size(t.typography.small)
                        .color(t.colors.subtle_foreground),
                    )
                    .wrap(),
                );
                ui.add_space(4.0);
                if Button::new(ts!("Cancelar exportación", "Cancel export"))
                    .variant(ActionVariant::Secondary)
                    .leading_icon(ph::X)
                    .show(ui, &t)
                    .clicked()
                {
                    state.cancel_clip_export();
                }
            } else {
                let reason = if !ffmpeg_ok {
                    Some(ts!("ffmpeg no está instalado; necesario para exportar clips.", "ffmpeg is not installed; it is needed to export clips."))
                } else if let Some(reason) = state.mutation_blocked_reason() {
                    Some(reason)
                } else if !range_ok {
                    Some(ts!("El rango de inicio y fin no es válido.", "The start and end range is not valid."))
                } else if !output_ok {
                    Some(ts!("Indica una ruta de salida para el clip.", "Enter an output path for the clip."))
                } else {
                    None
                };
                let btn = Button::new(ts!("Exportar clip", "Export clip"))
                    .leading_icon(ph::SCISSORS)
                    .disabled(reason.is_some())
                    .show(ui, &t);
                if let Some(reason) = reason {
                    let _ = btn.tooltip(&t, reason);
                    muted_note(ui, &t, reason);
                } else if btn.clicked() {
                    state.start_clip_export();
                }
            }

            if let Some(outcome) = state.clip_last_outcome.clone() {
                ui.add_space(14.0);
                let _ = tokito_ui::components::Separator::new().show(ui, &t);
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    let (glyph, color) = if outcome.succeeded {
                        (ph::CHECK, t.colors.foreground)
                    } else if outcome.cancelled {
                        (ph::PAUSE, t.colors.muted_foreground)
                    } else {
                        (ph::X, t.colors.destructive)
                    };
                    ui.label(tokito_ui::icons::icon(glyph, t.sizes.icon_sm, color));
                    ui.add(
                        egui::Label::new(
                            RichText::new(if outcome.succeeded {
                                ts!("Clip exportado", "Clip exported")
                            } else if outcome.cancelled {
                                ts!("Exportación cancelada", "Export cancelled")
                            } else {
                                ts!("Error al exportar", "Export error")
                            })
                            .size(t.typography.label)
                            .color(color),
                        )
                        .wrap(),
                    );
                });
                ui.add_space(3.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(outcome.output_path.display().to_string())
                            .size(t.typography.small)
                            .color(t.colors.subtle_foreground),
                    )
                    .wrap(),
                );
                if outcome.succeeded {
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!(
                                "{} · {} ({:.2} s)",
                                format_bytes(outcome.size_bytes),
                                format_duration(Some(outcome.duration_ms)),
                                outcome.duration_ms as f64 / 1000.0
                            ))
                            .size(t.typography.small)
                            .color(t.colors.muted_foreground),
                        )
                        .wrap(),
                    );
                }
                if let Some(err) = &outcome.error {
                    ui.add(
                        egui::Label::new(
                            RichText::new(err)
                                .size(t.typography.small)
                                .color(t.colors.destructive),
                        )
                        .wrap(),
                    );
                }
                let _ = Collapsible::new(ui, "clip_log_collapsible").show(
                    ui,
                    &t,
                    ts!("Detalles técnicos", "Technical details"),
                    |ui| {
                        if !outcome.command_preview.is_empty() {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&outcome.command_preview)
                                        .monospace()
                                        .size(t.typography.small)
                                        .color(t.colors.subtle_foreground),
                                )
                                .wrap(),
                            );
                        }
                        if !outcome.log.is_empty() {
                            egui::ScrollArea::vertical()
                                .id_salt("muxdesk_clip_log")
                                .max_height(110.0)
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&outcome.log)
                                                .monospace()
                                                .size(t.typography.small)
                                                .color(t.colors.muted_foreground),
                                        )
                                        .wrap(),
                                    );
                                });
                        }
                    },
                );
            }
        });
}

pub fn show_jellyfin_dialog(ui: &mut egui::Ui, state: &mut AppState) {
    if !state.show_jellyfin_dialog {
        return;
    }
    let t = tokito_ui::theme::tokens(ui.ctx());
    let ctx = ui.ctx().clone();
    let mut open = state.show_jellyfin_dialog;
    let mut save_clicked = false;
    let mut test_clicked = false;
    let mut refresh_clicked = false;
    let _ = tokito_ui::components::Dialog::new("jellyfin_dialog", "Jellyfin")
        .description(ts!(
            "Refresca la biblioteca de Jellyfin al terminar un lote.",
            "Refreshes the Jellyfin library when a batch ends."
        ))
        .labels(crate::ui::dialog_labels())
        .open(&mut open)
        .show(&ctx, &t, |ui| {
            ui.set_width(ui.available_width());
            if tokito_ui::components::checkbox(
                ui,
                &t,
                &mut state.jellyfin_draft.enabled,
                ts!("Activar al terminar lote", "Run after each batch"),
                Some(ts!(
                    "Tras un lote correcto envía el refresco de la biblioteca.",
                    "Sends the library refresh after a successful batch."
                )),
            )
            .changed()
            {
                // The setting is saved explicitly by the Guardar button below.
            }
            ui.add_space(8.0);
            let w = ui.available_width().clamp(120.0, 360.0);
            labeled_input(
                ui,
                &t,
                "jellyfin_url",
                "URL",
                &mut state.jellyfin_draft.base_url,
                "http://192.168.1.10:8096",
                w,
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new("API Key")
                    .size(t.typography.small)
                    .color(t.colors.subtle_foreground),
            );
            if state.jellyfin_api_key_visible {
                let _ = tokito_ui::components::text_input(
                    ui,
                    &t,
                    "jellyfin_api_key_visible",
                    &mut state.jellyfin_draft.api_key,
                    ts!("API key de Jellyfin", "Jellyfin API key"),
                    w,
                );
            } else {
                let _ = tokito_ui::components::secret_input(
                    ui,
                    &t,
                    "jellyfin_api_key",
                    &mut state.jellyfin_draft.api_key,
                    ts!("API key de Jellyfin", "Jellyfin API key"),
                    w,
                );
            }
            let _ = tokito_ui::components::checkbox(
                ui,
                &t,
                &mut state.jellyfin_api_key_visible,
                ts!("Mostrar API key", "Show API key"),
                None,
            );
            ui.add_space(6.0);
            labeled_input(
                ui,
                &t,
                "jellyfin_library",
                ts!("Library ID (opcional)", "Library ID (optional)"),
                &mut state.jellyfin_draft_library_id,
                ts!(
                    "Vacío = refrescar toda la biblioteca",
                    "Empty = refresh the whole library"
                ),
                w,
            );
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if Button::new(ts!("Guardar", "Save"))
                    .leading_icon(ph::FLOPPY_DISK)
                    .show(ui, &t)
                    .clicked()
                {
                    save_clicked = true;
                }
                let busy = state.jellyfin_busy;
                let test = Button::new(ts!("Probar conexión", "Test connection"))
                    .variant(ActionVariant::Secondary)
                    .leading_icon(ph::PLUG)
                    .disabled(busy)
                    .show(ui, &t);
                if busy && state.jellyfin_op_in_flight == Some(JellyfinOperation::Test) {
                    let _ = test.tooltip(&t, ts!("Probando conexión…", "Testing connection…"));
                } else if test.clicked() {
                    test_clicked = true;
                }
                let refresh = Button::new(ts!("Refrescar ahora", "Refresh now"))
                    .variant(ActionVariant::Secondary)
                    .leading_icon(ph::ARROWS_CLOCKWISE)
                    .disabled(busy)
                    .show(ui, &t);
                if busy && state.jellyfin_op_in_flight == Some(JellyfinOperation::Refresh) {
                    let _ = refresh.tooltip(&t, ts!("Refresco en curso…", "Refreshing…"));
                } else if refresh.clicked() {
                    refresh_clicked = true;
                }
            });
            if let Some((status, is_err)) = state.jellyfin_status.clone() {
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(RichText::new(status).size(t.typography.small).color(
                        if is_err {
                            t.colors.destructive
                        } else {
                            t.colors.subtle_foreground
                        },
                    ))
                    .wrap(),
                );
            }
            ui.add_space(4.0);
            muted_note(
                ui,
                &t,
                ts!(
                    "La API key se guarda en la configuración local de muxdesk (jellyfin.toml).",
                    "The API key is stored in muxdesk's local settings (jellyfin.toml)."
                ),
            );
        });
    state.show_jellyfin_dialog = open;
    if save_clicked {
        state.save_jellyfin_draft();
    }
    if test_clicked {
        state.start_jellyfin_test();
    }
    if refresh_clicked {
        state.start_jellyfin_refresh();
    }
}
