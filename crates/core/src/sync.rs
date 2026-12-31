use crate::tools::ToolAvailability;
use crate::waveform::WaveformData;
use crate::{tr, ts};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone)]
pub struct SyncResult {
    pub output_path: PathBuf,
    pub method: String,
    pub shifted_cues: usize,
    pub log: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SubtitleFormat {
    Srt,
    Ass,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleCue {
    pub index: usize,
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitleDocument {
    pub format: SubtitleFormat,
    pub cues: Vec<SubtitleCue>,
    pub raw_content: String,
    pub source_path: Option<PathBuf>,
}

/// Proposed automatic synchronization offset (never applied until the caller
/// explicitly shifts the subtitle).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoAlignProposal {
    /// Offset to apply to subtitle timestamps in milliseconds (positive delays).
    pub offset_ms: i64,
    /// Normalized confidence in `0.0..=1.0`.
    pub confidence: f32,
    pub method: String,
    pub notes: String,
}

/// Shift all timestamps in an `.srt` file by `offset_ms` (positive delays, negative advances),
/// writing safely to `output` (via temp file if in-place).
///
/// Kept for backwards compatibility; now also accepts `.ass`/`.ssa` inputs.
pub fn shift_srt_file(input: &Path, output: &Path, offset_ms: i64) -> Result<SyncResult, String> {
    shift_subtitle_file(input, output, offset_ms)
}

/// Shift all timestamps in a `.srt` or `.ass`/`.ssa` subtitle file by `offset_ms`
/// and write the result atomically through a temp file in the destination directory.
pub fn shift_subtitle_file(
    input: &Path,
    output: &Path,
    offset_ms: i64,
) -> Result<SyncResult, String> {
    let bytes = fs::read(input).map_err(|e| {
        tr!(
            "no se pudo leer {}: {e}",
            "could not read {}: {e}",
            input.display()
        )
    })?;
    let raw = String::from_utf8_lossy(&bytes).into_owned();
    let format = detect_subtitle_format(input, &raw).ok_or_else(|| {
        tr!(
            "formato de subtítulo no soportado para {}",
            "unsupported subtitle format for {}",
            input.display()
        )
    })?;

    let (content, shifted_cues) = match format {
        SubtitleFormat::Srt => shift_srt_content(&raw, offset_ms),
        SubtitleFormat::Ass => shift_ass_content(&raw, offset_ms),
    };

    let parent = output.parent().unwrap_or_else(|| Path::new("."));
    let tmp = parent.join(format!(
        ".{}.muxdesk.sync.tmp",
        output
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "subtitle".to_string())
    ));
    fs::write(&tmp, content).map_err(|e| {
        tr!(
            "error escribiendo temporal: {e}",
            "error writing temporary file: {e}"
        )
    })?;
    fs::rename(&tmp, output).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        tr!(
            "error moviendo resultado: {e}",
            "error moving the result: {e}"
        )
    })?;

    let format_name = match format {
        SubtitleFormat::Srt => "SRT",
        SubtitleFormat::Ass => "ASS",
    };
    Ok(SyncResult {
        output_path: output.to_path_buf(),
        method: tr!(
            "offset manual ({offset_ms:+} ms)",
            "manual offset ({offset_ms:+} ms)"
        ),
        shifted_cues,
        log: tr!(
            "Desplazadas {shifted_cues} líneas de {format_name} en {offset_ms:+} ms.",
            "Shifted {shifted_cues} {format_name} lines by {offset_ms:+} ms."
        ),
    })
}

fn shift_srt_content(raw: &str, offset_ms: i64) -> (String, usize) {
    let ending = detect_line_ending(raw);
    let mut shifted_cues = 0usize;
    let mut out_lines = Vec::new();

    for line in raw.lines() {
        if let Some((start, end)) = line.split_once("-->")
            && let (Some(s_ms), Some(e_ms)) = (parse_srt_ts(start.trim()), parse_srt_ts(end.trim()))
        {
            let new_s = s_ms.saturating_add(offset_ms).max(0);
            let new_e = e_ms.saturating_add(offset_ms).max(new_s.saturating_add(10));
            out_lines.push(format!(
                "{} --> {}",
                format_srt_ts(new_s),
                format_srt_ts(new_e)
            ));
            shifted_cues += 1;
            continue;
        }
        out_lines.push(line.to_string());
    }

    let mut content = out_lines.join(ending);
    if !content.is_empty() && !content.ends_with(ending) {
        content.push_str(ending);
    }
    (content, shifted_cues)
}

