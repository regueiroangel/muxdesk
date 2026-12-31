// No console window behind the app on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use muxdesk_core::i18n::{self, Lang};
use muxdesk_core::ts;
mod state;
mod ui;

use eframe::egui;
use state::{AppState, RightTab};
use std::ffi::OsString;
use std::path::PathBuf;
use tokito_ui::components::Toaster;
use tokito_ui::{components as c, theme};

/// What the command line asks for: `muxdesk-gui [--lang en|es] [folder or video]`.
#[derive(Debug, Default, PartialEq, Eq)]
struct LaunchArgs {
    lang: Option<Lang>,
    path: Option<PathBuf>,
}

/// Unknown flags are ignored, so a desktop launcher can never stop the app from
/// opening. After `--` everything is a path, even if it starts with a dash.
fn parse_args(args: impl IntoIterator<Item = OsString>) -> LaunchArgs {
    let mut parsed = LaunchArgs::default();
    let mut args = args.into_iter().peekable();
    let mut only_paths = false;
    while let Some(arg) = args.next() {
        // Paths may not be valid UTF-8; flags always are.
        match arg.to_str().filter(|a| !only_paths && a.starts_with('-')) {
            Some("--") => only_paths = true,
            Some("--lang") => {
                let value = args.next_if(|v| !v.to_string_lossy().starts_with('-'));
                if let Some(lang) = value.and_then(|v| Lang::from_locale(v.to_str()?)) {
                    parsed.lang = Some(lang);
                }
            }
            Some(flag) => {
                if let Some(lang) = flag.strip_prefix("--lang=").and_then(Lang::from_locale) {
                    parsed.lang = Some(lang);
                }
            }
            None if parsed.path.is_none() => parsed.path = Some(arg.into()),
            None => {}
        }
    }
    parsed
}

fn window_title() -> &'static str {
    ts!(
        "muxdesk — Taller de medios sin pérdida",
        "muxdesk — Lossless media workshop"
    )
}

struct MuxdeskApp {
    state: AppState,
}

impl MuxdeskApp {
    fn new(cc: &eframe::CreationContext<'_>, initial_path: Option<PathBuf>) -> Self {
        ui::apply_studio_theme(&cc.egui_ctx);
        Self {
            state: AppState::new(initial_path),
        }
    }

