use crate::tools::ToolAvailability;
use crate::{tr, ts};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// A decoded preview frame ready to be uploaded to `egui::ColorImage::from_rgba_unmultiplied`.
#[derive(Clone, Debug)]
pub struct PreviewFrame {
    pub timestamp_ms: u64,
    pub width: u32,
    pub height: u32,
    /// Tightly packed RGBA8 pixels (`width * height * 4` bytes).
    pub rgba: Vec<u8>,
}

/// Extract a single frame at `timestamp_ms` as raw RGBA using ffmpeg fast input seek.
///
/// The frame is scaled down so its width never exceeds `max_width` (preserving aspect
/// ratio, with height rounded to an even number). Output uses PPM on stdout so the exact
/// decoded dimensions are always parsed reliably regardless of SAR or container metadata.
pub fn extract_preview_frame(
    video_path: &Path,
    timestamp_ms: u64,
    max_width: u32,
    tools: &ToolAvailability,
    cancel: Option<&AtomicBool>,
) -> Result<PreviewFrame, String> {
    if !tools.ffmpeg.available {
        return Err(ts!(
            "ffmpeg no está disponible en el sistema.",
            "ffmpeg is not available on this system."
        )
        .to_string());
    }
    if !video_path.is_file() {
        return Err(tr!(
            "el vídeo no existe: {}",
            "video does not exist: {}",
            video_path.display()
        ));
    }
    if is_cancelled(cancel) {
        return Err(ts!(
            "Operación cancelada por el usuario.",
            "Cancelled by the user."
        )
        .to_string());
    }
    let width = max_width.max(2);
    let ffmpeg = tools
        .ffmpeg
        .path
        .clone()
        .unwrap_or_else(|| PathBuf::from("ffmpeg"));

    let attempt = |ts_ms: u64| -> Result<PreviewFrame, String> {
        let (status, stdout, stderr) = run_ffmpeg_frame(&ffmpeg, video_path, ts_ms, width, cancel)?;
        if is_cancelled(cancel) {
            return Err(ts!(
                "Operación cancelada por el usuario.",
                "Cancelled by the user."
            )
            .to_string());
        }
        if !status.success() || stdout.is_empty() {
            let stderr_text = String::from_utf8_lossy(&stderr);
            let reason = stderr_text.trim();
            return Err(if reason.is_empty() {
                tr!(
                    "ffmpeg no devolvió ningún fotograma en {}s",
                    "ffmpeg returned no frame at {}s",
                    format_seconds(ts_ms)
                )
            } else {
                tr!(
                    "ffmpeg falló al extraer el fotograma: {reason}",
                    "ffmpeg failed to extract the frame: {reason}"
                )
            });
        }
        parse_ppm_to_frame(&stdout, ts_ms)
    };

    match attempt(timestamp_ms) {
        Ok(frame) => Ok(frame),
        Err(first_err) if timestamp_ms > 0 => {
            if is_cancelled(cancel) {
                return Err(ts!(
                    "Operación cancelada por el usuario.",
                    "Cancelled by the user."
                )
                .to_string());
            }
            // Seeking past the end of the stream yields no frame; fall back to the start.
            attempt(0).map_err(|_| first_err)
        }
        Err(err) => Err(err),
    }
}

fn run_ffmpeg_frame(
    ffmpeg: &Path,
    video_path: &Path,
    ts_ms: u64,
    width: u32,
    cancel: Option<&AtomicBool>,
) -> Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>), String> {
    let seek = format_seconds(ts_ms);
    let filter = format!("scale='min({width},iw)':-2");
    let mut child = crate::tools::command(ffmpeg)
        .args(["-v", "error", "-nostdin", "-ss", &seek, "-i"])
        .arg(video_path)
        .args([
            "-frames:v",
            "1",
            "-an",
            "-sn",
            "-dn",
            "-vf",
            &filter,
            "-f",
            "image2pipe",
            "-vcodec",
            "ppm",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            tr!(
                "no se pudo ejecutar {}: {e}",
                "could not run {}: {e}",
                ffmpeg.display()
            )
        })?;

    let mut stdout = child.stdout.take().ok_or_else(|| {
        ts!(
            "no se pudo abrir la salida de ffmpeg",
            "could not open ffmpeg output"
        )
        .to_string()
    })?;
    let mut stderr = child.stderr.take().ok_or_else(|| {
        ts!(
            "no se pudo abrir la salida de error de ffmpeg",
            "could not open ffmpeg error output"
        )
        .to_string()
    })?;
    // Drain both pipes concurrently so ffmpeg can never block on a full pipe.
    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf);
        buf
    });

    let mut cancelled = false;
    let mut wait_error: Option<String> = None;
    let status = loop {
        if is_cancelled(cancel) {
            cancelled = true;
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(5)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                wait_error = Some(tr!(
                    "error esperando a ffmpeg: {e}",
                    "error waiting for ffmpeg: {e}"
                ));
                break None;
            }
        }
    };

    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let stderr_bytes = stderr_handle.join().unwrap_or_default();
    if cancelled {
        return Err(ts!(
            "Operación cancelada por el usuario.",
            "Cancelled by the user."
        )
        .to_string());
    }
    if let Some(err) = wait_error {
        return Err(err);
    }
    match status {
        Some(status) => Ok((status, stdout_bytes, stderr_bytes)),
        None => Err(ts!(
            "ffmpeg terminó sin estado de salida.",
            "ffmpeg ended with no exit status."
        )
        .to_string()),
    }
}