fn shift_ass_content(raw: &str, offset_ms: i64) -> (String, usize) {
    let ending = detect_line_ending(raw);
    let mut shifted_cues = 0usize;
    let mut out_lines = Vec::with_capacity(raw.lines().count());
    for line in raw.lines() {
        if let Some(shifted) = shift_ass_line(line, offset_ms) {
            out_lines.push(shifted);
            shifted_cues += 1;
        } else {
            out_lines.push(line.to_string());
        }
    }
    let mut content = out_lines.join(ending);
    if !content.is_empty() && !content.ends_with(ending) {
        content.push_str(ending);
    }
    (content, shifted_cues)
}

fn shift_ass_line(line: &str, offset_ms: i64) -> Option<String> {
    let trimmed_start_len = line.len() - line.trim_start().len();
    let (leading, rest) = line.split_at(trimmed_start_len);
    let prefix = rest.get(..9)?;
    if !prefix.eq_ignore_ascii_case("Dialogue:") {
        return None;
    }
    let parts: Vec<&str> = rest.splitn(10, ',').collect();
    if parts.len() < 10 {
        return None;
    }
    let start_ms = parse_ass_ts(parts[1].trim())?;
    let end_ms = parse_ass_ts(parts[2].trim())?;
    let new_s = start_ms.saturating_add(offset_ms).max(0);
    let new_e = end_ms
        .saturating_add(offset_ms)
        .max(new_s.saturating_add(10));

    let mut out = String::with_capacity(line.len() + 8);
    out.push_str(leading);
    out.push_str(parts[0]);
    out.push(',');
    out.push_str(&format_ass_ts(new_s));
    out.push(',');
    out.push_str(&format_ass_ts(new_e));
    for part in &parts[3..] {
        out.push(',');
        out.push_str(part);
    }
    Some(out)
}

fn detect_line_ending(raw: &str) -> &'static str {
    if raw.contains("\r\n") { "\r\n" } else { "\n" }
}

/// Read and parse an external `.srt` or `.ass`/`.ssa` subtitle file.
pub fn parse_subtitle_file(path: &Path) -> Result<SubtitleDocument, String> {
    let bytes = fs::read(path).map_err(|e| {
        tr!(
            "no se pudo leer {}: {e}",
            "could not read {}: {e}",
            path.display()
        )
    })?;
    let content = String::from_utf8_lossy(&bytes).into_owned();
    let format = detect_subtitle_format(path, &content).ok_or_else(|| {
        tr!(
            "formato de subtítulo no soportado para {}",
            "unsupported subtitle format for {}",
            path.display()
        )
    })?;
    let mut doc = parse_subtitle_str(&content, format);
    doc.source_path = Some(path.to_path_buf());
    Ok(doc)
}

/// Parse subtitle content in the given format. ASS override tags are stripped
/// for clean preview `text`, while `raw_content` preserves exact formatting so
/// the document can be written back losslessly.
pub fn parse_subtitle_str(content: &str, format: SubtitleFormat) -> SubtitleDocument {
    let cleaned = content.strip_prefix('\u{feff}').unwrap_or(content);
    let cues = match format {
        SubtitleFormat::Srt => parse_srt_cues(cleaned),
        SubtitleFormat::Ass => parse_ass_cues(cleaned),
    };
    SubtitleDocument {
        format,
        cues,
        raw_content: content.to_string(),
        source_path: None,
    }
}

fn format_from_path(path: &Path) -> Option<SubtitleFormat> {
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    match ext.as_str() {
        "srt" => Some(SubtitleFormat::Srt),
        "ass" | "ssa" => Some(SubtitleFormat::Ass),
        _ => None,
    }
}

fn sniff_subtitle_format(content: &str) -> Option<SubtitleFormat> {
    let looks_ass = content.contains("[Script Info]")
        || content.contains("[Events]")
        || content.lines().any(|line| {
            let trimmed = line.trim_start();
            trimmed.len() >= 9 && trimmed.as_bytes()[..9].eq_ignore_ascii_case(b"dialogue:")
        });
    if looks_ass {
        Some(SubtitleFormat::Ass)
    } else if content.contains("-->") {
        Some(SubtitleFormat::Srt)
    } else {
        None
    }
}

fn detect_subtitle_format(path: &Path, content: &str) -> Option<SubtitleFormat> {
    format_from_path(path).or_else(|| sniff_subtitle_format(content))
}

