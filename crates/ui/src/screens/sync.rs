//! Subtitle sync over the whole window: the picture with the subtitle on it, the sound, the lines
//! and the offset. `docs/dev/rune-ui.md`, "Sync subtitles". The time line is in [`waveform`].

use std::rc::Rc;

use rune::{Align, El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Dialog, Kit, SelectState, Slider, TextInput};

use super::frame::{self, Lines, Selects, Viewer};
use super::library;
use super::plan;
use super::waveform::{self, Sound, Timeline, Window};
use crate::backend::ErrorKind;
use crate::format;
use crate::model::*;
use crate::shell::{self, Room};
use crate::state::{JobKind, Load, Page, State};
use crate::theme::{self, space};
use crate::widgets::{self, Blank, When};

/// One hour either way.
pub(crate) const MAX_OFFSET: i64 = 3_600_000;
const NUDGE: i64 = 50;
const BIG_NUDGE: i64 = 500;

#[derive(Default)]
pub(crate) struct Screen {
    pub file: Option<FileId>,
    audio: Option<u32>,
    subtitle: Option<u32>,
    audio_open: SelectState,
    subtitle_open: SelectState,

    /// Added to every line. Above zero they come later.
    pub(super) offset_ms: i64,
    /// The same as text. It may be half written, and then `offset_ms` is still the last good one.
    offset_text: TextEdit,
    pub(super) lines: Load<Rc<Lines>>,
    sound: Load<Rc<Sound>>,
    /// The job whose sound counts.
    listening: Option<JobId>,
    aligning: Option<JobId>,
    alignment: Load<Alignment>,

    pub(super) viewer: Viewer,
    pub(super) window: Window,
    /// Offset and left edge when a drag began, to follow the pointer and to go back on Escape.
    pub(super) drag_from: (i64, f64),
    /// The person has chosen a moment, so the first line no longer does.
    moved: bool,
    /// What the person wanted when the unsaved offset got in the way.
    leaving: Option<Then>,
}

/// What to do after leaving, or after changing the subtitle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Then {
    Go(Page),
    ReadAgain,
    ChooseFolder,
    /// A folder or a video dropped on the window.
    Open(String),
    Subtitle(u32),
}

impl Default for Window {
    fn default() -> Self {
        Self::new(0)
    }
}

impl Screen {
    pub(super) fn set_offset(&mut self, ms: i64) {
        self.offset_ms = ms.clamp(-MAX_OFFSET, MAX_OFFSET);
        let sign = if self.offset_ms > 0 { "+" } else { "" };
        self.offset_text
            .replace_text(format!("{sign}{}", self.offset_ms));
    }

    fn unsaved(&self) -> bool {
        self.offset_ms != 0
    }

    /// The moment on screen, in the subtitle's own time.
    fn line_ms(&self) -> i64 {
        self.viewer.at_ms as i64 - self.offset_ms
    }

    /// A file may not say its length. Then what is in it does.
    fn measure(&mut self, file_ms: Option<u64>) {
        let sound = self.sound.ready().map_or(0, |x| x.length_ms());
        let lines = self.lines.ready().map_or(0, |l| l.end_ms().max(0) as u64);
        let length = file_ms.unwrap_or_else(|| sound.max(lines));
        self.window.set_length(length.max(1_000));
    }
}

// Coming and going --------------------------------------------------------------------------------

pub(crate) fn open(s: &mut State, file: FileId, tx: &mut Tx) {
    close(s);
    s.page = Page::Sync;
    let Some(media) = s.library.file(&file) else {
        return;
    };
    let mut screen = Screen {
        audio: frame::first_audio(media),
        subtitle: frame::first_subtitle(media),
        viewer: Viewer::new(media, 0),
        window: Window::new(media.duration_ms.unwrap_or(1_000)),
        file: Some(file),
        ..Screen::default()
    };
    screen.set_offset(0);
    s.sync = screen;
    if s.sync.subtitle.is_some() {
        // Arrows nudge from the start, and a screen reader says what the screen is about.
        tx.focus_when_shown("strip", false);
        read_lines(s);
        read_sound(s);
        frame::ask(s, viewer);
    }
}

/// Ctrl+Shift+S: opens the selected video, and closes again.
pub(crate) fn toggle(s: &mut State, tx: &mut Tx) {
    if s.page == Page::Sync {
        return leave(s, Then::Go(Page::Library), tx);
    }
    match s.library.selected().map(|f| f.id.clone()) {
        Some(file) => open(s, file, tx),
        None => {
            close(s);
            s.page = Page::Sync;
        }
    }
}

/// Stops what still runs for this screen and lets go of its memory.
fn close(s: &mut State) {
    let jobs = [s.sync.listening.take(), s.sync.aligning.take()];
    for job in jobs.into_iter().flatten() {
        s.cancel(job);
    }
    s.sync = Screen::default();
}

