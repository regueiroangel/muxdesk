use crate::ts;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContainerKind {
    Mkv,
    WebM,
    Mp4,
    M4v,
    Mov,
    Avi,
    MpegTs,
    Other(String),
}

impl ContainerKind {
    pub fn from_extension(ext: &str) -> Self {
        match ext.to_ascii_lowercase().as_str() {
            "mkv" | "mka" | "mks" => Self::Mkv,
            "webm" => Self::WebM,
            "mp4" | "m4a" => Self::Mp4,
            "m4v" => Self::M4v,
            "mov" => Self::Mov,
            "avi" => Self::Avi,
            "ts" | "m2ts" | "mts" => Self::MpegTs,
            other => Self::Other(other.to_string()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Mkv => "mkv",
            Self::WebM => "webm",
            Self::Mp4 => "mp4",
            Self::M4v => "m4v",
            Self::Mov => "mov",
            Self::Avi => "avi",
            Self::MpegTs => "ts",
            Self::Other(s) => s.as_str(),
        }
    }

    pub fn is_matroska_family(&self) -> bool {
        matches!(self, Self::Mkv | Self::WebM)
    }
}

impl fmt::Display for ContainerKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ParserSource {
    NativeEbml,
    NativeMp4,
    FfprobeFallback,
    Cached,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackFlags {
    pub default: bool,
    pub forced: bool,
    pub enabled: bool,
    pub commentary: bool,
    pub hearing_impaired: bool,
    pub visual_impaired: bool,
    pub original: bool,
    pub dub: bool,
}

impl Default for TrackFlags {
    fn default() -> Self {
        Self {
            default: false,
            forced: false,
            enabled: true,
            commentary: false,
            hearing_impaired: false,
            visual_impaired: false,
            original: false,
            dub: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChromaFormat {
    Monochrome,
    Yuv420,
    Yuv422,
    Yuv444,
}

impl ChromaFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::Monochrome => "4:0:0",
            Self::Yuv420 => "4:2:0",
            Self::Yuv422 => "4:2:2",
            Self::Yuv444 => "4:4:4",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoTrack {
    /// 0-based index across all container tracks.
    pub track_index: u32,
    /// 0-based index among video streams (matches ffmpeg `v:{stream_index}`).
    pub stream_index: u32,
    /// Container track number / ID (1-based in Matroska & MP4).
    pub track_number: u32,
    /// Normalized codec identifier (`h264`, `hevc`, `av1`, `vp9`, ...).
    pub codec: String,
    pub codec_raw: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub bit_depth: Option<u8>,
    #[serde(default)]
    pub chroma: Option<ChromaFormat>,
    pub hdr: bool,
    pub fps: Option<f32>,
    /// ISO 639-2 lowercase language code (e.g. `jpn`, `spa`, `glg`, `und`).
    pub language: String,
    pub title: Option<String>,
    pub flags: TrackFlags,
}

impl VideoTrack {
    pub fn summary(&self) -> String {
        let mut parts = vec![self.codec.to_ascii_uppercase()];
        if let (Some(w), Some(h)) = (self.width, self.height) {
            parts.push(format!("{w}x{h}"));
        }
        if let Some(bd) = self.bit_depth
            && bd > 8
        {
            parts.push(format!("{bd}b"));
        }
        if self.hdr {
            parts.push("HDR".to_string());
        }
        parts.join(" ")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioTrack {
    pub track_index: u32,
    /// 0-based index among audio streams (matches ffmpeg `a:{stream_index}`).
    pub stream_index: u32,
    pub track_number: u32,
    pub codec: String,
    pub codec_raw: String,
    pub channels: Option<u8>,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u8>,
    pub language: String,
    pub title: Option<String>,
    pub flags: TrackFlags,
}

impl AudioTrack {
    pub fn short_label(&self) -> String {
        let ch = self
            .channels
            .map(format_channels)
            .unwrap_or_else(|| "?".to_string());
        let def = if self.flags.default { "*" } else { "" };
        format!("{}{}({} {})", self.language, def, self.codec, ch)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleTrack {
    pub track_index: u32,
    /// 0-based index among subtitle streams (matches ffmpeg `s:{stream_index}`).
    pub stream_index: u32,
    pub track_number: u32,
    pub codec: String,
    pub codec_raw: String,
    pub is_bitmap: bool,
    pub language: String,
    pub title: Option<String>,
    pub flags: TrackFlags,
}

impl SubtitleTrack {
    pub fn short_label(&self) -> String {
        let mut suffix = String::new();
        if self.flags.default {
            suffix.push('*');
        }
        if self.flags.forced {
            suffix.push_str("[F]");
        }
        format!("{}{}({})", self.language, suffix, self.codec)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub name: String,
    pub mime_type: String,
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalSubtitle {
    pub path: PathBuf,
    pub file_name: String,
    pub format: String,
    pub detected_language: String,
    pub forced: bool,
    pub match_reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaFile {
    pub path: PathBuf,
    pub file_name: String,
    pub size_bytes: u64,
    pub mtime_secs: i64,
    pub container: ContainerKind,
    pub duration_ms: Option<u64>,
    pub title: Option<String>,
    pub video_tracks: Vec<VideoTrack>,
    pub audio_tracks: Vec<AudioTrack>,
    pub subtitle_tracks: Vec<SubtitleTrack>,
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub external_subtitles: Vec<ExternalSubtitle>,
    #[serde(default)]
    pub chapter_count: Option<u32>,
    #[serde(default)]
    pub attachment_count: Option<u32>,
    pub parser_source: ParserSource,
    pub parse_warning: Option<String>,
}

impl MediaFile {
    /// Average bitrate of the whole file in kbit/s, when its duration is known.
    pub fn overall_bitrate_kbps(&self) -> Option<u32> {
        let duration_ms = self.duration_ms?;
        if duration_ms == 0 {
            return None;
        }
        let kbps = u128::from(self.size_bytes) * 8 / u128::from(duration_ms);
        Some(u32::try_from(kbps).unwrap_or(u32::MAX))
    }

    pub fn primary_video_summary(&self) -> String {
        self.video_tracks
            .first()
            .map(VideoTrack::summary)
            .unwrap_or_else(|| "—".to_string())
    }

    pub fn audio_summary(&self) -> String {
        if self.audio_tracks.is_empty() {
            return "—".to_string();
        }
        self.audio_tracks
            .iter()
            .map(|a| {
                if a.flags.default {
                    format!("{}*", a.language)
                } else {
                    a.language.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub fn subtitle_summary(&self) -> String {
        let mut parts: Vec<String> = self
            .subtitle_tracks
            .iter()
            .map(|s| {
                let mut tag = s.language.clone();
                if s.flags.default {
                    tag.push('*');
                }
                if s.is_bitmap {
                    tag.push_str(" [BMP]");
                }
                tag
            })
            .collect();
        if !self.external_subtitles.is_empty() {
            parts.push(format!("+{} ext", self.external_subtitles.len()));
        }
        if parts.is_empty() {
            "—".to_string()
        } else {
            parts.join(", ")
        }
    }
}

/// Spanish display name for a language code; unknown codes are shown as they are.
pub fn language_name(code: &str) -> String {
    match normalize_language(code).as_str() {
        "und" => ts!("Sin idioma", "No language").to_string(),
        "spa" => ts!("Español", "Spanish").to_string(),
        "eng" => ts!("Inglés", "English").to_string(),
        "jpn" => ts!("Japonés", "Japanese").to_string(),
        "glg" => ts!("Gallego", "Galician").to_string(),
        "rus" => ts!("Ruso", "Russian").to_string(),
        "fra" => ts!("Francés", "French").to_string(),
        "deu" => ts!("Alemán", "German").to_string(),
        "ita" => ts!("Italiano", "Italian").to_string(),
        "por" => ts!("Portugués", "Portuguese").to_string(),
        "cat" => ts!("Catalán", "Catalan").to_string(),
        "eus" => ts!("Euskera", "Basque").to_string(),
        "kor" => ts!("Coreano", "Korean").to_string(),
        "zho" => ts!("Chino", "Chinese").to_string(),
        "ara" => ts!("Árabe", "Arabic").to_string(),
        "nld" => ts!("Neerlandés", "Dutch").to_string(),
        "pol" => ts!("Polaco", "Polish").to_string(),
        "dan" => ts!("Danés", "Danish").to_string(),
        "swe" => ts!("Sueco", "Swedish").to_string(),
        "nor" => ts!("Noruego", "Norwegian").to_string(),
        "fin" => ts!("Finés", "Finnish").to_string(),
        "tur" => ts!("Turco", "Turkish").to_string(),
        "hin" => ts!("Hindi", "Hindi").to_string(),
        "ces" => ts!("Checo", "Czech").to_string(),
        "ell" => ts!("Griego", "Greek").to_string(),
        "ron" => ts!("Rumano", "Romanian").to_string(),
        "hun" => ts!("Húngaro", "Hungarian").to_string(),
        "ukr" => ts!("Ucraniano", "Ukrainian").to_string(),
        "heb" => ts!("Hebreo", "Hebrew").to_string(),
        "tha" => ts!("Tailandés", "Thai").to_string(),
        "vie" => ts!("Vietnamita", "Vietnamese").to_string(),
        "ind" => ts!("Indonesio", "Indonesian").to_string(),
        "slk" => ts!("Eslovaco", "Slovak").to_string(),
        "hrv" => ts!("Croata", "Croatian").to_string(),
        "msa" => ts!("Malayo", "Malay").to_string(),
        "slv" => ts!("Esloveno", "Slovenian").to_string(),
        "srp" => ts!("Serbio", "Serbian").to_string(),
        "bul" => ts!("Búlgaro", "Bulgarian").to_string(),
        "lit" => ts!("Lituano", "Lithuanian").to_string(),
        "lav" => ts!("Letón", "Latvian").to_string(),
        "est" => ts!("Estonio", "Estonian").to_string(),
        "isl" => ts!("Islandés", "Icelandic").to_string(),
        "fas" => ts!("Persa", "Persian").to_string(),
        "tam" => "Tamil".to_string(),
        "tel" => "Telugu".to_string(),
        other => other.to_ascii_uppercase(),
    }
}

/// Normalize an ISO 639-1, ISO 639-2/B, ISO 639-2/T, BCP-47 tag, or common name
/// into a lowercase 3-letter ISO 639-2/T code (defaulting to `"und"`).
pub fn normalize_language(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return "und".to_string();
    }
    // Strip BCP-47 region/script subtags (e.g. `es-419`, `gl-ES`, `pt-BR`, `zh-Hans`)
    let base = trimmed.split(['-', '_']).next().unwrap_or(&trimmed).trim();

    match base {
        "" | "und" | "unknown" | "unk" | "none" => "und".to_string(),
        "es" | "esp" | "spa" | "spanish" | "espanol" | "español" | "castellano" | "lat"
        | "latino" => "spa".to_string(),
        "gl" | "glg" | "gal" | "galician" | "galego" | "gallego" => "glg".to_string(),
        "ja" | "jp" | "jpn" | "jap" | "japanese" | "japones" | "japonés" => "jpn".to_string(),
        "en" | "eng" | "english" | "ingles" | "inglés" => "eng".to_string(),
        "fr" | "fre" | "fra" | "french" | "frances" => "fra".to_string(),
        "de" | "ger" | "deu" | "german" | "aleman" => "deu".to_string(),
        "it" | "ita" | "italian" | "italiano" => "ita".to_string(),
        "pt" | "por" | "portuguese" | "portugues" => "por".to_string(),
        "ca" | "cat" | "catalan" | "catala" => "cat".to_string(),
        "eu" | "baq" | "eus" | "basque" | "euskera" => "eus".to_string(),
        "ru" | "rus" | "russian" => "rus".to_string(),
        "ko" | "kor" | "korean" => "kor".to_string(),
        "zh" | "chi" | "zho" | "chinese" => "zho".to_string(),
        "ar" | "ara" | "arabic" => "ara".to_string(),
        "nl" | "dut" | "nld" | "dutch" => "nld".to_string(),
        "pl" | "pol" | "polish" => "pol".to_string(),
        "sv" | "swe" | "swedish" => "swe".to_string(),
        "no" | "nb" | "nn" | "nor" | "nob" | "nno" => "nor".to_string(),
        "fi" | "fin" => "fin".to_string(),
        "da" | "dan" => "dan".to_string(),
        "tr" | "tur" => "tur".to_string(),
        "hi" | "hin" => "hin".to_string(),
        "cs" | "cze" | "ces" => "ces".to_string(),
        "el" | "gre" | "ell" => "ell".to_string(),
        "ro" | "rum" | "ron" => "ron".to_string(),
        "hu" | "hun" => "hun".to_string(),
        "uk" | "ukr" => "ukr".to_string(),
        "he" | "heb" => "heb".to_string(),
        "th" | "tha" => "tha".to_string(),
        "vi" | "vie" => "vie".to_string(),
        "id" | "ind" => "ind".to_string(),
        "sk" | "slo" | "slk" => "slk".to_string(),
        "hr" | "hrv" => "hrv".to_string(),
        "ms" | "may" | "msa" => "msa".to_string(),
        "sl" | "slv" => "slv".to_string(),
        "sr" | "srp" => "srp".to_string(),
        "bg" | "bul" => "bul".to_string(),
        "lt" | "lit" => "lit".to_string(),
        "lv" | "lav" => "lav".to_string(),
        "et" | "est" => "est".to_string(),
        "is" | "ice" | "isl" => "isl".to_string(),
        "fa" | "per" | "fas" => "fas".to_string(),
        "ta" | "tam" => "tam".to_string(),
        "te" | "tel" => "tel".to_string(),
        other if matches!(other.len(), 2 | 3) && other.chars().all(|c| c.is_ascii_alphabetic()) => {
            other.to_string()
        }
        _ => "und".to_string(),
    }
}

pub fn is_bitmap_subtitle_codec(codec: &str) -> bool {
    matches!(
        codec.to_ascii_lowercase().as_str(),
        "pgs"
            | "hdmv_pgs_subtitle"
            | "vobsub"
            | "dvd_subtitle"
            | "dvbsub"
            | "dvb_subtitle"
            | "xsub"
    )
}

pub fn format_duration(duration_ms: Option<u64>) -> String {
    let Some(ms) = duration_ms else {
        return "—".to_string();
    };
    let total_secs = ms / 1000;
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn format_channels(channels: u8) -> String {
    match channels {
        1 => "1.0".to_string(),
        2 => "2.0".to_string(),
        3 => "2.1".to_string(),
        6 => "5.1".to_string(),
        8 => "7.1".to_string(),
        n => format!("{n}ch"),
    }
}

pub const VIDEO_EXTENSIONS: &[&str] = &["mkv", "mp4", "m4v", "webm", "mov", "avi", "ts", "m2ts"];
pub const SUBTITLE_EXTENSIONS: &[&str] = &["srt", "ass", "ssa", "vtt", "sub"];

pub fn is_supported_video_ext(ext: &str) -> bool {
    VIDEO_EXTENSIONS
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(ext))
}

pub fn is_supported_subtitle_ext(ext: &str) -> bool {
    SUBTITLE_EXTENSIONS
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(ext))
}