fn parse_srt_cues(content: &str) -> Vec<SubtitleCue> {
    let lines: Vec<&str> = content
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .collect();
    let mut cues = Vec::new();
    let mut i = 0usize;
    let mut next_index = 1usize;

    while i < lines.len() {
        if lines[i].trim().is_empty() {
            i += 1;
            continue;
        }

        let mut explicit_index: Option<usize> = None;
        let mut timestamp_line: Option<usize> = None;

        if lines[i].contains("-->") {
            timestamp_line = Some(i);
        } else if i + 1 < lines.len() && lines[i + 1].contains("-->") {
            if let Ok(parsed) = lines[i].trim().parse::<usize>() {
                explicit_index = Some(parsed);
            }
            timestamp_line = Some(i + 1);
        }

        if let Some(ts_idx) = timestamp_line
            && let Some((start_ms, end_ms)) = parse_srt_timing(lines[ts_idx])
        {
            let mut text_lines = Vec::new();
            let mut j = ts_idx + 1;
            while j < lines.len() && !lines[j].trim().is_empty() {
                text_lines.push(lines[j].trim_end().to_string());
                j += 1;
            }
            let index = explicit_index.unwrap_or(next_index);
            next_index += 1;
            cues.push(SubtitleCue {
                index,
                start_ms,
                end_ms,
                text: text_lines.join("\n").trim().to_string(),
            });
            i = j;
            continue;
        }
        i += 1;
    }

    cues
}

fn parse_srt_timing(line: &str) -> Option<(i64, i64)> {
    let (left, right) = line.split_once("-->")?;
    let start = parse_srt_ts(left.trim())?;
    let end = parse_srt_ts(right.trim())?;
    Some((start, end))
}

fn parse_ass_cues(content: &str) -> Vec<SubtitleCue> {
    let mut cues = Vec::new();
    let mut next_index = 1usize;
    for line in content.lines() {
        let trimmed_line = line
            .trim_end_matches('\r')
            .trim_start_matches('\u{feff}')
            .trim_start();
        if trimmed_line.len() < 9
            || !trimmed_line.as_bytes()[..9].eq_ignore_ascii_case(b"dialogue:")
        {
            continue;
        }
        let rest = &trimmed_line[9..];
        let parts: Vec<&str> = rest.splitn(10, ',').collect();
        if parts.len() < 10 {
            continue;
        }
        let Some(start_ms) = parse_ass_ts(parts[1].trim()) else {
            continue;
        };
        let Some(end_ms) = parse_ass_ts(parts[2].trim()) else {
            continue;
        };
        cues.push(SubtitleCue {
            index: next_index,
            start_ms,
            end_ms,
            text: clean_ass_text(parts[9]),
        });
        next_index += 1;
    }
    cues
}

fn clean_ass_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_override = false;
    for ch in raw.chars() {
        match ch {
            '{' => in_override = true,
            '}' => {
                if in_override {
                    in_override = false;
                } else {
                    out.push('}');
                }
            }
            _ if in_override => {}
            _ => out.push(ch),
        }
    }
    out.replace("\\N", "\n")
        .replace("\\n", "\n")
        .replace("\\h", " ")
        .trim()
        .to_string()
}

/// Extract an internal subtitle track from a video/container as a parsed
/// subtitle document. Tries SRT first (clean textual conversion) and falls
/// back to ASS so subtitle styling/formatting can also be previewed/synced.
pub fn extract_internal_subtitle(
    video_path: &Path,
    sub_stream_index: u32,
    tools: &ToolAvailability,
) -> Result<SubtitleDocument, String> {
    let ffmpeg = require_ffmpeg(tools)?;
    if !video_path.exists() {
        return Err(tr!(
            "no existe el archivo de vídeo: {}",
            "video file does not exist: {}",
            video_path.display()
        ));
    }

    let run = |format_name: &str| -> Result<(bool, String, String), String> {
        let output = crate::tools::command(&ffmpeg)
            .arg("-v")
            .arg("error")
            .arg("-i")
            .arg(video_path)
            .arg("-map")
            .arg(format!("0:s:{sub_stream_index}"))
            .arg("-f")
            .arg(format_name)
            .arg("pipe:1")
            .stdin(Stdio::null())
            .output()
            .map_err(|e| {
                tr!(
                    "no se pudo ejecutar ffmpeg: {e}",
                    "could not run ffmpeg: {e}"
                )
            })?;
        Ok((
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ))
    };

    let (srt_ok, srt_stdout, srt_stderr) = run("srt")?;
    if srt_ok && !srt_stdout.trim().is_empty() {
        let doc = parse_subtitle_str(&srt_stdout, SubtitleFormat::Srt);
        if !doc.cues.is_empty() {
            return Ok(doc);
        }
    }

    let (ass_ok, ass_stdout, ass_stderr) = run("ass")?;
    if ass_ok && !ass_stdout.trim().is_empty() {
        let doc = parse_subtitle_str(&ass_stdout, SubtitleFormat::Ass);
        if !doc.cues.is_empty() {
            return Ok(doc);
        }
    }

    let mut reasons = Vec::new();
    if !srt_stderr.is_empty() {
        reasons.push(format!("srt: {srt_stderr}"));
    }
    if !ass_stderr.is_empty() {
        reasons.push(format!("ass: {ass_stderr}"));
    }
    let detail = if reasons.is_empty() {
        ts!(
            "no se obtuvieron subtítulos (puede ser una pista bitmap como PGS/VobSub)",
            "no subtitles were extracted (it may be a bitmap track such as PGS/VobSub)"
        )
        .to_string()
    } else {
        reasons.join("; ")
    };
    Err(tr!(
        "no se pudo extraer el subtítulo interno {sub_stream_index} de {}: {detail}",
        "could not extract internal subtitle {sub_stream_index} from {}: {detail}",
        video_path.display()
    ))
}

