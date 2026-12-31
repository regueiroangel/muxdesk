//! One module per screen, each with its own state and nobody else's. A new screen copies the shape
//! of [`library`]: a `Screen` with its state, `view` to draw it and functions on `State` that ask
//! the backend.

pub(crate) mod backups;
pub(crate) mod browse;
pub(crate) mod changes_list;
pub(crate) mod clean;
pub(crate) mod clip;
pub(crate) mod frame;
pub(crate) mod jellyfin;
pub(crate) mod library;
pub(crate) mod plan;
pub(crate) mod preview;
pub(crate) mod settings;
pub(crate) mod sync;
pub(crate) mod waveform;