/// Leaves for something else, or asks first when the offset is not saved. Everything that takes
/// the person away from this screen goes through here.
pub(crate) fn leave(s: &mut State, then: Then, tx: &mut Tx) {
    if s.page == Page::Sync && s.sync.unsaved() {
        s.sync.leaving = Some(then);
    } else {
        go_on(s, then, tx);
    }
}

fn go_on(s: &mut State, then: Then, tx: &mut Tx) {
    if let Then::Subtitle(index) = then {
        return change_subtitle(s, index);
    }
    if s.page == Page::Sync {
        close(s);
        s.page = Page::Library;
    }
    match then {
        Then::Go(page) => shell::go(s, page, tx),
        Then::ReadAgain => s.rescan(tx),
        Then::ChooseFolder => library::choose_folder(s, tx),
        Then::Open(path) => s.open_library(path, tx),
        Then::Subtitle(_) => {}
    }
}

pub(crate) fn is_asking(s: &State) -> bool {
    s.page == Page::Sync && s.sync.leaving.is_some()
}

/// Nothing is written here: the plan is, and only after the person has seen it.
fn save(s: &mut State, tx: &mut Tx) {
    let (Some(file), Some(subtitle)) = (s.sync.file.clone(), s.sync.subtitle) else {
        return;
    };
    let request = PlanRequest::Offset {
        file,
        subtitle,
        offset_ms: s.sync.offset_ms,
        lang: s.lang(),
    };
    close(s);
    plan::open(s, request, tx);
}

// Asking the backend ------------------------------------------------------------------------------

fn viewer(s: &mut State) -> &mut Viewer {
    &mut s.sync.viewer
}

fn length(s: &State) -> Option<u64> {
    s.library.file(s.sync.file.as_ref()?)?.duration_ms
}

/// Puts the moment there and brings it into view.
pub(super) fn seek(s: &mut State, ms: f64) {
    let at = ms.clamp(0.0, s.sync.window.length_ms).round() as u64;
    s.sync.moved = true;
    s.sync.window.reveal(at as f64);
    s.sync.viewer.at_ms = at;
    frame::ask(s, viewer);
}

fn read_lines(s: &mut State) {
    let (Some(file), Some(subtitle)) = (s.sync.file.clone(), s.sync.subtitle) else {
        return;
    };
    s.sync.lines = Load::Waiting;
    let asked = (Some(file.clone()), Some(subtitle));
    frame::read_lines(s, file, subtitle, move |s, answer| {
        if (s.sync.file.clone(), s.sync.subtitle) != asked {
            return;
        }
        s.sync.lines = answer.map(Rc::new).into();
        s.sync.measure(length(s));
        // Start where there is something to compare.
        let first = s.sync.lines.ready().and_then(|l| l.first());
        if let Some(middle) = first.map(|c| (c.start_ms + c.end_ms) / 2)
            && !s.sync.moved
        {
            seek(s, middle as f64);
        }
    });
}

fn read_sound(s: &mut State) {
    if let Some(old) = s.sync.listening.take() {
        s.cancel(old);
    }
    let (Some(file), Some(audio)) = (s.sync.file.clone(), s.sync.audio) else {
        return;
    };
    if !s.tools.ffmpeg {
        s.sync.sound = Load::Failed(ErrorKind::MissingTool(Tool::Ffmpeg).into());
        return;
    }
    s.sync.sound = Load::Waiting;
    let job = s.job(JobKind::Waveform, |s, id, answer, tx| {
        if s.sync.listening != Some(id) {
            return;
        }
        tx.instant();
        s.sync.listening = None;
        s.sync.sound = answer.map(|w| Rc::new(Sound::new(w))).into();
        s.sync.measure(length(s));
    });
    s.sync.listening = Some(job.id);
    s.backend.waveform(file, audio, job);
}

fn align(s: &mut State, tx: &mut Tx) {
    let (Some(file), Some(audio), Some(subtitle)) =
        (s.sync.file.clone(), s.sync.audio, s.sync.subtitle)
    else {
        return;
    };
    // This button gives way to Cancel, and then to the proposal. The focus follows.
    tx.focus_when_shown("align-cancel", false);
    tx.scroll_into_view("alignment");
    s.sync.alignment = Load::Waiting;
    let request = AlignRequest {
        file,
        audio,
        subtitle,
        lang: s.lang(),
    };
    let job = s.job(JobKind::Align, |s, id, answer, tx| {
        if s.sync.aligning == Some(id) {
            s.sync.aligning = None;
            s.sync.alignment = match answer {
                Err(error) if error.kind == ErrorKind::Cancelled => Load::Empty,
                answer => answer.into(),
            };
            // Into view, and one key away, unless the person is doing something else by now.
            let free = tx.focused().is_none_or(|key| key.starts_with("align"));
            match &s.sync.alignment {
                Load::Ready(_) if free => {
                    tx.focus_when_shown("proposal-use", false);
                    tx.scroll_into_view("proposal");
                }
                Load::Failed(_) if free => {
                    tx.focus_when_shown("align", false);
                    tx.scroll_into_view("align-error");
                }
                _ => {}
            }
        }
    });
    s.sync.aligning = Some(job.id);
    s.backend.align(request, job);
}