    fn handle_shortcuts_and_drops(&mut self, ctx: &egui::Context) {
        let typing = ctx.text_edit_focused();
        let pressed = |key| ctx.input(|i| i.key_pressed(key));
        let command = |key| ctx.input(|i| i.modifiers.command && i.key_pressed(key));
        let plain = |key| ctx.input(|i| !i.modifiers.command && i.key_pressed(key));

        // Behind a dialog nothing reacts. The dialogs close themselves on
        // Escape; only the preview is closed from here.
        if self.state.has_modal_open() {
            if self.state.show_preview {
                if !typing && plain(egui::Key::I) {
                    self.state.set_clip_in(self.state.preview_ms);
                }
                if !typing && plain(egui::Key::O) {
                    self.state.set_clip_out(self.state.preview_ms);
                }
                if pressed(egui::Key::Escape) {
                    self.state.toggle_preview();
                }
            }
            return;
        }

        // Drag & drop folder or video file
        let dropped = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()));
        if let Some(path) = dropped {
            self.state.open_path(path);
        }

        if command(egui::Key::O) {
            self.state.start_folder_picker();
        }
        if command(egui::Key::F) {
            self.state.focus_search = true;
        }
        if pressed(egui::Key::F5) || command(egui::Key::R) {
            self.state.refresh_folder();
        }
        if !typing && ctx.input(|i| i.modifiers.shift) && command(egui::Key::S) {
            self.state.show_sync_panel = !self.state.show_sync_panel;
        }
        // Arrows belong to whatever control has the focus: a slider, a select…
        if !ctx.egui_wants_keyboard_input() {
            if pressed(egui::Key::ArrowUp) {
                self.state.navigate_selection(-1);
            } else if pressed(egui::Key::ArrowDown) {
                self.state.navigate_selection(1);
            }
        }
        if !typing && command(egui::Key::A) {
            self.state.ensure_filtered_cache();
            let visible = self.state.cached_filtered_indices.clone();
            for idx in visible {
                self.state
                    .checked_paths
                    .insert(self.state.entries[idx].media.path.clone());
            }
            self.state.mark_plans_dirty();
        }
        if pressed(egui::Key::Escape) {
            if self.state.is_scanning {
                self.state.cancel_scan();
            } else if !self.state.search_query.is_empty() {
                self.state.search_query.clear();
            }
        }
        if plain(egui::Key::Space)
            && !ui::shortcut_blocks_preview(ctx)
            && self.state.active_entry().is_some()
        {
            self.state.toggle_preview();
        }
    }

    fn render_app_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui::begin_frame_data(&ctx);
        let t = theme::tokens(&ctx);

        if let Some((msg, is_err)) = self.state.toast_message.take() {
            if is_err {
                self.state.toasts.push_error(msg);
            } else {
                self.state.toasts.push_success(msg);
            }
        }

        ui.painter().rect_filled(ui.max_rect(), 0.0, ui::ROOM);
        ui::topbar::show_topbar(ui, &mut self.state);

        // Filter tabs with live counts and the ffmpeg-only banner.
        let ffmpeg_missing = self
            .state
            .tools
            .as_ref()
            .is_some_and(|tools| !tools.ffmpeg.available);
        let has_files = !self.state.entries.is_empty();
        // In a short window the subtitle panel needs the overview's space.
        let short_sync = self.state.show_sync_panel && ctx.content_rect().height() < 700.0;
        let show_overview = has_files && !short_sync;
        if show_overview || ffmpeg_missing {
            egui::Panel::top("muxdesk_filters")
                .resizable(false)
                .show_separator_line(false)
                .frame(egui::Frame::new().inner_margin(egui::Margin {
                    left: 12,
                    right: 12,
                    top: 0,
                    bottom: 10,
                }))
                .show(ui, |ui| {
                    if show_overview {
                        ui::table::show_overview(ui, &mut self.state);
                    }
                    if ffmpeg_missing {
                        ui.add_space(6.0);
                        ui::table::show_ffmpeg_banner(ui, &self.state);
                    }
                });
        }

        // Collapsible bottom waveform + subtitle sync panel.
        if self.state.show_sync_panel {
            // Leave room for the file table in short windows; the panel scrolls.
            let max_h = (ctx.content_rect().height() * if short_sync { 0.6 } else { 0.52 })
                .clamp(220.0, 640.0);
            egui::Panel::bottom("muxdesk_sync_panel")
                .resizable(true)
                .show_separator_line(false)
                .default_size(396.0_f32.min(max_h))
                .min_size(200.0)
                .max_size(max_h)
                .frame(ui::panel_frame(egui::Margin {
                    left: 12,
                    right: 12,
                    top: 0,
                    bottom: 12,
                }))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("muxdesk_sync_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui::waveform_sync::show_sync_panel(ui, &mut self.state);
                        });
                });
        }

        // Right side panel: Detalles, Limpiar pistas, Clip. Nothing to show without files.
        if has_files {
            egui::Panel::right("muxdesk_right_panel")
                .resizable(true)
                .default_size((ctx.content_rect().width() * 0.3).clamp(350.0, 410.0))
                .min_size(350.0)
                .max_size(640.0)
                .show_separator_line(false)
                .frame(ui::panel_frame(egui::Margin {
                    left: 0,
                    right: 12,
                    top: 0,
                    bottom: 12,
                }))
                .show(ui, |ui| {
                    let mut active = match self.state.right_tab {
                        RightTab::Inspector => "detail",
                        RightTab::BatchEditor => "batch",
                        RightTab::Clips => "clip",
                    }
                    .to_string();
                    let tabs = [
                        c::TabDef::new("detail", ts!("Detalles", "Details")),
                        c::TabDef::new("batch", ts!("Limpiar pistas", "Clean tracks")),
                        c::TabDef::new("clip", "Clip"),
                    ];
                    let _ = c::Tabs::new(ui, "right_panel_tabs")
                        .variant(c::TabsVariant::Default)
                        .size(c::TabsSize::Sm)
                        .accessible_label(ts!("Panel de archivo", "File panel"))
                        .show(ui, &t, &tabs, &mut active, |ui, id| match id {
                            "detail" => ui::detail::show_inspector(ui, &mut self.state),
                            "batch" => ui::batch::show_batch_editor(ui, &mut self.state),
                            _ => ui::clips::show_clips_tab(ui, &mut self.state),
                        });
                    self.state.right_tab = match active.as_str() {
                        "batch" => RightTab::BatchEditor,
                        "clip" => RightTab::Clips,
                        _ => RightTab::Inspector,
                    };
                });
        }

        // Main center panel: virtualized file table or its states.
        egui::CentralPanel::default()
            .frame(if has_files {
                ui::panel_frame(egui::Margin {
                    left: 12,
                    right: 10,
                    top: 0,
                    bottom: 12,
                })
            } else {
                egui::Frame::new()
            })
            .show(ui, |ui| {
                ui::table::show_file_table(ui, &mut self.state);
            });

        // Preview, Jellyfin settings and backup dialogs, and toasts.
        ui::preview_modal::show_preview_modal(ui, &mut self.state);
        ui::clips::show_jellyfin_dialog(ui, &mut self.state);
        ui::topbar::show_backup_dialogs(&ctx, &mut self.state);
        ui::batch::show_no_backup_dialog(&ctx, &mut self.state);
        let _ = c::toaster(
            &ctx,
            &t,
            "muxdesk_toasts",
            &mut self.state.toasts,
            Toaster::new(ts!("Notificaciones", "Notifications")),
        );
    }
}

impl eframe::App for MuxdeskApp {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        // Cap the font atlas width so egui does not allocate a 16384x32+ RGBA buffer on modern GPUs.
        if let Some(side) = raw_input.max_texture_side.as_mut() {
            *side = (*side).min(2048);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.state.poll_events();
        self.handle_shortcuts_and_drops(&ctx);
        if std::mem::take(&mut self.state.title_dirty) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(window_title().into()));
        }

        // Keep repaints ticking smoothly while background work is active
        if self.state.has_background_work() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }

        self.render_app_ui(ui);
        self.state.release_inactive_sync_buffers();
    }
}

