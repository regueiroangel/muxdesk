mod state;
mod ui;

use eframe::egui;
use state::{AppState, RightTab};
use std::path::PathBuf;

struct MuxdeskApp {
    state: AppState,
}

impl MuxdeskApp {
    fn new(cc: &eframe::CreationContext<'_>, initial_folder: Option<PathBuf>) -> Self {
        ui::apply_studio_theme(&cc.egui_ctx);
        Self {
            state: AppState::new(initial_folder),
        }
    }

    fn handle_shortcuts_and_drops(&mut self, ctx: &egui::Context) {
        // Drag & drop folder or video file
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if let Some(first) = dropped.first() {
            let target_dir = if first.is_dir() {
                first.clone()
            } else {
                first
                    .parent()
                    .map(PathBuf::from)
                    .unwrap_or_else(|| first.clone())
            };
            self.state.start_scan(target_dir);
        }

        // Keyboard shortcuts
        let typing = ctx.egui_wants_keyboard_input();
        let open_folder = ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::O));
        let focus_search = ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::F));
        let refresh = ctx.input(|i| {
            i.key_pressed(egui::Key::F5) || (i.modifiers.command && i.key_pressed(egui::Key::R))
        });
        let select_all = ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::A));
        let toggle_sync =
            ctx.input(|i| i.modifiers.command && i.modifiers.shift && i.key_pressed(egui::Key::S));
        let space = ctx.input(|i| i.key_pressed(egui::Key::Space) && !i.modifiers.command);
        let key_i = ctx.input(|i| !i.modifiers.command && i.key_pressed(egui::Key::I));
        let key_o = ctx.input(|i| !i.modifiers.command && i.key_pressed(egui::Key::O));
        let arrow_up = ctx.input(|i| i.key_pressed(egui::Key::ArrowUp));
        let arrow_down = ctx.input(|i| i.key_pressed(egui::Key::ArrowDown));
        let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));

        if open_folder {
            self.state.start_folder_picker();
        }
        if focus_search {
            self.state.focus_search = true;
        }
        if refresh && let Some(dir) = self.state.current_folder.clone() {
            self.state.start_scan(dir);
        }
        if toggle_sync && !typing {
            self.state.show_sync_panel = !self.state.show_sync_panel;
        }
        if space && !typing && self.state.active_entry().is_some() {
            self.state.toggle_preview();
        }
        if !typing && self.state.show_preview {
            if key_i {
                self.state.set_clip_in(self.state.preview_ms);
            }
            if key_o {
                self.state.set_clip_out(self.state.preview_ms);
            }
        }
        if !typing && !self.state.show_preview {
            if arrow_up {
                self.state.navigate_selection(-1);
            } else if arrow_down {
                self.state.navigate_selection(1);
            }
        }
        if select_all && !typing {
            self.state.ensure_filtered_cache();
            let visible = self.state.cached_filtered_indices.clone();
            for idx in visible {
                self.state
                    .checked_paths
                    .insert(self.state.entries[idx].media.path.clone());
            }
            self.state.plans_dirty = true;
        }
        if escape {
            if self.state.show_preview {
                self.state.toggle_preview();
            } else if self.state.is_scanning {
                self.state.cancel_scan();
            } else if !self.state.search_query.is_empty() {
                self.state.search_query.clear();
            }
        }
    }
    fn render_app_ui(&mut self, ui: &mut egui::Ui) {
        ui::topbar::show_topbar(ui, &mut self.state);

        // Collapsible bottom waveform + subtitle sync panel (spans full width under topbar)
        if self.state.show_sync_panel {
            egui::Panel::bottom("muxdesk_sync_panel")
                .resizable(true)
                .default_size(368.0)
                .min_size(220.0)
                .max_size(640.0)
                .show(ui, |ui| {
                    ui::waveform_sync::show_sync_panel(ui, &mut self.state);
                });
        }

        // Right side panel: Inspector, Batch Rule Editor & Clips/Jellyfin
        egui::Panel::right("muxdesk_right_panel")
            .resizable(true)
            .default_size(430.0)
            .min_size(320.0)
            .max_size(680.0)
            .show(ui, |ui| {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(
                        &mut self.state.right_tab,
                        RightTab::Inspector,
                        "🔍 Inspección & X-Ray",
                    );
                    let batch_label = if self.state.checked_paths.is_empty() {
                        "⚙ Lote & Dry-Run".to_string()
                    } else {
                        format!("⚙ Lote & Dry-Run ({})", self.state.checked_paths.len())
                    };
                    ui.selectable_value(
                        &mut self.state.right_tab,
                        RightTab::BatchEditor,
                        batch_label,
                    );
                    ui.selectable_value(
                        &mut self.state.right_tab,
                        RightTab::Clips,
                        "✂ Clips & Jellyfin",
                    );
                });
                ui.separator();

                match self.state.right_tab {
                    RightTab::Inspector => ui::detail::show_inspector(ui, &mut self.state),
                    RightTab::BatchEditor => ui::batch::show_batch_editor(ui, &mut self.state),
                    RightTab::Clips => ui::clips::show_clips_tab(ui, &mut self.state),
                }
            });

        // Main center panel: virtualized file-first table
        egui::CentralPanel::default().show(ui, |ui| {
            ui::table::show_file_table(ui, &mut self.state);
        });

        // Floating quick preview window (Space)
        ui::preview_modal::show_preview_modal(ui, &mut self.state);
    }
}