/// A proposal is about one sound and one subtitle.
fn drop_alignment(s: &mut State) {
    if let Some(job) = s.sync.aligning.take() {
        s.cancel(job);
    }
    s.sync.alignment = Load::Empty;
}

fn change_audio(s: &mut State, index: u32, _: &mut Tx) {
    if s.sync.audio != Some(index) {
        s.sync.audio = Some(index);
        drop_alignment(s);
        read_sound(s);
    }
}

fn change_subtitle(s: &mut State, index: u32) {
    s.sync.leaving = None;
    s.sync.subtitle = Some(index);
    s.sync.set_offset(0);
    drop_alignment(s);
    read_lines(s);
}

fn nudge(s: &mut State, by: i64) {
    if s.sync.lines.ready().is_some() {
        s.sync.set_offset(s.sync.offset_ms + by);
    }
}

/// Keys no focused control wanted.
pub(crate) fn on_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let step = if ev.mods.shift { BIG_NUDGE } else { NUDGE };
    match &ev.key {
        Key::Escape => leave(s, Then::Go(Page::Library), tx),
        Key::Left => nudge(s, -step),
        Key::Right => nudge(s, step),
        Key::Text(t) if (t == "+" || t == "-") && !tx.text_focused() => {
            let at = s.sync.viewer.at_ms as f64;
            let factor = if t == "+" { 0.5 } else { 2.0 };
            s.sync.window.zoom_around(factor, at);
        }
        _ => return false,
    }
    true
}

// Drawing -----------------------------------------------------------------------------------------

/// `+740 ms`, `−200 ms`, `0 ms`.
pub(crate) fn signed_ms(ms: i64) -> String {
    let sign = match ms.signum() {
        1 => "+",
        -1 => "−",
        _ => "",
    };
    format!("{sign}{} ms", ms.unsigned_abs())
}

pub(crate) fn view(s: &State, k: &Kit, room: Room, layer: &mut Vec<El>) -> El {
    let Some(file) = s.sync.file.as_ref().and_then(|id| s.library.file(id)) else {
        return without(
            s,
            s.t("No video selected", "No hay ningún vídeo elegido"),
            s.t(
                "Select a video in the library to sync its subtitles.",
                "Elige un vídeo en la biblioteca para sincronizar sus subtítulos.",
            ),
            col(),
            k,
        );
    };
    ask_first(s, k, room, layer);
    let header = header(s, file, k, room, layer);
    if file.subtitles.is_empty() {
        return without(
            s,
            s.t(
                "This video has no subtitles",
                "Este vídeo no tiene subtítulos",
            ),
            s.t(
                "Put a subtitle file next to it with the same name and read the folder again.",
                "Pon a su lado un archivo de subtítulos con el mismo nombre y vuelve a leer la carpeta.",
            ),
            header,
            k,
        );
    }
    if s.sync.subtitle.is_none() {
        return without(
            s,
            s.t(
                "These subtitles are images",
                "Estos subtítulos son imágenes",
            ),
            s.t(
                "muxdesk can only move subtitles made of text.",
                "muxdesk solo puede mover subtítulos de texto.",
            ),
            header,
            k,
        );
    }
    let picture = {
        let line = s.sync.lines.ready().and_then(|l| l.at(s.sync.line_ms()));
        let line = line.map(|c| c.text.as_str());
        frame::picture(s, &s.sync.viewer, viewer, line, k)
    };
    if room.narrow() {
        let height = (room.width - 2.0 * room.margin()) * 9.0 / 16.0;
        return col()
            .gap(space::S)
            .child(header)
            .child(
                col()
                    .key("sync-scroll")
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(
                        col()
                            .w_full()
                            .gap(space::M)
                            .child(picture.h(height))
                            .child(timeline(s, k, room))
                            .child(
                                widgets::panel(k)
                                    .padding(space::M)
                                    .gap(space::M)
                                    .child(offset(s, k))
                                    .child(alignment(s, k)),
                            )
                            .child(widgets::panel(k).child(near(s, k, 2, 3))),
                    ),
            )
            .child(save_button(s, k));
    }
    let side = if room.wide() { 340.0 } else { 272.0 };
    col().gap(space::M).child(header).child(
        row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .gap(space::L)
            .items_stretch()
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .min_h(0.0)
                    .gap(space::M)
                    .child(picture.grow(1.0))
                    .child(timeline(s, k, room)),
            )
            .child(
                widgets::panel(k)
                    .key("sync-side")
                    .w(side)
                    .h_full()
                    .child(
                        near(s, k, 4, 8)
                            .key("near-scroll")
                            .grow(1.0)
                            .min_h(0.0)
                            .scroll(ScrollSpec {
                                stick_bottom: false,
                            }),
                    )
                    .child(el().w_full().h(1.0).fill(k.c.layer_02))
                    .child(
                        col()
                            .w_full()
                            .padding(space::L)
                            .gap(space::L)
                            .child(offset(s, k))
                            .child(alignment(s, k))
                            .child(save_button(s, k)),
                    ),
            ),
    )
}

