use crate::state::{AppState, JellyfinOperation};
use crate::ui::{
    ACCENT_VIOLET, BG_CARD, BORDER_SUBTLE, COLOR_ERR, COLOR_INFO, COLOR_OK, COLOR_WARN, TEXT_MUTED,
};
use eframe::egui::{self, Color32, RichText, Stroke};
use muxdesk_core::{
    ClipPreset, discord_bitrates, format_bytes, format_duration, format_timecode, parse_timecode,
};

pub fn show_clips_tab(ui: &mut egui::Ui, state: &mut AppState) {
    egui::ScrollArea::vertical().show(ui, |ui| {
        let Some((file_name, duration_ms)) = state
            .active_entry()
            .map(|e| (e.media.file_name.clone(), e.media.duration_ms))
        else {
            ui.vertical_centered(|ui| {
                ui.add_space(30.0);
                ui.label(
                    RichText::new("Selecciona un vídeo para recortar clips.").color(TEXT_MUTED),
                );
            });
            return;
        };

        // Tab header
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("✂ Clips").size(15.0).strong());
            ui.label(
                RichText::new(format!("· {file_name}"))
                    .size(12.0)
                    .color(TEXT_MUTED),
            );
            if let Some(dur) = duration_ms {
                ui.label(
                    RichText::new(format!("· {}", format_duration(Some(dur))))
                        .size(12.0)
                        .color(TEXT_MUTED),
                );
            }
        });
        ui.add_space(4.0);

        // Default I/O markers for the active file if empty
        if state.clip_in_text.trim().is_empty() && state.clip_out_text.trim().is_empty() {
            state.clip_in_ms = Some(0);
            state.clip_in_text = format_timecode(0);
            if let Some(dur) = duration_ms {
                state.clip_out_ms = Some(dur);
                state.clip_out_text = format_timecode(dur);
            }
        }

        let mut in_changed = false;
        let mut out_changed = false;
        egui::Frame::new()
            .fill(BG_CARD)
            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
            .corner_radius(8.0)
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("I (inicio):").color(TEXT_MUTED).size(12.0));
                    in_changed = ui
                        .add(
                            egui::TextEdit::singleline(&mut state.clip_in_text)
                                .hint_text("00:00:00.000")
                                .desired_width(120.0),
                        )
                        .changed();
                    ui.label(RichText::new("O (fin):").color(TEXT_MUTED).size(12.0));
                    out_changed = ui
                        .add(
                            egui::TextEdit::singleline(&mut state.clip_out_text)
                                .hint_text("00:00:00.000")
                                .desired_width(120.0),
                        )
                        .changed();
                });
                if in_changed {
                    state.clip_in_ms = parse_timecode(&state.clip_in_text).ok();
                }
                if out_changed {
                    state.clip_out_ms = parse_timecode(&state.clip_out_text).ok();
                }

                let range = state.parse_clip_range();
                match &range {
                    Ok((start, end)) => {
                        let clip_ms = end - start;
                        ui.label(
                            RichText::new(format!(
                                "Duración del clip: {} ({:.2} s)  ·  {} → {}",
                                format_duration(Some(clip_ms)),
                                clip_ms as f64 / 1000.0,
                                format_timecode(*start),
                                format_timecode(*end)
                            ))
                            .size(12.0)
                            .color(COLOR_OK),
                        );
                    }
                    Err(err) => {
                        ui.label(
                            RichText::new(format!("⚠ {err}")).size(12.0).color(COLOR_WARN),
                        );
                    }
                }

                // Audio track selector
                let audio_labels: Vec<String> = state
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
                                format!("a:{} {}{title}", i, a.short_label())
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if !audio_labels.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Audio:").color(TEXT_MUTED).size(12.0));
                        let current_selection = state
                            .clip_audio_idx
                            .map(|i| i as usize + 1)
                            .unwrap_or(0)
                            .min(audio_labels.len());
                        let selected_text = if current_selection == 0 {
                            "Automática (primera)".to_string()
                        } else {
                            audio_labels[current_selection - 1].clone()
                        };
                        let mut chosen = current_selection;
                        egui::ComboBox::from_id_salt("muxdesk_clip_audio_combo")
                            .selected_text(selected_text)
                            .width(230.0)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut chosen, 0, "Automática (primera)");
                                for (i, label) in audio_labels.iter().enumerate() {
                                    ui.selectable_value(&mut chosen, i + 1, label);
                                }
                            });
                        if chosen != current_selection {
                            state.clip_audio_idx = if chosen == 0 {
                                None
                            } else {
                                Some((chosen - 1) as u32)
                            };
                        }
                    });
                }
            });

        ui.add_space(8.0);

        // Preset cards
        ui.label(RichText::new("Preset de exportación").strong().size(13.0));
        ui.add_space(2.0);
        let presets: [(ClipPreset, &str, &str); 4] = [
            (
                ClipPreset::LosslessCopy,
                "Lossless (-c copy)",
                "Copia directa de vídeo/audio/subs sin recodificar.",
            ),
            (
                ClipPreset::Discord10Mb,
                "Discord <10 MB",
                "H.264 + AAC autoajustado para caber bajo 10 MB.",
            ),
            (
                ClipPreset::Shorts9x16,
                "Shorts 9:16",
                "1080×1920 vertical con crop/scale + faststart.",
            ),
            (
                ClipPreset::H264VaapiSafe,
                "H.264 VAAPI safe",
                "8-bit yuv420p compatible; VAAPI si hay GPU, si no libx264.",
            ),
        ];
        let selected = state.clip_preset;
        let mut chosen = selected;
        egui::Grid::new("muxdesk_clip_presets_grid")
            .num_columns(2)
            .spacing([8.0, 8.0])
            .show(ui, |ui| {
                for (idx, (preset, title, desc)) in presets.iter().enumerate() {
                    let is_sel = selected == *preset;
                    egui::Frame::new()
                        .fill(if is_sel {
                            Color32::from_rgb(48, 32, 78)
                        } else {
                            BG_CARD
                        })
                        .stroke(Stroke::new(
                            1.0,
                            if is_sel { ACCENT_VIOLET } else { BORDER_SUBTLE },
                        ))
                        .corner_radius(8.0)
                        .inner_margin(8.0)
                        .show(ui, |ui| {
                            ui.set_width(184.0);
                            if ui
                                .selectable_label(
                                    is_sel,
                                    RichText::new(*title).strong().size(12.0),
                                )
                                .clicked()
                            {
                                chosen = *preset;
                            }
                            ui.label(RichText::new(*desc).size(10.5).color(TEXT_MUTED));
                        });
                    if idx % 2 == 1 {
                        ui.end_row();
                    }
                }
            });
        if chosen != selected {
            state.clip_preset = chosen;
            state.on_clip_preset_changed();
        }
        if state.clip_preset == ClipPreset::Discord10Mb {
            if let Ok((start, end)) = state.parse_clip_range() {
                let (vkbps, akbps) = discord_bitrates(end - start);
                ui.label(
                    RichText::new(format!(
                        "Bitrates estimados Discord: ≈ {vkbps} kbps vídeo + {akbps} kbps audio (objetivo <10 MB)."
                    ))
                    .size(11.5)
                    .color(COLOR_INFO),
                );
            } else {
                ui.label(
                    RichText::new("Indica un rango I/O válido para calcular el bitrate Discord.")
                        .size(11.5)
                        .color(TEXT_MUTED),
                );
            }
        }

        ui.add_space(8.0);

        // Output path
        ui.label(RichText::new("Archivo de salida").strong().size(13.0));
        ui.horizontal(|ui| {
            let edit_width = (ui.available_width() - 62.0).max(140.0);
            let resp = ui.add(
                egui::TextEdit::singleline(&mut state.clip_output_path)
                    .desired_width(edit_width)
                    .hint_text("Ruta del clip de salida…"),
            );
            if resp.changed() {
                state.clip_output_auto = false;
            }
            if ui
                .small_button("Auto")
                .on_hover_text("Regenerar ruta sugerida <stem>_clip_<preset>.<ext>")
                .clicked()
            {
                state.clip_output_auto = true;
                state.update_clip_output_suggestion();
            }
        });
        if state.clip_output_auto {
            ui.label(
                RichText::new("Ruta sugerida automáticamente (editable).")
                    .size(11.0)
                    .color(TEXT_MUTED),
            );
        }

        ui.add_space(8.0);

        // Export / progress / cancel
        let ffmpeg_ok = state
            .tools
            .as_ref()
            .is_some_and(|t| t.ffmpeg.available);
        let range_ok = state.parse_clip_range().is_ok();
        let output_ok = !state.clip_output_path.trim().is_empty();

        if state.clip_exporting {
            ui.add(
                egui::ProgressBar::new(state.clip_progress.clamp(0.0, 1.0))
                    .text(if state.clip_stage.is_empty() {
                        "Exportando clip…"
                    } else {
                        state.clip_stage.as_str()
                    })
                    .animate(true),
            );
            ui.add_space(4.0);
            if ui
                .button(RichText::new("⏹ Cancelar exportación").color(COLOR_ERR))
                .clicked()
            {
                state.cancel_clip_export();
            }
        } else {
            let can_export = range_ok && output_ok && ffmpeg_ok;
            let btn = egui::Button::new(
                RichText::new(format!(
                    "✂ Exportar clip ({})",
                    state.clip_preset.label()
                ))
                .strong()
                .color(Color32::WHITE),
            )
            .fill(if can_export {
                ACCENT_VIOLET
            } else {
                Color32::from_rgb(60, 64, 78)
            });
            let resp = ui.add_enabled(can_export, btn);
            if !can_export {
                let reason = if !ffmpeg_ok {
                    "ffmpeg no está instalado."
                } else if !range_ok {
                    "Rango I/O inválido."
                } else {
                    "Indica una ruta de salida."
                };
                resp.on_disabled_hover_text(reason);
            } else if resp.clicked() {
                state.start_clip_export();
            }
        }

        // Result card
        if let Some(outcome) = state.clip_last_outcome.clone() {
            ui.add_space(8.0);
            let (badge, color) = if outcome.succeeded {
                ("✓", COLOR_OK)
            } else if outcome.cancelled {
                ("⏹", COLOR_WARN)
            } else {
                ("✗", COLOR_ERR)
            };
            egui::Frame::new()
                .fill(BG_CARD)
                .stroke(Stroke::new(1.0, color))
                .corner_radius(8.0)
                .inner_margin(8.0)
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{badge} {} · {} [{}]",
                                outcome.output_path.display(),
                                outcome.preset.label(),
                                if outcome.succeeded { "OK" } else if outcome.cancelled { "Cancelado" } else { "Error" }
                            ))
                            .strong()
                            .size(12.0)
                            .color(color),
                        );
                    });
                    if outcome.succeeded {
                        ui.label(
                            RichText::new(format!(
                                "Tamaño: {} · Duración: {} ({:.2} s)",
                                format_bytes(outcome.size_bytes),
                                format_duration(Some(outcome.duration_ms)),
                                outcome.duration_ms as f64 / 1000.0
                            ))
                            .size(12.0)
                            .color(TEXT_MUTED),
                        );
                    }
                    if let Some(err) = &outcome.error {
                        ui.label(RichText::new(err).color(COLOR_ERR).size(11.5));
                    }
                    if !outcome.command_preview.is_empty() {
                        ui.label(
                            RichText::new(&outcome.command_preview)
                                .monospace()
                                .size(10.0)
                                .color(COLOR_INFO),
                        );
                    }
                    if !outcome.log.is_empty() {
                        egui::ScrollArea::vertical()
                            .id_salt("muxdesk_clip_log")
                            .max_height(90.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(&outcome.log)
                                        .monospace()
                                        .size(10.0)
                                        .color(TEXT_MUTED),
                                );
                            });
                    }
                });
        }

        ui.add_space(10.0);
        ui.separator();

        // Jellyfin library refresh hook
        let mut save_clicked = false;
        let mut test_clicked = false;
        let mut refresh_clicked = false;
        egui::CollapsingHeader::new("🌐 Jellyfin Library Refresh")
            .default_open(state.jellyfin.enabled || state.jellyfin_status.is_some())
            .show(ui, |ui| {
                ui.checkbox(
                    &mut state.jellyfin.enabled,
                    "Activar hook al terminar lote",
                )
                .on_hover_text(
                    "Tras un lote de remux correcto, envía automáticamente el refresco a Jellyfin",
                );
                ui.add_space(4.0);

                egui::Grid::new("muxdesk_jellyfin_grid")
                    .num_columns(2)
                    .spacing([8.0, 6.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("URL:").color(TEXT_MUTED).size(12.0));
                        ui.add(
                            egui::TextEdit::singleline(&mut state.jellyfin.base_url)
                                .hint_text("http://192.168.1.10:8096")
                                .desired_width(260.0),
                        );
                        ui.end_row();

                        ui.label(RichText::new("API Key:").color(TEXT_MUTED).size(12.0));
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut state.jellyfin.api_key)
                                    .password(!state.jellyfin_api_key_visible)
                                    .hint_text("API key de Jellyfin")
                                    .desired_width(220.0),
                            );
                            ui.checkbox(
                                &mut state.jellyfin_api_key_visible,
                                RichText::new("Mostrar").size(11.0),
                            );
                        });
                        ui.end_row();

                        ui.label(
                            RichText::new("Library ID (opcional):")
                                .color(TEXT_MUTED)
                                .size(12.0),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut state.jellyfin_library_id_text)
                                .hint_text("Vacío = refrescar toda la biblioteca")
                                .desired_width(260.0),
                        );
                        ui.end_row();
                    });

                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.button("💾 Guardar").clicked() {
                        save_clicked = true;
                    }
                    let busy = state.jellyfin_busy;
                    let test_resp = ui.add_enabled(!busy, egui::Button::new("🔌 Probar conexión"));
                    if busy
                        && state.jellyfin_op_in_flight == Some(JellyfinOperation::Test)
                    {
                        test_resp.on_disabled_hover_text("Probando conexión…");
                    } else if test_resp.clicked() {
                        test_clicked = true;
                    }
                    let refresh_resp =
                        ui.add_enabled(!busy, egui::Button::new("🔄 Refrescar ahora"));
                    if busy
                        && state.jellyfin_op_in_flight == Some(JellyfinOperation::Refresh)
                    {
                        refresh_resp.on_disabled_hover_text("Refresco en curso…");
                    } else if refresh_resp.clicked() {
                        refresh_clicked = true;
                    }
                    if state.jellyfin_busy {
                        ui.spinner();
                    }
                });

                if let Some((status, is_err)) = state.jellyfin_status.clone() {
                    ui.label(
                        RichText::new(status)
                            .size(11.5)
                            .color(if is_err { COLOR_ERR } else { COLOR_OK }),
                    );
                }
                ui.label(
                    RichText::new(
                        "La API key se guarda en la configuración local de muxdesk (jellyfin.toml).",
                    )
                    .size(10.5)
                    .color(TEXT_MUTED),
                );
            });

        if save_clicked {
            state.save_jellyfin_from_ui();
        }
        if test_clicked {
            state.start_jellyfin_test();
        }
        if refresh_clicked {
            state.start_jellyfin_refresh();
        }
    });
}
