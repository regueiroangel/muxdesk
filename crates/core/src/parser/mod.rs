pub mod ebml;
pub mod mp4;
mod reader;

use crate::model::{
    AudioTrack, ChromaFormat, ContainerKind, MediaFile, ParserSource, SubtitleTrack, TrackFlags,
    VideoTrack, is_bitmap_subtitle_codec, normalize_language,
};
use serde::Deserialize;
use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

/// Inspect a single media file using native pure-Rust container parsers (MKV/WebM/MP4/MOV),
/// falling back to `ffprobe` ONLY if native parsing is unsupported, fails or finds no tracks and
/// `allow_ffprobe_fallback` is true.
pub fn inspect_media_file(path: &Path, allow_ffprobe_fallback: bool) -> Result<MediaFile, String> {
    let meta = fs::metadata(path).map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
    let size_bytes = meta.len();
    let mtime_secs = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    inspect_media_file_with_meta(path, size_bytes, mtime_secs, allow_ffprobe_fallback)
}

pub(crate) fn inspect_media_file_with_meta(
    path: &Path,
    size_bytes: u64,
    mtime_secs: i64,
    allow_ffprobe_fallback: bool,
) -> Result<MediaFile, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let native_result = match ext.as_str() {
        "mkv" | "mka" | "mks" | "webm" => Some(ebml::parse_ebml(path, size_bytes, mtime_secs)),
        "mp4" | "m4v" | "mov" | "m4a" => Some(mp4::parse_mp4(path, size_bytes, mtime_secs)),
        _ => None,
    };

    match native_result {
        Some(Ok(media)) if allow_ffprobe_fallback && has_no_tracks(&media) => {
            Ok(probe_or_keep(media, || {
                probe_with_ffprobe(path, size_bytes, mtime_secs)
            }))
        }
        Some(Ok(media)) => Ok(media),
        Some(Err(native_err)) => {
            if allow_ffprobe_fallback
                && let Ok(mut probed) = probe_with_ffprobe(path, size_bytes, mtime_secs)
            {
                probed.parse_warning = Some(format!("Native parser fallback: {native_err}"));
                return Ok(probed);
            }
            Err(native_err)
        }
        None => {
            if allow_ffprobe_fallback {
                probe_with_ffprobe(path, size_bytes, mtime_secs)
            } else {
                Err(format!(
                    "Unsupported container '.{ext}' without ffprobe fallback"
                ))
            }
        }
    }
}

fn has_no_tracks(media: &MediaFile) -> bool {
    media.video_tracks.is_empty()
        && media.audio_tracks.is_empty()
        && media.subtitle_tracks.is_empty()
}

/// Second opinion about a file where the native parser saw no tracks. Its result stays
/// when `ffprobe` finds none either.
fn probe_or_keep(
    native: MediaFile,
    probe: impl FnOnce() -> Result<MediaFile, String>,
) -> MediaFile {
    match probe() {
        Ok(mut probed) if !has_no_tracks(&probed) => {
            probed.parse_warning = Some("Native parser fallback: no tracks found".to_string());
            probed
        }
        _ => native,
    }
}

#[derive(Deserialize)]
struct FfprobeOutput {
    #[serde(default)]
    streams: Vec<FfprobeStream>,
    format: Option<FfprobeFormat>,
}

#[derive(Deserialize)]
struct FfprobeFormat {
    duration: Option<String>,
    #[serde(default)]
    tags: std::collections::HashMap<String, String>,
}

#[derive(Deserialize)]
struct FfprobeStream {
    index: u32,
    codec_type: Option<String>,
    codec_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    channels: Option<u8>,
    sample_rate: Option<String>,
    bits_per_raw_sample: Option<String>,
    pix_fmt: Option<String>,
    profile: Option<String>,
    color_transfer: Option<String>,
    #[serde(default)]
    disposition: FfprobeDisposition,
    #[serde(default)]
    tags: std::collections::HashMap<String, String>,
}

#[derive(Default, Deserialize)]
struct FfprobeDisposition {
    #[serde(default)]
    default: i32,
    #[serde(default)]
    forced: i32,
    #[serde(default)]
    comment: i32,
    #[serde(default)]
    hearing_impaired: i32,
    #[serde(default)]
    visual_impaired: i32,
    #[serde(default)]
    original: i32,
    #[serde(default)]
    dub: i32,
    #[serde(default)]
    attached_pic: i32,
}

