//! Backups.

use muxdesk_ui::fixture::{FOLDER, Scene, VIDEO};

use crate::{Do, Shot, shot};

pub const SHOTS: &[Shot] = &[
    shot(
        "backups-normal",
        Scene::Normal,
        VIDEO,
        &[Do::Click("tab-backups")],
    ),
    shot(
        "backups-question",
        Scene::Normal,
        VIDEO,
        &[
            Do::Click("tab-backups"),
            Do::Click("backup-backup-1"),
            Do::ClickIfNarrow("backup-backup-2"),
            Do::Click("backups-delete"),
        ],
    ),
    shot(
        "backups-empty",
        Scene::NoVideos,
        FOLDER,
        &[Do::Click("tab-backups")],
    ),
    shot(
        "backups-error",
        Scene::Failing,
        FOLDER,
        &[Do::Click("tab-backups")],
    ),
];