/// Return up to `max_items` shifted cues closest to `center_ms` (in chronological
/// display order), useful for previewing a proposed offset without writing files.
pub fn cues_near(
    doc: &SubtitleDocument,
    center_ms: i64,
    offset_ms: i64,
    max_items: usize,
) -> Vec<SubtitleCue> {
    if max_items == 0 {
        return Vec::new();
    }
    let mut shifted: Vec<(i64, SubtitleCue)> = doc
        .cues
        .iter()
        .map(|cue| {
            let shifted_cue = shift_cue(cue, offset_ms);
            let distance = if center_ms < shifted_cue.start_ms {
                shifted_cue.start_ms - center_ms
            } else if center_ms > shifted_cue.end_ms {
                center_ms - shifted_cue.end_ms
            } else {
                0
            };
            (distance, shifted_cue)
        })
        .collect();
    shifted.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.start_ms.cmp(&b.1.start_ms))
            .then_with(|| a.1.index.cmp(&b.1.index))
    });
    shifted.truncate(max_items);
    let mut selected: Vec<SubtitleCue> = shifted.into_iter().map(|(_, cue)| cue).collect();
    selected.sort_by(|a, b| {
        a.start_ms
            .cmp(&b.start_ms)
            .then_with(|| a.end_ms.cmp(&b.end_ms))
            .then_with(|| a.index.cmp(&b.index))
    });
    selected
}

fn shift_cue(cue: &SubtitleCue, offset_ms: i64) -> SubtitleCue {
    let new_s = cue.start_ms.saturating_add(offset_ms).max(0);
    let new_e = cue
        .end_ms
        .saturating_add(offset_ms)
        .max(new_s.saturating_add(10));
    SubtitleCue {
        index: cue.index,
        start_ms: new_s,
        end_ms: new_e,
        text: cue.text.clone(),
    }
}

