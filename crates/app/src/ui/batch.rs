use crate::state::AppState;
use crate::ui::{count_of, muted_note};
use eframe::egui::{self, RichText};
use muxdesk_core::{DiffKind, FilePlan, language_name, normalize_language};
use muxdesk_core::{tr, ts};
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
        muted_note(ui, t, ts!("Ninguno", "None"));
    }
    for (lang, count, kept) in items {
        let mut checked = *kept;
        // Only say how many files when it is not all of them.
        let label = if *count == total {
            language_name(lang)
        } else {
            tr!(
                "{} ({count} de {total})",
                "{} ({count} of {total})",
                language_name(lang)
            )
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
        .placeholder(ts!("Sin preferencia", "No preference"))
        .width(width)
        .show(ui, t, |s| {
            let _ = s.option(String::new(), ts!("Sin preferencia", "No preference"));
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

/// Confirmation when applying without backups would delete the originals. Drawn
/// over the whole window, whatever tab is open.
pub fn show_no_backup_dialog(ctx: &egui::Context, state: &mut AppState) {
    let Some(pending) = state.pending_apply_without_backup.clone() else {
        return;
    };
    let t = tokito_ui::theme::tokens(ctx);
    let mut open = true;
    let out = AlertDialog::new(
        "confirm_no_backup",
        ts!(
            "¿Aplicar sin copia de seguridad?",
            "Apply without a backup?"
        ),
    )
    .description(tr!(
        "{} en {}. Los originales se eliminarán permanentemente. Esta acción no se puede deshacer.",
        "{} in {}. The originals will be deleted permanently. This cannot be undone.",
        count_of(
            pending.file_count,
            ts!("archivo", "file"),
            ts!("archivos", "files")
        ),
        pending.folder.display()
    ))
    .action(
        ts!("Aplicar y borrar originales", "Apply and delete originals"),
        ActionTone::Destructive,
    )
    .cancel(ts!("Cancelar", "Cancel"))
    .open(&mut open)
    .show(ctx, &t);
    if out.confirmed {
        state.confirm_apply_without_backup();
    } else if !open {
        state.pending_apply_without_backup = None;
    }
}

pub fn show_batch_editor(ui: &mut egui::Ui, state: &mut AppState) {
    state.recompute_dry_run_if_needed();
    let t = tokito_ui::theme::tokens(ui.ctx());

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
                    ts!("Audio que se queda", "Audio to keep"),
                    &audio_items,
                    total,
                ) {
                    state.rule_draft.set_keep_audio_lang(&lang, keep);
                    edited = true;
                }
                if let Some((lang, keep)) = language_checklist(
                    &mut columns[1],
                    &t,
                    ts!("Subtítulos que se quedan", "Subtitles to keep"),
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
                        ts!("Audio por defecto", "Default audio"),
                        &mut state.rule_draft.default_audio_lang,
                        &audio_defaults,
                    ) {
                        edited = true;
                    }
                    if language_select(
                        &mut columns[1],
                        &t,
                        "batch_default_sub",
                        ts!("Subtítulos por defecto", "Default subtitles"),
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
                    ts!("Audio por defecto", "Default audio"),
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
                    ts!("Subtítulos por defecto", "Default subtitles"),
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
                ts!(
                    "Meter en el vídeo los .srt y .ass que coincidan",
                    "Embed matching .srt and .ass files"
                ),
                None,
            )
            .changed()
            {
                edited = true;
            }

            ui.add_space(4.0);
            let _ = Collapsible::new(ui, "batch_advanced").show(
                ui,
                &t,
                ts!("Opciones avanzadas", "Advanced options"),
                |ui| {
                    if tokito_ui::components::checkbox(
                        ui,
                        &t,
                        &mut state.rule_draft.drop_bitmap_subs,
                        ts!(
                            "Quitar subtítulos de imagen (PGS, VobSub)",
                            "Remove image subtitles (PGS, VobSub)"
                        ),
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
                        ts!(
                            "Dejar una sola pista por defecto",
                            "Keep a single default track"
                        ),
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
                        ts!(
                            "Guardar copia de seguridad (.bak)",
                            "Keep a backup copy (.bak)"
                        ),
                        Some(ts!(
                            "Permite deshacer el lote después de aplicarlo.",
                            "Lets you undo the batch after applying it."
                        )),
                    )
                    .changed()
                    {
                        edited = true;
                    }

                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(ts!("Renombrar idioma", "Rename language"))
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
                            ts!("Desde", "From"),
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
                            ts!("Hacia", "To"),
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
                        ts!("Orden de audio", "Audio order"),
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
                        ts!("Orden de subtítulos", "Subtitle order"),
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
                        ts!(
                            "Idioma de subtítulos externos sin idioma",
                            "Language for untagged external subtitles"
                        ),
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
                        RichText::new(ts!("Archivos en paralelo", "Files in parallel"))
                            .size(t.typography.small)
                            .color(t.colors.subtle_foreground),
                    );
                    let mut workers = Some(state.batch_workers.clamp(1, 4));
                    let worker_labels: Vec<String> = (1..=4usize).map(|n| n.to_string()).collect();
                    let resp = Select::new("batch_workers", &mut workers)
                        .label(ts!("Archivos en paralelo", "Files in parallel"))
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
                    muted_note(
                        ui,
                        &t,
                        ts!(
                            "Más de 1 solo ayuda en discos SSD.",
                            "More than 1 only helps on SSDs."
                        ),
                    );
                },
            );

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
                    RichText::new(ts!("Registro del último lote", "Last batch log"))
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
                            ts!("Ocultar log", "Hide log")
                        } else {
                            ts!("Ver log", "View log")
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
        RichText::new(ts!("Qué va a cambiar", "What will change"))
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
            ts!(
                "Marca archivos en la tabla para ver aquí los cambios.",
                "Tick files in the table to see their changes here."
            ),
        );
        return;
    }
    if changed.is_empty() {
        muted_note(
            ui,
            t,
            ts!(
                "Nada todavía. Desmarca un idioma o elige una pista por defecto.",
                "Nothing yet. Untick a language or pick a default track."
            ),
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
        if Button::new(&tr!(
            "Mostrar {} archivos más",
            "Show {} more files",
            changed.len() - limit
        ))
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
                ts!(
                    "1 archivo más se queda como está.",
                    "1 more file stays as it is."
                )
                .to_string()
            } else {
                tr!(
                    "{unchanged} archivos más se quedan como están.",
                    "{unchanged} more files stay as they are."
                )
            },
        );
    }
}

