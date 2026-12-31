//! Cut a clip: start, end, format and where to write it.
//! `docs/dev/rune-ui.md`, "Cut a clip".

use rune::{El, ScrollSpec, TextEdit, Tx, col, el, row, text};
use rune_kit::{
    Button, ButtonVariant, Callout, ControlSize, Field, Kit, RadioGroup, RadioItem, Select,
    SelectAppearance, TextInput,
};

use crate::backend::{Error, ErrorKind};
use crate::format;
use crate::i18n;
use crate::model::*;
use crate::screens::preview;
use crate::shell::{self, Room};
use crate::state::{JobKind, Page, State};
use crate::theme::{self, space};
use crate::widgets::{self, Blank};

pub(crate) struct Screen {
    pub file: Option<FileId>,
    start: TextEdit,
    end: TextEdit,
    preset: ClipPreset,
    audio: Option<u32>,
    output: TextEdit,
    output_auto: bool,
    suggest_seq: u64,
    suggest_pending: bool,
    suggest_error: Option<Error>,
    audio_open: bool,
    job: Option<JobId>,
    cancelling: bool,
    stage: String,
    outcome: Option<Outcome>,
}

#[derive(Clone)]
enum Outcome {
    Done(ClipResult),
    Cancelled,
    Failed(Error),
}

impl Default for Screen {
    fn default() -> Self {
        Self {
            file: None,
            start: TextEdit::new(""),
            end: TextEdit::new(""),
            preset: ClipPreset::Copy,
            audio: None,
            output: TextEdit::new(""),
            output_auto: true,
            suggest_seq: 0,
            suggest_pending: false,
            suggest_error: None,
            audio_open: false,
            job: None,
            cancelling: false,
            stage: String::new(),
            outcome: None,
        }
    }
}

/// Opens the screen, with the part marked in the preview when there is one.
pub(crate) fn open(s: &mut State, file: FileId, _tx: &mut Tx) {
    let marks = &s.preview.marks;
    let range = marks.range().filter(|_| marks.file.as_ref() == Some(&file));
    let duration = s.library.file(&file).and_then(|f| f.duration_ms);
    let (start_text, end_text) = match range {
        Some((start, end)) if end > start => (format_timecode(start), format_timecode(end)),
        _ => (
            format_timecode(0),
            duration.map(format_timecode).unwrap_or_default(),
        ),
    };
    s.clip = Screen {
        file: Some(file),
        start: TextEdit::new(start_text),
        end: TextEdit::new(end_text),
        ..Screen::default()
    };
    s.page = Page::Clip;
    request_suggest(s, true);
}

/// Asks the backend for a free name for the current video and format.
fn request_suggest(s: &mut State, clear: bool) {
    let Some(file) = s.clip.file.clone() else {
        return;
    };
    let preset = s.clip.preset;
    s.clip.suggest_seq += 1;
    let seq = s.clip.suggest_seq;
    s.clip.suggest_pending = true;
    s.clip.suggest_error = None;
    if clear {
        s.clip.output.clear();
    }
    let asked_file = file.clone();
    let reply = s.reply(move |s, answer: crate::Result<String>, _| {
        if s.clip.suggest_seq != seq {
            return;
        }
        s.clip.suggest_pending = false;
        match answer {
            Ok(path) => {
                if s.clip.output_auto
                    && s.clip.file.as_ref() == Some(&asked_file)
                    && s.clip.preset == preset
                {
                    s.clip.output.replace_text(path);
                }
            }
            Err(error) => s.clip.suggest_error = Some(error),
        }
    });
    s.backend.suggest_clip(file, preset, reply);
}

fn pick_preset(s: &mut State, preset: ClipPreset) {
    if s.clip.preset == preset {
        return;
    }
    s.clip.preset = preset;
    s.clip.outcome = None;
    if s.clip.output_auto {
        request_suggest(s, false);
    }
}

fn pick_audio(s: &mut State, value: Option<u32>) {
    s.clip.audio = value;
    s.clip.audio_open = false;
}

