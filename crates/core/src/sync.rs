use crate::cache::MetadataCache;
use crate::model::MediaFile;
use crate::parser::inspect_media_file;
use crate::tools::ToolAvailability;
use crate::waveform::WaveformData;
use crate::{tr, ts};
use serde::{Deserialize, Serialize};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::Stdio;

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
///
/// Only the timestamps change: the text encoding, the line endings and the settings
/// after the end time of an SRT cue are kept byte for byte.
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
    let text = AsciiView::new(&bytes);
    let format =
        detect_subtitle_format(input, &String::from_utf8_lossy(&text.ascii)).ok_or_else(|| {
            tr!(
                "formato de subtítulo no soportado para {}",
                "unsupported subtitle format for {}",
                input.display()
            )
        })?;

    let (content, shifted_cues) = text.shifted(&bytes, format, offset_ms);
    crate::fsutil::write_atomic(output, &content, false).map_err(|e| {
        tr!(
            "error escribiendo {}: {e}",
            "error writing {}: {e}",
            output.display()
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Utf16Order {
    Little,
    Big,
}

fn utf16_order(bytes: &[u8]) -> Option<Utf16Order> {
    match bytes {
        [0xFF, 0xFE, ..] => Some(Utf16Order::Little),
        [0xFE, 0xFF, ..] => Some(Utf16Order::Big),
        _ => None,
    }
}

/// UTF-16 code units, byte order mark included. A stray last byte is left out.
fn utf16_units(bytes: &[u8], order: Utf16Order) -> impl Iterator<Item = u16> + '_ {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(move |unit| match order {
            Utf16Order::Little => u16::from_le_bytes(*unit),
            Utf16Order::Big => u16::from_be_bytes(*unit),
        })
}

/// The ASCII side of a subtitle file, which is where its timestamps live. Only those are
/// ever rewritten, so every other byte survives whatever the encoding of the text is.
struct AsciiView {
    /// One byte per code unit, with `0xFF` for the UTF-16 units that are not ASCII.
    ascii: Vec<u8>,
    /// Set when each entry of `ascii` stands for two bytes of the file.
    utf16: Option<Utf16Order>,
}

impl AsciiView {
    fn new(bytes: &[u8]) -> Self {
        let utf16 = utf16_order(bytes);
        let ascii = match utf16 {
            Some(order) => utf16_units(bytes, order)
                .map(|unit| if unit < 0x80 { unit as u8 } else { 0xFF })
                .collect(),
            None => bytes.to_vec(),
        };
        Self { ascii, utf16 }
    }

    /// `bytes` with the cue times of every line moved, and how many cues were moved.
    fn shifted(&self, bytes: &[u8], format: SubtitleFormat, offset_ms: i64) -> (Vec<u8>, usize) {
        let width = if self.utf16.is_some() { 2 } else { 1 };
        let mut out = Vec::with_capacity(bytes.len() + 64);
        let mut copied = 0usize;
        let mut cues = 0usize;
        // A byte order mark would hide the first timestamp of the file.
        let mut line_start = if self.utf16.is_some() {
            1
        } else if bytes.starts_with(b"\xEF\xBB\xBF") {
            3
        } else {
            0
        };
        while line_start < self.ascii.len() {
            let rest = &self.ascii[line_start..];
            let len = rest
                .iter()
                .position(|b| matches!(b, b'\n' | b'\r'))
                .unwrap_or(rest.len());
            let times = match format {
                SubtitleFormat::Srt => srt_line_times(&rest[..len]),
                SubtitleFormat::Ass => ass_line_times(&rest[..len]),
            };
            if let Some([start, end]) = times {
                let (new_start, new_end) = shift_times(start.ms, end.ms, offset_ms);
                for (time, ms) in [(start, new_start), (end, new_end)] {
                    let text = match format {
                        SubtitleFormat::Srt => format_srt_ts(ms),
                        SubtitleFormat::Ass => format_ass_ts(ms),
                    };
                    out.extend_from_slice(&bytes[copied..(line_start + time.span.start) * width]);
                    match self.utf16 {
                        None => out.extend_from_slice(text.as_bytes()),
                        Some(Utf16Order::Little) => out.extend(text.bytes().flat_map(|b| [b, 0])),
                        Some(Utf16Order::Big) => out.extend(text.bytes().flat_map(|b| [0, b])),
                    }
                    copied = (line_start + time.span.end) * width;
                }
                cues += 1;
            }
            line_start += len + 1;
        }
        out.extend_from_slice(&bytes[copied..]);
        (out, cues)
    }
}

