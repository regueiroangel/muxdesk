//! From the types of `muxdesk-core` to the ones the interface draws. The only place that knows both.

use std::path::Path;

use muxdesk_core::{
    BackupEntry, CompatReason, CompatStatus, DiffKind as CoreDiffKind, DirectPlayProfile,
    FilePlan as CoreFilePlan, MediaFile as Media, ReasonCategory, ReasonCode as CoreReasonCode,
    evaluate_directplay, extract_episode_key, format_channels, normalize_language,
};
use muxdesk_ui::model::*;

pub fn file(id: &FileId, media: &Media, root: &Path, verdict: Verdict) -> MediaFile {
    let folder = folder_in(root, &media.path);
    let stem = media.path.file_stem().unwrap_or_default().to_string_lossy();
    let inside = media.subtitle_tracks.iter().map(|t| SubtitleTrack {
        index: t.stream_index,
        codec: codec_name(&t.codec),
        language: normalize_language(&t.language),
        title: t.title.clone(),
        is_default: t.flags.default,
        forced: t.flags.forced,
        image_based: t.is_bitmap,
        separate_file: None,
    });
    let first_outside = media.subtitle_tracks.len();
    let outside = media
        .external_subtitles
        .iter()
        .enumerate()
        .map(|(i, t)| SubtitleTrack {
            index: (first_outside + i) as u32,
            codec: codec_name(&t.format),
            language: normalize_language(&t.detected_language),
            title: None,
            is_default: false,
            forced: t.forced,
            image_based: false,
            separate_file: Some(t.file_name.clone()),
        });
    MediaFile {
        id: id.clone(),
        name: media.file_name.clone(),
        episode: episode(&stem, &folder),
        folder,
        container: media.container.as_str().to_uppercase(),
        duration_ms: media.duration_ms,
        size_bytes: media.size_bytes,
        video: media.video_tracks.first().map(|v| VideoTrack {
            codec: codec_name(&v.codec),
            width: v.width,
            height: v.height,
            bit_depth: v.bit_depth,
            hdr: v.hdr,
            fps: v.fps,
        }),
        audio: media
            .audio_tracks
            .iter()
            .map(|a| AudioTrack {
                index: a.stream_index,
                codec: codec_name(&a.codec),
                channels: a.channels.map(format_channels).unwrap_or_default(),
                language: normalize_language(&a.language),
                title: a.title.clone(),
                is_default: a.flags.default,
            })
            .collect(),
        subtitles: inside.chain(outside).collect(),
        attachments: media.attachments.iter().map(|a| a.name.clone()).collect(),
        verdict,
    }
}

/// A file the scan found and could not read.
pub fn broken(id: &FileId, root: &Path, why: &str) -> MediaFile {
    let path = Path::new(&id.0);
    let folder = folder_in(root, path);
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    MediaFile {
        id: id.clone(),
        name: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        episode: episode(&stem, &folder),
        folder,
        container: path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_uppercase(),
        duration_ms: None,
        size_bytes: path.metadata().map_or(0, |m| m.len()),
        video: None,
        audio: Vec::new(),
        subtitles: Vec::new(),
        attachments: Vec::new(),
        verdict: unreadable(why),
    }
}

pub fn unreadable(why: &str) -> Verdict {
    Verdict {
        status: Status::Unverified,
        reasons: vec![Reason {
            code: ReasonCode::Unreadable,
            layer: Layer::Container,
            severity: Status::Unverified,
            subject: String::new(),
            detail: why.to_owned(),
        }],
        fix: Fix::Impossible(NoFix::Unreadable),
    }
}

fn folder_in(root: &Path, file: &Path) -> String {
    let folder = file.parent().unwrap_or(Path::new(""));
    folder
        .strip_prefix(root)
        .unwrap_or(folder)
        .to_string_lossy()
        .into_owned()
}

// Verdicts ----------------------------------------------------------------------------------------

/// Judges a file. Text comes in the language `muxdesk-core` is set to.
pub fn verdict(media: &Media, profile: &DirectPlayProfile) -> Verdict {
    let report = evaluate_directplay(media, profile);
    if media.video_tracks.is_empty()
        && let Some(why) = &media.parse_warning
    {
        return unreadable(why);
    }
    let mut found = report.reasons;
    // Worst first: the first one is the "Why" of the table.
    let mut reasons: Vec<(CompatStatus, Reason)> = found
        .drain(..)
        .map(|r| (r.severity, reason(r, media)))
        .collect();
    reasons.sort_by_key(|(severity, _)| std::cmp::Reverse(*severity));
    let reasons: Vec<Reason> = reasons.into_iter().map(|(_, r)| r).collect();
    let fix = if report.status == CompatStatus::DirectPlay {
        Fix::NotNeeded
    } else if reasons
        .iter()
        .any(|r| r.layer == Layer::Video && r.severity == Status::Transcode)
    {
        Fix::Impossible(NoFix::VideoItself)
    } else if report.status == CompatStatus::Unknown {
        Fix::Impossible(NoFix::Unknown)
    } else {
        Fix::Possible
    };
    Verdict {
        status: status(report.status),
        reasons,
        fix,
    }
}

