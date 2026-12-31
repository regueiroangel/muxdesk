//! The muxdesk interface, for desktop and web. It knows nothing about files, ffmpeg or HTTP: see
//! [`Backend`]. Design: `docs/dev/rune-ui.md`. How to extend it: `docs/dev/rune-howto.md`.

mod backend;
#[cfg(feature = "fixture")]
pub mod fixture;
mod format;
mod i18n;
pub mod model;
mod screens;
mod shell;
mod state;
mod theme;
mod why;
mod widgets;

use std::rc::Rc;

use rune::{App, AppSpec};

pub use backend::{Backend, Error, ErrorKind, Job, OnProgress, Reply, Result};
pub use state::{Page, State};

/// Size of a new window.
pub const SIZE: (f32, f32) = (1280.0, 800.0);
/// The narrowest layout still works here.
pub const MIN_SIZE: (f32, f32) = (400.0, 480.0);

/// What to open first.
#[derive(Clone, Debug, Default)]
pub struct Start {
    pub settings: model::Settings,
    /// A folder or a video. Wins over the last folder.
    pub open: Option<String>,
}

/// Builds the app over `backend`. Work starts after the first frame.
pub fn app(backend: Rc<dyn Backend>, start: Start) -> App<State> {
    let app = App::new(AppSpec {
        min_size: Some(MIN_SIZE),
        poll: Some(|s: &mut State, _, tx| s.expire_notices(tx)),
        on_key: Some(shell::on_key),
        ..AppSpec::new(
            "muxdesk",
            SIZE,
            || unreachable!("App::init replaces this"),
            shell::view,
        )
    });
    let (for_state, ready) = (app.handle(), app.handle());
    let open = start.open.or_else(|| start.settings.last_folder.clone());
    app.init(move || State::new(backend, for_state, start.settings))
        .on_ready(move |_| {
            let open = open.clone();
            ready.update(|s, tx| {
                tx.instant();
                s.start(open, tx);
            });
        })
}