fn parse_ppm_to_frame(data: &[u8], timestamp_ms: u64) -> Result<PreviewFrame, String> {
    let mut pos = 0usize;
    let mut tokens: Vec<&[u8]> = Vec::with_capacity(4);
    while tokens.len() < 4 {
        // Skip whitespace and comments.
        loop {
            if pos >= data.len() {
                return Err(ts!("cabecera PPM incompleta.", "incomplete PPM header.").to_string());
            }
            let b = data[pos];
            if b.is_ascii_whitespace() {
                pos += 1;
            } else if b == b'#' {
                while pos < data.len() && data[pos] != b'\n' {
                    pos += 1;
                }
            } else {
                break;
            }
        }
        let start = pos;
        while pos < data.len() && !data[pos].is_ascii_whitespace() && data[pos] != b'#' {
            pos += 1;
        }
        tokens.push(&data[start..pos]);
    }
    if tokens[0] != b"P6" {
        return Err(ts!(
            "formato de imagen no soportado (se esperaba PPM P6).",
            "unsupported image format (expected PPM P6)."
        )
        .to_string());
    }
    let width: u32 = std::str::from_utf8(tokens[1])
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| ts!("ancho PPM inválido.", "invalid PPM width.").to_string())?;
    let height: u32 = std::str::from_utf8(tokens[2])
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| ts!("alto PPM inválido.", "invalid PPM height.").to_string())?;
    let maxval: u32 = std::str::from_utf8(tokens[3])
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| ts!("maxval PPM inválido.", "invalid PPM maxval.").to_string())?;
    if width == 0 || height == 0 || maxval == 0 || maxval > 255 {
        return Err(ts!(
            "dimensiones o profundidad PPM inválidas.",
            "invalid PPM dimensions or depth."
        )
        .to_string());
    }
    // Exactly one whitespace byte separates the header from the binary payload.
    if pos >= data.len() || !data[pos].is_ascii_whitespace() {
        return Err(ts!("cabecera PPM mal terminada.", "malformed PPM header.").to_string());
    }
    pos += 1;

    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| {
            ts!(
                "dimensiones de imagen demasiado grandes.",
                "image dimensions too large."
            )
            .to_string()
        })?;
    let expected_rgb = pixel_count.checked_mul(3).ok_or_else(|| {
        ts!(
            "dimensiones de imagen demasiado grandes.",
            "image dimensions too large."
        )
        .to_string()
    })?;
    let payload = data
        .get(pos..)
        .ok_or_else(|| ts!("payload PPM ausente.", "missing PPM payload.").to_string())?;
    if payload.len() < expected_rgb {
        return Err(tr!(
            "payload PPM truncado: {} bytes (se esperaban {expected_rgb}).",
            "truncated PPM payload: {} bytes (expected {expected_rgb}).",
            payload.len()
        ));
    }
    let mut rgba = Vec::with_capacity(pixel_count * 4);
    for px in payload[..expected_rgb].as_chunks::<3>().0 {
        rgba.push(px[0]);
        rgba.push(px[1]);
        rgba.push(px[2]);
        rgba.push(255);
    }
    Ok(PreviewFrame {
        timestamp_ms,
        width,
        height,
        rgba,
    })
}

