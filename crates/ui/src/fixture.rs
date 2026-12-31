//! A library that is always the same and a backend that answers from memory. Tests and screenshots
//! run on it; no app does. Titles are invented.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;

use crate::backend::*;
use crate::model::*;

/// The video being written when the applying scene stops.
const WRITING_NOW: &str = "Harbour Lights - S02E03 - Fog Signal.mkv";

/// What the scripted backend does when the interface opens a folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scene {
    #[default]
    Normal,
    /// The folder has no videos.
    NoVideos,
    /// Half read, and it never ends.
    Loading,
    /// The disk is off.
    Failing,
    /// The plan is made at once; applying it hangs, so the applying state stays on screen.
    Planned,
    /// The plan is made at once and has nothing to change.
    PlannedEmpty,
    /// The plan never arrives.
    PlanSlow,
    /// ffmpeg and mkvmerge are missing, so nothing can be applied.
    MissingTool,
    /// Another write is running, and the backend refuses to start another one.
    Busy,
    /// The files changed after the plan was made.
    Outdated,
    /// Applying is half done and never ends: file 3 of 6 is at 40 %.
    Applying,
    /// Applying ends at once: 5 of 6 files written, one failed, backups kept.
    Finished,
}

pub const FOLDER: &str = "/srv/media/Video";
/// A video in it with two reasons, a fix and someone watching it.
pub const VIDEO: &str =
    "/srv/media/Video/Harbour Lights/Season 2/Harbour Lights - S02E03 - Fog Signal.mkv";

pub const LIVING_ROOM: &str = "living_room";
pub const PHONE: &str = "phone";

#[derive(Default)]
pub struct Fixture {
    scene: Scene,
    /// Every call that asks for something to happen, for tests to look at.
    pub calls: RefCell<Vec<String>>,
    /// Scans that never answer by themselves.
    waiting: RefCell<Vec<Job<Library>>>,
    /// Applies that never answer by themselves.
    applying: RefCell<Vec<Job<ApplyReport>>>,
    /// Plans held back, so a screen can be caught still waiting for one.
    held_plans: RefCell<Vec<(PlanRequest, Reply<Plan>)>>,
    /// How many plans this backend has made; ids count up from one.
    next_plan: Cell<u64>,
    /// The two devices built in, as [`Fixture::profiles`] answers them.
    builtin: RefCell<Vec<Profile>>,
    /// Devices added through [`Backend::add_profile`].
    added: RefCell<Vec<Profile>>,
    /// Ids that [`Backend::remove_profile`] took away, built in or not.
    removed: RefCell<HashSet<String>>,
    next_profile: Cell<u32>,
}

impl Fixture {
    pub fn new(scene: Scene) -> Self {
        Self {
            scene,
            ..Self::default()
        }
    }

    fn call(&self, what: impl Into<String>) {
        self.calls.borrow_mut().push(what.into());
    }

    /// Lets every plan that was held back answer. Tests use it to bring a late answer: the
    /// screen drops the ones that are no longer on screen.
    pub fn release_plans(&self) {
        let held: Vec<_> = self.held_plans.borrow_mut().drain(..).collect();
        for (request, reply) in held {
            self.call("plan released");
            reply(Ok(self.build_plan(request)));
        }
    }

    /// The plan the backend makes for a request, as the real one would: the files it would
    /// change, one line per change, and the verdict they end in.
    fn build_plan(&self, request: PlanRequest) -> Plan {
        let id = PlanId(self.next_plan.get() + 1);
        self.next_plan.set(id.0);
        let missing_tool = (self.scene == Scene::MissingTool).then_some(Tool::Ffmpeg);
        let asked = match &request {
            PlanRequest::Fix { files, .. } => files.len(),
            PlanRequest::Clean { files, .. } => files.len(),
            PlanRequest::Offset { .. } => 1,
        };
        if self.scene == Scene::PlannedEmpty {
            return Plan {
                id,
                unchanged: asked,
                space_needed: 0,
                files: vec![],
                missing_tool,
            };
        }
        match request {
            PlanRequest::Fix { files, ask } => {
                let library = judged(&ask);
                let phone = ask.profile.as_deref() == Some(PHONE);
                let planned: Vec<FilePlan> = files
                    .iter()
                    .filter_map(|id| {
                        library
                            .files
                            .iter()
                            .find(|f| &f.id == id)
                            .map(|media| fix_plan_file(ask.lang, phone, media))
                    })
                    .filter(|fp| !fp.changes.is_empty() || !fp.warnings.is_empty())
                    .collect();
                Plan {
                    id,
                    unchanged: files.len().saturating_sub(planned.len()),
                    space_needed: planned
                        .iter()
                        .filter_map(|fp| {
                            library
                                .files
                                .iter()
                                .find(|f| f.id == fp.file)
                                .map(|f| f.size_bytes)
                        })
                        .sum(),
                    files: planned,
                    missing_tool,
                }
            }
            PlanRequest::Clean { files, rule, lang } => {
                let library = library(lang);
                let planned: Vec<FilePlan> = files
                    .iter()
                    .filter_map(|id| {
                        library
                            .files
                            .iter()
                            .find(|f| &f.id == id)
                            .map(|media| clean_plan_file(&rule, lang, media))
                    })
                    .filter(|fp| !fp.changes.is_empty() || !fp.warnings.is_empty())
                    .collect();
                let unchanged = files.len().saturating_sub(planned.len());
                Plan {
                    id,
                    unchanged,
                    space_needed: planned
                        .iter()
                        .filter_map(|fp| {
                            library
                                .files
                                .iter()
                                .find(|f| f.id == fp.file)
                                .map(|f| f.size_bytes)
                        })
                        .sum(),
                    files: planned,
                    missing_tool,
                }
            }
            PlanRequest::Offset { file, lang, .. } => Plan {
                id,
                unchanged: 0,
                space_needed: library(lang)
                    .files
                    .iter()
                    .find(|f| f.id == file)
                    .map_or(0, |f| f.size_bytes),
                files: vec![],
                missing_tool,
            },
        }
    }

    /// The devices on the list: the two built in, plus the ones added and not removed.
    fn profile_list(&self) -> Vec<Profile> {
        let removed = self.removed.borrow();
        self.builtin
            .borrow()
            .iter()
            .chain(self.added.borrow().iter())
            .filter(|p| !removed.contains(&p.id))
            .cloned()
            .collect()
    }
}

fn later<T>(reply: Reply<T>) {
    reply(Err(ErrorKind::NotAvailableYet.into()));
}

impl Backend for Fixture {
    fn capabilities(&self) -> Capabilities {
        Capabilities { local_files: true }
    }

