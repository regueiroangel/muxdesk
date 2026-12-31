//! Plain data that crosses [`Backend`](crate::Backend). No paths, codec tables or files here:
//! ids are opaque and only the backend knows what they point at.

/// A video the backend knows. Opaque: compare it, send it back, never parse it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileId(pub String);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Lang {
    #[default]
    En,
    Es,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GroupBy {
    #[default]
    Series,
    Folder,
    Nothing,
}

/// What the interface remembers between runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub lang: Lang,
    pub theme: Theme,
    pub group_by: GroupBy,
    /// Device to judge against. `None`: the backend's default.
    pub profile: Option<String>,
    /// Opened again on start.
    pub last_folder: Option<String>,
}

/// What this backend can do besides the calls every backend has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// The system folder picker and dropped files give paths the backend can open.
    pub local_files: bool,
}

/// External programs, by what the person loses without them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tools {
    pub ffmpeg: bool,
    pub ffprobe: bool,
    pub mkvmerge: bool,
    pub alass: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Ffmpeg,
    Ffprobe,
    Mkvmerge,
    Alass,
}

/// A device to judge videos against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub description: String,
    /// Added by the person, so it can be removed.
    pub custom: bool,
}

/// One folder of the in-app folder browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirListing {
    pub path: String,
    pub parent: Option<String>,
    /// Name and path of each subfolder.
    pub folders: Vec<(String, String)>,
    pub videos: usize,
}

// Library ---------------------------------------------------------------------------------------

/// Ordered from best to worst for the person watching. `Unverified` is last: it means "look".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Status {
    Direct,
    Light,
    Transcode,
    Unverified,
}

impl Status {
    pub const ALL: [Status; 4] = [
        Status::Direct,
        Status::Light,
        Status::Transcode,
        Status::Unverified,
    ];
}

/// The layer of a video file a reason is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Layer {
    Container,
    Video,
    Audio,
    Subtitles,
}

/// Mirrors `muxdesk_core::ReasonCode`, plus `Unreadable`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReasonCode {
    ContainerNotSupported,
    VideoCodecNotSupported,
    VideoBitDepthNotSupported,
    VideoChromaNotSupported,
    VideoRangeNotSupported,
    VideoResolutionNotSupported,
    VideoFramerateNotSupported,
    BitrateExceedsLimit,
    VideoDetailsUnknown,
    NoVideoTrack,
    AudioCodecNotSupported,
    AudioChannelsNotSupported,
    BitmapSubtitleActive,
    BitmapSubtitleOptional,
    SubtitleCodecNotSupported,
    StyledSubtitleActive,
    Unreadable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reason {
    pub code: ReasonCode,
    pub layer: Layer,
    pub severity: Status,
    /// What the device cannot take, as people name it: "DTS 5.1", "HEVC 10-bit", "42 Mbps".
    pub subject: String,
    /// The whole explanation, in the language asked for.
    pub detail: String,
}