pub fn probe_with_ffprobe(
    path: &Path,
    size_bytes: u64,
    mtime_secs: i64,
) -> Result<MediaFile, String> {
    let output = crate::tools::command(
        crate::tools::find_in_path("ffprobe").unwrap_or_else(|| "ffprobe".into()),
    )
    .args([
        "-v",
        "quiet",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
    ])
    .arg(path)
    .output()
    .map_err(|e| format!("failed to run ffprobe: {e}"))?;

    if !output.status.success() {
        return Err(format!("ffprobe exited with status {}", output.status));
    }

    let parsed: FfprobeOutput =
        serde_json::from_slice(&output.stdout).map_err(|e| format!("invalid ffprobe JSON: {e}"))?;

    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let container = ContainerKind::from_extension(ext);
    let duration_ms = parsed
        .format
        .as_ref()
        .and_then(|f| f.duration.as_deref())
        .and_then(|s| s.parse::<f64>().ok())
        .map(|secs| (secs * 1000.0).round() as u64);
    let title = parsed
        .format
        .as_ref()
        .and_then(|f| f.tags.get("title").cloned());

    let mut video_tracks = Vec::new();
    let mut audio_tracks = Vec::new();
    let mut subtitle_tracks = Vec::new();

    for st in parsed.streams {
        let codec_raw = st
            .codec_name
            .clone()
            .unwrap_or_else(|| "unknown".to_string());
        let codec = normalize_ffprobe_codec(&codec_raw);
        let lang_raw = st
            .tags
            .get("language")
            .or_else(|| st.tags.get("LANGUAGE"))
            .map(String::as_str)
            .unwrap_or("und");
        let language = normalize_language(lang_raw);
        let track_title = st
            .tags
            .get("title")
            .or_else(|| st.tags.get("TITLE"))
            .cloned()
            .filter(|s| !s.is_empty());
        let flags = TrackFlags {
            default: st.disposition.default != 0,
            forced: st.disposition.forced != 0,
            enabled: true,
            commentary: st.disposition.comment != 0,
            hearing_impaired: st.disposition.hearing_impaired != 0,
            visual_impaired: st.disposition.visual_impaired != 0,
            original: st.disposition.original != 0,
            dub: st.disposition.dub != 0,
        };

        match st.codec_type.as_deref() {
            // Cover art, not something to play.
            Some("video") if st.disposition.attached_pic != 0 => {}
            Some("video") => {
                let mut bit_depth = st
                    .bits_per_raw_sample
                    .as_deref()
                    .and_then(|s| s.parse::<u8>().ok())
                    .or_else(|| infer_bit_depth_from_pix_fmt(st.pix_fmt.as_deref()));
                let mut chroma = infer_chroma_from_pix_fmt(st.pix_fmt.as_deref());
                if bit_depth.is_none() || chroma.is_none() {
                    let fixed_420 = matches!(codec.as_str(), "vp8" | "mpeg4")
                        || (codec == "mpeg2" && mpeg2_profile_allows_420(st.profile.as_deref()));
                    if fixed_420 {
                        bit_depth = Some(8);
                        chroma = Some(ChromaFormat::Yuv420);
                    }
                }
                let hdr = matches!(
                    st.color_transfer.as_deref(),
                    Some("smpte2084" | "arib-std-b67")
                );
                let stream_index = video_tracks.len() as u32;
                video_tracks.push(VideoTrack {
                    track_index: st.index,
                    stream_index,
                    track_number: st.index + 1,
                    codec,
                    codec_raw,
                    width: st.width,
                    height: st.height,
                    bit_depth,
                    chroma,
                    hdr,
                    fps: None,
                    language,
                    title: track_title,
                    flags,
                });
            }
            Some("audio") => {
                let stream_index = audio_tracks.len() as u32;
                audio_tracks.push(AudioTrack {
                    track_index: st.index,
                    stream_index,
                    track_number: st.index + 1,
                    codec,
                    codec_raw,
                    channels: st.channels,
                    sample_rate: st.sample_rate.as_deref().and_then(|s| s.parse().ok()),
                    bit_depth: None,
                    language,
                    title: track_title,
                    flags,
                });
            }
            Some("subtitle") => {
                let is_bitmap = is_bitmap_subtitle_codec(&codec);
                let stream_index = subtitle_tracks.len() as u32;
                subtitle_tracks.push(SubtitleTrack {
                    track_index: st.index,
                    stream_index,
                    track_number: st.index + 1,
                    codec,
                    codec_raw,
                    is_bitmap,
                    language,
                    title: track_title,
                    flags,
                });
            }
            _ => {}
        }
    }

    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();

    Ok(MediaFile {
        path: path.to_path_buf(),
        file_name,
        size_bytes,
        mtime_secs,
        container,
        duration_ms,
        title,
        video_tracks,
        audio_tracks,
        subtitle_tracks,
        attachments: Vec::new(),
        external_subtitles: Vec::new(),
        chapter_count: None,
        attachment_count: None,
        parser_source: ParserSource::FfprobeFallback,
        parse_warning: None,
    })
}

