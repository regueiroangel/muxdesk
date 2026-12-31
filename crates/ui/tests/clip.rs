//! Cut a clip, used like a person would. A scripted backend holds the export job so progress,
//! cancel, success and failure can be checked one by one.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use muxdesk_ui::fixture::{FOLDER, Fixture, Scene, VIDEO};
use muxdesk_ui::model::*;
use muxdesk_ui::{Backend, Error, ErrorKind, Job, Reply, Result, Start, State, app};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

const WIDE: (f32, f32) = (1280.0, 800.0);
const NARROW: (f32, f32) = (480.0, 800.0);

struct Script {
    inner: Fixture,
    calls: RefCell<Vec<String>>,
    ffmpeg: Cell<bool>,
    hold_scans: Cell<bool>,
    empty_next_scan: Cell<bool>,
    pending_scans: RefCell<Vec<Job<Library>>>,
    suggest_paths: RefCell<VecDeque<String>>,
    suggest_count: Cell<usize>,
    held_clip: RefCell<Option<Job<ClipResult>>>,
    clip_requests: RefCell<Vec<ClipRequest>>,
    cancelled: RefCell<Vec<JobId>>,
}

impl Script {
    fn new() -> Self {
        Self {
            inner: Fixture::new(Scene::Normal),
            calls: RefCell::new(Vec::new()),
            ffmpeg: Cell::new(true),
            hold_scans: Cell::new(false),
            empty_next_scan: Cell::new(false),
            pending_scans: RefCell::new(Vec::new()),
            suggest_paths: RefCell::new(VecDeque::new()),
            suggest_count: Cell::new(0),
            held_clip: RefCell::new(None),
            clip_requests: RefCell::new(Vec::new()),
            cancelled: RefCell::new(Vec::new()),
        }
    }

    fn call(&self, what: &str) {
        self.calls.borrow_mut().push(what.to_owned());
    }

    fn asked(&self, what: &str) -> usize {
        self.calls.borrow().iter().filter(|c| *c == what).count()
    }

    fn queue_suggestions(&self, paths: &[&str]) {
        let mut queue = self.suggest_paths.borrow_mut();
        for path in paths {
            queue.push_back((*path).to_owned());
        }
    }

    fn clip_request(&self, index: usize) -> ClipRequest {
        self.clip_requests
            .borrow()
            .get(index)
            .cloned()
            .expect("a clip request")
    }

    fn clip_progress(&self, progress: Progress) {
        let held = self.held_clip.borrow();
        let job = held.as_ref().expect("a held clip job");
        (job.progress)(progress);
    }

    fn finish_clip(&self, answer: Result<ClipResult>) {
        let job = self.held_clip.borrow_mut().take().expect("a held clip job");
        (job.done)(answer);
    }

    fn cancelled_ids(&self) -> Vec<JobId> {
        self.cancelled.borrow().clone()
    }

    fn finish_held_scan_empty(&self) {
        let job = self
            .pending_scans
            .borrow_mut()
            .pop()
            .expect("a held scan job");
        (job.done)(Ok(Library {
            folder: FOLDER.to_owned(),
            files: Vec::new(),
            opened: None,
        }));
    }
}

impl Backend for Script {
    fn capabilities(&self) -> Capabilities {
        self.inner.capabilities()
    }

    fn save_settings(&self, settings: Settings, reply: Reply<()>) {
        self.inner.save_settings(settings, reply);
    }

    fn tools(&self, reply: Reply<Tools>) {
        reply(Ok(Tools {
            ffmpeg: self.ffmpeg.get(),
            ffprobe: true,
            mkvmerge: true,
            alass: true,
        }));
    }

    fn list_dir(&self, path: Option<String>, reply: Reply<DirListing>) {
        self.inner.list_dir(path, reply);
    }

    fn profiles(&self, lang: Lang, reply: Reply<Vec<Profile>>) {
        self.inner.profiles(lang, reply);
    }

    fn add_profile(&self, text: String, reply: Reply<Profile>) {
        self.inner.add_profile(text, reply);
    }

    fn remove_profile(&self, id: String, reply: Reply<()>) {
        self.inner.remove_profile(id, reply);
    }

    fn read_rule(&self, text: String, reply: Reply<Rule>) {
        self.inner.read_rule(text, reply);
    }

    fn write_rule(&self, rule: Rule, reply: Reply<String>) {
        self.inner.write_rule(rule, reply);
    }

    fn scan(&self, path: String, ask: Ask, job: Job<Library>) {
        self.call("scan");
        if self.empty_next_scan.replace(false) {
            (job.done)(Ok(Library {
                folder: FOLDER.to_owned(),
                files: Vec::new(),
                opened: None,
            }));
            return;
        }
        if self.hold_scans.get() {
            self.pending_scans.borrow_mut().push(job);
            return;
        }
        self.inner.scan(path, ask, job);
    }

