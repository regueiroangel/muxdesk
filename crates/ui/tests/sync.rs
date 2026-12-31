//! Subtitle sync, used like a person would. It opens at 20 ms per point, and `+` halves that.

mod support;

use muxdesk_ui::ErrorKind;
use muxdesk_ui::fixture::{Answer, FOLDER, Media, Scene, Studio, VIDEO};
use rune::{Key, Mods};
use support::{NARROW, Person, WIDE};

const FILMS: &str = "/srv/media/Video/Films";

fn syncing(media: Media) -> Person {
    let mut p = Person::watching(WIDE, media, VIDEO);
    p.press_with(Key::Command('s'), Mods::SHIFT);
    p
}

fn zoom_in(p: &mut Person) {
    p.press(Key::Text("+".to_owned()));
}

/// The moment of the last picture that was asked for.
fn last_frame(p: &Person) -> i64 {
    let calls = p.backend.calls.borrow();
    let last = calls.iter().rfind(|c| c.starts_with("frame ")).unwrap();
    last["frame ".len()..].parse().unwrap()
}

#[test]
fn dragging_the_strip_moves_the_subtitle_to_the_millisecond() {
    let mut p = syncing(Media::NORMAL);
    let strip = p.middle("strip");
    p.drag(strip, 37.0, Mods::default());
    p.sees("Save +740 ms");
    // Twice as close, the same way is half the time.
    zoom_in(&mut p);
    p.drag(strip, -37.0, Mods::default());
    p.sees("Save +370 ms");
    // Shift on the sound does the same.
    let wave = p.middle("wave");
    p.drag(wave, -50.0, Mods::SHIFT);
    p.sees("Save −130 ms");
}

#[test]
fn escape_in_the_middle_of_a_drag_puts_it_back() {
    let mut p = syncing(Media::NORMAL);
    let (x, y) = p.middle("strip");
    p.rt.pointer_move(x, y);
    p.rt.pointer_down(x, y);
    p.rt.pointer_move(x + 60.0, y);
    p.settle();
    p.sees("Save +1200 ms");
    p.press(Key::Escape);
    p.rt.pointer_up(x + 60.0, y);
    p.settle();
    p.sees("Save offset");
    p.misses("The offset is not saved");
    p.sees("Lines near");
}

#[test]
fn dragging_the_sound_moves_in_time_and_a_click_sets_the_moment() {
    let mut p = syncing(Media::NORMAL);
    let (x, y) = p.middle("wave");
    p.click("wave");
    let before = last_frame(&p);
    p.drag((x, y), -100.0, Mods::default());
    // Moving alone changes no moment, and no offset.
    assert_eq!(last_frame(&p), before);
    p.sees("Save offset");
    p.click("wave");
    assert_eq!(last_frame(&p) - before, 2_000);
}

#[test]
fn the_wheel_keeps_the_time_under_the_pointer() {
    let mut p = syncing(Media::NORMAL);
    let (x, y) = p.middle("wave");
    let at = (x + 210.0, y);
    let moment = |p: &mut Person| {
        p.drag(at, 0.0, Mods::default());
        last_frame(p)
    };
    let before = moment(&mut p);
    for turn in [150.0, 80.0, -120.0] {
        p.wheel(at, turn);
        assert!((moment(&mut p) - before).abs() <= 1, "after {turn}");
    }
    // It did zoom: next to it is another time.
    p.wheel(at, 150.0);
    p.drag((at.0 + 100.0, at.1), 0.0, Mods::default());
    let near = last_frame(&p) - before;
    assert!((100..1_200).contains(&near), "{near} ms for 100 points");
}

#[test]
fn keys_and_buttons_nudge() {
    let mut p = syncing(Media::NORMAL);
    p.press(Key::Right);
    p.press_with(Key::Right, Mods::SHIFT);
    p.sees("Save +550 ms");
    p.press_with(Key::Left, Mods::SHIFT);
    p.press(Key::Left);
    p.press(Key::Left);
    p.sees("Save −50 ms");
    p.click("later-500");
    p.click("later-50");
    p.click("earlier-50");
    p.sees("Save +450 ms");
    p.click("offset-reset");
    p.sees("Save offset");
}

#[test]
fn the_field_takes_what_people_write_and_one_hour_at_most() {
    let mut p = syncing(Media::NORMAL);
    p.click("offset");
    p.press(Key::Command('a'));
    p.press(Key::Text("-1234".to_owned()));
    p.sees("Save −1234 ms");
    // Arrows stay in the field, up and down nudge.
    p.press(Key::Left);
    p.sees("Save −1234 ms");
    p.press(Key::Up);
    p.sees("Save −1184 ms");
    p.press(Key::Command('a'));
    p.press(Key::Text("99999999".to_owned()));
    p.sees("Save +3600000 ms");
}