/// The screen when there is nothing to move, with the way back.
fn without(s: &State, title: &str, body: &str, header: El, k: &Kit) -> El {
    let blank = Blank {
        title,
        body,
        detail: "",
        action: Some(
            Button::new(back_label(s))
                .variant(ButtonVariant::Neutral)
                .on_press(|s: &mut State, tx: &mut Tx| leave(s, Then::Go(Page::Library), tx))
                .build(k)
                .key("blank-back"),
        ),
    };
    col()
        .child(header)
        .child(blank.build(k).grow(1.0).min_h(0.0))
}

fn back_label(s: &State) -> &'static str {
    s.t("Back to the library", "Volver a la biblioteca")
}

fn header(s: &State, file: &MediaFile, k: &Kit, room: Room, layer: &mut Vec<El>) -> El {
    let back = Button::new(back_label(s))
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut State, tx: &mut Tx| leave(s, Then::Go(Page::Library), tx))
        .build(k)
        .key("sync-back")
        .help(s.t("Ctrl+Shift+S or Escape", "Ctrl+Mayús+S o Escape"));
    let title = row()
        .grow(1.0)
        .min_w(0.0)
        .gap(space::M)
        .items_center()
        .child(
            text(file.name.as_str())
                .key("sync-title")
                .role("heading")
                .font(k.ty.body_medium)
                .color(k.c.text_base)
                .truncate_middle()
                .help_when_truncated(file.name.as_str())
                .shrink()
                .min_w(0.0),
        )
        .child(
            text(format::duration(file.duration_ms))
                .font(theme::digits(k.ty.text_small))
                .color(k.c.text_muted),
        );
    let selects = Selects {
        s,
        file,
        key: "sync",
        width: if room.narrow() {
            (room.width - 2.0 * room.margin() - space::S) / 2.0
        } else {
            200.0
        },
        k,
    };
    let audio = selects.audio(
        s.sync.audio,
        (&s.sync.audio_open, |s| &mut s.sync.audio_open),
        change_audio,
        layer,
    );
    let subtitle = selects.subtitle(
        s.sync.subtitle,
        None,
        s.t("images: cannot be moved", "imágenes: no se pueden mover"),
        (&s.sync.subtitle_open, |s| &mut s.sync.subtitle_open),
        |s, index, tx| {
            if let Some(index) = index.filter(|i| s.sync.subtitle != Some(*i)) {
                leave(s, Then::Subtitle(index), tx);
            }
        },
        layer,
    );
    let selects = row()
        .gap(space::S)
        .items_center()
        .child(audio)
        .child(subtitle);
    if room.wide() {
        return row()
            .w_full()
            .gap(space::M)
            .items_center()
            .child(back)
            .child(title)
            .child(selects);
    }
    col()
        .w_full()
        .gap(space::S)
        .child(
            row()
                .w_full()
                .gap(space::S)
                .items_center()
                .child(back)
                .child(title),
        )
        .child(selects)
}