/// A timestamp and where it sits in its line.
struct TimeSpan {
    ms: i64,
    span: Range<usize>,
}

/// The timestamp `line` has at `from`, after optional blanks.
fn time_at(line: &[u8], from: usize) -> Option<TimeSpan> {
    let blanks = line[from..].iter().take_while(|b| b.is_ascii_whitespace());
    let start = from + blanks.count();
    let digits = line[start..]
        .iter()
        .take_while(|b| b.is_ascii_digit() || matches!(b, b':' | b',' | b'.'));
    let end = start + digits.count();
    let ms = parse_hms_timestamp(std::str::from_utf8(&line[start..end]).ok()?)?;
    Some(TimeSpan {
        ms,
        span: start..end,
    })
}

/// `HH:MM:SS,mmm --> HH:MM:SS,mmm`, with anything after it.
fn srt_line_times(line: &[u8]) -> Option<[TimeSpan; 2]> {
    let arrow = line.windows(3).position(|w| w == b"-->")?;
    Some([time_at(&line[..arrow], 0)?, time_at(line, arrow + 3)?])
}

/// `Dialogue: layer,start,end,...` with its ten fields.
fn ass_line_times(line: &[u8]) -> Option<[TimeSpan; 2]> {
    let text = line.trim_ascii_start();
    if !text.get(..9)?.eq_ignore_ascii_case(b"dialogue:") {
        return None;
    }
    let mut commas = line
        .iter()
        .enumerate()
        .filter(|(_, b)| **b == b',')
        .map(|(at, _)| at);
    let (first, second, third) = (commas.next()?, commas.next()?, commas.next()?);
    // Without the ninth comma the line has no text field.
    commas.nth(5)?;
    Some([
        time_at(&line[..second], first + 1)?,
        time_at(&line[..third], second + 1)?,
    ])
}

/// New start and end of a cue: never before zero and always visible for a moment.
fn shift_times(start_ms: i64, end_ms: i64, offset_ms: i64) -> (i64, i64) {
    let start = start_ms.saturating_add(offset_ms).max(0);
    let end = end_ms
        .saturating_add(offset_ms)
        .max(start.saturating_add(10));
    (start, end)
}

