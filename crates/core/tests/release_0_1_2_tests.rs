//! Regressions fixed in 0.1.2 that need real files.

use muxdesk_core::{
    ClipPreset, ClipRequest, ToolAvailability, export_clip, inspect_media_file,
    parser::probe_with_ffprobe, shift_internal_subtitle_lossless, shift_subtitle_file,
};
use std::ffi::OsStr;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("muxdesk_012_{label}_{}_{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    /// Run ffmpeg with space separated arguments and `name` as output.
    fn ffmpeg(&self, args: &str, name: impl AsRef<OsStr>) -> PathBuf {
        let path = self.0.join(name.as_ref());
        let status = Command::new("ffmpeg")
            .current_dir(&self.0)
            .args(["-y", "-loglevel", "error"])
            .args(args.split_whitespace())
            .arg(&path)
            .status()
            .expect("spawn ffmpeg");
        assert!(status.success());
        path
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(&self.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const VIDEO: &str = "-f lavfi -i color=c=red:s=64x64:d=1:r=10";
const TONE: &str = "-f lavfi -i sine=frequency=440:duration=1";
const H264: &str = "-c:v libx264 -preset ultrafast -pix_fmt yuv420p -c:a aac";

#[test]
fn latin1_subtitles_are_shifted_in_place_without_touching_the_text() {
    let tmp = TempDir::new("latin1");
    let path = tmp.0.join("Película.srt");
    fs::write(
        &path,
        b"1\r\n00:00:01,000 --> 00:00:02,000 X1:117 X2:619 Y1:042 Y2:428\r\n\xBFQu\xE9 pas\xF3, ni\xF1o?\r\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    }
    let result = shift_subtitle_file(&path, &path, 1500).expect("shift");
    assert_eq!(result.shifted_cues, 1);
    assert_eq!(
        fs::read(&path).unwrap(),
        b"1\r\n00:00:02,500 --> 00:00:03,500 X1:117 X2:619 Y1:042 Y2:428\r\n\xBFQu\xE9 pas\xF3, ni\xF1o?\r\n"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o640);
    }
    assert_eq!(tmp.names().len(), 1, "{:?}", tmp.names());
}

#[test]
fn mp4_default_marks_follow_enabled_tracks_and_groups() {
    let tmp = TempDir::new("mp4_defaults");
    let make = |first: &str, second: &str| {
        let video = tmp.ffmpeg(
            &format!(
                "{VIDEO} {TONE} -map 0:v -map 1:a -map 1:a {H264} -disposition:a:0 {first} -disposition:a:1 {second}"
            ),
            format!("{first}-{second}.mp4"),
        );
        fs::read(video).unwrap()
    };
    let defaults = |bytes: &[u8]| -> Vec<bool> {
        let path = tmp.0.join("check.mp4");
        fs::write(&path, bytes).unwrap();
        let media = inspect_media_file(&path, false).unwrap();
        media.audio_tracks.iter().map(|t| t.flags.default).collect()
    };
    assert_eq!(defaults(&make("0", "default")), [false, true]);
    assert_eq!(defaults(&make("default", "0")), [true, false]);

    // Both marked on purpose: ffmpeg puts each one in its own group.
    let mut both = make("default", "default");
    assert_eq!(defaults(&both), [true, true]);

    // Other muxers enable every track and leave the group empty.
    let headers: Vec<usize> = both
        .windows(4)
        .enumerate()
        .filter(|(_, w)| w == b"tkhd")
        .map(|(at, _)| at + 4)
        .collect();
    assert_eq!(headers.len(), 3);
    for at in headers {
        assert_eq!(both[at], 0, "version 0 header");
        both[at + 34..at + 36].fill(0);
    }
    assert_eq!(defaults(&both), [true, false]);
}

#[test]
fn ffprobe_does_not_take_cover_art_for_video() {
    let tmp = TempDir::new("cover");
    tmp.ffmpeg("-f lavfi -i color=c=blue:s=32x32 -frames:v 1", "cover.png");
    let video = tmp.ffmpeg(
        &format!(
            "{VIDEO} {TONE} -i cover.png -map 2 -map 0:v -map 1:a {H264} -c:v:0 copy -disposition:v:0 attached_pic"
        ),
        "movie.mp4",
    );
    let media = probe_with_ffprobe(&video, 1, 1).expect("probe");
    let tracks: Vec<_> = media
        .video_tracks
        .iter()
        .map(|t| (t.codec.as_str(), t.stream_index))
        .collect();
    assert_eq!(tracks, [("h264", 0)]);
    assert_eq!(media.audio_tracks.len(), 1);
}

#[test]
fn odd_sizes_can_be_exported_as_compatible_h264() {
    let tmp = TempDir::new("odd_size");
    let source = tmp.ffmpeg(
        "-f lavfi -i testsrc=s=65x49:d=1:r=10 -c:v libx264 -pix_fmt yuv444p",
        "odd.mkv",
    );
    let tools = ToolAvailability::detect();
    // With hardware the first attempt may use VAAPI; both paths must give the same size.
    for use_hw_if_available in [false, true] {
        let output = tmp.0.join(format!("clip-{use_hw_if_available}.mkv"));
        let outcome = export_clip(
            &ClipRequest {
                source_path: source.clone(),
                output_path: output.clone(),
                start_ms: 0,
                end_ms: 800,
                preset: ClipPreset::H264VaapiSafe,
                audio_stream_index: None,
                subtitle_stream_index: None,
                use_hw_if_available,
            },
            &tools,
            None,
            None,
        );
        assert!(outcome.succeeded, "{:?}\n{}", outcome.error, outcome.log);
        let video = &inspect_media_file(&output, false).unwrap().video_tracks[0];
        assert_eq!((video.width, video.height), (Some(64), Some(48)));
    }
}

fn subtitled_mkv(tmp: &TempDir) -> PathBuf {
    let cue = "1\n00:00:00,200 --> 00:00:00,800\nHi\n";
    fs::write(tmp.0.join("in.srt"), cue).unwrap();
    let video = tmp.ffmpeg(
        &format!("{VIDEO} {TONE} -i in.srt -map 0:v -map 1:a -map 2:s {H264} -c:s srt"),
        "movie.mkv",
    );
    fs::remove_file(tmp.0.join("in.srt")).unwrap();
    video
}

/// An `ffmpeg` that runs `body` with the video as `$source` and the output as `$out`.
#[cfg(unix)]
fn fake_ffmpeg(tmp: &TempDir, source: &std::path::Path, body: &str) -> ToolAvailability {
    use std::os::unix::fs::PermissionsExt;
    let script = tmp.0.join("fake.sh");
    let text = format!(
        "#!/bin/sh\nsource='{}'\nfor arg; do case \"$arg\" in *.muxdesk.*) out=$arg;; esac; done\n{body}\n",
        source.display()
    );
    fs::write(&script, text).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let mut tools = ToolAvailability::detect_fast();
    tools.ffmpeg.path = Some(script);
    tools
}

#[cfg(unix)]
#[test]
fn internal_shift_refuses_a_result_with_missing_tracks_or_a_changed_source() {
    let tmp = TempDir::new("internal");
    let video = subtitled_mkv(&tmp);
    let original = fs::read(&video).unwrap();
    let before = tmp.names();

    let lossy = fake_ffmpeg(
        &tmp,
        &video,
        "ffmpeg -y -loglevel error -i \"$source\" -map 0:v -map 0:s -c copy \"$out\"",
    );
    let error = shift_internal_subtitle_lossless(&video, 0, 500, true, &lossy).unwrap_err();
    assert!(error.contains("[1, 1, 1]"), "{error}");
    assert_eq!(fs::read(&video).unwrap(), original);

    let racing = fake_ffmpeg(
        &tmp,
        &video,
        "cp \"$source\" \"$out\"; printf changed >> \"$source\"",
    );
    shift_internal_subtitle_lossless(&video, 0, 500, true, &racing).unwrap_err();
    assert_eq!(
        fs::read(&video).unwrap(),
        [&original[..], b"changed"].concat()
    );

    fs::remove_file(tmp.0.join("fake.sh")).unwrap();
    assert_eq!(tmp.names(), before, "no temporary file or backup may stay");
}

#[test]
fn internal_shift_works_in_mp4_with_chapters() {
    let tmp = TempDir::new("mp4_chapters");
    let mkv = subtitled_mkv(&tmp);
    fs::write(
        tmp.0.join("chapters.txt"),
        ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=500\ntitle=A\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=500\nEND=1000\ntitle=B\n",
    )
    .unwrap();
    let video = tmp.ffmpeg(
        &format!(
            "-i {} -i chapters.txt -map 0 -map_chapters 1 -c copy -c:s mov_text",
            mkv.file_name().unwrap().display()
        ),
        "movie.mp4",
    );
    let tools = ToolAvailability::detect();
    shift_internal_subtitle_lossless(&video, 0, 100, false, &tools).expect("shift");
}

#[cfg(unix)]
#[test]
fn files_with_names_that_are_not_unicode_can_be_remuxed() {
    use muxdesk_core::{BatchRule, RemuxOptions, execute_plan, plan_file};
    use std::collections::BTreeMap;
    use std::os::unix::ffi::OsStrExt;
    let tmp = TempDir::new("odd_name");
    let mkv = subtitled_mkv(&tmp);
    let video = tmp.0.join(OsStr::from_bytes(b"Pel\xEDcula.mkv"));
    fs::rename(mkv, &video).unwrap();
    let rule = BatchRule {
        audio_titles: BTreeMap::from([("und".to_string(), "Main".to_string())]),
        ..Default::default()
    };
    let plan = plan_file(&inspect_media_file(&video, false).unwrap(), &rule);
    assert!(plan.has_changes);
    let outcome = execute_plan(
        &plan,
        &ToolAvailability::detect(),
        &RemuxOptions::default(),
        None,
        None,
        None,
    );
    assert!(outcome.succeeded, "{:?}\n{}", outcome.error, outcome.log);
    let after = inspect_media_file(&video, false).unwrap();
    assert_eq!(after.audio_tracks[0].title.as_deref(), Some("Main"));
}