/// Export a short audio-only preview burst as a temporary WAV file.
pub fn extract_short_audio_preview(
    video_path: &Path,
    start_ms: u64,
    duration_ms: u64,
    audio_stream_index: u32,
    tools: &ToolAvailability,
) -> Result<PathBuf, String> {
    if !tools.ffmpeg.available {
        return Err(ts!(
            "ffmpeg no está disponible en el sistema.",
            "ffmpeg is not available on this system."
        )
        .to_string());
    }
    if !video_path.is_file() {
        return Err(tr!(
            "el vídeo no existe: {}",
            "video does not exist: {}",
            video_path.display()
        ));
    }
    if duration_ms == 0 {
        return Err(ts!(
            "la duración del preview debe ser mayor que 0.",
            "preview duration must be greater than 0."
        )
        .to_string());
    }
    let ffmpeg = tools
        .ffmpeg
        .path
        .clone()
        .unwrap_or_else(|| PathBuf::from("ffmpeg"));
    let dir = preview_temp_dir()?;
    let pid = std::process::id();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let out_path = dir.join(format!("muxdesk-audio-{pid}-{stamp}.wav"));

    let status = crate::tools::command(&ffmpeg)
        .args([
            "-y",
            "-v",
            "error",
            "-nostdin",
            "-ss",
            &format_seconds(start_ms),
            "-i",
        ])
        .arg(video_path)
        .args([
            "-t",
            &format_seconds(duration_ms),
            "-map",
            &format!("0:a:{audio_stream_index}"),
            "-vn",
            "-sn",
            "-dn",
            "-c:a",
            "pcm_s16le",
        ])
        .arg(&out_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| {
            tr!(
                "no se pudo ejecutar {}: {e}",
                "could not run {}: {e}",
                ffmpeg.display()
            )
        })?;

    if !status.status.success() {
        let _ = fs::remove_file(&out_path);
        let stderr = String::from_utf8_lossy(&status.stderr);
        let reason = stderr.trim();
        return Err(if reason.is_empty() {
            ts!(
                "ffmpeg falló al exportar el preview de audio.",
                "ffmpeg failed to export the audio preview."
            )
            .to_string()
        } else {
            tr!(
                "ffmpeg falló al exportar el preview de audio: {reason}",
                "ffmpeg failed to export the audio preview: {reason}"
            )
        });
    }
    let meta = fs::metadata(&out_path).map_err(|e| {
        tr!(
            "no se generó el preview de audio: {e}",
            "the audio preview was not created: {e}"
        )
    })?;
    if meta.len() == 0 {
        let _ = fs::remove_file(&out_path);
        return Err(ts!(
            "el preview de audio generado está vacío.",
            "the audio preview is empty."
        )
        .to_string());
    }
    Ok(out_path)
}

/// Play a short preview file using `ffplay` if it is installed on `PATH`.
///
/// Blocks until playback ends. Returns a descriptive error (never panics) if
/// `ffplay` is unavailable or playback fails.
pub fn play_short_preview_external(audio_path: &Path) -> Result<(), String> {
    if !audio_path.is_file() {
        return Err(tr!(
            "el archivo de preview no existe: {}",
            "preview file does not exist: {}",
            audio_path.display()
        ));
    }
    let Some(ffplay) = crate::tools::find_in_path("ffplay") else {
        return Err(ts!(
            "ffplay no está instalado en PATH; instala ffmpeg completo para escuchar previews.",
            "ffplay is not on PATH; install full ffmpeg to listen to previews."
        )
        .to_string());
    };
    let output = crate::tools::command(&ffplay)
        .args(["-nodisp", "-autoexit", "-loglevel", "error"])
        .arg(audio_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| {
            tr!(
                "no se pudo ejecutar {}: {e}",
                "could not run {}: {e}",
                ffplay.display()
            )
        })?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let reason = stderr.trim();
        Err(if reason.is_empty() {
            ts!("ffplay terminó con error.", "ffplay ended with an error.").to_string()
        } else {
            tr!("ffplay falló: {reason}", "ffplay failed: {reason}")
        })
    }
}

fn preview_temp_dir() -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join("muxdesk-previews");
    fs::create_dir_all(&dir).map_err(|e| {
        tr!(
            "no se pudo crear el directorio temporal {}: {e}",
            "could not create temporary directory {}: {e}",
            dir.display()
        )
    })?;
    Ok(dir)
}

fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|c| c.load(Ordering::Relaxed))
}

fn format_seconds(ms: u64) -> String {
    format!("{}.{:03}", ms / 1000, ms % 1000)
}

/// Format milliseconds as `HH:MM:SS.mmm`.
pub fn format_timecode(ms: u64) -> String {
    let hours = ms / 3_600_000;
    let minutes = (ms % 3_600_000) / 60_000;
    let seconds = (ms % 60_000) / 1000;
    let millis = ms % 1000;
    format!("{hours:02}:{minutes:02}:{seconds:02}.{millis:03}")
}

