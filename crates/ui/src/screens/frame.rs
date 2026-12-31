//! What sync and preview share: the picture of one moment with the subtitle on it, the lines of a
//! subtitle, and the choice of tracks.

use rune::{Align, Color, El, Pixels, SurfaceFit, TextStyle, Tx, col, el, row, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, Kit, Select, SelectAppearance, SelectOption, SelectState,
};

use crate::backend::{Error, Result};
use crate::format;
use crate::i18n;
use crate::model::*;
use crate::shell;
use crate::state::State;
use crate::theme::space;
use crate::widgets::When;

/// What the picture is asked for: enough for a large window, and no more to carry around.
const MAX_WIDTH: u32 = 1280;
/// The last picture of a file sits a little before its end.
const BEFORE_END: u64 = 200;
const WIDESCREEN: f32 = 16.0 / 9.0;

// The picture -------------------------------------------------------------------------------------

/// The picture of one moment. One request at a time: while it is on its way only `at_ms` changes,
/// and the answer looks at it again. The old picture stays meanwhile, so nothing blinks.
#[derive(Default)]
pub(crate) struct Viewer {
    file: Option<FileId>,
    length_ms: Option<u64>,
    /// The moment the person wants to see.
    pub at_ms: u64,
    /// The moment on screen, its pixels and their width over their height.
    shown: Option<(u64, Pixels, f32)>,
    failed: Option<(u64, Error)>,
    /// The request on its way. An answer with another number is late and ignored.
    asked: Option<u64>,
    /// Height of the picture on screen, for the size of the subtitle.
    height: f32,
}

/// Where a screen keeps its viewer.
pub(crate) type Place = fn(&mut State) -> &mut Viewer;

impl Viewer {
    pub(crate) fn new(file: &MediaFile, at_ms: u64) -> Self {
        Self {
            file: Some(file.id.clone()),
            length_ms: file.duration_ms,
            at_ms,
            ..Self::default()
        }
    }

    /// The moment to ask the backend for.
    fn wanted(&self) -> u64 {
        self.length_ms
            .map_or(self.at_ms, |l| self.at_ms.min(l.saturating_sub(BEFORE_END)))
    }
}

/// Asks for the picture of `at_ms`, unless it is there or another one is still on its way.
pub(crate) fn ask(s: &mut State, place: Place) {
    if !s.tools.ffmpeg {
        return;
    }
    let viewer = place(s);
    let wanted = viewer.wanted();
    let known = viewer.shown.as_ref().is_some_and(|(at, ..)| *at == wanted)
        || viewer.failed.as_ref().is_some_and(|(at, _)| *at == wanted);
    if viewer.asked.is_some() || known {
        return;
    }
    let Some(file) = viewer.file.clone() else {
        return;
    };
    let id = s.new_id();
    place(s).asked = Some(id);
    let reply = s.reply(move |s, answer, tx| landed(s, place, id, wanted, answer, tx));
    s.backend.frame(file, wanted, MAX_WIDTH, reply);
}

fn landed(s: &mut State, place: Place, id: u64, at: u64, answer: Result<Frame>, tx: &mut Tx) {
    let viewer = place(s);
    if viewer.asked != Some(id) {
        return;
    }
    tx.instant();
    viewer.asked = None;
    match answer {
        Ok(frame) => {
            let ratio = frame.width as f32 / frame.height.max(1) as f32;
            let pixels = Pixels::from_rgba(frame.width, frame.height, frame.rgba);
            viewer.shown = Some((at, pixels, ratio));
            viewer.failed = None;
        }
        Err(error) => viewer.failed = Some((at, error)),
    }
    // The person may be somewhere else by now.
    ask(s, place);
}

fn retry(s: &mut State, place: Place) {
    place(s).failed = None;
    ask(s, place);
}

