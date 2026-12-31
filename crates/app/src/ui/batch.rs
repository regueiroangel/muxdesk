use crate::state::AppState;
use crate::ui::{count_of, muted_note};
use eframe::egui::{self, RichText};
use muxdesk_core::{DiffKind, FilePlan, language_name, normalize_language};
use std::collections::{BTreeMap, BTreeSet};
use tokito_ui::Tokens;
use tokito_ui::components::{
    ActionSize, ActionTone, ActionVariant, AlertDialog, Button, Collapsible, Progress, Select,
    Separator, TooltipExt,
};
use tokito_ui::icons::ph;

fn language_label(code: &str) -> String {
    format!("{} ({})", language_name(code), normalize_language(code))
}

fn parse_csv(csv: &str) -> Vec<String> {
    csv.split([',', ';', ' '])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect()
}

/// Languages in the target files as the plan sees them: after renaming, and
/// with external subtitles only when the rule attaches them.
fn language_counts(state: &AppState, audio: bool) -> BTreeMap<String, usize> {
    let rule = &state.rule;
    let effective = |lang: &str| {
        let lang = normalize_language(lang);
        rule.remap_languages
            .iter()
            .find(|(from, _)| normalize_language(from) == lang)
            .map(|(_, to)| normalize_language(to))
            .unwrap_or(lang)
    };
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let targets: Vec<_> = if !state.checked_paths.is_empty() {
        state
            .entries
            .iter()
            .filter(|e| state.checked_paths.contains(&e.media.path))
            .collect()
    } else {
        state.active_entry().into_iter().collect()
    };
    for entry in targets {
        let mut langs: BTreeSet<String> = BTreeSet::new();
        if audio {
            for track in &entry.media.audio_tracks {
                langs.insert(effective(&track.language));
            }
        } else {
            for track in &entry.media.subtitle_tracks {
                langs.insert(effective(&track.language));
            }
            if rule.attach_external_subtitles {
                for ext in &entry.media.external_subtitles {
                    let detected = if ext.detected_language == "und" {
                        &rule.external_subtitle_default_language
                    } else {
                        &ext.detected_language
                    };
                    langs.insert(effective(detected));
                }
            }
        }
        for lang in langs {
            *counts.entry(lang).or_insert(0) += 1;
        }
    }
    counts
}

/// Languages in the files plus the ones the rule names, most common first.
fn checklist_languages(
    counts: &BTreeMap<String, usize>,
    rule_csvs: [&str; 2],
    kept: impl Fn(&str) -> bool,
) -> Vec<(String, usize, bool)> {
    let mut all = counts.clone();
    for raw in rule_csvs.into_iter().flat_map(parse_csv) {
        all.entry(normalize_language(&raw)).or_insert(0);
    }
    let mut items: Vec<(String, usize, bool)> = all
        .into_iter()
        .map(|(lang, count)| {
            let keep = kept(&lang);
            (lang, count, keep)
        })
        .collect();
    items.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| language_name(&a.0).cmp(&language_name(&b.0)))
    });
    items
}

/// One titled column of language checkboxes. Returns the language toggled.
fn language_checklist(
    ui: &mut egui::Ui,
    t: &Tokens,
    title: &str,
    items: &[(String, usize, bool)],
    total: usize,
) -> Option<(String, bool)> {
    let mut toggled = None;
    ui.spacing_mut().item_spacing.y = 4.0;
    ui.label(
        RichText::new(title)
            .size(t.typography.label)
            .color(t.colors.foreground),
    );
    ui.add_space(2.0);
    if items.is_empty() {
        muted_note(ui, t, "Ninguno");
    }
    for (lang, count, kept) in items {
        let mut checked = *kept;
        // Only say how many files when it is not all of them.
        let label = if *count == total {
            language_name(lang)
        } else {
            format!("{} ({count} de {total})", language_name(lang))
        };
        if tokito_ui::components::checkbox(ui, t, &mut checked, &label, None).changed() {
            toggled = Some((lang.clone(), checked));
        }
    }
    toggled
}

fn default_options(counts: &BTreeMap<String, usize>, keep_csv: &str, current: &str) -> Vec<String> {
    let mut set: BTreeSet<String> = BTreeSet::new();
    for lang in counts.keys() {
        set.insert(lang.clone());
    }
    for raw in parse_csv(keep_csv) {
        set.insert(normalize_language(&raw));
    }
    if !current.trim().is_empty() {
        set.insert(normalize_language(current));
    }
    set.into_iter().collect()
}

