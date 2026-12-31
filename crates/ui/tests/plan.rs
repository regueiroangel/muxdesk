//! Review changes, used like a person would: a plan is shown, and only Apply writes.

mod support;

use muxdesk_ui::fixture::{FOLDER, Scene, VIDEO};
use support::{NARROW, Person, WIDE};

#[test]
fn apply_writes_the_plan_that_is_on_screen() {
    let mut p = Person::at(WIDE, Scene::Planned, VIDEO);
    p.click("details-fix");
    p.sees("AAC 5.1 from the DTS 5.1 track");
    assert_eq!(p.asked("plan fix 1"), 1);
    p.click("plan-apply");
    assert_eq!(p.asked("apply PlanId(1)"), 1);
}

#[test]
fn without_backups_it_asks_once_and_cancel_writes_nothing() {
    let mut p = Person::at(WIDE, Scene::Planned, VIDEO);
    p.click("details-fix");
    p.click("plan-backup");
    p.click("plan-apply");
    p.sees("Apply without a backup?");
    p.sees("deleted permanently");
    assert_eq!(p.asked("apply"), 0);
    p.click("plan-confirm-cancel");
    p.misses("Apply without a backup?");
    assert_eq!(p.asked("apply"), 0);
}

#[test]
fn without_backups_the_second_answer_does_write() {
    let mut p = Person::at(WIDE, Scene::Planned, VIDEO);
    p.click("details-fix");
    p.click("plan-backup");
    p.click("plan-apply");
    p.click("plan-confirm-apply");
    assert_eq!(p.asked("apply PlanId(1)"), 1);
}

#[test]
fn while_it_waits_it_says_so() {
    let mut p = Person::at(WIDE, Scene::PlanSlow, VIDEO);
    p.click("details-fix");
    p.sees("Working out the changes");
}

#[test]
fn a_missing_tool_keeps_the_plan_and_stops_apply() {
    let mut p = Person::at(WIDE, Scene::MissingTool, VIDEO);
    p.click("details-fix");
    p.sees("ffmpeg is missing");
    p.sees("AAC 5.1 from the DTS 5.1 track");
    p.click("plan-apply");
    assert_eq!(p.asked("apply"), 0);
}

#[test]
fn another_write_running_keeps_the_plan_and_stops_apply() {
    let mut p = Person::at(WIDE, Scene::Busy, VIDEO);
    p.click("details-fix");
    p.click("plan-apply");
    // The backend refuses; the plan stays and Apply goes off.
    assert_eq!(p.asked("apply PlanId(1)"), 1);
    p.sees("Other files are being written");
    p.click("plan-apply");
    assert_eq!(p.asked("apply PlanId(1)"), 1);
}

#[test]
fn changed_files_make_a_new_plan_by_themselves() {
    let mut p = Person::at(WIDE, Scene::Outdated, VIDEO);
    p.click("details-fix");
    p.click("plan-apply");
    p.sees("The files changed");
    assert_eq!(p.asked("plan fix 1"), 2);
    // The new plan is on screen, and nothing was written with the old one.
    p.sees("AAC 5.1 from the DTS 5.1 track");
}

#[test]
fn applying_shows_its_progress_and_cancel_finishes_safely() {
    let mut p = Person::at(WIDE, Scene::Applying, FOLDER);
    p.click("select-all");
    p.click("fix-ticked");
    p.click("plan-apply");
    p.sees("File 3 of 6");
    p.sees("Writing");
    p.click("plan-cancel");
    assert_eq!(p.asked("cancel"), 1);
    p.sees("Cancelled: 2 done, 4 untouched.");
}

#[test]
fn the_finished_run_says_what_failed_and_offers_undo() {
    let mut p = Person::at(WIDE, Scene::Finished, FOLDER);
    p.click("select-all");
    p.click("fix-ticked");
    p.click("plan-apply");
    p.sees("Fixed 5 of 6 files");
    p.sees("mkvmerge could not read the Spanish PGS subtitle");
    // The failed one comes first.
    assert!(
        p.screen().find("Failed").unwrap_or(usize::MAX)
            < p.screen().find("Done").unwrap_or(usize::MAX)
    );
    p.click("result-log-2");
    p.sees("Exit code 2");
    p.click("plan-undo");
    assert_eq!(p.asked("undo"), 1);
}

#[test]
fn a_late_answer_of_an_old_plan_is_ignored() {
    let mut p = Person::at(WIDE, Scene::PlanSlow, FOLDER);
    p.click("select-all");
    p.click("fix-ticked");
    assert_eq!(p.asked("plan fix 6"), 1);
    p.click("plan-back");
    p.click("clear-ticks");
    // The first Fix on the list: the first video of the second season.
    p.click_named_in("harbour-2-1", "button", "Fix");
    assert_eq!(p.asked("plan fix 1"), 1);
    // Both plans answer now; only the one on screen is shown.
    p.backend.release_plans();
    p.sees("Fix 1 video for");
    p.misses("Fix 6 videos for");
}

#[test]
fn with_nothing_to_change_it_says_so() {
    let mut p = Person::at(WIDE, Scene::PlannedEmpty, VIDEO);
    p.click("details-fix");
    p.sees("Nothing to change");
}

#[test]
fn narrow_still_says_what_it_is_doing() {
    let mut p = Person::at(NARROW, Scene::Planned, VIDEO);
    p.click("show-details");
    p.click("details-fix");
    p.sees("Fix 1 video");
    p.sees("Apply to 1 file");
}

#[test]
fn after_a_run_and_its_undo_the_library_is_read_again_without_leaving_the_page() {
    let mut p = Person::at(WIDE, Scene::Finished, FOLDER);
    p.click("select-all");
    p.click("fix-ticked");
    assert_eq!(p.asked("scan"), 1);
    p.click("plan-apply");
    assert_eq!(p.asked("scan"), 2);
    p.sees("Fixed 5 of 6 files");
    p.click("plan-undo");
    // The plan is made again from the videos as they are now.
    assert_eq!(p.asked("scan"), 3);
    assert_eq!(p.asked("plan fix 6"), 2);
    p.sees("Apply to 6 files");
}

#[test]
fn a_plan_made_again_reads_the_changed_files_first() {
    let mut p = Person::at(WIDE, Scene::Outdated, VIDEO);
    p.click("details-fix");
    p.click("plan-apply");
    assert_eq!(p.asked("scan"), 2);
    assert_eq!(p.asked("plan fix 1"), 2);
}