fn normalize_ffprobe_codec(raw: &str) -> String {
    match raw.to_ascii_lowercase().as_str() {
        "hdmv_pgs_subtitle" => "pgs".to_string(),
        "dvd_subtitle" => "vobsub".to_string(),
        "dvb_subtitle" => "dvbsub".to_string(),
        "srt" => "subrip".to_string(),
        other => other.to_string(),
    }
}

fn infer_bit_depth_from_pix_fmt(pix_fmt: Option<&str>) -> Option<u8> {
    let pf = pix_fmt?;
    if pf.contains("16le") || pf.contains("16be") || pf.contains("p016") {
        Some(16)
    } else if pf.contains("12le") || pf.contains("12be") || pf.contains("p012") {
        Some(12)
    } else if pf.contains("10le") || pf.contains("10be") || pf.contains("p010") {
        Some(10)
    } else {
        Some(8)
    }
}

fn mpeg2_profile_allows_420(profile: Option<&str>) -> bool {
    let Some(profile) = profile else {
        return false;
    };
    let p = profile.to_ascii_lowercase();
    p.contains("simple") || p.contains("main")
}

fn infer_chroma_from_pix_fmt(pix_fmt: Option<&str>) -> Option<ChromaFormat> {
    let pf = pix_fmt?.to_ascii_lowercase();
    if pf.starts_with("gray") || pf.starts_with("mono") || pf.starts_with("y8") || pf == "y10" {
        return Some(ChromaFormat::Monochrome);
    }
    if pf.contains("444") || pf.starts_with("gbr") || pf.starts_with("rgb") || pf.starts_with("bgr")
    {
        return Some(ChromaFormat::Yuv444);
    }
    if pf.contains("422") || pf.contains("nv16") || pf.contains("nv20") || pf.contains("y210") {
        return Some(ChromaFormat::Yuv422);
    }
    if pf.contains("420")
        || pf.contains("nv12")
        || pf.contains("nv21")
        || pf.contains("p010")
        || pf.contains("p012")
        || pf.contains("p016")
    {
        return Some(ChromaFormat::Yuv420);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn media(source: ParserSource, subtitles: usize) -> MediaFile {
        let track = SubtitleTrack {
            track_index: 0,
            stream_index: 0,
            track_number: 1,
            codec: "subrip".into(),
            codec_raw: "subrip".into(),
            is_bitmap: false,
            language: "und".into(),
            title: None,
            flags: TrackFlags::default(),
        };
        MediaFile {
            path: "/generated/a.mkv".into(),
            file_name: "a.mkv".into(),
            size_bytes: 1,
            mtime_secs: 1,
            container: ContainerKind::Mkv,
            duration_ms: None,
            title: None,
            video_tracks: Vec::new(),
            audio_tracks: Vec::new(),
            subtitle_tracks: vec![track; subtitles],
            attachments: Vec::new(),
            external_subtitles: Vec::new(),
            chapter_count: None,
            attachment_count: None,
            parser_source: source,
            parse_warning: None,
        }
    }

    #[test]
    fn a_file_without_native_tracks_uses_ffprobe_when_it_knows_more() {
        let native = || media(ParserSource::NativeEbml, 0);
        let probed = probe_or_keep(native(), || Ok(media(ParserSource::FfprobeFallback, 1)));
        assert_eq!(probed.parser_source, ParserSource::FfprobeFallback);
        assert!(probed.parse_warning.is_some());

        for useless in [
            Ok(media(ParserSource::FfprobeFallback, 0)),
            Err("no ffprobe".to_string()),
        ] {
            assert_eq!(probe_or_keep(native(), || useless), native());
        }
    }
}
