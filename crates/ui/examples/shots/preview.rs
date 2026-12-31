//! Preview.

use muxdesk_ui::ErrorKind;
use muxdesk_ui::fixture::{Answer, Media, VIDEO};

use rune::{Key, Mods};

use crate::{Do, Shot, studio};

const DETAILS: Do = Do::ClickIfNarrow("show-details");
const OPEN: Do = Do::Click("open-preview");

pub const SHOTS: &[Shot] = &[
    studio("preview-normal", Media::NORMAL, VIDEO, &[DETAILS, OPEN]),
    studio(
        "preview-marked",
        Media::NORMAL,
        VIDEO,
        &[
            DETAILS,
            OPEN,
            Do::Click("mark-start"),
            Do::Press(Key::Right, Mods::SHIFT),
            Do::Press(Key::Right, Mods::SHIFT),
            Do::Click("mark-end"),
        ],
    ),
    studio(
        "preview-waiting",
        Media {
            frame: Answer::Waits,
            listen: Answer::Waits,
            ..Media::NORMAL
        },
        VIDEO,
        &[DETAILS, OPEN, Do::Click("listen")],
    ),
    studio(
        "preview-errors",
        Media {
            frame: Answer::Fails(ErrorKind::Unreadable),
            listen: Answer::Fails(ErrorKind::Unreadable),
            lines: Answer::Fails(ErrorKind::NotFound),
            ..Media::NORMAL
        },
        VIDEO,
        &[DETAILS, OPEN, Do::Click("listen")],
    ),
    studio(
        "preview-no-ffmpeg",
        Media {
            ffmpeg: false,
            ..Media::NORMAL
        },
        VIDEO,
        &[DETAILS, OPEN],
    ),
    studio(
        "preview-choose",
        Media::NORMAL,
        VIDEO,
        &[DETAILS, OPEN, Do::Click("preview-subtitle-trigger")],
    ),
];
