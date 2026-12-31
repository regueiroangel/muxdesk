//! Pictures, sound, waveforms and subtitle timing: `muxdesk_core::{preview, waveform, sync}`.
//!
//! `subtitle` counts the tracks inside the video first and the separate files after them, in the
//! order `adapt` lists them.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use muxdesk_core::{
    SubtitleDocument, ToolAvailability, WaveformData, extract_internal_subtitle,
    extract_preview_frame, extract_short_audio_preview, extract_waveform, load_cached_waveform,
    parse_subtitle_file, play_short_preview_external, propose_auto_align, save_cached_waveform,
};
use muxdesk_ui::model::*;
use muxdesk_ui::{Error, ErrorKind, Result};

use super::{Control, Service};

const PEAKS_PER_SECOND: u32 = 25;
const LISTEN_MS: u64 = 3_000;
/// How far either way automatic alignment looks.
const ALIGN_SEARCH_MS: i64 = 20_000;

/// The newest frame request for each file. A newer request cancels the older one, so a fast
/// moving time slider does not pile up `ffmpeg` processes.
static FRAMES: LazyLock<Mutex<HashMap<String, Arc<AtomicBool>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn frame(s: &Service, file: &FileId, at_ms: u64, max_width: u32) -> Result<Frame> {
    let media = s.media(file)?;
    let path = media.path;
    let lang = s.settings.load().lang;
    let tools = ToolAvailability::detect_fast();
    if !tools.ffmpeg.available {
        return Err(missing_ffmpeg("ffmpeg is required to extract a frame."));
    }
    if !path.is_file() {
        return Err(not_found(&path));
    }
    let token = Arc::new(AtomicBool::new(false));
    {
        let mut latest = FRAMES.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(older) = latest.insert(file.0.clone(), token.clone()) {
            older.store(true, Ordering::Relaxed);
        }
    }
    let result = s.speaking(lang, || {
        extract_preview_frame(&path, at_ms, max_width, &tools, Some(token.as_ref()))
    });
    {
        let mut latest = FRAMES.lock().unwrap_or_else(PoisonError::into_inner);
        if latest
            .get(&file.0)
            .is_some_and(|current| Arc::ptr_eq(current, &token))
        {
            latest.remove(&file.0);
        }
    }
    if token.load(Ordering::Relaxed) {
        return Err(ErrorKind::Cancelled.into());
    }
    let frame = result.map_err(|detail| Error::new(ErrorKind::Unreadable, detail))?;
    Ok(Frame {
        at_ms: frame.timestamp_ms,
        width: frame.width,
        height: frame.height,
        rgba: frame.rgba,
    })
}

pub fn listen(s: &Service, file: &FileId, audio: u32, at_ms: u64) -> Result<Sound> {
    let media = s.media(file)?;
    check_audio(&media, audio)?;
    let path = media.path;
    let lang = s.settings.load().lang;
    let tools = ToolAvailability::detect_fast();
    if !tools.ffmpeg.available {
        return Err(missing_ffmpeg("ffmpeg is required to listen to a preview."));
    }
    if !path.is_file() {
        return Err(not_found(&path));
    }
    s.speaking(lang, || {
        let wav = extract_short_audio_preview(&path, at_ms, LISTEN_MS, audio, &tools)
            .map_err(|detail| Error::new(ErrorKind::Unreadable, detail))?;
        // Rune has no sound yet, so `ffplay` plays it, as in the egui app. This ends when the
        // sound does.
        let played = play_short_preview_external(&wav);
        let _ = fs::remove_file(&wav);
        played.map_err(|detail| Error::new(ErrorKind::Other, detail))?;
        Ok(Sound::PlayingElsewhere)
    })
}

/// The words of a line, without the marks for italics, colour or place that players do not show.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['<', '{']) {
        out.push_str(&rest[..at]);
        let mark = &rest[at..];
        let close = if mark.starts_with('<') { '>' } else { '}' };
        let end = mark.find(close).filter(|end| is_mark(&mark[1..*end]));
        let skip = end.map_or(1, |end| end + 1);
        if end.is_none() {
            out.push_str(&mark[..1]);
        }
        rest = &mark[skip..];
    }
    out.push_str(rest);
    out
}

