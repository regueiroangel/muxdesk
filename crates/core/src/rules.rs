use crate::model::{
    ContainerKind, MediaFile, format_channels, is_bitmap_subtitle_codec, language_name,
    normalize_language,
};
use crate::{tr, ts};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioTarget {
    Aac,
    Ac3,
}

impl AudioTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Aac => "aac",
            Self::Ac3 => "ac3",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Aac => "AAC",
            Self::Ac3 => "AC3",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchRule {
    #[serde(default = "default_rule_name")]
    pub name: String,
    #[serde(default)]
    pub description: String,

    /// Audio languages (ISO 639-2) to keep when `drop_unmatched_audio` is true.
    #[serde(default)]
    pub keep_audio_languages: Vec<String>,
    /// Subtitle languages (ISO 639-2) to keep when `drop_unmatched_subtitles` is true.
    #[serde(default)]
    pub keep_subtitle_languages: Vec<String>,
    /// Audio languages (ISO 639-2) to remove, whatever the keep list says.
    #[serde(default)]
    pub remove_audio_languages: Vec<String>,
    /// Subtitle languages (ISO 639-2) to remove, whatever the keep list says.
    #[serde(default)]
    pub remove_subtitle_languages: Vec<String>,

    #[serde(default)]
    pub drop_unmatched_audio: bool,
    #[serde(default)]
    pub drop_unmatched_subtitles: bool,
    /// Optionally remove bitmap subtitles (PGS/VobSub/DVBSub) that cause CPU burn-in.
    #[serde(default)]
    pub drop_bitmap_subtitles: bool,
    /// Safety guard: refuse to drop all audio tracks unless explicitly enabled.
    #[serde(default)]
    pub allow_drop_all_audio: bool,

    /// Language remapping applied BEFORE filtering and ordering (e.g. `und` -> `glg`).
    #[serde(default)]
    pub remap_languages: BTreeMap<String, String>,

    #[serde(default)]
    pub preferred_audio_order: Vec<String>,
    #[serde(default)]
    pub preferred_subtitle_order: Vec<String>,

    #[serde(default)]
    pub default_audio_language: Option<String>,
    #[serde(default)]
    pub default_subtitle_language: Option<String>,
    #[serde(default)]
    pub forced_subtitle_language: Option<String>,

    #[serde(default = "default_true")]
    pub clear_other_defaults: bool,

    /// Optional track title overrides keyed by normalized ISO 639-2 language.
    #[serde(default)]
    pub audio_titles: BTreeMap<String, String>,
    #[serde(default)]
    pub subtitle_titles: BTreeMap<String, String>,

    /// Pair and mux external `.srt`/`.ass`/`.vtt` subtitles matched to the video.
    #[serde(default)]
    pub attach_external_subtitles: bool,
    /// Fallback language when an external subtitle filename doesn't specify one.
    #[serde(default = "default_und")]
    pub external_subtitle_default_language: String,

    /// Keep a `.bak` backup alongside the original file before replacing.
    #[serde(default = "default_true")]
    pub keep_backup: bool,

    /// Add a compatible AAC/AC3 copy of the default (or first) audio track when it
    /// cannot be played directly (TrueHD, MLP, DTS).
    #[serde(default)]
    pub add_compatible_audio: Option<AudioTarget>,
    /// Maximum channels for the compatible track (None = 6).
    #[serde(default)]
    pub compatible_audio_max_channels: Option<u8>,
}

fn default_rule_name() -> String {
    ts!("Regla personalizada", "Custom rule").to_string()
}

fn default_true() -> bool {
    true
}

fn default_und() -> String {
    "und".to_string()
}

/// The default rule changes nothing: every edit is an explicit choice.
impl Default for BatchRule {
    fn default() -> Self {
        Self {
            name: default_rule_name(),
            description: String::new(),
            keep_audio_languages: Vec::new(),
            keep_subtitle_languages: Vec::new(),
            remove_audio_languages: Vec::new(),
            remove_subtitle_languages: Vec::new(),
            drop_unmatched_audio: false,
            drop_unmatched_subtitles: false,
            drop_bitmap_subtitles: false,
            allow_drop_all_audio: false,
            remap_languages: BTreeMap::new(),
            preferred_audio_order: Vec::new(),
            preferred_subtitle_order: Vec::new(),
            default_audio_language: None,
            default_subtitle_language: None,
            forced_subtitle_language: None,
            clear_other_defaults: true,
            audio_titles: BTreeMap::new(),
            subtitle_titles: BTreeMap::new(),
            attach_external_subtitles: false,
            external_subtitle_default_language: default_und(),
            keep_backup: true,
            add_compatible_audio: None,
            compatible_audio_max_channels: None,
        }
    }
}