    fn save_settings(&self, _settings: Settings, reply: Reply<()>) {
        self.call("save_settings");
        reply(Ok(()));
    }

    fn tools(&self, reply: Reply<Tools>) {
        reply(Ok(Tools {
            ffmpeg: self.scene != Scene::MissingTool,
            ffprobe: true,
            mkvmerge: self.scene != Scene::MissingTool,
            alass: true,
        }));
    }

    fn list_dir(&self, path: Option<String>, reply: Reply<DirListing>) {
        self.call(format!("list_dir {}", path.as_deref().unwrap_or("-")));
        // The disk is off, as the library says.
        if self.scene == Scene::Failing {
            reply(Err(Error::new(
                ErrorKind::NotFound,
                format!("{FOLDER}: No such file or directory (os error 2)"),
            )));
            return;
        }
        let path = path.unwrap_or_else(|| FOLDER.to_owned());
        // The root has the three series; inside one there are its seasons and some videos.
        let (parent, folders, videos) = if path == FOLDER {
            (
                None,
                ["Films", "Harbour Lights", "Kumo no Machi"]
                    .map(|n| (n.to_owned(), format!("{FOLDER}/{n}")))
                    .to_vec(),
                0,
            )
        } else {
            let seasons = if path.ends_with("Harbour Lights") {
                ["Season 1", "Season 2"]
                    .map(|n| (n.to_owned(), format!("{path}/{n}")))
                    .to_vec()
            } else {
                Vec::new()
            };
            let videos = usize::from(path.ends_with("Season 1") || path.ends_with("Films")) * 3;
            let parent = std::path::Path::new(&path)
                .parent()
                .map(|p| p.to_string_lossy().into_owned());
            (parent, seasons, videos)
        };
        reply(Ok(DirListing {
            path,
            parent,
            folders,
            videos,
        }));
    }

