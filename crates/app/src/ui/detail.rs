use crate::state::AppState;
use crate::ui::{
    BG_CARD, BORDER_SUBTLE, COLOR_INFO, COLOR_OK, COLOR_WARN, TEXT_MUTED, status_color, status_pill,
};
use eframe::egui::{self, RichText, Stroke};
use muxdesk_core::{format_bytes, format_channels, format_duration};

pub fn show_inspector(ui: &mut egui::Ui, state: &mut AppState) {
    let Some(entry) = state.active_entry() else {
        ui.vertical_centered(|ui| {
            ui.add_space(40.0);
            ui.label(
                RichText::new("Selecciona un vídeo para inspeccionar sus pistas.")
                    .color(TEXT_MUTED),
            );
        });
        return;
    };

    let media = &entry.media;
    let report = &entry.report;
    let mut open_sync = false;
    let mut open_preview = false;

    egui::ScrollArea::vertical().show(ui, |ui| {
        // File header card
        egui::Frame::new()
            .fill(BG_CARD)
            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
            .corner_radius(8.0)
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.label(RichText::new(&media.file_name).size(15.0).strong());
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{}  ·  {}  ·  {}  ·  parser: {:?}",
                            media.container.as_str().to_ascii_uppercase(),
                            format_duration(media.duration_ms),
                            format_bytes(media.size_bytes),
                            media.parser_source
                        ))
                        .size(12.0)
                        .color(TEXT_MUTED),
                    );
                });
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button("🎵 Sincronizar subtítulo")
                        .on_hover_text(
                            "Abrir panel de forma de onda y sincronización (Ctrl+Shift+S)",
                        )
                        .clicked()
                    {
                        open_sync = true;
                    }
                    if ui
                        .button("▶ Vista previa")
                        .on_hover_text("Vista previa rápida con timeline (Espacio)")
                        .clicked()
                    {
                        open_preview = true;
                    }
                });
            });

        ui.add_space(8.0);

        // DirectPlay X-Ray verdict card
        let verdict_color = status_color(report.status);
        egui::Frame::new()
            .fill(BG_CARD)
            .stroke(Stroke::new(1.0, verdict_color))
            .corner_radius(8.0)
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("DirectPlay X-Ray").strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        status_pill(ui, report.status);
                    });
                });
                ui.label(
                    RichText::new(format!("Perfil activo: {}", report.profile_name))
                        .size(11.5)
                        .color(TEXT_MUTED),
                );
                ui.add_space(4.0);
                if report.reasons.is_empty() {
                    ui.label(
                        RichText::new("✓ Reproducción directa sin transcodificar vídeo ni audio.")
                            .color(COLOR_OK)
                            .size(12.5),
                    );
                } else {
                    for reason in &report.reasons {
                        ui.label(
                            RichText::new(format!(
                                "{} {}",
                                reason.severity.emoji(),
                                reason.message
                            ))
                            .color(status_color(reason.severity))
                            .size(12.5),
                        );
                    }
                }
            });

        ui.add_space(10.0);

        // Video tracks
        section_header(ui, &format!("Vídeo ({})", media.video_tracks.len()));
        for v in &media.video_tracks {
            track_card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("#{}", v.stream_index))
                            .monospace()
                            .color(TEXT_MUTED),
                    );
                    ui.label(RichText::new(v.summary()).strong());
                    if let Some(fps) = v.fps {
                        ui.label(
                            RichText::new(format!("{fps:.2} fps"))
                                .size(11.5)
                                .color(TEXT_MUTED),
                        );
                    }
                    lang_badge(ui, &v.language);
                    if v.flags.default {
                        flag_badge(ui, "DEFAULT", COLOR_OK);
                    }
                });
                if let Some(t) = &v.title {
                    ui.label(RichText::new(t).size(11.5).color(TEXT_MUTED));
                }
            });
        }

        ui.add_space(8.0);

        // Audio tracks
        section_header(ui, &format!("Audio ({})", media.audio_tracks.len()));
        if media.audio_tracks.is_empty() {
            ui.label(
                RichText::new("Sin pistas de audio")
                    .color(TEXT_MUTED)
                    .size(12.0),
            );
        }
        for a in &media.audio_tracks {
            track_card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("#{}", a.stream_index))
                            .monospace()
                            .color(TEXT_MUTED),
                    );
                    lang_badge(ui, &a.language);
                    ui.label(
                        RichText::new(format!(
                            "{} {}",
                            a.codec.to_ascii_uppercase(),
                            a.channels
                                .map(format_channels)
                                .unwrap_or_else(|| "?".into())
                        ))
                        .strong(),
                    );
                    if let Some(sr) = a.sample_rate {
                        ui.label(
                            RichText::new(format!("{} Hz", sr))
                                .size(11.5)
                                .color(TEXT_MUTED),
                        );
                    }
                    if a.flags.default {
                        flag_badge(ui, "DEFAULT", COLOR_OK);
                    }
                    if a.flags.forced {
                        flag_badge(ui, "FORCED", COLOR_WARN);
                    }
                });
                if let Some(t) = &a.title {
                    ui.label(RichText::new(t).size(11.5).color(TEXT_MUTED));
                }
            });
        }

        ui.add_space(8.0);

        // Internal subtitles
        section_header(
            ui,
            &format!("Subtítulos internos ({})", media.subtitle_tracks.len()),
        );
        if media.subtitle_tracks.is_empty() {
            ui.label(
                RichText::new("Sin subtítulos internos")
                    .color(TEXT_MUTED)
                    .size(12.0),
            );
        }
        for s in &media.subtitle_tracks {
            track_card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("#{}", s.stream_index))
                            .monospace()
                            .color(TEXT_MUTED),
                    );
                    lang_badge(ui, &s.language);
                    ui.label(RichText::new(s.codec.to_ascii_uppercase()).strong());
                    if s.is_bitmap {
                        flag_badge(ui, "BITMAP / BURN-IN", COLOR_WARN);
                    }
                    if s.flags.default {
                        flag_badge(ui, "DEFAULT", COLOR_OK);
                    }
                    if s.flags.forced {
                        flag_badge(ui, "FORCED", COLOR_WARN);
                    }
                });
                if let Some(t) = &s.title {
                    ui.label(RichText::new(t).size(11.5).color(TEXT_MUTED));
                }
            });
        }

        ui.add_space(8.0);

        // External subtitles paired by episode/name
        section_header(
            ui,
            &format!(
                "Subtítulos externos emparejados ({})",
                media.external_subtitles.len()
            ),
        );
        if media.external_subtitles.is_empty() {
            ui.label(
                RichText::new("Ningún .srt/.ass externo detectado para este vídeo.")
                    .color(TEXT_MUTED)
                    .size(12.0),
            );
        }
        for ext in &media.external_subtitles {
            track_card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    lang_badge(ui, &ext.detected_language);
                    ui.label(RichText::new(&ext.file_name).strong().size(12.0));
                    flag_badge(ui, &ext.match_reason, COLOR_INFO);
                    if ext.forced {
                        flag_badge(ui, "FORCED", COLOR_WARN);
                    }
                });
            });
        }

        if !media.attachments.is_empty() {
            ui.add_space(8.0);
            section_header(
                ui,
                &format!("Adjuntos / Fuentes ({})", media.attachments.len()),
            );
            for att in &media.attachments {
                ui.label(
                    RichText::new(format!("• {} ({})", att.name, att.mime_type))
                        .size(11.5)
                        .color(TEXT_MUTED),
                );
            }
        }
    });

    if open_sync {
        state.show_sync_panel = true;
    }
    if open_preview && !state.show_preview {
        state.toggle_preview();
    }
}

fn section_header(ui: &mut egui::Ui, title: &str) {
    ui.label(RichText::new(title).size(13.0).strong());
    ui.add_space(2.0);
}

fn track_card(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0, BORDER_SUBTLE))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, add_contents);
    ui.add_space(4.0);
}

fn lang_badge(ui: &mut egui::Ui, lang: &str) {
    egui::Frame::new()
        .fill(egui::Color32::from_rgb(45, 52, 74))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(
                RichText::new(lang.to_ascii_uppercase())
                    .monospace()
                    .size(11.5)
                    .strong(),
            );
        });
}

fn flag_badge(ui: &mut egui::Ui, label: &str, color: egui::Color32) {
    let bg = egui::Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 30);
    egui::Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0, color))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(label).size(10.5).color(color).strong());
        });
}