#[test]
fn only_one_picture_is_on_its_way_and_the_newest_wish_waits() {
    let media = Media {
        frame: Answer::Waits,
        ..Media::NORMAL
    };
    let mut p = syncing(media);
    let studio = p.studio.clone().unwrap();
    assert_eq!(p.asked("frame"), 1);
    p.sees("Getting the picture");

    let (x, y) = p.middle("wave");
    for i in 0..5 {
        p.drag((x + 20.0 * i as f32, y), 0.0, Mods::default());
    }
    assert_eq!(p.asked("frame"), 1);
    let answer = |p: &mut Person| {
        let (at, reply) = studio.frames.borrow_mut().remove(0);
        reply(Ok(Studio::picture(at)));
        p.settle();
        at as i64
    };
    let first = answer(&mut p);
    // Four wishes in between were never asked for.
    assert_eq!(p.asked("frame"), 2);
    let newest = last_frame(&p);
    assert!(newest > first);
    p.misses("Getting the picture");
    answer(&mut p);
    assert_eq!(p.asked("frame"), 2);
}

#[test]
fn a_late_answer_for_another_video_is_ignored() {
    let media = Media {
        frame: Answer::Waits,
        ..Media::NORMAL
    };
    let mut p = syncing(media);
    p.press(Key::Escape);
    p.press_with(Key::Command('s'), Mods::SHIFT);
    let studio = p.studio.clone().unwrap();
    assert_eq!(studio.frames.borrow().len(), 2);
    let (at, reply) = studio.frames.borrow_mut().remove(0);
    reply(Ok(Studio::picture(at)));
    p.settle();
    p.sees("Getting the picture");
}

#[test]
fn leaving_with_an_unsaved_offset_asks() {
    let mut p = syncing(Media::NORMAL);
    p.click("later-500");
    // Every way out is guarded.
    for way in [Key::Escape, Key::Function(5), Key::Command('2')] {
        p.press(way);
        p.sees("The offset is not saved");
        p.click("leave-stay");
        p.sees("Save +500 ms");
        p.misses("The offset is not saved");
    }
    assert_eq!(p.asked("scan"), 1);
    p.click("tab-settings");
    p.click("leave-discard");
    p.misses("Lines near");
    p.click("tab-library");
    // Coming back starts from zero.
    p.press_with(Key::Command('s'), Mods::SHIFT);
    p.sees("Save offset");
    p.press(Key::Escape);
    p.sees("7 of 25 videos");
}

#[test]
fn another_subtitle_starts_from_zero_and_asks_first() {
    let path =
        "/srv/media/Video/Kumo no Machi/[Tide] Kumo no Machi - S01E01 (BD 1080p Hi10P FLAC).mkv";
    let mut p = Person::watching(WIDE, Media::NORMAL, path);
    p.press_with(Key::Command('s'), Mods::SHIFT);
    p.click("later-500");
    p.click("sync-subtitle-trigger");
    p.click("sync-subtitle-option-1");
    p.sees("The offset is not saved");
    assert_eq!(p.asked("cues 1"), 0);
    p.click("leave-discard");
    assert_eq!(p.asked("cues 1"), 1);
    p.sees("Save offset");
    p.sees("Lines near");
}

#[test]
fn saving_asks_for_the_plan_with_that_offset() {
    let mut p = syncing(Media::NORMAL);
    let strip = p.middle("strip");
    p.drag(strip, 37.0, Mods::default());
    assert_eq!(p.asked("plan"), 0);
    p.click("sync-save");
    assert_eq!(p.asked("plan offset 740"), 1);
    assert_eq!(p.asked("apply"), 0);
    p.sees("There is no plan to show");
}

#[test]
fn saving_from_the_question_does_the_same() {
    let mut p = syncing(Media::NORMAL);
    p.click("earlier-50");
    p.click("sync-back");
    p.click("leave-save");
    assert_eq!(p.asked("plan offset -50"), 1);
}

#[test]
fn alignment_only_proposes() {
    let mut p = syncing(Media::NORMAL);
    p.click("align");
    p.sees("Found +740 ms, 82% sure");
    p.sees("Save offset");
    p.click("proposal-discard");
    p.misses("Found +740 ms");
    p.click("align");
    p.click("proposal-use");
    p.sees("Save +740 ms");
    assert_eq!(p.asked("plan"), 0);
}

#[test]
fn the_proposal_comes_into_view_in_a_narrow_window() {
    let mut p = Person::watching(NARROW, Media::NORMAL, VIDEO);
    p.press_with(Key::Command('s'), Mods::SHIFT);
    p.click("align");
    // A click fails on what is not in view.
    p.click("proposal-use");
    p.sees("Save +740 ms");
}