/// The picture in the middle of the room it is given, with `line` where a viewer reads it.
pub(crate) fn picture(s: &State, viewer: &Viewer, place: Place, line: Option<&str>, k: &Kit) -> El {
    let stage = col()
        .key("stage")
        .w_full()
        .min_h(0.0)
        .center()
        .radius(k.radius.md)
        .clip_rounded(k.radius.md);
    if !s.tools.ffmpeg {
        return stage.fill(k.c.bg_deep).px(space::L).child(
            text(s.t(
                "ffmpeg is missing. It is what reads the picture and the sound of a video.",
                "Falta ffmpeg. Es lo que lee la imagen y el sonido de un vídeo.",
            ))
            .key("missing-ffmpeg")
            .font(k.ty.text_small)
            .color(k.c.text_base)
            .align(Align::Center)
            .wrap()
            .max_w_full(),
        );
    }
    let Some((at, pixels, ratio)) = &viewer.shown else {
        return stage
            .fill(k.c.bg_deep)
            .px(space::M)
            .child(match &viewer.failed {
                Some((_, error)) => failed(s, error, place, k),
                None => text(s.t("Getting the picture", "Buscando la imagen"))
                    .key("picture-waiting")
                    .font(k.ty.text_small)
                    .color(k.c.text_muted),
            });
    };
    let size = (viewer.height * 0.052).clamp(13.0, 40.0);
    let mut frame = col()
        .key("frame")
        .aspect_fit(if *ratio > 0.0 { *ratio } else { WIDESCREEN })
        .items_center()
        .justify_end()
        .on_layout(move |s: &mut State, [_, _, _, h]| place(s).height = h)
        .child(
            el().key("frame-pixels")
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .role("image")
                .label(format!(
                    "{} {}",
                    s.t("Picture at", "Imagen en"),
                    format::duration(Some(*at))
                ))
                .pixels_fit(pixels, SurfaceFit::Fill),
        );
    if let Some(line) = line.filter(|l| !l.trim().is_empty()) {
        // Black and white like a player, in both themes: it belongs to the picture.
        frame = frame.child(
            text(line.trim())
                .key("subtitle")
                .font(k.text(TextStyle::new(size, 600.0).lh(size * 1.3)))
                .color(Color::WHITE)
                .text_stroke((size * 0.14).max(2.0), Color::BLACK)
                .align(Align::Center)
                .wrap()
                .max_w(viewer.height * ratio * 0.88)
                .mb(viewer.height * 0.05),
        );
    }
    let mut stage = stage.fill(Color::BLACK).child(frame);
    if let Some((_, error)) = &viewer.failed {
        stage = stage.child(
            row()
                .key("picture-note")
                .absolute(space::S, space::S)
                .px(space::S)
                .py(space::XS)
                .radius(k.radius.sm)
                .fill(k.c.bg_base)
                .child(failed(s, error, place, k)),
        );
    }
    stage
}

fn failed(s: &State, error: &Error, place: Place, k: &Kit) -> El {
    trouble(
        s,
        s.t("There is no picture here.", "Aquí no hay imagen."),
        error,
        "picture-retry",
        move |s, _| retry(s, place),
        k,
    )
}

/// One line that says what failed and why, with a way to try again. For a part of a screen that
/// must not stop the rest of it.
pub(crate) fn trouble(
    s: &State,
    what: &str,
    error: &Error,
    key: &str,
    again: impl Fn(&mut State, &mut Tx) + 'static,
    k: &Kit,
) -> El {
    let (why, detail) = shell::error_text(s, error);
    row()
        .gap(space::S)
        .center()
        .max_w_full()
        .child(
            text(format!("{what} {why}"))
                .key(format!("{key}-why"))
                .font(k.ty.text_small)
                .color(k.c.text_base)
                .wrap()
                .shrink()
                .min_w(0.0)
                .when(!detail.is_empty(), |t| t.help(detail)),
        )
        .child(
            Button::new(s.t("Try again", "Reintentar"))
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .on_press(again)
                .build(k)
                .key(key.to_owned()),
        )
}