/// Shift an internal subtitle track losslessly via `ffmpeg` stream copy:
/// only the selected subtitle stream's PTS are adjusted (with the `setts`
/// bitstream filter), while all video/audio streams and metadata are remuxed
/// untouched with `-c copy`. The replacement is atomic on the same directory
/// and optionally preserves a `.bak` backup.
pub fn shift_internal_subtitle_lossless(
    video_path: &Path,
    sub_stream_index: u32,
    offset_ms: i64,
    keep_backup: bool,
    tools: &ToolAvailability,
) -> Result<SyncResult, String> {
    let ffmpeg = require_ffmpeg(tools)?;
    if !video_path.exists() {
        return Err(tr!(
            "no existe el archivo de vídeo: {}",
            "video file does not exist: {}",
            video_path.display()
        ));
    }
    if offset_ms == 0 {
        return Ok(SyncResult {
            output_path: video_path.to_path_buf(),
            method: ts!(
                "subtítulo interno sin desplazamiento (0 ms)",
                "internal subtitle, no offset (0 ms)"
            )
            .to_string(),
            shifted_cues: 0,
            log: ts!(
                "No se aplicó ningún desplazamiento (0 ms); no se modificó el archivo.",
                "No offset applied (0 ms); the file was not modified."
            )
            .to_string(),
        });
    }

    let temp_output = build_video_temp_path(video_path);
    let temp_dir = temp_output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let source_bytes = fs::metadata(video_path).map(|m| m.len()).unwrap_or(0);
    crate::remux::ensure_sufficient_free_space(
        temp_dir,
        crate::remux::estimated_temp_space(source_bytes),
    )?;
    let offset_secs = offset_ms as f64 / 1000.0;
    // `setts` adjusts packet timestamps (PTS+DTS) in the stream timebase (TB).
    // Using the subtitle-only bitstream filter keeps video/audio packets untouched.
    let setts_expr = format!("setts=ts=TS{offset_secs:+.6}/TB");

    let output = crate::tools::command(&ffmpeg)
        .arg("-v")
        .arg("error")
        .arg("-y")
        .arg("-i")
        .arg(video_path)
        .arg("-map")
        .arg("0")
        .arg("-c")
        .arg("copy")
        .arg("-avoid_negative_ts")
        .arg("disabled")
        .arg(format!("-bsf:s:{sub_stream_index}"))
        .arg(setts_expr)
        .arg("-map_metadata")
        .arg("0")
        .arg("-map_chapters")
        .arg("0")
        .arg(&temp_output)
        .arg("-map")
        .arg(format!("0:s:{sub_stream_index}"))
        .arg("-c:s")
        .arg("copy")
        .arg("-f")
        .arg("framecrc")
        .arg("pipe:1")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| {
            tr!(
                "no se pudo ejecutar ffmpeg: {e}",
                "could not run ffmpeg: {e}"
            )
        })?;

    let log = String::from_utf8_lossy(&output.stderr).trim().to_string();

    if !output.status.success() {
        let _ = fs::remove_file(&temp_output);
        return Err(tr!(
            "ffmpeg falló al desplazar el subtítulo interno (exit={}): {log}",
            "ffmpeg failed to shift the internal subtitle (exit={}): {log}",
            output.status
        ));
    }

    let temp_meta = match fs::metadata(&temp_output) {
        Ok(meta) => meta,
        Err(e) => {
            let _ = fs::remove_file(&temp_output);
            return Err(tr!(
                "el archivo temporal no existe: {e}",
                "the temporary file does not exist: {e}"
            ));
        }
    };
    if temp_meta.len() == 0 {
        let _ = fs::remove_file(&temp_output);
        return Err(ts!(
            "el archivo temporal generado está vacío (0 bytes)",
            "the temporary file is empty (0 bytes)"
        )
        .to_string());
    }

    // Count shifted subtitle packets emitted by the single-pass `framecrc` output
    // without re-reading the entire remuxed video file a second time.
    let shifted_cues = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            !trimmed.is_empty() && !trimmed.starts_with('#')
        })
        .count();

    let backup_path = match crate::fsutil::safe_replace_file(video_path, &temp_output, keep_backup)
    {
        Ok(backup) => backup,
        Err(e) => {
            let _ = fs::remove_file(&temp_output);
            return Err(e);
        }
    };

    let mut full_log = tr!(
        "Subtítulo interno {sub_stream_index} desplazado {offset_ms:+} ms mediante stream copy (vídeo/audio intactos).",
        "Internal subtitle {sub_stream_index} shifted {offset_ms:+} ms by stream copy (video/audio untouched)."
    );
    if let Some(backup) = &backup_path {
        full_log.push_str(&tr!(
            " Copia de seguridad: {}",
            " Backup: {}",
            backup.display()
        ));
    }
    if !log.is_empty() {
        full_log.push_str(&format!(" {log}"));
    }

    Ok(SyncResult {
        output_path: video_path.to_path_buf(),
        method: ts!(
            "ffmpeg stream copy + setts (subtítulo interno)",
            "ffmpeg stream copy + setts (internal subtitle)"
        )
        .to_string(),
        shifted_cues,
        log: full_log,
    })
}

fn build_video_temp_path(source: &Path) -> PathBuf {
    let parent = source.parent().unwrap_or_else(|| Path::new("."));
    let stem = source
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "output".to_string());
    let ext = source
        .extension()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "mkv".to_string());
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    parent.join(format!(".{stem}.muxdesk.sync.tmp.{pid}.{nanos}.{ext}"))
}

/// Invoke `alass` (if installed) to auto-align an external subtitle against a video/reference.
pub fn auto_align_with_alass(
    video: &Path,
    subtitle: &Path,
    output: &Path,
    tools: &ToolAvailability,
) -> Result<SyncResult, String> {
    let Some(alass_bin) = &tools.alass.path else {
        return Err(ts!(
            "alass no está instalado. Instálalo (cargo install alass-cli) o usa --offset-ms <ms>.",
            "alass is not installed. Install it (cargo install alass-cli) or use --offset-ms <ms>."
        )
        .to_string());
    };

    let out = crate::tools::command(alass_bin)
        .arg(video)
        .arg(subtitle)
        .arg(output)
        .output()
        .map_err(|e| tr!("error ejecutando alass: {e}", "error running alass: {e}"))?;

    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
    .trim()
    .to_string();

    if !out.status.success() {
        return Err(tr!(
            "alass falló (exit={}): {log}",
            "alass failed (exit={}): {log}",
            out.status
        ));
    }

    Ok(SyncResult {
        output_path: output.to_path_buf(),
        method: "alass auto-align".to_string(),
        shifted_cues: 0,
        log,
    })
}

