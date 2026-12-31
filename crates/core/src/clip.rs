use crate::tools::ToolAvailability;
use crate::{tr, ts};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

/// Maximum total bitrate budget for the Discord preset (~9.2 MiB target, safely under 10 MB).
const DISCORD_TARGET_BYTES: f64 = 9.2 * 1024.0 * 1024.0;
/// Room for the MP4 index, which grows with the duration and not with the bitrate: about
/// 13 kbps at 60 fps.
const DISCORD_CONTAINER_KBPS: u32 = 16;
/// 4:2:0 video needs even dimensions.
const EVEN_SIZE_FILTER: &str = "scale=trunc(iw/2)*2:trunc(ih/2)*2";
const VAAPI_DEVICE: &str = "/dev/dri/renderD128";
type ProgressCallback<'a> = &'a (dyn Fn(f32, &str) + Send + Sync);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClipPreset {
    /// Stream copy with no re-encoding (`-c copy`).
    LosslessCopy,
    /// H.264 + AAC MP4 auto-sized to stay safely under 10 MB.
    Discord10Mb,
    /// 1080x1920 vertical center-crop/scale H.264 + AAC MP4 with `+faststart`.
    Shorts9x16,
    /// Universal 8-bit yuv420p H.264 + AAC 2.0 MP4, VAAPI when available else libx264.
    H264VaapiSafe,
}

