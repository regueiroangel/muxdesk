//! Preview: look at any moment of a video with its subtitle on it, listen to three seconds and
//! mark a clip. A dialog over whatever is behind. `docs/dev/rune-ui.md`, "Preview".

use rune::{El, Key, KeyEvent, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Dialog, Kit, SelectState, Slider};

use super::clip;
use super::frame::{self, Lines, Selects, Viewer};
use crate::backend::{Error, ErrorKind};
use crate::format;
use crate::model::*;
use crate::shell::{self, Room};
use crate::state::{Load, State};
use crate::theme::{self, space};
use crate::widgets::{self, When};

const STEP: i64 = 1_000;
const BIG_STEP: i64 = 5_000;

#[derive(Default)]
pub(crate) struct Screen {
    /// Open while there is one.
    pub file: Option<FileId>,
    /// The part of a video the person marked. It stays after closing, for "Cut a clip".
    pub marks: Marks,

    viewer: Viewer,
    audio: Option<u32>,
    subtitle: Option<u32>,
    audio_open: SelectState,
    subtitle_open: SelectState,
    lines: Load<Lines>,
    /// What is being played. An answer with another number is late and ignored.
    playing: Option<u64>,
    not_played: Option<Error>,
}

/// Start and end of a clip, in milliseconds. The end is always after the start.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Marks {
    pub file: Option<FileId>,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
}

impl Marks {
    /// A mark on the wrong side of the other one replaces it: the last one is what the person means.
    fn start(&mut self, at: u64) {
        self.start_ms = Some(at);
        self.end_ms = self.end_ms.filter(|end| *end > at);
    }

    fn end(&mut self, at: u64) {
        self.end_ms = Some(at);
        self.start_ms = self.start_ms.filter(|start| *start < at);
    }

    /// Both ends, once both are there.
    pub(crate) fn range(&self) -> Option<(u64, u64)> {
        self.start_ms.zip(self.end_ms)
    }
}

pub(crate) fn open(s: &mut State, file: FileId, _tx: &mut Tx) {
    let Some(media) = s.library.file(&file) else {
        return;
    };
    let mut marks = std::mem::take(&mut s.preview.marks);
    if marks.file.as_ref() != Some(&file) {
        marks = Marks {
            file: Some(file.clone()),
            ..Marks::default()
        };
    }
    // The first picture of a film is often black, so it opens a little way in.
    let at = marks
        .start_ms
        .unwrap_or(media.duration_ms.unwrap_or(0) / 10);
    s.preview = Screen {
        viewer: Viewer::new(media, at),
        audio: frame::first_audio(media),
        subtitle: frame::first_subtitle(media),
        file: Some(file),
        marks,
        ..Screen::default()
    };
    frame::ask(s, viewer);
    read_lines(s);
}

pub(crate) fn is_open(s: &State) -> bool {
    s.preview.file.is_some()
}

fn close(s: &mut State) {
    s.preview = Screen {
        marks: std::mem::take(&mut s.preview.marks),
        ..Screen::default()
    };
}

fn viewer(s: &mut State) -> &mut Viewer {
    &mut s.preview.viewer
}

fn media(s: &State) -> Option<&MediaFile> {
    s.library.file(s.preview.file.as_ref()?)
}

fn seek(s: &mut State, at: u64) {
    let length = media(s).and_then(|f| f.duration_ms).unwrap_or(u64::MAX);
    s.preview.viewer.at_ms = at.min(length);
    frame::ask(s, viewer);
}

fn step(s: &mut State, by: i64) {
    seek(s, s.preview.viewer.at_ms.saturating_add_signed(by));
}

fn read_lines(s: &mut State) {
    let (Some(file), Some(subtitle)) = (s.preview.file.clone(), s.preview.subtitle) else {
        s.preview.lines = Load::Empty;
        return;
    };
    s.preview.lines = Load::Waiting;
    let asked = (Some(file.clone()), Some(subtitle));
    frame::read_lines(s, file, subtitle, move |s, answer| {
        if (s.preview.file.clone(), s.preview.subtitle) == asked {
            s.preview.lines = answer.into();
        }
    });
}

