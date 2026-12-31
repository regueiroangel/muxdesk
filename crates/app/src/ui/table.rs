use crate::state::{AppState, SortColumn};
use crate::ui::{COLOR_ERR, COLOR_OK, COLOR_WARN, TEXT_MUTED, status_pill};
use eframe::egui::{self, RichText};
use egui_extras::{Column, TableBuilder};
use muxdesk_core::{CompatStatus, format_bytes, format_duration};

fn sort_header_button(
    ui: &mut egui::Ui,
    title: &str,
    column: SortColumn,
    active_column: SortColumn,
    asc: bool,
) -> bool {
    let arrow = if active_column == column {
        if asc { " ▲" } else { " ▼" }
    } else {
        ""
    };
    let text = format!("{title}{arrow}");
    ui.add(egui::Button::new(RichText::new(text).strong()).frame(false))
        .on_hover_text("Clic para ordenar por esta columna")
        .clicked()
}

pub fn show_file_table(ui: &mut egui::Ui, state: &mut AppState) {
    state.ensure_filtered_cache();

    if state.entries.is_empty() && !state.is_scanning {
        ui.centered_and_justified(|ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(60.0);
                ui.label(RichText::new("Abre o arrastra una carpeta de vídeos").size(20.0).strong());
                ui.add_space(8.0);
                ui.label(
                    RichText::new(
                        "Inspección nativa MKV/MP4/WebM en milisegundos sin lanzar ffprobe por archivo.\nDirectPlay X-Ray + edición lossless por lote con dry-run y rollback.",
                    )
                    .color(TEXT_MUTED),
                );
                ui.add_space(16.0);
                if ui.button("📂 Seleccionar carpeta (Ctrl+O)").clicked() {
                    state.start_folder_picker();
                }
            });
        });
        return;
    }

    // Batch selection helper bar
    ui.horizontal(|ui| {
        let visible_count = state.cached_filtered_indices.len();
        let all_checked = visible_count > 0
            && state
                .cached_filtered_indices
                .iter()
                .all(|&idx| state.checked_paths.contains(&state.entries[idx].media.path));
        if ui
            .button(if all_checked {
                "Deseleccionar todos"
            } else {
                "Seleccionar visibles"
            })
            .clicked()
        {
            let visible = state.cached_filtered_indices.clone();
            if all_checked {
                for idx in visible {
                    state.checked_paths.remove(&state.entries[idx].media.path);
                }
            } else {
                for idx in visible {
                    state
                        .checked_paths
                        .insert(state.entries[idx].media.path.clone());
                }
            }
            state.plans_dirty = true;
        }
        ui.label(
            RichText::new(format!(
                "{} visibles · {} marcados para lote",
                state.cached_filtered_indices.len(),
                state.checked_paths.len()
            ))
            .color(TEXT_MUTED)
            .size(12.0),
        );
    });
    ui.add_space(4.0);

    let available_height = (ui.available_height() - 28.0).max(120.0);
    let mut clicked_path = None;
    let mut toggled_paths = Vec::new();
    let mut sort_clicked: Option<SortColumn> = None;

    let sort_col = state.sort_column;
    let sort_asc = state.sort_asc;
    let scroll_row = if state.scroll_to_active {
        state.active_file_path.as_ref().and_then(|p| {
            state
                .cached_filtered_indices
                .iter()
                .position(|&idx| &state.entries[idx].media.path == p)
        })
    } else {
        None
    };
    state.scroll_to_active = false;

    let row_count = state.cached_filtered_indices.len();
    let mut builder = TableBuilder::new(ui)
        .striped(true)
        .resizable(true)
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .min_scrolled_height(available_height)
        .max_scroll_height(available_height)
        .column(Column::exact(28.0)) // Checkbox
        .column(Column::remainder().at_least(180.0)) // Name
        .column(Column::initial(82.0).at_least(66.0)) // Duration
        .column(Column::initial(88.0).at_least(70.0)) // Size
        .column(Column::initial(140.0).at_least(95.0)) // Video
        .column(Column::initial(110.0).at_least(75.0)) // Audios
        .column(Column::initial(125.0).at_least(85.0)) // Subs
        .column(Column::initial(122.0).at_least(110.0)); // DirectPlay badge
    if let Some(row) = scroll_row {
        builder = builder.scroll_to_row(row, Some(egui::Align::Center));
    }
    builder
        .header(24.0, |mut header| {
            header.col(|ui| {
                ui.label(RichText::new("✓").strong());
            });
            header.col(|ui| {
                if sort_header_button(ui, "Archivo", SortColumn::Name, sort_col, sort_asc) {
                    sort_clicked = Some(SortColumn::Name);
                }
            });
            header.col(|ui| {
                if sort_header_button(ui, "Duración", SortColumn::Duration, sort_col, sort_asc) {
                    sort_clicked = Some(SortColumn::Duration);
                }
            });
            header.col(|ui| {
                if sort_header_button(ui, "Tamaño", SortColumn::Size, sort_col, sort_asc) {
                    sort_clicked = Some(SortColumn::Size);
                }
            });
            header.col(|ui| {
                if sort_header_button(ui, "Vídeo", SortColumn::Video, sort_col, sort_asc) {
                    sort_clicked = Some(SortColumn::Video);
                }
            });
            header.col(|ui| {
                ui.label(RichText::new("Audios").strong());
            });
            header.col(|ui| {
                ui.label(RichText::new("Subtítulos").strong());
            });
            header.col(|ui| {
                if sort_header_button(ui, "DirectPlay", SortColumn::Status, sort_col, sort_asc) {
                    sort_clicked = Some(SortColumn::Status);
                }
            });
        })
        .body(|body| {
            body.rows(26.0, row_count, |mut row| {
                let idx = state.cached_filtered_indices[row.index()];
                let entry = &state.entries[idx];
                let is_selected = state.active_file_path.as_ref() == Some(&entry.media.path);
                let mut is_checked = state.checked_paths.contains(&entry.media.path);

                row.set_selected(is_selected);

                row.col(|ui| {
                    if ui.checkbox(&mut is_checked, "").changed() {
                        toggled_paths.push((entry.media.path.clone(), is_checked));
                    }
                });

                row.col(|ui| {
                    let resp = ui.selectable_label(is_selected, &entry.media.file_name);
                    if resp.clicked() {
                        clicked_path = Some(entry.media.path.clone());
                    }
                });

                row.col(|ui| {
                    ui.label(
                        RichText::new(format_duration(entry.media.duration_ms))
                            .monospace()
                            .size(12.0),
                    );
                });

                row.col(|ui| {
                    ui.label(
                        RichText::new(format_bytes(entry.media.size_bytes))
                            .monospace()
                            .size(12.0),
                    );
                });

                row.col(|ui| {
                    ui.label(RichText::new(entry.media.primary_video_summary()).size(12.0));
                });

                row.col(|ui| {
                    ui.label(RichText::new(entry.media.audio_summary()).size(12.0));
                });

                row.col(|ui| {
                    ui.label(RichText::new(entry.media.subtitle_summary()).size(12.0));
                });

                row.col(|ui| {
                    let hover = if entry.report.reasons.is_empty() {
                        "Compatible al 100% sin transcodificación".to_string()
                    } else {
                        entry
                            .report
                            .reasons
                            .iter()
                            .map(|r| format!("{} {}", r.severity.emoji(), r.message))
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    ui.scope(|ui| {
                        status_pill(ui, entry.report.status);
                    })
                    .response
                    .on_hover_text(hover);
                });
            });
        });

    if let Some(column) = sort_clicked {
        state.toggle_sort(column);
        state.ensure_filtered_cache();
    }
    if let Some(path) = clicked_path {
        state.select_active_path(path);
    }
    for (path, checked) in toggled_paths {
        if checked {
            state.checked_paths.insert(path);
        } else {
            state.checked_paths.remove(&path);
        }
        state.plans_dirty = true;
    }

    // Bottom status bar (single pass)
    ui.separator();
    ui.horizontal(|ui| {
        let mut ok = 0usize;
        let mut warn = 0usize;
        let mut bad = 0usize;
        for entry in &state.entries {
            match entry.report.status {
                CompatStatus::DirectPlay => ok += 1,
                CompatStatus::DirectStream => warn += 1,
                CompatStatus::Transcode => bad += 1,
            }
        }

        ui.label(RichText::new(format!("🟢 {ok}")).color(COLOR_OK).size(12.0));
        ui.label(
            RichText::new(format!("🟡 {warn}"))
                .color(COLOR_WARN)
                .size(12.0),
        );
        ui.label(
            RichText::new(format!("🔴 {bad}"))
                .color(COLOR_ERR)
                .size(12.0),
        );

        if let Some(ms) = state.scan_elapsed_ms {
            ui.separator();
            ui.label(
                RichText::new(format!(
                    "Escaneados {} archivos en {ms} ms ({} caché)",
                    state.entries.len(),
                    state.scan_cache_hits
                ))
                .color(TEXT_MUTED)
                .size(12.0),
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new("↑/↓ navegar · Espacio vista previa · Ctrl+Shift+S sincronizar")
                    .size(11.0)
                    .color(TEXT_MUTED),
            );
        });
    });
}