    fn profiles(&self, lang: Lang, reply: Reply<Vec<Profile>>) {
        {
            let mut builtin = self.builtin.borrow_mut();
            if builtin.is_empty() {
                let profile = |id: &'static str, en, es| Profile {
                    id: id.to_owned(),
                    name: lang.t(en, es).to_owned(),
                    description: String::new(),
                    custom: false,
                };
                *builtin = vec![
                    profile(LIVING_ROOM, "Living room TV", "TV del salón"),
                    profile(PHONE, "iPhone, Safari", "iPhone, Safari"),
                ];
            }
            // The built-in names follow the language asked for, as the real backend's do.
            for profile in builtin.iter_mut() {
                if profile.id == LIVING_ROOM {
                    profile.name = lang.t("Living room TV", "TV del salón").to_owned();
                }
            }
        }
        reply(Ok(self.profile_list()));
    }

    /// A profile file is text. One that says `broken` in it fails, as a bad file would; the rest
    /// becomes a device called after its `name` line, if it has one.
    fn add_profile(&self, text: String, reply: Reply<Profile>) {
        self.call("add_profile");
        if text.contains("broken") {
            reply(Err(Error::new(
                ErrorKind::Unreadable,
                "invalid profile TOML: missing field `name`",
            )));
            return;
        }
        let name = text
            .lines()
            .find_map(|line| line.trim().strip_prefix("name = \"")?.strip_suffix('"'))
            .unwrap_or("My projector")
            .to_owned();
        let n = self.next_profile.get() + 1;
        self.next_profile.set(n);
        let profile = Profile {
            id: format!("custom-{n}"),
            name,
            description: String::new(),
            custom: true,
        };
        self.added.borrow_mut().push(profile.clone());
        reply(Ok(profile));
    }

    fn remove_profile(&self, id: String, reply: Reply<()>) {
        self.call(format!("remove_profile {id}"));
        let known = self.profile_list().iter().any(|p| p.id == id);
        if !known {
            reply(Err(ErrorKind::NotFound.into()));
            return;
        }
        self.removed.borrow_mut().insert(id);
        reply(Ok(()));
    }

    fn read_rule(&self, _text: String, reply: Reply<Rule>) {
        self.call("read_rule");
        reply(Ok(Rule {
            name: "English and Spanish only".to_owned(),
            keep_audio: vec!["eng".to_owned(), "spa".to_owned()],
            keep_subtitles: vec!["spa".to_owned()],
            single_default: true,
            drop_image_subtitles: true,
            ..Rule::default()
        }));
    }

    fn write_rule(&self, _rule: Rule, reply: Reply<String>) {
        self.call("write_rule");
        reply(Ok(
            "# muxdesk rule\n[rule]\nkeep-audio = [\"eng\", \"spa\"]\n".to_owned(),
        ));
    }

    fn scan(&self, path: String, ask: Ask, job: Job<Library>) {
        self.call(format!("scan {path}"));
        match self.scene {
            Scene::NoVideos => (job.done)(Ok(Library {
                folder: FOLDER.to_owned(),
                files: Vec::new(),
                opened: None,
            })),
            Scene::Loading => {
                (job.progress)(Progress {
                    done: 148,
                    total: Some(312),
                    fraction: None,
                    item: "Harbour Lights - S02E04 - The Long Way Round.mkv".to_owned(),
                });
                self.waiting.borrow_mut().push(job);
            }
            Scene::Failing => (job.done)(Err(Error::new(
                ErrorKind::NotFound,
                format!("{FOLDER}: No such file or directory (os error 2)"),
            ))),
            // Everything else, plans included, reads the folder as usual.
            _ => {
                let mut library = judged(&ask);
                // Like the real one, it also takes a video and opens its folder.
                library.opened = library
                    .files
                    .iter()
                    .find(|f| path.ends_with(&f.name))
                    .map(|f| f.id.clone());
                (job.done)(Ok(library));
            }
        }
    }

    fn evaluate(&self, ask: Ask, reply: Reply<Vec<(FileId, Verdict)>>) {
        self.call(format!(
            "evaluate {}",
            ask.profile.as_deref().unwrap_or("-")
        ));
        let files = judged(&ask).files;
        reply(Ok(files.into_iter().map(|f| (f.id, f.verdict)).collect()));
    }

    fn plan(&self, request: PlanRequest, reply: Reply<Plan>) {
        self.call(match &request {
            PlanRequest::Fix { files, .. } => format!("plan fix {}", files.len()),
            PlanRequest::Clean { files, .. } => format!("plan clean {}", files.len()),
            PlanRequest::Offset { offset_ms, .. } => format!("plan offset {offset_ms}"),
        });
        match self.scene {
            Scene::PlanSlow => self.held_plans.borrow_mut().push((request, reply)),
            Scene::Normal | Scene::NoVideos | Scene::Loading | Scene::Failing => later(reply),
            _ => reply(Ok(self.build_plan(request))),
        }
    }

    fn apply(&self, plan: PlanId, _options: ApplyOptions, job: Job<ApplyReport>) {
        self.call(format!("apply {plan:?}"));
        match self.scene {
            Scene::Busy => (job.done)(Err(ErrorKind::Busy.into())),
            Scene::Outdated => (job.done)(Err(Error::new(
                ErrorKind::PlanOutdated,
                "Harbour Lights - S02E01 - Low Tide.mkv: modified",
            ))),
            Scene::Applying => {
                (job.progress)(Progress {
                    done: 2,
                    total: Some(6),
                    fraction: Some(0.4),
                    item: WRITING_NOW.to_owned(),
                });
                self.applying.borrow_mut().push(job);
            }
            Scene::Finished => (job.done)(Ok(apply_report())),
            _ => later(job.done),
        }
    }

    fn undo(&self, _run: RunId, reply: Reply<BackupReport>) {
        self.call("undo");
        match self.scene {
            Scene::Finished => reply(Ok(BackupReport {
                done: 5,
                freed_bytes: 7_000_000_000,
                failed: vec![],
            })),
            _ => later(reply),
        }
    }

    fn backups(&self, reply: Reply<Vec<Backup>>) {
        self.call("backups");
        match self.scene {
            // The disk is off: the list cannot be read.
            Scene::Failing => reply(Err(Error::new(
                ErrorKind::NotFound,
                format!("{FOLDER}: No such file or directory (os error 2)"),
            ))),
            // No folder open, nothing kept.
            Scene::NoVideos => reply(Ok(Vec::new())),
            _ => reply(Ok((1..=4)
                .map(|n| Backup {
                    id: BackupId(format!("backup-{n}")),
                    name: format!("Harbour Lights - S01E0{n}.mkv"),
                    size_bytes: 1_400_000_000 + n * 90_000_000,
                    made_at: Some(1_790_000_000 + n * 3_600),
                    restorable: n != 4,
                })
                .collect())),
        }
    }

    fn restore_backups(&self, ids: Vec<BackupId>, reply: Reply<BackupReport>) {
        self.call(format!("restore {}", ids.len()));
        reply(Ok(BackupReport {
            done: ids.len(),
            freed_bytes: 0,
            failed: Vec::new(),
        }));
    }

    fn delete_backups(&self, ids: Vec<BackupId>, reply: Reply<BackupReport>) {
        self.call(format!("delete {}", ids.len()));
        // The backup of a video that is gone refuses, as the real one does; the rest goes.
        let refused: Vec<String> = ids
            .iter()
            .filter(|id| id.0 == "backup-4")
            .map(|_| "Harbour Lights - S01E04.mkv".to_owned())
            .collect();
        let done = ids.len() - refused.len();
        let freed = refused.is_empty().then(|| {
            ids.iter()
                .map(|id| {
                    let n: u64 = id.0.trim_start_matches("backup-").parse().unwrap_or(1);
                    1_400_000_000 + n * 90_000_000
                })
                .sum()
        });
        reply(Ok(BackupReport {
            done,
            freed_bytes: freed.unwrap_or(0),
            failed: refused
                .into_iter()
                .map(|name| {
                    (
                        name,
                        "the only copy left because the original is gone; not deleted".to_owned(),
                    )
                })
                .collect(),
        }));
    }

    fn frame(&self, _file: FileId, at_ms: u64, max_width: u32, reply: Reply<Frame>) {
        let (width, height) = (max_width.min(640), max_width.min(640) * 9 / 16);
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let bar = (x * 8 / width) as u8;
                rgba.extend([40 + bar * 20, 60 + (y * 120 / height) as u8, 150, 255]);
            }
        }
        reply(Ok(Frame {
            at_ms,
            width,
            height,
            rgba,
        }));
    }

    fn listen(&self, _file: FileId, _audio: u32, _at_ms: u64, reply: Reply<Sound>) {
        self.call("listen");
        reply(Ok(Sound::PlayingElsewhere));
    }

    fn waveform(&self, _file: FileId, _audio: u32, job: Job<Waveform>) {
        // Speech in bursts of about two seconds.
        let peaks = (0..25 * 60 * 24)
            .map(|i| {
                let t = i as f32 / 25.0;
                let burst = (t * 1.7).sin().max(0.0) * (t * 0.23).cos().abs();
                0.05 + 0.9 * burst * (0.6 + 0.4 * (t * 9.1).sin())
            })
            .collect();
        (job.done)(Ok(Waveform {
            points_per_second: 25,
            peaks,
        }));
    }

    fn cues(&self, _file: FileId, _subtitle: u32, reply: Reply<Vec<Cue>>) {
        let lines = [
            "Did you hear that?",
            "It came from the lighthouse.",
            "Nobody has been up there in years.",
        ];
        reply(Ok((0..300)
            .map(|i| Cue {
                start_ms: 3_000 + i * 4_600,
                end_ms: 5_400 + i * 4_600,
                text: lines[i as usize % lines.len()].to_owned(),
            })
            .collect()));
    }

    fn align(&self, _request: AlignRequest, job: Job<Alignment>) {
        self.call("align");
        (job.done)(Ok(Alignment {
            offset_ms: 740,
            confidence: 0.82,
            method: "alass".to_owned(),
            notes: String::new(),
        }));
    }

    fn suggest_clip(&self, _file: FileId, _preset: ClipPreset, reply: Reply<String>) {
        reply(Ok(format!("{FOLDER}/clip.mp4")));
    }

    fn clip(&self, _request: ClipRequest, job: Job<ClipResult>) {
        self.call("clip");
        later(job.done);
    }

    fn jellyfin(&self, reply: Reply<JellyfinSettings>) {
        reply(Ok(JellyfinSettings {
            refresh_after_changes: true,
            url: "http://192.0.2.10:8096".to_owned(),
            api_key: "0123456789abcdef".to_owned(),
            library_id: String::new(),
        }));
    }

    fn save_jellyfin(&self, _settings: JellyfinSettings, reply: Reply<()>) {
        self.call("save_jellyfin");
        reply(Ok(()));
    }

    fn test_jellyfin(&self, settings: JellyfinSettings, reply: Reply<String>) {
        self.call("test_jellyfin");
        // What the fake server would say, from the address typed in.
        if settings.url.contains("closed") {
            reply(Err(Error::new(
                ErrorKind::Unreachable,
                format!("{}: connection refused", settings.url.trim()),
            )));
        } else if settings.url.contains("wrong") {
            reply(Err(ErrorKind::WrongKey.into()));
        } else {
            reply(Ok("Attic".to_owned()));
        }
    }

    fn refresh_jellyfin(&self, reply: Reply<()>) {
        self.call("refresh_jellyfin");
        reply(Ok(()));
    }

    fn live_sessions(&self, lang: Lang, reply: Reply<Vec<LiveSession>>) {
        reply(Ok(vec![LiveSession {
            file: Some(FileId("harbour-2-3".to_owned())),
            title: "Harbour Lights".to_owned(),
            device: "Google TV".to_owned(),
            method: PlayMethod::Transcode,
            reasons: vec![
                lang.t(
                    "The audio codec is not supported.",
                    "El códec de audio no es compatible.",
                )
                .to_owned(),
                lang.t(
                    "An image subtitle is burned into the picture.",
                    "Un subtítulo de imagen se graba sobre la imagen.",
                )
                .to_owned(),
            ],
        }]));
    }

    fn cancel(&self, id: JobId) {
        self.call("cancel");
        let scan = {
            let mut waiting = self.waiting.borrow_mut();
            waiting
                .iter()
                .position(|j| j.id == id)
                .map(|i| waiting.swap_remove(i))
        };
        let apply = {
            let mut applying = self.applying.borrow_mut();
            applying
                .iter()
                .position(|j| j.id == id)
                .map(|i| applying.swap_remove(i))
        };
        if let Some(job) = scan {
            (job.done)(Err(ErrorKind::Cancelled.into()));
        }
        if let Some(job) = apply {
            (job.done)(Err(ErrorKind::Cancelled.into()));
        }
    }
}