/// Whether muxdesk can do something about a verdict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fix {
    NotNeeded,
    /// A plan exists. It still has to be shown before anything is written.
    Possible,
    Impossible(NoFix),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoFix {
    /// Only re-encoding the picture would help, and muxdesk never does that to a library.
    VideoItself,
    Unreadable,
    /// The file does not say enough to know.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub status: Status,
    /// Worst first. The first one is the "Why" the table shows.
    pub reasons: Vec<Reason>,
    pub fix: Fix,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Episode {
    pub series: String,
    pub season: u32,
    pub number: u32,
    /// What the name says after the episode, "" when nothing.
    pub title: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VideoTrack {
    pub codec: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub bit_depth: Option<u8>,
    pub hdr: bool,
    /// Frames per second.
    pub fps: Option<f32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioTrack {
    pub index: u32,
    pub codec: String,
    /// "5.1", "2.0". Empty when unknown.
    pub channels: String,
    /// ISO 639-2 code: "eng", "spa". "und" when the file does not say.
    pub language: String,
    pub title: Option<String>,
    pub is_default: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubtitleTrack {
    pub index: u32,
    pub codec: String,
    pub language: String,
    pub title: Option<String>,
    pub is_default: bool,
    pub forced: bool,
    pub image_based: bool,
    /// Name of the file next to the video, when it is not inside it.
    pub separate_file: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MediaFile {
    pub id: FileId,
    pub name: String,
    /// Folder inside the library, "" for its root.
    pub folder: String,
    pub episode: Option<Episode>,
    pub container: String,
    pub duration_ms: Option<u64>,
    pub size_bytes: u64,
    pub video: Option<VideoTrack>,
    pub audio: Vec<AudioTrack>,
    pub subtitles: Vec<SubtitleTrack>,
    /// Names of the fonts, covers and other files inside.
    pub attachments: Vec<String>,
    pub verdict: Verdict,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Library {
    /// The folder, as the person would write it.
    pub folder: String,
    pub files: Vec<MediaFile>,
    /// The video to select: the one that was opened, when a video was opened.
    pub opened: Option<FileId>,
}

// Requests ---------------------------------------------------------------------------------------

/// Who is watching and in which language to explain it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub profile: Option<String>,
    pub lang: Lang,
}

/// Something that changes files. It only ever produces a [`Plan`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanRequest {
    /// Make these videos play directly on the device.
    Fix { files: Vec<FileId>, ask: Ask },
    /// Keep the tracks a rule asks for.
    Clean {
        files: Vec<FileId>,
        rule: Box<Rule>,
        lang: Lang,
    },
    /// Move a subtitle in time.
    Offset {
        file: FileId,
        subtitle: u32,
        offset_ms: i64,
        lang: Lang,
    },
}

/// Names a plan the backend made. Only a backend can make one, inside a [`Plan`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PlanId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub id: PlanId,
    /// Files with something to change.
    pub files: Vec<FilePlan>,
    /// Files looked at that stay as they are.
    pub unchanged: usize,
    /// Free space needed while it runs.
    pub space_needed: u64,
    /// A program the plan needs and is missing: nothing can be applied until it is there.
    pub missing_tool: Option<Tool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilePlan {
    pub file: FileId,
    pub name: String,
    pub changes: Vec<Change>,
    pub warnings: Vec<String>,
    /// Verdict once applied, when the plan is a fix.
    pub after: Option<Status>,
    /// What a fix still cannot solve, in words for a person.
    pub limits: Vec<String>,
    /// Name of the new file, when the change gives it another name.
    pub output_name: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Keep,
    Add,
    Remove,
    Modify,
    Reorder,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub kind: ChangeKind,
    pub layer: Layer,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ApplyOptions {
    pub keep_backup: bool,
    /// Files written at the same time, 1 to 4.
    pub parallel: usize,
}

/// Names one finished run, to undo it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RunId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplyReport {
    pub run: RunId,
    pub files: Vec<FileOutcome>,
    /// Backups exist, so [`Backend::undo`](crate::Backend::undo) can work.
    pub can_undo: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Skipped,
    Cancelled,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileOutcome {
    pub file: FileId,
    pub name: String,
    pub outcome: Outcome,
    /// One sentence for a person, when it failed or was skipped.
    pub message: Option<String>,
    /// Everything the tool printed, for "View log".
    pub log: String,
    /// Where the result is, when there is one: another name when it moved to MP4.
    pub output_path: Option<String>,
}

/// What to do with tracks. Mirrors `muxdesk_core::BatchRule`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rule {
    pub name: String,
    pub keep_audio: Vec<String>,
    pub keep_subtitles: Vec<String>,
    pub audio_order: Vec<String>,
    pub subtitle_order: Vec<String>,
    pub default_audio: Option<String>,
    pub default_subtitle: Option<String>,
    pub single_default: bool,
    pub drop_image_subtitles: bool,
    /// From, to.
    pub rename_languages: Vec<(String, String)>,
    pub embed_separate_subtitles: bool,
    pub separate_subtitle_language: Option<String>,
    /// The file this rule was read from, for the options the form does not show. Opaque: keep it
    /// when the form changes.
    pub other_options: Option<String>,
}

// Backups ----------------------------------------------------------------------------------------

/// Names one backup. Opaque, like [`FileId`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BackupId(pub String);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backup {
    pub id: BackupId,
    /// Name of the video it brings back.
    pub name: String,
    pub size_bytes: u64,
    /// Seconds since 1970.
    pub made_at: Option<u64>,
    /// Newest for its video, so restoring it is possible.
    pub restorable: bool,
}

/// Result of a call over several backups.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackupReport {
    pub done: usize,
    pub freed_bytes: u64,
    /// Name and reason.
    pub failed: Vec<(String, String)>,
}

// Preview, sync and clips -------------------------------------------------------------------------

/// Straight-alpha RGBA, top row first.
#[derive(Clone, PartialEq, Eq)]
pub struct Frame {
    pub at_ms: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Sound for the interface to play, or nothing when the backend already plays it.
#[derive(Clone, PartialEq, Eq)]
pub enum Sound {
    PlayingElsewhere,
    Wav(Vec<u8>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Waveform {
    pub points_per_second: u32,
    /// 0 to 1.
    pub peaks: Vec<f32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cue {
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AlignRequest {
    pub file: FileId,
    pub audio: u32,
    pub subtitle: u32,
    pub lang: Lang,
}

/// An offset the backend proposes. Nothing is written until the person saves it.
#[derive(Clone, Debug, PartialEq)]
pub struct Alignment {
    pub offset_ms: i64,
    /// 0 to 1.
    pub confidence: f32,
    pub method: String,
    pub notes: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipPreset {
    /// Same quality, cuts on key frames.
    Copy,
    /// At most 10 MB.
    Discord,
    /// 9:16.
    Vertical,
    /// H.264 for old devices.
    Compatible,
}

/// Writes a new file. It never touches the video it cuts from, so it needs no plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipRequest {
    pub file: FileId,
    pub start_ms: u64,
    pub end_ms: u64,
    pub preset: ClipPreset,
    /// `None`: the default track.
    pub audio: Option<u32>,
    /// Where to write it. Ask [`Backend::suggest_clip`](crate::Backend::suggest_clip) first.
    pub output: String,
    pub lang: Lang,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipResult {
    pub output: String,
    pub size_bytes: u64,
    pub duration_ms: u64,
    pub log: String,
}

// Jellyfin ----------------------------------------------------------------------------------------

#[derive(Clone, Default, PartialEq, Eq)]
pub struct JellyfinSettings {
    /// Refresh the library after changes.
    pub refresh_after_changes: bool,
    pub url: String,
    pub api_key: String,
    pub library_id: String,
}

/// The key is an administrator key: its `Debug` says whether there is one, never what it is.
impl std::fmt::Debug for JellyfinSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JellyfinSettings")
            .field("refresh_after_changes", &self.refresh_after_changes)
            .field("url", &self.url)
            .field(
                "api_key",
                &if self.api_key.is_empty() {
                    ""
                } else {
                    "[redacted]"
                },
            )
            .field("library_id", &self.library_id)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayMethod {
    Direct,
    Light,
    Transcode,
}

/// Someone is watching this right now, as Jellyfin tells it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveSession {
    /// `None` when the video is not in the open folder.
    pub file: Option<FileId>,
    pub title: String,
    pub device: String,
    pub method: PlayMethod,
    /// Jellyfin's own reasons, already in the language asked for.
    pub reasons: Vec<String>,
}

// Jobs --------------------------------------------------------------------------------------------

/// Names a long job. The interface makes it, so an answer can be matched before the call returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct JobId(pub u64);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub done: usize,
    /// `None` while the backend is still counting.
    pub total: Option<usize>,
    /// Progress of the current item, 0 to 1.
    pub fraction: Option<f32>,
    /// What it is working on: a file name.
    pub item: String,
}