fn listen(s: &mut State) {
    let (Some(file), Some(audio)) = (s.preview.file.clone(), s.preview.audio) else {
        return;
    };
    let id = s.new_id();
    s.preview.playing = Some(id);
    s.preview.not_played = None;
    let reply = s.reply(move |s, answer, _| {
        if s.preview.playing != Some(id) {
            return;
        }
        s.preview.playing = None;
        s.preview.not_played = match answer {
            Ok(Sound::PlayingElsewhere) => None,
            // Playing it here needs a part of Rune that is not in the app.
            Ok(Sound::Wav(_)) => Some(ErrorKind::NotAvailableYet.into()),
            Err(error) => Some(error),
        };
    });
    s.backend.listen(file, audio, s.preview.viewer.at_ms, reply);
}

fn cut(s: &mut State, tx: &mut Tx) {
    if let Some(file) = s.preview.file.clone() {
        close(s);
        clip::open(s, file, tx);
    }
}

fn on_key(s: &mut State, ev: &KeyEvent, _: &mut Tx) -> bool {
    let by = if ev.mods.shift { BIG_STEP } else { STEP };
    let at = s.preview.viewer.at_ms;
    match &ev.key {
        Key::Left => step(s, -by),
        Key::Right => step(s, by),
        Key::Text(t) if t.eq_ignore_ascii_case("i") => s.preview.marks.start(at),
        Key::Text(t) if t.eq_ignore_ascii_case("o") => s.preview.marks.end(at),
        _ => return false,
    }
    true
}

// Drawing -----------------------------------------------------------------------------------------

pub(crate) fn overlay(s: &State, k: &Kit, room: Room, layer: &mut Vec<El>) {
    let Some(file) = media(s) else {
        return;
    };
    let width = (room.width - 32.0).min(860.0);
    let inner = width - 2.0 * space::L;
    let p = &s.preview;
    let mut lists = Vec::new();
    let line = p.lines.ready().and_then(|l| l.at(p.viewer.at_ms as i64));
    let picture = frame::picture(s, &p.viewer, viewer, line.map(|c| c.text.as_str()), k)
        .h((inner * 9.0 / 16.0).round());

    let body = col()
        .key("preview-body")
        .w_full()
        .gap(space::M)
        .child(picture)
        .child(moment(s, file, k, inner))
        .child(controls(s, file, k, room, inner, &mut lists))
        .children(notes(s, k))
        .child(el().key("rule").w_full().h(1.0).fill(k.c.layer_02))
        .child(marks(s, k, room));
    Dialog::new("preview", file.name.as_str())
        .open(true)
        .fit()
        .width(width)
        .body_padded(true)
        .body_scrollable(true)
        .close_label(s.t("Close", "Cerrar"))
        .on_close(close)
        .on_key(on_key)
        .child(body)
        .build(k, layer);
    layer.append(&mut lists);
}

/// Where in the video it is, with the marked part under it.
fn moment(s: &State, file: &MediaFile, k: &Kit, width: f32) -> El {
    let p = &s.preview;
    let at = format::duration(Some(p.viewer.at_ms));
    let clock = text(match file.duration_ms {
        Some(length) => format!("{at} / {}", format::duration(Some(length))),
        None => at.clone(),
    })
    .key("preview-time")
    .font(theme::digits(k.ty.text_small))
    .color(k.c.text_base);
    let row = row().key("moment").w_full().gap(space::M).items_center();
    let Some(length) = file.duration_ms.filter(|l| *l > 0) else {
        return row.child(clock);
    };
    // The clock and the gap before it.
    let bar = width - if length < 3_600_000 { 100.0 } else { 136.0 };
    let slider = Slider::new("preview-moment", p.viewer.at_ms as f32 / 1_000.0)
        .range(0.0..=length as f32 / 1_000.0)
        .keyboard_step(1.0)
        .label(s.t("Moment of the video", "Momento del vídeo"))
        .hide_label()
        .value_text(at)
        .width(bar)
        .on_change(|s: &mut State, seconds, _| {
            seek(s, (f64::from(seconds) * 1_000.0).round() as u64);
        })
        .build(k);
    // The ends of the track are half a knob in from the ends of the control.
    let x = |ms: u64| 9.0 + ms.min(length) as f32 / length as f32 * (bar - 18.0);
    let marked = match (p.marks.start_ms, p.marks.end_ms) {
        (None, None) => None,
        (start, end) => {
            let from = start.or(end).map_or(0.0, x);
            let to = end.or(start).map_or(0.0, x);
            Some((from - 1.0, (to - from + 2.0).max(3.0)))
        }
    };
    let track = col()
        .w(bar)
        .h(26.0)
        .child(slider)
        .children(marked.map(|(left, width)| {
            el().key("marked")
                .absolute(left, 22.0)
                .size(width, 4.0)
                .radius(1.0)
                .fill(k.c.text_base)
                .a11y_hidden()
        }));
    row.child(track).child(el().grow(1.0)).child(clock)
}

