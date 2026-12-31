//! muxdesk for the desktop: the shared interface over `muxdesk-core`, in one process.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod backend;
mod options;
#[cfg(test)]
mod real_changes;
#[cfg(test)]
mod real_jellyfin;
#[cfg(test)]
mod real_library;
#[cfg(test)]
mod real_media;

use std::rc::Rc;

use muxdesk_core::i18n;
use muxdesk_ui::Start;

use backend::Local;
use backend::settings::Store;

fn main() {
    let options = options::parse(std::env::args_os().skip(1));
    if let Some(lang) = options.lang {
        // For this run only: it is remembered when the person picks it in the menu.
        i18n::set_lang(lang);
    }
    // The same as `muxdesk-gui`, so the system finds the desktop entry and its icon.
    rune::set_app_id("muxdesk");
    if let Err(error) = rune::set_app_icon(include_bytes!("../../../assets/icon/muxdesk-512.png")) {
        eprintln!("muxdesk: no window icon: {error}");
    }
    let store = Store::new(Store::default_file());
    let start = Start {
        settings: store.load(),
        open: options.path.map(|p| p.to_string_lossy().into_owned()),
    };
    muxdesk_ui::app(Rc::new(Local::new(store)), start).run();
}
