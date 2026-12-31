//! [`Backend`] over `muxdesk-core`. Every call runs on Rune's worker threads, never on the one that
//! draws. This file only passes calls on: the work of each area lives in its module.

mod adapt;
mod changes;
mod clips;
mod jellyfin;
mod library;
mod media;
pub mod settings;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use muxdesk_core::{DirectPlayProfile, MediaFile, MetadataCache};
use muxdesk_ui::model::*;
use muxdesk_ui::{Backend, Error, ErrorKind, Job, Reply, Result};

/// What the workers share.
pub struct Service {
    /// Without it (no home folder, no permission) every scan reads every file.
    cache: Option<MetadataCache>,
    open: Mutex<Open>,
    profiles: Mutex<Vec<DirectPlayProfile>>,
    jobs: Mutex<HashMap<JobId, Arc<AtomicBool>>>,
    settings: settings::Store,
    /// Plans the interface has seen, with the size and date of every file they touch.
    plans: Mutex<changes::Plans>,
    /// Finished runs whose originals can still be put back.
    runs: Mutex<changes::Runs>,
    /// Folder of the open library, where backups are looked for.
    root: Mutex<Option<PathBuf>>,
    /// One job writes, restores or deletes at a time.
    writing: AtomicBool,
}

/// The library on screen.
#[derive(Default)]
struct Open {
    /// In the order the interface got them.
    files: Vec<(FileId, Read)>,
}

/// A file as the scan left it.
enum Read {
    Media(Box<MediaFile>),
    /// Why it could not be read.
    Broken(String),
}

impl Service {
    /// The file behind an id, for calls about one video.
    fn media(&self, id: &FileId) -> Result<MediaFile> {
        let open = lock(&self.open);
        match open.files.iter().find(|(known, _)| known == id) {
            Some((_, Read::Media(media))) => Ok((**media).clone()),
            Some((_, Read::Broken(why))) => Err(Error::new(ErrorKind::Unreadable, why.as_str())),
            None => Err(ErrorKind::NotFound.into()),
        }
    }

    /// Runs `work` with `muxdesk-core` speaking `lang`.
    fn speaking<T>(&self, lang: Lang, work: impl FnOnce() -> T) -> T {
        muxdesk_core::i18n::with_lang(settings::core_lang(lang), work)
    }
}

/// A worker that panicked while holding a lock leaves whole values behind here, so go on.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a long job gets: when to stop and how to say how far it is.
pub struct Control {
    cancel: Arc<AtomicBool>,
    progress: Box<dyn Fn(Progress) + Send + Sync>,
    last: Mutex<Option<Instant>>,
}

impl Control {
    /// For the `cancel` parameter of `muxdesk-core`.
    pub fn flag(&self) -> &AtomicBool {
        &self.cancel
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// Call it as often as you like: at most ten a second go through.
    pub fn progress(&self, make: impl FnOnce() -> Progress) {
        let mut last = lock(&self.last);
        if last.is_none_or(|at| at.elapsed() >= Duration::from_millis(100)) {
            *last = Some(Instant::now());
            (self.progress)(make());
        }
    }
}

pub struct Local(Arc<Service>);

impl Local {
    pub fn new(settings: settings::Store) -> Self {
        Self::with_cache(settings, MetadataCache::open_default().ok())
    }

    pub fn with_cache(settings: settings::Store, cache: Option<MetadataCache>) -> Self {
        Self(Arc::new(Service {
            cache,
            open: Mutex::default(),
            profiles: Mutex::new(library::default_profiles()),
            jobs: Mutex::default(),
            settings,
            plans: Mutex::default(),
            runs: Mutex::default(),
            root: Mutex::default(),
            writing: AtomicBool::new(false),
        }))
    }

    /// Runs `work` on a worker and answers with what it returns.
    fn run<T: Send + 'static>(
        &self,
        reply: Reply<T>,
        work: impl FnOnce(&Service) -> Result<T> + Send + 'static,
    ) {
        let service = self.0.clone();
        if let Err(error) = rune::task::spawn("backend", move || reply(work(&service))) {
            eprintln!("muxdesk: no worker thread for a call: {error}");
        }
    }

    /// The same for a long job, which can be cancelled until it ends.
    fn run_job<T: Send + 'static>(
        &self,
        job: Job<T>,
        work: impl FnOnce(&Service, &Control) -> Result<T> + Send + 'static,
    ) {
        let cancel = Arc::new(AtomicBool::new(false));
        lock(&self.0.jobs).insert(job.id, cancel.clone());
        let control = Control {
            cancel,
            progress: job.progress,
            last: Mutex::default(),
        };
        let id = job.id;
        self.run(job.done, move |service| {
            let answer = work(service, &control);
            lock(&service.jobs).remove(&id);
            answer
        });
    }
}

