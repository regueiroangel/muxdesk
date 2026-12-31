//! Clean tracks, used like a person would: the rule changes the plan, and Review opens it.

mod support;

use muxdesk_ui::fixture::{FOLDER, Scene};
use support::{NARROW, Person, WIDE};

#[test]
fn with_nothing_ticked_it_asks_for_videos() {
    let mut p = Person::at(WIDE, Scene::Planned, FOLDER);
    p.click("tab-clean");
    p.sees("Tick videos in the library first");
    assert_eq!(p.asked("plan clean"), 0);
    p.click("clean-library");
    p.sees("7 of 25 videos");
}

#[test]
fn the_languages_come_from_the_ticked_videos() {
    let mut p = Person::at(WIDE, Scene::Planned, FOLDER);
    p.click("select-all");
    p.click("tab-clean");
    p.sees("Audio to keep");
    p.sees("English  14 of 25");
    p.sees("Japanese  8 of 25");
    // Everything is kept, so nothing would change: it says what to do.
    p.sees("Nothing would change yet");
    assert_eq!(p.asked("plan clean 25"), 1);
}

#[test]
fn a_rule_change_makes_a_new_plan_and_review_opens_it() {
    let mut p = Person::at(WIDE, Scene::Planned, FOLDER);
    p.click("select-all");
    p.click("tab-clean");
    p.click("clean-audio-lang-eng");
    assert_eq!(p.asked("plan clean 25"), 2);
    p.sees("The English AAC 2.0 track is removed");
    p.sees("11 more videos stay as they are.");
    p.click("clean-review");
    assert_eq!(p.asked("plan clean 25"), 3);
    p.sees("Clean tracks in 25 videos");
    // Reviewing writes nothing; Apply lives there.
    assert_eq!(p.asked("apply"), 0);
}

#[test]
fn a_default_makes_its_change_too() {
    let mut p = Person::at(WIDE, Scene::Planned, FOLDER);
    p.click("select-all");
    p.click("tab-clean");
    p.click("clean-default-audio-trigger");
    p.click_named("option", "Spanish");
    p.sees("Spanish becomes the default audio");
}

#[test]
fn loading_a_rule_fills_the_form() {
    let mut p = Person::at(WIDE, Scene::Planned, FOLDER);
    p.click("select-all");
    p.click("tab-clean");
    p.click("clean-load");
    p.answer_file("keep-audio = [\"eng\", \"spa\"]\n");
    p.sees("Rule loaded");
    // The rule of the file: only English and Spanish stay.
    p.sees("The Japanese FLAC 2.0 track is removed");
    assert_eq!(p.asked("read_rule"), 1);
}

#[test]
fn saving_the_rule_asks_where() {
    let mut p = Person::at(WIDE, Scene::Planned, FOLDER);
    p.click("select-all");
    p.click("tab-clean");
    p.click("clean-save");
    p.answer_file("");
    p.sees("Rule saved as");
    assert_eq!(p.asked("write_rule"), 1);
}

#[test]
fn more_options_hold_the_rest_of_the_rule() {
    let mut p = Person::at(WIDE, Scene::Planned, FOLDER);
    p.click("select-all");
    p.click("tab-clean");
    p.misses("Remove image subtitles");
    p.click("clean-more");
    p.sees("Remove image subtitles");
    p.sees("Rename a language");
    p.click("clean-drop-image");
    p.sees("The Spanish PGS image subtitle is removed");
}

#[test]
fn an_error_says_so_and_offers_another_try() {
    let mut p = Person::at(WIDE, Scene::Normal, FOLDER);
    p.click("select-all");
    p.click("tab-clean");
    p.sees("There is no plan to show");
    p.click("clean-retry");
    assert_eq!(p.asked("plan clean 25"), 2);
}

#[test]
fn narrow_puts_the_rule_first_and_the_changes_under_it() {
    let mut p = Person::at(NARROW, Scene::Planned, FOLDER);
    p.click("select-all");
    p.click("tab-clean");
    p.sees("Audio to keep");
    p.sees("What will change");
}