// The library -------------------------------------------------------------------------------------

/// The whole library, judged for the first device.
pub fn library(lang: Lang) -> Library {
    judged(&Ask {
        profile: Some(LIVING_ROOM.to_owned()),
        lang,
    })
}

/// The phone also refuses MKV, so changing the device visibly changes the numbers.
fn judged(ask: &Ask) -> Library {
    let phone = ask.profile.as_deref() == Some(PHONE);
    let mut files = files(ask.lang);
    if phone {
        for f in files.iter_mut().filter(|f| f.container == "MKV") {
            let mkv = reason(ask.lang, ReasonCode::ContainerNotSupported, "MKV");
            f.verdict.reasons.push(mkv);
            if f.verdict.status == Status::Direct {
                f.verdict.status = Status::Light;
                f.verdict.fix = Fix::Possible;
            }
        }
    }
    Library {
        folder: FOLDER.to_owned(),
        files,
        opened: None,
    }
}

fn reason(lang: Lang, code: ReasonCode, subject: &str) -> Reason {
    use ReasonCode::*;
    let (layer, severity, en, es) = match code {
        ContainerNotSupported => (
            Layer::Container,
            Status::Light,
            "The {} format does not open directly. Moving it to MP4 is enough, with no re-encoding.",
            "El formato {} no se abre directamente. Basta con pasarlo a MP4, sin recodificar.",
        ),
        AudioCodecNotSupported => (
            Layer::Audio,
            Status::Light,
            "This profile does not support {} audio. The server will have to convert it.",
            "Este perfil no admite audio {}. El servidor tendrá que convertirlo.",
        ),
        BitmapSubtitleActive => (
            Layer::Subtitles,
            Status::Transcode,
            "The Spanish subtitle ({}) is an image. Showing it forces the video to be re-encoded.",
            "El subtítulo Español ({}) es de imagen. Mostrarlo obliga a recodificar el vídeo.",
        ),
        BitrateExceedsLimit => (
            Layer::Video,
            Status::Transcode,
            "The file's average bitrate is {} and this profile allows up to 40.0 Mbps. The server will have to re-encode the video.",
            "El bitrate medio del archivo es de {} y este perfil admite hasta 40.0 Mbps. El servidor tendrá que recodificar el vídeo.",
        ),
        VideoDetailsUnknown => (
            Layer::Video,
            Status::Unverified,
            "The file does not declare the bit depth of the HEVC video. Direct playback cannot be guaranteed.",
            "El archivo no declara la profundidad de color del vídeo HEVC. No se puede asegurar que se reproduzca directamente.",
        ),
        Unreadable => (
            Layer::Container,
            Status::Unverified,
            "The file ends before it should. It may be half downloaded.",
            "El archivo acaba antes de tiempo. Puede estar a medio descargar.",
        ),
        _ => (
            Layer::Video,
            Status::Transcode,
            "This profile does not support {} video. The server will have to re-encode it.",
            "Este perfil no admite vídeo {}. El servidor tendrá que recodificarlo.",
        ),
    };
    Reason {
        code,
        layer,
        severity,
        subject: subject.to_owned(),
        detail: lang.t(en, es).replace("{}", subject),
    }
}

/// How one made-up video is; the rest is filled in.
struct Sketch<'a> {
    id: String,
    name: String,
    folder: &'a str,
    episode: Option<(&'a str, u32, u32, &'a str)>,
    container: &'a str,
    video: Option<(&'a str, u32, u32, u8, bool)>,
    audio: &'a [(&'a str, &'a str, &'a str)],
    subtitles: &'a [(&'a str, &'a str)],
    minutes: u64,
    megabytes: u64,
    /// Worst first.
    reasons: &'a [(ReasonCode, &'a str)],
}

fn draw(lang: Lang, s: Sketch) -> MediaFile {
    let reasons: Vec<Reason> = s.reasons.iter().map(|(c, w)| reason(lang, *c, w)).collect();
    let fix = match s.reasons.first() {
        None => Fix::NotNeeded,
        Some((ReasonCode::Unreadable, _)) => Fix::Impossible(NoFix::Unreadable),
        Some((ReasonCode::VideoDetailsUnknown, _)) => Fix::Impossible(NoFix::Unknown),
        Some(_) if reasons.iter().any(|r| r.layer == Layer::Video) => {
            Fix::Impossible(NoFix::VideoItself)
        }
        Some(_) => Fix::Possible,
    };
    let audio = s
        .audio
        .iter()
        .enumerate()
        .map(|(i, (codec, ch, code))| AudioTrack {
            index: i as u32,
            codec: (*codec).to_owned(),
            channels: (*ch).to_owned(),
            language: (*code).to_owned(),
            title: None,
            is_default: i == 0,
        });
    let subtitles = s
        .subtitles
        .iter()
        .enumerate()
        .map(|(i, (codec, code))| SubtitleTrack {
            index: i as u32,
            codec: (*codec).to_owned(),
            language: (*code).to_owned(),
            title: None,
            is_default: i == 0 && *codec == "PGS",
            forced: false,
            image_based: *codec == "PGS",
            separate_file: (*codec == "SRT").then(|| format!("{}.{code}.srt", s.name)),
        });
    MediaFile {
        id: FileId(s.id),
        folder: s.folder.to_owned(),
        episode: s.episode.map(|(series, season, number, title)| Episode {
            series: series.to_owned(),
            season,
            number,
            title: title.to_owned(),
        }),
        container: s.container.to_owned(),
        duration_ms: (s.minutes > 0).then_some(s.minutes * 60_000 + 11_000),
        size_bytes: s.megabytes * 1024 * 1024,
        video: s.video.map(|(codec, w, h, depth, hdr)| VideoTrack {
            codec: codec.to_owned(),
            width: Some(w),
            height: Some(h),
            bit_depth: (depth > 0).then_some(depth),
            fps: Some(23.976),
            hdr,
        }),
        audio: audio.collect(),
        subtitles: subtitles.collect(),
        attachments: if s.folder.starts_with("Kumo") {
            vec![
                "Karla.ttf".to_owned(),
                "Karla-Bold.ttf".to_owned(),
                "cover.jpg".to_owned(),
            ]
        } else {
            Vec::new()
        },
        verdict: Verdict {
            status: reasons.first().map_or(Status::Direct, |r| r.severity),
            reasons,
            fix,
        },
        name: s.name,
    }
}

