//! Colours, type and sizes. `docs/dev/rune-ui.md`, "Tokens", explains them.
//!
//! Screens take every colour from the [`Kit`] or from [`status`] and [`layer`]. A hex value outside
//! this file is a mistake.

use rune::{Color, Icon, TextStyle};
use rune_kit::{
    ButtonMetrics, BySize, CheckboxColors, FieldMetrics, Kit, PaletteFocus, PaletteSeed, Radius,
    SegmentedLook, StateColors,
};

use crate::model::{Layer, Status};

/// Space between things, in points. Nothing uses a number in between.
pub(crate) mod space {
    pub const XS: f32 = 4.0;
    pub const S: f32 = 8.0;
    pub const M: f32 = 12.0;
    pub const L: f32 = 16.0;
    pub const XL: f32 = 24.0;
}

/// The room is grey so the track colours and verdicts are the only colour in it.
pub(crate) fn kit(dark: bool) -> Kit {
    let c = |light: u32, night: u32| Color::srgb(if dark { night } else { light });
    let mut k = Kit::from_palette_focus(
        PaletteSeed {
            bg: c(0xf3f4f6, 0x32353b),
            fg: c(0x1f2227, 0xf1f0ee),
            accent: c(0x6a3fd0, 0xb99cff),
        },
        PaletteFocus::Accent,
    );
    k.dark = dark;
    k.c.page = c(0xdfe1e5, 0x26282d);
    k.c.bg_base = c(0xf3f4f6, 0x32353b);
    k.c.bg_deep = c(0xe7e9ec, 0x292b30);
    k.c.layer_01 = c(0xfbfbfc, 0x393c43);
    k.c.layer_02 = c(0xe4e6ea, 0x3f434a);
    k.c.layer_03 = c(0xd6d9de, 0x484c54);
    k.c.layer_04 = c(0xb4b8c0, 0x5a5f69);
    k.c.bg_button_neutral = c(0xe4e6ea, 0x43474f);
    k.c.text_muted = c(0x50565f, 0xb8bbc2);
    k.c.text_faint = c(0x686e78, 0x9a9ea7);
    k.c.icon_muted = k.c.text_muted;
    k.c.icon_faint = k.c.text_faint;
    // Primary actions.
    let action = c(0x6a3fd0, 0x7f56e0);
    k.c.bg_contrast = action;
    k.c.bg_icon_button_contrast = action;
    k.c.bg_accent = action;
    k.c.text_contrast = Color::WHITE;
    k.c.icon_contrast = Color::WHITE;
    k.c.submit_fg = Color::WHITE;
    k.c.submit_icon = Color::WHITE;
    k.c.submit_highlight = Color::TRANSPARENT;
    k.c.success = state(&k, c(0x1b6b35, 0x6fcf97), c(0x2b8a4b, 0x6fcf97));
    k.c.warning = state(&k, c(0x7d5000, 0xecb85a), c(0xc27c00, 0xecb85a));
    k.c.danger = state(&k, c(0xa8231b, 0xff8f86), c(0xcb3a30, 0xff8f86));
    k.c.info = state(&k, c(0x50565f, 0xb8bbc2), c(0x747a84, 0xa6a9b0));
    k.radius = Radius {
        xs: 2.0,
        sm: 4.0,
        md: 6.0,
        lg: 10.0,
        xl: 12.0,
    };
    let button = |height, padding_x, icon| ButtonMetrics {
        height,
        padding_x,
        radius: 6.0,
        icon,
    };
    k.metrics.button = Some(BySize {
        mini: button(22.0, 8.0, 12.0),
        small: button(26.0, 10.0, 14.0),
        regular: button(32.0, 12.0, 16.0),
        large: button(36.0, 16.0, 16.0),
        extra_large: button(40.0, 18.0, 18.0),
    });
    k.metrics.field = Some(FieldMetrics {
        height: 32.0,
        padding_x: 10.0,
        radius: 6.0,
        ..FieldMetrics::kit(&k)
    });
    // The kit's own edge disappears on a selected row.
    k.metrics.checkbox = Some(CheckboxColors {
        unchecked_border: Some(k.c.text_faint),
        fill: action,
        border: action,
        mark: Color::WHITE,
        ..CheckboxColors::kit(&k)
    });
    // Spanish labels differ in length more than English ones.
    k.segments_fit_labels = true;
    k.legible_text()
}

/// The sections in the top bar: no groove, only the current one is lit.
pub(crate) fn tabs(k: &Kit) -> SegmentedLook {
    SegmentedLook {
        track_fill: Color::TRANSPARENT,
        indicator_fill: k.c.layer_03,
        ..SegmentedLook::flat(k)
    }
}