fn timeline(s: &State, k: &Kit, room: Room) -> El {
    let y = &s.sync;
    let small = |words: &str| text(words).font(k.ty.text_small).color(k.c.text_muted);
    let no_sound = match &y.sound {
        Load::Ready(_) => None,
        Load::Empty => Some(small(s.t(
            "This video has no sound. Use the picture as a guide.",
            "Este vídeo no tiene sonido. Guíate por la imagen.",
        ))),
        Load::Waiting => Some(reading(s, k)),
        Load::Failed(_) if !s.tools.ffmpeg => Some(
            small(s.t(
                "Without ffmpeg there is no sound, but the lines of a separate file still move.",
                "Sin ffmpeg no hay sonido, pero las líneas de un archivo aparte sí se mueven.",
            ))
            .wrap()
            .max_w_full(),
        ),
        Load::Failed(error) if error.kind == ErrorKind::Cancelled => Some(
            row()
                .gap(space::S)
                .center()
                .child(small(
                    s.t("The sound was not read", "No se ha leído el sonido"),
                ))
                .child(
                    Button::new(s.t("Read it", "Leerlo"))
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut State| read_sound(s))
                        .build(k)
                        .key("sound-retry"),
                ),
        ),
        Load::Failed(error) => Some(frame::trouble(
            s,
            s.t("There is no waveform.", "No hay forma de onda."),
            error,
            "sound-retry",
            |s, _| read_sound(s),
            k,
        )),
    };
    let no_lines = match &y.lines {
        Load::Ready(lines) if lines.first().is_none() => Some(small(s.t(
            "This subtitle has no lines",
            "Este subtítulo no tiene líneas",
        ))),
        Load::Ready(_) => None,
        Load::Empty | Load::Waiting => {
            Some(small(s.t("Reading the subtitle", "Leyendo el subtítulo")).key("lines-waiting"))
        }
        Load::Failed(error) => Some(frame::trouble(
            s,
            s.t("There is no subtitle.", "No hay subtítulo."),
            error,
            "lines-retry",
            |s, _| read_lines(s),
            k,
        )),
    };
    let zoom = row()
        .gap(space::S)
        .items_center()
        .child(
            text(on_screen(s.lang(), y.window.span_ms()))
                .key("zoom-value")
                // So that zooming does not push what is at its left.
                .min_w(134.0)
                .align(Align::End)
                .font(theme::digits(k.ty.text_small))
                .color(k.c.text_muted),
        )
        .child(
            Slider::new("zoom", y.window.zoom_level())
                .keyboard_step(0.05)
                .label("Zoom")
                .hide_label()
                .value_text(on_screen(s.lang(), y.window.span_ms()))
                .width(if room.narrow() { 160.0 } else { 120.0 })
                .on_change(|s: &mut State, level, _| {
                    let at = s.sync.viewer.at_ms as f64;
                    s.sync.window.zoom_to_level(level, at);
                })
                .build(k),
        );
    // Next to a short hint there is always the zoom control, and a phone has no wheel.
    let hint = small(if room.narrow() {
        s.t(
            "Drag the words until they match the voice. Drag the sound to move in time.",
            "Arrastra las palabras hasta que coincidan con la voz. Arrastra el sonido para moverte.",
        )
    } else {
        s.t(
            "Drag the words until they match the voice. Drag the sound to move in time; the wheel zooms.",
            "Arrastra las palabras hasta que coincidan con la voz, o el sonido para moverte. La rueda acerca.",
        )
    })
    .wrap()
    .shrink()
    .min_w(0.0);
    let below = if room.narrow() {
        col()
            .w_full()
            .gap(space::XS)
            .child(hint)
            .child(row().w_full().justify_end().child(zoom))
    } else {
        row()
            .w_full()
            .gap(space::L)
            .items_center()
            .child(hint.grow(1.0))
            .child(zoom)
    };
    col()
        .w_full()
        .gap(space::S)
        .child(waveform::view(
            s,
            Timeline {
                window: y.window,
                sound: y.sound.ready(),
                lines: y.lines.ready(),
                offset_ms: y.offset_ms,
                at_ms: y.viewer.at_ms,
                no_sound,
                no_lines,
            },
            k,
            room,
        ))
        .child(below)
}

/// How much of the video is on screen: `18 s`, `2 min`, `1 h 10 min`.
fn on_screen(lang: Lang, ms: f64) -> String {
    let seconds = ms / 1000.0;
    let much = match seconds {
        ..10.0 => {
            let text = format!("{seconds:.1} s");
            if lang == Lang::Es {
                text.replace('.', ",")
            } else {
                text
            }
        }
        ..120.0 => format!("{seconds:.0} s"),
        ..7_200.0 => format!("{:.0} min", seconds / 60.0),
        _ => format!("{:.0} h", seconds / 3_600.0),
    };
    match lang {
        Lang::En => format!("{much} on screen"),
        Lang::Es => format!("{much} en pantalla"),
    }
}

/// The sound comes all at once at the end, so the lane shows how far it is.
fn reading(s: &State, k: &Kit) -> El {
    let job = s.jobs.iter().find(|j| Some(j.id) == s.sync.listening);
    let fraction = job.and_then(shell::fraction);
    let what = s.t("Reading the sound", "Leyendo el sonido");
    let label = match fraction {
        Some(f) => format!("{what}, {:.0} %", f * 100.0),
        None => what.to_owned(),
    };
    let label = match s.lang() {
        Lang::En => label.replace(" %", "%"),
        Lang::Es => label,
    };
    row()
        .key("sound-waiting")
        .gap(space::M)
        .center()
        .child(
            text(label)
                .font(theme::digits(k.ty.text_small))
                .color(k.c.text_base),
        )
        .child(
            col()
                .w(140.0)
                .child(widgets::progress(what, fraction, 4.0, k)),
        )
        .child(
            Button::new(s.t("Cancel", "Cancelar"))
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut State| {
                    if let Some(job) = s.sync.listening {
                        s.cancel(job);
                    }
                })
                .build(k)
                .key("sound-cancel"),
        )
}

