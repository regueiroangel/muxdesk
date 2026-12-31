//! The folder browser: what shows when there is no system folder dialog.

mod support;

use muxdesk_ui::fixture::{FOLDER, Scene};
use support::{NARROW, Person, WIDE};

/// Opens the app's own browser: the system dialog is asked for and fails.
fn open_browser(p: &mut Person) {
    p.click("open-folder");
    p.without_system_folder_dialog();
}

#[test]
fn a_failed_system_dialog_opens_our_browser() {
    let mut p = Person::at(WIDE, Scene::Normal, FOLDER);
    open_browser(&mut p);
    p.sees("Open a folder");
    // The places, the folders of the folder open in the library, and the action.
    p.sees("Home");
    p.sees("Harbour Lights");
    p.sees("Kumo no Machi");
    p.sees("Open this folder");
    p.sees("No videos in this one");
}

#[test]
fn entering_a_folder_counts_its_videos() {
    let mut p = Person::at(WIDE, Scene::Normal, FOLDER);
    open_browser(&mut p);
    p.click_named("button", "Harbour Lights");
    p.sees("Season 1");
    // Into a season: it says how many videos are here.
    p.click_named("button", "Season 1");
    p.sees("3 videos in this one");
    p.click("browse-open");
    assert_eq!(p.asked("scan /srv/media/Video/Harbour Lights/Season 1"), 1);
    p.misses("Open this folder");
}

#[test]
fn backspace_goes_up_and_return_could_enter() {
    let mut p = Person::at(WIDE, Scene::Normal, FOLDER);
    open_browser(&mut p);
    p.click_named("button", "Harbour Lights");
    p.sees("Season 1");
    p.sees("Season 2");
    // Into a season, and Backspace undoes one step at a time.
    p.click_named("button", "Season 1");
    p.misses("Season 2");
    p.press(rune::Key::Backspace);
    p.sees("Season 1");
    p.sees("Season 2");
    p.press(rune::Key::Backspace);
    p.sees("/srv/media/Video");
    // At the root there is nothing above it.
    p.misses("Up");
    // Home comes back from anywhere.
    p.click_named("button", "Harbour Lights");
    p.click("browse-home");
    p.sees("Kumo no Machi");
    p.misses("Season 1");
}

#[test]
fn an_error_offers_another_try() {
    let mut p = Person::at(WIDE, Scene::Failing, FOLDER);
    open_browser(&mut p);
    p.sees("The folder cannot be read");
    let before = p.asked("list_dir");
    p.click("browse-retry");
    assert!(p.asked("list_dir") > before);
}

#[test]
fn a_narrow_window_keeps_the_same_column() {
    let mut p = Person::at(NARROW, Scene::Normal, FOLDER);
    open_browser(&mut p);
    p.sees("Open a folder");
    p.sees("Harbour Lights");
    p.sees("Open this folder");
    p.click_named("button", "Films");
    p.sees("3 videos in this one");
    p.click("browse-open");
    assert_eq!(p.asked("scan /srv/media/Video/Films"), 1);
}
