//! The library, used like a person would.

mod support;

use muxdesk_ui::fixture::{FOLDER, Scene, VIDEO};
use rune::Key;
use support::{NARROW, Person, WIDE};

#[test]
fn the_status_control_counts_and_filters() {
    let mut p = Person::at(WIDE, Scene::Normal, FOLDER);
    p.sees("7 of 25 videos play directly on");
    p.sees("5 Light conversion");
    p.sees("S01E02");

    p.click("status-1");
    p.sees("S02E01");
    p.misses("S01E02");
    // The other counts stay: they are the way out.
    p.sees("7 Direct");

    p.click("status-1");
    p.sees("S01E02");
}

#[test]
fn search_reads_reasons_and_escape_clears_it() {
    let mut p = Person::at(WIDE, Scene::Normal, FOLDER);
    p.type_in("search", "zzz");
    p.sees("No video matches");
    p.press(Key::Escape);
    p.sees("S01E02");

    // Still in the field.
    p.press(Key::Text("dts".to_owned()));
    p.sees("S02E01");
    p.misses("S01E02");
}

#[test]
fn fix_asks_for_a_plan_and_changes_nothing() {
    let mut p = Person::at(WIDE, Scene::Normal, VIDEO);
    p.click("details-fix");
    assert_eq!(p.asked("plan fix 1"), 1);
    assert_eq!(p.asked("apply"), 0);
    // The scripted backend has no plans, which is a state like any other.
    p.sees("There is no plan to show");
    p.click("plan-back");
    p.sees("7 of 25 videos");
}

#[test]
fn ticked_videos_are_fixed_together() {
    let mut p = Person::at(WIDE, Scene::Normal, FOLDER);
    p.click("select-all");
    p.sees("25 selected");
    // Only the ones a new container, audio or subtitle can help.
    p.click("fix-ticked");
    assert_eq!(p.asked("plan fix 6"), 1);
}

#[test]
fn another_device_judges_again_without_reading_the_folder() {
    let mut p = Person::at(WIDE, Scene::Normal, FOLDER);
    p.click("device-trigger");
    p.click_named("option", "iPhone, Safari");
    assert_eq!(p.asked("evaluate phone"), 1);
    assert_eq!(p.asked("scan"), 1);
}

#[test]
fn the_language_changes_at_once_and_is_remembered() {
    let mut p = Person::at(WIDE, Scene::Normal, FOLDER);
    let saved = p.asked("save_settings");
    p.click("app-menu-button");
    p.click("lang-es");
    p.press(Key::Escape);
    p.sees("7 de 25 vídeos se ven directamente en");
    assert!(p.asked("save_settings") > saved);
}

#[test]
fn a_running_scan_can_be_cancelled() {
    let mut p = Person::at(WIDE, Scene::Loading, FOLDER);
    p.sees("148 of 312");
    p.click("scan-cancel");
    assert_eq!(p.asked("cancel"), 1);
}

#[test]
fn a_folder_that_fails_offers_another_try() {
    let mut p = Person::at(WIDE, Scene::Failing, FOLDER);
    p.sees("The disk may be off".to_lowercase().as_str());
    p.click("retry");
    assert_eq!(p.asked("scan"), 2);
}

#[test]
fn a_narrow_window_shows_details_in_place_of_the_list() {
    let mut p = Person::at(NARROW, Scene::Normal, VIDEO);
    p.misses("DTS 5.1, default");
    p.click("show-details");
    p.sees("DTS 5.1, default");
    p.press(Key::Escape);
    p.misses("DTS 5.1, default");
}