fn start_export(s: &mut State) {
    if s.clip.job.is_some() {
        return;
    }
    let Some(file) = s.clip.file.clone() else {
        return;
    };
    let times = read_times(s.lang(), &s.clip.start.text, &s.clip.end.text);
    let Some((start_ms, end_ms)) = times.range else {
        return;
    };
    let output = s.clip.output.text.trim().to_owned();
    if output.is_empty() {
        return;
    }
    let request = ClipRequest {
        file,
        start_ms,
        end_ms,
        preset: s.clip.preset,
        audio: s.clip.audio,
        output,
        lang: s.lang(),
    };
    s.clip.outcome = None;
    s.clip.cancelling = false;
    let preparing = s
        .t("Preparing export…", "Preparando exportación…")
        .to_owned();
    s.clip.stage = preparing;
    let job = s.job(JobKind::Clip, |s, id, answer, _| {
        if s.clip.job != Some(id) {
            return;
        }
        s.clip.job = None;
        s.clip.cancelling = false;
        s.clip.stage.clear();
        s.clip.outcome = Some(match answer {
            Ok(result) => Outcome::Done(result),
            Err(error) if error.kind == ErrorKind::Cancelled => Outcome::Cancelled,
            Err(error) => Outcome::Failed(error),
        });
    });
    s.clip.job = Some(job.id);
    s.backend.clip(request, job);
}

fn cancel_export(s: &mut State) {
    if let Some(id) = s.clip.job {
        s.clip.cancelling = true;
        s.cancel(id);
    }
}

fn cut_another(s: &mut State) {
    s.clip.outcome = None;
    s.clip.output_auto = true;
    s.clip.suggest_error = None;
    request_suggest(s, true);
}

pub(crate) fn view(s: &State, k: &Kit, room: Room, layer: &mut Vec<El>) -> El {
    let back = Button::new(s.t("Back", "Volver"))
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut State| s.page = Page::Library)
        .build(k)
        .key("back");
    let Some(file) = s
        .clip
        .file
        .as_ref()
        .and_then(|id| s.library.file(id))
        .cloned()
    else {
        let message = Blank {
            title: s.t(
                "Select a video to cut a clip.",
                "Selecciona un vídeo para cortar un clip.",
            ),
            body: s.t(
                "Open a video from the library and choose Cut a clip.",
                "Abre un vídeo de la biblioteca y elige Cortar un clip.",
            ),
            detail: "",
            action: None,
        }
        .build(k);
        return col()
            .key("clip")
            .w_full()
            .h_full()
            .min_h(0.0)
            .gap(space::M)
            .child(row().w_full().child(back))
            .child(message.grow(1.0).min_h(0.0));
    };

    let lang = s.lang();
    let title = match lang {
        Lang::En => format!("Cut a clip from {}", file.name),
        Lang::Es => format!("Cortar un clip de {}", file.name),
    };
    let length = match file.duration_ms {
        Some(ms) => match lang {
            Lang::En => format!("Length {}", format::duration(Some(ms))),
            Lang::Es => format!("Duración {}", format::duration(Some(ms))),
        },
        None => s.t("Unknown length", "Duración desconocida").to_owned(),
    };
    let header = col()
        .key("clip-header")
        .w_full()
        .gap(space::XS)
        .child(
            row()
                .w_full()
                .gap(space::S)
                .items_center()
                .flex_wrap()
                .child(back)
                .child(
                    text(title)
                        .key("clip-title")
                        .role("heading")
                        .font(theme::headline(k, room.narrow()))
                        .color(k.c.text_base)
                        .wrap_anywhere()
                        .grow(1.0)
                        .min_w(0.0),
                ),
        )
        .child(
            text(length)
                .key("clip-video-length")
                .font(k.ty.text_small)
                .color(k.c.text_muted)
                .wrap()
                .max_w_full(),
        );

    let exporting = s.clip.job.is_some();
    let succeeded = matches!(s.clip.outcome, Some(Outcome::Done(_)));
    let locked = exporting || succeeded;
    let times = read_times(lang, &s.clip.start.text, &s.clip.end.text);

    let form = col()
        .key("clip-form")
        .w_full()
        .gap(space::L)
        .child(times_row(s, &file, k, room, &times, locked, layer))
        .child(audio_row(s, &file, k, locked, layer))
        .child(format_section(s, &times, k, locked))
        .child(output_section(s, k, locked))
        .child(export_section(s, k, room, exporting, &times, locked));

    col()
        .key("clip")
        .w_full()
        .h_full()
        .min_h(0.0)
        .gap(space::M)
        .child(header)
        .child(
            col()
                .key("clip-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(col().w_full().max_w(900.0).padding(space::XS).child(form)),
        )
}