impl ClipPreset {
    pub fn label(self) -> &'static str {
        match self {
            Self::LosslessCopy => ts!("Copia sin pérdida", "Lossless copy"),
            Self::Discord10Mb => "Discord (<10 MB)",
            Self::Shorts9x16 => "Shorts 9:16",
            Self::H264VaapiSafe => "H.264 compatible",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ClipRequest {
    pub source_path: PathBuf,
    pub output_path: PathBuf,
    pub start_ms: u64,
    pub end_ms: u64,
    pub preset: ClipPreset,
    /// Optional selected audio stream (0-based among audio streams); defaults to the first.
    pub audio_stream_index: Option<u32>,
    /// Optional subtitle stream (0-based among subtitle streams) kept for lossless copy.
    pub subtitle_stream_index: Option<u32>,
    pub use_hw_if_available: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClipOutcome {
    pub output_path: PathBuf,
    pub size_bytes: u64,
    pub duration_ms: u64,
    pub preset: ClipPreset,
    pub command_preview: String,
    pub succeeded: bool,
    pub cancelled: bool,
    pub log: String,
    pub error: Option<String>,
}

/// Compute `(video_kbps, audio_kbps)` for the Discord 10 MB preset.
///
/// Long clips give up audio first, down to 32 kbps, and then video quality, so that the
/// result always fits.
pub fn discord_bitrates(duration_ms: u64) -> (u32, u32) {
    let duration_secs = (duration_ms as f64 / 1000.0).max(0.5);
    let target_kbps = (DISCORD_TARGET_BYTES * 8.0 / duration_secs / 1000.0) as u32;
    let total_kbps = target_kbps.saturating_sub(DISCORD_CONTAINER_KBPS).max(2);
    let full_audio = if duration_ms > 180_000 { 64 } else { 96 };
    let audio_kbps = if total_kbps >= full_audio + 150 {
        full_audio
    } else {
        // Past about 14 minutes not even 32 + 40 kbps fit, so both keep shrinking.
        (total_kbps / 4).clamp(32, full_audio).min(total_kbps / 2)
    };
    ((total_kbps - audio_kbps).min(8000), audio_kbps)
}

/// Build ffmpeg arguments for a clip. If `prefer_vaapi` is true (and the preset supports it)
/// a VAAPI encode pipeline is generated.
pub fn build_clip_args(req: &ClipRequest, temp_output: &Path, prefer_vaapi: bool) -> Vec<String> {
    let duration_ms = req.end_ms.saturating_sub(req.start_ms);
    let start = format_seconds(req.start_ms);
    let duration = format_seconds(duration_ms);
    let audio_selector = req.audio_stream_index.map(|i| format!("0:a:{i}?"));

    let mut args: Vec<String> = vec![
        "-y".to_string(),
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "warning".to_string(),
        "-nostdin".to_string(),
        "-progress".to_string(),
        "pipe:1".to_string(),
        "-nostats".to_string(),
        "-ss".to_string(),
        start,
    ];
    if prefer_vaapi && req.preset == ClipPreset::H264VaapiSafe {
        args.push("-vaapi_device".to_string());
        args.push(VAAPI_DEVICE.to_string());
    }
    args.push("-i".to_string());
    args.push(req.source_path.to_string_lossy().into_owned());
    args.push("-t".to_string());
    args.push(duration);

    match req.preset {
        ClipPreset::LosslessCopy => {
            args.push("-map".to_string());
            args.push("0:v?".to_string());
            args.push("-map".to_string());
            args.push(audio_selector.unwrap_or_else(|| "0:a?".to_string()));
            if let Some(sub_idx) = req.subtitle_stream_index {
                args.push("-map".to_string());
                args.push(format!("0:s:{sub_idx}?"));
            } else {
                args.push("-map".to_string());
                args.push("0:s?".to_string());
            }
            args.push("-c".to_string());
            args.push("copy".to_string());
            args.push("-avoid_negative_ts".to_string());
            args.push("make_zero".to_string());
        }
        ClipPreset::Discord10Mb => {
            let (vkbps, akbps) = discord_bitrates(duration_ms);
            let audio = req.audio_stream_index.unwrap_or(0);
            args.extend([
                "-map".to_string(),
                "0:v:0?".to_string(),
                "-map".to_string(),
                format!("0:a:{audio}?"),
                "-vf".to_string(),
                EVEN_SIZE_FILTER.to_string(),
                "-c:v".to_string(),
                "libx264".to_string(),
                "-preset".to_string(),
                "veryfast".to_string(),
                "-pix_fmt".to_string(),
                "yuv420p".to_string(),
                "-b:v".to_string(),
                format!("{vkbps}k"),
                "-maxrate".to_string(),
                format!("{vkbps}k"),
                "-bufsize".to_string(),
                format!("{}k", vkbps.saturating_mul(2)),
                "-c:a".to_string(),
                "aac".to_string(),
                "-b:a".to_string(),
                format!("{akbps}k"),
                "-ac".to_string(),
                "2".to_string(),
            ]);
        }
        ClipPreset::Shorts9x16 => {
            let audio = req.audio_stream_index.unwrap_or(0);
            args.extend([
                "-map".to_string(),
                "0:v:0?".to_string(),
                "-map".to_string(),
                format!("0:a:{audio}?"),
                "-vf".to_string(),
                "scale=1080:1920:force_original_aspect_ratio=increase,crop=1080:1920".to_string(),
                "-c:v".to_string(),
                "libx264".to_string(),
                "-preset".to_string(),
                "veryfast".to_string(),
                "-crf".to_string(),
                "20".to_string(),
                "-maxrate".to_string(),
                "8000k".to_string(),
                "-bufsize".to_string(),
                "16000k".to_string(),
                "-pix_fmt".to_string(),
                "yuv420p".to_string(),
                "-c:a".to_string(),
                "aac".to_string(),
                "-b:a".to_string(),
                "160k".to_string(),
                "-ac".to_string(),
                "2".to_string(),
            ]);
        }
        ClipPreset::H264VaapiSafe => {
            let audio = req.audio_stream_index.unwrap_or(0);
            args.push("-map".to_string());
            args.push("0:v:0?".to_string());
            args.push("-map".to_string());
            args.push(format!("0:a:{audio}?"));
            if prefer_vaapi {
                args.extend([
                    "-vf".to_string(),
                    // Before the upload: odd sizes do not fit in an nv12 surface either.
                    format!("{EVEN_SIZE_FILTER},format=nv12,hwupload"),
                    "-c:v".to_string(),
                    "h264_vaapi".to_string(),
                    "-qp".to_string(),
                    "20".to_string(),
                ]);
            } else {
                args.extend([
                    "-vf".to_string(),
                    EVEN_SIZE_FILTER.to_string(),
                    "-c:v".to_string(),
                    "libx264".to_string(),
                    "-preset".to_string(),
                    "veryfast".to_string(),
                    "-crf".to_string(),
                    "20".to_string(),
                    "-profile:v".to_string(),
                    "high".to_string(),
                    "-level".to_string(),
                    "4.1".to_string(),
                    "-pix_fmt".to_string(),
                    "yuv420p".to_string(),
                ]);
            }
            args.extend([
                "-c:a".to_string(),
                "aac".to_string(),
                "-b:a".to_string(),
                "160k".to_string(),
                "-ac".to_string(),
                "2".to_string(),
            ]);
        }
    }
    if is_mp4_output(&req.output_path) {
        args.push("-movflags".to_string());
        args.push("+faststart".to_string());
    }
    args.push(temp_output.to_string_lossy().into_owned());
    args
}

/// Export a clip to `req.output_path`.
///
/// Writes to a temporary file alongside the destination and atomically renames it on success.
/// Supports cancellation through `cancel` and streams progress through `on_progress`
/// as `(fraction, status_text)`.
pub fn export_clip(
    req: &ClipRequest,
    tools: &ToolAvailability,
    cancel: Option<&AtomicBool>,
    on_progress: Option<ProgressCallback<'_>>,
) -> ClipOutcome {
    let duration_ms = req.end_ms.saturating_sub(req.start_ms);
    let fail = |command_preview: String, log: String, error: String, cancelled: bool| ClipOutcome {
        output_path: req.output_path.clone(),
        size_bytes: 0,
        duration_ms,
        preset: req.preset,
        command_preview,
        succeeded: false,
        cancelled,
        log,
        error: Some(error),
    };

    if req.end_ms <= req.start_ms {
        return fail(
            String::new(),
            String::new(),
            ts!(
                "El rango del clip es inválido: end_ms debe ser mayor que start_ms.",
                "Invalid clip range: the end must come after the start."
            )
            .to_string(),
            false,
        );
    }
    if !tools.ffmpeg.available {
        return fail(
            String::new(),
            String::new(),
            ts!(
                "ffmpeg no está disponible en el sistema.",
                "ffmpeg is not available on this system."
            )
            .to_string(),
            false,
        );
    }
    if !req.source_path.is_file() {
        return fail(
            String::new(),
            String::new(),
            tr!(
                "el vídeo de origen no existe: {}",
                "source video does not exist: {}",
                req.source_path.display()
            ),
            false,
        );
    }
    if req.output_path == req.source_path {
        return fail(
            String::new(),
            String::new(),
            ts!(
                "la ruta de salida del clip no puede ser el archivo de origen.",
                "the clip output path cannot be the source file."
            )
            .to_string(),
            false,
        );
    }
    if req.output_path.exists() {
        return fail(
            String::new(),
            String::new(),
            tr!(
                "el archivo de salida ya existe y no se sobrescribirá: {}",
                "output file already exists and will not be overwritten: {}",
                req.output_path.display()
            ),
            false,
        );
    }
    if let Some(parent) = req.output_path.parent()
        && !parent.as_os_str().is_empty()
        && let Err(e) = fs::create_dir_all(parent)
    {
        return fail(
            String::new(),
            String::new(),
            tr!(
                "no se pudo crear el directorio destino {}: {e}",
                "could not create output directory {}: {e}",
                parent.display()
            ),
            false,
        );
    }
    if is_cancelled(cancel) {
        return fail(
            String::new(),
            String::new(),
            ts!(
                "Operación cancelada por el usuario.",
                "Cancelled by the user."
            )
            .to_string(),
            true,
        );
    }

    let ffmpeg = tools
        .ffmpeg
        .path
        .clone()
        .unwrap_or_else(|| PathBuf::from("ffmpeg"));
    let temp_output = build_clip_temp_path(&req.output_path);
    let temp_dir = temp_output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let source_bytes = fs::metadata(&req.source_path).map(|m| m.len()).unwrap_or(0);
    if let Err(space_err) = crate::remux::ensure_sufficient_free_space(
        temp_dir,
        crate::remux::estimated_temp_space(source_bytes),
    ) {
        return fail(String::new(), String::new(), space_err, false);
    }

    let vaapi_requested = req.preset == ClipPreset::H264VaapiSafe
        && req.use_hw_if_available
        && Path::new(VAAPI_DEVICE).exists();

    let first_use_vaapi = vaapi_requested;
    let mut args = build_clip_args(req, &temp_output, first_use_vaapi);
    let mut command_preview = format!("{} {}", ffmpeg.display(), shell_preview(&args));

    if let Some(cb) = on_progress {
        cb(
            0.0,
            &tr!(
                "Exportando clip ({})...",
                "Exporting clip ({})...",
                req.preset.label()
            ),
        );
    }

    let mut result = run_ffmpeg(
        &ffmpeg,
        &args,
        cancel,
        on_progress,
        duration_ms,
        &temp_output,
    );

    // Automatic one-time libx264 fallback if the VAAPI pipeline fails at runtime.
    if first_use_vaapi && !result.cancelled && !result.succeeded {
        let _ = fs::remove_file(&temp_output);
        if is_cancelled(cancel) {
            return fail(
                command_preview,
                result.log,
                ts!(
                    "Operación cancelada por el usuario.",
                    "Cancelled by the user."
                )
                .to_string(),
                true,
            );
        }
        args = build_clip_args(req, &temp_output, false);
        command_preview = format!("{} {}", ffmpeg.display(), shell_preview(&args));
        result = run_ffmpeg(
            &ffmpeg,
            &args,
            cancel,
            on_progress,
            duration_ms,
            &temp_output,
        );
    }

    if result.cancelled {
        let _ = fs::remove_file(&temp_output);
        return fail(
            command_preview,
            result.log,
            ts!(
                "Operación cancelada por el usuario.",
                "Cancelled by the user."
            )
            .to_string(),
            true,
        );
    }

    if !result.succeeded {
        let _ = fs::remove_file(&temp_output);
        let detail = result.log.lines().last().unwrap_or("").trim().to_string();
        let message = if detail.is_empty() {
            tr!(
                "ffmpeg falló al exportar el clip (exit={:?}).",
                "ffmpeg failed to export the clip (exit={:?}).",
                result.exit_code
            )
        } else {
            tr!(
                "ffmpeg falló al exportar el clip: {detail}",
                "ffmpeg failed to export the clip: {detail}"
            )
        };
        return fail(command_preview, result.log, message, false);
    }

    // Validate that a non-empty output was actually produced.
    match fs::metadata(&temp_output) {
        Ok(meta) if meta.len() > 0 => {}
        Ok(_) => {
            let _ = fs::remove_file(&temp_output);
            return fail(
                command_preview,
                result.log,
                ts!(
                    "El archivo de clip generado está vacío (0 bytes).",
                    "The exported clip is empty (0 bytes)."
                )
                .to_string(),
                false,
            );
        }
        Err(e) => {
            let _ = fs::remove_file(&temp_output);
            return fail(
                command_preview,
                result.log,
                tr!(
                    "No se encontró el archivo temporal generado: {e}",
                    "The temporary output file was not found: {e}"
                ),
                false,
            );
        }
    }

    if is_cancelled(cancel) {
        let _ = fs::remove_file(&temp_output);
        return fail(
            command_preview,
            result.log,
            ts!(
                "Operación cancelada por el usuario.",
                "Cancelled by the user."
            )
            .to_string(),
            true,
        );
    }

    if let Err(publish_err) = publish_clip_output(&temp_output, &req.output_path) {
        let _ = fs::remove_file(&temp_output);
        return fail(command_preview, result.log, publish_err, false);
    }

    let size_bytes = fs::metadata(&req.output_path).map(|m| m.len()).unwrap_or(0);

    if let Some(cb) = on_progress {
        cb(1.0, ts!("Clip exportado", "Clip exported"));
    }

    ClipOutcome {
        output_path: req.output_path.clone(),
        size_bytes,
        duration_ms,
        preset: req.preset,
        command_preview,
        succeeded: true,
        cancelled: false,
        log: result.log,
        error: None,
    }
}

struct RunResult {
    succeeded: bool,
    cancelled: bool,
    exit_code: Option<i32>,
    log: String,
}

fn run_ffmpeg(
    ffmpeg: &Path,
    args: &[String],
    cancel: Option<&AtomicBool>,
    on_progress: Option<ProgressCallback<'_>>,
    duration_ms: u64,
    _temp_output: &Path,
) -> RunResult {
    let mut child = match crate::tools::command(ffmpeg)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            return RunResult {
                succeeded: false,
                cancelled: false,
                exit_code: None,
                log: tr!(
                    "No se pudo lanzar {}: {e}",
                    "Could not start {}: {e}",
                    ffmpeg.display()
                ),
            };
        }
    };

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let stderr_handle = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(stream) = stderr {
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                buf.push_str(&line);
                buf.push('\n');
            }
        }
        buf
    });

    let duration_us = duration_ms.saturating_mul(1000).max(1);
    let lang = crate::i18n::lang();
    let (stdout_log, status, cancelled) = thread::scope(|scope| {
        let stdout_handle = scope.spawn(move || {
            let mut log = String::new();
            if let Some(stream) = stdout {
                for line in BufReader::new(stream).lines().map_while(Result::ok) {
                    if let Some(val) = line.strip_prefix("out_time_us=")
                        && let Ok(us) = val.trim().parse::<u64>()
                    {
                        let frac = (us as f32 / duration_us as f32).clamp(0.0, 0.99);
                        if let Some(cb) = on_progress {
                            cb(
                                frac,
                                &crate::i18n::with_lang(lang, || {
                                    tr!(
                                        "Exportando {}%",
                                        "Exporting {}%",
                                        (frac * 100.0).round() as u32
                                    )
                                }),
                            );
                        }
                    } else if !is_progress_key(&line) {
                        log.push_str(&line);
                        log.push('\n');
                    }
                }
            }
            log
        });

        let mut cancelled = false;
        let status = loop {
            if is_cancelled(cancel) {
                cancelled = true;
                let _ = child.kill();
                break child.wait();
            }
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) => thread::sleep(Duration::from_millis(20)),
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(e);
                }
            }
        };
        let log = stdout_handle.join().unwrap_or_default();
        (log, status, cancelled)
    });
    let stderr_log = stderr_handle.join().unwrap_or_default();
    let full_log = format!("{stdout_log}{stderr_log}").trim().to_string();

    if cancelled || is_cancelled(cancel) {
        return RunResult {
            succeeded: false,
            cancelled: true,
            exit_code: status.ok().and_then(|s| s.code()),
            log: full_log,
        };
    }

    let exit_code = status.as_ref().ok().and_then(|s| s.code());
    RunResult {
        succeeded: status.map(|s| s.success()).unwrap_or(false),
        cancelled: false,
        exit_code,
        log: full_log,
    }
}

