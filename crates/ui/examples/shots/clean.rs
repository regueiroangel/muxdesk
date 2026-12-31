//! Clean tracks.

use muxdesk_ui::fixture::{FOLDER, Scene};

use crate::{Do, Shot, shot};

pub const SHOTS: &[Shot] = &[
    shot(
        "clean-normal",
        Scene::Planned,
        FOLDER,
        &[Do::Click("tab-clean")],
    ),
    shot(
        "clean-ticked",
        Scene::Planned,
        FOLDER,
        &[Do::Click("select-all"), Do::Click("tab-clean")],
    ),
    shot(
        "clean-rule",
        Scene::Planned,
        FOLDER,
        &[
            Do::Click("select-all"),
            Do::Click("tab-clean"),
            Do::Click("clean-audio-lang-eng"),
        ],
    ),
    shot(
        "clean-more",
        Scene::Planned,
        FOLDER,
        &[
            Do::Click("select-all"),
            Do::Click("tab-clean"),
            Do::Click("clean-more"),
        ],
    ),
    shot(
        "clean-loading",
        Scene::PlanSlow,
        FOLDER,
        &[
            Do::Click("select-all"),
            Do::Click("tab-clean"),
            Do::Click("clean-audio-lang-eng"),
        ],
    ),
    shot(
        "clean-error",
        Scene::Normal,
        FOLDER,
        &[Do::Click("select-all"), Do::Click("tab-clean")],
    ),
];
