use crate::state::{AppState, StatusFilter};
use crate::ui::{ACCENT_VIOLET, BG_CARD, COLOR_ERR, COLOR_OK, COLOR_WARN, TEXT_MUTED};
use eframe::egui::{self, Color32, RichText};
use std::path::PathBuf;

pub fn show_topbar(ui: &mut egui::Ui, state: &mut AppState) {
    egui::Panel::top("muxdesk_topbar")
        .resizable(false)
        .frame(
            egui::Frame::new()
                .fill(crate::ui::BG_PANEL)
                .inner_margin(egui::Margin::symmetric(12, 8)),
        )
        .show(ui, |ui| {
            // Row 1: Brand + Folder bar + Profile selector
            ui.horizontal(|ui| {
                egui::Frame::new()
                    .fill(ACCENT_VIOLET)
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(8, 3))
                    .show(ui, |ui| {
                        ui.label(RichText::new("M").strong().color(Color32::WHITE));
                    });
                ui.label(RichText::new("muxdesk").size(17.0).strong());
                ui.separator();

                // Folder path bar
                let path_resp = ui.add(
                    egui::TextEdit::singleline(&mut state.folder_input)
                        .hint_text("Ruta de carpeta o arrastra una carpeta aquí...")
                        .desired_width(310.0),
                );
                if path_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let p = PathBuf::from(state.folder_input.trim());
                    state.start_scan(p);
                }

                if ui
                    .button("Abrir carpeta…")
                    .on_hover_text("Ctrl+O")
                    .clicked()
                {
                    state.start_folder_picker();
                }

                if state.is_scanning {
                    if ui
                        .button(RichText::new("Cancelar escaneo").color(COLOR_WARN))
                        .clicked()
                    {
                        state.cancel_scan();
                    }
                } else if ui
                    .button("Refrescar")
                    .on_hover_text("F5 / Ctrl+R")
                    .clicked()
                    && let Some(dir) = state.current_folder.clone()
                {
                    state.start_scan(dir);
                }

                ui.separator();

                // DirectPlay Profile Selector
                ui.label(RichText::new("DirectPlay X-Ray:").color(TEXT_MUTED));
                let current_name = state.active_profile().name.clone();
                let mut changed_profile = false;
                egui::ComboBox::from_id_salt("dp_profile_combo")
                    .selected_text(current_name)
                    .width(235.0)
                    .show_ui(ui, |ui| {
                        for (idx, prof) in state.profiles.iter().enumerate() {
                            if ui
                                .selectable_value(&mut state.selected_profile_idx, idx, &prof.name)
                                .changed()
                            {
                                changed_profile = true;
                            }
                        }
                    });
                if changed_profile {
                    state.reevaluate_all_directplay();
                }

                if ui
                    .button("+ Perfil TOML")
                    .on_hover_text("Cargar perfil DirectPlay personalizado desde TOML o JSON")
                    .clicked()
                {
                    state.start_load_profile_dialog();
                }
            });

            ui.add_space(4.0);

            // Row 2: Instant search + Status filter pills + Scan progress
            ui.horizontal(|ui| {
                let search_edit = ui.add(
                    egui::TextEdit::singleline(&mut state.search_query)
                        .hint_text("Filtrar por nombre, códec, idioma… (Ctrl+F)")
                        .desired_width(280.0),
                );
                if state.focus_search {
                    search_edit.request_focus();
                    state.focus_search = false;
                }
                if !state.search_query.is_empty() && ui.small_button("✕").clicked() {
                    state.search_query.clear();
                }

                ui.separator();
                ui.selectable_value(&mut state.status_filter, StatusFilter::All, "Todos");
                ui.selectable_value(
                    &mut state.status_filter,
                    StatusFilter::DirectPlay,
                    RichText::new("🟢 DirectPlay").color(COLOR_OK),
                );
                ui.selectable_value(
                    &mut state.status_filter,
                    StatusFilter::DirectStream,
                    RichText::new("🟡 Remux/Audio").color(COLOR_WARN),
                );
                ui.selectable_value(
                    &mut state.status_filter,
                    StatusFilter::Transcode,
                    RichText::new("🔴 Transcode").color(COLOR_ERR),
                );

                ui.separator();

                let sync_label = if state.show_sync_panel {
                    "🎵 Ocultar sincronía"
                } else {
                    "🎵 Sincronizar subtítulo"
                };
                if ui
                    .button(sync_label)
                    .on_hover_text("Panel de forma de onda y sincronización de subtítulos (Ctrl+Shift+S)")
                    .clicked()
                {
                    state.show_sync_panel = !state.show_sync_panel;
                }

                if ui
                    .button(if state.show_preview {
                        "▶ Cerrar preview"
                    } else {
                        "▶ Vista previa"
                    })
                    .on_hover_text("Vista previa rápida con timeline (Espacio)")
                    .clicked()
                {
                    state.toggle_preview();
                }

                if state.is_scanning {
                    ui.separator();
                    ui.spinner();
                    if let Some(p) = &state.scan_progress {
                        ui.label(
                            RichText::new(format!(
                                "Escaneando {}/{} (caché: {}) {}",
                                p.processed, p.discovered, p.cache_hits, p.current_file
                            ))
                            .color(TEXT_MUTED),
                        );
                    } else {
                        ui.label(RichText::new("Descubriendo archivos…").color(TEXT_MUTED));
                    }
                }
            });

            // Optional startup tool detection banner (non-blocking, graceful degradation)
            if state.show_tool_banner
                && let Some(tools) = state.tools.clone()
            {
                let missing = tools.missing_tools();
                ui.add_space(4.0);
                egui::Frame::new()
                    .fill(BG_CARD)
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(10, 5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            tool_chip(ui, "ffmpeg", tools.ffmpeg.available, "remux general / stream-copy");
                            tool_chip(ui, "mkvmerge", tools.mkvmerge.available, "remux nativo MKV");
                            tool_chip(ui, "alass", tools.alass.available, "auto-alineación subtítulos");

                            if !missing.is_empty() {
                                ui.separator();
                                ui.label(
                                    RichText::new(format!(
                                        "Faltan: {} — inspección DirectPlay y dry-run siguen al 100%",
                                        missing.join(", ")
                                    ))
                                    .size(11.5)
                                    .color(TEXT_MUTED),
                                );
                            }

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("Ocultar").clicked() {
                                    state.show_tool_banner = false;
                                }
                            });
                        });
                    });
            }

            if let Some((msg, is_err)) = state.toast_message.clone() {
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    let color = if is_err { COLOR_ERR } else { COLOR_OK };
                    ui.label(RichText::new(msg).color(color).size(12.0));
                    if ui.small_button("✕").clicked() {
                        state.toast_message = None;
                    }
                });
            }
        });
}

fn tool_chip(ui: &mut egui::Ui, name: &str, available: bool, purpose: &str) {
    let (icon, color) = if available {
        ("✓", COLOR_OK)
    } else {
        ("○", COLOR_WARN)
    };
    ui.label(
        RichText::new(format!("{icon} {name}"))
            .size(12.0)
            .color(color),
    )
    .on_hover_text(if available {
        format!("{name} detectado ({purpose})")
    } else {
        format!("{name} no instalado — opcional para: {purpose}")
    });
}