/// The lines around the moment, with the offset in their times. Pressing one goes there.
fn near(s: &State, k: &Kit, before: usize, after: usize) -> El {
    let y = &s.sync;
    let at = format::duration(Some(y.viewer.at_ms));
    let title = match s.lang() {
        Lang::En => format!("Lines near {at}"),
        Lang::Es => format!("Líneas cerca de {at}"),
    };
    let mut list = col().w_full().padding(space::S).child(
        text(title)
            .key("near-title")
            .role("heading")
            .font(theme::digits(k.ty.text_small))
            .color(k.c.text_muted)
            .px(space::S)
            .py(space::XS),
    );
    let Some(lines) = y.lines.ready().filter(|l| l.first().is_some()) else {
        let why = match y.lines {
            Load::Empty | Load::Waiting => s.t("Reading the subtitle", "Leyendo el subtítulo"),
            _ => s.t("No lines to show", "No hay líneas que mostrar"),
        };
        return list.child(
            text(why)
                .key("near-none")
                .font(k.ty.text_small)
                .color(k.c.text_faint)
                .px(space::S),
        );
    };
    // Room for the longest time there is, so the words start in one column.
    let clock = if y.window.length_ms < 3_600_000.0 {
        34.0
    } else {
        50.0
    };
    let now = y.line_ms();
    let current = lines.at(now);
    for line in lines.near(now, before, after) {
        let start = line.start_ms + y.offset_ms;
        let active = current == Some(line);
        list = list.child(
            row()
                .key(format!("line-{}", line.start_ms))
                .role("button")
                .focusable(true)
                .w_full()
                .gap(space::S)
                .px(space::S)
                .py(6.0)
                .items_start()
                .radius(k.radius.md)
                .hover(k.c.layer_02)
                .when(active, |r| r.fill(k.c.layer_02))
                .on_press(move |s: &mut State| seek(s, start as f64))
                .child(
                    el().w(3.0)
                        .h(18.0)
                        .radius(1.5)
                        .when(active, |e| e.fill(theme::layer(k, Layer::Subtitles))),
                )
                .child(
                    text(format::duration(Some(start.max(0) as u64)))
                        .font(theme::digits(k.ty.text_small))
                        .color(if active {
                            k.c.text_base
                        } else {
                            k.c.text_muted
                        })
                        .min_w(clock),
                )
                .child(
                    text(line.text.replace('\n', " "))
                        .font(k.ty.text_small)
                        .color(if active {
                            k.c.text_base
                        } else {
                            k.c.text_muted
                        })
                        .max_lines(2)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                ),
        );
    }
    list
}

fn offset(s: &State, k: &Kit) -> El {
    let ready = s.sync.lines.ready().is_some();
    let label = s.t("Offset", "Desfase");
    let wrong = parse_ms(&s.sync.offset_text.text).is_none();
    let field = TextInput::new(&s.sync.offset_text)
        .label(s.t("Offset in milliseconds", "Desfase en milisegundos"))
        .trailing(text("ms").font(k.ty.text_small).color(k.c.text_muted))
        .width(Some(104.0))
        .select_all_on_focus(true)
        .invalid(wrong)
        .on_edit(|s: &mut State| &mut s.sync.offset_text)
        .on_change(|s: &mut State, _: &mut Tx| {
            if let Some(ms) = parse_ms(&s.sync.offset_text.text) {
                s.sync.offset_ms = ms.clamp(-MAX_OFFSET, MAX_OFFSET);
            }
        })
        // Shows what counts when the text was too much or no number.
        .on_submit(|s: &mut State, _: &mut Tx| s.sync.set_offset(s.sync.offset_ms))
        .on_key_preview(|s: &mut State, ev, _| {
            let step = if ev.mods.shift { BIG_NUDGE } else { NUDGE };
            match ev.key {
                Key::Up => nudge(s, step),
                Key::Down => nudge(s, -step),
                _ => return false,
            }
            true
        })
        .build(k)
        .key("offset");
    let button = |ms: i64, key: &str| {
        let label = signed_ms(ms);
        Button::new(label.trim_end_matches(" ms"))
            .variant(ButtonVariant::Neutral)
            .disabled(!ready)
            .on_press(move |s: &mut State| nudge(s, ms))
            .build(k)
            .key(key.to_owned())
            .label(label)
            .grow(1.0)
            .w(0.0)
    };
    col()
        .key("offset-block")
        .w_full()
        .gap(space::S)
        .child(
            row()
                .w_full()
                .gap(space::S)
                .items_center()
                .child(
                    text(label)
                        .font(k.ty.body_medium)
                        .color(k.c.text_base)
                        .grow(1.0),
                )
                .child(
                    Button::new(s.t("Reset", "Poner a 0"))
                        .variant(ButtonVariant::Ghost)
                        .disabled(s.sync.offset_ms == 0)
                        .on_press(|s: &mut State, tx: &mut Tx| {
                            s.sync.set_offset(0);
                            // The button goes off. The arrows should go on nudging.
                            tx.focus("strip", false);
                        })
                        .build(k)
                        .key("offset-reset"),
                )
                .child(field),
        )
        .child(
            row()
                .w_full()
                .gap(space::S)
                .child(button(-BIG_NUDGE, "earlier-500"))
                .child(button(-NUDGE, "earlier-50"))
                .child(button(NUDGE, "later-50"))
                .child(button(BIG_NUDGE, "later-500")),
        )
}

