use crate::tools::ToolAvailability;
use crate::{tr, ts};
use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::UNIX_EPOCH;

/// Internal PCM format used to build the waveform: mono 16-bit signed LE at 4 kHz.
const PCM_SAMPLE_RATE_HZ: u32 = 4000;
const READ_CHUNK_BYTES: usize = 8 * 1024;
const CACHE_MAGIC: &[u8; 4] = b"MUXW";
const CACHE_VERSION: u8 = 1;
/// Below this normalized RMS amplitude the whole track is considered silent.
const SILENCE_FLOOR: f32 = 0.0001;

/// Compact, low-memory audio waveform envelope used for visualization and
/// built-in subtitle/audio alignment.
///
/// `sample_rate_hz` is the number of peak bins per second (e.g. 25 Hz = 40 ms
/// per bin). Two hours at 25 Hz is only ~180k bins (~720 KB raw / ~360 KB cached).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaveformData {
    pub duration_ms: u64,
    /// Peaks (bins) per second, e.g. 25 => one bin every 40 ms.
    pub sample_rate_hz: u32,
    /// Normalized amplitude in `0.0..=1.0` (RMS per bin, normalized to the loudest bin).
    pub peaks: Vec<f32>,
    /// 0-based index among audio streams (`a:{audio_stream_index}`).
    pub audio_stream_index: u32,
}

impl WaveformData {
    /// Duration of a single peak bin in milliseconds.
    pub fn bin_duration_ms(&self) -> f32 {
        if self.sample_rate_hz == 0 {
            0.0
        } else {
            1000.0 / self.sample_rate_hz as f32
        }
    }
}

fn require_ffmpeg(tools: &ToolAvailability) -> Result<PathBuf, String> {
    if !tools.ffmpeg.available {
        return Err(ts!(
            "ffmpeg no está instalado; instálalo para extraer la forma de onda de audio.",
            "ffmpeg is not installed; install it to extract the audio waveform."
        )
        .to_string());
    }
    Ok(tools
        .ffmpeg
        .path
        .clone()
        .unwrap_or_else(|| PathBuf::from("ffmpeg")))
}

