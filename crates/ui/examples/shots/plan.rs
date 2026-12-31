//! Review changes.

use muxdesk_ui::fixture::{FOLDER, Scene, VIDEO};

use crate::{Do, Shot, shot};

pub const SHOTS: &[Shot] = &[
    shot(
        "plan-error",
        Scene::Normal,
        VIDEO,
        &[Do::ClickIfNarrow("show-details"), Do::Click("details-fix")],
    ),
    shot(
        "plan-plan",
        Scene::Planned,
        VIDEO,
        &[Do::ClickIfNarrow("show-details"), Do::Click("details-fix")],
    ),
    shot(
        "plan-fix-6",
        Scene::Planned,
        FOLDER,
        &[Do::Click("select-all"), Do::Click("fix-ticked")],
    ),
    shot(
        "plan-loading",
        Scene::PlanSlow,
        VIDEO,
        &[Do::ClickIfNarrow("show-details"), Do::Click("details-fix")],
    ),
    shot(
        "plan-empty",
        Scene::PlannedEmpty,
        VIDEO,
        &[Do::ClickIfNarrow("show-details"), Do::Click("details-fix")],
    ),
    shot(
        "plan-missing-tool",
        Scene::MissingTool,
        VIDEO,
        &[Do::ClickIfNarrow("show-details"), Do::Click("details-fix")],
    ),
    shot(
        "plan-busy",
        Scene::Busy,
        VIDEO,
        &[Do::ClickIfNarrow("show-details"), Do::Click("details-fix")],
    ),
    shot(
        "plan-applying-6",
        Scene::Applying,
        FOLDER,
        &[
            Do::Click("select-all"),
            Do::Click("fix-ticked"),
            Do::Click("plan-apply"),
        ],
    ),
    shot(
        "plan-cancelled",
        Scene::Applying,
        FOLDER,
        &[
            Do::Click("select-all"),
            Do::Click("fix-ticked"),
            Do::Click("plan-apply"),
            Do::Click("plan-cancel"),
        ],
    ),
    shot(
        "plan-finished",
        Scene::Finished,
        FOLDER,
        &[
            Do::Click("select-all"),
            Do::Click("fix-ticked"),
            Do::Click("plan-apply"),
        ],
    ),
    shot(
        "plan-log",
        Scene::Finished,
        FOLDER,
        &[
            Do::Click("select-all"),
            Do::Click("fix-ticked"),
            Do::Click("plan-apply"),
            Do::Click("result-log-2"),
        ],
    ),
    shot(
        "plan-outdated",
        Scene::Outdated,
        VIDEO,
        &[
            Do::ClickIfNarrow("show-details"),
            Do::Click("details-fix"),
            Do::Click("plan-apply"),
        ],
    ),
    shot(
        "plan-confirm",
        Scene::Planned,
        VIDEO,
        &[
            Do::ClickIfNarrow("show-details"),
            Do::Click("details-fix"),
            Do::Click("plan-backup"),
            Do::Click("plan-apply"),
        ],
    ),
];