    fn evaluate(&self, ask: Ask, reply: Reply<Vec<(FileId, Verdict)>>) {
        self.inner.evaluate(ask, reply);
    }

    fn plan(&self, request: PlanRequest, reply: Reply<Plan>) {
        self.inner.plan(request, reply);
    }

    fn apply(&self, plan: PlanId, options: ApplyOptions, job: Job<ApplyReport>) {
        self.inner.apply(plan, options, job);
    }

    fn undo(&self, run: RunId, reply: Reply<BackupReport>) {
        self.inner.undo(run, reply);
    }

    fn backups(&self, reply: Reply<Vec<Backup>>) {
        self.inner.backups(reply);
    }

    fn restore_backups(&self, ids: Vec<BackupId>, reply: Reply<BackupReport>) {
        self.inner.restore_backups(ids, reply);
    }

    fn delete_backups(&self, ids: Vec<BackupId>, reply: Reply<BackupReport>) {
        self.inner.delete_backups(ids, reply);
    }

    fn frame(&self, file: FileId, at_ms: u64, max_width: u32, reply: Reply<Frame>) {
        self.inner.frame(file, at_ms, max_width, reply);
    }

    fn listen(&self, file: FileId, audio: u32, at_ms: u64, reply: Reply<Sound>) {
        self.inner.listen(file, audio, at_ms, reply);
    }

    fn waveform(&self, file: FileId, audio: u32, job: Job<Waveform>) {
        self.inner.waveform(file, audio, job);
    }

    fn cues(&self, file: FileId, subtitle: u32, reply: Reply<Vec<Cue>>) {
        self.inner.cues(file, subtitle, reply);
    }

    fn align(&self, request: AlignRequest, job: Job<Alignment>) {
        self.inner.align(request, job);
    }

    fn suggest_clip(&self, _file: FileId, _preset: ClipPreset, reply: Reply<String>) {
        self.call("suggest_clip");
        self.suggest_count.set(self.suggest_count.get() + 1);
        let path = self
            .suggest_paths
            .borrow_mut()
            .pop_front()
            .unwrap_or_else(|| format!("{FOLDER}/clip-{}.mp4", self.suggest_count.get()));
        reply(Ok(path));
    }

    fn clip(&self, request: ClipRequest, job: Job<ClipResult>) {
        self.call("clip");
        self.clip_requests.borrow_mut().push(request);
        *self.held_clip.borrow_mut() = Some(job);
    }

    fn jellyfin(&self, reply: Reply<JellyfinSettings>) {
        self.inner.jellyfin(reply);
    }

    fn save_jellyfin(&self, settings: JellyfinSettings, reply: Reply<()>) {
        self.inner.save_jellyfin(settings, reply);
    }

    fn test_jellyfin(&self, settings: JellyfinSettings, reply: Reply<String>) {
        self.inner.test_jellyfin(settings, reply);
    }

    fn refresh_jellyfin(&self, reply: Reply<()>) {
        self.inner.refresh_jellyfin(reply);
    }

    fn live_sessions(&self, lang: Lang, reply: Reply<Vec<LiveSession>>) {
        self.inner.live_sessions(lang, reply);
    }

    fn cancel(&self, id: JobId) {
        self.call("cancel");
        self.cancelled.borrow_mut().push(id);
    }
}

struct Person {
    backend: Rc<Script>,
    rt: Runtime<State>,
}

impl Person {
    fn at(size: (f32, f32), open: &str) -> Self {
        Self::with(size, open, |_| {})
    }

    fn with(size: (f32, f32), open: &str, setup: impl FnOnce(&Script)) -> Self {
        let backend = Rc::new(Script::new());
        setup(&backend);
        let start = Start {
            settings: Settings::default(),
            open: (!open.is_empty()).then(|| open.to_owned()),
        };
        let rt =
            app(backend.clone(), start).headless_runtime_with_on_ready(size, Env::new(false, 1.0));
        let mut person = Self { backend, rt };
        person.settle();
        person
    }

    fn settle(&mut self) {
        for _ in 0..6 {
            self.rt.frame(1.0 / 60.0);
        }
    }

    fn click(&mut self, key: &str) {
        self.rt.click(key);
        self.settle();
    }

    fn click_named(&mut self, role: &str, name: &str) {
        self.rt.click_by_role(role, name);
        self.settle();
    }

    fn press(&mut self, key: Key) {
        self.rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        self.settle();
    }