/// Extract a compact waveform envelope from an audio stream without ever
/// buffering the full decoded audio in RAM.
///
/// Decoding is done by `ffmpeg` to mono 16-bit PCM at 4 kHz, streamed from
/// stdout in 8 KB chunks. Each chunk is folded into RMS bins of
/// `4000 / peaks_per_sec` samples (exact fractional boundaries are preserved
/// for rates that do not evenly divide 4000). Cancellation is checked on every
/// chunk; when set, the child process is killed and reaped cleanly.
pub fn extract_waveform(
    video_path: &Path,
    audio_stream_index: u32,
    peaks_per_sec: u32,
    duration_hint_ms: Option<u64>,
    tools: &ToolAvailability,
    cancel: Option<&AtomicBool>,
    on_progress: Option<&(dyn Fn(f32) + Send + Sync)>,
) -> Result<WaveformData, String> {
    if peaks_per_sec == 0 {
        return Err(ts!(
            "peaks_per_sec debe ser mayor que 0.",
            "peaks_per_sec must be greater than 0."
        )
        .to_string());
    }
    if peaks_per_sec > PCM_SAMPLE_RATE_HZ {
        return Err(tr!(
            "peaks_per_sec no puede superar {PCM_SAMPLE_RATE_HZ} Hz.",
            "peaks_per_sec cannot exceed {PCM_SAMPLE_RATE_HZ} Hz."
        ));
    }
    if !video_path.exists() {
        return Err(tr!(
            "no existe el archivo de vídeo: {}",
            "video file does not exist: {}",
            video_path.display()
        ));
    }

    let ffmpeg = require_ffmpeg(tools)?;
    // Nominal samples per bin; fractional accumulation keeps exact timing even
    // when peaks_per_sec does not divide 4000 evenly.
    let exact_samples_per_bin = PCM_SAMPLE_RATE_HZ as f64 / peaks_per_sec as f64;

    if let Some(cb) = on_progress {
        cb(0.0);
    }

    let mut child = crate::tools::command(&ffmpeg)
        .arg("-v")
        .arg("error")
        .arg("-i")
        .arg(video_path)
        .arg("-map")
        .arg(format!("0:a:{audio_stream_index}"))
        .arg("-vn")
        .arg("-sn")
        .arg("-dn")
        .arg("-ac")
        .arg("1")
        .arg("-ar")
        .arg(PCM_SAMPLE_RATE_HZ.to_string())
        .arg("-f")
        .arg("s16le")
        .arg("pipe:1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            tr!(
                "no se pudo ejecutar ffmpeg: {e}",
                "could not run ffmpeg: {e}"
            )
        })?;

    let mut stdout = child.stdout.take().ok_or_else(|| {
        ts!(
            "no se pudo abrir la salida de ffmpeg",
            "could not open ffmpeg output"
        )
        .to_string()
    })?;
    let stderr = child.stderr.take();
    let stderr_thread = thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut pipe) = stderr {
            let _ = pipe.read_to_string(&mut text);
        }
        text
    });

    let expected_bytes = duration_hint_ms
        .map(|ms| ms.saturating_mul(8)) // 4000 Hz * 2 bytes = 8000 B/s = 8 B/ms
        .filter(|bytes| *bytes > 0);

    let mut peaks: Vec<f32> = Vec::new();
    let mut sum_sq = 0.0_f64;
    let mut bin_samples = 0usize;
    let mut total_samples: u64 = 0;
    let mut bin_boundary_samples = exact_samples_per_bin;
    let mut pending_byte: Option<u8> = None;
    let mut processed_bytes: u64 = 0;

    let mut buf = [0u8; READ_CHUNK_BYTES];
    let mut cancelled = false;

    loop {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            cancelled = true;
            break;
        }
        let n = match stdout.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let stderr_text = stderr_thread.join().unwrap_or_default();
                let _ = stderr_text;
                return Err(tr!(
                    "error leyendo la salida de audio de ffmpeg: {e}",
                    "error reading ffmpeg audio output: {e}"
                ));
            }
        };
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            cancelled = true;
            break;
        }

        processed_bytes = processed_bytes.saturating_add(n as u64);

        let mut bytes = &buf[..n];
        if let Some(previous) = pending_byte.take() {
            if let Some(&first) = bytes.first() {
                let sample = i16::from_le_bytes([previous, first]);
                sample_into_bin(
                    sample,
                    &mut sum_sq,
                    &mut bin_samples,
                    &mut total_samples,
                    &mut peaks,
                    &mut bin_boundary_samples,
                    exact_samples_per_bin,
                );
                bytes = &bytes[1..];
            } else {
                pending_byte = Some(previous);
            }
        }

        let mut offset = 0usize;
        while offset + 1 < bytes.len() {
            let sample = i16::from_le_bytes([bytes[offset], bytes[offset + 1]]);
            sample_into_bin(
                sample,
                &mut sum_sq,
                &mut bin_samples,
                &mut total_samples,
                &mut peaks,
                &mut bin_boundary_samples,
                exact_samples_per_bin,
            );
            offset += 2;
        }
        if offset < bytes.len() {
            pending_byte = Some(bytes[offset]);
        }

        if let (Some(cb), Some(total)) = (on_progress, expected_bytes) {
            let fraction = (processed_bytes as f32 / total as f32).clamp(0.0, 0.999);
            cb(fraction);
        }
    }

    if cancelled {
        let _ = child.kill();
        let _ = child.wait();
        drop(stdout);
        let _ = stderr_thread.join();
        return Err(ts!(
            "extracción de forma de onda cancelada",
            "waveform extraction cancelled"
        )
        .to_string());
    }

    drop(stdout);
    let status = child.wait().map_err(|e| {
        tr!(
            "error esperando a ffmpeg: {e}",
            "error waiting for ffmpeg: {e}"
        )
    })?;
    let stderr_text = stderr_thread.join().unwrap_or_default().trim().to_string();

    if !status.success() {
        return Err(tr!(
            "ffmpeg falló al extraer el audio (exit={status}): {stderr_text}",
            "ffmpeg failed to extract the audio (exit={status}): {stderr_text}"
        ));
    }

    if bin_samples > 0 {
        let rms = (sum_sq / bin_samples as f64).sqrt() as f32;
        peaks.push(rms);
    }

    // Normalize to 0.0..=1.0 relative to the loudest bin, with a silence floor
    // guard so an all-zero track never produces NaN or amplified noise.
    let max_peak = peaks.iter().copied().fold(0.0_f32, f32::max);
    if max_peak > SILENCE_FLOOR {
        for peak in &mut peaks {
            *peak = (*peak / max_peak).clamp(0.0, 1.0);
        }
    } else {
        peaks.fill(0.0);
    }

    let mut duration_ms = total_samples
        .saturating_mul(1000)
        .checked_div(PCM_SAMPLE_RATE_HZ as u64)
        .unwrap_or(0);
    if duration_ms == 0 {
        duration_ms = duration_hint_ms.unwrap_or(0);
    }

    if let Some(cb) = on_progress {
        cb(1.0);
    }

    Ok(WaveformData {
        duration_ms,
        sample_rate_hz: peaks_per_sec,
        peaks,
        audio_stream_index,
    })
}

