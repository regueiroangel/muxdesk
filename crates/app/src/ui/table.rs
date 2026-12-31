use crate::state::{AppState, RightTab, SortColumn, StatusFilter};
use crate::ui::{
    Chip, TABLE_RECT_KEY, elide_middle, note_table_control_focus, report_tooltip, verdict_cell,
};
use eframe::egui::{self, Align, Layout, RichText};
use muxdesk_core::{CompatStatus, MediaFile, format_bytes, format_duration, language_name};
use muxdesk_core::{tr, ts};
use tokito_ui::Tokens;
use tokito_ui::components::{
    ActionSize, ActionVariant, BannerKind, Button, ColumnWidth, DataColumn, DataTable, Empty,
    EmptyMediaVariant, PickerSize, Progress, Select, SortDir, SortState, TooltipExt, data_table,
};
use tokito_ui::icons::ph;

/// Verdicts from best to worst, as the bar and the filters show them.
const VERDICTS: [(CompatStatus, StatusFilter); 4] = [
    (CompatStatus::DirectPlay, StatusFilter::DirectPlay),
    (CompatStatus::DirectStream, StatusFilter::DirectStream),
    (CompatStatus::Transcode, StatusFilter::Transcode),
    (CompatStatus::Unknown, StatusFilter::Unknown),
];

/// The answer for the whole folder: how many files play as they are on the
/// chosen device, a bar with the proportions, and the same colours as filters.
pub fn show_overview(ui: &mut egui::Ui, state: &mut AppState) {
    let t = tokito_ui::theme::tokens(ui.ctx());
    let total = state.entries.len();
    let counts = VERDICTS.map(|(status, _)| {
        state
            .entries
            .iter()
            .filter(|e| e.report.status == status)
            .count()
    });

    crate::ui::control_row(ui, t.sizes.control_md, false, |ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        ui.add(
            egui::Label::new(
                RichText::new(if total == 1 {
                    if counts[0] == 1 {
                        ts!(
                            "Este vídeo se ve sin recodificar en",
                            "This video plays without re-encoding on"
                        )
                        .to_string()
                    } else {
                        ts!(
                            "Este vídeo no se ve tal cual en",
                            "This video does not play as is on"
                        )
                        .to_string()
                    }
                } else {
                    tr!(
                        "{} de {total} vídeos se ven sin recodificar en",
                        "{} of {total} videos play without re-encoding on",
                        counts[0]
                    )
                })
                .size(t.typography.subtitle)
                .color(t.colors.foreground),
            )
            .extend(),
        );
        device_select(ui, &t, state, ui.available_width().clamp(160.0, 320.0));
    });
    ui.add_space(6.0);

    crate::ui::control_row(ui, 28.0, false, |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if filter_chip(
            ui,
            &t,
            None,
            ts!("Todos", "All"),
            total,
            state.status_filter == StatusFilter::All,
        ) {
            state.status_filter = StatusFilter::All;
        }
        for ((status, filter), count) in VERDICTS.iter().zip(counts) {
            let label = crate::ui::verdict_label(*status);
            let on = state.status_filter == *filter;
            if count == 0 && !on {
                continue;
            }
            let color = crate::ui::verdict_color(&t, *status);
            if filter_chip(ui, &t, Some(color), label, count, on) {
                state.status_filter = if on { StatusFilter::All } else { *filter };
            }
        }
        ui.add_space(12.0);
        proportion_bar(ui, &t, state, &counts);
    });
}

fn device_select(ui: &mut egui::Ui, t: &Tokens, state: &mut AppState, width: f32) {
    let current = state
        .selected_profile_idx
        .min(state.profiles.len().saturating_sub(1));
    let mut chosen = Some(current);
    let labels: Vec<String> = state.profiles.iter().map(|p| p.name.clone()).collect();
    let resp = Select::new("topbar_profile_select", &mut chosen)
        .label(ts!("Dispositivo", "Device"))
        .size(PickerSize::Default)
        .width(width)
        .show(ui, t, |s| {
            for (idx, label) in labels.iter().enumerate() {
                let _ = s.option(idx, label);
            }
        });
    if resp.changed
        && let Some(idx) = chosen
        && idx != state.selected_profile_idx
    {
        state.selected_profile_idx = idx;
        state.reevaluate_all_directplay();
    }
    resp.response.tooltip(
        t,
        ts!(
            "Dispositivo o servidor con el que se comparan los vídeos",
            "Device or server the videos are checked against"
        ),
    );
}