fn files(lang: Lang) -> Vec<MediaFile> {
    use ReasonCode::*;
    let mut sketches = Vec::new();
    let titles = [
        "Low Tide",
        "The Keeper's Daughter",
        "Fog Signal",
        "The Long Way Round",
        "Salt and Rust",
        "What the Radio Said",
    ];
    for season in 1..=2 {
        for (i, title) in titles.iter().enumerate() {
            let number = i as u32 + 1;
            let dts = season == 2;
            sketches.push(Sketch {
                id: format!("harbour-{season}-{number}"),
                name: format!("Harbour Lights - S0{season}E0{number} - {title}.mkv"),
                folder: if season == 1 {
                    "Harbour Lights/Season 1"
                } else {
                    "Harbour Lights/Season 2"
                },
                episode: Some(("Harbour Lights", season, number, title)),
                container: "MKV",
                video: Some(("H.264", 1920, 1080, 8, false)),
                audio: if dts {
                    &[("DTS", "5.1", "eng"), ("AAC", "2.0", "spa")]
                } else {
                    &[("AAC", "2.0", "eng"), ("AAC", "2.0", "spa")]
                },
                subtitles: &[("PGS", "spa"), ("SRT", "eng")][usize::from(!dts || number != 3)..],
                minutes: 41 + u64::from(number),
                megabytes: 1_350 + 87 * u64::from(number),
                reasons: match (dts, number) {
                    (true, 3) => &[
                        (BitmapSubtitleActive, "PGS"),
                        (AudioCodecNotSupported, "DTS 5.1"),
                    ],
                    (true, _) => &[(AudioCodecNotSupported, "DTS 5.1")],
                    _ => &[],
                },
            });
        }
    }
    for number in 1..=8 {
        sketches.push(Sketch {
            id: format!("kumo-{number}"),
            name: format!("[Tide] Kumo no Machi - S01E0{number} (BD 1080p Hi10P FLAC).mkv"),
            folder: "Kumo no Machi",
            episode: Some(("Kumo no Machi", 1, number, "")),
            container: "MKV",
            video: Some(("H.264", 1920, 1080, 10, false)),
            audio: &[("FLAC", "2.0", "jpn")],
            subtitles: &[("ASS", "spa"), ("ASS", "eng")],
            minutes: 23,
            megabytes: 980 + 13 * u64::from(number),
            reasons: &[(VideoBitDepthNotSupported, "H.264 10-bit")],
        });
    }
    let film = |id: &str, name: &str| (id.to_owned(), name.to_owned());
    let (id, name) = film("faro", "O Faro (2019).mp4");
    sketches.push(Sketch {
        id,
        name,
        folder: "Films",
        episode: None,
        container: "MP4",
        video: Some(("H.264", 1920, 800, 8, false)),
        audio: &[("AAC", "5.1", "glg"), ("AC3", "5.1", "spa")],
        subtitles: &[("SRT", "spa")],
        minutes: 104,
        megabytes: 3_900,
        reasons: &[],
    });
    let (id, name) = film("glass", "Glass Harbour (2023) 2160p HDR.mkv");
    sketches.push(Sketch {
        id,
        name,
        folder: "Films",
        episode: None,
        container: "MKV",
        video: Some(("HEVC", 3840, 2160, 10, true)),
        audio: &[("TrueHD", "7.1", "eng"), ("AC3", "5.1", "eng")],
        subtitles: &[("PGS", "eng"), ("PGS", "spa")],
        minutes: 128,
        megabytes: 58_300,
        reasons: &[
            (BitrateExceedsLimit, "63.6 Mbps"),
            (AudioCodecNotSupported, "TrueHD 7.1"),
        ],
    });
    let (id, name) = film("garden", "The Garden Under the Stairs (1962).avi");
    sketches.push(Sketch {
        id,
        name,
        folder: "Films",
        episode: None,
        container: "AVI",
        video: Some(("MPEG-4", 720, 544, 8, false)),
        audio: &[("MP3", "2.0", "und")],
        subtitles: &[],
        minutes: 91,
        megabytes: 700,
        reasons: &[
            (VideoCodecNotSupported, "MPEG-4"),
            (ContainerNotSupported, "AVI"),
        ],
    });
    let (id, name) = film("salt", "Salt Roads (2021).mkv");
    sketches.push(Sketch {
        id,
        name,
        folder: "Films",
        episode: None,
        container: "MKV",
        video: Some(("HEVC", 1920, 1080, 0, false)),
        audio: &[("EAC3", "5.1", "eng")],
        subtitles: &[("SRT", "spa")],
        minutes: 112,
        megabytes: 4_100,
        reasons: &[(VideoDetailsUnknown, "HEVC")],
    });
    let (id, name) = film("birds", "Winter Birds (2022).part.mkv");
    sketches.push(Sketch {
        id,
        name,
        folder: "",
        episode: None,
        container: "MKV",
        video: None,
        audio: &[],
        subtitles: &[],
        minutes: 0,
        megabytes: 212,
        reasons: &[(Unreadable, "")],
    });
    sketches.into_iter().map(|s| draw(lang, s)).collect()
}

// Sync and preview --------------------------------------------------------------------------------

/// How [`Studio`] answers one kind of request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Answer {
    #[default]
    Now,
    /// On its way until it is cancelled, or for good.
    Waits,
    Fails(ErrorKind),
}

