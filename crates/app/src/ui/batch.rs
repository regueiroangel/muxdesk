use crate::state::AppState;
use crate::ui::{
    ACCENT_VIOLET, BG_CARD, BORDER_SUBTLE, COLOR_ERR, COLOR_INFO, COLOR_OK, COLOR_WARN, TEXT_MUTED,
};
use eframe::egui::{self, Color32, RichText, Stroke};
use muxdesk_core::DiffKind;

pub fn show_batch_editor(ui: &mut egui::Ui, state: &mut AppState) {
    state.recompute_dry_run_if_needed();

    egui::ScrollArea::vertical().show(ui, |ui| {
        // Rule load / save toolbar
        ui.horizontal(|ui| {
            ui.label(RichText::new("Regla de edición por lote").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Guardar TOML").clicked() {
                    state.save_rule_dialog();
                }
                if ui.small_button("Cargar TOML").clicked() {
                    state.start_load_rule_dialog();
                }
            });
        });

        ui.add_space(4.0);

        let mut edited = false;
        egui::Frame::new()
            .fill(BG_CARD)
            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
            .corner_radius(8.0)
            .inner_margin(10.0)
            .show(ui, |ui| {
                egui::Grid::new("batch_rule_grid")
                    .num_columns(2)
                    .spacing([8.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Audios a mantener:");
                        edited |= ui
                            .add(
                                egui::TextEdit::singleline(&mut state.rule_draft.keep_audio_csv)
                                    .hint_text("jpn, spa, glg")
                                    .desired_width(210.0),
                            )
                            .changed();
                        ui.end_row();

                        ui.label("Subs a mantener:");
                        edited |= ui
                            .add(
                                egui::TextEdit::singleline(&mut state.rule_draft.keep_subs_csv)
                                    .hint_text("spa, glg, eng")
                                    .desired_width(210.0),
                            )
                            .changed();
                        ui.end_row();

                        ui.label("Remapear idioma:");
                        ui.horizontal(|ui| {
                            edited |= ui
                                .add(
                                    egui::TextEdit::singleline(&mut state.rule_draft.remap_from)
                                        .hint_text("und")
                                        .desired_width(58.0),
                                )
                                .changed();
                            ui.label("→");
                            edited |= ui
                                .add(
                                    egui::TextEdit::singleline(&mut state.rule_draft.remap_to)
                                        .hint_text("glg")
                                        .desired_width(58.0),
                                )
                                .changed();
                        });
                        ui.end_row();

                        ui.label("Orden audios:");
                        edited |= ui
                            .add(
                                egui::TextEdit::singleline(&mut state.rule_draft.audio_order_csv)
                                    .hint_text("jpn, spa, glg")
                                    .desired_width(210.0),
                            )
                            .changed();
                        ui.end_row();

                        ui.label("Default audio / sub:");
                        ui.horizontal(|ui| {
                            edited |= ui
                                .add(
                                    egui::TextEdit::singleline(
                                        &mut state.rule_draft.default_audio_lang,
                                    )
                                    .hint_text("jpn")
                                    .desired_width(58.0),
                                )
                                .changed();
                            ui.label("/");
                            edited |= ui
                                .add(
                                    egui::TextEdit::singleline(
                                        &mut state.rule_draft.default_sub_lang,
                                    )
                                    .hint_text("spa")
                                    .desired_width(58.0),
                                )
                                .changed();
                        });
                        ui.end_row();

                        ui.label("Idioma sub ext. (si und):");
                        edited |= ui
                            .add(
                                egui::TextEdit::singleline(
                                    &mut state.rule_draft.ext_sub_default_lang,
                                )
                                .hint_text("spa")
                                .desired_width(58.0),
                            )
                            .changed();
                        ui.end_row();
                    });

                ui.add_space(4.0);
                edited |= ui
                    .checkbox(
                        &mut state.rule_draft.drop_unmatched_audio,
                        "Quitar pistas de audio no listadas",
                    )
                    .changed();
                edited |= ui
                    .checkbox(
                        &mut state.rule_draft.drop_unmatched_subs,
                        "Quitar subtítulos no listados",
                    )
                    .changed();
                edited |= ui
                    .checkbox(
                        &mut state.rule_draft.drop_bitmap_subs,
                        "Eliminar subtítulos bitmap (PGS/VobSub → evita burn-in)",
                    )
                    .changed();
                edited |= ui
                    .checkbox(
                        &mut state.rule_draft.attach_external_subs,
                        "Emparejar e incluir .srt/.ass externos por episodio",
                    )
                    .changed();
                edited |= ui
                    .checkbox(
                        &mut state.rule_draft.clear_other_defaults,
                        "Desmarcar flag default en el resto de pistas",
                    )
                    .changed();
                edited |= ui
                    .checkbox(
                        &mut state.rule_draft.keep_backup,
                        "Guardar copia de seguridad .bak (permite Rollback)",
                    )
                    .changed();
            });

        if edited {
            state.sync_rule_from_draft();
            state.recompute_dry_run_if_needed();
        }

        ui.add_space(10.0);

        // Dry-run Diff Preview (mandatory before Apply!)
        let total_plans = state.dry_run_plans.len();
        let changed_plans = state.dry_run_plans.iter().filter(|p| p.has_changes).count();

        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "Vista previa DRY-RUN ({changed_plans}/{total_plans} con cambios)"
                ))
                .strong(),
            );
        });

        if total_plans == 0 {
            ui.label(
                RichText::new(
                    "Marca uno o varios archivos en la tabla para previsualizar el diff exacto.",
                )
                .color(TEXT_MUTED)
                .size(12.0),
            );
        } else {
            for plan in &state.dry_run_plans {
                egui::Frame::new()
                    .fill(BG_CARD)
                    .stroke(Stroke::new(
                        1.0,
                        if plan.has_changes {
                            ACCENT_VIOLET
                        } else {
                            BORDER_SUBTLE
                        },
                    ))
                    .corner_radius(6.0)
                    .inner_margin(8.0)
                    .show(ui, |ui| {
                        ui.label(RichText::new(&plan.file_name).strong().size(12.5));
                        for diff in &plan.diff_lines {
                            let (prefix, color) = match diff.kind {
                                DiffKind::Add => ("+", COLOR_OK),
                                DiffKind::Remove => ("-", COLOR_ERR),
                                DiffKind::Modify => ("~", COLOR_WARN),
                                DiffKind::Reorder => ("⇄", COLOR_INFO),
                                DiffKind::Warning => ("!", COLOR_WARN),
                                DiffKind::Keep => ("=", TEXT_MUTED),
                            };
                            ui.label(
                                RichText::new(format!("{prefix} {}", diff.text))
                                    .monospace()
                                    .size(11.5)
                                    .color(color),
                            );
                        }
                    });
                ui.add_space(4.0);
            }
        }

        ui.add_space(8.0);

        // Parallel workers selector (bounded 1..=4, default 2 for HDD-friendly throughput)
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Workers en paralelo:").strong());
            egui::ComboBox::from_id_salt("muxdesk_batch_workers")
                .selected_text(format!("{}", state.batch_workers.clamp(1, 4)))
                .width(58.0)
                .show_ui(ui, |ui| {
                    for n in 1..=4usize {
                        ui.selectable_value(&mut state.batch_workers, n, format!("{n}"));
                    }
                });
            ui.label(
                RichText::new("(1 = secuencial · 2 recomendado en HDD · hasta 4 en SSD)")
                    .size(11.5)
                    .color(TEXT_MUTED),
            );
        });
        ui.add_space(6.0);

        // Execute / Cancel action bar
        let can_remux = state
            .tools
            .as_ref()
            .is_some_and(|t| t.ffmpeg.available || t.mkvmerge.available);

        if state.is_remuxing {
            ui.add(
                egui::ProgressBar::new(state.remux_progress_frac)
                    .text(&state.remux_progress_text)
                    .animate(true),
            );
            ui.add_space(4.0);
            if ui
                .button(RichText::new("⏹ Cancelar remux (seguro)").color(COLOR_ERR))
                .clicked()
            {
                state.cancel_remux();
            }
        } else {
            let apply_btn = egui::Button::new(
                RichText::new(format!(
                    "▶ Aplicar Remux Lossless ({changed_plans} archivos)"
                ))
                .strong()
                .color(Color32::WHITE),
            )
            .fill(if changed_plans > 0 && can_remux {
                ACCENT_VIOLET
            } else {
                Color32::from_rgb(60, 64, 78)
            });

            let resp = ui.add_enabled(changed_plans > 0 && can_remux, apply_btn);
            if !can_remux {
                resp.on_disabled_hover_text(
                    "Instala ffmpeg o mkvmerge para ejecutar remux lossless.",
                );
            } else if resp.clicked() {
                state.start_batch_remux();
            }
        }

        // Execution outcomes, inspectable logs, and Rollback buttons
        if !state.remux_outcomes.is_empty() {
            ui.add_space(10.0);
            ui.label(RichText::new("Registro de ejecución").strong());
            let mut rollback_target: Option<usize> = None;

            for (idx, outcome) in state.remux_outcomes.iter().enumerate() {
                let fname = outcome
                    .source_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let color = if outcome.succeeded {
                    COLOR_OK
                } else if outcome.cancelled {
                    COLOR_WARN
                } else {
                    COLOR_ERR
                };

                egui::Frame::new()
                    .fill(BG_CARD)
                    .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                    .corner_radius(6.0)
                    .inner_margin(8.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let badge = if outcome.succeeded { "✓" } else { "✗" };
                            ui.label(
                                RichText::new(format!(
                                    "{badge} {fname} [{}]",
                                    outcome.engine.as_str()
                                ))
                                .color(color)
                                .strong()
                                .size(12.0),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if outcome.backup_path.is_some()
                                        && ui
                                            .small_button("↩ Rollback")
                                            .on_hover_text("Restaurar copia de seguridad .bak")
                                            .clicked()
                                    {
                                        rollback_target = Some(idx);
                                    }
                                    let is_open = state.expanded_log_idx == Some(idx);
                                    if ui
                                        .small_button(if is_open {
                                            "Ocultar log"
                                        } else {
                                            "Ver log"
                                        })
                                        .clicked()
                                    {
                                        state.expanded_log_idx =
                                            if is_open { None } else { Some(idx) };
                                    }
                                },
                            );
                        });
                        if let Some(err) = &outcome.error {
                            ui.label(RichText::new(err).color(COLOR_ERR).size(11.5));
                        }
                        if state.expanded_log_idx == Some(idx) {
                            ui.separator();
                            ui.label(
                                RichText::new(&outcome.command_preview)
                                    .monospace()
                                    .size(10.5)
                                    .color(COLOR_INFO),
                            );
                            if !outcome.log.is_empty() {
                                ui.label(
                                    RichText::new(&outcome.log)
                                        .monospace()
                                        .size(10.5)
                                        .color(TEXT_MUTED),
                                );
                            }
                        }
                    });
                ui.add_space(4.0);
            }

            if let Some(idx) = rollback_target {
                state.rollback_outcome(idx);
            }
        }
    });
}
