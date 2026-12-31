//! The time line of the sync screen: ruler, sound and the strip of subtitle lines, and what the
//! pointer does on them. It draws only what is on screen, so two hours cost the same as two minutes.

use std::rc::Rc;

use rune::{
    Color, Cursor, Drag, El, Key, KeyEvent, MagnifyEvent, Phase, Shape, Tx, WheelEvent,
    canvas_with, col, el, row, text,
};
use rune_kit::Kit;

use super::frame::Lines;
use super::sync;
use crate::format;
use crate::model::{Layer, Waveform};
use crate::shell::Room;
use crate::state::State;
use crate::theme::{self, space};

const RULER: f32 = 22.0;
const STRIP: f32 = 36.0;
/// A press that travels less than this sets the moment instead of dragging.
const CLICK: f32 = 3.0;
/// From one bar of sound to the next.
const BAR: f32 = 3.0;
/// A line narrower than this has no room for its words.
const WORDS: f32 = 40.0;
/// As close as it gets, and how it opens: about 18 seconds on a wide window.
const CLOSEST: f64 = 1.0;
const OPENING: f64 = 20.0;

fn wave_height(room: Room) -> f32 {
    if room.narrow() { 92.0 } else { 120.0 }
}

// Sound -------------------------------------------------------------------------------------------

/// How loud the sound is, at every zoom: each level has half the points of the one before and
/// keeps the loudest of every two.
#[derive(Clone, Debug)]
pub(crate) struct Sound {
    per_ms: f64,
    levels: Vec<Vec<f32>>,
}

impl Sound {
    pub(crate) fn new(waveform: Waveform) -> Self {
        let mut levels = vec![waveform.peaks];
        while let Some(last) = levels.last().filter(|l| l.len() > 512) {
            let next = last
                .chunks(2)
                .map(|two| two.iter().copied().fold(0.0, f32::max))
                .collect();
            levels.push(next);
        }
        Self {
            per_ms: f64::from(waveform.points_per_second) / 1000.0,
            levels,
        }
    }

    pub(crate) fn length_ms(&self) -> u64 {
        if self.per_ms > 0.0 {
            (self.levels[0].len() as f64 / self.per_ms) as u64
        } else {
            0
        }
    }

    /// The loudest point between two moments. Looks at five points at most.
    fn loudest(&self, from_ms: f64, to_ms: f64) -> f32 {
        let (from, to) = (from_ms.max(0.0) * self.per_ms, to_ms.max(0.0) * self.per_ms);
        let level = ((to - from) / 2.0).max(1.0).log2() as usize;
        let level = level.min(self.levels.len() - 1);
        let size = f64::from(1_u32 << level);
        let points = &self.levels[level];
        let first = (from / size) as usize;
        let end = ((to / size).ceil() as usize).max(first + 1);
        points
            .get(first..end.min(points.len()))
            .map_or(0.0, |p| p.iter().copied().fold(0.0, f32::max))
    }
}

// The part on screen ------------------------------------------------------------------------------

/// Which part of the video the time line shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Window {
    /// Time at the left edge.
    pub start_ms: f64,
    pub ms_per_point: f64,
    /// In points. 0 until the first layout.
    pub width: f32,
    pub length_ms: f64,
}

impl Window {
    pub(crate) fn new(length_ms: u64) -> Self {
        Self {
            start_ms: 0.0,
            ms_per_point: OPENING,
            width: 0.0,
            length_ms: length_ms as f64,
        }
    }

    /// What is on screen, in milliseconds.
    pub(crate) fn span_ms(&self) -> f64 {
        self.ms_per_point * f64::from(self.width)
    }

    fn time_at(&self, x: f32) -> f64 {
        self.start_ms + f64::from(x) * self.ms_per_point
    }

    fn x_of(&self, ms: f64) -> f32 {
        ((ms - self.start_ms) / self.ms_per_point) as f32
    }

    /// The zoom at which the whole video is on screen.
    fn farthest(&self) -> f64 {
        (self.length_ms / f64::from(self.width.max(1.0))).max(CLOSEST)
    }