fn times_row(
    s: &State,
    file: &MediaFile,
    k: &Kit,
    room: Room,
    times: &Times,
    locked: bool,
    layer: &mut Vec<El>,
) -> El {
    let start_field = Field::new()
        .label(s.t("Start", "Inicio"))
        .error_opt(times.start_err.as_deref())
        .control(
            TextInput::new(&s.clip.start)
                .label(s.t("Start", "Inicio"))
                .placeholder("00:00:00.000")
                .width(None)
                .invalid(times.start_err.is_some())
                .disabled(locked)
                .on_edit(|s: &mut State| &mut s.clip.start)
                .build(k)
                .key("clip-start"),
        )
        .build(k);
    let end_field = Field::new()
        .label(s.t("End", "Fin"))
        .error_opt(times.end_err.as_deref())
        .control(
            TextInput::new(&s.clip.end)
                .label(s.t("End", "Fin"))
                .placeholder("00:00:00.000")
                .width(None)
                .invalid(times.end_err.is_some())
                .disabled(locked)
                .on_edit(|s: &mut State| &mut s.clip.end)
                .build(k)
                .key("clip-end"),
        )
        .build(k);
    let length_text = times
        .range
        .map(|(start, end)| clip_length(s.lang(), end - start))
        .unwrap_or_default();
    let length = text(length_text)
        .key("clip-length")
        .font(k.ty.body_medium)
        .color(k.c.text_base);
    let file_id = file.id.clone();
    let preview = Button::new(s.t("See in preview", "Ver en vista previa"))
        .variant(ButtonVariant::Neutral)
        .disabled(locked)
        .on_press(move |s: &mut State, tx: &mut Tx| preview::open(s, file_id.clone(), tx))
        .build(k)
        .key("clip-preview");

    if room.narrow() {
        col()
            .key("clip-times")
            .w_full()
            .gap(space::M)
            .child(start_field)
            .child(end_field)
            .child(
                row()
                    .w_full()
                    .gap(space::M)
                    .items_center()
                    .flex_wrap()
                    .child(length)
                    .child(el().grow(1.0))
                    .child(preview),
            )
    } else {
        let _ = layer;
        row()
            .key("clip-times")
            .w_full()
            .gap(space::M)
            .items_start()
            .child(col().w(220.0).min_w(0.0).child(start_field))
            .child(col().w(220.0).min_w(0.0).child(end_field))
            .child(
                col()
                    .pt(space::XL)
                    .min_h(0.0)
                    .child(row().h(32.0).items_center().child(length)),
            )
            .child(el().grow(1.0))
            .child(col().pt(space::XL).min_h(0.0).child(preview))
    }
}