/// Parse a human timecode into milliseconds.
///
/// Accepts plain seconds (`12.5`), `MM:SS` (`01:23`), `HH:MM:SS.mmm`
/// (`00:01:23.500`) and an explicit `ms` suffix (`1500ms`).
pub fn parse_timecode(s: &str) -> Result<u64, String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Err(ts!("timecode vacío.", "empty timecode.").to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(ms_part) = lower.strip_suffix("ms") {
        let value: f64 = ms_part
            .trim()
            .parse()
            .map_err(|_| tr!("timecode inválido: '{s}'", "invalid timecode: '{s}'"))?;
        return milliseconds_from_f64(value, s);
    }
    if let Some(secs_part) = lower.strip_suffix('s') {
        let value: f64 = secs_part
            .trim()
            .parse()
            .map_err(|_| tr!("timecode inválido: '{s}'", "invalid timecode: '{s}'"))?;
        return milliseconds_from_f64(value * 1000.0, s);
    }
    let parts: Vec<&str> = trimmed.split(':').collect();
    if parts.len() > 3 {
        return Err(tr!("timecode inválido: '{s}'", "invalid timecode: '{s}'"));
    }
    let mut total_ms = 0.0f64;
    if parts.len() == 1 {
        let secs: f64 = parts[0]
            .trim()
            .parse()
            .map_err(|_| tr!("timecode inválido: '{s}'", "invalid timecode: '{s}'"))?;
        total_ms = secs * 1000.0;
    } else {
        let last = parts.len() - 1;
        for (idx, part) in parts.iter().enumerate() {
            let piece = part.trim();
            if piece.is_empty() {
                return Err(tr!("timecode inválido: '{s}'", "invalid timecode: '{s}'"));
            }
            if idx == last {
                let secs: f64 = piece
                    .parse()
                    .map_err(|_| tr!("timecode inválido: '{s}'", "invalid timecode: '{s}'"))?;
                if !(0.0..60.0).contains(&secs) {
                    return Err(tr!(
                        "segundos fuera de rango en '{s}'",
                        "seconds out of range in '{s}'"
                    ));
                }
                total_ms += secs * 1000.0;
            } else {
                let unit: u64 = piece
                    .parse()
                    .map_err(|_| tr!("timecode inválido: '{s}'", "invalid timecode: '{s}'"))?;
                let multiplier = match (parts.len(), idx) {
                    (2, 0) => 60_000,
                    (3, 0) => 3_600_000,
                    (3, 1) => 60_000,
                    _ => return Err(tr!("timecode inválido: '{s}'", "invalid timecode: '{s}'")),
                };
                total_ms += (unit as f64) * (multiplier as f64);
            }
        }
        if parts.len() == 3 && parts[0].trim().is_empty() {
            return Err(tr!("timecode inválido: '{s}'", "invalid timecode: '{s}'"));
        }
    }
    milliseconds_from_f64(total_ms, s)
}

fn milliseconds_from_f64(value: f64, original: &str) -> Result<u64, String> {
    if !value.is_finite() || value < 0.0 {
        return Err(tr!(
            "timecode inválido: '{original}'",
            "invalid timecode: '{original}'"
        ));
    }
    Ok(value.round() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timecode_roundtrip() {
        assert_eq!(format_timecode(0), "00:00:00.000");
        assert_eq!(format_timecode(3_723_456), "01:02:03.456");
        assert_eq!(parse_timecode("12.5").unwrap(), 12_500);
        assert_eq!(parse_timecode("01:23").unwrap(), 83_000);
        assert_eq!(parse_timecode("00:01:23.500").unwrap(), 83_500);
        assert_eq!(parse_timecode("1500ms").unwrap(), 1500);
        assert_eq!(parse_timecode("2s").unwrap(), 2000);
        assert!(parse_timecode("").is_err());
        assert!(parse_timecode("-1").is_err());
    }

    #[test]
    fn ppm_parsing_converts_rgb_to_rgba() {
        let mut ppm = b"P6\n2 1\n255\n".to_vec();
        ppm.extend_from_slice(&[255, 0, 0, 0, 255, 0]);
        let frame = parse_ppm_to_frame(&ppm, 42).unwrap();
        assert_eq!(frame.width, 2);
        assert_eq!(frame.height, 1);
        assert_eq!(frame.timestamp_ms, 42);
        assert_eq!(frame.rgba, vec![255, 0, 0, 255, 0, 255, 0, 255]);
    }
}