fn controls(
    s: &State,
    file: &MediaFile,
    k: &Kit,
    room: Room,
    width: f32,
    lists: &mut Vec<El>,
) -> El {
    let p = &s.preview;
    let steps = [
        (-5, "back-5", s.t("Back 5 seconds", "Atrás 5 segundos")),
        (-1, "back-1", s.t("Back 1 second", "Atrás 1 segundo")),
        (1, "on-1", s.t("Forward 1 second", "Adelante 1 segundo")),
        (5, "on-5", s.t("Forward 5 seconds", "Adelante 5 segundos")),
    ]
    .map(|(seconds, key, name)| {
        let sign = if seconds < 0 { "−" } else { "+" };
        Button::new(format!("{sign}{} s", i64::abs(seconds)))
            .variant(ButtonVariant::Neutral)
            .on_press(move |s: &mut State| step(s, seconds * 1_000))
            .build(k)
            .key(key)
            .label(name)
    });
    let playing = p.playing.is_some();
    let sound = Button::new(if playing {
        s.t("Playing…", "Sonando…")
    } else {
        s.t("Listen 3 s", "Escuchar 3 s")
    })
    .variant(ButtonVariant::Neutral)
    .disabled(playing || p.audio.is_none() || !s.tools.ffmpeg)
    .on_press(|s: &mut State| listen(s))
    .build(k)
    .key("listen");
    let buttons = row()
        .gap(space::S)
        .flex_wrap()
        .items_center()
        .children(steps)
        .child(sound);

    let selects = Selects {
        s,
        file,
        key: "preview",
        width: if room.narrow() {
            (width - space::S) / 2.0
        } else {
            200.0
        },
        k,
    };
    let audio = selects.audio(
        p.audio,
        (&p.audio_open, |s| &mut s.preview.audio_open),
        |s, index, _| s.preview.audio = Some(index),
        lists,
    );
    let subtitle = selects.subtitle(
        p.subtitle,
        Some(s.t("No subtitle", "Sin subtítulo")),
        s.t(
            "images: cannot be shown here",
            "imágenes: no se pueden ver aquí",
        ),
        (&p.subtitle_open, |s| &mut s.preview.subtitle_open),
        |s, index, _| {
            if s.preview.subtitle != index {
                s.preview.subtitle = index;
                read_lines(s);
            }
        },
        lists,
    );
    let tracks = row()
        .gap(space::S)
        .items_center()
        .child(audio)
        .child(subtitle);
    if room.narrow() {
        col()
            .key("controls")
            .w_full()
            .gap(space::S)
            .child(buttons)
            .child(tracks)
    } else {
        row()
            .key("controls")
            .w_full()
            .gap(space::S)
            .items_center()
            .child(buttons)
            .child(el().grow(1.0))
            .child(tracks)
    }
}

/// What failed besides the picture.
fn notes(s: &State, k: &Kit) -> Vec<El> {
    let p = &s.preview;
    let mut notes = Vec::new();
    if let Load::Failed(error) = &p.lines {
        notes.push(row().key("lines-error").w_full().child(frame::trouble(
            s,
            s.t("There is no subtitle.", "No hay subtítulo."),
            error,
            "lines-retry",
            |s, _| read_lines(s),
            k,
        )));
    }
    if let Some(error) = &p.not_played {
        let (why, detail) = shell::error_text(s, error);
        notes.push(
            text(format!(
                "{} {why}",
                s.t("There is no sound.", "No hay sonido.")
            ))
            .key("listen-error")
            .role("status")
            .font(k.ty.text_small)
            .color(k.c.danger.fg)
            .wrap()
            .max_w_full()
            .when(!detail.is_empty(), |t| t.help(detail)),
        );
    }
    notes
}