    fn open_clip(&mut self, size: (f32, f32)) {
        if size == NARROW {
            self.click("show-details");
        }
        self.click("open-clip");
    }

    fn replace(&mut self, key: &str, text: &str) {
        self.click(key);
        self.press(Key::Command('a'));
        self.press(Key::Text(text.to_owned()));
        self.settle();
    }

    fn screen(&self) -> String {
        self.rt.accessibility_json().to_string()
    }

    #[track_caller]
    fn sees(&self, text: &str) {
        let screen = self.screen();
        assert!(screen.contains(text), "{text:?} is not on screen: {screen}");
    }

    #[track_caller]
    fn misses(&self, text: &str) {
        assert!(!self.screen().contains(text), "{text:?} is on screen");
    }
}

#[test]
fn the_screen_shows_the_video_formats_and_suggested_name() {
    let mut p = Person::at(WIDE, VIDEO);
    p.backend.queue_suggestions(&["/out/one.mp4"]);
    p.open_clip(WIDE);
    p.sees("Cut a clip from Harbour Lights - S02E03 - Fog Signal.mkv");
    p.sees("Length 44:11");
    p.sees("Start");
    p.sees("End");
    p.sees("Same quality");
    p.sees("Cuts at the nearest key frame");
    p.sees("Under 10 MB");
    p.sees("kbps");
    p.sees("Vertical");
    p.sees("1080 × 1920");
    p.sees("Compatible");
    p.sees("H.264 and AAC, for old devices");
    p.sees("Save as");
    p.sees("/out/one.mp4");
    p.sees("Suggested name. You can change it.");
    p.sees("Export clip");
    p.sees("See in preview");
    let _ = NARROW;

    p.click("clip-format-discord");
    p.click("clip-format-vertical");
    p.click("clip-format-compatible");
    p.click("clip-format-copy");
    p.click("back");
    p.sees("7 of 25 videos");
}

#[test]
fn a_narrow_window_shows_the_same_column() {
    let mut p = Person::at(NARROW, VIDEO);
    p.backend.queue_suggestions(&["/out/one.mp4"]);
    p.open_clip(NARROW);
    p.sees("Cut a clip from Harbour Lights - S02E03 - Fog Signal.mkv");
    p.sees("Length 44:11");
    p.sees("Save as");
    p.sees("/out/one.mp4");
    p.sees("Export clip");
}

#[test]
fn bad_times_are_explained_under_their_field_and_block_export() {
    let mut p = Person::at(WIDE, VIDEO);
    p.backend.queue_suggestions(&["/out/one.mp4"]);
    p.open_clip(WIDE);
    p.replace("clip-start", "nope");
    p.sees("Start is not a valid time. Use 11:58.200 or 00:11:58.200.");
    p.sees("Check the start and end times.");
    p.click("clip-export");
    assert_eq!(p.backend.asked("clip"), 0);

    p.replace("clip-start", "00:00:10.000");
    p.replace("clip-end", "later");
    p.sees("End is not a valid time. Use 12:21.000 or 00:12:21.000.");
    p.misses("Start is not a valid time.");
    p.replace("clip-end", "00:00:05.000");
    p.sees("The end must come after the start.");
    p.click("clip-export");
    assert_eq!(p.backend.asked("clip"), 0);

    p.replace("clip-end", "33.5");
    p.sees("23.5 s");
    p.misses("The end must come after the start.");
    p.click("clip-export");
    assert_eq!(p.backend.asked("clip"), 1);
    let request = p.backend.clip_request(0);
    assert_eq!(request.start_ms, 10_000);
    assert_eq!(request.end_ms, 33_500);
    assert_eq!(request.output, "/out/one.mp4");
    assert_eq!(request.lang, Lang::En);
}

#[test]
fn audio_and_format_choices_reach_the_backend() {
    let mut p = Person::at(WIDE, VIDEO);
    p.backend.queue_suggestions(&["/out/one.mp4"]);
    p.open_clip(WIDE);
    p.click("clip-audio-trigger");
    p.click_named("option", "2. Spanish AAC 2.0");
    p.click("clip-format-discord");
    p.replace("clip-start", "2.5");
    p.replace("clip-end", "6");
    p.sees("3.5 s");
    p.click("clip-export");
    assert_eq!(p.backend.asked("clip"), 1);
    let request = p.backend.clip_request(0);
    assert_eq!(request.audio, Some(1));
    assert_eq!(request.preset, ClipPreset::Discord);
    assert_eq!(request.start_ms, 2_500);
    assert_eq!(request.end_ms, 6_000);
}

