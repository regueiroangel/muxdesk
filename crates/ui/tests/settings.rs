//! Settings: devices, look, Jellyfin and the programs. Used like a person would.

mod support;

use muxdesk_ui::fixture::{FOLDER, Scene, VIDEO};
use support::{NARROW, Person, WIDE};

use std::fs;
use std::path::PathBuf;
use std::process;
use std::sync::atomic::{AtomicU32, Ordering};

/// A file with a device profile in it, for "Add from a file". `broken` in the text makes the
/// scripted backend refuse it, as a bad file would.
fn profile_file(name: &str, text: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    let dir = std::env::temp_dir().join(format!("muxdesk-settings-{}", process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!(
        "{}-{}.toml",
        NEXT.fetch_add(1, Ordering::Relaxed),
        name
    ));
    fs::write(&path, text).unwrap();
    path
}

fn profile_toml(name: &str) -> String {
    "id = \"my_projector\"\n".to_owned()
        + &format!("name = \"{name}\"\n")
        + "containers = [\"mp4\"]\nvideo_codecs = [\"h264\"]\nmax_video_bit_depth = 8\n"
        + "allow_hdr = false\naudio_codecs = [\"aac\"]\nmax_audio_channels = 2\n"
        + "subtitle_codecs = [\"subrip\"]\n"
}

#[test]
fn the_screen_has_its_five_groups() {
    let mut p = Person::at(WIDE, Scene::Normal, FOLDER);
    p.click("tab-settings");
    p.sees("Devices");
    p.sees("Look");
    p.sees("Jellyfin");
    p.sees("Programs");
    p.sees("About");
    // The programs on this computer, by name.
    p.sees("ffmpeg");
    p.sees("alass");
    p.sees("found");
    // The saved connection, without its key.
    p.sees("http://192.0.2.10:8096");
    p.misses("0123456789abcdef");
}

#[test]
fn language_and_theme_change_here_and_are_remembered() {
    let mut p = Person::at(WIDE, Scene::Normal, FOLDER);
    p.click("tab-settings");
    let saved = p.asked("save_settings");
    p.click("lang-es");
    p.sees("Dispositivos");
    assert!(p.asked("save_settings") > saved);
    p.click("theme-dark");
    assert!(p.asked("save_settings") > saved);
    // The menu still knows the language from Settings, not only from here.
    p.click("app-menu-button");
    p.press(rune::Key::Escape);
    p.sees("Apariencia");
}

#[test]
fn a_narrow_window_still_shows_every_group() {
    let mut p = Person::at(NARROW, Scene::Normal, FOLDER);
    p.click("tab-settings");
    p.sees("Devices");
    p.sees("Look");
    p.sees("Jellyfin");
    p.sees("Programs");
    p.sees("About");
}

#[test]
fn the_device_is_chosen_here() {
    let mut p = Person::at(WIDE, Scene::Normal, FOLDER);
    p.click("tab-settings");
    p.sees("Living room TV");
    // The first device starts in use; choosing the other one judges again.
    let before = p.asked("evaluate");
    p.click("choose-phone");
    assert!(p.asked("evaluate") > before);
    p.sees("in use");
    // And back.
    p.click("choose-living_room");
    assert!(p.asked("evaluate phone") >= 1);
}

#[test]
fn a_profile_file_is_added_and_becomes_the_device() {
    let mut p = Person::at(WIDE, Scene::Normal, FOLDER);
    p.click("tab-settings");
    let file = profile_file("projector", &profile_toml("My projector"));
    p.click("device-add");
    p.choose_file(&file);
    p.sees("Profile “My projector” loaded.");
    p.sees("My projector");
    p.sees("from a file");
    p.sees("in use");
    assert_eq!(p.asked("add_profile"), 1);
    // Removing it asks the backend and leaves it off the list. The notice that loaded it is
    // still up, so the row is the thing to look at.
    p.click("device-remove-custom-1");
    p.sees("Device removed.");
    p.misses("Remove");
    // The built-in ones stay.
    p.sees("Living room TV");
}

#[test]
fn a_profile_file_that_cannot_be_read_says_why() {
    let mut p = Person::at(WIDE, Scene::Normal, FOLDER);
    p.click("tab-settings");
    let file = profile_file("broken", "broken");
    p.click("device-add");
    p.choose_file(&file);
    p.sees("It may be damaged");
    p.sees("invalid profile TOML");
    p.misses("My projector");
}

#[test]
fn the_jellyfin_dialog_tests_what_is_typed() {
    let mut p = Person::at(WIDE, Scene::Normal, FOLDER);
    p.click("tab-settings");
    p.click("jellyfin-change");
    p.sees("Server address");
    p.sees("API key");
    p.sees("Refresh the library after changes");
    // The key is in the field but never on the screen.
    p.misses("0123456789abcdef");

    p.click("jf-test");
    p.sees("Connected to Attic.");

    // What counts is what is typed: a wrong key says so.
    p.type_in("jf-url", "http://wrong");
    p.click("jf-test");
    p.sees("does not accept the API key");

    // A server that does not answer.
    p.type_in("jf-url", "http://closed");
    p.click("jf-test");
    p.sees("The server does not answer");
}

#[test]
fn an_old_test_answer_never_overwrites_a_newer_one() {
    let mut p = Person::at(WIDE, Scene::Normal, FOLDER);
    p.click("tab-settings");
    p.click("jellyfin-change");
    // Two tests, one after the other: only the newest answer counts.
    p.click("jf-test");
    p.click("jf-test");
    p.sees("Connected to Attic.");
    p.misses("does not accept");
}

#[test]
fn saving_the_connection_closes_the_dialog() {
    let mut p = Person::at(WIDE, Scene::Normal, FOLDER);
    p.click("tab-settings");
    p.click("jellyfin-change");
    p.type_in("jf-url", "http://192.0.2.99:8096");
    p.click("jf-save");
    p.sees("Jellyfin settings saved.");
    p.misses("Server address");
    assert_eq!(p.asked("save_jellyfin"), 1);
    // What was saved is what the group says now.
    p.sees("http://192.0.2.99:8096");
}

#[test]
fn cancel_keeps_the_saved_connection() {
    let mut p = Person::at(WIDE, Scene::Normal, FOLDER);
    p.click("tab-settings");
    p.click("jellyfin-change");
    p.type_in("jf-url", "http://192.0.2.99:8096");
    p.click("jf-cancel");
    p.misses("Server address");
    assert_eq!(p.asked("save_jellyfin"), 0);
    p.sees("http://192.0.2.10:8096");
}

#[test]
fn refresh_now_lives_next_to_change() {
    let mut p = Person::at(WIDE, Scene::Normal, FOLDER);
    p.click("tab-settings");
    p.click("jellyfin-refresh");
    p.sees("Library refresh sent to Jellyfin.");
}

#[test]
fn the_key_stays_out_of_the_screen_reader_even_when_shown() {
    let mut p = Person::at(WIDE, Scene::Normal, FOLDER);
    p.click("tab-settings");
    p.click("jellyfin-change");
    // Hidden: the key is in the field, but not in the tree.
    p.misses("0123456789abcdef");
    // Shown on the pixels, the screen reader still gets nothing: it is a key.
    p.click("jf-show-key");
    p.misses("0123456789abcdef");
    // Hidden again, and the next visit starts hidden.
    p.click("jf-show-key");
    p.click("jf-cancel");
    p.click("jellyfin-change");
    p.misses("0123456789abcdef");
}

#[test]
fn a_video_keeps_the_screen_whole() {
    let mut p = Person::at(WIDE, Scene::Normal, VIDEO);
    p.click("tab-settings");
    p.sees("Devices");
    p.sees("http://192.0.2.10:8096");
}