fn audio_row(s: &State, file: &MediaFile, k: &Kit, locked: bool, layer: &mut Vec<El>) -> El {
    let lang = s.lang();
    let tracks = audio_options(lang, file);
    let automatic = s
        .t("Automatic (first track)", "Automática (primera pista)")
        .to_owned();
    let mut labels = vec![automatic.clone()];
    labels.extend(tracks.iter().map(|(label, _)| label.clone()));
    let current = match s.clip.audio {
        None => automatic.as_str(),
        Some(index) => tracks
            .iter()
            .find(|(_, value)| *value == index)
            .map(|(label, _)| label.as_str())
            .unwrap_or(automatic.as_str()),
    };
    let tracks_for_choose = tracks.clone();
    let select = Select::new("clip-audio", &labels)
        .label(s.t("Audio", "Audio"))
        .appearance(SelectAppearance::Field)
        .current(Some(current))
        .open(s.clip.audio_open)
        .disabled(locked)
        .on_toggle(|s: &mut State| s.clip.audio_open = !s.clip.audio_open)
        .on_close(|s: &mut State| s.clip.audio_open = false)
        .on_choose(move |s: &mut State, label: &str, _: &mut Tx| {
            let value = tracks_for_choose
                .iter()
                .find(|(text, _)| text == label)
                .map(|(_, value)| *value);
            pick_audio(s, value);
        })
        .fill()
        .build(k, layer);
    let control = if file.audio.is_empty() {
        text(s.t("No audio tracks", "Sin pistas de audio"))
            .font(k.ty.text_small)
            .color(k.c.text_muted)
    } else {
        select
    };
    row()
        .key("clip-audio-row")
        .w_full()
        .gap(space::S)
        .items_center()
        .child(
            text(s.t("Audio", "Audio"))
                .font(k.ty.text_small)
                .color(k.c.text_muted)
                .w(64.0),
        )
        .child(col().grow(1.0).min_w(0.0).child(control))
}

fn format_section(s: &State, times: &Times, k: &Kit, locked: bool) -> El {
    let lang = s.lang();
    let discord_note = match times.range {
        Some((start, end)) => {
            let (video, audio) = discord_bitrates(end - start);
            let total = video + audio;
            match lang {
                Lang::En => {
                    format!("For Discord, about {total} kbps ({video} video + {audio} audio)")
                }
                Lang::Es => {
                    format!("Para Discord, unos {total} kbps ({video} vídeo + {audio} audio)")
                }
            }
        }
        None => match lang {
            Lang::En => "For Discord. Enter a valid range to work out the bitrate.".to_owned(),
            Lang::Es => "Para Discord. Indica un inicio y un fin válidos para calcular el bitrate."
                .to_owned(),
        },
    };
    let items = [
        (
            ClipPreset::Copy,
            "clip-format-copy",
            s.t("Same quality", "Misma calidad").to_owned(),
            s.t(
                "Cuts at the nearest key frame",
                "Corta en el fotograma clave más cercano",
            )
            .to_owned(),
        ),
        (
            ClipPreset::Discord,
            "clip-format-discord",
            s.t("Under 10 MB", "Menos de 10 MB").to_owned(),
            discord_note,
        ),
        (
            ClipPreset::Vertical,
            "clip-format-vertical",
            s.t("Vertical", "Vertical").to_owned(),
            s.t("1080 × 1920", "1080 × 1920").to_owned(),
        ),
        (
            ClipPreset::Compatible,
            "clip-format-compatible",
            s.t("Compatible", "Compatible").to_owned(),
            s.t(
                "H.264 and AAC, for old devices",
                "H.264 y AAC, para aparatos antiguos",
            )
            .to_owned(),
        ),
    ];
    let mut group = RadioGroup::new()
        .key("clip-format")
        .label(s.t("Format", "Formato"))
        .hide_label()
        .disabled(locked)
        .gap(space::S);
    for (preset, key, label, description) in items {
        group = group.item(
            RadioItem::new(label, s.clip.preset == preset)
                .key(key)
                .description(description)
                .on_select(move |s: &mut State| pick_preset(s, preset)),
        );
    }
    col()
        .key("clip-format-section")
        .w_full()
        .gap(space::S)
        .child(
            text(s.t("Format", "Formato"))
                .font(k.ty.text_small)
                .color(k.c.text_muted),
        )
        .child(group.build(k).w_full().min_w(0.0))
}