fn language_select(
    ui: &mut egui::Ui,
    t: &Tokens,
    id: &str,
    label: &str,
    current: &mut String,
    options: &[String],
) -> bool {
    ui.label(
        RichText::new(label)
            .size(t.typography.small)
            .color(t.colors.subtle_foreground),
    );
    let mut selected = Some(if current.trim().is_empty() {
        String::new()
    } else {
        normalize_language(current)
    });
    let width = ui.available_width().clamp(120.0, 360.0);
    let labels: Vec<(String, String)> = options
        .iter()
        .map(|code| (code.clone(), language_label(code)))
        .collect();
    let resp = Select::new(id, &mut selected)
        .label(label)
        .placeholder("Sin preferencia")
        .width(width)
        .show(ui, t, |s| {
            let _ = s.option(String::new(), "Sin preferencia");
            for (code, text) in &labels {
                let _ = s.option(code.clone(), text);
            }
        });
    resp.response.tooltip(t, label.to_string());
    if resp.changed {
        if let Some(value) = selected {
            *current = value;
        }
        true
    } else {
        false
    }
}

pub fn show_batch_editor(ui: &mut egui::Ui, state: &mut AppState) {
    state.recompute_dry_run_if_needed();
    let t = tokito_ui::theme::tokens(ui.ctx());

    // Confirmation when applying without backups would permanently delete originals.
    if state.pending_apply_without_backup {
        let mut open = state.pending_apply_without_backup;
        let out = AlertDialog::new("confirm_no_backup", "¿Aplicar sin copia de seguridad?")
            .description(
                "Los archivos originales se eliminarán permanentemente. Esta acción no se puede deshacer.",
            )
            .action("Aplicar y borrar originales", ActionTone::Destructive)
            .cancel("Cancelar")
            .open(&mut open)
            .show(ui.ctx(), &t);
        state.pending_apply_without_backup = open;
        if out.confirmed {
            state.pending_apply_without_backup = false;
            state.start_batch_remux();
        }
    }

    // The footer takes the height it needs; the options scroll above it.
    egui::Panel::bottom("muxdesk_batch_footer")
        .resizable(false)
        .show_separator_line(true)
        .frame(egui::Frame::new().inner_margin(egui::Margin {
            top: 8,
            ..egui::Margin::ZERO
        }))
        .show(ui, |ui| show_batch_footer(ui, state, &t));

    let mut edited = false;

    egui::ScrollArea::vertical()
        .id_salt("muxdesk_batch_scroll")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;

            let audio_counts = language_counts(state, true);
            let sub_counts = language_counts(state, false);
            let audio_items = checklist_languages(
                &audio_counts,
                [
                    &state.rule_draft.keep_audio_csv,
                    &state.rule_draft.remove_audio_csv,
                ],
                |lang| state.rule_draft.keeps_audio_lang(lang),
            );
            let sub_items = checklist_languages(
                &sub_counts,
                [
                    &state.rule_draft.keep_subs_csv,
                    &state.rule_draft.remove_subs_csv,
                ],
                |lang| state.rule_draft.keeps_subs_lang(lang),
            );
            let audio_defaults = default_options(
                &audio_counts,
                &state.rule_draft.keep_audio_csv,
                &state.rule_draft.default_audio_lang,
            );
            let sub_defaults = default_options(
                &sub_counts,
                &state.rule_draft.keep_subs_csv,
                &state.rule_draft.default_sub_lang,
            );

            let total = if state.checked_paths.is_empty() {
                usize::from(state.active_entry().is_some())
            } else {
                state.checked_paths.len()
            };
            ui.columns(2, |columns| {
                if let Some((lang, keep)) = language_checklist(
                    &mut columns[0],
                    &t,
                    "Audio que se queda",
                    &audio_items,
                    total,
                ) {
                    state.rule_draft.set_keep_audio_lang(&lang, keep);
                    edited = true;
                }
                if let Some((lang, keep)) = language_checklist(
                    &mut columns[1],
                    &t,
                    "Subtítulos que se quedan",
                    &sub_items,
                    total,
                ) {
                    state.rule_draft.set_keep_subs_lang(&lang, keep);
                    edited = true;
                }
            });
            ui.add_space(8.0);

            if ui.available_width() >= 330.0 {
                ui.columns(2, |columns| {
                    if language_select(
                        &mut columns[0],
                        &t,
                        "batch_default_audio",
                        "Audio por defecto",
                        &mut state.rule_draft.default_audio_lang,
                        &audio_defaults,
                    ) {
                        edited = true;
                    }
                    if language_select(
                        &mut columns[1],
                        &t,
                        "batch_default_sub",
                        "Subtítulos por defecto",
                        &mut state.rule_draft.default_sub_lang,
                        &sub_defaults,
                    ) {
                        edited = true;
                    }
                });
            } else {
                if language_select(
                    ui,
                    &t,
                    "batch_default_audio",
                    "Audio por defecto",
                    &mut state.rule_draft.default_audio_lang,
                    &audio_defaults,
                ) {
                    edited = true;
                }
                ui.add_space(4.0);
                if language_select(
                    ui,
                    &t,
                    "batch_default_sub",
                    "Subtítulos por defecto",
                    &mut state.rule_draft.default_sub_lang,
                    &sub_defaults,
                ) {
                    edited = true;
                }
                ui.add_space(4.0);
            }
            ui.add_space(4.0);
            if tokito_ui::components::checkbox(
                ui,
                &t,
                &mut state.rule_draft.attach_external_subs,
                "Meter en el vídeo los .srt y .ass que coincidan",
                None,
            )
            .changed()
            {
                edited = true;
            }

            ui.add_space(4.0);
            let _ =
                Collapsible::new(ui, "batch_advanced").show(ui, &t, "Opciones avanzadas", |ui| {
                    if tokito_ui::components::checkbox(
                        ui,
                        &t,
                        &mut state.rule_draft.drop_bitmap_subs,
                        "Quitar subtítulos de imagen (PGS, VobSub)",
                        None,
                    )
                    .changed()
                    {
                        edited = true;
                    }
                    if tokito_ui::components::checkbox(
                        ui,
                        &t,
                        &mut state.rule_draft.clear_other_defaults,
                        "Dejar una sola pista por defecto",
                        None,
                    )
                    .changed()
                    {
                        edited = true;
                    }
                    if tokito_ui::components::checkbox(
                        ui,
                        &t,
                        &mut state.rule_draft.keep_backup,
                        "Guardar copia de seguridad (.bak)",
                        Some("Permite deshacer el lote después de aplicarlo."),
                    )
                    .changed()
                    {
                        edited = true;
                    }

                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("Renombrar idioma")
                            .size(t.typography.small)
                            .color(t.colors.subtle_foreground),
                    );
                    ui.add_space(2.0);
                    let col_w = ((ui.available_width() - 8.0) / 2.0).max(80.0);
                    ui.columns(2, |columns| {
                        if crate::ui::labeled_input(
                            &mut columns[0],
                            &t,
                            "batch_remap_from",
                            "Desde",
                            &mut state.rule_draft.remap_from,
                            "und",
                            col_w,
                        )
                        .changed()
                        {
                            edited = true;
                        }
                        if crate::ui::labeled_input(
                            &mut columns[1],
                            &t,
                            "batch_remap_to",
                            "Hacia",
                            &mut state.rule_draft.remap_to,
                            "spa",
                            col_w,
                        )
                        .changed()
                        {
                            edited = true;
                        }
                    });

                    ui.add_space(6.0);
                    let full_w = ui.available_width().clamp(120.0, 360.0);
                    if crate::ui::labeled_input(
                        ui,
                        &t,
                        "batch_audio_order",
                        "Orden de audio",
                        &mut state.rule_draft.audio_order_csv,
                        "eng, spa",
                        full_w,
                    )
                    .changed()
                    {
                        edited = true;
                    }
                    ui.add_space(4.0);
                    if crate::ui::labeled_input(
                        ui,
                        &t,
                        "batch_sub_order",
                        "Orden de subtítulos",
                        &mut state.rule_draft.sub_order_csv,
                        "spa, eng",
                        full_w,
                    )
                    .changed()
                    {
                        edited = true;
                    }
                    ui.add_space(4.0);
                    if crate::ui::labeled_input(
                        ui,
                        &t,
                        "batch_ext_fallback",
                        "Idioma de subtítulos externos sin idioma",
                        &mut state.rule_draft.ext_sub_default_lang,
                        "spa",
                        full_w,
                    )
                    .changed()
                    {
                        edited = true;
                    }
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Archivos en paralelo")
                            .size(t.typography.small)
                            .color(t.colors.subtle_foreground),
                    );
                    let mut workers = Some(state.batch_workers.clamp(1, 4));
                    let worker_labels: Vec<String> = (1..=4usize).map(|n| n.to_string()).collect();
                    let resp = Select::new("batch_workers", &mut workers)
                        .label("Archivos en paralelo")
                        .width(90.0)
                        .show(ui, &t, |s| {
                            for n in 1..=4usize {
                                let _ = s.option(n, &worker_labels[n - 1]);
                            }
                        });
                    if resp.changed
                        && let Some(n) = workers
                    {
                        state.batch_workers = n;
                    }
                    muted_note(ui, &t, "Más de 1 solo ayuda en discos SSD.");
                });

            if edited {
                state.sync_rule_from_draft();
                state.recompute_dry_run_if_needed();
            }

            ui.add_space(8.0);
            show_changes(ui, state, &t);

            // Existing per-outcome logs remain available below the plan.
            if !state.remux_outcomes.is_empty() {
                ui.add_space(8.0);
                let _ = Separator::new().show(ui, &t);
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Registro del último lote")
                        .size(t.typography.label)
                        .color(t.colors.foreground),
                );
                ui.add_space(4.0);
                let mut toggle_log: Option<usize> = None;
                for (idx, outcome) in state.remux_outcomes.iter().enumerate() {
                    let fname = outcome
                        .source_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let glyph = if outcome.succeeded {
                            ph::CHECK
                        } else if outcome.cancelled {
                            ph::PAUSE
                        } else {
                            ph::X
                        };
                        ui.label(tokito_ui::icons::icon(
                            glyph,
                            t.sizes.icon_sm,
                            if outcome.succeeded || outcome.cancelled {
                                t.colors.muted_foreground
                            } else {
                                t.colors.destructive
                            },
                        ));
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("{fname} [{}]", outcome.engine.as_str()))
                                    .size(t.typography.small)
                                    .color(t.colors.foreground),
                            )
                            .truncate(),
                        );
                        if Button::new(if state.expanded_log_idx == Some(idx) {
                            "Ocultar log"
                        } else {
                            "Ver log"
                        })
                        .variant(ActionVariant::Ghost)
                        .size(ActionSize::Sm)
                        .show(ui, &t)
                        .clicked()
                        {
                            toggle_log = Some(idx);
                        }
                    });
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
                    if state.expanded_log_idx == Some(idx) {
                        egui::ScrollArea::vertical()
                            .id_salt(("batch_outcome_log", idx))
                            .max_height(100.0)
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(&outcome.command_preview)
                                        .monospace()
                                        .size(t.typography.small)
                                        .color(t.colors.subtle_foreground),
                                );
                                if !outcome.log.is_empty() {
                                    ui.label(
                                        RichText::new(&outcome.log)
                                            .monospace()
                                            .size(t.typography.small)
                                            .color(t.colors.muted_foreground),
                                    );
                                }
                            });
                    }
                    ui.add_space(4.0);
                }
                if let Some(idx) = toggle_log {
                    state.expanded_log_idx = if state.expanded_log_idx == Some(idx) {
                        None
                    } else {
                        Some(idx)
                    };
                }
            }
        });
}

