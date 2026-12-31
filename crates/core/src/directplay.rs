use crate::model::{ChromaFormat, MediaFile, format_channels, language_name};
use crate::{tr, ts};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompatStatus {
    DirectPlay,
    DirectStream,
    Unknown,
    Transcode,
}

impl CompatStatus {
    pub fn emoji(self) -> &'static str {
        match self {
            Self::DirectPlay => "🟢",
            Self::DirectStream => "🟡",
            Self::Unknown => "⚪",
            Self::Transcode => "🔴",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::DirectPlay => "DirectPlay",
            Self::DirectStream => "Remux / Audio",
            Self::Unknown => ts!("Sin verificar", "Unverified"),
            Self::Transcode => "Transcode",
        }
    }

    /// Reads a status typed by a person or an agent, such as `direct_play` or `remux`.
    pub fn parse_filter(s: &str) -> Option<Self> {
        let name = s.trim().to_ascii_lowercase().replace('-', "_");
        match name.as_str() {
            "direct_play" | "directplay" | "direct" => Some(Self::DirectPlay),
            "direct_stream" | "directstream" | "remux" => Some(Self::DirectStream),
            "transcode" => Some(Self::Transcode),
            "unknown" | "unverified" => Some(Self::Unknown),
            _ => None,
        }
    }
}

/// How many files ended up in each status.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompatCounts {
    pub direct_play: usize,
    pub direct_stream: usize,
    pub transcode: usize,
    pub unknown: usize,
    pub total: usize,
}