/// Compute a non-destructive automatic alignment proposal for a subtitle
/// against a video's audio waveform. Never modifies the original subtitle.
///
/// When `alass` is installed and the subtitle comes from a file on disk, a
/// temporary alass alignment is used and converted to a median offset. Otherwise
/// (and as fallback) a pure-Rust energy-mask normalized cross-correlation over
/// `[-max_search_ms, +max_search_ms]` is used.
pub fn propose_auto_align(
    video_path: &Path,
    doc: &SubtitleDocument,
    waveform: &WaveformData,
    max_search_ms: i64,
    tools: &ToolAvailability,
) -> Result<AutoAlignProposal, String> {
    if tools.alass.available
        && let Some(source) = doc.source_path.as_ref().filter(|p| p.exists())
    {
        match propose_with_alass(video_path, doc, source, tools) {
            Ok(proposal) => return Ok(proposal),
            Err(alass_err) => {
                let mut proposal = propose_with_correlation(doc, waveform, max_search_ms)?;
                proposal.notes = tr!(
                    "alass no pudo completarse ({alass_err}); {}",
                    "alass could not finish ({alass_err}); {}",
                    proposal.notes
                );
                return Ok(proposal);
            }
        }
    }
    propose_with_correlation(doc, waveform, max_search_ms)
}

fn propose_with_alass(
    video_path: &Path,
    doc: &SubtitleDocument,
    source: &Path,
    tools: &ToolAvailability,
) -> Result<AutoAlignProposal, String> {
    let alass_bin = tools
        .alass
        .path
        .clone()
        .unwrap_or_else(|| PathBuf::from("alass"));
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty())
        .unwrap_or(match doc.format {
            SubtitleFormat::Srt => "srt",
            SubtitleFormat::Ass => "ass",
        });
    let tmp_output = std::env::temp_dir().join(format!("muxdesk_alass_{pid}_{nanos}.{ext}"));

    let out = crate::tools::command(&alass_bin)
        .arg(video_path)
        .arg(source)
        .arg(&tmp_output)
        .output()
        .map_err(|e| tr!("error ejecutando alass: {e}", "error running alass: {e}"))?;
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
    .trim()
    .to_string();
    if !out.status.success() {
        let _ = fs::remove_file(&tmp_output);
        return Err(tr!(
            "alass falló (exit={}): {log}",
            "alass failed (exit={}): {log}",
            out.status
        ));
    }

    let shifted_doc = parse_subtitle_file(&tmp_output);
    let _ = fs::remove_file(&tmp_output);
    let shifted_doc = shifted_doc?;

    let mut deltas = Vec::new();
    for (original, shifted) in doc.cues.iter().zip(shifted_doc.cues.iter()) {
        deltas.push(shifted.start_ms.saturating_sub(original.start_ms));
    }
    if deltas.is_empty() {
        return Err(ts!(
            "alass no devolvió subtítulos alineados",
            "alass returned no aligned subtitles"
        )
        .to_string());
    }

    let offset_ms = median_i64(&deltas);
    let deviations: Vec<i64> = deltas
        .iter()
        .map(|delta| (delta - offset_ms).abs())
        .collect();
    let mad_ms = median_i64(&deviations);
    let confidence = (1.0 - (mad_ms as f32 / 500.0)).clamp(0.0, 1.0);
    let log_snippet: String = log.chars().take(400).collect();

    let notes = if log_snippet.is_empty() {
        tr!(
            "alass: {} cues analizados, desviación mediana {mad_ms} ms.",
            "alass: {} cues analysed, median deviation {mad_ms} ms.",
            deltas.len()
        )
    } else {
        tr!(
            "alass: {} cues analizados, desviación mediana {mad_ms} ms. {log_snippet}",
            "alass: {} cues analysed, median deviation {mad_ms} ms. {log_snippet}",
            deltas.len()
        )
    };

    Ok(AutoAlignProposal {
        offset_ms,
        confidence,
        method: "alass".to_string(),
        notes,
    })
}