    fn move_to(&mut self, start_ms: f64) {
        self.start_ms = start_ms.clamp(0.0, (self.length_ms - self.span_ms()).max(0.0));
    }

    fn center(&mut self, ms: f64) {
        self.move_to(ms - self.span_ms() / 2.0);
    }

    /// Moves only when `ms` is out of sight.
    pub(crate) fn reveal(&mut self, ms: f64) {
        if !(self.start_ms..=self.start_ms + self.span_ms()).contains(&ms) {
            self.center(ms);
        }
    }

    /// Changes the zoom and keeps the time under `x` where it is.
    fn zoom(&mut self, factor: f64, x: f32) {
        let held = self.time_at(x);
        self.ms_per_point = (self.ms_per_point * factor).clamp(CLOSEST, self.farthest());
        self.move_to(held - f64::from(x) * self.ms_per_point);
    }

    /// Zooms around the moment `ms`, or around the middle when it is out of sight.
    pub(crate) fn zoom_around(&mut self, factor: f64, ms: f64) {
        let x = self.x_of(ms);
        let x = if (0.0..=self.width).contains(&x) {
            x
        } else {
            self.width / 2.0
        };
        self.zoom(factor, x);
    }

    /// 0 with the whole video on screen, 1 as close as it gets. Equal steps look equal.
    pub(crate) fn zoom_level(&self) -> f32 {
        let far = self.farthest().ln();
        if far <= 0.0 {
            return 1.0;
        }
        (1.0 - self.ms_per_point.ln() / far).clamp(0.0, 1.0) as f32
    }

    pub(crate) fn zoom_to_level(&mut self, level: f32, ms: f64) {
        let wanted = self.farthest().powf(f64::from(1.0 - level.clamp(0.0, 1.0)));
        self.zoom_around(wanted / self.ms_per_point, ms);
    }

    pub(crate) fn set_length(&mut self, length_ms: u64) {
        self.length_ms = length_ms as f64;
        self.zoom(1.0, 0.0);
    }

    fn set_width(&mut self, width: f32, at_ms: u64) {
        let first = self.width == 0.0;
        self.width = width;
        self.zoom(1.0, 0.0);
        if first {
            self.center(at_ms as f64);
        }
    }
}

// Drawing -----------------------------------------------------------------------------------------

/// Everything the time line shows.
pub(crate) struct Timeline<'a> {
    pub window: Window,
    pub sound: Option<&'a Rc<Sound>>,
    pub lines: Option<&'a Rc<Lines>>,
    pub offset_ms: i64,
    pub at_ms: u64,
    /// In place of the sound while there is none: progress, or why.
    pub no_sound: Option<El>,
    /// In place of the strip, the same.
    pub no_lines: Option<El>,
}

#[derive(Clone, Copy)]
struct Look {
    page: Color,
    ruler: Color,
    tick: Color,
    sound: Color,
    /// Sound with no line over it: this is what tells a wrong offset at a glance.
    unspoken: Color,
    over_sound: Color,
    line: Color,
    line_edge: Color,
    current: Color,
    playhead: Color,
}

impl Look {
    fn new(k: &Kit) -> Self {
        let (audio, subtitles) = (
            theme::layer(k, Layer::Audio),
            theme::layer(k, Layer::Subtitles),
        );
        let deep = k.c.bg_deep;
        // The yellow of the app icon. On light it is no colour for text or edges, but it fills well.
        let yellow = Color::srgb(0xf6d32d);
        // Colours mix in linear light: on dark, little is a lot.
        let tint = |light: f32, dark: f32| if k.dark { dark } else { light };
        Self {
            page: deep,
            ruler: k.c.bg_base,
            tick: k.c.layer_03,
            sound: audio,
            unspoken: deep.mix(audio, tint(0.45, 0.28)),
            over_sound: deep.mix(yellow, tint(0.22, 0.045)),
            line: deep.mix(yellow, tint(0.5, 0.12)),
            line_edge: deep.mix(subtitles, tint(0.8, 0.5)),
            current: deep.mix(yellow, tint(0.95, 0.34)),
            playhead: k.c.text_base,
        }
    }
}