#[test]
fn leaving_stops_what_is_still_running() {
    let media = Media {
        sound: Answer::Waits,
        ..Media::NORMAL
    };
    let mut p = syncing(media);
    p.sees("Reading the sound, 62%");
    // The lines do not wait for the sound.
    p.click("later-50");
    p.sees("Save +50 ms");
    p.click("offset-reset");
    p.press(Key::Escape);
    assert_eq!(p.asked("cancel"), 1);
    p.misses("Reading audio");
}

#[test]
fn a_cancelled_sound_can_be_read_again() {
    let media = Media {
        sound: Answer::Waits,
        ..Media::NORMAL
    };
    let mut p = syncing(media);
    p.click("sound-cancel");
    p.sees("The sound was not read");
    p.click("sound-retry");
    assert_eq!(p.asked("waveform"), 2);
}

#[test]
fn each_lane_fails_alone() {
    let media = Media {
        sound: Answer::Fails(ErrorKind::Unreadable),
        ..Media::NORMAL
    };
    let mut p = syncing(media);
    p.sees("There is no waveform.");
    p.click("later-50");
    p.sees("Save +50 ms");
    p.sees("It needs the sound and the lines first.");
    p.click("sound-retry");
    assert_eq!(p.asked("waveform"), 2);
}

#[test]
fn a_line_in_the_list_goes_to_its_moment() {
    let mut p = syncing(Media::NORMAL);
    p.click("later-500");
    p.click("line-4200");
    assert_eq!(last_frame(&p), 4_700);
}

#[test]
fn videos_without_a_subtitle_to_move_say_so() {
    let open = |name: &str| {
        let path = format!("{FILMS}/{name}");
        let mut p = Person::watching(WIDE, Media::NORMAL, &path);
        p.press_with(Key::Command('s'), Mods::SHIFT);
        p
    };
    open("The Garden Under the Stairs (1962).avi").sees("This video has no subtitles");
    let mut p = open("Glass Harbour (2023) 2160p HDR.mkv");
    p.sees("These subtitles are images");
    p.click("sync-subtitle-trigger");
    p.sees("images: cannot be moved");
    // Nothing was read for nothing.
    assert_eq!(p.asked("frame") + p.asked("waveform") + p.asked("cues"), 0);
}

#[test]
fn the_shortcut_opens_and_closes_and_needs_a_video() {
    let mut p = Person::at(WIDE, Scene::NoVideos, FOLDER);
    p.press_with(Key::Command('s'), Mods::SHIFT);
    p.sees("No video selected");
    p.press_with(Key::Command('s'), Mods::SHIFT);
    p.misses("No video selected");
}

#[test]
fn without_ffmpeg_nothing_is_asked_of_it() {
    let media = Media {
        ffmpeg: false,
        ..Media::NORMAL
    };
    let mut p = syncing(media);
    p.sees("ffmpeg is missing");
    assert_eq!(p.asked("frame") + p.asked("waveform"), 0);
    p.click("later-50");
    p.sees("Save +50 ms");
}

/// Two hours of peaks, 1 h 52 min of them on screen, and a drag of 120 frames. Run it with
/// `--nocapture` to see the numbers. The limit is loose: it is for something that got ten times
/// slower, not for a busy computer.
#[test]
fn dragging_with_two_hours_of_sound_is_smooth() {
    let film = format!("{FILMS}/Salt Roads (2021).mkv");
    let mut p = Person::watching(WIDE, Media::NORMAL, &film);
    p.press_with(Key::Command('s'), Mods::SHIFT);
    for zoom in ["18 s", "112 min"] {
        if zoom == "112 min" {
            let wave = p.middle("wave");
            p.wheel(wave, -2_000.0);
        }
        p.sees(zoom);
        for lane in ["strip", "wave"] {
            let (x, y) = p.middle(lane);
            p.rt.pointer_move(x, y);
            p.rt.pointer_down(x, y);
            let mut times: Vec<f64> = (0..120)
                .map(|i| {
                    let start = std::time::Instant::now();
                    p.rt.pointer_move(x + (i % 60) as f32 * 3.0 + 4.0, y);
                    p.rt.frame(1.0 / 60.0);
                    start.elapsed().as_secs_f64() * 1_000.0
                })
                .collect();
            p.rt.pointer_up(x + 4.0, y);
            p.settle();
            times.sort_by(f64::total_cmp);
            let (middle, slow) = (times[60], times[113]);
            println!("{zoom:>8} {lane:>6}: median {middle:.2} ms, 95% under {slow:.2} ms");
            assert!(middle < 80.0, "{middle} ms per frame");
        }
    }
}