/// Text of a subtitle file: UTF-16 with a byte order mark, UTF-8, or else Windows-1252,
/// the usual encoding of older Western subtitles.
fn decode_subtitle_text(bytes: Vec<u8>) -> String {
    /// Windows-1252 between 0x80 and 0x9F; the rest is Latin-1.
    const CP1252: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    if let Some(order) = utf16_order(&bytes) {
        return char::decode_utf16(utf16_units(&bytes, order))
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect();
    }
    String::from_utf8(bytes).unwrap_or_else(|e| {
        e.as_bytes()
            .iter()
            .map(|&b| match b {
                0x80..=0x9F => CP1252[usize::from(b - 0x80)],
                _ => char::from(b),
            })
            .collect()
    })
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
    let content = decode_subtitle_text(bytes);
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
    let (new_s, new_e) = shift_times(cue.start_ms, cue.end_ms, offset_ms);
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

    // Both are compared with the result before the video is replaced.
    let allow_ffprobe = tools.ffprobe.available;
    let source_print = crate::fsutil::fingerprint(video_path)?;
    let source_media = inspect_media_file(video_path, allow_ffprobe)?;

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

    let replaced = verify_shifted_video(&source_media, &temp_output, allow_ffprobe)
        .and_then(|()| {
            if crate::fsutil::fingerprint(video_path)? == source_print {
                return Ok(());
            }
            Err(ts!(
                "el vídeo cambió mientras se procesaba; no se ha reemplazado",
                "the video changed while it was being processed; it was not replaced"
            )
            .to_string())
        })
        .and_then(|()| crate::fsutil::safe_replace_file(video_path, &temp_output, keep_backup));
    let backup_path = match replaced {
        Ok(backup) => backup,
        Err(e) => {
            let _ = fs::remove_file(&temp_output);
            return Err(e);
        }
    };
    if let Ok(cache) = MetadataCache::open_default() {
        let _ = cache.invalidate(video_path);
    }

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

/// The new video must have the tracks of the original and, if it had one, a duration.
fn verify_shifted_video(
    source: &MediaFile,
    temp_output: &Path,
    allow_ffprobe: bool,
) -> Result<(), String> {
    let result = inspect_media_file(temp_output, allow_ffprobe).map_err(|e| {
        tr!(
            "no se pudieron leer las cabeceras del archivo generado: {e}",
            "could not read the headers of the new file: {e}"
        )
    })?;
    let tracks = |media: &MediaFile| {
        [
            media.video_tracks.len(),
            media.audio_tracks.len(),
            media.subtitle_tracks.len(),
        ]
    };
    let (expected, found) = (tracks(source), tracks(&result));
    if expected != found {
        return Err(tr!(
            "el archivo generado no tiene las mismas pistas de vídeo, audio y subtítulos (esperadas {expected:?}, encontradas {found:?}); original intacto",
            "the new file does not have the same video, audio and subtitle tracks (expected {expected:?}, found {found:?}); original untouched"
        ));
    }
    let has_duration = |media: &MediaFile| media.duration_ms.is_some_and(|ms| ms > 0);
    if has_duration(source) && !has_duration(&result) {
        return Err(ts!(
            "el archivo generado no tiene duración; original intacto",
            "the new file has no duration; original untouched"
        )
        .to_string());
    }
    Ok(())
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
    let unique = crate::fsutil::unique_suffix();
    parent.join(format!(".{stem}.muxdesk.sync.tmp.{unique}.{ext}"))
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
    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty())
        .unwrap_or(match doc.format {
            SubtitleFormat::Srt => "srt",
            SubtitleFormat::Ass => "ass",
        });
    let tmp_output = std::env::temp_dir().join(format!(
        "muxdesk_alass_{}.{ext}",
        crate::fsutil::unique_suffix()
    ));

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

    // Over the whole masks, not just the part that overlaps at each lag: otherwise a
    // single pair of active bins touching at an extreme lag would be a perfect match.
    let energy = |mask: &[f32]| mask.iter().map(|&v| f64::from(v * v)).sum::<f64>();
    let norm = (energy(&audio_mask) * energy(&subtitle_mask)).sqrt();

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
                norm,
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
                norm,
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
                norm,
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
                norm,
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
    norm: f64,
    best_lag: &mut i64,
    best_score: &mut f64,
) {
    let score = lag_score(audio, subtitles, lag, norm);
    let score_eps = 1e-9;
    let better = score > *best_score + score_eps
        || ((score - *best_score).abs() <= score_eps && lag.abs() < best_lag.abs());
    if better {
        *best_score = score;
        *best_lag = lag;
    }
}

