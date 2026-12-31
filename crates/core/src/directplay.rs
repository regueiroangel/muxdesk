use crate::model::{MediaFile, format_channels};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompatStatus {
    DirectPlay,
    DirectStream,
    Transcode,
}

impl CompatStatus {
    pub fn emoji(self) -> &'static str {
        match self {
            Self::DirectPlay => "🟢",
            Self::DirectStream => "🟡",
            Self::Transcode => "🔴",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::DirectPlay => "DirectPlay",
            Self::DirectStream => "Remux / Audio",
            Self::Transcode => "Transcode",
        }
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompatReason {
    pub severity: CompatStatus,
    pub category: ReasonCategory,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectPlayReport {
    pub profile_id: String,
    pub profile_name: String,
    pub status: CompatStatus,
    pub reasons: Vec<CompatReason>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectPlayProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub containers: Vec<String>,
    pub video_codecs: Vec<String>,
    pub max_video_bit_depth: u8,
    pub allow_hdr: bool,
    pub audio_codecs: Vec<String>,
    pub max_audio_channels: u8,
    pub subtitle_codecs: Vec<String>,
    #[serde(default = "default_true")]
    pub bitmap_subtitle_forces_transcode: bool,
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

pub fn builtin_profiles() -> Vec<DirectPlayProfile> {
    vec![
        DirectPlayProfile {
            id: "chrome_web".to_string(),
            name: "Chrome Web".to_string(),
            description: "Navegador Chromium/Chrome: MP4/WebM, H.264/VP9/AV1 8-bit, audio estéreo AAC/Opus/MP3.".to_string(),
            containers: svec(&["mp4", "m4v", "webm"]),
            video_codecs: svec(&["h264", "vp9", "vp8", "av1"]),
            max_video_bit_depth: 8,
            allow_hdr: false,
            audio_codecs: svec(&["aac", "opus", "mp3", "flac", "vorbis"]),
            max_audio_channels: 2,
            subtitle_codecs: svec(&["webvtt", "subrip", "ass", "ssa"]),
            bitmap_subtitle_forces_transcode: true,
        },
        DirectPlayProfile {
            id: "iphone_safari".to_string(),
            name: "iPhone / Safari".to_string(),
            description: "iOS / Safari nativo: MP4/MOV, H.264 y HEVC hasta 10-bit HDR, audio AAC/AC3/EAC3 5.1.".to_string(),
            containers: svec(&["mp4", "m4v", "mov"]),
            video_codecs: svec(&["h264", "hevc"]),
            max_video_bit_depth: 10,
            allow_hdr: true,
            audio_codecs: svec(&["aac", "ac3", "eac3", "mp3", "flac"]),
            max_audio_channels: 6,
            subtitle_codecs: svec(&["mov_text", "webvtt", "subrip"]),
            bitmap_subtitle_forces_transcode: true,
        },
        DirectPlayProfile {
            id: "generic_tv".to_string(),
            name: "TV Genérica".to_string(),
            description: "Smart TV estándar (DLNA / Jellyfin TV): MKV/MP4, H.264/HEVC 10-bit, audio hasta 5.1 (sin TrueHD 7.1 ni burn-in PGS).".to_string(),
            containers: svec(&["mkv", "mp4", "m4v", "ts"]),
            video_codecs: svec(&["h264", "hevc", "mpeg4", "vp9"]),
            max_video_bit_depth: 10,
            allow_hdr: true,
            audio_codecs: svec(&["aac", "ac3", "eac3", "dts", "mp3", "flac", "opus"]),
            max_audio_channels: 6,
            subtitle_codecs: svec(&["subrip", "ass", "ssa", "webvtt", "mov_text"]),
            bitmap_subtitle_forces_transcode: true,
        },
        DirectPlayProfile {
            id: "vaapi_modest".to_string(),
            name: "Servidor CPU Modesta / H.264 VAAPI".to_string(),
            description: "Hardware antiguo con VAAPI solo H.264 8-bit: detecta HEVC 10-bit sin HW decode, TrueHD 7.1 y subtítulos PGS/VobSub que fuerzan burn-in por CPU.".to_string(),
            containers: svec(&["mkv", "mp4", "m4v", "webm"]),
            video_codecs: svec(&["h264", "mpeg4", "vp8"]),
            max_video_bit_depth: 8,
            allow_hdr: false,
            audio_codecs: svec(&["aac", "ac3", "eac3", "opus", "mp3", "flac", "vorbis"]),
            max_audio_channels: 6,
            subtitle_codecs: svec(&["subrip", "ass", "ssa", "webvtt", "mov_text"]),
            bitmap_subtitle_forces_transcode: true,
        },
    ]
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

    let mut bump = |sev: CompatStatus, cat: ReasonCategory, msg: String| {
        if sev > status {
            status = sev;
        }
        reasons.push(CompatReason {
            severity: sev,
            category: cat,
            message: msg,
        });
    };

    // 1. Container check (unsupported container is a cheap remux = DirectStream)
    if !profile.supports_container(media.container.as_str()) {
        bump(
            CompatStatus::DirectStream,
            ReasonCategory::Container,
            format!(
                "Contenedor {} no soportado directamente → requiere remux ligero a {}",
                media.container.as_str().to_ascii_uppercase(),
                profile.containers.join("/").to_ascii_uppercase()
            ),
        );
    }

    // 2. Video check (primary video track)
    if let Some(video) = media.video_tracks.first() {
        let codec_ok = profile.supports_video_codec(&video.codec);
        let depth_exceeded = video
            .bit_depth
            .is_some_and(|bd| bd > profile.max_video_bit_depth);
        let hdr_blocked = video.hdr && !profile.allow_hdr;

        if !codec_ok {
            let depth_tag = video
                .bit_depth
                .filter(|&d| d > 8)
                .map(|d| format!(" {d}-bit"))
                .unwrap_or_default();
            bump(
                CompatStatus::Transcode,
                ReasonCategory::Video,
                format!(
                    "Vídeo {}{} sin soporte DirectPlay/HW decode en '{}' → obliga a transcodificar vídeo",
                    video.codec.to_ascii_uppercase(),
                    depth_tag,
                    profile.name
                ),
            );
        } else {
            if depth_exceeded {
                let bd = video.bit_depth.unwrap_or(10);
                bump(
                    CompatStatus::Transcode,
                    ReasonCategory::Video,
                    format!(
                        "Vídeo {} {bd}-bit supera el máximo del perfil ({}-bit) → sin HW decode, requiere transcode",
                        video.codec.to_ascii_uppercase(),
                        profile.max_video_bit_depth
                    ),
                );
            }
            if hdr_blocked {
                bump(
                    CompatStatus::Transcode,
                    ReasonCategory::Video,
                    format!(
                        "Vídeo {} HDR no soportado por '{}' → requiere tone-mapping/transcode",
                        video.codec.to_ascii_uppercase(),
                        profile.name
                    ),
                );
            }
        }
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
                format!(
                    "Audio {} {} ({}) no soportado → transcode + downmix a {}",
                    primary.codec.to_ascii_uppercase(),
                    ch_str,
                    primary.language,
                    max_ch_str
                )
            } else if !codec_ok {
                format!(
                    "Audio {} {} ({}) no soportado → transcode de audio",
                    primary.codec.to_ascii_uppercase(),
                    ch_str,
                    primary.language
                )
            } else {
                format!(
                    "Audio {} {} ({}) → downmix a máx. {}",
                    primary.codec.to_ascii_uppercase(),
                    ch_str,
                    primary.language,
                    max_ch_str
                )
            };
            if any_compatible {
                detail.push_str(" (hay otra pista de audio compatible)");
            }
            bump(CompatStatus::DirectStream, ReasonCategory::Audio, detail);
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
                    format!(
                        "Subtítulo {} ({}) obliga a quemar vídeo con la CPU (burn-in)",
                        sub.codec.to_ascii_uppercase(),
                        sub.language
                    ),
                );
            } else {
                bump(
                    CompatStatus::DirectStream,
                    ReasonCategory::Subtitle,
                    format!(
                        "Subtítulo bitmap {} ({}) presente: si se selecciona forzará burn-in por CPU",
                        sub.codec.to_ascii_uppercase(),
                        sub.language
                    ),
                );
            }
        } else if !sub.is_bitmap
            && !profile.supports_subtitle_codec(&sub.codec)
            && sub.flags.default
        {
            bump(
                CompatStatus::DirectStream,
                ReasonCategory::Subtitle,
                format!(
                    "Subtítulo {} ({}) requiere conversión ligera de texto para '{}'",
                    sub.codec.to_ascii_uppercase(),
                    sub.language,
                    profile.name
                ),
            );
        }
    }

    DirectPlayReport {
        profile_id: profile.id.clone(),
        profile_name: profile.name.clone(),
        status,
        reasons,
    }
}

fn svec(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}