/// `i`, `/b`, `font color="red"`, `\an8`: anything else in brackets is text of the line.
fn is_mark(inside: &str) -> bool {
    let name = inside.trim_start_matches('/');
    let name = name.split([' ', '.']).next().unwrap_or(name);
    inside.starts_with('\\')
        || ["i", "b", "u", "s", "font", "c", "v", "ruby", "rt"]
            .iter()
            .any(|known| name.eq_ignore_ascii_case(known))
}

pub fn waveform(s: &Service, file: &FileId, audio: u32, control: &Control) -> Result<Waveform> {
    let media = s.media(file)?;
    let lang = s.settings.load().lang;
    let data = s.speaking(lang, || load_waveform(&media, audio, control))?;
    Ok(Waveform {
        points_per_second: data.sample_rate_hz,
        peaks: data.peaks,
    })
}

pub fn cues(s: &Service, file: &FileId, subtitle: u32) -> Result<Vec<Cue>> {
    let media = s.media(file)?;
    let lang = s.settings.load().lang;
    s.speaking(lang, || {
        let tools = ToolAvailability::detect_fast();
        let doc = load_subtitle(&media, subtitle, &tools)?;
        Ok(doc
            .cues
            .into_iter()
            .map(|cue| Cue {
                start_ms: cue.start_ms,
                end_ms: cue.end_ms,
                text: plain(&cue.text),
            })
            .collect())
    })
}

pub fn align(s: &Service, request: &AlignRequest, control: &Control) -> Result<Alignment> {
    if control.cancelled() {
        return Err(ErrorKind::Cancelled.into());
    }
    let media = s.media(&request.file)?;
    let tools = ToolAvailability::detect_fast();
    if !media.path.is_file() {
        return Err(not_found(&media.path));
    }
    s.speaking(request.lang, || {
        let doc = load_subtitle(&media, request.subtitle, &tools)?;
        if control.cancelled() {
            return Err(ErrorKind::Cancelled.into());
        }
        let waveform = load_waveform(&media, request.audio, control)?;
        if control.cancelled() {
            return Err(ErrorKind::Cancelled.into());
        }
        // `muxdesk-core` offers no progress or cancel hook inside the correlation itself.
        let proposal = propose_auto_align(&media.path, &doc, &waveform, ALIGN_SEARCH_MS, &tools)
            .map_err(|detail| Error::new(ErrorKind::Other, detail))?;
        if control.cancelled() {
            return Err(ErrorKind::Cancelled.into());
        }
        Ok(Alignment {
            offset_ms: proposal.offset_ms,
            confidence: proposal.confidence,
            method: proposal.method,
            notes: proposal.notes,
        })
    })
}

/// Reads the waveform from `muxdesk-core`'s cache or extracts and saves it, as the old app did.
fn load_waveform(
    media: &muxdesk_core::MediaFile,
    audio: u32,
    control: &Control,
) -> Result<WaveformData> {
    check_audio(media, audio)?;
    if !media.path.is_file() {
        return Err(not_found(&media.path));
    }
    if control.cancelled() {
        return Err(ErrorKind::Cancelled.into());
    }
    if let Some(cached) = load_cached_waveform(&media.path, audio, PEAKS_PER_SECOND) {
        return Ok(cached);
    }
    let tools = ToolAvailability::detect_fast();
    if !tools.ffmpeg.available {
        return Err(missing_ffmpeg(
            "ffmpeg is required to read the audio waveform.",
        ));
    }
    let item = media.file_name.clone();
    let on_progress = |fraction: f32| {
        control.progress(|| Progress {
            done: 0,
            total: Some(1),
            fraction: Some(fraction.clamp(0.0, 1.0)),
            item: item.clone(),
        });
    };
    let result = extract_waveform(
        &media.path,
        audio,
        PEAKS_PER_SECOND,
        media.duration_ms,
        &tools,
        Some(control.flag()),
        Some(&on_progress),
    );
    if control.cancelled() {
        return Err(ErrorKind::Cancelled.into());
    }
    let data = result.map_err(|detail| Error::new(ErrorKind::Unreadable, detail))?;
    // Another process may have filled it meanwhile; the write is atomic in `muxdesk-core`.
    let _ = save_cached_waveform(&media.path, &data);
    Ok(data)
}