#[test]
fn suggesting_again_and_typing_a_name() {
    let mut p = Person::at(WIDE, VIDEO);
    p.backend
        .queue_suggestions(&["/out/one.mp4", "/out/two.mp4", "/out/three.mp4"]);
    p.open_clip(WIDE);
    assert_eq!(p.backend.asked("suggest_clip"), 1);
    p.sees("/out/one.mp4");

    p.click("clip-suggest");
    assert_eq!(p.backend.asked("suggest_clip"), 2);
    p.sees("/out/two.mp4");

    p.replace("clip-output", "/out/custom.mp4");
    p.misses("Suggested name. You can change it.");
    p.click("clip-format-vertical");
    assert_eq!(p.backend.asked("suggest_clip"), 2);
    p.sees("/out/custom.mp4");

    p.click("clip-suggest");
    assert_eq!(p.backend.asked("suggest_clip"), 3);
    p.sees("/out/three.mp4");
}

#[test]
fn export_shows_progress_can_be_cancelled_and_cuts_another() {
    let mut p = Person::at(WIDE, VIDEO);
    p.backend
        .queue_suggestions(&["/out/one.mp4", "/out/two.mp4"]);
    p.open_clip(WIDE);
    p.replace("clip-start", "0");
    p.replace("clip-end", "10");
    p.click("clip-export");
    p.sees("Exporting clip");
    p.sees("Preparing export…");

    p.backend.clip_progress(Progress {
        done: 0,
        total: Some(1),
        fraction: Some(0.4),
        item: "Exporting 40%".to_owned(),
    });
    p.settle();
    p.sees("Exporting 40%");
    p.sees("Cancel");

    p.click("clip-cancel");
    assert_eq!(p.backend.cancelled_ids().len(), 1);
    p.sees("Cancelling safely…");
    p.backend.finish_clip(Err(ErrorKind::Cancelled.into()));
    p.settle();
    p.sees("Export cancelled");
    p.sees("Export clip");

    p.click("clip-export");
    assert_eq!(p.backend.asked("clip"), 2);
    p.backend.finish_clip(Ok(ClipResult {
        output: "/out/one.mp4".to_owned(),
        size_bytes: 12_000_000,
        duration_ms: 10_000,
        log: String::new(),
    }));
    p.settle();
    p.sees("Clip exported");
    p.sees("/out/one.mp4");
    p.sees("11 MB");
    p.sees("10 s");
    p.sees("Cut another");

    p.click("clip-again");
    p.sees("/out/two.mp4");
    p.misses("Clip exported");
    p.sees("Export clip");
    p.sees("Suggested name. You can change it.");
}

#[test]
fn export_errors_show_the_sentence_and_technical_details() {
    let mut p = Person::at(WIDE, VIDEO);
    p.backend.queue_suggestions(&["/out/one.mp4"]);
    p.open_clip(WIDE);
    p.click("clip-export");
    p.backend.finish_clip(Err(Error::new(
        ErrorKind::MissingTool(Tool::Ffmpeg),
        "ffmpeg was not found in /tmp/bin",
    )));
    p.settle();
    p.sees("ffmpeg is missing. Install it and try again.");
    p.sees("ffmpeg was not found in /tmp/bin");
    p.sees("Export clip");
    p.misses("Clip exported");
}

#[test]
fn why_export_is_off_for_no_path_no_ffmpeg_and_another_write() {
    let mut p = Person::at(WIDE, VIDEO);
    p.backend.queue_suggestions(&[""]);
    p.open_clip(WIDE);
    p.sees("Enter a path for the clip.");
    p.click("clip-export");
    assert_eq!(p.backend.asked("clip"), 0);

    let mut p = Person::with(WIDE, VIDEO, |script| script.ffmpeg.set(false));
    p.open_clip(WIDE);
    p.sees("ffmpeg is missing. Install it to export clips.");
    p.click("clip-export");
    assert_eq!(p.backend.asked("clip"), 0);

    let mut p = Person::at(WIDE, VIDEO);
    p.backend.queue_suggestions(&["/out/one.mp4"]);
    p.backend.hold_scans.set(true);
    p.click("refresh");
    p.click("open-clip");
    p.sees("Other files are being written. Wait until that ends.");
    p.click("clip-export");
    assert_eq!(p.backend.asked("clip"), 0);
}

#[test]
fn no_video_selected_says_so() {
    let mut p = Person::at(WIDE, VIDEO);
    p.backend.queue_suggestions(&["/out/one.mp4"]);
    p.backend.hold_scans.set(true);
    p.click("refresh");
    p.click("open-clip");
    p.sees("Cut a clip from");
    p.backend.finish_held_scan_empty();
    p.settle();
    p.sees("Select a video to cut a clip.");
    p.sees("Back");
}