fn is_progress_key(line: &str) -> bool {
    const KEYS: &[&str] = &[
        "frame=",
        "fps=",
        "stream_",
        "bitrate=",
        "total_size=",
        "out_time",
        "dup_frames=",
        "drop_frames=",
        "speed=",
        "progress=",
    ];
    KEYS.iter().any(|k| line.starts_with(k))
}

fn publish_clip_output(temp_output: &Path, output_path: &Path) -> Result<(), String> {
    publish_clip_output_with(temp_output, output_path, |src, dst| fs::hard_link(src, dst))
}

fn publish_clip_output_with<F>(
    temp_output: &Path,
    output_path: &Path,
    try_hard_link: F,
) -> Result<(), String>
where
    F: FnOnce(&Path, &Path) -> io::Result<()>,
{
    match try_hard_link(temp_output, output_path) {
        Ok(()) => {
            let _ = fs::remove_file(temp_output);
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(tr!(
            "el archivo de salida ya existe y no se sobrescribirá: {}",
            "output file already exists and will not be overwritten: {}",
            output_path.display()
        )),
        Err(_) => publish_clip_output_copy(temp_output, output_path),
    }
}

fn publish_clip_output_copy(temp_output: &Path, output_path: &Path) -> Result<(), String> {
    let mut destination = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output_path)
        .map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                tr!(
                    "el archivo de salida ya existe y no se sobrescribirá: {}",
                    "output file already exists and will not be overwritten: {}",
                    output_path.display()
                )
            } else {
                tr!(
                    "No se pudo crear el destino del clip sin sobrescribir: {e}",
                    "Could not create the clip without overwriting: {e}"
                )
            }
        })?;
    let copy_result = (|| -> io::Result<()> {
        let mut source = File::open(temp_output)?;
        io::copy(&mut source, &mut destination)?;
        destination.flush()?;
        Ok(())
    })();
    drop(destination);
    if let Err(e) = copy_result {
        let _ = fs::remove_file(output_path);
        return Err(tr!(
            "No se pudo copiar el clip al destino sin usar hard links: {e}",
            "Could not copy the clip to its destination: {e}"
        ));
    }
    let _ = fs::remove_file(temp_output);
    Ok(())
}