fn show_batch_footer(ui: &mut egui::Ui, state: &mut AppState, t: &Tokens) {
    ui.spacing_mut().item_spacing.y = 4.0;
    let changed_plans = state.dry_run_plans.iter().filter(|p| p.has_changes).count();

    if state.is_remuxing {
        let progress_label = if state.remux_current_file.is_empty() {
            ts!("Aplicando cambios…", "Applying changes…").to_string()
        } else {
            tr!(
                "Aplicando {} de {}: {} — {}",
                "Applying {} of {}: {} — {}",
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
            .label(ts!("Progreso total del lote", "Overall batch progress"))
            .show(ui, t);
        ui.add_space(4.0);
        let _ = Progress::determinate(state.remux_current_fraction)
            .label(ts!("Progreso del archivo actual", "Current file progress"))
            .show(ui, t);
        ui.add_space(6.0);
        if Button::new(ts!("Cancelar", "Cancel"))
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
        Some(ts!(
            "Esperando detección de herramientas…",
            "Waiting for tool detection…"
        ))
    } else if !can_remux {
        Some(ts!(
            "Instala ffmpeg o mkvmerge para aplicar cambios.",
            "Install ffmpeg or mkvmerge to apply changes."
        ))
    } else if let Some(reason) = state.mutation_blocked_reason() {
        Some(reason)
    } else if changed_plans == 0 {
        Some(ts!(
            "Todavía no hay cambios que aplicar.",
            "No changes to apply yet."
        ))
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
                tr!(
                    "Lote cancelado: {}, {}, {}",
                    "Batch cancelled: {}, {}, {}",
                    count_of(ok, ts!("correcto", "done"), ts!("correctos", "done")),
                    count_of(failed, ts!("fallo", "failed"), ts!("fallos", "failed")),
                    count_of(
                        cancelled,
                        ts!("cancelado", "cancelled"),
                        ts!("cancelados", "cancelled")
                    )
                )
            } else {
                tr!(
                    "Lote terminado: {}, {}",
                    "Batch finished: {}, {}",
                    count_of(ok, ts!("correcto", "done"), ts!("correctos", "done")),
                    count_of(failed, ts!("fallo", "failed"), ts!("fallos", "failed"))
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
                        .unwrap_or_else(|| ts!("Error desconocido.", "Unknown error.").into()),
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
        .map(|_| {
            ts!(
                "Se usará ffmpeg, porque mkvmerge no está instalado.",
                "Using ffmpeg because mkvmerge is not installed."
            )
        });
    let label = match changed_plans {
        0 => ts!("Aplicar cambios", "Apply changes").to_string(),
        1 => ts!("Aplicar a 1 archivo", "Apply to 1 file").to_string(),
        n => tr!("Aplicar a {n} archivos", "Apply to {n} files"),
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
            let blocked = state.mutation_blocked_reason();
            undo_clicked = Button::new(ts!("Deshacer", "Undo"))
                .variant(ActionVariant::Secondary)
                .leading_icon(ph::ARROW_COUNTER_CLOCKWISE)
                .disabled(blocked.is_some())
                .show(ui, t)
                .tooltip(
                    t,
                    blocked.unwrap_or(ts!(
                        "Restaurar los originales desde las copias de seguridad",
                        "Restore the originals from the backups"
                    )),
                )
                .clicked()
                && blocked.is_none();
        }
    });
    if finished && !any_backup {
        muted_note(
            ui,
            t,
            ts!(
                "Sin copia de seguridad: no se puede deshacer.",
                "No backup: this cannot be undone."
            ),
        );
    } else if !finished {
        muted_note(
            ui,
            t,
            match disabled_reason {
                Some(reason) if changed_plans > 0 || tools.is_none() => reason,
                _ if state.rule.keep_backup => {
                    ts!(
                        "No recodifica. Guarda una copia .bak de cada original.",
                        "No re-encoding. Keeps a .bak copy of every original."
                    )
                }
                _ => ts!(
                    "No recodifica. Sin copia de seguridad: no se podrá deshacer.",
                    "No re-encoding. No backup: this cannot be undone."
                ),
            },
        );
    }
    if undo_clicked {
        state.start_undo_last_batch();
    }
    if apply_clicked {
        state.sync_rule_from_draft();
        if state.rule.keep_backup {
            state.start_batch_remux();
        } else {
            state.request_apply_without_backup();
        }
    }
}
