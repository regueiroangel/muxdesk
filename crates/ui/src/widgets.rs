//! Pieces more than one screen uses. Everything else stays in its screen.

use rune::{Align, El, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Kit, Progress};

use crate::i18n;
use crate::model::{Lang, Layer, Status};
use crate::theme::{self, space};

/// `el.when(narrow, |e| e.gap(4.0))`: keeps a chain in one piece.
pub(crate) trait When: Sized {
    fn when(self, yes: bool, change: impl FnOnce(Self) -> Self) -> Self {
        if yes { change(self) } else { self }
    }
}

impl When for El {}

/// A verdict as shape, colour and word.
pub(crate) fn verdict(lang: Lang, status: Status, k: &Kit) -> El {
    row().gap(6.0).items_center().child(shape(status, k)).child(
        text(i18n::status(lang, status))
            .font(k.ty.text_small)
            .color(k.c.text_base),
    )
}

/// Only the shape, where the word is next to it or in a label.
pub(crate) fn shape(status: Status, k: &Kit) -> El {
    icon(theme::status_shape(status), 11.0).color(theme::status(k, status).icon)
}

/// The three layers of a file with the guilty one lit: picture, sound, text. The container is the
/// box around them. This is the picture of every "why" in the app.
pub(crate) fn stack(guilty: Layer, k: &Kit) -> El {
    let boxed = guilty == Layer::Container;
    let bar = |l: Layer| {
        let lit = l == guilty;
        el().size(12.0, 3.0).radius(1.0).fill(if lit {
            theme::layer(k, l)
        } else {
            k.c.layer_04
        })
    };
    col()
        .size(18.0, 17.0)
        .center()
        .gap(1.5)
        .radius(3.0)
        .a11y_hidden()
        .when(boxed, |b| b.border(1.5, theme::layer(k, Layer::Container)))
        .children([Layer::Video, Layer::Audio, Layer::Subtitles].map(bar))
}

/// The one action a screen is about. At most one per screen or dialog. (The kit's `Contrast` look
/// adds a gradient; this one is flat.)
pub(crate) fn primary(label: impl Into<String>) -> Button {
    Button::new(label).variant(ButtonVariant::Submit)
}

/// A progress bar whose text is somewhere else on screen: `label` is only for screen readers.
/// `None` while there is nothing to count.
pub(crate) fn progress(label: &str, fraction: Option<f32>, height: f32, k: &Kit) -> El {
    Progress::new(fraction)
        .color(k.c.bg_accent)
        .height(height)
        .build(k)
        .label(label)
        .w_full()
}

/// The panel most content sits on.
pub(crate) fn panel(k: &Kit) -> El {
    col()
        .w_full()
        .radius(k.radius.lg)
        .fill(k.c.bg_base)
        .clip_rounded(k.radius.lg)
}

/// A whole screen or panel that has nothing to show yet, and what to do about it. The same piece
/// serves empty, "no results" and error states, so they look alike everywhere.
pub(crate) struct Blank<'a> {
    pub title: &'a str,
    pub body: &'a str,
    /// Technical text for an error.
    pub detail: &'a str,
    pub action: Option<El>,
}

impl Blank<'_> {
    pub(crate) fn build(self, k: &Kit) -> El {
        let mut content = col()
            .key("blank")
            .w_full()
            .max_w(440.0)
            .gap(space::S)
            .items_center()
            .child(
                text(self.title)
                    .key("blank-title")
                    .role("heading")
                    .font(k.ty.body_medium)
                    .color(k.c.text_base)
                    .wrap()
                    .align(Align::Center)
                    .max_w_full(),
            )
            .child(
                text(self.body)
                    .key("blank-body")
                    .font(k.ty.text_small)
                    .color(k.c.text_muted)
                    .wrap()
                    .align(Align::Center)
                    .max_w_full(),
            );
        if !self.detail.is_empty() {
            content = content.child(
                text(self.detail)
                    .key("blank-detail")
                    .font(k.ty.text_xsmall)
                    .color(k.c.text_faint)
                    .wrap()
                    .align(Align::Center)
                    .max_w_full(),
            );
        }
        if let Some(action) = self.action {
            content = content.child(el().h(space::S)).child(action);
        }
        col()
            .w_full()
            .h_full()
            .center()
            .padding(space::XL)
            .child(content)
    }
}

/// A screen that waits for the backend. `fraction` is `None` while there is nothing to count.
pub(crate) fn waiting(
    title: &str,
    item: &str,
    fraction: Option<f32>,
    action: Option<El>,
    k: &Kit,
) -> El {
    let mut content = col()
        .key("waiting")
        .w_full()
        .max_w(360.0)
        .gap(space::M)
        .items_center()
        .child(
            text(title)
                .font(k.ty.body_medium)
                .color(k.c.text_base)
                .wrap()
                .align(Align::Center)
                .max_w_full(),
        )
        .child(progress(title, fraction, 6.0, k))
        .child(
            text(item)
                .key("waiting-item")
                .font(k.ty.text_small)
                .color(k.c.text_muted)
                .truncate_middle()
                .max_w_full(),
        );
    if let Some(action) = action {
        content = content.child(action);
    }
    col()
        .w_full()
        .h_full()
        .center()
        .padding(space::XL)
        .child(content)
}
