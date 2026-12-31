use crate::state::AppState;
use crate::ui::{TrackIcon, track_icon, verdict_color, video_summary, well_frame};
use eframe::egui::{self, RichText};
use muxdesk_core::{
    CompatStatus, DirectPlayReport, MediaFile, format_bytes, format_channels, format_duration,
    language_name,
};
use muxdesk_core::{tr, ts};
use tokito_ui::Tokens;
use tokito_ui::components::{ActionVariant, Badge, BadgeVariant, Button, TooltipExt};
use tokito_ui::icons::ph;

pub fn show_inspector(ui: &mut egui::Ui, state: &mut AppState) {
    let t = tokito_ui::theme::tokens(ui.ctx());
    let Some(entry) = state.active_entry() else {
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(ts!(
                        "Selecciona un vídeo para ver sus detalles.",
                        "Select a video to see its details."
                    ))
                    .size(t.typography.body)
                    .color(t.colors.muted_foreground),
                )
                .wrap(),
            );
        });
        return;
    };

    let media = entry.media.clone();
    let report = entry.report.clone();
    let mut open_preview = false;
    let mut open_sync = false;

    egui::ScrollArea::vertical()
        .id_salt("muxdesk_details_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(ui.available_width());

            ui.add(
                egui::Label::new(
                    RichText::new(&media.file_name)
                        .size(t.typography.subtitle)
                        .color(t.colors.foreground),
                )
                .wrap(),
            );
            ui.add_space(2.0);
            ui.add(
                egui::Label::new(
                    RichText::new(format!(
                        "{}, {}, {}",
                        media.container.as_str().to_ascii_uppercase(),
                        format_duration(media.duration_ms),
                        format_bytes(media.size_bytes)
                    ))
                    .size(t.typography.small)
                    .color(t.colors.muted_foreground),
                )
                .wrap(),
            );

            ui.add_space(10.0);
            verdict_card(ui, &t, &media, &report);

            ui.add_space(12.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if Button::new(ts!("Vista previa", "Preview"))
                    .leading_icon(ph::PLAY)
                    .show(ui, &t)
                    .tooltip(
                        &t,
                        ts!(
                            "Vista previa rápida con línea de tiempo (Espacio)",
                            "Quick preview with a timeline (Space)"
                        ),
                    )
                    .clicked()
                {
                    open_preview = true;
                }
                if Button::new(ts!("Sincronizar subtítulos", "Sync subtitles"))
                    .variant(ActionVariant::Secondary)
                    .leading_icon(ph::WAVEFORM)
                    .show(ui, &t)
                    .tooltip(
                        &t,
                        ts!(
                            "Panel de forma de onda y sincronización (Ctrl+Shift+S)",
                            "Waveform and sync panel (Ctrl+Shift+S)"
                        ),
                    )
                    .clicked()
                {
                    open_sync = true;
                }
            });

            ui.add_space(8.0);
            let group = |ui: &mut egui::Ui, title: &str, lines: Vec<TrackLine>| {
                if lines.is_empty() {
                    return;
                }
                ui.add_space(8.0);
                ui.label(
                    RichText::new(title)
                        .size(t.typography.label)
                        .color(t.colors.foreground),
                );
                ui.add_space(4.0);
                well_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 8.0;
                    for line in &lines {
                        track_line(ui, &t, line);
                    }
                });
            };

            group(
                ui,
                ts!("Vídeo", "Video"),
                media
                    .video_tracks
                    .iter()
                    .map(|v| TrackLine {
                        icon: TrackIcon::Video,
                        name: video_summary(v),
                        detail: match (v.width, v.height, v.fps) {
                            (Some(w), Some(h), Some(fps)) => {
                                format!("{w}×{h}, {} fps", decimal(fps, 2))
                            }
                            (Some(w), Some(h), None) => format!("{w}×{h}"),
                            _ => String::new(),
                        },
                        title: v.title.clone(),
                        default: false,
                        forced: false,
                    })
                    .collect(),
            );
            group(
                ui,
                "Audio",
                media
                    .audio_tracks
                    .iter()
                    .map(|a| TrackLine {
                        icon: TrackIcon::Audio,
                        name: language_name(&a.language),
                        detail: match a.channels {
                            Some(ch) => {
                                format!("{} {}", a.codec.to_ascii_uppercase(), format_channels(ch))
                            }
                            None => a.codec.to_ascii_uppercase(),
                        },
                        title: a.title.clone(),
                        default: a.flags.default,
                        forced: a.flags.forced,
                    })
                    .collect(),
            );
            let inside = media.subtitle_tracks.iter().map(|s| TrackLine {
                icon: TrackIcon::Subtitle,
                name: language_name(&s.language),
                detail: if s.is_bitmap {
                    tr!(
                        "{}, de imagen",
                        "{}, image-based",
                        s.codec.to_ascii_uppercase()
                    )
                } else {
                    s.codec.to_ascii_uppercase()
                },
                title: s.title.clone(),
                default: s.flags.default,
                forced: s.flags.forced,
            });
            let outside = media.external_subtitles.iter().map(|e| TrackLine {
                icon: TrackIcon::Attachment,
                name: language_name(&e.detected_language),
                detail: ts!("En archivo aparte", "In a separate file").to_string(),
                title: Some(e.file_name.clone()),
                default: false,
                forced: e.forced,
            });
            group(
                ui,
                ts!("Subtítulos", "Subtitles"),
                inside.chain(outside).collect(),
            );
            group(
                ui,
                ts!("Adjuntos", "Attachments"),
                media
                    .attachments
                    .iter()
                    .map(|att| TrackLine {
                        icon: TrackIcon::Attachment,
                        name: att.name.clone(),
                        detail: att.mime_type.clone(),
                        title: None,
                        default: false,
                        forced: false,
                    })
                    .collect(),
            );
        });

    if open_preview && !state.show_preview {
        state.toggle_preview();
    }
    if open_sync {
        state.show_sync_panel = true;
    }
}