/// A toggle with a colour dot, a name and a count. Returns true when pressed.
fn filter_chip(
    ui: &mut egui::Ui,
    t: &Tokens,
    dot: Option<egui::Color32>,
    label: &str,
    count: usize,
    on: bool,
) -> bool {
    let font = egui::FontId::proportional(t.typography.label);
    let name = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), t.colors.foreground);
    let number = ui
        .painter()
        .layout_no_wrap(count.to_string(), font, t.colors.muted_foreground);
    let dot_w = if dot.is_some() { 15.0 } else { 0.0 };
    let width = 10.0 + dot_w + name.size().x + 6.0 + number.size().x + 10.0;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 28.0), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, on, format!("{label}: {count}"))
    });
    let fill = if on {
        t.colors.muted
    } else if response.hovered() {
        t.colors.row_hover
    } else {
        egui::Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 7.0, fill);
    tokito_ui::focus::ring(ui, &response);
    let mut x = rect.left() + 10.0;
    if let Some(color) = dot {
        ui.painter()
            .circle_filled(egui::pos2(x + 4.0, rect.center().y), 4.0, color);
        x += dot_w;
    }
    let y = |g: &egui::Galley| rect.center().y - g.size().y / 2.0;
    ui.painter()
        .galley(egui::pos2(x, y(&name)), name.clone(), t.colors.foreground);
    x += name.size().x + 6.0;
    ui.painter().galley(
        egui::pos2(x, y(&number)),
        number.clone(),
        t.colors.muted_foreground,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// One bar for the whole folder; each segment is as long as its share.
fn proportion_bar(ui: &mut egui::Ui, t: &Tokens, state: &AppState, counts: &[usize; 4]) {
    let width = ui.available_width();
    let total: usize = counts.iter().sum();
    if width < 60.0 || total == 0 {
        return;
    }
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 10.0), egui::Sense::hover());
    let shown = counts.iter().filter(|c| **c > 0).count();
    let gap = 3.0;
    let usable = width - gap * (shown.saturating_sub(1)) as f32;
    let mut x = rect.left();
    for ((status, filter), count) in VERDICTS.iter().zip(counts) {
        if *count == 0 {
            continue;
        }
        let w = usable * *count as f32 / total as f32;
        let seg = egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(w, 10.0));
        let faded = state.status_filter != StatusFilter::All && state.status_filter != *filter;
        let color = crate::ui::verdict_color(t, *status);
        ui.painter().rect_filled(
            seg,
            3.0,
            if faded {
                color.gamma_multiply(0.25)
            } else {
                color
            },
        );
        x += w + gap;
    }
    let text = VERDICTS
        .iter()
        .zip(counts)
        .filter(|(_, c)| **c > 0)
        .map(|((status, _), c)| format!("{}: {c}", crate::ui::verdict_label(*status)))
        .collect::<Vec<_>>()
        .join("\n");
    response.tooltip(t, text);
}

pub fn show_ffmpeg_banner(ui: &mut egui::Ui, state: &AppState) {
    let ffmpeg_missing = state
        .tools
        .as_ref()
        .is_some_and(|tools| !tools.ffmpeg.available);
    if !ffmpeg_missing {
        return;
    }
    let t = tokito_ui::theme::tokens(ui.ctx());
    tokito_ui::components::banner(
        ui,
        &t,
        BannerKind::Warning,
        ph::WARNING,
        ts!("Falta ffmpeg", "ffmpeg is missing"),
        ts!(
            "Puedes explorar y comprobar archivos. Para aplicar cambios, instala ffmpeg.",
            "You can browse and check files. Install ffmpeg to apply changes."
        ),
    );
}

