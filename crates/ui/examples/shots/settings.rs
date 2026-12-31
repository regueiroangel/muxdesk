//! Settings.

use muxdesk_ui::fixture::{FOLDER, Scene};

use crate::{Do, Shot, shot};

pub const SHOTS: &[Shot] = &[
    shot(
        "settings-normal",
        Scene::Normal,
        FOLDER,
        &[Do::Click("tab-settings")],
    ),
    shot(
        "settings-jellyfin",
        Scene::Normal,
        FOLDER,
        &[Do::Click("tab-settings"), Do::Click("jellyfin-change")],
    ),
    shot(
        "settings-jellyfin-test",
        Scene::Normal,
        FOLDER,
        &[
            Do::Click("tab-settings"),
            Do::Click("jellyfin-change"),
            Do::Click("jf-test"),
        ],
    ),
];