pub(crate) fn view(s: &State, t: Timeline, k: &Kit, room: Room) -> El {
    let wave_height = wave_height(room);
    let height = RULER + wave_height + STRIP;
    let look = Look::new(k);
    let (window, offset, at) = (t.window, t.offset_ms, t.at_ms);
    let (sound, lines) = (t.sound.cloned(), t.lines.cloned());
    let drawing = canvas_with(move |[w, h], _| {
        let window = Window { width: w, ..window };
        draw(
            &window,
            sound.as_deref(),
            lines.as_deref(),
            offset,
            at,
            h,
            &look,
        )
    })
    .key("wave-drawing")
    .absolute(0.0, 0.0)
    .w_full()
    .h(height)
    .a11y_hidden();

    let hours = window.length_ms >= 3_600_000.0;
    let marks = marks(&window).map(|(ms, step)| {
        text(clock(ms, step, hours))
            .font(theme::digits(k.ty.text_xsmall))
            .color(k.c.text_faint)
            .absolute(window.x_of(ms) + 5.0, 3.0)
            .a11y_hidden()
    });
    let words = t
        .lines
        .iter()
        .flat_map(|lines| shown(lines, &window, offset))
        .filter(|(_, _, w)| *w >= WORDS)
        .map(|(line, x, w)| {
            text(line.text.replace('\n', " "))
                .font(k.ty.text_xsmall)
                .color(k.c.text_base)
                .absolute(x + 7.0, 10.0)
                .w(w - 14.0)
                .truncate()
                .a11y_hidden()
        });

    let position = format::duration(Some(at));
    let wave = el()
        .key("wave")
        .role("slider")
        .label(s.t("Moment of the video", "Momento del vídeo"))
        .range_value(at as f64, 0.0, window.length_ms)
        .a11y_value(position)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_full()
        .h(RULER + wave_height)
        .clip_soft(0.0)
        .touch_drag_axis(true)
        .on_drag(drag_wave)
        .on_key(step_moment)
        .on_layout(|s: &mut State, [_, _, w, _]| {
            let at = s.sync.viewer.at_ms;
            s.sync.window.set_width(w, at);
        })
        .children(marks);
    let strip = el()
        .key("strip")
        .role("slider")
        .label(s.t("Subtitle offset", "Desfase de los subtítulos"))
        .range_value(
            offset as f64,
            -(sync::MAX_OFFSET as f64),
            sync::MAX_OFFSET as f64,
        )
        .a11y_value(sync::signed_ms(offset))
        .focusable(true)
        .cursor(Cursor::Grab)
        .w_full()
        .h(STRIP)
        .clip_soft(0.0)
        .touch_drag_axis(true)
        .on_drag(drag_strip)
        .children(words);

    let mut panel = col()
        .key("timeline")
        .w_full()
        .h(height)
        .radius(k.radius.md)
        .clip_rounded(k.radius.md)
        .on_wheel(wheel)
        .on_magnify(pinch)
        .child(drawing)
        .child(wave)
        .child(strip);
    // What is missing says so in its own lane; the other one keeps working.
    if let Some(message) = t.no_sound {
        panel = panel.child(over("no-sound", RULER, wave_height, message, k));
    }
    if let Some(message) = t.no_lines {
        panel = panel.child(over("no-lines", RULER + wave_height, STRIP, message, k));
    }
    panel
}

/// A message in a lane, on a ground of its own: lines may run behind it.
fn over(key: &str, top: f32, height: f32, message: El, k: &Kit) -> El {
    col()
        .key(key.to_owned())
        .absolute(0.0, top)
        .w_full()
        .h(height)
        .px(space::M)
        .center()
        .child(
            row()
                .max_w_full()
                .px(space::M)
                .py(if height > STRIP { 3.0 } else { 0.0 })
                .radius(k.radius.md)
                .fill(k.c.bg_deep)
                .child(message),
        )
}