fn output_section(s: &State, k: &Kit, locked: bool) -> El {
    let lang = s.lang();
    let output_error = if let Some(error) = &s.clip.suggest_error {
        Some(i18n::error(lang, error))
    } else if !s.clip.suggest_pending && s.clip.output.text.trim().is_empty() {
        Some(
            s.t(
                "Enter a path for the clip.",
                "Indica una ruta de salida para el clip.",
            )
            .to_owned(),
        )
    } else {
        None
    };
    let placeholder = if s.clip.suggest_pending {
        s.t("Working out a name…", "Calculando un nombre…")
    } else {
        s.t("Path for the clip", "Ruta del clip")
    };
    let field = Field::new()
        .label(s.t("Save as", "Guardar como"))
        .error_opt(output_error.as_deref())
        .control(
            TextInput::new(&s.clip.output)
                .label(s.t("Save as", "Guardar como"))
                .placeholder(placeholder)
                .width(None)
                .invalid(output_error.is_some())
                .disabled(locked)
                .on_edit(|s: &mut State| &mut s.clip.output)
                .on_change(|s: &mut State, _: &mut Tx| {
                    s.clip.output_auto = false;
                    s.clip.suggest_pending = false;
                    s.clip.suggest_error = None;
                    s.clip.suggest_seq += 1;
                })
                .build(k)
                .key("clip-output"),
        )
        .build(k);
    let suggest = Button::new(s.t("Suggest again", "Sugerir otro"))
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Small)
        .disabled(locked)
        .on_press(|s: &mut State| {
            s.clip.output_auto = true;
            s.clip.suggest_error = None;
            request_suggest(s, false);
        })
        .build(k)
        .key("clip-suggest");
    let note = if s.clip.output_auto {
        text(s.t(
            "Suggested name. You can change it.",
            "Nombre sugerido. Puedes cambiarlo.",
        ))
        .key("clip-output-note")
        .font(k.ty.text_small)
        .color(k.c.text_muted)
        .wrap()
        .grow(1.0)
        .min_w(0.0)
    } else {
        el().grow(1.0)
    };
    let mut section = col()
        .key("clip-output-section")
        .w_full()
        .gap(space::S)
        .child(field);
    if let Some(error) = &s.clip.suggest_error
        && !error.detail.is_empty()
    {
        section = section.child(
            text(error.detail.as_str())
                .font(k.ty.text_xsmall)
                .color(k.c.text_faint)
                .wrap_anywhere()
                .max_w_full(),
        );
    }
    section.child(
        row()
            .w_full()
            .gap(space::S)
            .items_center()
            .child(note)
            .child(suggest),
    )
}