const MAX_LISTED_PLANS: usize = 60;

/// What will happen to each file, in the plan's own words.
fn show_changes(ui: &mut egui::Ui, state: &AppState, t: &Tokens) {
    let total = state.dry_run_plans.len();
    let changed: Vec<_> = state
        .dry_run_plans
        .iter()
        .filter(|p| p.has_changes || !p.warnings.is_empty())
        .collect();
    let unchanged = total - state.dry_run_plans.iter().filter(|p| p.has_changes).count();
    ui.label(
        RichText::new("Qué va a cambiar")
            .size(t.typography.label)
            .color(t.colors.foreground),
    );
    ui.add_space(4.0);
    crate::ui::well_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        show_change_list(ui, t, total, &changed, unchanged);
    });
}

fn show_change_list(
    ui: &mut egui::Ui,
    t: &Tokens,
    total: usize,
    changed: &[&FilePlan],
    unchanged: usize,
) {
    if total == 0 {
        muted_note(
            ui,
            t,
            "Marca archivos en la tabla para ver aquí los cambios.",
        );
        return;
    }
    if changed.is_empty() {
        muted_note(
            ui,
            t,
            "Nada todavía. Desmarca un idioma o elige una pista por defecto.",
        );
        return;
    }
    let show_all_id = egui::Id::unique("batch_show_all_plans");
    let show_all = ui
        .data(|d| d.get_temp::<bool>(show_all_id))
        .unwrap_or(false);
    let limit = if show_all {
        changed.len()
    } else {
        MAX_LISTED_PLANS
    };
    for (i, plan) in changed.iter().take(limit).enumerate() {
        if i > 0 {
            ui.add_space(8.0);
        }
        ui.add(
            egui::Label::new(
                RichText::new(&plan.file_name)
                    .size(t.typography.small)
                    .color(t.colors.foreground),
            )
            .wrap(),
        );
        for diff in &plan.diff_lines {
            let (glyph, color) = match diff.kind {
                DiffKind::Add => (ph::PLUS, t.colors.success),
                DiffKind::Remove => (ph::MINUS, t.colors.destructive),
                DiffKind::Modify => (ph::PENCIL_SIMPLE, t.colors.violet),
                DiffKind::Reorder => (ph::ARROWS_DOWN_UP, t.colors.violet),
                DiffKind::Warning => (ph::WARNING, t.colors.warning),
                DiffKind::Keep => (ph::CHECK, t.colors.muted_foreground),
            };
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(tokito_ui::icons::icon(glyph, t.sizes.icon_xs + 2.0, color));
                ui.add(
                    egui::Label::new(
                        RichText::new(&diff.text)
                            .size(t.typography.small)
                            .color(t.colors.subtle_foreground),
                    )
                    .wrap(),
                );
            });
        }
    }
    if changed.len() > limit {
        ui.add_space(4.0);
        if Button::new(&format!("Mostrar {} archivos más", changed.len() - limit))
            .variant(ActionVariant::Ghost)
            .size(ActionSize::Sm)
            .show(ui, t)
            .clicked()
        {
            ui.data_mut(|d| d.insert_temp(show_all_id, true));
        }
    }
    if unchanged > 0 {
        ui.add_space(4.0);
        muted_note(
            ui,
            t,
            &if unchanged == 1 {
                "1 archivo más se queda como está.".to_string()
            } else {
                format!("{unchanged} archivos más se quedan como están.")
            },
        );
    }
}