/// The moments the ruler names, and how far apart they are.
fn marks(window: &Window) -> impl Iterator<Item = (f64, f64)> {
    const STEPS: [f64; 16] = [
        100.0,
        200.0,
        500.0,
        1_000.0,
        2_000.0,
        5_000.0,
        10_000.0,
        15_000.0,
        30_000.0,
        60_000.0,
        120_000.0,
        300_000.0,
        600_000.0,
        900_000.0,
        1_800_000.0,
        3_600_000.0,
    ];
    let room = 76.0 * window.ms_per_point;
    let step = STEPS.into_iter().find(|s| *s >= room);
    let step = step.unwrap_or(7_200_000.0);
    let first = (window.start_ms / step).floor() as u64;
    let end = if window.width > 0.0 {
        window.start_ms + window.span_ms()
    } else {
        // Nothing is laid out yet.
        -1.0
    };
    (first..)
        .map(move |i| i as f64 * step)
        .take_while(move |ms| *ms <= end)
        .map(move |ms| (ms, step))
}

/// `12:04`, or `12:04.5` where the marks are closer than a second.
fn clock(ms: f64, step: f64, hours: bool) -> String {
    let whole = ms.round() as u64;
    let mut text = format::duration(Some(whole));
    if hours && whole < 3_600_000 {
        text = format!("0:{text:0>5}");
    }
    if step < 1_000.0 {
        text.push_str(&format!(".{}", whole % 1000 / 100));
    }
    text
}

/// The lines on screen with their left edge and width in points.
fn shown<'a>(
    lines: &'a Lines,
    window: &Window,
    offset_ms: i64,
) -> impl Iterator<Item = (&'a crate::model::Cue, f32, f32)> {
    let window = *window;
    let from = window.start_ms as i64 - offset_ms;
    let to = (window.start_ms + window.span_ms()).ceil() as i64 - offset_ms;
    lines.within(from, to).map(move |line| {
        let x = window.x_of((line.start_ms + offset_ms) as f64);
        let end = window.x_of((line.end_ms + offset_ms) as f64);
        // One that began before the left edge keeps its words in sight.
        let left = x.max(-6.0);
        (line, left, end.min(window.width + 6.0) - left)
    })
}

fn draw(
    window: &Window,
    sound: Option<&Sound>,
    lines: Option<&Lines>,
    offset_ms: i64,
    at_ms: u64,
    height: f32,
    look: &Look,
) -> Shape {
    let w = window.width;
    let strip_top = height - STRIP;
    let bars = (w / BAR).ceil() as usize;
    let mut shape = Shape::with_capacity(bars + 128)
        .rect([0.0, 0.0, w, RULER], look.ruler)
        .rect([0.0, RULER, w, height - RULER], look.page);
    for (ms, _) in marks(window) {
        shape = shape.rect([window.x_of(ms), 4.0, 1.0, RULER - 4.0], look.tick);
    }

    // Lines, joined where they are too thin to tell apart. That bounds them by the width.
    let mut spans: Vec<(f32, f32)> = Vec::new();
    let mut joined = false;
    for (_, x, width) in lines.into_iter().flat_map(|l| shown(l, window, offset_ms)) {
        match spans.last_mut() {
            Some((start, end)) if x - *end < 1.0 && (x - *start < 4.0 || width < 4.0) => {
                *end = end.max(x + width);
                joined = true;
            }
            _ => spans.push((x, x + width)),
        }
    }
    for (x, end) in &spans {
        shape = shape.rect([*x, RULER, end - x, strip_top - RULER], look.over_sound);
    }

    let (middle, reach) = (
        (RULER + strip_top) / 2.0,
        (strip_top - RULER) / 2.0 - space::S,
    );
    if let Some(sound) = sound {
        let mut span = spans.iter().peekable();
        // Whole bars from the start of the video, so they slide instead of flickering.
        let step = f64::from(BAR) * window.ms_per_point;
        let first = (window.start_ms / step).floor();
        for i in 0..=bars {
            let ms = (first + i as f64) * step;
            if ms >= window.length_ms {
                break;
            }
            let x = window.x_of(ms);
            while span.next_if(|(_, end)| *end < x + 1.0).is_some() {}
            let spoken = span.peek().is_some_and(|(start, _)| *start <= x + 1.0);
            // Quiet voices are still voices: the root lifts them.
            let half = (sound.loudest(ms, ms + step).sqrt() * reach).max(0.5);
            let colour = if spoken { look.sound } else { look.unspoken };
            shape = shape.rounded_rect([x, middle - half, BAR - 1.0, half * 2.0], 1.0, colour);
        }
    }

    let playhead = window.x_of(at_ms as f64);
    for (x, end) in &spans {
        let current = !joined && (*x..*end).contains(&playhead);
        let (fill, edge) = if current {
            (look.current, look.line_edge)
        } else {
            (look.line, look.line_edge)
        };
        let width = (end - x - 1.0).max(1.0);
        let radius = 4.0_f32.min(width / 2.0);
        shape = shape.rounded_rect([*x, strip_top + 5.0, width, STRIP - 10.0], radius, edge);
        if width > 4.0 {
            shape = shape.rounded_rect(
                [x + 1.0, strip_top + 6.0, width - 2.0, STRIP - 12.0],
                radius - 1.0,
                fill,
            );
        }
    }
    if (0.0..=w).contains(&playhead) {
        shape = shape
            .rect([playhead - 0.75, 6.0, 1.5, height - 6.0], look.playhead)
            .rounded_rect([playhead - 4.0, 4.0, 8.0, 8.0], 4.0, look.playhead);
    }
    shape
}

