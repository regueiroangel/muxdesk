//! Cut a clip.

use muxdesk_ui::fixture::{Scene, VIDEO};

use crate::{Do, Shot, shot};

pub const SHOTS: &[Shot] = &[
    shot(
        "clip-normal",
        Scene::Normal,
        VIDEO,
        &[Do::ClickIfNarrow("show-details"), Do::Click("open-clip")],
    ),
    shot(
        "clip-discord",
        Scene::Normal,
        VIDEO,
        &[
            Do::ClickIfNarrow("show-details"),
            Do::Click("open-clip"),
            Do::Click("clip-format-discord"),
        ],
    ),
    shot(
        "clip-bad-start",
        Scene::Normal,
        VIDEO,
        &[
            Do::ClickIfNarrow("show-details"),
            Do::Click("open-clip"),
            Do::Type("clip-start", "x"),
        ],
    ),
    shot(
        "clip-bad-end",
        Scene::Normal,
        VIDEO,
        &[
            Do::ClickIfNarrow("show-details"),
            Do::Click("open-clip"),
            Do::Type("clip-end", "x"),
        ],
    ),
    shot(
        "clip-error",
        Scene::Normal,
        VIDEO,
        &[
            Do::ClickIfNarrow("show-details"),
            Do::Click("open-clip"),
            Do::Click("clip-export"),
        ],
    ),
];