fn main() -> eframe::Result<()> {
    let launch = parse_args(std::env::args_os().skip(1));
    if let Some(lang) = launch.lang {
        i18n::set_lang(lang);
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(window_title())
            .with_app_id("muxdesk")
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!(
                    "../../../assets/icon/muxdesk-512.png"
                ))
                .unwrap_or_default(),
            )
            .with_inner_size([1380.0, 840.0])
            .with_min_inner_size([920.0, 560.0]),
        ..Default::default()
    };

    eframe::run_native(
        "muxdesk",
        options,
        Box::new(move |cc| Ok(Box::new(MuxdeskApp::new(cc, launch.path)))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> (Option<Lang>, Option<PathBuf>) {
        let parsed = parse_args(args.iter().map(OsString::from));
        (parsed.lang, parsed.path)
    }

    #[test]
    fn language_and_path_are_told_apart() {
        let video = Some(PathBuf::from("/path/to/video.mkv"));
        assert_eq!(parse(&[]), (None, None));
        assert_eq!(parse(&["--lang", "en"]), (Some(Lang::En), None));
        assert_eq!(parse(&["--lang=es"]), (Some(Lang::Es), None));
        assert_eq!(parse(&["/media"]), (None, Some("/media".into())));
        assert_eq!(parse(&["/path/to/video.mkv"]), (None, video.clone()));
        assert_eq!(
            parse(&["--lang", "en", "/path/to/video.mkv"]),
            (Some(Lang::En), video.clone())
        );
        assert_eq!(
            parse(&["/path/to/video.mkv", "--lang=es"]),
            (Some(Lang::Es), video)
        );
    }

    #[test]
    fn unknown_flags_and_languages_never_become_a_path() {
        let folder = Some(PathBuf::from("/media"));
        assert_eq!(parse(&["--what", "-x", "/media"]), (None, folder.clone()));
        assert_eq!(parse(&["--lang", "fr", "/media"]), (None, folder.clone()));
        assert_eq!(parse(&["--lang", "--what", "/media"]), (None, folder));
        assert_eq!(parse(&["--lang"]), (None, None));
        assert_eq!(
            parse(&["--", "--lang", "ignored"]),
            (None, Some("--lang".into()))
        );
    }
}

#[cfg(test)]
mod dialog_tests {
    use super::*;
    use std::path::Path;
    use std::sync::Arc;

    #[derive(Debug)]
    struct Dropped(PathBuf);

    impl egui::DroppedFile for Dropped {
        fn path(&self) -> &Path {
            &self.0
        }
        fn bytes(&self) -> Result<Vec<u8>, String> {
            Err("not read".into())
        }
    }

    /// An app with one selected video, deleted from disk with the struct.
    struct Fixture {
        ctx: egui::Context,
        app: MuxdeskApp,
        dir: PathBuf,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Fixture {
        fn new(tag: &str) -> Self {
            let name = format!("muxdesk_dialog_{tag}_{}", std::process::id());
            let dir = std::env::temp_dir().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("a.mkv"), "x").unwrap();
            let ctx = egui::Context::default();
            ui::apply_studio_theme(&ctx);
            let mut state = AppState::new(Some(dir.clone()));
            for _ in 0..400 {
                state.poll_events();
                if !state.has_background_work() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(state.active_entry().is_some());
            let app = MuxdeskApp { state };
            Self { ctx, app, dir }
        }

        fn frame(&mut self, input: egui::RawInput) {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1380.0, 840.0),
                )),
                ..input
            };
            let Self { ctx, app, .. } = self;
            let mut output = ctx.run_ui(input, |ui| {
                app.handle_shortcuts_and_drops(&ui.ctx().clone());
                app.render_app_ui(ui);
            });
            output.textures_delta.clear();
        }

        fn press(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
            self.frame(egui::RawInput {
                events: vec![
                    egui::Event::ModifiersChanged(modifiers),
                    egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers,
                    },
                ],
                ..Default::default()
            });
        }

        fn drop_file(&mut self) {
            let file = self.dir.join("a.mkv");
            self.frame(egui::RawInput {
                dropped_files: vec![Arc::new(Dropped(file))],
                ..Default::default()
            });
        }
    }

    #[test]
    fn nothing_behind_a_dialog_reacts_to_keys_or_drops() {
        let none = egui::Modifiers::NONE;
        let ctrl = egui::Modifiers::COMMAND;
        type Open = fn(&mut AppState);
        let dialogs: [Open; 3] = [
            |s| s.toggle_preview(),
            |s| s.open_jellyfin_dialog(),
            |s| {
                s.pending_apply_without_backup = Some(state::PendingNoBackupApply {
                    folder: s.current_folder.clone().unwrap(),
                    file_count: 1,
                });
            },
        ];
        for (i, open) in dialogs.into_iter().enumerate() {
            let mut f = Fixture::new(&format!("behind_{i}"));
            f.app.state.search_query = "a".into();
            open(&mut f.app.state);
            for (key, modifiers) in [
                (egui::Key::F5, none),
                (egui::Key::R, ctrl),
                (egui::Key::A, ctrl),
                (egui::Key::F, ctrl),
                (egui::Key::S, ctrl | egui::Modifiers::SHIFT),
            ] {
                f.press(key, modifiers);
            }
            f.drop_file();
            let state = &f.app.state;
            assert!(!state.is_scanning && state.checked_paths.is_empty());
            assert!(!state.show_sync_panel && !state.focus_search);
            assert!(state.has_modal_open(), "dialog {i} is still open");

            // Escape closes the dialog, not the search behind it.
            f.press(egui::Key::Escape, none);
            assert!(!f.app.state.has_modal_open(), "dialog {i} closed");
            assert_eq!(f.app.state.search_query, "a");
            f.press(egui::Key::Escape, none);
            assert!(f.app.state.search_query.is_empty());
            f.drop_file();
            assert!(f.app.state.is_scanning);
        }
    }

    #[test]
    fn clip_marks_work_whatever_the_preview_focuses() {
        let mut f = Fixture::new("marks");
        f.app.state.toggle_preview();
        for _ in 0..3 {
            f.frame(egui::RawInput::default());
        }
        assert!(
            f.ctx.egui_wants_keyboard_input(),
            "the dialog took the focus"
        );
        f.app.state.preview_ms = 700;
        f.press(egui::Key::I, egui::Modifiers::NONE);
        assert_eq!(f.app.state.clip_in_ms, Some(700));
        f.app.state.preview_ms = 900;
        f.press(egui::Key::O, egui::Modifiers::NONE);
        assert_eq!(f.app.state.clip_out_ms, Some(900));
    }

    #[test]
    fn opening_the_preview_does_not_read_the_waveform() {
        let mut f = Fixture::new("preview");
        f.app.state.toggle_preview();
        for _ in 0..3 {
            f.frame(egui::RawInput::default());
        }
        let state = &f.app.state;
        assert!(state.show_preview && state.sync_file_path.is_some());
        assert!(state.waveform_loading_key.is_none() && state.waveform_failed_key.is_none());

        // The sync panel is what asks for it.
        f.app.state.toggle_preview();
        f.app.state.show_sync_panel = true;
        f.frame(egui::RawInput::default());
        assert!(f.app.state.waveform_loading_key.is_some());
    }
}

