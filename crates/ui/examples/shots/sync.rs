//! Sync subtitles.

use muxdesk_ui::ErrorKind;
use muxdesk_ui::fixture::{Answer, FOLDER, Media, Scene, VIDEO};
use rune::{Key, Mods};

use crate::{Do, Shot, shot, studio};

const OPEN: Do = Do::Press(Key::Command('s'), Mods::SHIFT);
/// Nearly two hours.
const FILM: &str = "/srv/media/Video/Films/Salt Roads (2021).mkv";
/// A film whose subtitles are images, and one with none.
const IMAGES: &str = "/srv/media/Video/Films/Glass Harbour (2023) 2160p HDR.mkv";
const NONE: &str = "/srv/media/Video/Films/The Garden Under the Stairs (1962).avi";

pub const SHOTS: &[Shot] = &[
    studio("sync-normal", Media::NORMAL, VIDEO, &[OPEN]),
    studio(
        "sync-moved",
        Media::NORMAL,
        VIDEO,
        &[OPEN, Do::Drag("strip", 37.0)],
    ),
    studio(
        "sync-proposal",
        Media::NORMAL,
        VIDEO,
        &[OPEN, Do::Click("align")],
    ),
    studio(
        "sync-near",
        Media::NORMAL,
        VIDEO,
        &[OPEN, Do::Wheel("wave", 280.0)],
    ),
    studio(
        "sync-far",
        Media::NORMAL,
        FILM,
        &[OPEN, Do::Wheel("wave", -1500.0)],
    ),
    // What is under the fold in the narrow window.
    studio(
        "sync-below",
        Media::NORMAL,
        VIDEO,
        &[OPEN, Do::Wheel("stage", -900.0)],
    ),
    studio(
        "sync-unsure",
        Media {
            alass: false,
            ..Media::NORMAL
        },
        VIDEO,
        &[OPEN, Do::Click("align")],
    ),
    studio(
        "sync-no-alass",
        Media {
            alass: false,
            ..Media::NORMAL
        },
        VIDEO,
        &[OPEN],
    ),
    studio(
        "sync-aligning",
        Media {
            align: Answer::Waits,
            ..Media::NORMAL
        },
        VIDEO,
        &[OPEN, Do::Click("align")],
    ),
    studio(
        "sync-align-error",
        Media {
            align: Answer::Fails(ErrorKind::Unreadable),
            ..Media::NORMAL
        },
        VIDEO,
        &[OPEN, Do::Click("align")],
    ),
    studio(
        "sync-leave",
        Media::NORMAL,
        VIDEO,
        &[OPEN, Do::Click("later-500"), Do::Click("sync-back")],
    ),
    studio(
        "sync-reading",
        Media {
            sound: Answer::Waits,
            frame: Answer::Waits,
            ..Media::NORMAL
        },
        VIDEO,
        &[OPEN],
    ),
    studio(
        "sync-cancelled",
        Media {
            sound: Answer::Waits,
            ..Media::NORMAL
        },
        VIDEO,
        &[OPEN, Do::Click("sound-cancel")],
    ),
    studio(
        "sync-lines-waiting",
        Media {
            lines: Answer::Waits,
            ..Media::NORMAL
        },
        VIDEO,
        &[OPEN],
    ),
    studio(
        "sync-errors",
        Media {
            frame: Answer::Fails(ErrorKind::Unreadable),
            sound: Answer::Fails(ErrorKind::Unreadable),
            lines: Answer::Fails(ErrorKind::NotFound),
            ..Media::NORMAL
        },
        VIDEO,
        &[OPEN],
    ),
    studio(
        "sync-no-ffmpeg",
        Media {
            ffmpeg: false,
            ..Media::NORMAL
        },
        VIDEO,
        &[OPEN],
    ),
    studio("sync-images", Media::NORMAL, IMAGES, &[OPEN]),
    studio("sync-no-subtitles", Media::NORMAL, NONE, &[OPEN]),
    shot("sync-no-video", Scene::NoVideos, FOLDER, &[OPEN]),
    studio(
        "sync-choose",
        Media::NORMAL,
        VIDEO,
        &[OPEN, Do::Click("sync-subtitle-trigger")],
    ),
];
