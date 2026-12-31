//! The one door between the interface and everything else.
//!
//! The interface never opens a file, runs a program or makes a request. It calls [`Backend`], which
//! the desktop app implements over `muxdesk-core` and the web app will implement over HTTP.
//!
//! Three rules hold for every method:
//!
//! - It returns at once. The answer goes to a [`Reply`], from any thread.
//! - Work that can take more than a second takes a [`Job`]: it has an id, reports progress and
//!   stops on [`Backend::cancel`] with [`ErrorKind::Cancelled`].
//! - Nothing changes a video except [`Backend::apply`], and that takes the id of a [`Plan`] the
//!   person has seen.

use crate::model::*;

pub type Result<T> = std::result::Result<T, Error>;

/// Takes one answer, from any thread.
pub type Reply<T> = Box<dyn FnOnce(Result<T>) + Send>;

/// Takes progress, from any thread. Each call draws a frame: ten a second is plenty.
pub type OnProgress = Box<dyn Fn(Progress) + Send + Sync>;

/// The interface's end of a long job.
pub struct Job<T> {
    pub id: JobId,
    pub progress: OnProgress,
    pub done: Reply<T>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// The backend does not have this yet.
    NotAvailableYet,
    Cancelled,
    /// The file or folder is not there.
    NotFound,
    /// The system does not let muxdesk read or write it.
    NotAllowed,
    /// It is there, but it makes no sense as what it should be.
    Unreadable,
    MissingTool(Tool),
    /// Another job is writing files.
    Busy,
    /// The files changed after the plan was made. Make it again.
    PlanOutdated,
    NoSpace,
    /// The server does not answer.
    Unreachable,
    /// The server answers, but does not accept the key.
    WrongKey,
    Other,
}

/// What went wrong. The interface writes the sentence from `kind`, in the person's language;
/// `detail` is technical and shows on request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    pub detail: String,
}

impl Error {
    pub fn new(kind: ErrorKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }
}

impl From<ErrorKind> for Error {
    fn from(kind: ErrorKind) -> Self {
        Self::new(kind, "")
    }
}

pub trait Backend {
    fn capabilities(&self) -> Capabilities;

    // Settings and setup.
    fn save_settings(&self, settings: Settings, reply: Reply<()>);
    fn tools(&self, reply: Reply<Tools>);
    /// Folders the backend can open, starting at `path` or at its root.
    fn list_dir(&self, path: Option<String>, reply: Reply<DirListing>);
    fn profiles(&self, lang: Lang, reply: Reply<Vec<Profile>>);
    /// Adds a device from the text of a TOML or JSON file.
    fn add_profile(&self, text: String, reply: Reply<Profile>);
    /// Removes a device the person added, by its id.
    fn remove_profile(&self, id: String, reply: Reply<()>);
    /// Reads a rule from the text of a TOML file.
    fn read_rule(&self, text: String, reply: Reply<Rule>);
    /// Writes a rule as the text of a TOML file.
    fn write_rule(&self, rule: Rule, reply: Reply<String>);

    // Library.
    /// Reads every video in `path`, which may also be one video: its folder opens then.
    fn scan(&self, path: String, ask: Ask, job: Job<Library>);
    /// Judges the open library again, for another device or language. Answers in file order.
    fn evaluate(&self, ask: Ask, reply: Reply<Vec<(FileId, Verdict)>>);

    // Changes: always plan, show, apply.
    fn plan(&self, request: PlanRequest, reply: Reply<Plan>);
    fn apply(&self, plan: PlanId, options: ApplyOptions, job: Job<ApplyReport>);
    /// Puts back what `run` changed, from its backups.
    fn undo(&self, run: RunId, reply: Reply<BackupReport>);

    // Backups of the open library.
    fn backups(&self, reply: Reply<Vec<Backup>>);
    fn restore_backups(&self, ids: Vec<BackupId>, reply: Reply<BackupReport>);
    fn delete_backups(&self, ids: Vec<BackupId>, reply: Reply<BackupReport>);

    // Watching, listening, moving subtitles, cutting.
    /// The picture at `at_ms`, at most `max_width` wide.
    fn frame(&self, file: FileId, at_ms: u64, max_width: u32, reply: Reply<Frame>);
    fn listen(&self, file: FileId, audio: u32, at_ms: u64, reply: Reply<Sound>);
    fn waveform(&self, file: FileId, audio: u32, job: Job<Waveform>);
    fn cues(&self, file: FileId, subtitle: u32, reply: Reply<Vec<Cue>>);
    fn align(&self, request: AlignRequest, job: Job<Alignment>);
    /// A free name for a clip of `file`.
    fn suggest_clip(&self, file: FileId, preset: ClipPreset, reply: Reply<String>);
    fn clip(&self, request: ClipRequest, job: Job<ClipResult>);

    // Jellyfin.
    fn jellyfin(&self, reply: Reply<JellyfinSettings>);
    fn save_jellyfin(&self, settings: JellyfinSettings, reply: Reply<()>);
    /// Answers with the server's name.
    fn test_jellyfin(&self, settings: JellyfinSettings, reply: Reply<String>);
    fn refresh_jellyfin(&self, reply: Reply<()>);
    fn live_sessions(&self, lang: Lang, reply: Reply<Vec<LiveSession>>);

    /// Stops a job. Does nothing when it already ended.
    fn cancel(&self, id: JobId);
}