fn export_section(
    s: &State,
    k: &Kit,
    room: Room,
    exporting: bool,
    times: &Times,
    locked: bool,
) -> El {
    if exporting && let Some(job) = s.jobs.iter().rev().find(|job| Some(job.id) == s.clip.job) {
        let fraction = shell::fraction(job).unwrap_or(0.0);
        let stage = if s.clip.cancelling {
            s.t("Cancelling safely…", "Cancelando de forma segura…")
                .to_owned()
        } else if job.progress.item.is_empty() {
            s.clip.stage.clone()
        } else {
            job.progress.item.clone()
        };
        return col()
            .key("clip-progress")
            .w_full()
            .gap(space::S)
            .child(widgets::progress(
                s.t("Exporting clip", "Exportando clip"),
                Some(fraction),
                6.0,
                k,
            ))
            .child(
                text(stage)
                    .key("clip-stage")
                    .font(k.ty.text_small)
                    .color(k.c.text_muted)
                    .wrap()
                    .max_w_full(),
            )
            .child(
                Button::new(s.t("Cancel", "Cancelar"))
                    .variant(ButtonVariant::Neutral)
                    .on_press(cancel_export)
                    .build(k)
                    .key("clip-cancel"),
            );
    }
    if let Some(Outcome::Done(result)) = &s.clip.outcome {
        let path = result.output.clone();
        let facts = format!(
            "{} · {}",
            format::size(s.lang(), result.size_bytes),
            clip_length(s.lang(), result.duration_ms)
        );
        return col()
            .key("clip-result")
            .w_full()
            .gap(space::S)
            .child(
                text(s.t("Clip exported", "Clip exportado"))
                    .key("clip-result-title")
                    .font(k.ty.body_medium)
                    .color(k.c.text_base),
            )
            .child(
                text(path.as_str())
                    .key("clip-result-path")
                    .font(k.ty.text_small)
                    .color(k.c.text_muted)
                    .wrap_anywhere()
                    .max_w_full(),
            )
            .child(
                text(facts)
                    .key("clip-result-facts")
                    .font(k.ty.text_small)
                    .color(k.c.text_muted),
            )
            .child(
                widgets::primary(s.t("Cut another", "Cortar otro"))
                    .on_press(cut_another)
                    .build(k)
                    .key("clip-again"),
            );
    }

    let reason = export_block_reason(s, times);
    let export = widgets::primary(s.t("Export clip", "Exportar clip"))
        .disabled(locked || reason.is_some())
        .on_press(start_export)
        .build(k)
        .key("clip-export");
    let action = match &reason {
        Some(reason) => {
            let message = text(reason.as_str())
                .key("clip-export-reason")
                .font(k.ty.text_small)
                .color(k.c.text_muted)
                .wrap()
                .max_w_full();
            if room.narrow() {
                col()
                    .w_full()
                    .gap(space::S)
                    .items_end()
                    .child(message.w_full())
                    .child(export.w_full())
            } else {
                row()
                    .w_full()
                    .gap(space::M)
                    .items_center()
                    .child(message.grow(1.0).min_w(0.0))
                    .child(export)
            }
        }
        None => {
            if room.narrow() {
                col().w_full().items_end().child(export.w_full())
            } else {
                row().w_full().child(el().grow(1.0)).child(export)
            }
        }
    };
    let mut section = col()
        .key("clip-action")
        .w_full()
        .gap(space::M)
        .child(action);
    if let Some(outcome) = &s.clip.outcome {
        match outcome {
            Outcome::Done(_) => {}
            Outcome::Cancelled => {
                section = section.child(
                    col()
                        .key("clip-result")
                        .w_full()
                        .gap(space::XS)
                        .child(
                            text(s.t("Export cancelled", "Exportación cancelada"))
                                .key("clip-result-title")
                                .font(k.ty.body_medium)
                                .color(k.c.text_base),
                        )
                        .child(
                            text(s.clip.output.text.trim())
                                .font(k.ty.text_small)
                                .color(k.c.text_muted)
                                .wrap_anywhere()
                                .max_w_full(),
                        ),
                );
            }
            Outcome::Failed(error) => {
                let (sentence, detail) = shell::error_text(s, error);
                let mut callout = Callout::danger().title(sentence).wrap_anywhere();
                if !detail.is_empty() {
                    callout = callout
                        .description(detail.as_str())
                        .description_font(k.ty.text_xsmall);
                }
                section = section.child(
                    col()
                        .key("clip-result")
                        .w_full()
                        .gap(space::S)
                        .child(callout.build(k)),
                );
            }
        }
    }
    section
}

fn export_block_reason(s: &State, times: &Times) -> Option<String> {
    if !s.tools.ffmpeg {
        return Some(
            s.t(
                "ffmpeg is missing. Install it to export clips.",
                "Falta ffmpeg. Instálalo para exportar clips.",
            )
            .to_owned(),
        );
    }
    if s.jobs
        .iter()
        .any(|job| matches!(job.kind, JobKind::Apply | JobKind::Scan))
    {
        return Some(
            s.t(
                "Other files are being written. Wait until that ends.",
                "Se están escribiendo otros archivos. Espera a que termine.",
            )
            .to_owned(),
        );
    }
    if times.range.is_none() {
        return Some(
            s.t(
                "Check the start and end times.",
                "Revisa el inicio y el fin.",
            )
            .to_owned(),
        );
    }
    if s.clip.suggest_pending {
        return Some(
            s.t(
                "Working out a name for the clip.",
                "Calculando un nombre para el clip.",
            )
            .to_owned(),
        );
    }
    if let Some(error) = &s.clip.suggest_error {
        return Some(i18n::error(s.lang(), error));
    }
    if s.clip.output.text.trim().is_empty() {
        return Some(
            s.t(
                "Enter a path for the clip.",
                "Indica una ruta de salida para el clip.",
            )
            .to_owned(),
        );
    }
    None
}

