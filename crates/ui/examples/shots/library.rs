//! The library in all its states.

use muxdesk_ui::fixture::{FOLDER, Scene, VIDEO};

use crate::{Do, Shot, shot};

pub const SHOTS: &[Shot] = &[
    shot("library-normal", Scene::Normal, VIDEO, &[]),
    shot(
        "library-filtered",
        Scene::Normal,
        VIDEO,
        &[Do::Click("status-1")],
    ),
    shot(
        "library-ticked",
        Scene::Normal,
        VIDEO,
        &[Do::Click("select-all")],
    ),
    shot(
        "library-details",
        Scene::Normal,
        VIDEO,
        &[Do::ClickIfNarrow("show-details")],
    ),
    shot(
        "library-nomatch",
        Scene::Normal,
        VIDEO,
        &[Do::Type("search", "zzz")],
    ),
    shot("library-empty", Scene::Normal, "", &[]),
    shot("library-novideos", Scene::NoVideos, FOLDER, &[]),
    shot("library-loading", Scene::Loading, FOLDER, &[]),
    shot("library-error", Scene::Failing, FOLDER, &[]),
];