fn build_clip_temp_path(output_path: &Path) -> PathBuf {
    let parent = output_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stem = output_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "clip".to_string());
    let ext = output_path
        .extension()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "mp4".to_string());
    let unique = crate::fsutil::unique_suffix();
    parent.join(format!(".{stem}.muxdesk.clip.tmp.{unique}.{ext}"))
}

fn is_mp4_output(path: &Path) -> bool {
    path.extension()
        .map(|e| {
            let e = e.to_string_lossy().to_ascii_lowercase();
            e == "mp4" || e == "m4v" || e == "mov"
        })
        .unwrap_or(true)
}

fn format_seconds(ms: u64) -> String {
    format!("{}.{:03}", ms / 1000, ms % 1000)
}

fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|c| c.load(Ordering::Relaxed))
}

fn shell_preview(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            if a.contains(' ') || a.contains('\'') || a.contains('"') {
                format!("{a:?}")
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn discord_bitrate_fits_budget() {
        for duration_ms in [5_000u64, 30_000, 60_000, 120_000, 240_000] {
            let (v, a) = discord_bitrates(duration_ms);
            let total_kbps = (v + a) as f64;
            let estimated_bytes = total_kbps * 1000.0 / 8.0 * (duration_ms as f64 / 1000.0);
            assert!(
                estimated_bytes < 9.8 * 1024.0 * 1024.0,
                "duration {duration_ms}ms estimated {estimated_bytes}"
            );
            assert!((150..=8000).contains(&v));
        }
    }

    #[test]
    fn long_discord_clips_stay_under_ten_megabytes() {
        for secs in [181u64, 360, 400, 600, 800, 1800, 7200] {
            let (video, audio) = discord_bitrates(secs * 1000);
            let bytes = u64::from(video + audio) * 1000 / 8 * secs;
            assert!(bytes < 10_000_000, "{secs} s takes {bytes} bytes");
            assert!(video > 0 && audio > 0);
            if secs <= 800 {
                assert!(video >= 40 && audio >= 32, "{secs} s: {video}+{audio} kbps");
            }
        }
    }

    #[test]
    fn faststart_is_only_for_mp4_and_encodes_have_even_sizes() {
        for preset in [
            ClipPreset::LosslessCopy,
            ClipPreset::Discord10Mb,
            ClipPreset::Shorts9x16,
            ClipPreset::H264VaapiSafe,
        ] {
            for (ext, vaapi) in [("mkv", false), ("mp4", false), ("mkv", true), ("mp4", true)] {
                let req = ClipRequest {
                    source_path: PathBuf::from("/tmp/in.mkv"),
                    output_path: PathBuf::from(format!("/tmp/out.{ext}")),
                    start_ms: 0,
                    end_ms: 2000,
                    preset,
                    audio_stream_index: None,
                    subtitle_stream_index: None,
                    use_hw_if_available: vaapi,
                };
                let temp = build_clip_temp_path(&req.output_path);
                let args = build_clip_args(&req, &temp, vaapi).join(" ");
                assert_eq!(
                    args.contains("-movflags +faststart"),
                    ext == "mp4",
                    "{preset:?} {ext}: {args}"
                );
                if matches!(preset, ClipPreset::Discord10Mb | ClipPreset::H264VaapiSafe) {
                    assert!(args.contains(EVEN_SIZE_FILTER), "{preset:?}: {args}");
                }
            }
        }
    }

    #[test]
    fn lossless_clip_uses_copy() {
        let req = ClipRequest {
            source_path: PathBuf::from("/tmp/in.mkv"),
            output_path: PathBuf::from("/tmp/out.mkv"),
            start_ms: 1000,
            end_ms: 5000,
            preset: ClipPreset::LosslessCopy,
            audio_stream_index: Some(1),
            subtitle_stream_index: Some(0),
            use_hw_if_available: false,
        };
        let args = build_clip_args(&req, Path::new("/tmp/tmp.mkv"), false);
        let joined = args.join(" ");
        assert!(joined.contains("-c copy"));
        assert!(joined.contains("-map 0:a:1?"));
        assert!(joined.contains("-map 0:s:0?"));
        assert!(joined.contains("-ss 1.000"));
        assert!(joined.contains("-t 4.000"));
    }

    #[test]
    fn vaapi_fallback_selects_libx264() {
        let req = ClipRequest {
            source_path: PathBuf::from("/tmp/in.mkv"),
            output_path: PathBuf::from("/tmp/out.mp4"),
            start_ms: 0,
            end_ms: 2000,
            preset: ClipPreset::H264VaapiSafe,
            audio_stream_index: None,
            subtitle_stream_index: None,
            use_hw_if_available: true,
        };
        let vaapi = build_clip_args(&req, Path::new("/tmp/tmp.mp4"), true).join(" ");
        assert!(vaapi.contains("h264_vaapi"));
        assert!(vaapi.contains("-vaapi_device /dev/dri/renderD128"));
        let software = build_clip_args(&req, Path::new("/tmp/tmp.mp4"), false).join(" ");
        assert!(software.contains("libx264"));
        assert!(!software.contains("h264_vaapi"));
        assert!(software.contains("-movflags +faststart"));
    }

    fn publish_test_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "muxdesk_clip_publish_{label}_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn publish_falls_back_when_hard_links_are_unsupported() {
        let dir = publish_test_dir("fallback");
        let temp = dir.join("temp.mp4");
        let output = dir.join("out.mp4");
        fs::write(&temp, b"clip-bytes").unwrap();
        let unsupported = |_: &Path, _: &Path| {
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "hard links unsupported in fake fs",
            ))
        };
        publish_clip_output_with(&temp, &output, unsupported).expect("fallback publish");
        assert_eq!(fs::read(&output).unwrap(), b"clip-bytes");
        assert!(!temp.exists(), "temp must be cleaned after publish");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn publish_fallback_refuses_existing_destination() {
        let dir = publish_test_dir("existing");
        let temp = dir.join("temp.mp4");
        let output = dir.join("out.mp4");
        fs::write(&temp, b"new-clip").unwrap();
        fs::write(&output, b"existing").unwrap();
        let unsupported = |_: &Path, _: &Path| {
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "hard links unsupported in fake fs",
            ))
        };
        let err = publish_clip_output_with(&temp, &output, unsupported)
            .expect_err("must not overwrite existing file");
        assert!(!err.is_empty());
        assert_eq!(fs::read(&output).unwrap(), b"existing");
        let _ = fs::remove_dir_all(&dir);
    }
}