struct Times {
    start_err: Option<String>,
    end_err: Option<String>,
    range: Option<(u64, u64)>,
}

fn read_times(lang: Lang, start_text: &str, end_text: &str) -> Times {
    let start_bad = lang.t(
        "Start is not a valid time. Use 11:58.200 or 00:11:58.200.",
        "El inicio no es una hora válida. Usa 11:58.200 o 00:11:58.200.",
    );
    let end_bad = lang.t(
        "End is not a valid time. Use 12:21.000 or 00:12:21.000.",
        "El fin no es una hora válida. Usa 12:21.000 o 00:12:21.000.",
    );
    let start_missing = lang.t("Enter the start time.", "Escribe el inicio.");
    let end_missing = lang.t("Enter the end time.", "Escribe el fin.");
    let start = parse_timecode(start_text);
    let end = parse_timecode(end_text);
    let start_err = match start {
        Ok(_) => None,
        Err(_) if start_text.trim().is_empty() => Some(start_missing.to_owned()),
        Err(_) => Some(start_bad.to_owned()),
    };
    let mut end_err = match end {
        Ok(_) => None,
        Err(_) if end_text.trim().is_empty() => Some(end_missing.to_owned()),
        Err(_) => Some(end_bad.to_owned()),
    };
    let range = match (start, end) {
        (Ok(start), Ok(end)) if end > start => Some((start, end)),
        (Ok(_), Ok(_)) => {
            if end_err.is_none() {
                end_err = Some(
                    lang.t(
                        "The end must come after the start.",
                        "El fin debe ser posterior al inicio.",
                    )
                    .to_owned(),
                );
            }
            None
        }
        _ => None,
    };
    Times {
        start_err,
        end_err,
        range,
    }
}

fn audio_options(lang: Lang, file: &MediaFile) -> Vec<(String, u32)> {
    file.audio
        .iter()
        .enumerate()
        .map(|(i, track)| {
            let language = i18n::language(lang, &track.language);
            let codec = if track.channels.is_empty() {
                track.codec.clone()
            } else {
                format!("{} {}", track.codec, track.channels)
            };
            let title = track
                .title
                .as_ref()
                .map(|title| format!(" — {title}"))
                .unwrap_or_default();
            (format!("{}. {language} {codec}{title}", i + 1), track.index)
        })
        .collect()
}

/// Mirrors `muxdesk_core::format_timecode`.
fn format_timecode(ms: u64) -> String {
    let hours = ms / 3_600_000;
    let minutes = (ms % 3_600_000) / 60_000;
    let seconds = (ms % 60_000) / 1000;
    let millis = ms % 1000;
    format!("{hours:02}:{minutes:02}:{seconds:02}.{millis:03}")
}

/// Mirrors `muxdesk_core::parse_timecode`: plain seconds, `MM:SS`, `HH:MM:SS.mmm`, `ms` and `s`.
fn parse_timecode(raw: &str) -> std::result::Result<u64, ()> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(());
    }
    let lower = trimmed.to_ascii_lowercase();
    let total_ms = if let Some(part) = lower.strip_suffix("ms") {
        parse_f64(part)? * 1.0
    } else if let Some(part) = lower.strip_suffix('s') {
        parse_f64(part)? * 1000.0
    } else {
        let parts: Vec<&str> = trimmed.split(':').collect();
        if parts.len() > 3 {
            return Err(());
        }
        let mut total = 0.0f64;
        if parts.len() == 1 {
            total = parse_f64(parts[0])? * 1000.0;
        } else {
            let last = parts.len() - 1;
            for (idx, part) in parts.iter().enumerate() {
                let piece = part.trim();
                if piece.is_empty() {
                    return Err(());
                }
                if idx == last {
                    let secs = parse_f64(piece)?;
                    if !(0.0..60.0).contains(&secs) {
                        return Err(());
                    }
                    total += secs * 1000.0;
                } else {
                    let unit: u64 = piece.parse().map_err(|_| ())?;
                    let multiplier = match (parts.len(), idx) {
                        (2, 0) => 60_000.0,
                        (3, 0) => 3_600_000.0,
                        (3, 1) => 60_000.0,
                        _ => return Err(()),
                    };
                    total += unit as f64 * multiplier;
                }
            }
        }
        total
    };
    if !total_ms.is_finite() || total_ms < 0.0 {
        return Err(());
    }
    Ok(total_ms.round() as u64)
}