// The pointer and the keys ------------------------------------------------------------------------

/// Dragging moves in time, a click sets the moment. With Shift it moves the subtitle, for people
/// who aim at the sound.
fn drag_wave(s: &mut State, d: &mut Drag, tx: &mut Tx) {
    if d.press_mods().shift {
        return drag_strip(s, d, tx);
    }
    let start = s.sync.drag_from.1;
    match d.phase {
        Phase::Down => s.sync.drag_from.1 = s.sync.window.start_ms,
        Phase::Up if d.cancelled() => s.sync.window.start_ms = start,
        Phase::Up if d.dx.abs() < CLICK => {
            s.sync.window.start_ms = start;
            let ms = s.sync.window.time_at(d.x);
            sync::seek(s, ms);
        }
        Phase::Move | Phase::Up => {
            let travel = f64::from(d.dx) * s.sync.window.ms_per_point;
            s.sync.window.move_to(start - travel);
        }
    }
}

/// The subtitle follows the pointer to the millisecond, whatever the zoom.
fn drag_strip(s: &mut State, d: &mut Drag, _: &mut Tx) {
    if s.sync.lines.ready().is_none() {
        return;
    }
    let start = s.sync.drag_from.0;
    match d.phase {
        Phase::Down => s.sync.drag_from.0 = s.sync.offset_ms,
        Phase::Up if d.cancelled() => s.sync.set_offset(start),
        Phase::Up if d.dx.abs() < CLICK => {
            s.sync.set_offset(start);
            let ms = s.sync.window.time_at(d.x);
            sync::seek(s, ms);
        }
        Phase::Move | Phase::Up => {
            let travel = f64::from(d.dx) * s.sync.window.ms_per_point;
            s.sync.set_offset(start + travel.round() as i64);
        }
    }
}

/// Up and down zooms at the pointer, sideways moves in time.
fn wheel(s: &mut State, e: WheelEvent, tx: &mut Tx) -> bool {
    tx.instant();
    let window = &mut s.sync.window;
    if e.dx.abs() > e.dy.abs() {
        window.move_to(window.start_ms - f64::from(e.dx) * window.ms_per_point);
    } else {
        let factor = match e.ticks {
            Some(ticks) => 0.8_f64.powf(f64::from(ticks)),
            None => (f64::from(-e.dy) / 200.0).exp(),
        };
        window.zoom(factor, e.x);
    }
    true
}

/// Two fingers, or Ctrl and the wheel.
fn pinch(s: &mut State, e: MagnifyEvent, tx: &mut Tx) -> bool {
    tx.instant();
    let factor = 1.0 / f64::from(1.0 + e.delta).max(0.1);
    s.sync.window.zoom(factor, e.x);
    true
}