fn marks(s: &State, k: &Kit, room: Room) -> El {
    let marks = &s.preview.marks;
    let mark = |label: &str, key: &str, set: fn(&mut Marks, u64)| {
        Button::new(label)
            .variant(ButtonVariant::Neutral)
            .on_press(move |s: &mut State| {
                let at = s.preview.viewer.at_ms;
                set(&mut s.preview.marks, at);
            })
            .build(k)
            .key(key.to_owned())
    };
    let time = |ms: u64| format::duration(Some(ms));
    let to = s.t("to", "a");
    let range = match (marks.start_ms, marks.end_ms) {
        (Some(a), Some(b)) => {
            format!("{} {to} {}, {}", time(a), time(b), seconds(s.lang(), b - a))
        }
        (Some(a), None) => format!("{} {to} …", time(a)),
        (None, Some(b)) => format!("… {to} {}", time(b)),
        (None, None) => s
            .t("Mark a part to cut it out", "Marca una parte para sacarla")
            .to_owned(),
    };
    let ready = marks.range().is_some();
    let label = s.t("Cut a clip", "Cortar un clip");
    let cut_button = if ready {
        widgets::primary(label)
    } else {
        Button::new(label).variant(ButtonVariant::Neutral)
    }
    .on_press(cut)
    .build(k)
    .key("preview-cut");
    let range = row()
        .gap(space::XS)
        .items_center()
        .min_w(0.0)
        .child(
            text(range)
                .key("marks")
                .role("status")
                .font(theme::digits(k.ty.text_small))
                .color(k.c.text_muted),
        )
        .when(marks.start_ms.or(marks.end_ms).is_some(), |r| {
            r.child(
                Button::new(s.t("Clear", "Quitar"))
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut State| {
                        s.preview.marks.start_ms = None;
                        s.preview.marks.end_ms = None;
                    })
                    .build(k)
                    .key("marks-clear"),
            )
        });
    let buttons = row()
        .gap(space::S)
        .child(mark(
            s.t("Start here (I)", "Empieza aquí (I)"),
            "mark-start",
            Marks::start,
        ))
        .child(mark(
            s.t("End here (O)", "Acaba aquí (O)"),
            "mark-end",
            Marks::end,
        ));
    if room.narrow() {
        return col()
            .key("clip")
            .w_full()
            .gap(space::S)
            .child(buttons)
            .child(range)
            .child(cut_button.w_full());
    }
    row()
        .key("clip")
        .w_full()
        .gap(space::M)
        .items_center()
        .child(buttons)
        .child(range.grow(1.0))
        .child(cut_button)
}

/// `23 s`, `1.5 s` or `2 min 5 s`.
fn seconds(lang: Lang, ms: u64) -> String {
    let whole = ms / 1_000;
    if whole >= 60 {
        return format!("{} min {} s", whole / 60, whole % 60);
    }
    let tenth = ms % 1_000 / 100;
    if whole >= 10 || tenth == 0 {
        return format!("{whole} s");
    }
    format!("{whole}{}{tenth} s", lang.t(".", ","))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_is_always_after_the_start() {
        let mut m = Marks::default();
        m.start(5_000);
        m.end(9_000);
        assert_eq!(m.range(), Some((5_000, 9_000)));
        // Starting later than the end begins a new part.
        m.start(12_000);
        assert_eq!((m.start_ms, m.end_ms), (Some(12_000), None));
        m.end(12_000);
        assert_eq!((m.start_ms, m.end_ms), (None, Some(12_000)));
    }

    #[test]
    fn lengths_are_short_to_read() {
        assert_eq!(seconds(Lang::En, 23_400), "23 s");
        assert_eq!(seconds(Lang::Es, 1_500), "1,5 s");
        assert_eq!(seconds(Lang::En, 125_000), "2 min 5 s");
    }
}