/// What [`Studio`] does with the inside of a video.
#[derive(Clone, Copy, Debug)]
pub struct Media {
    pub frame: Answer,
    pub sound: Answer,
    pub lines: Answer,
    pub align: Answer,
    pub listen: Answer,
    pub ffmpeg: bool,
    pub alass: bool,
}

impl Media {
    pub const NORMAL: Self = Self {
        frame: Answer::Now,
        sound: Answer::Now,
        lines: Answer::Now,
        align: Answer::Now,
        listen: Answer::Now,
        ffmpeg: true,
        alass: true,
    };
}

/// The voices are this much later than the lines of [`Studio`].
pub const LATE_MS: i64 = 740;

/// [`Fixture`] with videos worth looking at: a picture for each moment, two hours of voices and the
/// lines they say, too early by [`LATE_MS`]. Each part can also be slow or fail.
pub struct Studio {
    /// Answers everything else.
    pub rest: std::rc::Rc<Fixture>,
    media: Media,
    /// Requests for a picture that wait: the moment and where the answer goes.
    pub frames: RefCell<Vec<(u64, Reply<Frame>)>>,
    sounds: RefCell<Vec<Job<Waveform>>>,
    alignments: RefCell<Vec<Job<Alignment>>>,
}

impl Studio {
    pub fn new(media: Media) -> Self {
        Self {
            rest: std::rc::Rc::default(),
            media,
            frames: RefCell::default(),
            sounds: RefCell::default(),
            alignments: RefCell::default(),
        }
    }

    pub fn picture(at_ms: u64) -> Frame {
        let (width, height) = (640_u32, 360_u32);
        let (w, h) = (width as f32, height as f32);
        // A lighthouse at night. Its lamp turns, so every second looks different.
        let turn = (at_ms as f32 / 1_000.0 * 0.7).sin();
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for py in 0..height {
            for px in 0..width {
                let (x, y) = (px as f32 / w, py as f32 / h);
                let sky = [18.0 + 60.0 * y, 30.0 + 72.0 * y, 62.0 + 70.0 * y];
                let wave = (x * 90.0 + y * 220.0).sin() * 5.0;
                let sea = [16.0 + wave, 34.0 + wave, 50.0 + wave];
                let mut c = if y < 0.68 { sky } else { sea };
                let hill = 0.68 - 0.13 * (1.0 - ((x - 0.74) / 0.2).powi(2)).max(0.0);
                if y > hill && y < 0.68 + 0.02 {
                    c = [13.0, 18.0, 24.0];
                }
                let half = 0.012 + 0.012 * (y - 0.24);
                if (0.24..hill + 0.01).contains(&y) && (x - 0.74).abs() < half {
                    let stripe = ((y - 0.24) / 0.055) as i32 % 2 == 0;
                    c = if stripe {
                        [186.0, 178.0, 164.0]
                    } else {
                        [128.0, 48.0, 42.0]
                    };
                }
                let (dx, dy) = (x - 0.74, (y - 0.215) * h / w);
                let beam = (dy - dx * turn * 0.25).abs() / (0.012 + dx.abs() * 0.16);
                let glow = (1.0 - beam).max(0.0) * (1.0 - dx.abs() * 1.3).max(0.0) * 130.0
                    + 190.0 * (-(dx * dx + dy * dy) * 5_000.0).exp();
                let light = [glow, glow * 0.92, glow * 0.66];
                for i in 0..3 {
                    rgba.push((c[i] + light[i]).clamp(0.0, 255.0) as u8);
                }
                rgba.push(255);
            }
        }
        Frame {
            at_ms,
            width,
            height,
            rgba,
        }
    }

    fn lines() -> Vec<Cue> {
        const SAID: [(&str, i64); 7] = [
            ("Did you hear that?", 1_300),
            ("It came from the lighthouse.", 1_900),
            ("Nobody has been up there in years.", 2_300),
            (
                "Then who keeps lighting the lamp,\nevery night at the same time?",
                3_400,
            ),
            ("Turn the engine off.", 1_200),
            ("We go in with the oars, and we do not say a word.", 2_900),
            ("Listen.", 700),
        ];
        let mut lines = Vec::new();
        let mut at = 2_400;
        for i in 0.. {
            let (text, length) = SAID[i % SAID.len()];
            // They talk, and then for a while they do not.
            let pause = if i % 7 == 6 { 5_200 } else { 500 };
            if at + length > 7_190_000 {
                break;
            }
            lines.push(Cue {
                start_ms: at,
                end_ms: at + length,
                text: text.to_owned(),
            });
            at += length + pause;
        }
        lines
    }

    fn voices() -> Waveform {
        let mut peaks: Vec<f32> = (0..7_200 * 25)
            .map(|i| {
                let t = i as f32;
                0.012 + 0.01 * (t * 0.9).sin().abs() + 0.012 * (t * 0.013).sin().abs()
            })
            .collect();
        for line in Self::lines() {
            let from = (line.start_ms + LATE_MS) / 40;
            let to = (line.end_ms + LATE_MS) / 40;
            for i in from..to {
                let t = i as f32;
                let edge = ((i - from).min(to - i) as f32 / 4.0).min(1.0);
                let syllable = 0.35 + 0.65 * (t * 0.62).sin().abs() * (0.6 + 0.4 * (t * 2.3).sin());
                peaks[i as usize] = (edge * syllable * 0.62).max(0.02);
            }
        }
        Waveform {
            points_per_second: 25,
            peaks,
        }
    }
}

/// Passes these calls on to `rest`.
macro_rules! passed_on {
    ($($name:ident($($arg:ident: $kind:ty),*);)*) => {
        $(fn $name(&self, $($arg: $kind),*) {
            self.rest.$name($($arg),*);
        })*
    };
}

impl Backend for Studio {
    fn capabilities(&self) -> Capabilities {
        self.rest.capabilities()
    }

    passed_on! {
        save_settings(settings: Settings, reply: Reply<()>);
        list_dir(path: Option<String>, reply: Reply<DirListing>);
        profiles(lang: Lang, reply: Reply<Vec<Profile>>);
        add_profile(text: String, reply: Reply<Profile>);
        remove_profile(id: String, reply: Reply<()>);
        read_rule(text: String, reply: Reply<Rule>);
        write_rule(rule: Rule, reply: Reply<String>);
        scan(path: String, ask: Ask, job: Job<Library>);
        evaluate(ask: Ask, reply: Reply<Vec<(FileId, Verdict)>>);
        plan(request: PlanRequest, reply: Reply<Plan>);
        apply(plan: PlanId, options: ApplyOptions, job: Job<ApplyReport>);
        undo(run: RunId, reply: Reply<BackupReport>);
        backups(reply: Reply<Vec<Backup>>);
        restore_backups(ids: Vec<BackupId>, reply: Reply<BackupReport>);
        delete_backups(ids: Vec<BackupId>, reply: Reply<BackupReport>);
        suggest_clip(file: FileId, preset: ClipPreset, reply: Reply<String>);
        clip(request: ClipRequest, job: Job<ClipResult>);
        jellyfin(reply: Reply<JellyfinSettings>);
        save_jellyfin(settings: JellyfinSettings, reply: Reply<()>);
        test_jellyfin(settings: JellyfinSettings, reply: Reply<String>);
        refresh_jellyfin(reply: Reply<()>);
        live_sessions(lang: Lang, reply: Reply<Vec<LiveSession>>);
    }