#[cfg(test)]
mod headless_screenshots {
    use super::*;
    use std::collections::HashMap;
    use std::fs;
    use std::path::Path;
    use std::process::Command;
    use std::time::Duration;

    struct SoftTex {
        w: usize,
        h: usize,
        rgba: Vec<[u8; 4]>,
    }

    impl SoftTex {
        fn from_image_data(data: &egui::ImageData) -> Self {
            match data {
                egui::ImageData::Color(c) => Self {
                    w: c.width(),
                    h: c.height(),
                    rgba: c.pixels().iter().map(|p| p.to_array()).collect(),
                },
            }
        }

        fn patch(&mut self, pos: [usize; 2], data: &egui::ImageData) {
            let src = Self::from_image_data(data);
            for y in 0..src.h {
                for x in 0..src.w {
                    let dx = pos[0] + x;
                    let dy = pos[1] + y;
                    if dx < self.w && dy < self.h {
                        self.rgba[dy * self.w + dx] = src.rgba[y * src.w + x];
                    }
                }
            }
        }

        fn sample(&self, u: f32, v: f32) -> [f32; 4] {
            if self.w == 0 || self.h == 0 {
                return [1.0; 4];
            }
            let fx = (u.clamp(0.0, 1.0) * (self.w - 1) as f32).clamp(0.0, (self.w - 1) as f32);
            let fy = (v.clamp(0.0, 1.0) * (self.h - 1) as f32).clamp(0.0, (self.h - 1) as f32);
            let x0 = fx.floor() as usize;
            let y0 = fy.floor() as usize;
            let x1 = (x0 + 1).min(self.w - 1);
            let y1 = (y0 + 1).min(self.h - 1);
            let tx = fx - x0 as f32;
            let ty = fy - y0 as f32;

            let p00 = self.rgba[y0 * self.w + x0];
            let p10 = self.rgba[y0 * self.w + x1];
            let p01 = self.rgba[y1 * self.w + x0];
            let p11 = self.rgba[y1 * self.w + x1];

            let mut out = [0.0f32; 4];
            for c in 0..4 {
                let top = p00[c] as f32 * (1.0 - tx) + p10[c] as f32 * tx;
                let bot = p01[c] as f32 * (1.0 - tx) + p11[c] as f32 * tx;
                out[c] = (top * (1.0 - ty) + bot * ty) / 255.0;
            }
            out
        }
    }

    fn apply_textures(
        store: &mut HashMap<egui::TextureId, SoftTex>,
        delta: &mut egui::TexturesDelta,
    ) {
        for (id, deltas) in &delta.set {
            for img_delta in deltas {
                if let Some(pos) = img_delta.pos {
                    if let Some(tex) = store.get_mut(id) {
                        tex.patch(pos, &img_delta.image);
                    }
                } else {
                    store.insert(*id, SoftTex::from_image_data(&img_delta.image));
                }
            }
        }
        for id in &delta.free {
            store.remove(id);
        }
        delta.clear();
    }