/// Reads a subtitle by its position in the combined list `adapt` builds: inside tracks first,
/// then separate files.
fn load_subtitle(
    media: &muxdesk_core::MediaFile,
    subtitle: u32,
    tools: &ToolAvailability,
) -> Result<SubtitleDocument> {
    let index = subtitle as usize;
    let inside = media.subtitle_tracks.len();
    if index < inside {
        let track = &media.subtitle_tracks[index];
        if track.is_bitmap {
            return Err(Error::new(
                ErrorKind::Unreadable,
                format!(
                    "subtitle track {} ({}) is image-based and has no text cues",
                    index + 1,
                    track.codec
                ),
            ));
        }
        if !media.path.is_file() {
            return Err(not_found(&media.path));
        }
        if !tools.ffmpeg.available {
            return Err(missing_ffmpeg(
                "ffmpeg is required to read an embedded subtitle.",
            ));
        }
        return extract_internal_subtitle(&media.path, track.stream_index, tools)
            .map_err(|detail| Error::new(ErrorKind::Unreadable, detail));
    }
    let external = index - inside;
    let Some(file) = media.external_subtitles.get(external) else {
        return Err(Error::new(
            ErrorKind::Other,
            format!("there is no subtitle track {subtitle} in this video"),
        ));
    };
    if !file.path.is_file() {
        return Err(not_found(&file.path));
    }
    parse_subtitle_file(&file.path).map_err(|detail| Error::new(ErrorKind::Unreadable, detail))
}

fn check_audio(media: &muxdesk_core::MediaFile, audio: u32) -> Result<()> {
    if media
        .audio_tracks
        .iter()
        .any(|track| track.stream_index == audio)
    {
        Ok(())
    } else {
        Err(Error::new(
            ErrorKind::Other,
            format!("there is no audio track {audio} in this video"),
        ))
    }
}

fn missing_ffmpeg(detail: &str) -> Error {
    Error::new(ErrorKind::MissingTool(Tool::Ffmpeg), detail)
}

fn not_found(path: &Path) -> Error {
    Error::new(
        ErrorKind::NotFound,
        format!("{} does not exist", path.display()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_lose_their_marks_and_nothing_else() {
        for (text, words) in [
            ("<i>Did you</i> hear that?", "Did you hear that?"),
            ("{\\an8}<font color=\"#fff\">Señal</font>", "Señal"),
            ("3 < 5 and {really} <3", "3 < 5 and {really} <3"),
            ("<v Anna>Hola\nqué tal", "Hola\nqué tal"),
            ("open <i", "open <i"),
        ] {
            assert_eq!(plain(text), words);
        }
    }

    #[test]
    fn image_subtitles_are_a_typed_error() {
        let media = muxdesk_core::MediaFile {
            path: std::path::PathBuf::from("/does/not/exist.mkv"),
            file_name: "exist.mkv".to_owned(),
            size_bytes: 0,
            mtime_secs: 0,
            container: muxdesk_core::ContainerKind::Mkv,
            duration_ms: Some(1_000),
            title: None,
            video_tracks: Vec::new(),
            audio_tracks: Vec::new(),
            subtitle_tracks: vec![muxdesk_core::SubtitleTrack {
                track_index: 0,
                stream_index: 0,
                track_number: 1,
                codec: "hdmv_pgs_subtitle".to_owned(),
                codec_raw: "hdmv_pgs_subtitle".to_owned(),
                is_bitmap: true,
                language: "spa".to_owned(),
                title: None,
                flags: muxdesk_core::TrackFlags::default(),
            }],
            attachments: Vec::new(),
            external_subtitles: Vec::new(),
            chapter_count: None,
            attachment_count: None,
            parser_source: muxdesk_core::ParserSource::NativeEbml,
            parse_warning: None,
        };
        let error = load_subtitle(&media, 0, &ToolAvailability::detect_fast())
            .expect_err("image subtitles have no cues");
        assert_eq!(error.kind, ErrorKind::Unreadable);
        assert!(error.detail.contains("image-based"));
    }
}