    fn tools(&self, reply: Reply<Tools>) {
        reply(Ok(Tools {
            ffmpeg: self.media.ffmpeg,
            ffprobe: true,
            mkvmerge: true,
            alass: self.media.alass,
        }));
    }

    fn frame(&self, _file: FileId, at_ms: u64, _max_width: u32, reply: Reply<Frame>) {
        self.rest.call(format!("frame {at_ms}"));
        match self.media.frame {
            Answer::Now => reply(Ok(Self::picture(at_ms))),
            Answer::Waits => self.frames.borrow_mut().push((at_ms, reply)),
            Answer::Fails(kind) => reply(Err(Error::new(kind, "ffmpeg: exit status 1"))),
        }
    }

    fn listen(&self, _file: FileId, _audio: u32, at_ms: u64, reply: Reply<Sound>) {
        self.rest.call(format!("listen {at_ms}"));
        match self.media.listen {
            Answer::Now => reply(Ok(Sound::PlayingElsewhere)),
            Answer::Waits => {}
            Answer::Fails(kind) => reply(Err(kind.into())),
        }
    }

    fn waveform(&self, _file: FileId, audio: u32, job: Job<Waveform>) {
        self.rest.call(format!("waveform {audio}"));
        match self.media.sound {
            Answer::Now => (job.done)(Ok(Self::voices())),
            Answer::Waits => {
                (job.progress)(Progress {
                    done: 0,
                    total: Some(1),
                    fraction: Some(0.62),
                    item: String::new(),
                });
                self.sounds.borrow_mut().push(job);
            }
            Answer::Fails(kind) => (job.done)(Err(kind.into())),
        }
    }

    fn cues(&self, _file: FileId, subtitle: u32, reply: Reply<Vec<Cue>>) {
        self.rest.call(format!("cues {subtitle}"));
        match self.media.lines {
            Answer::Now => reply(Ok(Self::lines())),
            Answer::Waits => {}
            Answer::Fails(kind) => reply(Err(kind.into())),
        }
    }

    fn align(&self, request: AlignRequest, job: Job<Alignment>) {
        self.rest
            .call(format!("align {} {}", request.audio, request.subtitle));
        match self.media.align {
            Answer::Now if self.media.alass => (job.done)(Ok(Alignment {
                offset_ms: LATE_MS,
                confidence: 0.82,
                method: "alass".to_owned(),
                notes: String::new(),
            })),
            Answer::Now => (job.done)(Ok(Alignment {
                offset_ms: 700,
                confidence: 0.41,
                method: request.lang.t("loudness", "volumen").to_owned(),
                notes: String::new(),
            })),
            Answer::Waits => {
                (job.progress)(Progress {
                    done: 0,
                    total: Some(1),
                    fraction: Some(0.35),
                    item: String::new(),
                });
                self.alignments.borrow_mut().push(job);
            }
            Answer::Fails(kind) => (job.done)(Err(kind.into())),
        }
    }

    fn cancel(&self, id: JobId) {
        fn stop<T>(jobs: &RefCell<Vec<Job<T>>>, id: JobId) {
            let mut jobs = jobs.borrow_mut();
            if let Some(i) = jobs.iter().position(|j| j.id == id) {
                (jobs.swap_remove(i).done)(Err(ErrorKind::Cancelled.into()));
            }
        }
        stop(&self.sounds, id);
        stop(&self.alignments, id);
        self.rest.cancel(id);
    }
}

// Plans -------------------------------------------------------------------------------------------

/// A language in the middle of a sentence: Spanish writes them in lower case there.
fn spoken(lang: Lang, code: &str) -> String {
    let name = crate::i18n::language(lang, code);
    match lang {
        Lang::En => name,
        Lang::Es => match name.chars().next() {
            Some(first) => first.to_lowercase().to_string() + &name[first.len_utf8()..],
            None => name,
        },
    }
}

/// What a fix would do to one file: the new audio it needs, the subtitle it calms down, and the
/// container when the device refuses it.
fn fix_plan_file(lang: Lang, phone: bool, media: &MediaFile) -> FilePlan {
    let mut changes: Vec<Change> = Vec::new();
    if phone && media.container == "MKV" {
        let new_name = media.name.replacen(".mkv", ".mp4", 1);
        changes.push(Change {
            kind: ChangeKind::Modify,
            layer: Layer::Container,
            text: match lang {
                Lang::En => format!("The container becomes MP4: {new_name}"),
                Lang::Es => format!("El contenedor pasa a MP4: {new_name}"),
            },
        });
    }
    for reason in &media.verdict.reasons {
        match reason.code {
            ReasonCode::AudioCodecNotSupported => changes.push(Change {
                kind: ChangeKind::Add,
                layer: Layer::Audio,
                text: match lang {
                    Lang::En => format!("AAC 5.1 from the {} track", reason.subject),
                    Lang::Es => format!("AAC 5.1 a partir de la pista {}", reason.subject),
                },
            }),
            ReasonCode::BitmapSubtitleActive => {
                let name = media
                    .subtitles
                    .iter()
                    .find(|t| t.image_based)
                    .map(|t| spoken(lang, &t.language))
                    .unwrap_or_else(|| reason.subject.clone());
                changes.push(Change {
                    kind: ChangeKind::Modify,
                    layer: Layer::Subtitles,
                    text: match lang {
                        Lang::En => {
                            format!("The {name} PGS subtitle is off by default")
                        }
                        Lang::Es => format!("El subtítulo PGS en {name} queda sin marcar"),
                    },
                });
            }
            _ => {}
        }
    }
    let warnings: Vec<String> = media
        .verdict
        .reasons
        .iter()
        .filter(|r| r.code == ReasonCode::BitmapSubtitleActive)
        .map(|_| {
            match lang {
                Lang::En => "The PGS subtitle stays in the file. Players that cannot hide it will always show it.".to_owned(),
                Lang::Es => "El subtítulo PGS se queda en el archivo. Los reproductores que no puedan ocultarlo lo mostrarán siempre.".to_owned(),
            }
        })
        .collect();
    FilePlan {
        file: media.id.clone(),
        name: media.name.clone(),
        changes,
        warnings,
        after: Some(Status::Direct),
        limits: Vec::new(),
        output_name: (phone && media.container == "MKV")
            .then(|| media.name.replacen(".mkv", ".mp4", 1)),
    }
}