impl eframe::App for MuxdeskApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.state.poll_events();
        self.handle_shortcuts_and_drops(&ctx);

        // Keep repaints ticking smoothly while background work is active
        if self.state.has_background_work() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }

        self.render_app_ui(ui);
    }
}

fn main() -> eframe::Result<()> {
    let initial_folder = std::env::args().nth(1).map(PathBuf::from);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("muxdesk — Lossless Media Workshop")
            .with_inner_size([1340.0, 820.0])
            .with_min_inner_size([920.0, 560.0]),
        ..Default::default()
    };

    eframe::run_native(
        "muxdesk",
        options,
        Box::new(move |cc| Ok(Box::new(MuxdeskApp::new(cc, initial_folder)))),
    )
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

        let mut fb = vec![[16u8, 18u8, 24u8]; width * height];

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

                        // egui vertex colors are premultiplied sRGBA
                        let vr = (c0[0] as f32 * w0 + c1[0] as f32 * w1 + c2[0] as f32 * w2) / 255.0;
                        let vg = (c0[1] as f32 * w0 + c1[1] as f32 * w1 + c2[1] as f32 * w2) / 255.0;
                        let vb = (c0[2] as f32 * w0 + c1[2] as f32 * w1 + c2[2] as f32 * w2) / 255.0;
                        let va = (c0[3] as f32 * w0 + c1[3] as f32 * w1 + c2[3] as f32 * w2) / 255.0;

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

    #[test]
    #[ignore]
    fn capture_gui_screenshots() {
        let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let shots_dir = repo_root.join("assets/screenshots");
        fs::create_dir_all(&shots_dir).expect("create screenshots dir");

        let demo_dir = std::env::temp_dir().join(format!("muxdesk_shots_{}", std::process::id()));
        let _ = fs::remove_dir_all(&demo_dir);
        fs::create_dir_all(demo_dir.join("Subs")).expect("create demo dir");

        // Build 5 realistic synthetic videos
        let int_srt = demo_dir.join("_int.srt");
        fs::write(
            &int_srt,
            "1\n00:00:00,400 --> 00:00:02,000\nBeyond Journey's End — Episode 1\n\n2\n00:00:02,600 --> 00:00:04,600\nTen years after defeating the Demon King.\n",
        )
        .unwrap();
        fs::write(
            demo_dir.join("Frieren - S01E01 [1080p].spa.srt"),
            "1\n00:00:00,500 --> 00:00:02,100\nTras el final del viaje — Episodio 1\n\n2\n00:00:02,600 --> 00:00:04,600\nDiez años después de derrotar al Rey Demonio.\n",
        )
        .unwrap();
        fs::write(
            demo_dir.join("Frieren - S01E01 [1080p].gl.srt"),
            "1\n00:00:00,500 --> 00:00:02,100\nAlén da fin da viaxe — Episodio 1\n\n2\n00:00:02,600 --> 00:00:04,600\nDez anos despois de derrotar o Rei Demo.\n",
        )
        .unwrap();

        let frieren1 = demo_dir.join("Frieren - S01E01 [1080p].mkv");
        run_ff(&[
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=640x360:duration=5:rate=24",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=5,volume='if(between(t,0.5,2.1)+between(t,2.6,4.6),0.9,0.06)':eval=frame",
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
            &frieren1.to_string_lossy(),
        ]);
        let _ = fs::remove_file(&int_srt);

        let frieren2 = demo_dir.join("Frieren - S01E02 [1080p].mkv");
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
            &frieren2.to_string_lossy(),
        ]);
        fs::write(
            demo_dir.join("Subs/Frieren_1x02_spa.srt"),
            "1\n00:00:00,500 --> 00:00:03,000\nEpisodio 2 en español\n",
        )
        .unwrap();

        let concert = demo_dir.join("Concert.Live.2025.FLAC.7.1.mkv");
        run_ff(&[
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=640x360:duration=3:rate=24",
            "-f",
            "lavfi",
            "-i",
            "anoisesrc=color=pink:duration=3:a=0.3",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-preset",
            "ultrafast",
            "-c:a",
            "flac",
            "-ac",
            "8",
            "-metadata:s:a:0",
            "language=eng",
            "-metadata:s:a:0",
            "title=Surround 7.1",
            &concert.to_string_lossy(),
        ]);

        let dune = demo_dir.join("Dune.Part.Two.2024.HEVC.10bit.mkv");
        run_ff(&[
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=640x360:duration=2:rate=24",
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
            &dune.to_string_lossy(),
        ]);

        let trailer = demo_dir.join("Trailer.WebSafe.mp4");
        run_ff(&[
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "rgbtestsrc=size=640x360:duration=3:rate=24",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=3",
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
            "language=spa",
            &trailer.to_string_lossy(),
        ]);

        let ctx = egui::Context::default();
        ui::apply_studio_theme(&ctx);
        let mut app = MuxdeskApp {
            state: AppState::new(Some(demo_dir.clone())),
        };
        let mut textures = HashMap::new();

        // Wait for startup tool detection + directory scan
        for _ in 0..80 {
            app.state.poll_events();
            if app.state.tools.is_some() && !app.state.is_scanning && !app.state.entries.is_empty()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }

        // Shot 1: Main Explorer + DirectPlay X-Ray Inspector (select Dune HEVC 10-bit 🔴)
        app.state.select_active_path(dune.clone());
        app.state.right_tab = RightTab::Inspector;
        render_frame_to_png(
            &ctx,
            &mut app,
            &mut textures,
            1380,
            840,
            &shots_dir.join("01-inspector-xray.png"),
        );

        // Shot 2: Bottom GPU Waveform + Visual Subtitle Sync on Frieren E01
        app.state.select_active_path(frieren1.clone());
        app.state.show_sync_panel = true;
        app.state.ensure_sync_data();
        for _ in 0..80 {
            app.state.poll_events();
            if !app.state.has_background_work() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        app.state.sync_offset_ms = 250;
        render_frame_to_png(
            &ctx,
            &mut app,
            &mut textures,
            1380,
            840,
            &shots_dir.join("02-waveform-sync.png"),
        );

        // Shot 3: Batch Rule Editor & Dry-Run Diff Preview (select Frieren E01 & E02)
        app.state.show_sync_panel = false;
        app.state.checked_paths.insert(frieren1.clone());
        app.state.checked_paths.insert(frieren2.clone());
        app.state.plans_dirty = true;
        app.state.right_tab = RightTab::BatchEditor;
        render_frame_to_png(
            &ctx,
            &mut app,
            &mut textures,
            1380,
            840,
            &shots_dir.join("03-batch-dryrun.png"),
        );

        // Shot 4: Space Quick Preview Modal + Clips & Jellyfin tab
        app.state.right_tab = RightTab::Clips;
        app.state.set_clip_in(500);
        app.state.set_clip_out(4200);
        app.state.toggle_preview();
        app.state.preview_ms = 1200;
        app.state.request_preview_now();
        app.state.ensure_preview_frame();
        for _ in 0..80 {
            app.state.poll_events();
            if !app.state.has_background_work() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        render_frame_to_png(
            &ctx,
            &mut app,
            &mut textures,
            1380,
            840,
            &shots_dir.join("04-preview-clips.png"),
        );

        let _ = fs::remove_dir_all(&demo_dir);
    }
}