/// Similarity in `0.0..=1.0` of the masks with the subtitles moved by `lag` bins.
/// Activity pushed out of the audio counts as not matching.
fn lag_score(audio: &[f32], subtitles: &[f32], lag: i64, norm: f64) -> f64 {
    let n = audio.len() as i64;
    let start = lag.max(0);
    let end = (n + lag).min(n);
    if start >= end || norm <= 0.0 {
        return 0.0;
    }
    let dot: f64 = (start..end)
        .map(|t| f64::from(audio[t as usize] * subtitles[(t - lag) as usize]))
        .sum();
    (dot / norm).clamp(0.0, 1.0)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn shift(content: &[u8], format: SubtitleFormat, offset_ms: i64) -> (Vec<u8>, usize) {
        AsciiView::new(content).shifted(content, format, offset_ms)
    }

    fn utf16(text: &str, to_bytes: fn(u16) -> [u8; 2]) -> Vec<u8> {
        format!("\u{feff}{text}")
            .encode_utf16()
            .flat_map(to_bytes)
            .collect()
    }

    #[test]
    fn srt_shift_changes_nothing_but_the_times() {
        // Windows-1252 text, mixed line endings, cue settings and no final newline.
        let source = b"1\r\n00:00:01,500 --> 00:00:03,000  X1:10 X2:20\r\n\xBFQu\xE9 ma\xF1ana? \x80\r\n\r\n2\n00:00:05.000-->00:00:06,250\t{\\an8}\nfin --> no";
        let (shifted, cues) = shift(source, SubtitleFormat::Srt, 1250);
        assert_eq!(cues, 2);
        let expected = b"1\r\n00:00:02,750 --> 00:00:04,250  X1:10 X2:20\r\n\xBFQu\xE9 ma\xF1ana? \x80\r\n\r\n2\n00:00:06,250-->00:00:07,500\t{\\an8}\nfin --> no";
        assert_eq!(shifted, expected);
        // Never before zero, and still visible.
        let (clamped, _) = shift(b"00:00:01,000 --> 00:00:02,000", SubtitleFormat::Srt, -9000);
        assert_eq!(clamped, b"00:00:00,000 --> 00:00:00,010");
    }

    #[test]
    fn a_byte_order_mark_does_not_hide_the_first_cue() {
        let (shifted, cues) = shift(
            b"\xEF\xBB\xBF00:00:01,000 --> 00:00:02,000\nHola",
            SubtitleFormat::Srt,
            500,
        );
        assert_eq!(cues, 1);
        assert_eq!(shifted, b"\xEF\xBB\xBF00:00:01,500 --> 00:00:02,500\nHola");
    }

    #[test]
    fn utf16_files_keep_their_encoding() {
        let srt = |a: &str, b: &str| format!("1\r\n{a} --> {b} X1:0\r\n¿Mañana? 日本 🎬\r\n");
        for to_bytes in [u16::to_le_bytes, u16::to_be_bytes] {
            let source = utf16(&srt("00:00:01,000", "00:00:02,000"), to_bytes);
            let (shifted, cues) = shift(&source, SubtitleFormat::Srt, 500);
            assert_eq!(cues, 1);
            assert_eq!(
                shifted,
                utf16(&srt("00:00:01,500", "00:00:02,500"), to_bytes)
            );
            let doc = parse_subtitle_str(&decode_subtitle_text(source), SubtitleFormat::Srt);
            assert_eq!(doc.cues[0].text, "¿Mañana? 日本 🎬");
        }
    }

    #[test]
    fn ass_shift_changes_nothing_but_the_times() {
        let source = b"[Events]\r\nDialogue: 0, 0:00:01.00,0:00:02.50 ,Default,,0,0,0,,{\\i1}\xA1Ma\xF1ana, s\xED!\r\nComment: 0,0:00:01.00,0:00:02.50,Default,,0,0,0,,x\r\nDialogue: 0,0:00:01.00,0:00:02.50,short\r\n";
        let (shifted, cues) = shift(source, SubtitleFormat::Ass, 500);
        assert_eq!(cues, 1);
        let expected = b"[Events]\r\nDialogue: 0, 0:00:01.50,0:00:03.00 ,Default,,0,0,0,,{\\i1}\xA1Ma\xF1ana, s\xED!\r\nComment: 0,0:00:01.00,0:00:02.50,Default,,0,0,0,,x\r\nDialogue: 0,0:00:01.00,0:00:02.50,short\r\n";
        assert_eq!(shifted, expected);
    }

    #[test]
    fn windows_1252_text_is_readable() {
        let text = decode_subtitle_text(b"\xBFQu\xE9 ma\xF1ana? 5 \x80 \x93x\x94".to_vec());
        assert_eq!(text, "¿Qué mañana? 5 € “x”");
    }

    #[test]
    fn touching_edges_do_not_beat_the_real_alignment() {
        // One bin is 100 ms. The dialogue is one second late, and the audio also has a
        // click in its first bin that the last subtitle bin can reach at an extreme lag.
        let mut peaks = vec![0.0_f32; 100];
        peaks[0] = 1.0;
        for range in [40..48, 60..65, 80..93] {
            // One silent bin per line, so the real match is good but not perfect.
            peaks[range.start + 1..range.end].fill(1.0);
        }
        let cue = |start: i64, end: i64| SubtitleCue {
            index: 1,
            start_ms: start * 100,
            end_ms: end * 100,
            text: "x".into(),
        };
        let doc = SubtitleDocument {
            format: SubtitleFormat::Srt,
            cues: vec![cue(30, 38), cue(50, 55), cue(70, 83)],
            raw_content: String::new(),
            source_path: None,
        };
        let wave = |peaks: Vec<f32>| WaveformData {
            duration_ms: 10_000,
            sample_rate_hz: 10,
            peaks,
            audio_stream_index: 0,
        };
        let real = propose_with_correlation(&doc, &wave(peaks), 9_900).unwrap();
        assert_eq!(real.offset_ms, 1000, "{}", real.notes);
        assert!(real.confidence > 0.9);

        // Only the click: whatever touches it is not a trustworthy match.
        let mut click = vec![0.0_f32; 100];
        click[0] = 1.0;
        let spurious = propose_with_correlation(&doc, &wave(click), 9_900).unwrap();
        assert!(spurious.confidence < 0.3, "{}", spurious.notes);
    }
}