fn propose_with_correlation(
    doc: &SubtitleDocument,
    waveform: &WaveformData,
    max_search_ms: i64,
) -> Result<AutoAlignProposal, String> {
    if waveform.sample_rate_hz == 0 {
        return Err(ts!(
            "la forma de onda tiene sample_rate_hz = 0",
            "the waveform has sample_rate_hz = 0"
        )
        .to_string());
    }
    let n = waveform.peaks.len();
    if n == 0 {
        return Err(ts!(
            "la forma de onda está vacía; no se puede alinear.",
            "the waveform is empty; cannot align."
        )
        .to_string());
    }

    let hz = waveform.sample_rate_hz as f64;
    let bin_ms = 1000.0 / hz;
    let audio_mask = speech_activity_mask(&waveform.peaks);

    let mut subtitle_mask = vec![0.0_f32; n];
    for cue in &doc.cues {
        if cue.end_ms <= cue.start_ms {
            continue;
        }
        let start_bin = ((cue.start_ms.max(0) as f64) / bin_ms).floor() as i64;
        let end_bin = (cue.end_ms as f64 / bin_ms).ceil() as i64;
        let start = start_bin.clamp(0, n as i64) as usize;
        let end = end_bin.clamp(start as i64, n as i64) as usize;
        for value in &mut subtitle_mask[start..end] {
            *value = 1.0;
        }
    }

    let bound_ms = max_search_ms.max(0);
    let raw_max_lag = if bound_ms == 0 {
        0
    } else {
        ((bound_ms as f64) * hz / 1000.0).ceil() as i64
    };
    let max_lag = raw_max_lag.min((n as i64 - 1).max(0));

    let mut best_lag: i64 = 0;
    let mut best_score: f64 = -1.0;

    let total_ops = (n as i64).saturating_mul(max_lag.saturating_mul(2).saturating_add(1));
    let coarse_step: i64 = if max_lag > 8 && total_ops > 2_000_000 {
        4
    } else {
        1
    };

    if coarse_step == 1 {
        for lag in -max_lag..=max_lag {
            consider_lag(
                lag,
                &audio_mask,
                &subtitle_mask,
                &mut best_lag,
                &mut best_score,
            );
        }
    } else {
        let mut lag = -max_lag;
        while lag <= max_lag {
            consider_lag(
                lag,
                &audio_mask,
                &subtitle_mask,
                &mut best_lag,
                &mut best_score,
            );
            lag += coarse_step;
        }
        if max_lag % coarse_step != 0 {
            consider_lag(
                max_lag,
                &audio_mask,
                &subtitle_mask,
                &mut best_lag,
                &mut best_score,
            );
        }
        let center = best_lag;
        let lo = (center - coarse_step).max(-max_lag);
        let hi = (center + coarse_step).min(max_lag);
        for lag in lo..=hi {
            consider_lag(
                lag,
                &audio_mask,
                &subtitle_mask,
                &mut best_lag,
                &mut best_score,
            );
        }
    }

    let offset_ms = ((best_lag as f64) * 1000.0 / hz)
        .round()
        .clamp(-(bound_ms as f64), bound_ms as f64) as i64;
    let confidence = if best_score.is_finite() && best_score > 0.0 {
        best_score.clamp(0.0, 1.0) as f32
    } else {
        0.0
    };

    let audio_active = audio_mask.iter().filter(|&&v| v > 0.0).count();
    let sub_active = subtitle_mask.iter().filter(|&&v| v > 0.0).count();
    let notes = if doc.cues.is_empty() {
        ts!(
            "No hay subtítulos para correlacionar; desplazamiento propuesto 0 ms.",
            "No subtitles to correlate; proposed offset 0 ms."
        )
        .to_string()
    } else if audio_active == 0 {
        ts!(
            "No se detectó actividad de habla en la forma de onda; desplazamiento propuesto 0 ms.",
            "No speech activity found in the waveform; proposed offset 0 ms."
        )
        .to_string()
    } else if sub_active == 0 {
        ts!(
            "Los subtítulos no caen dentro de la duración analizada del audio.",
            "The subtitles fall outside the analysed audio."
        )
        .to_string()
    } else {
        tr!(
            "Correlación de máscaras de actividad ({n} bins a {:.1} Hz): audio activo {audio_active} bins, subtítulos {sub_active} bins; lag óptimo {best_lag} bins (~{offset_ms:+} ms), similitud {:.3}.",
            "Activity mask correlation ({n} bins at {:.1} Hz): active audio {audio_active} bins, subtitles {sub_active} bins; best lag {best_lag} bins (~{offset_ms:+} ms), similarity {:.3}.",
            waveform.sample_rate_hz as f32,
            confidence
        )
    };

    Ok(AutoAlignProposal {
        offset_ms,
        confidence,
        method: ts!(
            "correlación de energía de audio (built-in)",
            "audio energy correlation (built-in)"
        )
        .to_string(),
        notes,
    })
}

fn speech_activity_mask(peaks: &[f32]) -> Vec<f32> {
    let n = peaks.len();
    if n == 0 {
        return Vec::new();
    }
    let clean: Vec<f32> = peaks
        .iter()
        .map(|&p| {
            if p.is_finite() {
                p.clamp(0.0, 1.0)
            } else {
                0.0
            }
        })
        .collect();
    let mut sorted = clean.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let median = if n % 2 == 1 {
        sorted[n / 2]
    } else {
        0.5 * (sorted[n / 2 - 1] + sorted[n / 2])
    };
    let mean = sorted.iter().map(|&v| v as f64).sum::<f64>() / n as f64;
    let variance = sorted
        .iter()
        .map(|&v| {
            let delta = v as f64 - mean;
            delta * delta
        })
        .sum::<f64>()
        / n as f64;
    let std = variance.sqrt() as f32;
    let max_peak = sorted.last().copied().unwrap_or(0.0);
    if max_peak <= 0.0001 {
        return vec![0.0; n];
    }

    let threshold = if std <= 1e-6 {
        if median > 0.05 { 0.0 } else { f32::MAX }
    } else {
        (median + 0.35 * std).min(max_peak * 0.9)
    };

    clean
        .iter()
        .map(|&peak| {
            if peak > threshold && peak > 0.0001 {
                1.0
            } else {
                0.0
            }
        })
        .collect()
}

