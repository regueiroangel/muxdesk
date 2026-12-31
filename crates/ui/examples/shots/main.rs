//! Draws every screen to PNG files without opening a window.
//!
//! `scripts/ui-shots.sh` runs it. Pictures go to `target/ui-shots/`, named
//! `<screen>-<state>-<width>-<language>-<theme>.png`. Give words to draw only the names that have
//! all of them: `scripts/ui-shots.sh library narrow es`.

mod backups;
mod browse;
mod clean;
mod clip;
mod library;
mod plan;
mod preview;
mod settings;
mod shell;
mod sync;

use std::path::Path;
use std::rc::Rc;

use muxdesk_ui::fixture::{Fixture, Media, Scene, Studio};
use muxdesk_ui::model::{Lang, Settings, Theme};
use muxdesk_ui::{Backend, Start, app};
use rune::tooling::{HeadlessStepper, HeadlessStepperConfig};
use rune::{Key, KeyEvent, Mods, WheelEvent};

const WIDE: (f32, f32) = (1280.0, 800.0);
const NARROW: (f32, f32) = (480.0, 800.0);

/// One picture: what the backend does, what is open ("" for nothing) and what the person did then.
struct Shot {
    name: &'static str,
    scene: Scene,
    /// Runs on [`Studio`] instead of the plain fixture.
    media: Option<Media>,
    open: &'static str,
    then: &'static [Do],
}

/// Things a person does, by the key of the element they touch.
enum Do {
    Click(&'static str),
    /// Only in the narrow window, for what the wide one shows at once.
    ClickIfNarrow(&'static str),
    /// Clicks by what a screen reader says, for buttons whose names are not keys.
    ClickNamed(&'static str),
    Type(&'static str, &'static str),
    /// A key, with Ctrl, Shift or none.
    Press(Key, Mods),
    /// From the middle of the element to this many points right of it.
    Drag(&'static str, f32),
    /// The wheel over an element, this many points down.
    Wheel(&'static str, f32),
    /// The system folder dialog cannot show, so the app opens its own browser.
    RefuseDialog,
}

const fn shot(name: &'static str, scene: Scene, open: &'static str, then: &'static [Do]) -> Shot {
    Shot {
        name,
        scene,
        media: None,
        open,
        then,
    }
}

/// A picture where the inside of a video matters.
const fn studio(name: &'static str, media: Media, open: &'static str, then: &'static [Do]) -> Shot {
    Shot {
        media: Some(media),
        ..shot(name, Scene::Normal, open, then)
    }
}

/// One file per screen, so that two people can add pictures at once.
const SCREENS: &[&[Shot]] = &[
    library::SHOTS,
    shell::SHOTS,
    plan::SHOTS,
    clean::SHOTS,
    backups::SHOTS,
    browse::SHOTS,
    settings::SHOTS,
    sync::SHOTS,
    clip::SHOTS,
    preview::SHOTS,
];

/// Processes at once. Not threads: Rune keeps the window size of a headless run in a global.
const PARTS: usize = 4;

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let part: Option<usize> = std::env::var("SHOTS_PART")
        .ok()
        .and_then(|p| p.parse().ok());
    let Some(part) = part else {
        return run_parts(&words);
    };
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-shots");
    std::fs::create_dir_all(&out).expect("create the folder for the pictures");
    let mut failed = false;
    let mut turn = 0;
    for shot in SCREENS.iter().copied().flatten() {
        for (size, width) in [(WIDE, "wide"), (NARROW, "narrow")] {
            for (lang, code) in [(Lang::En, "en"), (Lang::Es, "es")] {
                for (theme, shade) in [(Theme::Light, "light"), (Theme::Dark, "dark")] {
                    let name = format!("{}-{width}-{code}-{shade}", shot.name);
                    if !words.iter().all(|w| name.contains(w.as_str())) {
                        continue;
                    }
                    turn += 1;
                    if turn % PARTS != part {
                        continue;
                    }
                    let file = out.join(format!("{name}.png"));
                    match draw(shot, size, lang, theme, &file) {
                        Ok(()) => println!("{}", file.display()),
                        Err(error) => {
                            eprintln!("{name}: {error}");
                            failed = true;
                        }
                    }
                }
            }
        }
    }
    if failed {
        std::process::exit(1);
    }
}

/// Runs this program again, once per part, and fails if any of them does.
fn run_parts(words: &[String]) {
    let me = std::env::current_exe().expect("find this program");
    let parts: Vec<_> = (0..PARTS)
        .map(|part| {
            std::process::Command::new(&me)
                .args(words)
                .env("SHOTS_PART", part.to_string())
                .spawn()
                .expect("start a part")
        })
        .collect();
    let mut failed = false;
    for mut part in parts {
        failed |= !part.wait().is_ok_and(|status| status.success());
    }
    if failed {
        std::process::exit(1);
    }
}

fn draw(
    shot: &Shot,
    size: (f32, f32),
    lang: Lang,
    theme: Theme,
    file: &Path,
) -> Result<(), String> {
    let start = Start {
        settings: Settings {
            lang,
            theme,
            ..Settings::default()
        },
        open: (!shot.open.is_empty()).then(|| shot.open.to_owned()),
    };
    let backend: Rc<dyn Backend> = match shot.media {
        Some(media) => Rc::new(Studio::new(media)),
        None => Rc::new(Fixture::new(shot.scene)),
    };
    let app = app(backend, start);
    let config = HeadlessStepperConfig::default()
        .size(size.0, size.1)
        .scale(1.5)
        .dark(theme == Theme::Dark)
        .settle_passes(3)
        .run_on_ready(true);
    let mut stepper = HeadlessStepper::new(app, config)?;
    stepper.step_frames(3)?;
    for action in shot.then {
        let runtime = stepper.runtime_mut();
        match action {
            Do::Click(key) => runtime.click(key),
            Do::ClickIfNarrow(_) if size != NARROW => {}
            Do::ClickIfNarrow(key) => runtime.click(key),
            Do::ClickNamed(name) => runtime.click_by_role("button", name),
            Do::Type(key, text) => {
                runtime.click(key);
                runtime.key(KeyEvent {
                    key: Key::Text((*text).to_owned()),
                    mods: Mods::default(),
                });
            }
            Do::Press(key, mods) => {
                runtime.key(KeyEvent {
                    key: key.clone(),
                    mods: *mods,
                });
            }
            Do::Wheel(key, by) => {
                let (x, y) = runtime.find(key).ok_or_else(|| format!("no {key}"))?;
                runtime.wheel_event(WheelEvent::new(0.0, *by).at(x, y));
            }
            Do::Drag(key, by) => {
                let (x, y) = runtime.find(key).ok_or_else(|| format!("no {key}"))?;
                runtime.pointer_move(x, y);
                runtime.pointer_down(x, y);
                runtime.pointer_move(x + by / 2.0, y);
                runtime.pointer_move(x + by, y);
                runtime.pointer_up(x + by, y);
            }
            Do::RefuseDialog => runtime.refuse_file_dialog("no folder dialog"),
        }
        stepper.step_frames(2)?;
    }
    // Long enough for every movement to end.
    stepper.seek_to_time(1.0)?;
    let frame = stepper.read_rgba_buffer()?;
    let png = rune::encode_png_rgba8(frame.width, frame.height, &frame.bytes)
        .map_err(|e| format!("{e:?}"))?;
    std::fs::write(file, png).map_err(|e| e.to_string())
}