    fn render_frame_to_png(
        ctx: &egui::Context,
        app: &mut MuxdeskApp,
        textures: &mut HashMap<egui::TextureId, SoftTex>,
        width: usize,
        height: usize,
        out_png: &Path,
    ) {
        let mut last_prims = Vec::new();
        for step in 0..8 {
            let raw_input = egui::RawInput {
                time: Some(step as f64 * 0.2),
                predicted_dt: 0.2,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width as f32, height as f32),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(raw_input, |ui| {
                app.render_app_ui(ui);
            });
            apply_textures(textures, &mut output.textures_delta);
            last_prims = ctx.tessellate(output.shapes, 1.0);
        }

        let bg = theme::tokens(ctx).colors.background;
        let mut fb = vec![[bg.r(), bg.g(), bg.b()]; width * height];

        for prim in &last_prims {
            let egui::epaint::Primitive::Mesh(mesh) = &prim.primitive else {
                continue;
            };
            let tex = textures.get(&mesh.texture_id);
            let clip_min_x = prim.clip_rect.min.x.max(0.0).floor() as i32;
            let clip_min_y = prim.clip_rect.min.y.max(0.0).floor() as i32;
            let clip_max_x = prim.clip_rect.max.x.min(width as f32).ceil() as i32;
            let clip_max_y = prim.clip_rect.max.y.min(height as f32).ceil() as i32;

            for tri in mesh.indices.as_chunks::<3>().0 {
                let v0 = &mesh.vertices[tri[0] as usize];
                let v1 = &mesh.vertices[tri[1] as usize];
                let v2 = &mesh.vertices[tri[2] as usize];

                let min_x = v0.pos.x.min(v1.pos.x).min(v2.pos.x).floor() as i32;
                let max_x = v0.pos.x.max(v1.pos.x).max(v2.pos.x).ceil() as i32;
                let min_y = v0.pos.y.min(v1.pos.y).min(v2.pos.y).floor() as i32;
                let max_y = v0.pos.y.max(v1.pos.y).max(v2.pos.y).ceil() as i32;

                let x0 = min_x.max(clip_min_x).max(0);
                let x1 = max_x.min(clip_max_x).min(width as i32 - 1);
                let y0 = min_y.max(clip_min_y).max(0);
                let y1 = max_y.min(clip_max_y).min(height as i32 - 1);
                if x0 > x1 || y0 > y1 {
                    continue;
                }

                let area = edge(v0.pos, v1.pos, v2.pos);
                if area.abs() < 1e-5 {
                    continue;
                }
                let inv_area = 1.0 / area;

                let c0 = v0.color.to_array();
                let c1 = v1.color.to_array();
                let c2 = v2.color.to_array();

                for py in y0..=y1 {
                    let cy = py as f32 + 0.5;
                    for px in x0..=x1 {
                        let p = egui::pos2(px as f32 + 0.5, cy);
                        let w0 = edge(v1.pos, v2.pos, p) * inv_area;
                        let w1 = edge(v2.pos, v0.pos, p) * inv_area;
                        let w2 = edge(v0.pos, v1.pos, p) * inv_area;
                        if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                            continue;
                        }

                        let vr =
                            (c0[0] as f32 * w0 + c1[0] as f32 * w1 + c2[0] as f32 * w2) / 255.0;
                        let vg =
                            (c0[1] as f32 * w0 + c1[1] as f32 * w1 + c2[1] as f32 * w2) / 255.0;
                        let vb =
                            (c0[2] as f32 * w0 + c1[2] as f32 * w1 + c2[2] as f32 * w2) / 255.0;
                        let va =
                            (c0[3] as f32 * w0 + c1[3] as f32 * w1 + c2[3] as f32 * w2) / 255.0;

                        let u = v0.uv.x * w0 + v1.uv.x * w1 + v2.uv.x * w2;
                        let v = v0.uv.y * w0 + v1.uv.y * w1 + v2.uv.y * w2;
                        let t = tex.map(|tx| tx.sample(u, v)).unwrap_or([1.0; 4]);

                        let sr = (vr * t[0]).clamp(0.0, 1.0);
                        let sg = (vg * t[1]).clamp(0.0, 1.0);
                        let sb = (vb * t[2]).clamp(0.0, 1.0);
                        let sa = (va * t[3]).clamp(0.0, 1.0);

                        let dst = &mut fb[py as usize * width + px as usize];
                        let inv_a = 1.0 - sa;
                        dst[0] = ((sr + (dst[0] as f32 / 255.0) * inv_a).clamp(0.0, 1.0) * 255.0)
                            .round() as u8;
                        dst[1] = ((sg + (dst[1] as f32 / 255.0) * inv_a).clamp(0.0, 1.0) * 255.0)
                            .round() as u8;
                        dst[2] = ((sb + (dst[2] as f32 / 255.0) * inv_a).clamp(0.0, 1.0) * 255.0)
                            .round() as u8;
                    }
                }
            }
        }