impl BatchRule {
    pub fn load_from_file(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("cannot read rule {}: {e}", path.display()))?;
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext == "json" {
            serde_json::from_str(&raw).map_err(|e| format!("invalid rule JSON: {e}"))
        } else {
            toml::from_str(&raw).map_err(|e| format!("invalid rule TOML: {e}"))
        }
    }

    pub fn to_toml_pretty(&self) -> Result<String, String> {
        toml::to_string_pretty(self).map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackKind {
    Video,
    Audio,
    Subtitle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackAction {
    Keep,
    Modify,
    Drop,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedTrack {
    pub kind: TrackKind,
    /// Original 0-based stream index within its type (matches ffmpeg `0:a:{stream_index}`).
    pub orig_stream_index: u32,
    /// Original 0-based container track index (matches mkvmerge track ID).
    pub orig_track_index: u32,
    pub codec: String,
    pub action: TrackAction,
    pub orig_language: String,
    pub new_language: String,
    pub orig_title: Option<String>,
    pub new_title: Option<String>,
    pub orig_default: bool,
    pub new_default: bool,
    pub orig_forced: bool,
    pub new_forced: bool,
    #[serde(default)]
    pub commentary: bool,
    #[serde(default)]
    pub hearing_impaired: bool,
    #[serde(default)]
    pub visual_impaired: bool,
    #[serde(default)]
    pub original: bool,
    #[serde(default)]
    pub dub: bool,
    pub output_order: Option<usize>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedAudioConversion {
    /// 0-based index among the source's audio streams.
    pub source_stream_index: u32,
    pub source_codec: String,
    pub target: AudioTarget,
    pub channels: u8,
    pub bitrate_kbps: u32,
    pub language: String,
    pub title: Option<String>,
    pub default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedExternalSub {
    pub path: PathBuf,
    pub file_name: String,
    pub format: String,
    pub language: String,
    pub title: Option<String>,
    pub default: bool,
    pub forced: bool,
    pub match_reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiffKind {
    Keep,
    Add,
    Remove,
    Modify,
    Reorder,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilePlan {
    pub source_path: PathBuf,
    pub file_name: String,
    pub container: ContainerKind,
    /// Container of the new file; `None` keeps the one of the source.
    #[serde(default)]
    pub target_container: Option<ContainerKind>,
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub source_size_bytes: u64,
    #[serde(default)]
    pub source_mtime_secs: i64,
    #[serde(default)]
    pub source_mtime_nanos: u64,
    #[serde(default)]
    pub chapter_count: Option<u32>,
    #[serde(default)]
    pub attachment_count: Option<u32>,
    pub has_changes: bool,
    pub video_ops: Vec<PlannedTrack>,
    pub audio_ops: Vec<PlannedTrack>,
    #[serde(default)]
    pub audio_to_add: Vec<PlannedAudioConversion>,
    pub subtitle_ops: Vec<PlannedTrack>,
    pub external_subs_to_add: Vec<PlannedExternalSub>,
    pub diff_lines: Vec<DiffLine>,
    pub warnings: Vec<String>,
}

impl FilePlan {
    /// Where the result ends up: the source itself, or its name with the extension of
    /// the new container.
    pub fn output_path(&self) -> PathBuf {
        match &self.target_container {
            Some(target) if *target != self.container => {
                self.source_path.with_extension(target.as_str())
            }
            _ => self.source_path.clone(),
        }
    }

    /// Container of the file this plan writes.
    pub(crate) fn output_container(&self) -> &ContainerKind {
        self.target_container.as_ref().unwrap_or(&self.container)
    }

    pub fn kept_audio_ordered(&self) -> Vec<&PlannedTrack> {
        let mut v: Vec<_> = self
            .audio_ops
            .iter()
            .filter(|t| t.action != TrackAction::Drop)
            .collect();
        v.sort_by_key(|t| t.output_order.unwrap_or(usize::MAX));
        v
    }

    pub fn kept_subtitles_ordered(&self) -> Vec<&PlannedTrack> {
        let mut v: Vec<_> = self
            .subtitle_ops
            .iter()
            .filter(|t| t.action != TrackAction::Drop)
            .collect();
        v.sort_by_key(|t| t.output_order.unwrap_or(usize::MAX));
        v
    }
}

/// Build a converted compatible audio track (AAC/AC3) from an existing kept audio track,
/// record it on the plan and note the addition in the diff.
pub fn add_audio_conversion(
    plan: &mut FilePlan,
    media: &MediaFile,
    source_stream_index: u32,
    target: AudioTarget,
    max_channels: u8,
    make_default: bool,
) -> Result<(), String> {
    if plan.container == ContainerKind::WebM || media.container == ContainerKind::WebM {
        return Err(ts!(
            "WebM no admite audio AAC ni AC3.",
            "WebM cannot hold AAC or AC3 audio."
        )
        .to_string());
    }
    let Some(source_media) = media
        .audio_tracks
        .iter()
        .find(|a| a.stream_index == source_stream_index)
    else {
        return Err(tr!(
            "La pista de audio {source_stream_index} no existe en el archivo.",
            "Audio track {source_stream_index} does not exist in the file."
        ));
    };
    let Some(planned_source) = plan
        .audio_ops
        .iter()
        .find(|t| t.orig_stream_index == source_stream_index)
    else {
        return Err(tr!(
            "La pista de audio {source_stream_index} no existe en el plan.",
            "Audio track {source_stream_index} does not exist in the plan."
        ));
    };
    if planned_source.action == TrackAction::Drop {
        return Err(tr!(
            "La pista de audio {source_stream_index} se elimina en este plan; no se puede convertir.",
            "Audio track {source_stream_index} is dropped by this plan; it cannot be converted."
        ));
    }

    let limit = max_channels.max(1);
    let mut channels = source_media.channels.unwrap_or(2).max(1).min(limit);
    if target == AudioTarget::Ac3 {
        channels = channels.min(6);
    }
    let bitrate_kbps = match target {
        AudioTarget::Ac3 => {
            if channels <= 2 {
                192
            } else {
                640
            }
        }
        AudioTarget::Aac => {
            if channels <= 2 {
                192
            } else if channels <= 6 {
                384
            } else {
                512
            }
        }
    };
    let language = planned_source.new_language.clone();
    let title = format!(
        "{} {} ({})",
        target.display_name(),
        format_channels(channels),
        ts!("compatible", "compatible")
    );
    let conversion = PlannedAudioConversion {
        source_stream_index,
        source_codec: planned_source.codec.clone(),
        target,
        channels,
        bitrate_kbps,
        language: language.clone(),
        title: Some(title),
        default: make_default,
    };

    if make_default {
        for t in &mut plan.audio_ops {
            if t.action != TrackAction::Drop {
                t.new_default = false;
            }
        }
    }
    plan.audio_to_add.push(conversion);
    plan.has_changes = true;
    plan.diff_lines.push(DiffLine {
        kind: DiffKind::Add,
        text: tr!(
            "Añadir audio {} {} ({} kbps, {})",
            "Add {} {} audio ({} kbps, {})",
            target.display_name(),
            format_channels(channels),
            bitrate_kbps,
            language_name(&language)
        ),
    });
    Ok(())
}

/// Side data of a video stream that ffmpeg also writes to MP4. Anything else, such as
/// the Dolby Vision configuration, is dropped or needs `-strict`.
const MP4_SIDE_DATA: &[&str] = &[
    "CPB properties",
    "Content light level metadata",
    "Mastering display metadata",
];

/// Text tags of the file that ffmpeg writes to MP4 and reads back unchanged.
pub(crate) const MP4_TAGS: &[&str] = &[
    "title",
    "artist",
    "album_artist",
    "composer",
    "album",
    "date",
    "comment",
    "genre",
    "copyright",
    "description",
    "synopsis",
    "show",
    "episode_id",
    "network",
    "lyrics",
    "grouping",
    "keywords",
];

/// Tags muxers write about their own work, or that are handled as track fields.
const MUXER_TAGS: &[&str] = &[
    "encoder",
    "creation_time",
    "duration",
    "bps",
    "number_of_frames",
    "number_of_bytes",
    "source_id",
    "_statistics_writing_app",
    "_statistics_writing_date_utc",
    "_statistics_tags",
    "language",
    "title",
    "handler_name",
    "vendor_id",
    "major_brand",
    "minor_version",
    "compatible_brands",
];

/// What `ffprobe` tells about a file beyond `MediaFile`: side data, tags, chapters and
/// every disposition.
pub(crate) struct Probe(Value);

impl Probe {
    pub(crate) fn read(ffprobe: &Path, file: &Path) -> Result<Self, String> {
        let failed = |detail: String| {
            tr!(
                "ffprobe no pudo leer {}: {detail}",
                "ffprobe could not read {}: {detail}",
                file.display()
            )
        };
        let output = crate::tools::command(ffprobe)
            .args(["-v", "error", "-print_format", "json"])
            .args(["-show_format", "-show_streams", "-show_chapters"])
            .arg(file)
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| failed(e.to_string()))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(failed(stderr.lines().last().unwrap_or("").to_string()));
        }
        serde_json::from_slice(&output.stdout)
            .map(Self)
            .map_err(|e| failed(e.to_string()))
    }

    pub(crate) fn format(&self) -> &Value {
        &self.0["format"]
    }

    pub(crate) fn all_streams(&self) -> &[Value] {
        self.0["streams"].as_array().map_or(&[], Vec::as_slice)
    }

    /// Streams of one kind in file order, without cover art, like `MediaFile` counts them.
    pub(crate) fn streams(&self, kind: &str) -> Vec<&Value> {
        self.all_streams()
            .iter()
            .filter(|s| s["codec_type"] == kind && !has_disposition(s, "attached_pic"))
            .collect()
    }

    /// Attachments, cover art included.
    pub(crate) fn attachment_count(&self) -> usize {
        self.all_streams()
            .iter()
            .filter(|s| s["codec_type"] == "attachment" || has_disposition(s, "attached_pic"))
            .count()
    }

    /// Start in seconds and title of every chapter.
    pub(crate) fn chapters(&self) -> Vec<(f64, &str)> {
        let chapters = self.0["chapters"].as_array().map_or(&[][..], Vec::as_slice);
        chapters
            .iter()
            .map(|c| {
                let start = c["start_time"].as_str().and_then(|s| s.parse().ok());
                (start.unwrap_or(0.0), tag(c, "title").unwrap_or(""))
            })
            .collect()
    }
}

pub(crate) fn has_disposition(stream: &Value, name: &str) -> bool {
    stream["disposition"][name].as_i64().unwrap_or(0) != 0
}

/// Matroska writes tag names in capitals and MP4 does not.
pub(crate) fn tag<'a>(item: &'a Value, name: &str) -> Option<&'a str> {
    item["tags"]
        .as_object()?
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .and_then(|(_, value)| value.as_str())
        .filter(|value| !value.is_empty())
}

pub(crate) fn side_data(stream: &Value) -> Vec<&str> {
    stream["side_data_list"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["side_data_type"].as_str())
        .collect()
}

fn lost_tags(item: &Value, kept: &[&str]) -> Vec<String> {
    let known = |key: &str| {
        let key = key.to_ascii_lowercase();
        // mkvmerge appends the language: `BPS-eng`.
        let base = key.split('-').next().unwrap_or(&key);
        kept.contains(&key.as_str()) || MUXER_TAGS.contains(&base)
    };
    item["tags"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(key, _)| key)
        .filter(|key| !known(key))
        .cloned()
        .collect()
}

/// Every reason why moving this plan to MP4 would lose or break something, in the
/// language of the interface. Empty means it is safe.
///
/// Only the tracks the plan keeps count. Besides `media` it looks at the disk: the
/// target must be free, and `ffprobe` reads what `MediaFile` does not hold. That spawns
/// a process, so do not call it from a drawing loop.
pub fn mp4_blockers(plan: &FilePlan, media: &MediaFile) -> Vec<String> {
    review_mp4(plan, media).0
}

pub(crate) fn refuse_if_blocked(blockers: &[String]) -> Result<(), String> {
    if blockers.is_empty() {
        return Ok(());
    }
    Err(tr!(
        "No se puede pasar a MP4 sin perder datos: {}",
        "Cannot move to MP4 without losing data: {}",
        blockers.join("; ")
    ))
}

/// The blockers of a move to MP4 and the smaller losses to warn about.
fn review_mp4(plan: &FilePlan, media: &MediaFile) -> (Vec<String>, Vec<String>) {
    let mut blockers = Vec::new();
    let mut warnings = Vec::new();
    if plan.container == ContainerKind::Mp4 {
        blockers.push(ts!("el archivo ya es MP4", "the file is already MP4").to_string());
        return (blockers, warnings);
    }

    let target = plan.source_path.with_extension(ContainerKind::Mp4.as_str());
    // Also true for a broken link, which `exists` would miss.
    if fs::symlink_metadata(&target).is_ok() {
        blockers.push(tr!(
            "ya existe {}; no se sobrescribe",
            "{} already exists; it is not overwritten",
            target.display()
        ));
    }

    let kept_audio = plan.kept_audio_ordered();
    let kept_subs = plan.kept_subtitles_ordered();
    let subtitle = ts!("subtítulo", "subtitle");

    if plan.video_ops.is_empty() {
        blockers.push(
            ts!(
                "el archivo no tiene vídeo legible",
                "the file has no readable video"
            )
            .to_string(),
        );
    }
    for t in &plan.video_ops {
        let name = track_text(ts!("vídeo", "video"), t);
        let known_size = media.video_tracks.iter().any(|v| {
            v.stream_index == t.orig_stream_index && v.width > Some(0) && v.height > Some(0)
        });
        if !known_size {
            blockers.push(tr!(
                "{name}: no se pudo leer su resolución",
                "{name}: its resolution could not be read"
            ));
        }
        // MPEG-2, MPEG-4 ASP and VP9 are accepted by ffmpeg, but few players open them in
        // MP4, and VP9 keeps its transparency and HDR10+ outside the video data.
        if !matches!(t.codec.as_str(), "h264" | "hevc" | "av1") {
            blockers.push(tr!(
                "{name}: este códec de vídeo no se admite o casi no se reproduce en MP4",
                "{name}: this video codec is not supported in MP4 or hardly plays there"
            ));
        }
    }
    for t in &kept_audio {
        let name = track_text("audio", t);
        match t.codec.as_str() {
            "aac" | "ac3" | "eac3" | "mp3" | "opus" | "flac" => {}
            "dts" | "truehd" | "mlp" => blockers.push(tr!(
                "{name}: casi ningún reproductor abre este audio en MP4; quita la pista (puedes añadir antes una copia AAC o AC3) o quédate en MKV",
                "{name}: almost no player opens this audio in MP4; remove the track (you can add an AAC or AC3 copy first) or stay in MKV"
            )),
            _ => blockers.push(tr!(
                "{name}: este códec de audio no se admite o casi no se reproduce en MP4",
                "{name}: this audio codec is not supported in MP4 or hardly plays there"
            )),
        }
    }

    let internal = kept_subs
        .iter()
        .map(|t| (track_text(subtitle, t), t.codec.to_ascii_lowercase()));
    let external = plan
        .external_subs_to_add
        .iter()
        .map(|e| (format!("«{}»", e.file_name), e.format.to_ascii_lowercase()));
    for (name, codec) in internal.chain(external) {
        match codec.as_str() {
            "subrip" | "srt" | "webvtt" | "vtt" => {}
            "ass" | "ssa" => blockers.push(tr!(
                "{name}: MP4 perdería los estilos de los subtítulos ASS/SSA",
                "{name}: MP4 would lose the styles of ASS/SSA subtitles"
            )),
            image if is_bitmap_subtitle_codec(image) => blockers.push(tr!(
                "{name}: MP4 no admite subtítulos de imagen",
                "{name}: MP4 cannot hold image subtitles"
            )),
            _ => blockers.push(tr!(
                "{name}: este formato de subtítulo no se puede pasar a MP4",
                "{name}: this subtitle format cannot be moved to MP4"
            )),
        }
    }

    let kept = || {
        let internal = kept_audio.iter().chain(&kept_subs).copied();
        plan.video_ops.iter().chain(internal)
    };
    let languages = kept()
        .map(|t| &t.new_language)
        .chain(plan.audio_to_add.iter().map(|a| &a.language))
        .chain(plan.external_subs_to_add.iter().map(|e| &e.language));
    for language in languages {
        // MP4 stores exactly three letters; ffmpeg turns anything else into `und`.
        if language.len() != 3 || !language.bytes().all(|b| b.is_ascii_lowercase()) {
            blockers.push(tr!(
                "MP4 no puede guardar el idioma «{language}»",
                "MP4 cannot store the language “{language}”"
            ));
        }
    }

    let attachments = media
        .attachment_count
        .map(|count| count.max(media.attachments.len() as u32));
    match attachments {
        Some(0) => {}
        Some(count) => {
            let names: Vec<_> = media.attachments.iter().map(|a| a.name.as_str()).collect();
            blockers.push(tr!(
                "MP4 perdería {count} adjunto(s), como fuentes o carátulas: {}",
                "MP4 would lose {count} attachment(s), such as fonts or covers: {}",
                names.join(", ")
            ));
        }
        None => blockers.push(
            ts!(
                "no se sabe si el archivo tiene adjuntos, que MP4 perdería",
                "it is unknown whether the file has attachments, which MP4 would lose"
            )
            .to_string(),
        ),
    }
    if media.chapter_count.is_none() {
        blockers.push(
            ts!(
                "no se sabe cuántos capítulos tiene el archivo y no se podría comprobar que se conservan",
                "the number of chapters is unknown, so keeping them could not be checked"
            )
            .to_string(),
        );
    }

    // Losses that do not stop the change.
    let list = |tracks: Vec<String>| tracks.join(", ");
    let kind = |t: &PlannedTrack| match t.kind {
        TrackKind::Video => ts!("vídeo", "video"),
        TrackKind::Audio => "audio",
        TrackKind::Subtitle => subtitle,
    };
    let originals: Vec<_> = kept()
        .filter(|t| t.original)
        .map(|t| track_text(kind(t), t))
        .collect();
    if !originals.is_empty() {
        warnings.push(tr!(
            "MP4 no guarda la marca de idioma original: {}",
            "MP4 does not store the original language mark: {}",
            list(originals)
        ));
    }
    let is_disabled = |t: &PlannedTrack| {
        let index = t.orig_stream_index;
        match t.kind {
            TrackKind::Video => media
                .video_tracks
                .iter()
                .any(|m| m.stream_index == index && !m.flags.enabled),
            TrackKind::Audio => media
                .audio_tracks
                .iter()
                .any(|m| m.stream_index == index && !m.flags.enabled),
            TrackKind::Subtitle => media
                .subtitle_tracks
                .iter()
                .any(|m| m.stream_index == index && !m.flags.enabled),
        }
    };
    let disabled: Vec<_> = kept()
        .filter(|t| is_disabled(t))
        .map(|t| track_text(kind(t), t))
        .collect();
    if !disabled.is_empty() {
        warnings.push(tr!(
            "MP4 no guarda la marca de pista desactivada: {}",
            "MP4 does not store the disabled track mark: {}",
            list(disabled)
        ));
    }
    let any_default_audio =
        kept_audio.iter().any(|t| t.new_default) || plan.audio_to_add.iter().any(|a| a.default);
    if !any_default_audio && !(kept_audio.is_empty() && plan.audio_to_add.is_empty()) {
        warnings.push(
            ts!(
                "En MP4 siempre hay un audio por defecto: lo será el primero.",
                "MP4 always has a default audio track: it will be the first one."
            )
            .to_string(),
        );
    }
    let any_default_sub = kept_subs.iter().any(|t| t.new_default)
        || plan.external_subs_to_add.iter().any(|e| e.default);
    if !any_default_sub && !(kept_subs.is_empty() && plan.external_subs_to_add.is_empty()) {
        warnings.push(
            ts!(
                "En MP4 siempre hay un subtítulo por defecto: lo será el primero, y algunos reproductores lo mostrarán solo.",
                "MP4 always has a default subtitle: it will be the first one, and some players will show it on their own."
            )
            .to_string(),
        );
    }

    // A plan for a file that is not there cannot be applied, so nothing is left unchecked.
    if plan.source_path.exists() {
        let ffprobe = crate::tools::find_in_path("ffprobe").unwrap_or_else(|| "ffprobe".into());
        match Probe::read(&ffprobe, &plan.source_path) {
            Ok(probe) => review_mp4_probe(plan, media, &probe, &mut blockers, &mut warnings),
            Err(err) => blockers.push(tr!(
                "no se pudo comprobar qué perdería en MP4: {err}",
                "could not check what MP4 would lose: {err}"
            )),
        }
    }
    (blockers, warnings)
}

/// The part of the review that needs what only `ffprobe` tells.
fn review_mp4_probe(
    plan: &FilePlan,
    media: &MediaFile,
    probe: &Probe,
    blockers: &mut Vec<String>,
    warnings: &mut Vec<String>,
) {
    let video = probe.streams("video");
    let audio = probe.streams("audio");
    let subtitles = probe.streams("subtitle");
    let counts = [video.len(), audio.len(), subtitles.len()];
    let expected = [
        media.video_tracks.len(),
        media.audio_tracks.len(),
        media.subtitle_tracks.len(),
    ];
    let others = probe.all_streams().iter().any(|s| {
        !matches!(
            s["codec_type"].as_str(),
            Some("video" | "audio" | "subtitle" | "attachment")
        )
    });
    if counts != expected || others {
        blockers.push(
            ts!(
                "el archivo tiene pistas de datos o de un tipo desconocido, que MP4 perdería",
                "the file has data tracks or tracks of an unknown kind, which MP4 would lose"
            )
            .to_string(),
        );
    }
    if probe.attachment_count() > 0 && media.attachment_count == Some(0) {
        blockers.push(ts!("MP4 perdería la carátula", "MP4 would lose the cover art").to_string());
    }

    for t in &plan.video_ops {
        let Some(stream) = video.get(t.orig_stream_index as usize) else {
            continue;
        };
        let name = track_text(ts!("vídeo", "video"), t);
        if stream["pix_fmt"].as_str().is_none_or(|p| p == "unknown") {
            blockers.push(tr!(
                "{name}: el vídeo no se puede leer",
                "{name}: the video cannot be read"
            ));
        }
        let lost: Vec<_> = side_data(stream)
            .into_iter()
            .filter(|kind| !MP4_SIDE_DATA.contains(kind))
            .map(|kind| match kind {
                "DOVI configuration record" => "Dolby Vision",
                other => other,
            })
            .collect();
        if !lost.is_empty() {
            blockers.push(tr!(
                "{name}: MP4 perdería datos del vídeo: {}",
                "{name}: MP4 would lose video data: {}",
                lost.join(", ")
            ));
        }
    }

    let chapters = probe.chapters();
    if media
        .chapter_count
        .is_some_and(|count| count as usize != chapters.len())
    {
        blockers.push(
            ts!(
                "tiene capítulos anidados u ocultos, que MP4 perdería",
                "it has nested or hidden chapters, which MP4 would lose"
            )
            .to_string(),
        );
    }
    if chapters.first().is_some_and(|(start, _)| *start > 0.1) {
        warnings.push(
            ts!(
                "En MP4 el primer capítulo empieza siempre al principio del vídeo.",
                "In MP4 the first chapter always starts at the beginning of the video."
            )
            .to_string(),
        );
    }

    // `MediaFile` does not know every mark, and the plan writes only the ones it knows.
    let marks = |stream: &Value, t: &PlannedTrack| {
        let handled = |name: &str| match name {
            "comment" => t.commentary,
            "hearing_impaired" => t.hearing_impaired,
            "visual_impaired" => t.visual_impaired,
            "dub" => t.dub,
            "default" | "forced" | "original" | "attached_pic" => true,
            _ => false,
        };
        let all = stream["disposition"].as_object().into_iter().flatten();
        all.filter(|(name, _)| has_disposition(stream, name) && !handled(name))
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>()
    };
    let mut lost_marks = Vec::new();
    let mut lost = lost_tags(probe.format(), MP4_TAGS);
    let kept_audio = plan.kept_audio_ordered();
    let kept_subs = plan.kept_subtitles_ordered();
    let tracks = (plan.video_ops.iter().map(|t| (&video, t)))
        .chain(kept_audio.into_iter().map(|t| (&audio, t)))
        .chain(kept_subs.into_iter().map(|t| (&subtitles, t)));
    for (streams, t) in tracks {
        if let Some(stream) = streams.get(t.orig_stream_index as usize) {
            lost.extend(lost_tags(stream, &[]));
            lost_marks.extend(marks(stream, t));
        }
    }
    lost_marks.sort();
    lost_marks.dedup();
    if !lost_marks.is_empty() {
        warnings.push(tr!(
            "El MP4 no conservará estas marcas de pista: {}",
            "The MP4 will not keep these track marks: {}",
            lost_marks.join(", ")
        ));
    }
    lost.sort();
    lost.dedup();
    if !lost.is_empty() {
        warnings.push(tr!(
            "MP4 no guarda estas etiquetas: {}",
            "MP4 does not store these tags: {}",
            lost.join(", ")
        ));
    }
}

/// Make the plan write an MP4 next to the source instead of the same container, without
/// re-encoding the video. Fails with every blocker when something would be lost.
///
/// Call it last: the warnings describe the tracks the plan keeps at that moment.
/// `execute_plan` looks for blockers again, so a later change cannot slip through.
pub fn change_container_to_mp4(plan: &mut FilePlan, media: &MediaFile) -> Result<(), String> {
    let (blockers, warnings) = review_mp4(plan, media);
    refuse_if_blocked(&blockers)?;
    if plan.target_container == Some(ContainerKind::Mp4) {
        return Ok(());
    }
    if !plan.has_changes {
        let unchanged = ts!("Sin cambios.", "No changes.");
        plan.diff_lines.retain(|line| line.text != unchanged);
    }
    plan.target_container = Some(ContainerKind::Mp4);
    plan.has_changes = true;
    let output = plan.output_path();
    plan.diff_lines.push(DiffLine {
        kind: DiffKind::Modify,
        text: tr!(
            "Contenedor: {} → MP4 sin recodificar el vídeo («{}»)",
            "Container: {} → MP4 without re-encoding the video (“{}”)",
            plan.container.as_str().to_ascii_uppercase(),
            output.file_name().unwrap_or_default().to_string_lossy()
        ),
    });
    let subtitles = plan.kept_subtitles_ordered().len() + plan.external_subs_to_add.len();
    if subtitles > 0 {
        plan.diff_lines.push(DiffLine {
            kind: DiffKind::Modify,
            text: tr!(
                "{subtitles} subtítulo(s) de texto se convierten a mov_text, el formato de MP4: pueden perder colores y posición, y una línea que se solapa con la siguiente se corta antes",
                "{subtitles} text subtitle(s) are converted to mov_text, the MP4 format: they can lose colours and position, and a line that overlaps the next one ends earlier"
            ),
        });
    }
    for text in warnings {
        plan.warnings.push(text.clone());
        plan.diff_lines.push(DiffLine {
            kind: DiffKind::Warning,
            text,
        });
    }
    Ok(())
}

/// "audio 2 (Inglés, AAC)", numbered from 1 the way players show tracks. A
/// language change is spelled out next to it, so the old one is not repeated.
fn track_text(kind: &str, t: &PlannedTrack) -> String {
    let number = t.orig_stream_index + 1;
    let codec = t.codec.to_ascii_uppercase();
    if t.action != TrackAction::Drop && t.orig_language != t.new_language {
        format!("{kind} {number} ({codec})")
    } else {
        format!(
            "{kind} {number} ({}, {codec})",
            language_name(&t.orig_language)
        )
    }
}

fn default_text(is_default: bool) -> &'static str {
    if is_default {
        ts!(
            "pasa a ser la pista por defecto",
            "becomes the default track"
        )
    } else {
        ts!(
            "deja de ser la pista por defecto",
            "is no longer the default track"
        )
    }
}

/// Generate a deterministic DRY-RUN plan for a single media file.
pub fn plan_file(media: &MediaFile, rule: &BatchRule) -> FilePlan {
    let keep_audio: Vec<String> = rule
        .keep_audio_languages
        .iter()
        .map(|l| normalize_language(l))
        .collect();
    let keep_subs: Vec<String> = rule
        .keep_subtitle_languages
        .iter()
        .map(|l| normalize_language(l))
        .collect();
    let remove_audio: Vec<String> = rule
        .remove_audio_languages
        .iter()
        .map(|l| normalize_language(l))
        .collect();
    let remove_subs: Vec<String> = rule
        .remove_subtitle_languages
        .iter()
        .map(|l| normalize_language(l))
        .collect();
    let remap: BTreeMap<String, String> = rule
        .remap_languages
        .iter()
        .map(|(k, v)| (normalize_language(k), normalize_language(v)))
        .collect();
    let audio_order: Vec<String> = rule
        .preferred_audio_order
        .iter()
        .map(|l| normalize_language(l))
        .collect();
    let sub_order: Vec<String> = rule
        .preferred_subtitle_order
        .iter()
        .map(|l| normalize_language(l))
        .collect();
    let default_audio_lang = rule
        .default_audio_language
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(normalize_language);
    let default_sub_lang = rule
        .default_subtitle_language
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(normalize_language);
    let forced_sub_lang = rule
        .forced_subtitle_language
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(normalize_language);

    let audio_titles: BTreeMap<String, String> = rule
        .audio_titles
        .iter()
        .map(|(k, v)| (normalize_language(k), v.clone()))
        .collect();
    let subtitle_titles: BTreeMap<String, String> = rule
        .subtitle_titles
        .iter()
        .map(|(k, v)| (normalize_language(k), v.clone()))
        .collect();

    let mut warnings = Vec::new();
    let mut diff_lines = Vec::new();
    let mut has_changes = false;
    let mut audio_to_add: Vec<PlannedAudioConversion> = Vec::new();

    // 1. Video tracks are always stream-copied verbatim.
    let video_ops: Vec<PlannedTrack> = media
        .video_tracks
        .iter()
        .enumerate()
        .map(|(idx, v)| PlannedTrack {
            kind: TrackKind::Video,
            orig_stream_index: v.stream_index,
            orig_track_index: v.track_index,
            codec: v.codec.clone(),
            action: TrackAction::Keep,
            orig_language: v.language.clone(),
            new_language: v.language.clone(),
            orig_title: v.title.clone(),
            new_title: v.title.clone(),
            orig_default: v.flags.default,
            new_default: v.flags.default,
            orig_forced: v.flags.forced,
            new_forced: v.flags.forced,
            commentary: v.flags.commentary,
            hearing_impaired: v.flags.hearing_impaired,
            visual_impaired: v.flags.visual_impaired,
            original: v.flags.original,
            dub: v.flags.dub,
            output_order: Some(idx),
            reason: None,
        })
        .collect();

    // 2. Plan Audio tracks
    let mut audio_ops: Vec<PlannedTrack> = media
        .audio_tracks
        .iter()
        .map(|a| {
            let remapped = remap
                .get(&a.language)
                .cloned()
                .unwrap_or_else(|| a.language.clone());
            let should_drop = remove_audio.contains(&remapped)
                || (rule.drop_unmatched_audio
                    && !keep_audio.is_empty()
                    && !keep_audio.contains(&remapped));
            let new_title = audio_titles
                .get(&remapped)
                .cloned()
                .or_else(|| a.title.clone());
            PlannedTrack {
                kind: TrackKind::Audio,
                orig_stream_index: a.stream_index,
                orig_track_index: a.track_index,
                codec: a.codec.clone(),
                action: if should_drop {
                    TrackAction::Drop
                } else {
                    TrackAction::Keep
                },
                orig_language: a.language.clone(),
                new_language: remapped,
                orig_title: a.title.clone(),
                new_title,
                orig_default: a.flags.default,
                new_default: a.flags.default,
                orig_forced: a.flags.forced,
                new_forced: a.flags.forced,
                commentary: a.flags.commentary,
                hearing_impaired: a.flags.hearing_impaired,
                visual_impaired: a.flags.visual_impaired,
                original: a.flags.original,
                dub: a.flags.dub,
                output_order: None,
                reason: if should_drop {
                    Some(ts!("idioma no marcado", "language not selected").to_string())
                } else {
                    None
                },
            }
        })
        .collect();

    // Safety guard: never drop ALL audio tracks unless allow_drop_all_audio is true
    if !audio_ops.is_empty()
        && !rule.allow_drop_all_audio
        && audio_ops.iter().all(|t| t.action == TrackAction::Drop)
    {
        for t in &mut audio_ops {
            t.action = TrackAction::Keep;
            t.reason = Some(
                ts!(
                    "protegido: se conservan pistas para no dejar el vídeo sin audio",
                    "protected: tracks kept so the video is not left without audio"
                )
                .to_string(),
            );
        }
        let msg = ts!(
            "Se conservan todos los audios: esta regla dejaría el vídeo sin sonido.",
            "All audio tracks are kept: this rule would leave the video without sound."
        )
        .to_string();
        warnings.push(msg.clone());
        diff_lines.push(DiffLine {
            kind: DiffKind::Warning,
            text: msg,
        });
    }

    // Order kept audio tracks
    let mut kept_audio_indices: Vec<usize> = audio_ops
        .iter()
        .enumerate()
        .filter(|(_, t)| t.action != TrackAction::Drop)
        .map(|(i, _)| i)
        .collect();

    let orig_audio_seq = kept_audio_indices.clone();
    if !audio_order.is_empty() {
        kept_audio_indices.sort_by_key(|&i| {
            let lang = &audio_ops[i].new_language;
            (
                audio_order
                    .iter()
                    .position(|p| p == lang)
                    .unwrap_or(usize::MAX),
                i,
            )
        });
    }
    let audio_reordered = kept_audio_indices != orig_audio_seq;
    for (ord, &idx) in kept_audio_indices.iter().enumerate() {
        audio_ops[idx].output_order = Some(ord);
    }

    // Apply default audio flag
    if let Some(def_lang) = &default_audio_lang
        && let Some(&winner) = kept_audio_indices
            .iter()
            .find(|&&i| &audio_ops[i].new_language == def_lang)
    {
        for &i in &kept_audio_indices {
            if i == winner {
                audio_ops[i].new_default = true;
            } else if rule.clear_other_defaults {
                audio_ops[i].new_default = false;
            }
        }
    }

    // Optionally add a compatible converted audio track for TrueHD/MLP/DTS sources.
    if let Some(target) = rule.add_compatible_audio {
        let mut kept: Vec<usize> = audio_ops
            .iter()
            .enumerate()
            .filter(|(_, t)| t.action != TrackAction::Drop)
            .map(|(i, _)| i)
            .collect();
        kept.sort_by_key(|&i| audio_ops[i].output_order.unwrap_or(usize::MAX));
        let chosen = kept
            .iter()
            .copied()
            .find(|&i| audio_ops[i].new_default)
            .or_else(|| kept.first().copied());
        if let Some(chosen) = chosen {
            let codec = audio_ops[chosen].codec.to_ascii_lowercase();
            let convertible =
                matches!(codec.as_str(), "truehd" | "mlp") || codec.starts_with("dts");
            let limit = rule.compatible_audio_max_channels.unwrap_or(6).max(1);
            let lang = audio_ops[chosen].new_language.clone();
            let already_compatible = kept.iter().any(|&i| {
                let t = &audio_ops[i];
                let codec = t.codec.to_ascii_lowercase();
                let channels = media
                    .audio_tracks
                    .iter()
                    .find(|a| a.stream_index == t.orig_stream_index)
                    .and_then(|a| a.channels)
                    .unwrap_or(2);
                matches!(codec.as_str(), "aac" | "ac3" | "eac3")
                    && t.new_language == lang
                    && !t.commentary
                    && channels <= limit
            });
            if convertible && !already_compatible {
                let source_stream_index = audio_ops[chosen].orig_stream_index;
                let mut provisional = FilePlan {
                    source_path: media.path.clone(),
                    file_name: media.file_name.clone(),
                    container: media.container.clone(),
                    target_container: None,
                    duration_ms: media.duration_ms,
                    source_size_bytes: media.size_bytes,
                    source_mtime_secs: media.mtime_secs,
                    source_mtime_nanos: 0,
                    chapter_count: media.chapter_count,
                    attachment_count: media.attachment_count,
                    has_changes,
                    video_ops: Vec::new(),
                    audio_ops: std::mem::take(&mut audio_ops),
                    audio_to_add: Vec::new(),
                    subtitle_ops: Vec::new(),
                    external_subs_to_add: Vec::new(),
                    diff_lines: Vec::new(),
                    warnings: Vec::new(),
                };
                let result = add_audio_conversion(
                    &mut provisional,
                    media,
                    source_stream_index,
                    target,
                    limit,
                    true,
                );
                audio_ops = provisional.audio_ops;
                audio_to_add = provisional.audio_to_add;
                has_changes = provisional.has_changes;
                diff_lines.extend(provisional.diff_lines);
                if let Err(err) = result {
                    warnings.push(err.clone());
                    diff_lines.push(DiffLine {
                        kind: DiffKind::Warning,
                        text: err,
                    });
                }
            }
        }
    }

    // Finalize audio TrackAction::Modify & diffs
    for t in &mut audio_ops {
        if t.action == TrackAction::Drop {
            has_changes = true;
            diff_lines.push(DiffLine {
                kind: DiffKind::Remove,
                text: tr!("Quitar {}", "Remove {}", track_text("audio", t)),
            });
        } else {
            let mut changes = Vec::new();
            if t.orig_language != t.new_language {
                changes.push(format!(
                    "{} → {}",
                    language_name(&t.orig_language),
                    language_name(&t.new_language)
                ));
            }
            if t.orig_title != t.new_title {
                changes.push(tr!(
                    "título «{}»",
                    "title “{}”",
                    t.new_title.as_deref().unwrap_or("")
                ));
            }
            if t.orig_default != t.new_default {
                changes.push(default_text(t.new_default).to_string());
            }
            if !changes.is_empty() {
                t.action = TrackAction::Modify;
                has_changes = true;
                diff_lines.push(DiffLine {
                    kind: DiffKind::Modify,
                    text: format!("{}: {}", track_text("Audio", t), changes.join(", ")),
                });
            }
        }
    }
    if audio_reordered {
        has_changes = true;
        let order_desc: Vec<String> = kept_audio_indices
            .iter()
            .map(|&i| language_name(&audio_ops[i].new_language))
            .collect();
        diff_lines.push(DiffLine {
            kind: DiffKind::Reorder,
            text: tr!(
                "Orden de audio: {}",
                "Audio order: {}",
                order_desc.join(", ")
            ),
        });
    }

    // 3. Plan Internal Subtitle tracks
    let mut subtitle_ops: Vec<PlannedTrack> = media
        .subtitle_tracks
        .iter()
        .map(|s| {
            let remapped = remap
                .get(&s.language)
                .cloned()
                .unwrap_or_else(|| s.language.clone());
            let mut drop_reason = None;
            if rule.drop_bitmap_subtitles && s.is_bitmap {
                drop_reason = Some(ts!("subtítulo de imagen", "image subtitle").to_string());
            } else if remove_subs.contains(&remapped)
                || (rule.drop_unmatched_subtitles
                    && !keep_subs.is_empty()
                    && !keep_subs.contains(&remapped))
            {
                drop_reason = Some(ts!("idioma no marcado", "language not selected").to_string());
            }
            let new_title = subtitle_titles
                .get(&remapped)
                .cloned()
                .or_else(|| s.title.clone());
            PlannedTrack {
                kind: TrackKind::Subtitle,
                orig_stream_index: s.stream_index,
                orig_track_index: s.track_index,
                codec: s.codec.clone(),
                action: if drop_reason.is_some() {
                    TrackAction::Drop
                } else {
                    TrackAction::Keep
                },
                orig_language: s.language.clone(),
                new_language: remapped,
                orig_title: s.title.clone(),
                new_title,
                orig_default: s.flags.default,
                new_default: s.flags.default,
                orig_forced: s.flags.forced,
                new_forced: s.flags.forced,
                commentary: s.flags.commentary,
                hearing_impaired: s.flags.hearing_impaired,
                visual_impaired: s.flags.visual_impaired,
                original: s.flags.original,
                dub: s.flags.dub,
                output_order: None,
                reason: drop_reason,
            }
        })
        .collect();

    let mut kept_sub_indices: Vec<usize> = subtitle_ops
        .iter()
        .enumerate()
        .filter(|(_, t)| t.action != TrackAction::Drop)
        .map(|(i, _)| i)
        .collect();

    let orig_sub_seq = kept_sub_indices.clone();
    if !sub_order.is_empty() {
        kept_sub_indices.sort_by_key(|&i| {
            let lang = &subtitle_ops[i].new_language;
            (
                sub_order
                    .iter()
                    .position(|p| p == lang)
                    .unwrap_or(usize::MAX),
                i,
            )
        });
    }
    let subs_reordered = kept_sub_indices != orig_sub_seq;
    for (ord, &idx) in kept_sub_indices.iter().enumerate() {
        subtitle_ops[idx].output_order = Some(ord);
    }

    // 4. Plan External Subtitles to attach
    let mut external_subs_to_add = Vec::new();
    let mut skipped_subs: Vec<String> = Vec::new();
    if rule.attach_external_subtitles {
        let fallback_lang = normalize_language(&rule.external_subtitle_default_language);
        for ext in &media.external_subtitles {
            let mut lang = if ext.detected_language == "und" && fallback_lang != "und" {
                fallback_lang.clone()
            } else {
                ext.detected_language.clone()
            };
            if let Some(mapped) = remap.get(&lang) {
                lang = mapped.clone();
            }
            if remove_subs.contains(&lang)
                || (rule.drop_unmatched_subtitles
                    && !keep_subs.is_empty()
                    && !keep_subs.contains(&lang))
            {
                continue;
            }
            // Already inside, most likely from an earlier run over the same folder.
            // Adding it again would grow the file and leave one more backup each time.
            let already_inside = kept_sub_indices.iter().any(|&i| {
                let track = &subtitle_ops[i];
                !media.subtitle_tracks[i].is_bitmap
                    && track.new_language == lang
                    && track.new_forced == ext.forced
            });
            if already_inside {
                skipped_subs.push(ext.file_name.clone());
                continue;
            }
            let title = subtitle_titles.get(&lang).cloned();
            external_subs_to_add.push(PlannedExternalSub {
                path: ext.path.clone(),
                file_name: ext.file_name.clone(),
                format: ext.format.clone(),
                language: lang,
                title,
                default: false,
                forced: ext.forced,
                match_reason: ext.match_reason.clone(),
            });
        }
    }

    // Apply default & forced subtitle flags across kept internal + newly attached external subtitles
    if let Some(def_lang) = &default_sub_lang {
        let internal_winner = kept_sub_indices
            .iter()
            .copied()
            .find(|&i| &subtitle_ops[i].new_language == def_lang);
        let external_winner = if internal_winner.is_none() {
            external_subs_to_add
                .iter()
                .position(|e| &e.language == def_lang)
        } else {
            None
        };

        if internal_winner.is_some() || external_winner.is_some() {
            for &i in &kept_sub_indices {
                if Some(i) == internal_winner {
                    subtitle_ops[i].new_default = true;
                } else if rule.clear_other_defaults {
                    subtitle_ops[i].new_default = false;
                }
            }
            for (idx, ext) in external_subs_to_add.iter_mut().enumerate() {
                if Some(idx) == external_winner {
                    ext.default = true;
                } else if rule.clear_other_defaults {
                    ext.default = false;
                }
            }
        }
    }

    if let Some(frc_lang) = &forced_sub_lang {
        for &i in &kept_sub_indices {
            if &subtitle_ops[i].new_language == frc_lang {
                subtitle_ops[i].new_forced = true;
            }
        }
        for ext in &mut external_subs_to_add {
            if &ext.language == frc_lang {
                ext.forced = true;
            }
        }
    }

    // Finalize subtitle diffs
    for t in &mut subtitle_ops {
        if t.action == TrackAction::Drop {
            has_changes = true;
            diff_lines.push(DiffLine {
                kind: DiffKind::Remove,
                text: tr!(
                    "Quitar {}",
                    "Remove {}",
                    track_text(ts!("subtítulo", "subtitle"), t)
                ),
            });
        } else {
            let mut changes = Vec::new();
            if t.orig_language != t.new_language {
                changes.push(format!(
                    "{} → {}",
                    language_name(&t.orig_language),
                    language_name(&t.new_language)
                ));
            }
            if t.orig_title != t.new_title {
                changes.push(tr!(
                    "título «{}»",
                    "title “{}”",
                    t.new_title.as_deref().unwrap_or("")
                ));
            }
            if t.orig_default != t.new_default {
                changes.push(default_text(t.new_default).to_string());
            }
            if t.orig_forced != t.new_forced {
                changes.push(
                    if t.new_forced {
                        ts!("pasa a forzado", "becomes forced")
                    } else {
                        ts!("deja de ser forzado", "is no longer forced")
                    }
                    .to_string(),
                );
            }
            if !changes.is_empty() {
                t.action = TrackAction::Modify;
                has_changes = true;
                diff_lines.push(DiffLine {
                    kind: DiffKind::Modify,
                    text: format!(
                        "{}: {}",
                        track_text(ts!("Subtítulo", "Subtitle"), t),
                        changes.join(", ")
                    ),
                });
            }
        }
    }

    if subs_reordered {
        has_changes = true;
        let order_desc: Vec<String> = kept_sub_indices
            .iter()
            .map(|&i| language_name(&subtitle_ops[i].new_language))
            .collect();
        diff_lines.push(DiffLine {
            kind: DiffKind::Reorder,
            text: tr!(
                "Orden de subtítulos: {}",
                "Subtitle order: {}",
                order_desc.join(", ")
            ),
        });
    }

    for name in &skipped_subs {
        diff_lines.push(DiffLine {
            kind: DiffKind::Keep,
            text: tr!(
                "«{name}» no se añade: el vídeo ya tiene un subtítulo de texto en ese idioma.",
                "“{name}” is not added: the video already has a text subtitle in that language."
            ),
        });
    }

    for ext in &external_subs_to_add {
        has_changes = true;
        let mut flags = Vec::new();
        if ext.default {
            flags.push(ts!("por defecto", "default"));
        }
        if ext.forced {
            flags.push(ts!("forzado", "forced"));
        }
        let flag_str = if flags.is_empty() {
            String::new()
        } else {
            format!(" ({})", flags.join(", "))
        };
        diff_lines.push(DiffLine {
            kind: DiffKind::Add,
            text: tr!(
                "Añadir subtítulo {}{} desde «{}»",
                "Add {}{} subtitle from “{}”",
                language_name(&ext.language),
                flag_str,
                ext.file_name
            ),
        });
    }

    if !has_changes && diff_lines.is_empty() {
        diff_lines.push(DiffLine {
            kind: DiffKind::Keep,
            text: ts!("Sin cambios.", "No changes.").to_string(),
        });
    }

    let source_mtime_nanos = fs::metadata(&media.path)
        .ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|mtime| mtime.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or_else(|| {
            u64::try_from(media.mtime_secs)
                .unwrap_or(0)
                .saturating_mul(1_000_000_000)
        });

    FilePlan {
        source_path: media.path.clone(),
        file_name: media.file_name.clone(),
        container: media.container.clone(),
        target_container: None,
        duration_ms: media.duration_ms,
        source_size_bytes: media.size_bytes,
        source_mtime_secs: media.mtime_secs,
        source_mtime_nanos,
        chapter_count: media.chapter_count,
        attachment_count: media.attachment_count,
        has_changes,
        video_ops,
        audio_ops,
        audio_to_add,
        subtitle_ops,
        external_subs_to_add,
        diff_lines,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ParserSource, TrackFlags, VideoTrack};
    use serde_json::json;

    /// ffmpeg cannot generate these files here, so the answer of ffprobe is written by hand.
    #[test]
    fn dolby_vision_and_unknown_tracks_block_mp4() {
        let media = MediaFile {
            path: "/generated/a.mkv".into(),
            file_name: "a.mkv".into(),
            size_bytes: 1,
            mtime_secs: 1,
            container: ContainerKind::Mkv,
            duration_ms: Some(1000),
            title: None,
            video_tracks: vec![VideoTrack {
                track_index: 0,
                stream_index: 0,
                track_number: 1,
                codec: "hevc".into(),
                codec_raw: "V_MPEGH/ISO/HEVC".into(),
                width: Some(3840),
                height: Some(2160),
                bit_depth: Some(10),
                chroma: None,
                hdr: true,
                fps: None,
                language: "und".into(),
                title: None,
                flags: TrackFlags::default(),
            }],
            audio_tracks: Vec::new(),
            subtitle_tracks: Vec::new(),
            attachments: Vec::new(),
            external_subtitles: Vec::new(),
            chapter_count: Some(0),
            attachment_count: Some(0),
            parser_source: ParserSource::NativeEbml,
            parse_warning: None,
        };
        let plan = plan_file(&media, &BatchRule::default());
        assert!(mp4_blockers(&plan, &media).is_empty());

        let review = |streams: Value| {
            let (mut blockers, mut warnings) = (Vec::new(), Vec::new());
            let probe = Probe(json!({ "streams": streams }));
            review_mp4_probe(&plan, &media, &probe, &mut blockers, &mut warnings);
            blockers
        };
        let video = |side_data: &str| {
            json!({"codec_type": "video", "pix_fmt": "yuv420p10le",
                   "side_data_list": [{"side_data_type": side_data}]})
        };
        assert!(review(json!([video("Mastering display metadata")])).is_empty());
        let dovi = review(json!([video("DOVI configuration record")]));
        assert!(
            dovi.len() == 1 && dovi[0].contains("Dolby Vision"),
            "{dovi:?}"
        );
        let data = json!({"codec_type": "data"});
        assert_eq!(review(json!([video("CPB properties"), data])).len(), 1);
        assert_eq!(review(json!([{"codec_type": "video"}])).len(), 1);
    }
}
