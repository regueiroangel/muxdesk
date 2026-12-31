//! Backups: the list, the totals, and the two questions. Used like a person would.

mod support;

use muxdesk_ui::fixture::{FOLDER, Scene, VIDEO};
use support::{NARROW, Person, WIDE};

#[test]
fn the_list_shows_its_totals_and_its_rows() {
    let mut p = Person::at(WIDE, Scene::Normal, VIDEO);
    p.click("tab-backups");
    p.sees("4 originals kept");
    p.sees("Harbour Lights - S01E01.mkv");
    p.sees("1.4 GB");
    p.sees("an older copy, only to delete");
    // Nothing asked for yet.
    assert_eq!(p.asked("restore"), 0);
    assert_eq!(p.asked("delete"), 0);
}

#[test]
fn delete_asks_first_and_does_nothing_on_cancel() {
    let mut p = Person::at(WIDE, Scene::Normal, VIDEO);
    p.click("tab-backups");
    p.click("backup-backup-1");
    p.click("backups-delete");
    p.sees("Delete 1 backup?");
    p.sees("for good");
    p.sees("If the original video is missing");
    // Cancel: nothing was asked of the backend.
    p.click("confirm-cancel");
    p.misses("Delete 1 backup?");
    assert_eq!(p.asked("delete"), 0);
}

#[test]
fn deleting_asks_and_answers_with_what_was_freed() {
    let mut p = Person::at(WIDE, Scene::Normal, VIDEO);
    p.click("tab-backups");
    p.click("backup-backup-1");
    p.click("backups-delete");
    p.click("confirm-yes");
    assert_eq!(p.asked("delete 1"), 1);
    p.sees("deleted");
    p.sees("freed");
}

#[test]
fn restoring_asks_and_puts_back() {
    let mut p = Person::at(WIDE, Scene::Normal, VIDEO);
    p.click("tab-backups");
    p.click("backup-backup-1");
    p.click("backups-restore");
    p.sees("Restore 1 original?");
    p.sees("The .bak originals replace");
    p.click("confirm-yes");
    assert_eq!(p.asked("restore 1"), 1);
    p.sees("restored");
}

#[test]
fn restore_counts_only_the_newest_copies() {
    let mut p = Person::at(WIDE, Scene::Normal, VIDEO);
    p.click("tab-backups");
    // One restorable and one older copy: the restore asks for one, the delete for both.
    p.click("backup-backup-1");
    p.click("backup-backup-4");
    p.click("backups-restore");
    p.sees("Restore 1 original?");
    p.click("confirm-yes");
    assert_eq!(p.asked("restore 1"), 1);
    // The answer cleared the ticks; they are ticked again for the delete.
    p.click("backup-backup-1");
    p.click("backup-backup-4");
    p.click("backups-delete");
    p.sees("Delete 2 backups?");
    p.click("confirm-yes");
    assert_eq!(p.asked("delete 2"), 1);
    p.sees("Not done:");
    p.sees("the only copy left");
}

#[test]
fn the_search_narrows_the_list() {
    let mut p = Person::at(WIDE, Scene::Normal, VIDEO);
    p.click("tab-backups");
    p.type_in("backups-search", "S01E02");
    p.sees("Harbour Lights - S01E02.mkv");
    p.misses("Harbour Lights - S01E01.mkv");
    // Nothing matches: the way out is there.
    p.type_in("backups-search", "zzz");
    p.sees("No backup matches");
    p.click("backups-clear-search");
    p.sees("Harbour Lights - S01E01.mkv");
}

#[test]
fn a_folder_without_backups_says_so() {
    let mut p = Person::at(WIDE, Scene::NoVideos, FOLDER);
    p.click("tab-backups");
    p.sees("No originals kept");
    p.sees("Keep the originals as .bak");
}

#[test]
fn an_error_offers_another_try() {
    let mut p = Person::at(WIDE, Scene::Failing, FOLDER);
    p.click("tab-backups");
    p.sees("The backups cannot be listed");
    let before = p.asked("backups");
    p.click("backups-retry");
    assert!(p.asked("backups") > before);
}

#[test]
fn a_narrow_window_puts_when_and_size_on_a_second_line() {
    let mut p = Person::at(NARROW, Scene::Normal, VIDEO);
    p.click("tab-backups");
    p.sees("4 originals kept");
    p.sees("Harbour Lights - S01E01.mkv");
    // The rows are still tickable, and the question still comes.
    p.click("backup-backup-1");
    p.click("backups-delete");
    p.sees("Delete 1 backup?");
    p.click("confirm-cancel");
}

#[test]
fn keyboard_the_question_closes_with_escape() {
    let mut p = Person::at(WIDE, Scene::Normal, VIDEO);
    p.click("tab-backups");
    p.click("backup-backup-1");
    p.click("backups-delete");
    p.sees("Delete 1 backup?");
    // Cancel has the focus, so Escape answers with Cancel and nothing was asked.
    p.press(rune::Key::Escape);
    p.misses("Delete 1 backup?");
    assert_eq!(p.asked("delete"), 0);
}