fn empty_state<R>(
    ui: &mut egui::Ui,
    id: &str,
    title: &str,
    description: &str,
    icon: &str,
    add_content: impl FnOnce(&mut egui::Ui, &Tokens) -> R,
) -> (egui::Response, R) {
    let t = tokito_ui::theme::tokens(ui.ctx());
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), ui.available_height()),
        Layout::top_down(Align::Center),
        |ui| {
            ui.add_space((ui.available_height() * 0.24).max(16.0));
            let out = Empty::new(ui, id, title)
                .media_icon(icon, EmptyMediaVariant::Icon)
                .description(description)
                .show_with_content(ui, &t, |ui| add_content(ui, &t));
            (out.response, out.inner)
        },
    )
    .inner
}

pub fn show_file_table(ui: &mut egui::Ui, state: &mut AppState) {
    state.ensure_filtered_cache();

    if state.is_scanning && state.entries.is_empty() {
        let detail = match &state.scan_progress {
            Some(p) => tr!(
                "{} archivos encontrados · {} procesados ({} en caché)",
                "{} files found · {} processed ({} cached)",
                p.discovered,
                p.processed,
                p.cache_hits
            ),
            None => ts!("Descubriendo archivos…", "Finding files…").to_string(),
        };
        let frac = state.scan_progress.as_ref().and_then(|p| {
            if p.discovered > 0 {
                Some((p.processed as f32 / p.discovered as f32).clamp(0.0, 1.0))
            } else {
                None
            }
        });
        let cancel_clicked = empty_state(
            ui,
            "scanning_state",
            ts!("Escaneando la carpeta…", "Scanning the folder…"),
            &detail,
            ph::MAGNIFYING_GLASS,
            |ui, t| {
                ui.allocate_ui_with_layout(
                    egui::vec2(280.0, 0.0),
                    Layout::top_down(Align::Center),
                    |ui| match frac {
                        Some(value) => {
                            let _ = Progress::determinate(value)
                                .label(ts!("Progreso del escaneo", "Scan progress"))
                                .show(ui, t);
                        }
                        None => {
                            let _ = Progress::indeterminate("scan_indeterminate")
                                .label(ts!("Progreso del escaneo", "Scan progress"))
                                .show(ui, t);
                        }
                    },
                );
                ui.add_space(8.0);
                Button::new(ts!("Cancelar escaneo", "Cancel scan"))
                    .variant(ActionVariant::Secondary)
                    .leading_icon(ph::X)
                    .show(ui, t)
                    .clicked()
            },
        )
        .1;
        if cancel_clicked {
            state.cancel_scan();
        }
        return;
    }

    if state.entries.is_empty() {
        if state.current_folder.is_none() && state.scan_elapsed_ms.is_none() {
            let open_clicked = empty_state(
                ui,
                "initial_empty_state",
                ts!("Abre una carpeta de vídeos", "Open a folder of videos"),
                ts!("Verás cuáles se reproducen directamente en tu dispositivo y podrás limpiar sus pistas en lote, sin recodificar.", "See which ones play directly on your device and clean their tracks in batch, with no re-encoding."),
                ph::FILM_STRIP,
                |ui, t| {
                    let clicked = Button::new(ts!("Abrir carpeta", "Open folder"))
                        .leading_icon(ph::FOLDER_OPEN)
                        .show(ui, t)
                        .clicked();
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(ts!("o arrástrala hasta aquí", "or drop it here"))
                            .size(t.typography.small)
                            .color(t.colors.muted_foreground),
                    );
                    clicked
                },
            )
            .1;
            if open_clicked {
                state.start_folder_picker();
            }
        } else {
            let open_clicked = empty_state(
                ui,
                "empty_folder_state",
                ts!("Esta carpeta no tiene vídeos", "This folder has no videos"),
                ts!("Añade archivos MKV, MP4 o WebM y vuelve a abrirla, o arrastra otra carpeta aquí.", "Add MKV, MP4 or WebM files and open it again, or drop another folder here."),
                ph::FOLDER_OPEN,
                |ui, t| {
                    Button::new(ts!("Abrir carpeta", "Open folder"))
                        .leading_icon(ph::FOLDER_OPEN)
                        .show(ui, t)
                        .clicked()
                },
            )
            .1;
            if open_clicked {
                state.start_folder_picker();
            }
        }
        return;
    }

    if state.cached_filtered_indices.is_empty() {
        let clear_clicked = empty_state(
            ui,
            "no_results_state",
            ts!("Ningún archivo coincide", "No files match"),
            ts!(
                "Prueba con otra búsqueda o cambia el filtro de compatibilidad.",
                "Try another search or change the compatibility filter."
            ),
            ph::FUNNEL,
            |ui, t| {
                Button::new(ts!("Limpiar filtros", "Clear filters"))
                    .variant(ActionVariant::Secondary)
                    .leading_icon(ph::ARROWS_CLOCKWISE)
                    .show(ui, t)
                    .clicked()
            },
        )
        .1;
        if clear_clicked {
            state.search_query.clear();
            state.status_filter = StatusFilter::All;
        }
        return;
    }

    let t = tokito_ui::theme::tokens(ui.ctx());
    if state.is_scanning {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let _ = Progress::indeterminate("rescan_indeterminate")
                .label(ts!("Reescaneando la carpeta", "Rescanning the folder"))
                .show(ui, &t);
            let mut label = state
                .scan_progress
                .as_ref()
                .map(|p| format!("{}/{}", p.processed, p.discovered))
                .unwrap_or_default();
            // The list below is still the previous folder's: say which is next.
            if let Some(next) = &state.pending_scan_folder
                && state.current_folder.as_ref() != Some(next)
            {
                let name = next.file_name().unwrap_or(next.as_os_str());
                label = tr!(
                    "Abriendo {} {label}",
                    "Opening {} {label}",
                    name.to_string_lossy()
                );
            }
            if !label.is_empty() {
                ui.label(
                    RichText::new(label)
                        .size(t.typography.small)
                        .color(t.colors.muted_foreground),
                );
            }
            if Button::new(ts!("Cancelar", "Cancel"))
                .variant(ActionVariant::Ghost)
                .size(ActionSize::Sm)
                .show(ui, &t)
                .clicked()
            {
                state.cancel_scan();
            }
        });
        ui.add_space(4.0);
    }

    let available = ui.available_width();
    // The name matters most: as the table narrows, hide Tamaño, Duración,
    // Subtítulos and then Vídeo.
    let mut show_size = true;
    let mut show_duration = true;
    let mut show_subs = true;
    let mut show_video = true;
    let base_fixed = 40.0 + 140.0 + 124.0;
    let archive_min = 230.0;
    let fits = |size: bool, duration: bool, subs: bool, video: bool| -> bool {
        let mut w = base_fixed + archive_min;
        if size {
            w += 76.0;
        }
        if duration {
            w += 64.0;
        }
        if subs {
            w += 124.0;
        }
        if video {
            w += 132.0;
        }
        w <= available
    };
    if !fits(show_size, show_duration, show_subs, show_video) {
        show_size = false;
    }
    if !fits(show_size, show_duration, show_subs, show_video) {
        show_duration = false;
    }
    if !fits(show_size, show_duration, show_subs, show_video) {
        show_subs = false;
    }
    if !fits(show_size, show_duration, show_subs, show_video) {
        show_video = false;
    }

    let verdict_fit: Vec<String> = [
        CompatStatus::DirectPlay,
        CompatStatus::DirectStream,
        CompatStatus::Transcode,
        CompatStatus::Unknown,
    ]
    .iter()
    .map(|s| crate::ui::verdict_label(*s).to_string())
    .collect();

    let mut columns = vec![
        DataColumn::new("", ColumnWidth::Fixed(40.0)).unsorted(),
        DataColumn::new(ts!("Veredicto", "Verdict"), ColumnWidth::Fixed(140.0))
            .fit_values(&verdict_fit),
    ];
    let mut sort_cols: Vec<(usize, SortColumn)> = Vec::new();
    sort_cols.push((1, SortColumn::Status));
    columns.push(DataColumn::new(
        ts!("Archivo", "File"),
        ColumnWidth::Flex(110.0),
    ));
    sort_cols.push((columns.len() - 1, SortColumn::Name));
    if show_duration {
        columns.push(DataColumn::numeric(
            ts!("Duración", "Length"),
            ColumnWidth::Fixed(64.0),
        ));
        sort_cols.push((columns.len() - 1, SortColumn::Duration));
    }
    if show_size {
        columns.push(DataColumn::numeric(
            ts!("Tamaño", "Size"),
            ColumnWidth::Fixed(76.0),
        ));
        sort_cols.push((columns.len() - 1, SortColumn::Size));
    }
    if show_video {
        columns.push(DataColumn::new(
            ts!("Vídeo", "Video"),
            ColumnWidth::Fixed(132.0),
        ));
        sort_cols.push((columns.len() - 1, SortColumn::Video));
    }
    columns.push(DataColumn::new("Audio", ColumnWidth::Fixed(124.0)).unsorted());
    if show_subs {
        columns.push(
            DataColumn::new(ts!("Subtítulos", "Subtitles"), ColumnWidth::Fixed(124.0)).unsorted(),
        );
    }

    let current_col_idx = sort_cols
        .iter()
        .find(|(_, col)| *col == state.sort_column)
        .map(|(idx, _)| *idx)
        .unwrap_or(1);
    let mut sort = SortState::default();
    sort.column = current_col_idx;
    sort.dir = if state.sort_asc {
        SortDir::Asc
    } else {
        SortDir::Desc
    };
    let old_sort = (sort.column, sort.dir);

    let filtered = &state.cached_filtered_indices;
    let entries = &state.entries;
    let checked = &state.checked_paths;
    let active_path = &state.active_file_path;
    let selected_row = active_path.as_ref().and_then(|path| {
        filtered
            .iter()
            .position(|&idx| &entries[idx].media.path == path)
    });
    let reveal = state.scroll_to_active;
    state.scroll_to_active = false;

    let mut clicked_path = None;
    let mut toggled_paths = Vec::new();
    let row_count = filtered.len();

    let table_height = (ui.available_height() - t.sizes.control_sm - 18.0).max(80.0);
    let table_out = ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), table_height),
        Layout::top_down(Align::Min),
        |ui| {
            let out = data_table(
                ui,
                &t,
                "muxdesk_files_table",
                &columns,
                &mut sort,
                DataTable::new(row_count, 38.0)
                    .name(ts!("Archivos de vídeo", "Video files"))
                    .header_height(36.0)
                    .cell_padding(6.0)
                    .framed(false)
                    .scroll(true)
                    .selected(selected_row)
                    .reveal_selected(reveal),
                |row, i| {
                    let idx = filtered[i];
                    let entry = &entries[idx];
                    let mut is_checked = checked.contains(&entry.media.path);

                    row.col(|ui| {
                        // The kit draws an unlabelled box above the row's centre.
                        let cell = ui.max_rect().translate(egui::vec2(0.0, 3.0));
                        let r = ui
                            .scope_builder(egui::UiBuilder::new().max_rect(cell), |ui| {
                                tokito_ui::components::checkbox(ui, &t, &mut is_checked, "", None)
                            })
                            .inner;
                        note_table_control_focus(ui, &r);
                        if r.changed() {
                            toggled_paths.push((entry.media.path.clone(), is_checked));
                        }
                    });

                    row.col(|ui| {
                        let r = verdict_cell(ui, &t, entry.report.status);
                        r.tooltip(&t, report_tooltip(&entry.report));
                    });

                    row.col(|ui| {
                        let avail = ui.available_width();
                        let name =
                            elide_middle(ui, &entry.media.file_name, avail, t.typography.label);
                        let r = ui.add(
                            egui::Label::new(
                                RichText::new(name)
                                    .size(t.typography.label)
                                    .color(t.colors.foreground),
                            )
                            .truncate(),
                        );
                        r.tooltip(&t, entry.media.file_name.clone());
                    });

                    if show_duration {
                        row.col(|ui| {
                            ui.label(
                                RichText::new(format_duration(entry.media.duration_ms))
                                    .size(t.typography.small)
                                    .color(t.colors.subtle_foreground),
                            );
                        });
                    }

                    if show_size {
                        row.col(|ui| {
                            ui.label(
                                RichText::new(format_bytes(entry.media.size_bytes))
                                    .size(t.typography.small)
                                    .color(t.colors.subtle_foreground),
                            );
                        });
                    }

                    if show_video {
                        row.col(|ui| {
                            // A warning with tracks only means ffprobe had to read it.
                            if let Some(err) = &entry.media.parse_warning
                                && entry.media.video_tracks.is_empty()
                            {
                                let r = ui.add(
                                    egui::Label::new(
                                        RichText::new(ts!("No se puede leer", "Unreadable"))
                                            .size(t.typography.small)
                                            .color(t.colors.destructive),
                                    )
                                    .truncate(),
                                );
                                r.tooltip(&t, err.clone());
                            } else {
                                let summary = entry
                                    .media
                                    .video_tracks
                                    .first()
                                    .map(crate::ui::video_summary)
                                    .unwrap_or_default();
                                let r = ui.add(
                                    egui::Label::new(
                                        RichText::new(&summary)
                                            .size(t.typography.small)
                                            .color(t.colors.subtle_foreground),
                                    )
                                    .truncate(),
                                );
                                r.tooltip(&t, entry.media.primary_video_summary());
                            }
                        });
                    }

                    row.col(|ui| {
                        if entry.media.video_tracks.is_empty() {
                            return;
                        }
                        let (list, tip) = audio_chips(&entry.media);
                        crate::ui::chips(ui, &t, &list).tooltip(&t, tip);
                    });

                    if show_subs {
                        row.col(|ui| {
                            if entry.media.video_tracks.is_empty() {
                                return;
                            }
                            let (list, tip) = subtitle_chips(&entry.media);
                            crate::ui::chips(ui, &t, &list).tooltip(&t, tip);
                        });
                    }
                },
            );
            (out, ui.min_rect())
        },
    );
    let (table_resp, table_rect) = table_out.inner;
    ui.ctx().data_mut(|d| {
        d.insert_temp(egui::Id::unique(TABLE_RECT_KEY), table_rect);
    });

    if let Some(row_idx) = table_resp.clicked
        && let Some(&entry_idx) = filtered.get(row_idx)
    {
        clicked_path = Some(entries[entry_idx].media.path.clone());
    }

    if (sort.column, sort.dir) != old_sort
        && let Some((_, col)) = sort_cols.iter().find(|(idx, _)| *idx == sort.column)
    {
        state.sort_column = *col;
        state.sort_asc = sort.dir != SortDir::Desc;
        state.ensure_filtered_cache();
    }
    if let Some(path) = clicked_path {
        state.select_active_path(path);
        let double = ui.input(|i| {
            i.pointer
                .button_double_clicked(egui::PointerButton::Primary)
        });
        if double && !state.show_preview {
            state.toggle_preview();
        }
    }
    for (path, is_checked) in toggled_paths {
        if is_checked {
            state.checked_paths.insert(path);
        } else {
            state.checked_paths.remove(&path);
        }
        state.mark_plans_dirty();
    }

    ui.add_space(6.0);
    show_table_footer(ui, &t, state);
}