pub fn status(status: CompatStatus) -> Status {
    match status {
        CompatStatus::DirectPlay => Status::Direct,
        CompatStatus::DirectStream => Status::Light,
        CompatStatus::Transcode => Status::Transcode,
        CompatStatus::Unknown => Status::Unverified,
    }
}

fn reason(r: CompatReason, media: &Media) -> Reason {
    let severity = status(r.severity);
    let layer = match r.category {
        ReasonCategory::Container => Layer::Container,
        ReasonCategory::Video => Layer::Video,
        ReasonCategory::Audio => Layer::Audio,
        ReasonCategory::Subtitle => Layer::Subtitles,
    };
    let code = match r.code {
        CoreReasonCode::ContainerNotSupported => ReasonCode::ContainerNotSupported,
        CoreReasonCode::VideoCodecNotSupported => ReasonCode::VideoCodecNotSupported,
        CoreReasonCode::VideoBitDepthNotSupported => ReasonCode::VideoBitDepthNotSupported,
        CoreReasonCode::VideoChromaNotSupported => ReasonCode::VideoChromaNotSupported,
        CoreReasonCode::VideoRangeNotSupported => ReasonCode::VideoRangeNotSupported,
        CoreReasonCode::VideoResolutionNotSupported => ReasonCode::VideoResolutionNotSupported,
        CoreReasonCode::VideoFramerateNotSupported => ReasonCode::VideoFramerateNotSupported,
        CoreReasonCode::BitrateExceedsLimit => ReasonCode::BitrateExceedsLimit,
        CoreReasonCode::VideoDetailsUnknown => ReasonCode::VideoDetailsUnknown,
        CoreReasonCode::NoVideoTrack => ReasonCode::NoVideoTrack,
        CoreReasonCode::AudioCodecNotSupported => ReasonCode::AudioCodecNotSupported,
        CoreReasonCode::AudioChannelsNotSupported => ReasonCode::AudioChannelsNotSupported,
        CoreReasonCode::BitmapSubtitleActive => ReasonCode::BitmapSubtitleActive,
        CoreReasonCode::BitmapSubtitleOptional => ReasonCode::BitmapSubtitleOptional,
        CoreReasonCode::SubtitleCodecNotSupported => ReasonCode::SubtitleCodecNotSupported,
        CoreReasonCode::StyledSubtitleActive => ReasonCode::StyledSubtitleActive,
    };
    let subject = subject(code, r.stream_index, media);
    Reason {
        code,
        layer,
        severity,
        subject,
        detail: r.message,
    }
}

fn subject(code: ReasonCode, stream_index: Option<u32>, media: &Media) -> String {
    use ReasonCode::*;
    let video = || {
        stream_index
            .and_then(|i| media.video_tracks.iter().find(|v| v.stream_index == i))
            .or_else(|| media.video_tracks.first())
    };
    match code {
        ContainerNotSupported => media.container.as_str().to_uppercase(),
        VideoCodecNotSupported | VideoDetailsUnknown => {
            video().map(|v| codec_name(&v.codec)).unwrap_or_default()
        }
        VideoBitDepthNotSupported => video()
            .map(|v| {
                let codec = codec_name(&v.codec);
                match v.bit_depth {
                    Some(depth) => format!("{codec} {depth}-bit"),
                    None => codec,
                }
            })
            .unwrap_or_default(),
        VideoChromaNotSupported => video()
            .map(|v| {
                let codec = codec_name(&v.codec);
                match v.chroma {
                    Some(chroma) => format!("{codec} {}", chroma.label()),
                    None => codec,
                }
            })
            .unwrap_or_default(),
        VideoRangeNotSupported => video()
            .map(|v| format!("{} HDR", codec_name(&v.codec)))
            .unwrap_or_default(),
        VideoResolutionNotSupported => video()
            .and_then(|v| Some(format!("{}x{}", v.width?, v.height?)))
            .unwrap_or_default(),
        VideoFramerateNotSupported => video()
            .and_then(|v| v.fps)
            .map(|fps| format!("{fps:.2} fps"))
            .unwrap_or_default(),
        BitrateExceedsLimit => media
            .overall_bitrate_kbps()
            .map(|kbps| format!("{:.1} Mbps", kbps as f64 / 1000.0))
            .unwrap_or_default(),
        NoVideoTrack | Unreadable => String::new(),
        AudioCodecNotSupported | AudioChannelsNotSupported => stream_index
            .and_then(|i| media.audio_tracks.iter().find(|a| a.stream_index == i))
            .or_else(|| media.audio_tracks.iter().find(|a| a.flags.default))
            .or_else(|| media.audio_tracks.first())
            .map(|a| {
                format!(
                    "{} {}",
                    codec_name(&a.codec),
                    format_channels(a.channels.unwrap_or(2))
                )
            })
            .unwrap_or_default(),
        BitmapSubtitleActive
        | BitmapSubtitleOptional
        | SubtitleCodecNotSupported
        | StyledSubtitleActive => stream_index
            .and_then(|i| media.subtitle_tracks.iter().find(|t| t.stream_index == i))
            .or_else(|| media.subtitle_tracks.first())
            .map(|t| codec_name(&t.codec))
            .unwrap_or_default(),
    }
}

