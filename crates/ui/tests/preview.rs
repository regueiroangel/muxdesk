//! The preview, used like a person would.

mod support;

use muxdesk_ui::ErrorKind;
use muxdesk_ui::fixture::{Answer, Media, Studio, VIDEO};
use rune::{Key, Mods};
use support::{NARROW, Person, WIDE};

fn previewing(media: Media) -> Person {
    let mut p = Person::watching(WIDE, media, VIDEO);
    p.click("open-preview");
    p
}

fn text(key: &str) -> Key {
    Key::Text(key.to_owned())
}

#[test]
fn it_opens_a_little_way_in_and_steps() {
    let mut p = previewing(Media::NORMAL);
    p.sees("4:25 / 44:11");
    p.click("on-5");
    p.click("on-1");
    p.sees("4:31 / 44:11");
    p.click("back-5");
    p.click("back-1");
    p.sees("4:25 / 44:11");
    p.press(Key::Right);
    p.press_with(Key::Right, Mods::SHIFT);
    p.sees("4:31 / 44:11");
}

#[test]
fn it_never_leaves_the_video() {
    let mut p = previewing(Media::NORMAL);
    let slider = p.middle("preview-moment");
    p.drag(slider, 900.0, Mods::default());
    p.sees("44:11 / 44:11");
    p.click("on-5");
    p.sees("44:11 / 44:11");
    p.drag(p.middle("preview-moment"), -900.0, Mods::default());
    p.click("back-5");
    p.sees("0:00 / 44:11");
}

#[test]
fn one_picture_at_a_time_and_the_old_one_stays() {
    let media = Media {
        frame: Answer::Waits,
        ..Media::NORMAL
    };
    let mut p = previewing(media);
    let studio = p.studio.clone().unwrap();
    p.sees("Getting the picture");
    for _ in 0..6 {
        p.click("on-1");
    }
    assert_eq!(p.asked("frame"), 1);
    let (at, reply) = studio.frames.borrow_mut().remove(0);
    reply(Ok(Studio::picture(at)));
    p.settle();
    // The first picture is on screen while the newest moment is on its way.
    p.sees("Picture at 4:25");
    p.misses("Getting the picture");
    assert_eq!(p.asked("frame"), 2);
    assert_eq!(p.asked(&format!("frame {}", at + 6_000)), 1);
}

#[test]
fn a_late_picture_of_a_closed_preview_is_ignored() {
    let media = Media {
        frame: Answer::Waits,
        ..Media::NORMAL
    };
    let mut p = previewing(media);
    p.press(Key::Escape);
    p.misses("Getting the picture");
    p.click("open-preview");
    let studio = p.studio.clone().unwrap();
    let (at, reply) = studio.frames.borrow_mut().remove(0);
    reply(Ok(Studio::picture(at)));
    p.settle();
    p.sees("Getting the picture");
}

#[test]
fn marks_make_a_clip_and_stay_after_closing() {
    let mut p = previewing(Media::NORMAL);
    p.sees("Mark a part to cut it out");
    p.press(text("i"));
    p.click("on-5");
    p.click("on-5");
    p.press(text("O"));
    p.sees("4:25 to 4:35, 10 s");
    p.press(Key::Escape);
    p.click("open-preview");
    p.sees("4:25 to 4:35, 10 s");
    // It opens at the start of the part.
    p.sees("4:25 / 44:11");
    p.click("preview-cut");
    p.misses("Start here");
    p.sees("Cut a clip from");
    // The clip screen starts with the marked part.
    p.sees("00:04:25.100");
}

#[test]
fn listening_says_when_it_plays_and_when_it_cannot() {
    let media = Media {
        listen: Answer::Waits,
        ..Media::NORMAL
    };
    let mut p = previewing(media);
    p.click("listen");
    p.sees("Playing");
    assert_eq!(p.asked("listen"), 1);

    let media = Media {
        listen: Answer::Fails(ErrorKind::Unreadable),
        ..Media::NORMAL
    };
    let mut p = previewing(media);
    p.click("listen");
    p.sees("There is no sound.");
}

#[test]
fn the_subtitle_can_be_changed_or_taken_away() {
    let mut p = previewing(Media::NORMAL);
    p.click("on-5");
    p.click("on-5");
    p.sees("Then who keeps lighting the lamp");
    p.click("preview-subtitle-trigger");
    p.sees("images: cannot be shown here");
    p.click("preview-subtitle-option-none");
    p.misses("Then who keeps lighting the lamp");
}

#[test]
fn it_fits_a_narrow_window() {
    let mut p = Person::watching(NARROW, Media::NORMAL, VIDEO);
    p.click("show-details");
    p.click("open-preview");
    p.click("mark-start");
    p.click("on-5");
    p.click("mark-end");
    p.sees("4:25 to 4:30, 5 s");
    p.click("preview-cut");
    p.sees("00:04:30.100");
}
