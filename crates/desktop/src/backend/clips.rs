//! Cutting clips: `muxdesk_core::clip`.

use std::path::{Path, PathBuf};

use muxdesk_core::{
    ClipPreset as CorePreset, ClipRequest as CoreRequest, ToolAvailability, export_clip,
};
use muxdesk_ui::model::*;
use muxdesk_ui::{Error, ErrorKind, Result};

use super::{Control, Service};

pub fn suggest(s: &Service, file: &FileId, preset: ClipPreset) -> Result<String> {
    let media = s.media(file)?;
    if !media.path.is_file() {
        return Err(Error::new(
            ErrorKind::NotFound,
            format!("{} does not exist", media.path.display()),
        ));
    }
    let base = suggested_path(&media.path, preset);
    Ok(free_path(&base).to_string_lossy().into_owned())
}

pub fn export(s: &Service, request: &ClipRequest, control: &Control) -> Result<ClipResult> {
    if control.cancelled() {
        return Err(ErrorKind::Cancelled.into());
    }
    let media = s.media(&request.file)?;
    let source = media.path.clone();
    if !source.is_file() {
        return Err(Error::new(
            ErrorKind::NotFound,
            format!("{} does not exist", source.display()),
        ));
    }
    if request.end_ms <= request.start_ms {
        return Err(Error::new(
            ErrorKind::Other,
            "the clip must end after it starts",
        ));
    }
    let output = PathBuf::from(request.output.trim());
    if output.as_os_str().is_empty() {
        return Err(Error::new(
            ErrorKind::Other,
            "the clip needs a path to write to",
        ));
    }
    if output == source {
        return Err(Error::new(
            ErrorKind::Other,
            "the clip cannot be written over the source video",
        ));
    }
    if output.exists() {
        return Err(Error::new(
            ErrorKind::Other,
            format!(
                "the output file already exists and will not be overwritten: {}",
                output.display()
            ),
        ));
    }
    if let Some(audio) = request.audio
        && !media
            .audio_tracks
            .iter()
            .any(|track| track.stream_index == audio)
    {
        return Err(Error::new(
            ErrorKind::Other,
            format!("there is no audio track {audio} in this video"),
        ));
    }
    let tools = ToolAvailability::detect_fast();
    if !tools.ffmpeg.available {
        return Err(Error::new(
            ErrorKind::MissingTool(Tool::Ffmpeg),
            "ffmpeg is required to export a clip.",
        ));
    }
    let core_request = CoreRequest {
        source_path: source,
        output_path: output.clone(),
        start_ms: request.start_ms,
        end_ms: request.end_ms,
        preset: core_preset(request.preset),
        audio_stream_index: request.audio,
        subtitle_stream_index: None,
        use_hw_if_available: true,
    };
    let outcome = s.speaking(request.lang, || {
        let on_progress = |fraction: f32, stage: &str| {
            control.progress(|| Progress {
                done: 0,
                total: Some(1),
                fraction: Some(fraction.clamp(0.0, 1.0)),
                item: stage.to_owned(),
            });
        };
        export_clip(
            &core_request,
            &tools,
            Some(control.flag()),
            Some(&on_progress),
        )
    });
    if outcome.cancelled || control.cancelled() {
        return Err(ErrorKind::Cancelled.into());
    }
    if !outcome.succeeded {
        let detail = outcome.error.unwrap_or_else(|| {
            if outcome.log.trim().is_empty() {
                "ffmpeg could not export the clip".to_owned()
            } else {
                outcome.log.trim().to_owned()
            }
        });
        return Err(Error::new(ErrorKind::Other, detail));
    }
    Ok(ClipResult {
        output: outcome.output_path.to_string_lossy().into_owned(),
        size_bytes: outcome.size_bytes,
        duration_ms: outcome.duration_ms,
        log: outcome.log,
    })
}

fn core_preset(preset: ClipPreset) -> CorePreset {
    match preset {
        ClipPreset::Copy => CorePreset::LosslessCopy,
        ClipPreset::Discord => CorePreset::Discord10Mb,
        ClipPreset::Vertical => CorePreset::Shorts9x16,
        ClipPreset::Compatible => CorePreset::H264VaapiSafe,
    }
}

fn preset_tag(preset: ClipPreset) -> &'static str {
    match preset {
        ClipPreset::Copy => "lossless",
        ClipPreset::Discord => "discord",
        ClipPreset::Vertical => "shorts",
        ClipPreset::Compatible => "h264",
    }
}

fn suggested_path(source: &Path, preset: ClipPreset) -> PathBuf {
    let stem = source
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "clip".to_owned());
    let ext = match preset {
        ClipPreset::Copy => source
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .filter(|e| !e.is_empty())
            .unwrap_or_else(|| "mkv".to_owned()),
        _ => "mp4".to_owned(),
    };
    let name = format!("{stem}_clip_{}.{ext}", preset_tag(preset));
    match source.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(parent) => parent.join(name),
        None => PathBuf::from(name),
    }
}

/// The first name that does not exist yet: the plain suggestion, then `_2`, `_3` and so on before
/// the extension.
fn free_path(base: &Path) -> PathBuf {
    if !base.exists() {
        return base.to_path_buf();
    }
    let parent = base.parent().unwrap_or_else(|| Path::new(""));
    let stem = base
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "clip".to_owned());
    let ext = base
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    for n in 2u32.. {
        let name = if ext.is_empty() {
            format!("{stem}_{n}")
        } else {
            format!("{stem}_{n}.{ext}")
        };
        let candidate = parent.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!()
}
