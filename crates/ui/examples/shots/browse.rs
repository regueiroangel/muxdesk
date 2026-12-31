//! The folder browser.

use muxdesk_ui::fixture::{FOLDER, Scene};

use crate::{Do, Shot, shot};

pub const SHOTS: &[Shot] = &[
    shot(
        "browse-root",
        Scene::Normal,
        FOLDER,
        &[Do::Click("open-folder"), Do::RefuseDialog],
    ),
    shot(
        "browse-inside",
        Scene::Normal,
        FOLDER,
        &[
            Do::Click("open-folder"),
            Do::RefuseDialog,
            Do::ClickNamed("Harbour Lights"),
            Do::ClickNamed("Season 1"),
        ],
    ),
    shot(
        "browse-error",
        Scene::Failing,
        FOLDER,
        &[Do::Click("open-folder"), Do::RefuseDialog],
    ),
];