// Plans and backups -------------------------------------------------------------------------------

pub fn file_plan(
    core: &CoreFilePlan,
    file: FileId,
    after: Option<Status>,
    limits: Vec<String>,
) -> FilePlan {
    let mut changes = Vec::new();
    let mut warnings = Vec::new();
    for text in &core.warnings {
        push_once(&mut warnings, text);
    }
    for line in &core.diff_lines {
        match line.kind {
            CoreDiffKind::Warning => push_once(&mut warnings, &line.text),
            kind => changes.push(Change {
                kind: match kind {
                    CoreDiffKind::Keep => ChangeKind::Keep,
                    CoreDiffKind::Add => ChangeKind::Add,
                    CoreDiffKind::Remove => ChangeKind::Remove,
                    CoreDiffKind::Modify => ChangeKind::Modify,
                    CoreDiffKind::Reorder => ChangeKind::Reorder,
                    CoreDiffKind::Warning => unreachable!(),
                },
                layer: layer_of(&line.text),
                text: line.text.clone(),
            }),
        }
    }
    let output = core.output_path();
    let output_name = (output != core.source_path).then(|| {
        output
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    });
    FilePlan {
        file,
        name: core.file_name.clone(),
        changes,
        warnings,
        after,
        limits,
        output_name,
    }
}

fn push_once(list: &mut Vec<String>, text: &str) {
    if !list.iter().any(|known| known == text) {
        list.push(text.to_owned());
    }
}

/// Core diff lines are prose: the first word that names a layer says which one it is. Names of
/// files and tracks come in quotes and do not count.
fn layer_of(text: &str) -> Layer {
    let plain = text.split(['«', '“']).next().unwrap_or(text).to_lowercase();
    [
        ("contenedor", Layer::Container),
        ("container", Layer::Container),
        ("subtít", Layer::Subtitles),
        ("subtitle", Layer::Subtitles),
        ("audio", Layer::Audio),
        ("vídeo", Layer::Video),
        ("video", Layer::Video),
    ]
    .into_iter()
    .filter_map(|(word, layer)| plain.find(word).map(|at| (at, layer)))
    .min_by_key(|(at, _)| *at)
    .map_or(Layer::Container, |(_, layer)| layer)
}

pub fn backup_id(entry: &BackupEntry) -> BackupId {
    BackupId(entry.backup.to_string_lossy().into_owned())
}

pub fn backup(entry: &BackupEntry, restorable: bool) -> Backup {
    let made_at = std::fs::metadata(&entry.backup)
        .ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs());
    Backup {
        id: backup_id(entry),
        name: entry
            .original
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        size_bytes: entry.size_bytes,
        made_at,
        restorable,
    }
}

// Names -------------------------------------------------------------------------------------------

/// A codec as people write it.
fn codec_name(codec: &str) -> String {
    match codec {
        "h264" => "H.264",
        "mpeg4" => "MPEG-4",
        "mpeg2video" => "MPEG-2",
        "truehd" => "TrueHD",
        "opus" => "Opus",
        "vorbis" => "Vorbis",
        "subrip" => "SRT",
        "webvtt" => "WebVTT",
        "mov_text" => "MP4 text",
        "hdmv_pgs_subtitle" => "PGS",
        "dvd_subtitle" => "VobSub",
        "dvb_subtitle" => "DVB",
        other => return other.to_uppercase(),
    }
    .to_owned()
}

/// Series, season, number and title of an episode, from its name and, when the name has only the
/// number, from its folder.
fn episode(stem: &str, folder: &str) -> Option<Episode> {
    let key = extract_episode_key(stem)?;
    let (before, after) = split_at_marker(stem)?;
    let mut series = tidy(before);
    if series.is_empty() {
        series = series_folder(folder)?;
    }
    Some(Episode {
        series,
        season: key.season.unwrap_or(1),
        number: key.episode,
        title: episode_title(after),
    })
}