/// The verdict and its reasons on a tint of the verdict's own colour.
fn verdict_card(ui: &mut egui::Ui, t: &Tokens, media: &MediaFile, report: &DirectPlayReport) {
    let color = verdict_color(t, report.status);
    let unreadable = media.video_tracks.is_empty();
    egui::Frame::new()
        .fill(color.gamma_multiply(0.13))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            let title = match report.status {
                _ if unreadable => ts!("No se puede leer", "Unreadable"),
                CompatStatus::DirectPlay => ts!("Se ve directamente", "Plays directly"),
                CompatStatus::DirectStream => {
                    ts!("Necesita una conversión ligera", "Needs a light conversion")
                }
                CompatStatus::Transcode => ts!("Hay que recodificarlo", "Needs re-encoding"),
                CompatStatus::Unknown => ts!("Sin verificar", "Unverified"),
            };
            ui.label(RichText::new(title).size(t.typography.body).color(color));
            let mut lines: Vec<String> = Vec::new();
            if unreadable {
                lines.push(
                    ts!(
                        "El archivo puede estar dañado o incompleto.",
                        "The file may be damaged or incomplete."
                    )
                    .to_string(),
                );
                lines.extend(media.parse_warning.clone());
            } else if report.reasons.is_empty() {
                lines.push(tr!(
                    "{} lo admite todo.",
                    "{} supports everything in it.",
                    report.profile_name
                ));
            } else {
                lines.extend(report.reasons.iter().map(|r| r.message.clone()));
            }
            for line in lines {
                ui.add(
                    egui::Label::new(
                        RichText::new(line)
                            .size(t.typography.small)
                            .color(t.colors.foreground),
                    )
                    .wrap(),
                );
            }
        });
}

struct TrackLine {
    icon: TrackIcon,
    name: String,
    detail: String,
    title: Option<String>,
    default: bool,
    forced: bool,
}

/// Icon, name and technical detail; marks on the right; its title below.
fn track_line(ui: &mut egui::Ui, t: &Tokens, line: &TrackLine) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        crate::ui::control_row(ui, 20.0, false, |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(tokito_ui::icons::icon(
                track_icon(line.icon),
                t.sizes.icon_sm,
                t.colors.muted_foreground,
            ));
            ui.add(
                egui::Label::new(
                    RichText::new(&line.name)
                        .size(t.typography.label)
                        .color(t.colors.foreground),
                )
                .truncate(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for (on, text) in [
                    (line.default, ts!("Por defecto", "Default")),
                    (line.forced, ts!("Forzado", "Forced")),
                ] {
                    if on {
                        let _ = Badge::new(text)
                            .variant(BadgeVariant::Secondary)
                            .show(ui, t);
                    }
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(&line.detail)
                                .size(t.typography.small)
                                .color(t.colors.muted_foreground),
                        )
                        .truncate(),
                    );
                });
            });
        });
        if let Some(title) = line.title.as_deref().filter(|s| !s.trim().is_empty()) {
            ui.horizontal(|ui| {
                ui.add_space(t.sizes.icon_sm + 8.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(title)
                            .size(t.typography.small)
                            .color(t.colors.muted_foreground),
                    )
                    .truncate(),
                );
            });
        }
    });
}

/// Spanish decimal with no trailing zeros: 23,98 and 24.
fn decimal(value: f32, places: usize) -> String {
    let text = format!("{value:.places$}");
    text.trim_end_matches('0')
        .trim_end_matches('.')
        .replace('.', ts!(",", "."))
}