/// Takes both minus signs and a plus. Nothing written is 0.
fn parse_ms(text: &str) -> Option<i64> {
    let text = text.trim().replace('−', "-");
    let text = text.trim_end_matches("ms").trim();
    if text.is_empty() {
        return Some(0);
    }
    text.parse().ok()
}

/// It only proposes: the person looks at it, and then it is an offset like any other.
fn alignment(s: &State, k: &Kit) -> El {
    let y = &s.sync;
    let small = |words: String| {
        text(words)
            .font(k.ty.text_small)
            .color(k.c.text_muted)
            .wrap()
            .max_w_full()
    };
    let block = col().key("alignment").w_full().gap(space::S);
    if y.aligning.is_some() {
        let what = s.t("Comparing with the voices", "Comparando con las voces");
        let job = s.jobs.iter().find(|j| Some(j.id) == y.aligning);
        return block
            .child(
                row()
                    .w_full()
                    .gap(space::S)
                    .items_center()
                    .child(small(what.to_owned()).grow(1.0))
                    .child(
                        Button::new(s.t("Cancel", "Cancelar"))
                            .variant(ButtonVariant::Ghost)
                            .on_press(|s: &mut State| {
                                if let Some(job) = s.sync.aligning {
                                    s.cancel(job);
                                }
                            })
                            .build(k)
                            .key("align-cancel"),
                    ),
            )
            .child(widgets::progress(
                what,
                job.and_then(shell::fraction),
                4.0,
                k,
            ));
    }
    if let Load::Ready(found) = &y.alignment {
        return block.child(proposal(s, found, k));
    }
    let why_not = match (&y.sound, &y.lines) {
        (_, Load::Ready(lines)) if lines.first().is_none() => Some(s.t(
            "It needs lines to compare.",
            "Necesita líneas que comparar.",
        )),
        (Load::Ready(_), Load::Ready(_)) => None,
        (Load::Empty, _) => Some(s.t(
            "It needs sound to compare.",
            "Necesita sonido con que comparar.",
        )),
        _ => Some(s.t(
            "It needs the sound and the lines first.",
            "Antes necesita el sonido y las líneas.",
        )),
    };
    let mut block = block.child(
        Button::new(s.t("Align automatically", "Alinear automáticamente"))
            .variant(ButtonVariant::Neutral)
            .disabled(why_not.is_some())
            .on_press(align)
            .build(k)
            .key("align")
            .w_full(),
    );
    if let Some(why) = why_not {
        block = block.child(small(why.to_owned()));
    } else if !s.tools.alass {
        block = block.child(small(
            s.t(
                "Approximate. It is more exact with alass installed.",
                "Es aproximado. Con alass instalado es más exacto.",
            )
            .to_owned(),
        ));
    }
    if let Load::Failed(error) = &y.alignment {
        let (why, detail) = shell::error_text(s, error);
        block = block.child(
            text(format!(
                "{} {why}",
                s.t("It could not be aligned.", "No se ha podido alinear.")
            ))
            .key("align-error")
            .font(k.ty.text_small)
            .color(k.c.danger.fg)
            .wrap()
            .max_w_full(),
        );
        if !detail.is_empty() {
            block = block.child(small(detail));
        }
    }
    block
}