fn audio_chips(media: &MediaFile) -> (Vec<Chip>, String) {
    let list = media
        .audio_tracks
        .iter()
        .map(|a| Chip {
            text: crate::ui::chip_code(&a.language),
            strong: a.flags.default,
            outside: false,
        })
        .collect();
    let lines: Vec<String> = media
        .audio_tracks
        .iter()
        .map(|a| {
            format!(
                "{} {}{}",
                language_name(&a.language),
                a.codec.to_ascii_uppercase(),
                if a.flags.default {
                    ts!(" (por defecto)", " (default)")
                } else {
                    ""
                }
            )
        })
        .collect();
    (list, tip_or(lines, ts!("Sin audio", "No audio")))
}

fn subtitle_chips(media: &MediaFile) -> (Vec<Chip>, String) {
    let inside = media.subtitle_tracks.iter().map(|s| Chip {
        text: crate::ui::chip_code(&s.language),
        strong: s.flags.default,
        outside: false,
    });
    let outside = media.external_subtitles.iter().map(|e| Chip {
        text: crate::ui::chip_code(&e.detected_language),
        strong: false,
        outside: true,
    });
    let mut lines: Vec<String> = media
        .subtitle_tracks
        .iter()
        .map(|s| {
            format!(
                "{}{}{}",
                language_name(&s.language),
                if s.is_bitmap {
                    ts!(", de imagen", ", image-based")
                } else {
                    ""
                },
                if s.flags.default {
                    ts!(" (por defecto)", " (default)")
                } else {
                    ""
                }
            )
        })
        .collect();
    lines.extend(media.external_subtitles.iter().map(|e| {
        tr!(
            "{}, en archivo aparte: {}",
            "{}, in a separate file: {}",
            language_name(&e.detected_language),
            e.file_name
        )
    }));
    (
        inside.chain(outside).collect(),
        tip_or(lines, ts!("Sin subtítulos", "No subtitles")),
    )
}