impl Backend for Local {
    fn capabilities(&self) -> Capabilities {
        Capabilities { local_files: true }
    }

    fn save_settings(&self, settings: Settings, reply: Reply<()>) {
        self.run(reply, move |s| s.settings.save(&settings));
    }

    fn tools(&self, reply: Reply<Tools>) {
        self.run(reply, |_| Ok(settings::tools()));
    }

    fn list_dir(&self, path: Option<String>, reply: Reply<DirListing>) {
        self.run(reply, move |_| library::list_dir(path));
    }

    fn profiles(&self, lang: Lang, reply: Reply<Vec<Profile>>) {
        self.run(reply, move |s| Ok(library::profiles(s, lang)));
    }

    fn add_profile(&self, text: String, reply: Reply<Profile>) {
        self.run(reply, move |s| settings::add_profile(s, &text));
    }

    fn remove_profile(&self, id: String, reply: Reply<()>) {
        self.run(reply, move |s| settings::remove_profile(s, &id));
    }

    fn read_rule(&self, text: String, reply: Reply<Rule>) {
        self.run(reply, move |_| changes::read_rule(&text));
    }

    fn write_rule(&self, rule: Rule, reply: Reply<String>) {
        self.run(reply, move |_| changes::write_rule(&rule));
    }

    fn scan(&self, path: String, ask: Ask, job: Job<Library>) {
        self.run_job(job, move |s, control| {
            let library = library::scan(s, &path, &ask, control)?;
            *lock(&s.root) = Some(PathBuf::from(&library.folder));
            Ok(library)
        });
    }

    fn evaluate(&self, ask: Ask, reply: Reply<Vec<(FileId, Verdict)>>) {
        self.run(reply, move |s| Ok(library::evaluate(s, &ask)));
    }

    fn plan(&self, request: PlanRequest, reply: Reply<Plan>) {
        self.run(reply, move |s| changes::plan(s, request));
    }

    fn apply(&self, plan: PlanId, options: ApplyOptions, job: Job<ApplyReport>) {
        self.run_job(job, move |s, control| {
            changes::apply(s, plan, options, control)
        });
    }

    fn undo(&self, run: RunId, reply: Reply<BackupReport>) {
        self.run(reply, move |s| changes::undo(s, run));
    }

    fn backups(&self, reply: Reply<Vec<Backup>>) {
        self.run(reply, changes::backups);
    }

    fn restore_backups(&self, ids: Vec<BackupId>, reply: Reply<BackupReport>) {
        self.run(reply, move |s| changes::restore(s, &ids));
    }

    fn delete_backups(&self, ids: Vec<BackupId>, reply: Reply<BackupReport>) {
        self.run(reply, move |s| changes::delete(s, &ids));
    }

    fn frame(&self, file: FileId, at_ms: u64, max_width: u32, reply: Reply<Frame>) {
        self.run(reply, move |s| media::frame(s, &file, at_ms, max_width));
    }

    fn listen(&self, file: FileId, audio: u32, at_ms: u64, reply: Reply<Sound>) {
        self.run(reply, move |s| media::listen(s, &file, audio, at_ms));
    }

    fn waveform(&self, file: FileId, audio: u32, job: Job<Waveform>) {
        self.run_job(job, move |s, control| {
            media::waveform(s, &file, audio, control)
        });
    }

    fn cues(&self, file: FileId, subtitle: u32, reply: Reply<Vec<Cue>>) {
        self.run(reply, move |s| media::cues(s, &file, subtitle));
    }

    fn align(&self, request: AlignRequest, job: Job<Alignment>) {
        self.run_job(job, move |s, control| media::align(s, &request, control));
    }

    fn suggest_clip(&self, file: FileId, preset: ClipPreset, reply: Reply<String>) {
        self.run(reply, move |s| clips::suggest(s, &file, preset));
    }

    fn clip(&self, request: ClipRequest, job: Job<ClipResult>) {
        self.run_job(job, move |s, control| clips::export(s, &request, control));
    }

    fn jellyfin(&self, reply: Reply<JellyfinSettings>) {
        self.run(reply, |_| jellyfin::load());
    }

    fn save_jellyfin(&self, settings: JellyfinSettings, reply: Reply<()>) {
        self.run(reply, move |_| jellyfin::save(&settings));
    }

    fn test_jellyfin(&self, settings: JellyfinSettings, reply: Reply<String>) {
        self.run(reply, move |_| jellyfin::test(&settings));
    }

    fn refresh_jellyfin(&self, reply: Reply<()>) {
        self.run(reply, |_| jellyfin::refresh());
    }

    fn live_sessions(&self, lang: Lang, reply: Reply<Vec<LiveSession>>) {
        self.run(reply, move |s| jellyfin::live(s, lang));
    }

    fn cancel(&self, id: JobId) {
        if let Some(cancel) = lock(&self.0.jobs).get(&id) {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}