/// What a name has before and after "S01E02" or "1x02". Bare numbers are not enough to be sure
/// that a video is an episode, so they do not group.
fn split_at_marker(stem: &str) -> Option<(&str, &str)> {
    let bytes = stem.as_bytes();
    let digits = |from: usize| {
        bytes[from..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count()
    };
    (0..bytes.len()).find_map(|start| {
        if start > 0 && bytes[start - 1].is_ascii_alphanumeric() {
            return None;
        }
        let long = bytes[start].eq_ignore_ascii_case(&b's');
        let season = start + usize::from(long);
        let count = digits(season);
        let mark = season + count;
        let link = if long { b'e' } else { b'x' };
        if !(1..=2).contains(&count) || !bytes.get(mark)?.eq_ignore_ascii_case(&link) {
            return None;
        }
        let number = digits(mark + 1);
        let end = mark + 1 + number;
        let ends = bytes.get(end).is_none_or(|b| !b.is_ascii_alphanumeric());
        ((1..=4).contains(&number) && ends).then(|| (&stem[..start], &stem[end..]))
    })
}

/// "[Group] Some.Show - " as "Some Show".
fn tidy(text: &str) -> String {
    let mut text = text.trim();
    while let Some(rest) = text.strip_prefix('[').and_then(|t| t.split_once(']')) {
        text = rest.1.trim_start();
    }
    let spaced = text.replace(['.', '_'], " ");
    let words: Vec<&str> = spaced.split_whitespace().collect();
    words
        .join(" ")
        .trim_matches(|c: char| c == '-' || c == '–' || c.is_whitespace())
        .to_owned()
}

/// The title of an episode ends where the technical part of the name starts.
fn episode_title(after: &str) -> String {
    let cut = after.find(['(', '[']).unwrap_or(after.len());
    let title = tidy(&after[..cut]);
    let technical = |word: &str| {
        let word = word.to_ascii_lowercase();
        matches!(
            word.as_str(),
            "web" | "web-dl" | "webrip" | "bluray" | "bdrip" | "hdtv" | "dvdrip" | "x264" | "x265"
        ) || (word.ends_with('p') && word[..word.len() - 1].parse::<u32>().is_ok())
    };
    let words: Vec<&str> = title.split(' ').take_while(|w| !technical(w)).collect();
    words.join(" ")
}

/// "Some Show/Season 2" is "Some Show".
fn series_folder(folder: &str) -> Option<String> {
    let is_season = |name: &str| {
        let name = name.to_lowercase();
        ["season", "temporada", "series"]
            .iter()
            .any(|w| name.starts_with(w))
            || name
                .strip_prefix('s')
                .is_some_and(|n| n.parse::<u32>().is_ok())
    };
    folder
        .rsplit(['/', '\\'])
        .find(|name| !name.is_empty() && !is_season(name))
        .map(tidy)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(stem: &str, folder: &str) -> Option<(String, u32, u32, String)> {
        episode(stem, folder).map(|e| (e.series, e.season, e.number, e.title))
    }

    #[test]
    fn episodes_find_their_series() {
        let expect = |series: &str, season, number, title: &str| {
            Some((series.to_owned(), season, number, title.to_owned()))
        };
        assert_eq!(
            parts("Harbour Lights - S02E03 - Fog Signal", ""),
            expect("Harbour Lights", 2, 3, "Fog Signal")
        );
        assert_eq!(
            parts("[Tide] Kumo.no.Machi.S01E04.1080p.WEB.x264", ""),
            expect("Kumo no Machi", 1, 4, "")
        );
        assert_eq!(
            parts("1x05 - Salt", "Harbour Lights/Season 1"),
            expect("Harbour Lights", 1, 5, "Salt")
        );
        assert_eq!(parts("O Faro (2019)", "Films"), None);
        assert_eq!(parts("Glass Harbour 1920x1080", "Films"), None);
    }

    #[test]
    fn a_change_belongs_to_the_first_layer_it_names() {
        for (text, layer) in [
            (
                "Container: MKV → MP4 without re-encoding the video (“a.mp4”)",
                Layer::Container,
            ),
            (
                "2 text subtitle(s) are converted to mov_text, the MP4 format",
                Layer::Subtitles,
            ),
            (
                "Añadir subtítulo Español desde «audio.mp4.srt»",
                Layer::Subtitles,
            ),
            (
                "Audio 1 (Inglés): deja de ser la pista por defecto",
                Layer::Audio,
            ),
        ] {
            assert_eq!(layer_of(text), layer, "{text}");
        }
    }
}