// The lines ---------------------------------------------------------------------------------------

/// The lines of a subtitle in the order they are said.
#[derive(Clone, Debug)]
pub(crate) struct Lines {
    all: Vec<Cue>,
    longest_ms: i64,
}

impl Lines {
    pub(crate) fn new(mut all: Vec<Cue>) -> Self {
        all.sort_by_key(|c| c.start_ms);
        let longest_ms = all.iter().map(|c| c.end_ms - c.start_ms).max().unwrap_or(0);
        Self { all, longest_ms }
    }

    pub(crate) fn first(&self) -> Option<&Cue> {
        self.all.first()
    }

    pub(crate) fn end_ms(&self) -> i64 {
        self.all.last().map_or(0, |c| c.end_ms)
    }

    /// Lines on screen at some point between two moments of the subtitle.
    pub(crate) fn within(&self, from: i64, to: i64) -> impl Iterator<Item = &Cue> {
        let first = self
            .all
            .partition_point(|c| c.start_ms < from.saturating_sub(self.longest_ms));
        self.all[first..]
            .iter()
            .take_while(move |c| c.start_ms <= to)
            .filter(move |c| c.end_ms > from)
    }

    /// The line on screen at a moment of the subtitle. With two at once, the newer one.
    pub(crate) fn at(&self, ms: i64) -> Option<&Cue> {
        self.within(ms, ms).last()
    }

    /// Some lines before that moment and some after it.
    pub(crate) fn near(&self, ms: i64, before: usize, after: usize) -> &[Cue] {
        let next = self.all.partition_point(|c| c.start_ms <= ms);
        &self.all[next.saturating_sub(before)..(next + after).min(self.all.len())]
    }
}

// The tracks --------------------------------------------------------------------------------------

/// The track a player starts with.
pub(crate) fn first_audio(file: &MediaFile) -> Option<u32> {
    let main = file.audio.iter().find(|a| a.is_default);
    main.or(file.audio.first()).map(|a| a.index)
}

/// The first subtitle made of text: images cannot be read, nor moved.
pub(crate) fn first_subtitle(file: &MediaFile) -> Option<u32> {
    let text = file.subtitles.iter().find(|t| !t.image_based);
    text.map(|t| t.index)
}

/// Both screens let the person choose what to hear and what to read.
pub(crate) struct Selects<'a> {
    pub s: &'a State,
    pub file: &'a MediaFile,
    /// `sync` or `preview`: starts the keys.
    pub key: &'a str,
    pub width: f32,
    pub k: &'a Kit,
}

/// Whether a list is open, and where the screen keeps that.
pub(crate) type Open<'a> = (&'a SelectState, fn(&mut State) -> &mut SelectState);

