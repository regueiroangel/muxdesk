//! A person at the app, without a window: click and type by key, read what is on screen.

use std::rc::Rc;

use muxdesk_ui::fixture::{Fixture, Media, Scene, Studio};
use muxdesk_ui::model::Settings;
use muxdesk_ui::{Backend, Start, State, app};
use rune::{Env, Key, KeyEvent, Mods, PhysicalInput, Runtime, WheelEvent};

pub const WIDE: (f32, f32) = (1280.0, 800.0);
#[allow(dead_code, reason = "not every test file needs it")]
pub const NARROW: (f32, f32) = (480.0, 800.0);

pub struct Person {
    pub backend: Rc<Fixture>,
    /// The backend for the inside of videos, when [`Person::watching`] started the app.
    #[allow(dead_code, reason = "not every test file needs it")]
    pub studio: Option<Rc<Studio>>,
    pub rt: Runtime<State>,
}

#[allow(dead_code, reason = "not every test file needs all of them")]
impl Person {
    /// Starts the app with `open` as its folder or video ("" for none) and lets the first answers in.
    pub fn at(size: (f32, f32), scene: Scene, open: &str) -> Self {
        let backend = Rc::new(Fixture::new(scene));
        Self::start(size, backend.clone(), backend, None, open)
    }

    /// The same, where videos have pictures, voices and lines.
    pub fn watching(size: (f32, f32), media: Media, open: &str) -> Self {
        let studio = Rc::new(Studio::new(media));
        let calls = studio.rest.clone();
        Self::start(size, calls, studio.clone(), Some(studio), open)
    }

    fn start(
        size: (f32, f32),
        calls: Rc<Fixture>,
        backend: Rc<dyn Backend>,
        studio: Option<Rc<Studio>>,
        open: &str,
    ) -> Self {
        let start = Start {
            settings: Settings::default(),
            open: (!open.is_empty()).then(|| open.to_owned()),
        };
        let rt = app(backend, start).headless_runtime_with_on_ready(size, Env::new(false, 1.0));
        let mut person = Self {
            backend: calls,
            studio,
            rt,
        };
        person.settle();
        person
    }

    pub fn settle(&mut self) {
        for _ in 0..3 {
            self.rt.frame(1.0 / 60.0);
        }
    }

    /// Clicks the element with this key. Fails if it is not in view.
    pub fn click(&mut self, key: &str) {
        self.rt.click(key);
        self.settle();
    }

    /// Clicks by what a screen reader says: for rows and menu items, whose keys repeat.
    pub fn click_named(&mut self, role: &str, name: &str) {
        self.rt.click_by_role(role, name);
        self.settle();
    }

    /// The same, inside the element with this key: for rows, whose buttons repeat.
    pub fn click_named_in(&mut self, within: &str, role: &str, name: &str) {
        self.rt.click_by_role_in(within, role, name);
        self.settle();
    }

    /// Answers the pending file dialog as if the person had chosen this file, and lets the
    /// answer in. `Add from a file` asks for one.
    pub fn choose_file(&mut self, path: &std::path::Path) {
        self.rt
            .resolve_file_dialog_handle(Some(rune::FileHandle::from_path(path)))
            .expect("a file dialog was open");
        self.settle();
    }

    /// The system folder dialog cannot show, as on a desktop without a portal: the app opens
    /// its own folder browser instead.
    pub fn without_system_folder_dialog(&mut self) {
        self.rt
            .refuse_file_dialog("no folder dialog on this desktop");
        self.settle();
    }

    pub fn press(&mut self, key: Key) {
        self.press_with(key, Mods::default());
    }

    pub fn press_with(&mut self, key: Key, mods: Mods) {
        self.rt.key(KeyEvent { key, mods });
        self.settle();
    }

    /// The middle of the element.
    #[track_caller]
    pub fn middle(&self, key: &str) -> (f32, f32) {
        self.rt
            .find(key)
            .unwrap_or_else(|| panic!("no {key:?} on screen"))
    }

    /// Presses at a point, moves this many points sideways and lets go.
    pub fn drag(&mut self, from: (f32, f32), by: f32, mods: Mods) {
        let (x, y) = from;
        self.rt.physical_input(PhysicalInput::Modifiers(mods));
        self.rt.pointer_move(x, y);
        self.rt.pointer_down(x, y);
        for i in 1..=4 {
            self.rt.pointer_move(x + by * i as f32 / 4.0, y);
            self.rt.frame(1.0 / 60.0);
        }
        self.rt.pointer_up(x + by, y);
        self.rt
            .physical_input(PhysicalInput::Modifiers(Mods::default()));
        self.settle();
    }

    /// Turns the wheel: above zero is away from the person.
    pub fn wheel(&mut self, at: (f32, f32), dy: f32) {
        self.rt.wheel_event(WheelEvent::new(0.0, dy).at(at.0, at.1));
        self.settle();
    }

    pub fn type_in(&mut self, key: &str, text: &str) {
        self.click(key);
        self.press(Key::Text(text.to_owned()));
    }

    /// Everything on screen, as a screen reader gets it.
    pub fn screen(&self) -> String {
        self.rt.accessibility_json().to_string()
    }

    #[track_caller]
    pub fn sees(&self, text: &str) {
        let screen = self.screen();
        assert!(screen.contains(text), "{text:?} is not on screen: {screen}");
    }

    #[track_caller]
    pub fn misses(&self, text: &str) {
        assert!(!self.screen().contains(text), "{text:?} is on screen");
    }

    /// How often the interface asked the backend for something that starts like this.
    pub fn asked(&self, call: &str) -> usize {
        let calls = self.backend.calls.borrow();
        calls.iter().filter(|c| c.starts_with(call)).count()
    }

    /// Answers the file dialog a screen asked for with a file that holds this text, as the
    /// person picking one would. The file lives in memory.
    pub fn answer_file(&mut self, text: &str) {
        let handle = rune::FileHandle::from_bytes("picked.toml", text.as_bytes().to_vec());
        self.rt
            .resolve_file_dialog_handle(Some(handle))
            .expect("answer the file dialog");
        // Reading the file runs on a worker, and the answer hops a few times after it.
        for _ in 0..12 {
            self.rt.frame(1.0 / 60.0);
        }
    }
}