#[allow(clippy::too_many_arguments)]
fn sample_into_bin(
    sample: i16,
    sum_sq: &mut f64,
    bin_samples: &mut usize,
    total_samples: &mut u64,
    peaks: &mut Vec<f32>,
    bin_boundary_samples: &mut f64,
    exact_samples_per_bin: f64,
) {
    let normalized = sample as f64 / 32768.0;
    *sum_sq += normalized * normalized;
    *bin_samples += 1;
    *total_samples += 1;

    if *total_samples as f64 >= *bin_boundary_samples {
        let rms = ((*sum_sq / *bin_samples as f64).sqrt()) as f32;
        peaks.push(rms);
        *sum_sq = 0.0;
        *bin_samples = 0;
        // Move to the next exact bin boundary (handles non-integer samples/bin).
        let completed_bins = peaks.len() as f64;
        *bin_boundary_samples = (completed_bins + 1.0) * exact_samples_per_bin;
    }
}

/// Directory where waveform caches are stored:
/// `<dirs::cache_dir()>/muxdesk/waveforms`.
pub fn waveform_cache_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(env::temp_dir)
        .join("muxdesk")
        .join("waveforms")
}

fn fnv1a_update(hash: &mut u64, bytes: &[u8]) {
    for &byte in bytes {
        *hash ^= byte as u64;
        *hash = hash.wrapping_mul(0x100000001b3);
    }
}

/// Deterministic cache key derived from `(path, size, mtime, audio_stream_index, peaks_per_sec)`.
pub fn waveform_cache_key(
    video_path: &Path,
    audio_stream_index: u32,
    peaks_per_sec: u32,
) -> Option<String> {
    let metadata = fs::metadata(video_path).ok()?;
    let size = metadata.len();
    let (mtime_secs, mtime_nanos) = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|dur| (dur.as_secs(), dur.subsec_nanos()))
        .unwrap_or((0, 0));

    let mut hash: u64 = 0xcbf29ce484222325;
    fnv1a_update(&mut hash, CACHE_VERSION.to_le_bytes().as_slice());
    fnv1a_update(&mut hash, video_path.to_string_lossy().as_bytes());
    fnv1a_update(&mut hash, &size.to_le_bytes());
    fnv1a_update(&mut hash, &mtime_secs.to_le_bytes());
    fnv1a_update(&mut hash, &mtime_nanos.to_le_bytes());
    fnv1a_update(&mut hash, &audio_stream_index.to_le_bytes());
    fnv1a_update(&mut hash, &peaks_per_sec.to_le_bytes());
    Some(format!("{hash:016x}.wfx"))
}

fn cached_waveform_path(
    video_path: &Path,
    audio_stream_index: u32,
    peaks_per_sec: u32,
) -> Option<PathBuf> {
    let key = waveform_cache_key(video_path, audio_stream_index, peaks_per_sec)?;
    Some(waveform_cache_dir().join(key))
}

/// Load a previously cached waveform for this exact file state and parameters.
/// Returns `None` on cache miss or corrupt/stale cache entries.
pub fn load_cached_waveform(
    video_path: &Path,
    audio_stream_index: u32,
    peaks_per_sec: u32,
) -> Option<WaveformData> {
    let path = cached_waveform_path(video_path, audio_stream_index, peaks_per_sec)?;
    let bytes = fs::read(&path).ok()?;
    decode_waveform_cache(&bytes, audio_stream_index, peaks_per_sec).ok()
}