impl CompatCounts {
    pub fn tally<'a>(reports: impl IntoIterator<Item = &'a DirectPlayReport>) -> Self {
        let mut counts = Self::default();
        for report in reports {
            counts.total += 1;
            match report.status {
                CompatStatus::DirectPlay => counts.direct_play += 1,
                CompatStatus::DirectStream => counts.direct_stream += 1,
                CompatStatus::Transcode => counts.transcode += 1,
                CompatStatus::Unknown => counts.unknown += 1,
            }
        }
        counts
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasonCategory {
    Container,
    Video,
    Audio,
    Subtitle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompatReason {
    pub severity: CompatStatus,
    pub category: ReasonCategory,
    pub code: ReasonCode,
    pub stream_index: Option<u32>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectPlayReport {
    pub profile_id: String,
    pub profile_name: String,
    pub status: CompatStatus,
    pub reasons: Vec<CompatReason>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoCodecLimit {
    pub max_bit_depth: u8,
    #[serde(default = "all_chroma_formats")]
    pub chroma_formats: Vec<ChromaFormat>,
    #[serde(default)]
    pub max_width: Option<u32>,
    #[serde(default)]
    pub max_height: Option<u32>,
    #[serde(default)]
    pub max_fps: Option<f32>,
    #[serde(default)]
    pub max_bitrate_kbps: Option<u32>,
}

fn all_chroma_formats() -> Vec<ChromaFormat> {
    vec![
        ChromaFormat::Monochrome,
        ChromaFormat::Yuv420,
        ChromaFormat::Yuv422,
        ChromaFormat::Yuv444,
    ]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileSource {
    pub field: String,
    pub url: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DirectPlayProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub containers: Vec<String>,
    pub video_codecs: Vec<String>,
    pub max_video_bit_depth: u8,
    /// Optional per-codec limits. Legacy custom profiles without this map fall
    /// back to `max_video_bit_depth` and consumer-safe chroma defaults.
    #[serde(default)]
    pub video_codec_limits: BTreeMap<String, VideoCodecLimit>,
    pub allow_hdr: bool,
    pub audio_codecs: Vec<String>,
    pub max_audio_channels: u8,
    pub subtitle_codecs: Vec<String>,
    #[serde(default = "default_true")]
    pub bitmap_subtitle_forces_transcode: bool,
    /// A default ASS/SSA track the profile does not list is burned into the
    /// video, because the player cannot draw it and it cannot be converted.
    /// Off by default so old custom profiles keep their verdict.
    #[serde(default)]
    pub styled_subtitle_forces_transcode: bool,
    #[serde(default)]
    pub max_bitrate_kbps: Option<u32>,
    #[serde(default)]
    pub sources: Vec<ProfileSource>,
}

fn default_true() -> bool {
    true
}

impl DirectPlayProfile {
    pub fn supports_container(&self, container: &str) -> bool {
        self.containers
            .iter()
            .any(|c| c.eq_ignore_ascii_case(container))
    }

    pub fn supports_video_codec(&self, codec: &str) -> bool {
        self.video_codecs
            .iter()
            .any(|c| c.eq_ignore_ascii_case(codec))
    }

    pub fn video_codec_limit(&self, codec: &str) -> Option<&VideoCodecLimit> {
        self.video_codec_limits
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(codec))
            .map(|(_, limit)| limit)
    }

    pub fn max_video_bit_depth_for(&self, codec: &str) -> u8 {
        self.video_codec_limit(codec)
            .map(|limit| limit.max_bit_depth)
            .unwrap_or(self.max_video_bit_depth)
    }

    pub fn supports_video_chroma(&self, codec: &str, chroma: ChromaFormat) -> bool {
        if let Some(limit) = self.video_codec_limit(codec) {
            return limit.chroma_formats.contains(&chroma);
        }
        // Legacy custom profiles: H.264/HEVC consumer decoders only do 4:2:0.
        if codec.eq_ignore_ascii_case("h264") || codec.eq_ignore_ascii_case("hevc") {
            chroma == ChromaFormat::Yuv420
        } else {
            true
        }
    }

    pub fn supports_audio_codec(&self, codec: &str) -> bool {
        self.audio_codecs
            .iter()
            .any(|c| c.eq_ignore_ascii_case(codec))
    }

    pub fn supports_subtitle_codec(&self, codec: &str) -> bool {
        self.subtitle_codecs
            .iter()
            .any(|c| c.eq_ignore_ascii_case(codec))
    }
}

fn codec_limit(max_bit_depth: u8, chroma_formats: Vec<ChromaFormat>) -> VideoCodecLimit {
    VideoCodecLimit {
        max_bit_depth,
        chroma_formats,
        max_width: None,
        max_height: None,
        max_fps: None,
        max_bitrate_kbps: None,
    }
}

fn c420() -> Vec<ChromaFormat> {
    vec![ChromaFormat::Yuv420]
}

fn limits(entries: &[(&str, u8)]) -> BTreeMap<String, VideoCodecLimit> {
    entries
        .iter()
        .map(|(codec, depth)| ((*codec).to_string(), codec_limit(*depth, c420())))
        .collect()
}

pub fn builtin_profiles() -> Vec<DirectPlayProfile> {
    vec![
        DirectPlayProfile {
            id: "chrome_web".to_string(),
            name: "Chrome Web".to_string(),
            description: ts!("Navegador Chromium/Chrome: MP4/WebM, H.264/VP9/AV1 8-bit 4:2:0, audio estéreo AAC/Opus/MP3.", "Chromium/Chrome browser: MP4/WebM, H.264/VP9/AV1 8-bit 4:2:0, stereo AAC/Opus/MP3 audio.").to_string(),
            containers: svec(&["mp4", "m4v", "webm"]),
            video_codecs: svec(&["h264", "vp9", "vp8", "av1"]),
            max_video_bit_depth: 8,
            video_codec_limits: limits(&[("h264", 8), ("vp9", 8), ("vp8", 8), ("av1", 8)]),
            allow_hdr: false,
            audio_codecs: svec(&["aac", "opus", "mp3", "flac", "vorbis"]),
            max_audio_channels: 2,
            subtitle_codecs: svec(&["webvtt", "subrip", "ass", "ssa"]),
            bitmap_subtitle_forces_transcode: true,
            styled_subtitle_forces_transcode: false,
            max_bitrate_kbps: None,
            sources: Vec::new(),
        },
        DirectPlayProfile {
            id: "iphone_safari".to_string(),
            name: "iPhone / Safari".to_string(),
            description: ts!("iOS / Safari nativo: MP4/MOV, H.264 8-bit y HEVC hasta 10-bit HDR 4:2:0, audio AAC/AC3/EAC3 5.1.", "Native iOS / Safari: MP4/MOV, H.264 8-bit and HEVC up to 10-bit HDR 4:2:0, AAC/AC3/EAC3 5.1 audio.").to_string(),
            containers: svec(&["mp4", "m4v", "mov"]),
            video_codecs: svec(&["h264", "hevc"]),
            max_video_bit_depth: 10,
            video_codec_limits: limits(&[("h264", 8), ("hevc", 10)]),
            allow_hdr: true,
            audio_codecs: svec(&["aac", "ac3", "eac3", "mp3", "flac"]),
            max_audio_channels: 6,
            subtitle_codecs: svec(&["mov_text", "webvtt", "subrip"]),
            bitmap_subtitle_forces_transcode: true,
            styled_subtitle_forces_transcode: false,
            max_bitrate_kbps: None,
            sources: Vec::new(),
        },
        DirectPlayProfile {
            id: "generic_tv".to_string(),
            name: ts!("TV Genérica", "Generic TV").to_string(),
            description: ts!("Smart TV estándar (DLNA / Jellyfin TV): MKV/MP4, H.264 8-bit y HEVC 10-bit 4:2:0, audio hasta 5.1 (sin TrueHD 7.1 ni burn-in PGS).", "Standard smart TV (DLNA / Jellyfin TV): MKV/MP4, H.264 8-bit and HEVC 10-bit 4:2:0, audio up to 5.1 (no TrueHD 7.1, no PGS burn-in).").to_string(),
            containers: svec(&["mkv", "mp4", "m4v", "ts"]),
            video_codecs: svec(&["h264", "hevc", "mpeg4", "vp9"]),
            max_video_bit_depth: 10,
            video_codec_limits: limits(&[("h264", 8), ("hevc", 10), ("mpeg4", 8), ("vp9", 10)]),
            allow_hdr: true,
            audio_codecs: svec(&["aac", "ac3", "eac3", "dts", "mp3", "flac", "opus"]),
            max_audio_channels: 6,
            subtitle_codecs: svec(&["subrip", "ass", "ssa", "webvtt", "mov_text"]),
            bitmap_subtitle_forces_transcode: true,
            styled_subtitle_forces_transcode: false,
            max_bitrate_kbps: None,
            sources: Vec::new(),
        },
        DirectPlayProfile {
            id: "vaapi_modest".to_string(),
            name: ts!("Servidor CPU Modesta / H.264 VAAPI", "Modest CPU server / H.264 VAAPI").to_string(),
            description: ts!("Hardware antiguo con VAAPI solo H.264 8-bit 4:2:0: detecta HEVC 10-bit sin HW decode, TrueHD 7.1 y subtítulos PGS/VobSub que fuerzan burn-in por CPU.", "Older hardware with H.264 8-bit 4:2:0 VAAPI only: flags HEVC 10-bit without hardware decoding, TrueHD 7.1 and PGS/VobSub subtitles that force CPU burn-in.").to_string(),
            containers: svec(&["mkv", "mp4", "m4v", "webm"]),
            video_codecs: svec(&["h264", "mpeg4", "vp8"]),
            max_video_bit_depth: 8,
            video_codec_limits: limits(&[("h264", 8), ("mpeg4", 8), ("vp8", 8)]),
            allow_hdr: false,
            audio_codecs: svec(&["aac", "ac3", "eac3", "opus", "mp3", "flac", "vorbis"]),
            max_audio_channels: 6,
            subtitle_codecs: svec(&["subrip", "ass", "ssa", "webvtt", "mov_text"]),
            bitmap_subtitle_forces_transcode: true,
            styled_subtitle_forces_transcode: false,
            max_bitrate_kbps: None,
            sources: Vec::new(),
        },
    ]
    .into_iter()
    .chain(crate::device_profiles::device_profiles())
    .collect()
}

pub fn find_profile(profiles: &[DirectPlayProfile], query: &str) -> Option<DirectPlayProfile> {
    let q = query.trim().to_ascii_lowercase();
    profiles
        .iter()
        .find(|p| p.id.to_ascii_lowercase() == q || p.name.to_ascii_lowercase() == q)
        .or_else(|| {
            profiles.iter().find(|p| {
                p.id.to_ascii_lowercase().contains(&q) || p.name.to_ascii_lowercase().contains(&q)
            })
        })
        .cloned()
}

pub fn load_profile_from_file(path: &Path) -> Result<DirectPlayProfile, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("cannot read profile {}: {e}", path.display()))?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "json" {
        serde_json::from_str(&raw).map_err(|e| format!("invalid profile JSON: {e}"))
    } else {
        toml::from_str(&raw).map_err(|e| format!("invalid profile TOML: {e}"))
    }
}

pub fn evaluate_directplay(media: &MediaFile, profile: &DirectPlayProfile) -> DirectPlayReport {
    let mut reasons = Vec::new();
    let mut status = CompatStatus::DirectPlay;

    let mut bump = |sev: CompatStatus,
                    cat: ReasonCategory,
                    code: ReasonCode,
                    stream_index: Option<u32>,
                    msg: String| {
        if sev > status {
            status = sev;
        }
        reasons.push(CompatReason {
            severity: sev,
            category: cat,
            code,
            stream_index,
            message: msg,
        });
    };

    // 1. Container check (unsupported container is a cheap remux = DirectStream)
    if !profile.supports_container(media.container.as_str()) {
        bump(
            CompatStatus::DirectStream,
            ReasonCategory::Container,
            ReasonCode::ContainerNotSupported,
            None,
            tr!(
                "El formato {} no se abre directamente. Basta con pasarlo a {}, sin recodificar.",
                "The {} format does not open directly. Moving it to {} is enough, with no re-encoding.",
                media.container.as_str().to_ascii_uppercase(),
                profile
                    .containers
                    .join(ts!(" o ", " or "))
                    .to_ascii_uppercase()
            ),
        );
    }

    // 2. Video check (primary video track)
    if let Some(video) = media.video_tracks.first() {
        let codec_ok = profile.supports_video_codec(&video.codec);
        let max_depth = profile.max_video_bit_depth_for(&video.codec);
        let depth_exceeded = video.bit_depth.is_some_and(|bd| bd > max_depth);
        let hdr_blocked = video.hdr && !profile.allow_hdr;
        let stream_index = Some(video.stream_index);

        if !codec_ok {
            let depth_tag = video
                .bit_depth
                .filter(|&d| d > 8)
                .map(|d| tr!(" de {d} bits", " {d}-bit"))
                .unwrap_or_default();
            bump(
                CompatStatus::Transcode,
                ReasonCategory::Video,
                ReasonCode::VideoCodecNotSupported,
                stream_index,
                tr!(
                    "Este perfil no admite vídeo {}{}. El servidor tendrá que recodificarlo.",
                    "This profile does not support {}{} video. The server will have to re-encode it.",
                    video.codec.to_ascii_uppercase(),
                    depth_tag
                ),
            );
        } else {
            let mut missing = Vec::new();
            if video.bit_depth.is_none() {
                missing.push(ts!("los bits por color", "the bit depth"));
            }
            if video.chroma.is_none() {
                missing.push(ts!("el formato de color", "the chroma format"));
            }
            if !missing.is_empty() {
                bump(
                    CompatStatus::Unknown,
                    ReasonCategory::Video,
                    ReasonCode::VideoDetailsUnknown,
                    stream_index,
                    tr!(
                        "El archivo no declara {1} del vídeo {0}. No se puede asegurar que se reproduzca directamente.",
                        "The file does not declare {1} of the {0} video. Direct playback cannot be guaranteed.",
                        video.codec.to_ascii_uppercase(),
                        missing.join(ts!(" y ", " and "))
                    ),
                );
            }
            if let Some(chroma) = video.chroma
                && !profile.supports_video_chroma(&video.codec, chroma)
            {
                bump(
                    CompatStatus::Transcode,
                    ReasonCategory::Video,
                    ReasonCode::VideoChromaNotSupported,
                    stream_index,
                    tr!(
                        "Este perfil no admite vídeo {} con color {}. El servidor tendrá que recodificarlo.",
                        "This profile does not support {} video with {} color. The server will have to re-encode it.",
                        video.codec.to_ascii_uppercase(),
                        chroma.label()
                    ),
                );
            }
            if depth_exceeded {
                let bd = video.bit_depth.unwrap_or(0);
                bump(
                    CompatStatus::Transcode,
                    ReasonCategory::Video,
                    ReasonCode::VideoBitDepthNotSupported,
                    stream_index,
                    tr!(
                        "El vídeo {} es de {bd} bits y este perfil llega a {max_depth}. El servidor tendrá que recodificarlo.",
                        "The {} video is {bd}-bit and this profile goes up to {max_depth}. The server will have to re-encode it.",
                        video.codec.to_ascii_uppercase()
                    ),
                );
            }
            if hdr_blocked {
                bump(
                    CompatStatus::Transcode,
                    ReasonCategory::Video,
                    ReasonCode::VideoRangeNotSupported,
                    stream_index,
                    tr!(
                        "Este perfil no admite HDR. El servidor tendrá que recodificar el vídeo {} y adaptar el color.",
                        "This profile does not support HDR. The server will have to re-encode the {} video and tone-map it.",
                        video.codec.to_ascii_uppercase()
                    ),
                );
            }
            if let Some(limit) = profile.video_codec_limit(&video.codec) {
                if let (Some(width), Some(height)) = (video.width, video.height) {
                    let long = width.max(height);
                    let short = width.min(height);
                    let (long_limit, short_limit) = match (limit.max_width, limit.max_height) {
                        (Some(w), Some(h)) => (Some(w.max(h)), Some(w.min(h))),
                        (Some(one), None) | (None, Some(one)) => (Some(one), None),
                        (None, None) => (None, None),
                    };
                    let exceeds_long = long_limit.is_some_and(|max| long > max);
                    let exceeds_short = short_limit.is_some_and(|max| short > max);
                    if exceeds_long || exceeds_short {
                        let limit_text = match (limit.max_width, limit.max_height) {
                            (Some(w), Some(h)) => format!("{w}x{h}"),
                            (Some(w), None) => format!("{w}px"),
                            (None, Some(h)) => format!("{h}px"),
                            (None, None) => String::new(),
                        };
                        bump(
                            CompatStatus::Transcode,
                            ReasonCategory::Video,
                            ReasonCode::VideoResolutionNotSupported,
                            stream_index,
                            tr!(
                                "El vídeo es de {width}x{height} y este perfil admite hasta {limit_text}. El servidor tendrá que recodificarlo.",
                                "The video is {width}x{height} and this profile allows up to {limit_text}. The server will have to re-encode it.",
                            ),
                        );
                    }
                }
                if let (Some(fps), Some(max_fps)) = (video.fps, limit.max_fps)
                    && fps - max_fps > 0.5
                {
                    bump(
                        CompatStatus::Transcode,
                        ReasonCategory::Video,
                        ReasonCode::VideoFramerateNotSupported,
                        stream_index,
                        tr!(
                            "El vídeo va a {fps:.2} fps y este perfil admite hasta {max_fps:.2} fps. El servidor tendrá que recodificarlo.",
                            "The video runs at {fps:.2} fps and this profile allows up to {max_fps:.2} fps. The server will have to re-encode it.",
                        ),
                    );
                }
            }
        }
    }

    // File-wide average bitrate, using the per-codec limit when set.
    let bitrate_limit = media
        .video_tracks
        .first()
        .and_then(|video| profile.video_codec_limit(&video.codec))
        .and_then(|limit| limit.max_bitrate_kbps)
        .or(profile.max_bitrate_kbps);
    if let (Some(actual), Some(limit)) = (media.overall_bitrate_kbps(), bitrate_limit)
        && actual > limit
    {
        bump(
            CompatStatus::Transcode,
            ReasonCategory::Video,
            ReasonCode::BitrateExceedsLimit,
            None,
            tr!(
                "La tasa de bits media del archivo es de {:.1} Mbps y este perfil admite hasta {:.1} Mbps. El servidor tendrá que recodificar el vídeo.",
                "The file's average bitrate is {:.1} Mbps and this profile allows up to {:.1} Mbps. The server will have to re-encode the video.",
                actual as f64 / 1000.0,
                limit as f64 / 1000.0
            ),
        );
    }

    // Damaged or unreadable files have no tracks to judge.
    if media.video_tracks.is_empty() {
        bump(
            CompatStatus::Unknown,
            ReasonCategory::Video,
            ReasonCode::NoVideoTrack,
            None,
            ts!(
                "No se ha podido leer ninguna pista de vídeo.",
                "No video track could be read."
            )
            .to_string(),
        );
    }

    // 3. Audio check (focus on default track or first track, and note fallback tracks)
    if !media.audio_tracks.is_empty() {
        let primary = media
            .audio_tracks
            .iter()
            .find(|a| a.flags.default)
            .unwrap_or(&media.audio_tracks[0]);

        let any_compatible = media.audio_tracks.iter().any(|a| {
            profile.supports_audio_codec(&a.codec)
                && a.channels.unwrap_or(2) <= profile.max_audio_channels
        });

        let codec_ok = profile.supports_audio_codec(&primary.codec);
        let ch = primary.channels.unwrap_or(2);
        let ch_ok = ch <= profile.max_audio_channels;

        if !codec_ok || !ch_ok {
            let ch_str = format_channels(ch);
            let max_ch_str = format_channels(profile.max_audio_channels);
            let mut detail = if !codec_ok && !ch_ok {
                tr!(
                    "Este perfil no admite audio {} {} ({}). Se convertirá solo el audio, a {}.",
                    "This profile does not support {} {} audio ({}). Only the audio will be converted, to {}.",
                    primary.codec.to_ascii_uppercase(),
                    ch_str,
                    language_name(&primary.language),
                    max_ch_str
                )
            } else if !codec_ok {
                tr!(
                    "Este perfil no admite audio {} {} ({}). Se convertirá solo el audio.",
                    "This profile does not support {} {} audio ({}). Only the audio will be converted.",
                    primary.codec.to_ascii_uppercase(),
                    ch_str,
                    language_name(&primary.language)
                )
            } else {
                tr!(
                    "El audio {} {} ({}) tiene más canales de los que admite este perfil. Se mezclará a {}.",
                    "The {} {} audio ({}) has more channels than this profile supports. It will be downmixed to {}.",
                    primary.codec.to_ascii_uppercase(),
                    ch_str,
                    language_name(&primary.language),
                    max_ch_str
                )
            };
            if any_compatible {
                detail.push_str(ts!(
                    " Hay otra pista de audio compatible.",
                    " Another audio track is compatible."
                ));
            }
            let code = if !codec_ok {
                ReasonCode::AudioCodecNotSupported
            } else {
                ReasonCode::AudioChannelsNotSupported
            };
            bump(
                CompatStatus::DirectStream,
                ReasonCategory::Audio,
                code,
                Some(primary.stream_index),
                detail,
            );
        }
    }

    // 4. Subtitle check (bitmap PGS/VobSub/DVBSub burn-in detection)
    let has_text_sub =
        media.subtitle_tracks.iter().any(|s| !s.is_bitmap) || !media.external_subtitles.is_empty();

    for sub in &media.subtitle_tracks {
        if sub.is_bitmap && profile.bitmap_subtitle_forces_transcode {
            let is_active = sub.flags.default || sub.flags.forced || !has_text_sub;
            if is_active {
                bump(
                    CompatStatus::Transcode,
                    ReasonCategory::Subtitle,
                    ReasonCode::BitmapSubtitleActive,
                    Some(sub.stream_index),
                    tr!(
                        "El subtítulo {} ({}) es de imagen. Mostrarlo obliga a recodificar el vídeo.",
                        "The {} subtitle ({}) is an image. Showing it forces the video to be re-encoded.",
                        sub.codec.to_ascii_uppercase(),
                        language_name(&sub.language)
                    ),
                );
            } else {
                bump(
                    CompatStatus::DirectStream,
                    ReasonCategory::Subtitle,
                    ReasonCode::BitmapSubtitleOptional,
                    Some(sub.stream_index),
                    tr!(
                        "El subtítulo {} ({}) es de imagen. Si lo activas, habrá que recodificar el vídeo.",
                        "The {} subtitle ({}) is an image. If you turn it on, the video will have to be re-encoded.",
                        sub.codec.to_ascii_uppercase(),
                        language_name(&sub.language)
                    ),
                );
            }
        } else if !sub.is_bitmap
            && !profile.supports_subtitle_codec(&sub.codec)
            && sub.flags.default
        {
            if profile.styled_subtitle_forces_transcode && is_styled_subtitle_codec(&sub.codec) {
                bump(
                    CompatStatus::Transcode,
                    ReasonCategory::Subtitle,
                    ReasonCode::StyledSubtitleActive,
                    Some(sub.stream_index),
                    tr!(
                        "El subtítulo {} ({}) tiene estilos y este reproductor no lo dibuja. Mostrarlo obliga a recodificar el vídeo.",
                        "The {} subtitle ({}) is styled and this player does not draw it. Showing it forces the video to be re-encoded.",
                        sub.codec.to_ascii_uppercase(),
                        language_name(&sub.language)
                    ),
                );
            } else {
                bump(
                    CompatStatus::DirectStream,
                    ReasonCategory::Subtitle,
                    ReasonCode::SubtitleCodecNotSupported,
                    Some(sub.stream_index),
                    tr!(
                        "El subtítulo {} ({}) se convertirá a un formato de texto compatible.",
                        "The {} subtitle ({}) will be converted to a compatible text format.",
                        sub.codec.to_ascii_uppercase(),
                        language_name(&sub.language)
                    ),
                );
            }
        }
    }

    DirectPlayReport {
        profile_id: profile.id.clone(),
        profile_name: profile.name.clone(),
        status,
        reasons,
    }
}

/// ASS and SSA carry styles the player either draws itself or the server burns in.
pub fn is_styled_subtitle_codec(codec: &str) -> bool {
    codec.eq_ignore_ascii_case("ass") || codec.eq_ignore_ascii_case("ssa")
}

fn svec(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_filter_accepts_aliases_in_any_case() {
        for (text, expected) in [
            ("direct_play", CompatStatus::DirectPlay),
            ("DirectPlay", CompatStatus::DirectPlay),
            ("direct", CompatStatus::DirectPlay),
            ("direct-stream", CompatStatus::DirectStream),
            ("DIRECTSTREAM", CompatStatus::DirectStream),
            ("remux", CompatStatus::DirectStream),
            (" Transcode ", CompatStatus::Transcode),
            ("unknown", CompatStatus::Unknown),
            ("unverified", CompatStatus::Unknown),
        ] {
            assert_eq!(CompatStatus::parse_filter(text), Some(expected), "{text}");
        }
        assert_eq!(CompatStatus::parse_filter("playable"), None);
        assert_eq!(CompatStatus::parse_filter(""), None);
    }

    #[test]
    fn counts_add_up_per_status() {
        let report = |status| DirectPlayReport {
            profile_id: "p".to_string(),
            profile_name: "P".to_string(),
            status,
            reasons: Vec::new(),
        };
        let reports = [
            report(CompatStatus::DirectPlay),
            report(CompatStatus::Transcode),
            report(CompatStatus::Transcode),
            report(CompatStatus::DirectStream),
            report(CompatStatus::Unknown),
        ];
        assert_eq!(
            CompatCounts::tally(&reports),
            CompatCounts {
                direct_play: 1,
                direct_stream: 1,
                transcode: 2,
                unknown: 1,
                total: 5,
            }
        );
        assert_eq!(CompatCounts::tally([]), CompatCounts::default());
    }
}
