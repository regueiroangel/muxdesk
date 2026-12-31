//! What is around every screen.

use muxdesk_ui::fixture::{Scene, VIDEO};

use crate::{Do, Shot, shot};

pub const SHOTS: &[Shot] = &[shot(
    "menu-open",
    Scene::Normal,
    VIDEO,
    &[Do::Click("app-menu-button")],
)];