fn parse_f64(text: &str) -> std::result::Result<f64, ()> {
    let value: f64 = text.trim().parse().map_err(|_| ())?;
    if value.is_finite() {
        Ok(value)
    } else {
        Err(())
    }
}

/// Short length for a clip: seconds under a minute, otherwise `M:SS` or `H:MM:SS`.
fn clip_length(lang: Lang, ms: u64) -> String {
    if ms < 60_000 {
        let text = if ms.is_multiple_of(1000) {
            format!("{}", ms / 1000)
        } else {
            format!("{:.1}", ms as f64 / 1000.0)
        };
        let text = match lang {
            Lang::En => text,
            Lang::Es => text.replace('.', ","),
        };
        format!("{text} s")
    } else {
        format::duration(Some(ms))
    }
}

/// Mirrors `muxdesk_core::discord_bitrates`, so the screen can show the estimate before export.
fn discord_bitrates(duration_ms: u64) -> (u32, u32) {
    const TARGET_BYTES: f64 = 9.2 * 1024.0 * 1024.0;
    const CONTAINER_KBPS: u32 = 16;
    let duration_secs = (duration_ms as f64 / 1000.0).max(0.5);
    let target_kbps = (TARGET_BYTES * 8.0 / duration_secs / 1000.0) as u32;
    let total_kbps = target_kbps.saturating_sub(CONTAINER_KBPS).max(2);
    let full_audio = if duration_ms > 180_000 { 64 } else { 96 };
    let audio_kbps = if total_kbps >= full_audio + 150 {
        full_audio
    } else {
        (total_kbps / 4).clamp(32, full_audio).min(total_kbps / 2)
    };
    ((total_kbps - audio_kbps).min(8000), audio_kbps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_parse_like_the_core_and_explain_what_is_wrong() {
        assert_eq!(parse_timecode("12.5"), Ok(12_500));
        assert_eq!(parse_timecode("01:23"), Ok(83_000));
        assert_eq!(parse_timecode("00:01:23.500"), Ok(83_500));
        assert_eq!(parse_timecode("1500ms"), Ok(1500));
        assert_eq!(parse_timecode("2s"), Ok(2000));
        assert!(parse_timecode("").is_err());
        assert!(parse_timecode("-1").is_err());
        assert_eq!(parse_timecode("00:61:00"), Ok(3_660_000));
        assert!(parse_timecode("1:2:3:4").is_err());
        assert_eq!(format_timecode(3_723_456), "01:02:03.456");

        let times = read_times(Lang::En, "00:00:05", "00:00:10");
        assert_eq!(times.range, Some((5_000, 10_000)));
        let times = read_times(Lang::En, "00:00:10", "00:00:05");
        assert!(times.range.is_none());
        assert!(times.end_err.is_some());
        let times = read_times(Lang::En, "nope", "00:00:05");
        assert!(times.start_err.is_some());
    }

    #[test]
    fn discord_estimate_fits_under_ten_megabytes() {
        let (video, audio) = discord_bitrates(23_000);
        assert_eq!(audio, 96);
        assert!(video > 3_000 && video < 3_400);
        let (video, audio) = discord_bitrates(600_000);
        let bytes = u64::from(video + audio) * 1000 / 8 * 600;
        assert!(bytes < 10_000_000);
    }
}
