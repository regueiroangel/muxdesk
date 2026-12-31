use crate::state::AppState;
use crate::ui::elide_middle;
use eframe::egui::{self, Align, Layout, RichText};
use muxdesk_core::{i18n::Lang, ts};
use tokito_ui::components::{
    ActionSize, ActionVariant, Button, DropdownMenu, MenuItem, TooltipExt,
};
use tokito_ui::icons::ph;

#[derive(Clone, Copy)]
enum MenuAction {
    Refresh,
    AddProfile,
    LoadRule,
    SaveRule,
    Jellyfin,
    Language(Lang),
}

pub fn show_topbar(ui: &mut egui::Ui, state: &mut AppState) {
    let t = tokito_ui::theme::tokens(ui.ctx());
    egui::Panel::top("muxdesk_topbar")
        .resizable(false)
        .show_separator_line(false)
        .frame(
            egui::Frame::new()
                .fill(crate::ui::ROOM)
                .inner_margin(egui::Margin::symmetric(12, 10)),
        )
        .show(ui, |ui| {
            let search_w = (ui.available_width() * 0.28).clamp(200.0, 340.0);
            let path_w = (ui.available_width() - search_w - 260.0).max(120.0);

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;

                // The empty state has its own button for this.
                if state.current_folder.is_some() || !state.entries.is_empty() {
                    let open = Button::new(ts!("Abrir carpeta", "Open folder"))
                        .leading_icon(ph::FOLDER_OPEN)
                        .variant(ActionVariant::Secondary)
                        .show(ui, &t)
                        .tooltip(
                            &t,
                            ts!(
                                "Abrir una carpeta de vídeos (Ctrl+O)",
                                "Open a folder of videos (Ctrl+O)"
                            ),
                        );
                    if open.clicked() {
                        state.start_folder_picker();
                    }
                }

                // Current folder, shortened in the middle, full path in a tooltip.
                let (full_path, elided) = match &state.current_folder {
                    Some(path) => (
                        path.display().to_string(),
                        elide_middle(ui, &path.display().to_string(), path_w, t.typography.small),
                    ),
                    None => (String::new(), String::new()),
                };
                let path_color = if state.current_folder.is_some() {
                    t.colors.subtle_foreground
                } else {
                    t.colors.muted_foreground
                };
                let path_resp = ui
                    .allocate_ui_with_layout(
                        egui::vec2(path_w, t.sizes.control_md),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(elided)
                                        .size(t.typography.small)
                                        .color(path_color),
                                )
                                .extend(),
                            )
                        },
                    )
                    .response;
                if !full_path.is_empty() {
                    path_resp.tooltip(&t, full_path);
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let trigger = Button::icon(ph::DOTS_THREE)
                        .variant(ActionVariant::Ghost)
                        .size(ActionSize::Icon)
                        .name(ts!("Más opciones", "More options"))
                        .show(ui, &t)
                        .tooltip(&t, ts!("Más opciones", "More options"));
                    let out = DropdownMenu::new("topbar_overflow")
                        .label(ts!("Más opciones", "More options"))
                        .show(&trigger, &t, |m| {
                            let mut action = None;
                            if m.item(
                                MenuItem::new(ts!("Refrescar", "Refresh"))
                                    .icon(ph::ARROWS_CLOCKWISE)
                                    .shortcut("F5"),
                            )
                            .clicked()
                            {
                                action = Some(MenuAction::Refresh);
                            }
                            if m.item(
                                MenuItem::new(ts!("Añadir perfil", "Add profile"))
                                    .icon(ph::FILE_PLUS),
                            )
                            .clicked()
                            {
                                action = Some(MenuAction::AddProfile);
                            }
                            m.separator();
                            if m.item(
                                MenuItem::new(ts!("Cargar regla", "Load rule"))
                                    .icon(ph::FOLDER_OPEN),
                            )
                            .clicked()
                            {
                                action = Some(MenuAction::LoadRule);
                            }
                            if m.item(
                                MenuItem::new(ts!("Guardar regla", "Save rule"))
                                    .icon(ph::FLOPPY_DISK),
                            )
                            .clicked()
                            {
                                action = Some(MenuAction::SaveRule);
                            }
                            m.separator();
                            if m.item(
                                MenuItem::new(ts!("Ajustes de Jellyfin", "Jellyfin settings"))
                                    .icon(ph::GEAR_SIX),
                            )
                            .clicked()
                            {
                                action = Some(MenuAction::Jellyfin);
                            }
                            m.separator();
                            for lang in Lang::ALL {
                                let mut item = MenuItem::new(lang.native_name());
                                if lang == muxdesk_core::i18n::lang() {
                                    item = item.icon(ph::CHECK);
                                }
                                if m.item(item).clicked() {
                                    action = Some(MenuAction::Language(lang));
                                }
                            }
                            action
                        });
                    if let Some(Some(action)) = out.inner {
                        match action {
                            MenuAction::Refresh => {
                                if let Some(dir) = state.current_folder.clone() {
                                    state.start_scan(dir);
                                }
                            }
                            MenuAction::AddProfile => state.start_load_profile_dialog(),
                            MenuAction::LoadRule => state.start_load_rule_dialog(),
                            MenuAction::SaveRule => state.save_rule_dialog(),
                            MenuAction::Jellyfin => state.show_jellyfin_dialog = true,
                            MenuAction::Language(lang) => state.set_language(lang),
                        }
                    }
                    if state.current_folder.is_some() {
                        if !state.search_query.is_empty() {
                            let clear = Button::icon(ph::X)
                                .size(ActionSize::IconSm)
                                .variant(ActionVariant::Ghost)
                                .name(ts!("Limpiar búsqueda", "Clear search"))
                                .show(ui, &t)
                                .tooltip(&t, ts!("Limpiar búsqueda", "Clear search"));
                            if clear.clicked() {
                                state.search_query.clear();
                            }
                        }

                        // Instant search
                        let search = tokito_ui::components::search_field(
                            ui,
                            &t,
                            "topbar_search",
                            &mut state.search_query,
                            ts!(
                                "Buscar por nombre, códec o idioma",
                                "Search by name, codec or language"
                            ),
                            search_w,
                        )
                        .tooltip(
                            &t,
                            ts!(
                                "Filtrar por nombre, códec o idioma (Ctrl+F)",
                                "Filter by name, codec or language (Ctrl+F)"
                            ),
                        );
                        if state.focus_search {
                            search.request_focus();
                            state.focus_search = false;
                        }
                    }
                });
            });
        });
}