fn tip_or(lines: Vec<String>, empty: &str) -> String {
    if lines.is_empty() {
        empty.to_string()
    } else {
        lines.join("\n")
    }
}

/// Selection and what to do with it, always in the same place.
fn show_table_footer(ui: &mut egui::Ui, t: &Tokens, state: &mut AppState) {
    crate::ui::control_row(ui, t.sizes.control_sm, false, |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let visible = state.cached_filtered_indices.clone();
        let selected = state.checked_paths.len();
        let all_checked = !visible.is_empty()
            && visible
                .iter()
                .all(|&idx| state.checked_paths.contains(&state.entries[idx].media.path));
        let mut all = all_checked;
        let label = match selected {
            0 => ts!("Seleccionar todos", "Select all").to_string(),
            n => crate::ui::count_of(
                n,
                ts!("seleccionado", "selected"),
                ts!("seleccionados", "selected"),
            ),
        };
        ui.add_space(6.0);
        if tokito_ui::components::checkbox(ui, t, &mut all, &label, None).changed() {
            for idx in visible {
                let path = state.entries[idx].media.path.clone();
                if all_checked {
                    state.checked_paths.remove(&path);
                } else {
                    state.checked_paths.insert(path);
                }
            }
            state.mark_plans_dirty();
        }
        if selected > 0 {
            if Button::new(ts!("Quitar selección", "Clear selection"))
                .variant(ActionVariant::Ghost)
                .size(ActionSize::Sm)
                .show(ui, t)
                .clicked()
            {
                state.checked_paths.clear();
                state.mark_plans_dirty();
            }
            // The batch tab has its own primary button.
            if state.right_tab != RightTab::BatchEditor {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if Button::new(ts!("Limpiar pistas", "Clean tracks"))
                        .leading_icon(ph::BROOM)
                        .size(ActionSize::Sm)
                        .show(ui, t)
                        .clicked()
                    {
                        state.right_tab = RightTab::BatchEditor;
                    }
                });
            }
        } else if ui.available_width() > 330.0 {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(ts!(
                        "Doble clic o espacio para ver un vídeo",
                        "Double-click or press Space to preview a video"
                    ))
                    .size(t.typography.small)
                    .color(t.colors.muted_foreground),
                );
            });
        }
    });
}