impl Selects<'_> {
    pub(crate) fn audio(
        &self,
        current: Option<u32>,
        open: Open,
        pick: fn(&mut State, u32, &mut Tx),
        layer: &mut Vec<El>,
    ) -> El {
        let lang = self.s.lang();
        if self.file.audio.is_empty() {
            return none(self.s.t("No audio", "Sin audio"), self.k);
        }
        let options = self.file.audio.iter().map(|a| {
            let mut label = i18n::language(lang, &a.language);
            for part in [&a.codec, &a.channels] {
                label = format!("{label} {part}").trim_end().to_owned();
            }
            if let Some(title) = &a.title {
                label = format!("{label}, {title}");
            }
            SelectOption::new(a.index.to_string(), label)
        });
        let id = current.map(|i| i.to_string());
        Select::options(format!("{}-audio", self.key), options)
            .label("Audio")
            .appearance(SelectAppearance::Field)
            .width(self.width)
            .current(id.as_deref())
            .open_state(open.0, open.1)
            .on_choose(move |s: &mut State, id: &str, tx: &mut Tx| {
                if let Ok(index) = id.parse() {
                    pick(s, index, tx);
                }
            })
            .build(self.k, layer)
    }

    /// `nothing` names a first choice without subtitle. `images` says why those are off.
    pub(crate) fn subtitle(
        &self,
        current: Option<u32>,
        nothing: Option<&str>,
        images: &str,
        open: Open,
        pick: fn(&mut State, Option<u32>, &mut Tx),
        layer: &mut Vec<El>,
    ) -> El {
        let lang = self.s.lang();
        if self.file.subtitles.is_empty() {
            return none(self.s.t("No subtitles", "Sin subtítulos"), self.k);
        }
        let first = nothing.map(|label| SelectOption::new("none", label));
        let options = first.into_iter().chain(self.file.subtitles.iter().map(|t| {
            // The list shows only the label, so whatever tells two tracks apart is in it.
            let track = format!("{} {}", i18n::language(lang, &t.language), t.codec);
            let mut facts = vec![track.trim_end()];
            facts.extend(t.title.as_deref());
            if t.forced {
                facts.push(lang.t("forced", "forzados"));
            }
            if t.separate_file.is_some() {
                facts.push(lang.t("separate file", "archivo aparte"));
            }
            if t.image_based {
                facts.push(images);
            }
            SelectOption::new(t.index.to_string(), facts.join(", ")).disabled(t.image_based)
        }));
        let id = current.map_or("none".to_owned(), |i| i.to_string());
        Select::options(format!("{}-subtitle", self.key), options)
            .label(self.s.t("Subtitle", "Subtítulo"))
            .placeholder(self.s.t("Choose one", "Elige uno"))
            .appearance(SelectAppearance::Field)
            .width(self.width)
            .current(Some(&id))
            .open_state(open.0, open.1)
            .on_choose(move |s: &mut State, id: &str, tx: &mut Tx| pick(s, id.parse().ok(), tx))
            .build(self.k, layer)
    }
}

fn none(label: &str, k: &Kit) -> El {
    text(label).font(k.ty.text_small).color(k.c.text_muted)
}

/// Reads the lines of a subtitle. `land` decides whether the answer is still wanted.
pub(crate) fn read_lines(
    s: &State,
    file: FileId,
    subtitle: u32,
    land: impl FnOnce(&mut State, Result<Lines>) + Send + 'static,
) {
    let reply = s.reply(move |s, answer: Result<Vec<Cue>>, tx| {
        tx.instant();
        land(s, answer.map(Lines::new));
    });
    s.backend.cues(file, subtitle, reply);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(start_ms: i64, end_ms: i64) -> Cue {
        Cue {
            start_ms,
            end_ms,
            text: format!("{start_ms}"),
        }
    }

    #[test]
    fn lines_are_found_whatever_their_order_and_length() {
        let lines = Lines::new(vec![
            line(5_000, 6_000),
            line(0, 60_000),
            line(8_000, 9_000),
        ]);
        let within = |a, b| lines.within(a, b).map(|c| c.start_ms).collect::<Vec<_>>();
        assert_eq!(within(8_500, 8_600), [0, 8_000]);
        assert_eq!(within(6_000, 7_000), [0]);
        assert_eq!(within(60_000, 70_000), [0; 0]);
        // Two at once: the newer one is what a player adds last.
        assert_eq!(lines.at(5_500).map(|c| c.start_ms), Some(5_000));
        assert_eq!(lines.at(7_000).map(|c| c.start_ms), Some(0));
    }

    #[test]
    fn near_lines_stop_at_both_ends() {
        let lines = Lines::new((0..10).map(|i| line(i * 1_000, i * 1_000 + 500)).collect());
        assert_eq!(lines.near(0, 3, 2).len(), 3);
        assert_eq!(lines.near(5_200, 3, 2)[0].start_ms, 3_000);
        assert_eq!(lines.near(90_000, 3, 2).len(), 3);
        assert_eq!(lines.near(-5, 3, 2).len(), 2);
    }
}