/// Digits of equal width, for columns of numbers.
pub(crate) fn digits(style: TextStyle) -> TextStyle {
    style.features("'tnum' 1")
}

/// The one large text of a page.
pub(crate) fn headline(k: &Kit, narrow: bool) -> TextStyle {
    k.text(if narrow {
        TextStyle::new(17.0, 600.0).lh(23.0)
    } else {
        TextStyle::new(20.0, 600.0).lh(27.0)
    })
}

fn state(k: &Kit, fg: Color, icon: Color) -> StateColors {
    let over = k.c.bg_base;
    // Colours mix in linear light, where a little of a bright one goes a long way on a dark one.
    let (tint, edge) = if k.dark { (0.05, 0.2) } else { (0.16, 0.5) };
    StateColors {
        fg,
        icon,
        bg: over.mix(icon, tint),
        border: over.mix(icon, edge),
    }
}

/// Colour of a verdict. Always next to its shape and its word.
pub(crate) fn status(k: &Kit, status: Status) -> StateColors {
    match status {
        Status::Direct => k.c.success,
        Status::Light => k.c.warning,
        Status::Transcode => k.c.danger,
        Status::Unverified => k.c.info,
    }
}

/// Shape of a verdict: disc, diamond, square and ring tell them apart without colour.
pub(crate) fn status_shape(status: Status) -> &'static Icon {
    match status {
        Status::Direct => &DISC,
        Status::Light => &DIAMOND,
        Status::Transcode => &SQUARE,
        Status::Unverified => &RING,
    }
}

/// Colour of a layer of the file: the app icon's three tracks. Picture is purple, sound is blue
/// and text is yellow, here, in the details, on the sync screen and in the clip editor.
pub(crate) fn layer(k: &Kit, layer: Layer) -> Color {
    let c = |light: u32, night: u32| Color::srgb(if k.dark { night } else { light });
    match layer {
        Layer::Video => c(0x9141ac, 0xc878d4),
        Layer::Audio => c(0x1c71d8, 0x62a0ea),
        Layer::Subtitles => c(0xb58900, 0xf6d32d),
        Layer::Container => k.c.text_base,
    }
}

static DISC: Icon = Icon {
    name: "status-disc",
    view: 12.0,
    body: r#"<circle cx="6" cy="6" r="4.5" fill="currentColor"/>"#,
};
static DIAMOND: Icon = Icon {
    name: "status-diamond",
    view: 12.0,
    body: r#"<path d="M6 0.8L11.2 6L6 11.2L0.8 6Z" fill="currentColor"/>"#,
};
static SQUARE: Icon = Icon {
    name: "status-square",
    view: 12.0,
    body: r#"<path d="M2 2H10V10H2Z" fill="currentColor"/>"#,
};
static RING: Icon = Icon {
    name: "status-ring",
    view: 12.0,
    body: r#"<circle cx="6" cy="6" r="4" stroke="currentColor" stroke-width="1.6" stroke-dasharray="2.6 1.6"/>"#,
};
pub(crate) static MORE: Icon = Icon {
    name: "more",
    view: 16.0,
    body: r#"<circle cx="3.2" cy="8" r="1.4" fill="currentColor"/><circle cx="8" cy="8" r="1.4" fill="currentColor"/><circle cx="12.8" cy="8" r="1.4" fill="currentColor"/>"#,
};
pub(crate) static REFRESH: Icon = Icon {
    name: "refresh",
    view: 16.0,
    body: r#"<path d="M13 8A5 5 0 1 1 11.4 4.3L13 5.8M13 2.6V5.8H9.8" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_legible_in_both_themes() {
        for dark in [false, true] {
            let k = kit(dark);
            assert!(k.text_short_of_floor().is_empty(), "dark: {dark}");
            for s in Status::ALL {
                let ratio = status(&k, s).fg.contrast(k.c.bg_base);
                assert!(ratio >= 4.5, "{s:?} in dark {dark}: {ratio}");
            }
            assert!(k.c.text_contrast.contrast(k.c.bg_contrast) >= 4.5);
        }
    }

    #[test]
    fn track_colours_stand_out_from_the_panel() {
        for dark in [false, true] {
            let k = kit(dark);
            for l in [Layer::Video, Layer::Audio, Layer::Subtitles] {
                let ratio = layer(&k, l).contrast(k.c.bg_base);
                assert!(ratio >= 2.8, "{l:?} in dark {dark}: {ratio}");
            }
        }
    }
}