/// What a clean would do to one file, from the rule: what goes, what leads, what moves.
fn clean_plan_file(rule: &Rule, lang: Lang, media: &MediaFile) -> FilePlan {
    let renamed = |code: &str| {
        rule.rename_languages
            .iter()
            .find(|(from, _)| from == code)
            .map_or_else(|| code.to_owned(), |(_, to)| to.clone())
    };
    let kept =
        |code: &str, keep: &[String]| keep.is_empty() || keep.iter().any(|known| known == code);
    let name = |code: &str| spoken(lang, code);
    let mut changes: Vec<Change> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    for track in &media.audio {
        let code = renamed(&track.language);
        if !kept(&code, &rule.keep_audio) {
            changes.push(Change {
                kind: ChangeKind::Remove,
                layer: Layer::Audio,
                text: match lang {
                    Lang::En => format!(
                        "The {} {} {} track is removed",
                        name(&code),
                        track.codec,
                        track.channels
                    ),
                    Lang::Es => format!(
                        "La pista {} {} en {} se elimina",
                        track.codec,
                        track.channels,
                        name(&code)
                    ),
                },
            });
        } else if rule.default_audio.as_deref() == Some(code.as_str()) && !track.is_default {
            changes.push(Change {
                kind: ChangeKind::Modify,
                layer: Layer::Audio,
                text: match lang {
                    Lang::En => format!("{} becomes the default audio", name(&code)),
                    Lang::Es => format!("{} pasa a ser el audio por defecto", name(&code)),
                },
            });
        }
    }
    for track in &media.subtitles {
        let code = renamed(&track.language);
        if rule.drop_image_subtitles && track.image_based {
            changes.push(Change {
                kind: ChangeKind::Remove,
                layer: Layer::Subtitles,
                text: match lang {
                    Lang::En => {
                        format!(
                            "The {} {} image subtitle is removed",
                            name(&code),
                            track.codec
                        )
                    }
                    Lang::Es => format!(
                        "Se elimina el subtítulo de imagen {} en {}",
                        track.codec,
                        name(&code)
                    ),
                },
            });
        } else if !kept(&code, &rule.keep_subtitles) {
            changes.push(Change {
                kind: ChangeKind::Remove,
                layer: Layer::Subtitles,
                text: match lang {
                    Lang::En => format!("The {} {} subtitle is removed", name(&code), track.codec),
                    Lang::Es => {
                        format!("Se elimina el subtítulo {} en {}", track.codec, name(&code))
                    }
                },
            });
        } else if rule.default_subtitle.as_deref() == Some(code.as_str()) && !track.is_default {
            if track.image_based {
                warnings.push(match lang {
                    Lang::En => "The default subtitle is an image. Some players will always show it.".to_owned(),
                    Lang::Es => "El subtítulo por defecto es de imagen. Algunos reproductores lo mostrarán siempre.".to_owned(),
                });
            } else {
                changes.push(Change {
                    kind: ChangeKind::Modify,
                    layer: Layer::Subtitles,
                    text: match lang {
                        Lang::En => format!("{} becomes the default subtitle", name(&code)),
                        Lang::Es => {
                            format!("{} pasa a ser el subtítulo por defecto", name(&code))
                        }
                    },
                });
            }
        }
    }
    if !rule.audio_order.is_empty() && media.audio.len() > 1 {
        let list = rule
            .audio_order
            .iter()
            .map(|code| name(code))
            .collect::<Vec<_>>()
            .join(", ");
        changes.push(Change {
            kind: ChangeKind::Reorder,
            layer: Layer::Audio,
            text: match lang {
                Lang::En => format!("The audio tracks end up {list}"),
                Lang::Es => format!("Las pistas de audio quedan {list}"),
            },
        });
    }
    if !rule.subtitle_order.is_empty() && media.subtitles.len() > 1 {
        let list = rule
            .subtitle_order
            .iter()
            .map(|code| name(code))
            .collect::<Vec<_>>()
            .join(", ");
        changes.push(Change {
            kind: ChangeKind::Reorder,
            layer: Layer::Subtitles,
            text: match lang {
                Lang::En => format!("The subtitles end up {list}"),
                Lang::Es => format!("Los subtítulos quedan {list}"),
            },
        });
    }
    if rule.embed_separate_subtitles {
        for track in &media.subtitles {
            if let Some(file) = &track.separate_file {
                changes.push(Change {
                    kind: ChangeKind::Add,
                    layer: Layer::Subtitles,
                    text: match lang {
                        Lang::En => format!("The separate file {file} is embedded in the video"),
                        Lang::Es => format!("El archivo aparte {file} se mete en el vídeo"),
                    },
                });
            }
        }
    }
    FilePlan {
        file: media.id.clone(),
        name: media.name.clone(),
        changes,
        warnings,
        after: None,
        limits: Vec::new(),
        output_name: None,
    }
}

/// How the finished scene's apply ends: five files written, the one with the image subtitle
/// failed, and backups to undo with.
fn apply_report() -> ApplyReport {
    let names = [
        "Harbour Lights - S02E01 - Low Tide.mkv",
        "Harbour Lights - S02E02 - The Keeper's Daughter.mkv",
        "Harbour Lights - S02E03 - Fog Signal.mkv",
        "Harbour Lights - S02E04 - The Long Way Round.mkv",
        "Harbour Lights - S02E05 - Salt and Rust.mkv",
        "Harbour Lights - S02E06 - What the Radio Said.mkv",
    ];
    let files = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let failed = i == 2;
            FileOutcome {
                file: FileId(format!("harbour-2-{}", i + 1)),
                name: (*name).to_owned(),
                outcome: if failed {
                    Outcome::Failed
                } else {
                    Outcome::Done
                },
                message: failed.then(|| {
                    "mkvmerge could not read the Spanish PGS subtitle (exit code 2).".to_owned()
                }),
                log: if failed {
                    "mkvmerge --output ... Error: The PGS track could not be read.\nExit code 2"
                        .to_owned()
                } else {
                    "mkvmerge --output ... Done.".to_owned()
                },
                output_path: (!failed).then(|| format!("{FOLDER}/{name}")),
            }
        })
        .collect();
    ApplyReport {
        run: RunId(1),
        files,
        can_undo: true,
    }
}