        let ppm_path = out_png.with_extension("ppm");
        let mut ppm = Vec::with_capacity(width * height * 3 + 32);
        ppm.extend_from_slice(format!("P6\n{width} {height}\n255\n").as_bytes());
        for px in &fb {
            ppm.extend_from_slice(px);
        }
        fs::write(&ppm_path, ppm).expect("write ppm");
        let st = Command::new("ffmpeg")
            .args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
            .arg(&ppm_path)
            .arg(out_png)
            .status()
            .expect("convert ppm to png");
        assert!(st.success(), "ffmpeg png conversion failed");
        let _ = fs::remove_file(&ppm_path);
    }

    fn edge(a: egui::Pos2, b: egui::Pos2, c: egui::Pos2) -> f32 {
        (c.x - a.x) * (b.y - a.y) - (c.y - a.y) * (b.x - a.x)
    }

    fn run_ff(args: &[&str]) {
        let out = Command::new("ffmpeg").args(args).output().expect("ffmpeg");
        assert!(
            out.status.success(),
            "ffmpeg failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn wait_for(mut check: impl FnMut() -> bool, label: &str) {
        for _ in 0..240 {
            if check() {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("timed out waiting for {label}");
    }

    fn build_demo_folder(tag: &str) -> PathBuf {
        let demo_dir =
            std::env::temp_dir().join(format!("muxdesk_ui_shots_{}_{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&demo_dir);
        fs::create_dir_all(demo_dir.join("Subs")).expect("create demo dir");

        let int_srt = demo_dir.join("_int.srt");
        fs::write(
            &int_srt,
            "1\n00:00:00,400 --> 00:00:02,000\nCosta Norte — Episodio 1\n\n2\n00:00:02,600 --> 00:00:04,600\nEl faro seguía encendido.\n",
        )
        .unwrap();
        fs::write(
            demo_dir.join("Costa Norte - S01E01 [1080p].spa.srt"),
            "1\n00:00:00,500 --> 00:00:02,100\nCosta Norte — Episodio 1\n\n2\n00:00:02,600 --> 00:00:04,600\nEl faro seguía encendido.\n",
        )
        .unwrap();
        fs::write(
            demo_dir.join("Costa Norte - S01E01 [1080p].gl.srt"),
            "1\n00:00:00,500 --> 00:00:02,100\nCosta Norte — Episodio 1\n\n2\n00:00:02,600 --> 00:00:04,600\nO faro seguía acendido.\n",
        )
        .unwrap();
        fs::write(
            demo_dir.join("Subs/Costa_Norte_1x02_spa.srt"),
            "1\n00:00:00,500 --> 00:00:03,000\nEpisodio 2 en español\n",
        )
        .unwrap();

        // Big Buck Bunny (open film)
        let bbb = demo_dir.join("Big Buck Bunny.mkv");
        run_ff(&[
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=640x360:duration=4:rate=24",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=4",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=520:duration=4",
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:a",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-preset",
            "ultrafast",
            "-c:a",
            "aac",
            "-ac",
            "2",
            "-metadata:s:a:0",
            "language=eng",
            "-metadata:s:a:0",
            "title=English",
            "-metadata:s:a:1",
            "language=spa",
            "-metadata:s:a:1",
            "title=Español",
            "-disposition:a:0",
            "default",
            "-disposition:a:1",
            "0",
            &bbb.to_string_lossy(),
        ]);

        // Sintel (open film)
        let sintel = demo_dir.join("Sintel.mkv");
        run_ff(&[
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=640x360:duration=4:rate=24",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=330:duration=4",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=550:duration=4",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=660:duration=4",
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:a",
            "-map",
            "3:a",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-preset",
            "ultrafast",
            "-c:a",
            "dca",
            "-strict",
            "-2",
            "-ac",
            "2",
            "-metadata:s:a:0",
            "language=rus",
            "-metadata:s:a:0",
            "title=Русский",
            "-metadata:s:a:1",
            "language=spa",
            "-metadata:s:a:1",
            "title=Español",
            "-metadata:s:a:2",
            "language=glg",
            "-metadata:s:a:2",
            "title=Galego",
            &sintel.to_string_lossy(),
        ]);

        // Tears of Steel (open film) — HEVC 10-bit forces a transcode verdict.
        let tos = demo_dir.join("Tears of Steel.mkv");
        run_ff(&[
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "smptebars=size=640x360:duration=2:rate=24",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=330:duration=2",
            "-c:v",
            "libx265",
            "-pix_fmt",
            "yuv420p10le",
            "-preset",
            "ultrafast",
            "-x265-params",
            "log-level=none",
            "-c:a",
            "ac3",
            "-ac",
            "6",
            "-metadata:s:a:0",
            "language=eng",
            &tos.to_string_lossy(),
        ]);

        // Costa Norte (invented series) episode 1, with internal + external subs.
        let cn1 = demo_dir.join("Costa Norte - S01E01 [1080p].mkv");
        run_ff(&[
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "gradients=size=1280x720:duration=5:rate=24:c0=0x10203f:c1=0xe8935a:nb_colors=2:x0=640:y0=0:x1=640:y1=720:speed=0.00001",
            "-f",
            "lavfi",
            "-i",
            // Speech-like bursts, so the waveform has something to align to.
            "aevalsrc='0.7*sin(880*PI*t)*(between(t,0.4,2)+between(t,2.6,4.6))*(0.2+0.8*abs(sin(9*t)*sin(23*t)))':d=5",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=520:duration=5",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=600:duration=5",
            "-i",
            &int_srt.to_string_lossy(),
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:a",
            "-map",
            "3:a",
            "-map",
            "4:s",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-preset",
            "ultrafast",
            "-c:a",
            "aac",
            "-ac",
            "2",
            "-c:s",
            "srt",
            "-metadata:s:a:0",
            "language=jpn",
            "-metadata:s:a:0",
            "title=Japanese Original",
            "-metadata:s:a:1",
            "language=eng",
            "-metadata:s:a:1",
            "title=English",
            "-metadata:s:a:2",
            "language=und",
            "-metadata:s:s:0",
            "language=eng",
            "-disposition:a:0",
            "default",
            "-disposition:a:1",
            "0",
            "-disposition:a:2",
            "0",
            &cn1.to_string_lossy(),
        ]);
        let _ = fs::remove_file(&int_srt);

        let cn2 = demo_dir.join("Costa Norte - S01E02 [1080p].mkv");
        run_ff(&[
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "smptebars=size=640x360:duration=4:rate=24",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=4",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=500:duration=4",
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:a",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-preset",
            "ultrafast",
            "-c:a",
            "aac",
            "-ac",
            "2",
            "-metadata:s:a:0",
            "language=jpn",
            "-metadata:s:a:1",
            "language=spa",
            &cn2.to_string_lossy(),
        ]);

        // Unreadable file stays listed with its error.
        fs::write(
            demo_dir.join("Costa Norte - S01E03 [1080p].mkv"),
            b"not a video",
        )
        .unwrap();

        demo_dir
    }

    fn reset_scenario(state: &mut AppState) {
        if state.show_preview {
            state.toggle_preview();
        }
        state.show_sync_panel = false;
        state.show_jellyfin_dialog = false;
        state.checked_paths.clear();
        state.plans_dirty = true;
        state.remux_outcomes.clear();
        state.expanded_log_idx = None;
        state.pending_apply_without_backup = None;
        state.pending_restore_folder_backups = false;
        state.pending_prune_folder_backups = false;
        state.search_query.clear();
        state.status_filter = state::StatusFilter::All;
        state.show_preview = false;
    }

    fn make_app(initial: Option<PathBuf>) -> (egui::Context, MuxdeskApp) {
        let ctx = egui::Context::default();
        ui::apply_studio_theme(&ctx);
        let mut app = MuxdeskApp {
            state: AppState::new(initial),
        };
        for _ in 0..160 {
            app.state.poll_events();
            if app.state.tools.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        (ctx, app)
    }

    fn shoot_size(
        shots_dir: &Path,
        demo_dir: &Path,
        width: usize,
        height: usize,
        names: &DemoNames,
    ) {
        let suffix = format!("{width}x{height}");

        // 1. Empty state on a fresh context.
        {
            let (ctx, mut app) = make_app(None);
            let mut textures = HashMap::new();
            render_frame_to_png(
                &ctx,
                &mut app,
                &mut textures,
                width,
                height,
                &shots_dir.join(format!("empty-{suffix}.png")),
            );
        }

        let (ctx, mut app) = make_app(Some(demo_dir.to_path_buf()));
        wait_for(
            || {
                app.state.poll_events();
                app.state.tools.is_some() && !app.state.is_scanning && app.state.entries.len() >= 5
            },
            "initial scan",
        );
        let mut textures = HashMap::new();
        // A profile that gives the demo files different verdicts, and a path
        // that does not leak this machine's temporary folder.
        app.state.selected_profile_idx = app
            .state
            .profiles
            .iter()
            .position(|p| p.id == "vaapi_modest")
            .expect("built-in profile");
        app.state.reevaluate_all_directplay();
        app.state.current_folder = Some(PathBuf::from("/media/Series"));

        // 2. Details.
        reset_scenario(&mut app.state);
        app.state.select_active_path(names.tears.clone());
        app.state.right_tab = RightTab::Inspector;
        render_frame_to_png(
            &ctx,
            &mut app,
            &mut textures,
            width,
            height,
            &shots_dir.join(format!("details-{suffix}.png")),
        );

        // 3. Batch with changes.
        reset_scenario(&mut app.state);
        app.state.select_active_path(names.episode1.clone());
        app.state.checked_paths.insert(names.episode1.clone());
        app.state.checked_paths.insert(names.episode2.clone());
        app.state.rule_draft.set_keep_audio_lang("eng", false);
        app.state.rule_draft.remap_from = "und".into();
        app.state.rule_draft.remap_to = "glg".into();
        app.state.rule_draft.default_sub_lang = "spa".into();
        app.state.rule_draft.attach_external_subs = true;
        app.state.sync_rule_from_draft();
        app.state.plans_dirty = true;
        app.state.right_tab = RightTab::BatchEditor;
        render_frame_to_png(
            &ctx,
            &mut app,
            &mut textures,
            width,
            height,
            &shots_dir.join(format!("batch-changes-{suffix}.png")),
        );

        // 4. Batch result: one success with backup, one failure.
        reset_scenario(&mut app.state);
        app.state.select_active_path(names.episode1.clone());
        app.state.checked_paths.insert(names.episode1.clone());
        app.state.checked_paths.insert(names.episode2.clone());
        app.state.plans_dirty = true;
        app.state.right_tab = RightTab::BatchEditor;
        app.state.remux_outcomes = vec![
            muxdesk_core::RemuxOutcome {
                source_path: names.episode1.clone(),
                engine: muxdesk_core::RemuxEngine::Ffmpeg,
                command_preview: "ffmpeg -y -i «Costa Norte - S01E01 [1080p].mkv» …".into(),
                succeeded: true,
                skipped: false,
                cancelled: false,
                backup_path: Some(names.episode1.with_extension("mkv.bak")),
                log: "Remux completado.".into(),
                error: None,
            },
            muxdesk_core::RemuxOutcome {
                source_path: names.episode2.clone(),
                engine: muxdesk_core::RemuxEngine::Ffmpeg,
                command_preview: "ffmpeg -y -i «Costa Norte - S01E02 [1080p].mkv» …".into(),
                succeeded: false,
                skipped: false,
                cancelled: false,
                backup_path: None,
                log: "Error de muxeo.".into(),
                error: Some("El archivo de salida temporal no se pudo escribir.".into()),
            },
        ];
        render_frame_to_png(
            &ctx,
            &mut app,
            &mut textures,
            width,
            height,
            &shots_dir.join(format!("batch-result-{suffix}.png")),
        );

        // Folder backups, before restoring and before cleaning.
        let backups: Vec<_> = [&names.episode1, &names.episode2]
            .into_iter()
            .map(|original| muxdesk_core::BackupEntry {
                original: original.clone(),
                backup: original.with_extension("mkv.bak"),
                meta_path: original.with_extension("mkv.bak.rollback-meta"),
                size_bytes: 734_003_200,
            })
            .collect();
        app.state.folder_restore_backups = backups.clone();
        app.state.folder_all_backups = backups;
        // Applying without a backup, asked from a tab other than the batch one.
        reset_scenario(&mut app.state);
        app.state.right_tab = RightTab::Inspector;
        app.state.pending_apply_without_backup = Some(state::PendingNoBackupApply {
            folder: PathBuf::from("/media/Series"),
            file_count: 2,
        });
        render_frame_to_png(
            &ctx,
            &mut app,
            &mut textures,
            width,
            height,
            &shots_dir.join(format!("no-backup-{suffix}.png")),
        );
        for (name, restore) in [("backups-restore", true), ("backups-clean", false)] {
            reset_scenario(&mut app.state);
            app.state.pending_restore_folder_backups = restore;
            app.state.pending_prune_folder_backups = !restore;
            render_frame_to_png(
                &ctx,
                &mut app,
                &mut textures,
                width,
                height,
                &shots_dir.join(format!("{name}-{suffix}.png")),
            );
        }

        // 5. Preview dialog.
        reset_scenario(&mut app.state);
        app.state.select_active_path(names.episode1.clone());
        app.state.right_tab = RightTab::Clips;
        app.state.set_clip_in(500);
        app.state.set_clip_out(4200);
        app.state.show_preview = true;
        app.state.preview_ms = 1200;
        app.state.request_preview_now();
        app.state.ensure_preview_frame();
        app.state.ensure_sync_subtitle();
        wait_for(
            || {
                app.state.poll_events();
                app.state.preview_frame.is_some()
                    && !app.state.preview_in_flight
                    && app.state.sync_doc.is_some()
            },
            "preview frame",
        );
        render_frame_to_png(
            &ctx,
            &mut app,
            &mut textures,
            width,
            height,
            &shots_dir.join(format!("preview-{suffix}.png")),
        );

        // 6. Subtitle sync panel.
        if app.state.show_preview {
            app.state.toggle_preview();
        }
        reset_scenario(&mut app.state);
        app.state.select_active_path(names.episode1.clone());
        app.state.right_tab = RightTab::Inspector;
        app.state.show_sync_panel = true;
        app.state.ensure_sync_subtitle();
        app.state.ensure_sync_waveform();
        wait_for(
            || {
                app.state.poll_events();
                app.state.waveform.is_some()
                    && app.state.sync_doc.is_some()
                    && !app.state.has_background_work()
            },
            "sync data",
        );
        app.state.sync_offset_ms = 250;
        app.state.sync_offset_text = "250".into();
        render_frame_to_png(
            &ctx,
            &mut app,
            &mut textures,
            width,
            height,
            &shots_dir.join(format!("sync-{suffix}.png")),
        );

        // 7. Clip tab.
        reset_scenario(&mut app.state);
        app.state.select_active_path(names.episode1.clone());
        app.state.right_tab = RightTab::Clips;
        app.state.set_clip_in(500);
        app.state.set_clip_out(4200);
        app.state.update_clip_output_suggestion();
        render_frame_to_png(
            &ctx,
            &mut app,
            &mut textures,
            width,
            height,
            &shots_dir.join(format!("clip-{suffix}.png")),
        );
    }

    struct DemoNames {
        tears: PathBuf,
        episode1: PathBuf,
        episode2: PathBuf,
    }

    // One test per window size, so they run side by side.
    #[test]
    #[ignore]
    fn capture_gui_screenshots_default_window() {
        capture(1380, 840);
    }

    #[test]
    #[ignore]
    fn capture_gui_screenshots_smallest_window() {
        capture(920, 560);
    }

    fn capture(w: usize, h: usize) {
        let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let shots_dir = repo_root.join("target/ui-shots");
        fs::create_dir_all(&shots_dir).expect("create screenshots dir");

        let demo_dir = build_demo_folder(&w.to_string());
        let names = DemoNames {
            tears: demo_dir.join("Tears of Steel.mkv"),
            episode1: demo_dir.join("Costa Norte - S01E01 [1080p].mkv"),
            episode2: demo_dir.join("Costa Norte - S01E02 [1080p].mkv"),
        };
        shoot_size(&shots_dir, &demo_dir, w, h, &names);
        let _ = fs::remove_dir_all(&demo_dir);
    }
}