/// Persist a waveform in the compact binary disk cache (atomic temp + rename).
/// Returns the path of the written cache file.
pub fn save_cached_waveform(video_path: &Path, data: &WaveformData) -> Result<PathBuf, String> {
    let target = cached_waveform_path(video_path, data.audio_stream_index, data.sample_rate_hz)
        .ok_or_else(|| {
            tr!(
                "no se pudo calcular la clave de caché para {}",
                "could not compute the cache key for {}",
                video_path.display()
            )
        })?;
    let dir = waveform_cache_dir();
    fs::create_dir_all(&dir).map_err(|e| {
        tr!(
            "no se pudo crear el directorio de caché {}: {e}",
            "could not create cache directory {}: {e}",
            dir.display()
        )
    })?;

    let encoded = encode_waveform_cache(data);
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let tmp = dir.join(format!(".{pid}.{nanos}.waveform.tmp"));
    fs::write(&tmp, &encoded).map_err(|e| {
        tr!(
            "no se pudo escribir la caché temporal: {e}",
            "could not write the temporary cache: {e}"
        )
    })?;
    if let Err(e) = fs::rename(&tmp, &target) {
        let _ = fs::remove_file(&tmp);
        return Err(tr!(
            "no se pudo instalar la caché de forma de onda: {e}",
            "could not install the waveform cache: {e}"
        ));
    }
    Ok(target)
}

fn encode_waveform_cache(data: &WaveformData) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(25 + data.peaks.len() * 4);
    bytes.extend_from_slice(CACHE_MAGIC);
    bytes.push(CACHE_VERSION);
    bytes.extend_from_slice(&data.duration_ms.to_le_bytes());
    bytes.extend_from_slice(&data.sample_rate_hz.to_le_bytes());
    bytes.extend_from_slice(&data.audio_stream_index.to_le_bytes());
    bytes.extend_from_slice(&(data.peaks.len() as u32).to_le_bytes());
    for peak in &data.peaks {
        bytes.extend_from_slice(&peak.to_le_bytes());
    }
    bytes
}

fn decode_waveform_cache(
    bytes: &[u8],
    expected_stream_index: u32,
    expected_peaks_per_sec: u32,
) -> Result<WaveformData, String> {
    if bytes.len() < 25 || &bytes[..4] != CACHE_MAGIC {
        return Err(ts!(
            "cabecera de caché de forma de onda inválida",
            "invalid waveform cache header"
        )
        .to_string());
    }
    if bytes[4] != CACHE_VERSION {
        return Err(ts!(
            "versión de caché de forma de onda no soportada",
            "unsupported waveform cache version"
        )
        .to_string());
    }
    let duration_ms = u64::from_le_bytes(bytes[5..13].try_into().unwrap());
    let sample_rate_hz = u32::from_le_bytes(bytes[13..17].try_into().unwrap());
    let audio_stream_index = u32::from_le_bytes(bytes[17..21].try_into().unwrap());
    let count = u32::from_le_bytes(bytes[21..25].try_into().unwrap()) as usize;

    if sample_rate_hz != expected_peaks_per_sec || audio_stream_index != expected_stream_index {
        return Err(ts!(
            "la caché no coincide con los parámetros solicitados",
            "the cache does not match the requested parameters"
        )
        .to_string());
    }
    let expected_len = 25usize
        .checked_add(
            count
                .checked_mul(4)
                .ok_or_else(|| ts!("caché demasiado grande", "cache too large").to_string())?,
        )
        .ok_or_else(|| ts!("caché demasiado grande", "cache too large").to_string())?;
    if bytes.len() != expected_len {
        return Err(ts!(
            "tamaño de caché de forma de onda inválido",
            "invalid waveform cache size"
        )
        .to_string());
    }

    let mut peaks = Vec::with_capacity(count);
    for chunk in bytes[25..].as_chunks::<4>().0 {
        let value = f32::from_le_bytes(*chunk);
        if !value.is_finite() {
            return Err(ts!(
                "caché contiene valores no finitos",
                "cache contains non-finite values"
            )
            .to_string());
        }
        peaks.push(value.clamp(0.0, 1.0));
    }

    Ok(WaveformData {
        duration_ms,
        sample_rate_hz,
        peaks,
        audio_stream_index,
    })
}