fn step_moment(s: &mut State, e: &KeyEvent, _: &mut Tx) -> bool {
    let step = if e.mods.shift { 10_000.0 } else { 1_000.0 };
    let at = s.sync.viewer.at_ms as f64;
    match e.key {
        Key::Left => sync::seek(s, at - step),
        Key::Right => sync::seek(s, at + step),
        Key::Home => sync::seek(s, 0.0),
        Key::End => sync::seek(s, f64::MAX),
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Cue;

    fn two_hours() -> Window {
        Window {
            width: 900.0,
            ..Window::new(7_200_000)
        }
    }

    #[test]
    fn zoom_keeps_the_time_under_the_pointer() {
        let mut w = two_hours();
        w.move_to(3_600_000.0);
        let held = w.time_at(250.0);
        for factor in [0.5, 0.8, 1.7, 3.0] {
            w.zoom(factor, 250.0);
            assert!((w.time_at(250.0) - held).abs() < 1e-6, "{factor}");
        }
    }

    #[test]
    fn the_window_never_leaves_the_video() {
        let mut w = two_hours();
        w.move_to(-5.0);
        assert_eq!(w.start_ms, 0.0);
        w.move_to(9e12);
        assert_eq!(w.start_ms + w.span_ms(), 7_200_000.0);
        w.zoom(1e9, 0.0);
        assert_eq!((w.start_ms, w.span_ms()), (0.0, 7_200_000.0));
        assert_eq!(w.zoom_level(), 0.0);
        w.zoom(1e-9, 0.0);
        assert_eq!(w.ms_per_point, CLOSEST);
        assert_eq!(w.zoom_level(), 1.0);
    }

    #[test]
    fn the_zoom_control_goes_there_and_back() {
        let mut w = two_hours();
        w.move_to(1_000_000.0);
        for level in [0.0, 0.3, 0.75, 1.0] {
            w.zoom_to_level(level, 1_005_000.0);
            assert!((w.zoom_level() - level).abs() < 1e-3, "{level}");
        }
    }

    #[test]
    fn a_short_sound_is_seen_at_every_zoom() {
        let mut peaks = vec![0.0; 180_000];
        peaks[90_001] = 1.0;
        let sound = Sound::new(Waveform {
            points_per_second: 25,
            peaks,
        });
        assert_eq!(sound.length_ms(), 7_200_000);
        let at = 90_001.0 * 40.0;
        for wide in [40.0, 90.0, 700.0, 24_000.0, 1_000_000.0] {
            assert_eq!(sound.loudest(at - wide / 2.0, at + wide / 2.0), 1.0);
        }
        assert_eq!(sound.loudest(at + 40_000.0, at + 40_100.0), 0.0);
        // Past the end there is silence, not a crash.
        assert_eq!(sound.loudest(8e6, 9e6), 0.0);
    }

    #[test]
    fn two_hours_draw_no_more_than_fits() {
        let k = theme::kit(true);
        let look = Look::new(&k);
        let sound = Sound::new(Waveform {
            points_per_second: 25,
            peaks: vec![0.5; 180_000],
        });
        let lines = Lines::new(
            (0..2_400)
                .map(|i| Cue {
                    start_ms: i * 3_000,
                    end_ms: i * 3_000 + 2_500,
                    text: "Line".to_owned(),
                })
                .collect(),
        );
        let mut w = two_hours();
        for level in [0.0, 0.4, 0.8, 1.0] {
            w.zoom_to_level(level, 3_600_000.0);
            let shape = draw(&w, Some(&sound), Some(&lines), 700, 3_600_000, 178.0, &look);
            assert!(
                shape.ops.len() < 1_300,
                "{} pieces at {level}",
                shape.ops.len()
            );
        }
    }

    #[test]
    fn the_ruler_counts_in_round_numbers() {
        let mut w = two_hours();
        w.zoom_to_level(1.0, 0.0);
        let names: Vec<String> = marks(&w).map(|(ms, step)| clock(ms, step, true)).collect();
        assert_eq!(names[..3], ["0:00:00.0", "0:00:00.1", "0:00:00.2"]);
        w.zoom_to_level(0.0, 0.0);
        let names: Vec<String> = marks(&w).map(|(ms, step)| clock(ms, step, true)).collect();
        assert_eq!(names[..3], ["0:00:00", "0:15:00", "0:30:00"]);
    }
}