fn consider_lag(
    lag: i64,
    audio: &[f32],
    subtitles: &[f32],
    best_lag: &mut i64,
    best_score: &mut f64,
) {
    let score = lag_score(audio, subtitles, lag);
    let score_eps = 1e-9;
    let better = score > *best_score + score_eps
        || ((score - *best_score).abs() <= score_eps && lag.abs() < best_lag.abs());
    if better {
        *best_score = score;
        *best_lag = lag;
    }
}

fn lag_score(audio: &[f32], subtitles: &[f32], lag: i64) -> f64 {
    let n = audio.len() as i64;
    let start = lag.max(0);
    let end = (n + lag).min(n);
    if start >= end {
        return 0.0;
    }
    let mut dot = 0.0_f64;
    let mut norm_a = 0.0_f64;
    let mut norm_s = 0.0_f64;
    for t in start..end {
        let a = audio[t as usize] as f64;
        let s = subtitles[(t - lag) as usize] as f64;
        dot += a * s;
        norm_a += a * a;
        norm_s += s * s;
    }
    if norm_a <= 0.0 || norm_s <= 0.0 {
        0.0
    } else {
        (dot / (norm_a.sqrt() * norm_s.sqrt())).clamp(0.0, 1.0)
    }
}

fn median_i64(values: &[i64]) -> i64 {
    if values.is_empty() {
        return 0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        (((sorted[mid - 1] as i128) + (sorted[mid] as i128)) / 2) as i64
    }
}

fn require_ffmpeg(tools: &ToolAvailability) -> Result<PathBuf, String> {
    if !tools.ffmpeg.available {
        return Err(ts!(
            "ffmpeg no está instalado; instálalo para procesar/extraer subtítulos.",
            "ffmpeg is not installed; install it to process or extract subtitles."
        )
        .to_string());
    }
    Ok(tools
        .ffmpeg
        .path
        .clone()
        .unwrap_or_else(|| PathBuf::from("ffmpeg")))
}

/// Parse `HH:MM:SS,mmm`, `HH:MM:SS.mmm`, `MM:SS.mmm` or `H:MM:SS.cc` into ms.
fn parse_hms_timestamp(ts: &str) -> Option<i64> {
    let clean = ts.split_whitespace().next()?.trim();
    if clean.is_empty() {
        return None;
    }
    let (hms, frac) = clean.split_once(',').or_else(|| clean.split_once('.'))?;
    let parts: Vec<&str> = hms.split(':').collect();
    let (h, m, s) = match parts.as_slice() {
        [h, m, s] => (
            h.parse::<i64>().ok()?,
            m.parse::<i64>().ok()?,
            s.parse::<i64>().ok()?,
        ),
        [m, s] => (0, m.parse::<i64>().ok()?, s.parse::<i64>().ok()?),
        _ => return None,
    };
    if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let total_s = h
        .checked_mul(3600)?
        .checked_add(m.checked_mul(60)?)?
        .checked_add(s)?;
    let ms = match frac.len() {
        1 => frac.parse::<i64>().ok()? * 100,
        2 => frac.parse::<i64>().ok()? * 10,
        3 => frac.parse::<i64>().ok()?,
        _ => frac[..3].parse::<i64>().ok()?,
    };
    total_s.checked_mul(1000)?.checked_add(ms)
}

fn parse_srt_ts(ts: &str) -> Option<i64> {
    parse_hms_timestamp(ts)
}

fn parse_ass_ts(ts: &str) -> Option<i64> {
    parse_hms_timestamp(ts)
}

fn format_srt_ts(total_ms: i64) -> String {
    let clamped = total_ms.max(0);
    let ms = clamped % 1000;
    let total_s = clamped / 1000;
    let s = total_s % 60;
    let m = (total_s / 60) % 60;
    let h = total_s / 3600;
    format!("{h:02}:{m:02}:{s:02},{ms:03}")
}

fn format_ass_ts(total_ms: i64) -> String {
    let clamped = total_ms.max(0);
    let total_cs = clamped.saturating_add(5) / 10;
    let cs = total_cs % 100;
    let total_s = total_cs / 100;
    let s = total_s % 60;
    let m = (total_s / 60) % 60;
    let h = total_s / 3600;
    format!("{h}:{m:02}:{s:02}.{cs:02}")
}