fn show_batch_footer(ui: &mut egui::Ui, state: &mut AppState, t: &Tokens) {
    ui.spacing_mut().item_spacing.y = 4.0;
    let changed_plans = state.dry_run_plans.iter().filter(|p| p.has_changes).count();

    if state.is_remuxing {
        let progress_label = if state.remux_current_file.is_empty() {
            "Aplicando cambios…".to_string()
        } else {
            format!(
                "Aplicando {} de {}: {} — {}",
                state.remux_current_index,
                state.remux_total,
                state.remux_current_file,
                state.remux_stage
            )
        };
        ui.add(
            egui::Label::new(
                RichText::new(progress_label)
                    .size(t.typography.small)
                    .color(t.colors.foreground),
            )
            .wrap(),
        )
        .tooltip(t, state.remux_progress_text.clone());
        ui.add_space(4.0);
        let _ = Progress::determinate(state.remux_progress_frac)
            .label("Progreso total del lote")
            .show(ui, t);
        ui.add_space(4.0);
        let _ = Progress::determinate(state.remux_current_fraction)
            .label("Progreso del archivo actual")
            .show(ui, t);
        ui.add_space(6.0);
        if Button::new("Cancelar")
            .variant(ActionVariant::Secondary)
            .leading_icon(ph::X)
            .show(ui, t)
            .clicked()
        {
            state.cancel_remux();
        }
        return;
    }

    let tools = state.tools.clone();
    let can_remux = tools
        .as_ref()
        .is_some_and(|tool| tool.ffmpeg.available || tool.mkvmerge.available);
    let disabled_reason = if tools.is_none() {
        Some("Esperando detección de herramientas…")
    } else if !can_remux {
        Some("Instala ffmpeg o mkvmerge para aplicar cambios.")
    } else if changed_plans == 0 {
        Some("Todavía no hay cambios que aplicar.")
    } else {
        None
    };

    if !state.remux_outcomes.is_empty() {
        let ok = state.remux_outcomes.iter().filter(|o| o.succeeded).count();
        let failed = state
            .remux_outcomes
            .iter()
            .filter(|o| !o.succeeded && !o.cancelled)
            .count();
        let cancelled = state.remux_outcomes.iter().filter(|o| o.cancelled).count();
        ui.label(
            RichText::new(if cancelled > 0 {
                format!(
                    "Lote cancelado: {}, {}, {}",
                    count_of(ok, "correcto", "correctos"),
                    count_of(failed, "fallo", "fallos"),
                    count_of(cancelled, "cancelado", "cancelados")
                )
            } else {
                format!(
                    "Lote terminado: {}, {}",
                    count_of(ok, "correcto", "correctos"),
                    count_of(failed, "fallo", "fallos")
                )
            })
            .size(t.typography.label)
            .color(t.colors.foreground),
        );
        let failures: Vec<(String, String)> = state
            .remux_outcomes
            .iter()
            .filter(|o| !o.succeeded && !o.cancelled)
            .map(|o| {
                let name = o
                    .source_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                (
                    name,
                    o.error
                        .clone()
                        .unwrap_or_else(|| "Error desconocido.".into()),
                )
            })
            .collect();
        if !failures.is_empty() {
            ui.add_space(3.0);
            egui::ScrollArea::vertical()
                .id_salt("batch_failures_scroll")
                .max_height(36.0)
                .show(ui, |ui| {
                    for (name, err) in &failures {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("{name}: {err}"))
                                    .size(t.typography.small)
                                    .color(t.colors.destructive),
                            )
                            .wrap(),
                        );
                    }
                });
        }
        ui.add_space(4.0);
    }

    // Undo after a batch, apply while there is something to apply.
    let finished = !state.remux_outcomes.is_empty();
    let any_backup = state.remux_outcomes.iter().any(|o| o.backup_path.is_some());
    let show_apply = !finished || changed_plans > 0;
    let engine_hint = tools
        .as_ref()
        .filter(|tool| !tool.mkvmerge.available && tool.ffmpeg.available)
        .map(|_| "Se usará ffmpeg, porque mkvmerge no está instalado.");
    let label = match changed_plans {
        0 => "Aplicar cambios".to_string(),
        1 => "Aplicar a 1 archivo".to_string(),
        n => format!("Aplicar a {n} archivos"),
    };
    let mut apply_clicked = false;
    let mut undo_clicked = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if show_apply {
            let mut btn = Button::new(&label)
                .leading_icon(ph::CHECK)
                .disabled(disabled_reason.is_some())
                .show(ui, t);
            if let Some(hint) = disabled_reason.or(engine_hint) {
                btn = btn.tooltip(t, hint);
            }
            apply_clicked = disabled_reason.is_none() && btn.clicked();
        }
        if any_backup {
            undo_clicked = Button::new("Deshacer")
                .variant(ActionVariant::Secondary)
                .leading_icon(ph::ARROW_COUNTER_CLOCKWISE)
                .show(ui, t)
                .tooltip(t, "Restaurar los originales desde las copias de seguridad")
                .clicked();
        }
    });
    if finished && !any_backup {
        muted_note(ui, t, "Sin copia de seguridad: no se puede deshacer.");
    } else if !finished {
        muted_note(
            ui,
            t,
            match disabled_reason {
                Some(reason) if changed_plans > 0 || tools.is_none() => reason,
                _ if state.rule.keep_backup => {
                    "No recodifica. Guarda una copia .bak de cada original."
                }
                _ => "No recodifica. Sin copia de seguridad: no se podrá deshacer.",
            },
        );
    }
    if undo_clicked {
        state.rollback_all_outcomes();
    }
    if apply_clicked {
        state.sync_rule_from_draft();
        if state.rule.keep_backup {
            state.start_batch_remux();
        } else {
            state.pending_apply_without_backup = true;
        }
    }
}