fn proposal(s: &State, found: &Alignment, k: &Kit) -> El {
    let offset = signed_ms(found.offset_ms);
    let sure = (found.confidence.clamp(0.0, 1.0) * 100.0).round();
    let title = match s.lang() {
        Lang::En => format!("Found {offset}, {sure}% sure"),
        Lang::Es => format!("Encontrado {offset}, {sure} % seguro"),
    };
    let mut notes = match s.lang() {
        Lang::En => format!("Method: {}.", found.method),
        Lang::Es => format!("Método: {}.", found.method),
    };
    if !found.notes.is_empty() {
        notes.push(' ');
        notes.push_str(&found.notes);
    }
    if found.confidence < 0.5 {
        notes.push(' ');
        notes.push_str(s.t(
            "Look at a few lines before you save it.",
            "Mira unas cuantas líneas antes de guardarlo.",
        ));
    }
    let ms = found.offset_ms;
    col()
        .key("proposal")
        .role("status")
        .w_full()
        .padding(space::M)
        .gap(space::S)
        .radius(k.radius.md)
        .fill(k.c.bg_deep)
        .child(
            text(title)
                .key("proposal-title")
                .font(theme::digits(k.ty.body_medium))
                .color(k.c.text_base)
                .wrap()
                .max_w_full(),
        )
        .child(
            text(notes)
                .font(k.ty.text_small)
                .color(k.c.text_muted)
                .wrap()
                .max_w_full(),
        )
        .child(
            row()
                .gap(space::S)
                .child(
                    Button::new(s.t("Use it", "Usarlo"))
                        .variant(ButtonVariant::Neutral)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            s.sync.set_offset(ms);
                            tx.focus("strip", false);
                            s.sync.alignment = Load::Empty;
                        })
                        .build(k)
                        .key("proposal-use"),
                )
                .child(
                    Button::new(s.t("Discard", "Descartar"))
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut State| s.sync.alignment = Load::Empty)
                        .build(k)
                        .key("proposal-discard"),
                ),
        )
}

fn save_label(s: &State) -> String {
    let offset = signed_ms(s.sync.offset_ms);
    match s.lang() {
        Lang::En => format!("Save {offset}"),
        Lang::Es => format!("Guardar {offset}"),
    }
}

fn save_button(s: &State, k: &Kit) -> El {
    let ready = s.sync.unsaved() && s.sync.lines.ready().is_some();
    let label = if ready {
        save_label(s)
    } else {
        s.t("Save offset", "Guardar desfase").to_owned()
    };
    widgets::primary(label)
        .disabled(!ready)
        .on_press(save)
        .build(k)
        .key("sync-save")
        .w_full()
        .help(if ready {
            s.t(
                "You will see the changes before anything is written",
                "Verás los cambios antes de que se escriba nada",
            )
        } else {
            s.t("Move the subtitle first", "Mueve antes el subtítulo")
        })
}

/// "Save, discard or stay" over the screen, when something would lose the offset.
fn ask_first(s: &State, k: &Kit, room: Room, layer: &mut Vec<El>) {
    if s.sync.leaving.is_none() {
        return;
    }
    let stay = |s: &mut State| s.sync.leaving = None;
    let buttons = row()
        .w_full()
        .gap(space::S)
        .flex_wrap()
        .justify_end()
        .child(
            Button::new(s.t("Stay", "Quedarse"))
                .variant(ButtonVariant::Ghost)
                .on_press(stay)
                .build(k)
                .key("leave-stay"),
        )
        .child(
            Button::new(s.t("Discard it", "Descartarlo"))
                .variant(ButtonVariant::Neutral)
                .on_press(|s: &mut State, tx: &mut Tx| {
                    if let Some(then) = s.sync.leaving.take() {
                        go_on(s, then, tx);
                    }
                })
                .build(k)
                .key("leave-discard"),
        )
        .child(
            widgets::primary(save_label(s))
                .on_press(save)
                .build(k)
                .key("leave-save"),
        );
    Dialog::alert(
        "sync-leave",
        s.t("The offset is not saved", "El desfase no está guardado"),
    )
    .open(true)
    .fit()
    .width((room.width - 32.0).min(420.0))
    .close_button(false)
    .on_close(stay)
    .body_padded(true)
    .child(
        text(match s.lang() {
            Lang::En => format!(
                "The subtitle is moved {} on this screen, but not in the file.",
                signed_ms(s.sync.offset_ms)
            ),
            Lang::Es => format!(
                "El subtítulo está movido {} en esta pantalla, pero no en el archivo.",
                signed_ms(s.sync.offset_ms)
            ),
        })
        .font(k.ty.text_small)
        .color(k.c.text_muted)
        .wrap()
        .max_w_full(),
    )
    .child(el().h(space::L))
    .child(buttons)
    .build(k, layer);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_are_read_as_people_write_them() {
        for (text, ms) in [
            ("740", Some(740)),
            ("+740 ms", Some(740)),
            ("−200", Some(-200)),
            (" -5 ", Some(-5)),
            ("", Some(0)),
            ("-", None),
            ("1,5", None),
        ] {
            assert_eq!(parse_ms(text), ms, "{text:?}");
        }
        assert_eq!(signed_ms(740), "+740 ms");
        assert_eq!(signed_ms(-200), "−200 ms");
        assert_eq!(signed_ms(0), "0 ms");
    }

    #[test]
    fn the_zoom_says_how_much_is_on_screen() {
        assert_eq!(on_screen(Lang::Es, 1_500.0), "1,5 s en pantalla");
        assert_eq!(on_screen(Lang::En, 17_800.0), "18 s on screen");
        assert_eq!(on_screen(Lang::En, 2_650_000.0), "44 min on screen");
    }
}
