use muxdesk_core::remux::build_ffmpeg_args;
use muxdesk_core::{
    AudioTarget, BatchRule, ContainerKind, DiffKind, ExternalSubtitle, FilePlan, MediaFile,
    MetadataCache, RemuxEngine, RemuxOptions, RemuxOutcome, ToolAvailability, TrackAction,
    add_audio_conversion, change_container_to_mp4, execute_plan, find_all_backups, find_backups,
    inspect_media_file, mp4_blockers, plan_file, prune_backup, rollback_backup,
};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(unix)]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("muxdesk_mp4_{label}_{pid}_{id}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// Names in the folder, sorted.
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

const SRT: &str =
    "1\n00:00:00,200 --> 00:00:01,000\nHola\n\n2\n00:00:01,200 --> 00:00:01,800\nAdiós\n";
const VIDEO: &[&str] = &["-f", "lavfi", "-i", "testsrc=s=160x120:d=2:r=12"];
const AUDIO: &[&str] = &["-f", "lavfi", "-i", "sine=frequency=440:duration=2"];
const H264: &[&str] = &[
    "-c:v",
    "libx264",
    "-preset",
    "ultrafast",
    "-pix_fmt",
    "yuv420p",
];

fn ffmpeg(args: &[&[&str]], out: &Path) {
    let output = Command::new("ffmpeg")
        .args(["-y", "-nostdin", "-hide_banner", "-loglevel", "error"])
        .args(args.concat())
        .arg(out)
        .output()
        .expect("ffmpeg must be installed to run these tests");
    assert!(
        output.status.success(),
        "ffmpeg failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn probe(path: &Path) -> Value {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-print_format", "json"])
        .args(["-show_streams", "-show_format", "-show_chapters"])
        .arg(path)
        .output()
        .expect("ffprobe must be installed to run these tests");
    assert!(out.status.success());
    serde_json::from_slice(&out.stdout).unwrap()
}

/// Hash of the video packets in the form that does not depend on the container.
fn video_md5(path: &Path, filter: &str) -> String {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-map", "0:v", "-c", "copy", "-bsf:v", filter])
        .args(["-f", "md5", "-"])
        .output()
        .unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap()
}

/// movie.mkv with H.264, AAC and a text subtitle.
fn movie(dir: &TempDir) -> PathBuf {
    let srt = dir.join("in.srt");
    fs::write(&srt, SRT).unwrap();
    let out = dir.join("movie.mkv");
    let inputs = ["-i", srt.to_str().unwrap()];
    let maps = ["-map", "0:v", "-map", "1:a", "-map", "2:s"];
    let codecs = ["-bf", "2", "-c:a", "aac", "-c:s", "subrip"];
    let tags = [
        "-metadata:s:a:0",
        "language=spa",
        "-metadata:s:s:0",
        "language=eng",
        "-disposition:s:0",
        "default",
    ];
    ffmpeg(&[VIDEO, AUDIO, &inputs, &maps, H264, &codecs, &tags], &out);
    fs::remove_file(&srt).unwrap();
    out
}

/// movie.mkv with the given audio encoder and nothing else.
fn movie_with_audio(dir: &TempDir, encoder: &str) -> PathBuf {
    let out = dir.join("movie.mkv");
    let codecs = ["-c:a", encoder, "-strict", "-2", "-ac", "2", "-ar", "48000"];
    ffmpeg(&[VIDEO, AUDIO, H264, &codecs], &out);
    out
}

fn inspect(path: &Path) -> MediaFile {
    inspect_media_file(path, true).expect("inspect")
}

fn mp4_plan(path: &Path) -> FilePlan {
    let media = inspect(path);
    let mut plan = plan_file(&media, &BatchRule::default());
    change_container_to_mp4(&mut plan, &media).expect("safe to move");
    plan
}

fn run(plan: &FilePlan, tools: &ToolAvailability, keep_backup: bool) -> RemuxOutcome {
    let options = RemuxOptions {
        keep_backup,
        ..Default::default()
    };
    execute_plan(plan, tools, &options, None, None, None)
}

fn apply(plan: &FilePlan) -> RemuxOutcome {
    let outcome = run(plan, &ToolAvailability::detect(), true);
    assert!(outcome.succeeded, "{:?}\n{}", outcome.error, outcome.log);
    outcome
}

/// A failed run leaves the folder and the original exactly as they were.
fn assert_fails_clean(dir: &TempDir, plan: &FilePlan, tools: &ToolAvailability) -> String {
    let (names, bytes) = (dir.names(), fs::read(&plan.source_path).unwrap());
    for keep_backup in [true, false] {
        let outcome = run(plan, tools, keep_backup);
        assert!(!outcome.succeeded && !outcome.skipped && outcome.backup_path.is_none());
        assert_eq!(dir.names(), names);
        assert_eq!(fs::read(&plan.source_path).unwrap(), bytes);
        if !keep_backup {
            return outcome.error.expect("a reason");
        }
    }
    unreachable!()
}

/// Tools whose ffmpeg is a shell script. `$out` is the output file.
#[cfg(unix)]
fn fake_ffmpeg(dir: &TempDir, body: &str) -> ToolAvailability {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("fake-ffmpeg.sh");
    let body = format!("#!/bin/sh\nfor out; do :; done\n{body}\n");
    fs::write(&script, body).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let mut tools = ToolAvailability::detect();
    tools.ffmpeg.path = Some(script);
    tools
}

fn age(path: &Path, seconds: u64) {
    let time = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

#[test]
fn mkv_becomes_mp4_and_undo_restores_the_exact_original() {
    let dir = TempDir::new("roundtrip");
    let source = movie(&dir);
    let original = fs::read(&source).unwrap();
    fs::write(dir.join("movie.srt"), SRT).unwrap();
    fs::write(dir.join("movie.nfo"), "<movie/>").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&source, fs::Permissions::from_mode(0o640)).unwrap();
    }
    let media = inspect(&source);
    let cache = MetadataCache::open_in_memory().unwrap();
    cache.put(&media).unwrap();

    let plan = mp4_plan(&source);
    let mp4 = dir.join("movie.mp4");
    let backup = dir.join("movie.mkv.bak");
    assert_eq!(plan.output_path(), mp4);
    assert!(plan.has_changes);
    assert!(plan.diff_lines.iter().any(|l| l.text.contains("movie.mp4")));
    assert!(plan.diff_lines.iter().any(|l| l.text.contains("mov_text")));

    let packets = video_md5(&source, "h264_mp4toannexb");
    let tools = ToolAvailability::detect();
    let options = RemuxOptions::default();
    let outcome = execute_plan(&plan, &tools, &options, Some(&cache), None, None);
    assert!(outcome.succeeded, "{:?}", outcome.error);
    assert_eq!(outcome.engine, RemuxEngine::Ffmpeg);
    assert_eq!(outcome.backup_path.as_ref(), Some(&backup));
    assert!(
        cache
            .get(&source, media.size_bytes, media.mtime_secs)
            .is_none()
    );
    assert_eq!(
        dir.names(),
        [
            "movie.mkv.bak",
            "movie.mkv.bak.rollback-meta",
            "movie.mp4",
            "movie.nfo",
            "movie.srt"
        ]
    );
    assert_eq!(fs::read(&backup).unwrap(), original);
    assert_eq!(video_md5(&mp4, "h264_mp4toannexb"), packets);
    assert_eq!(&fs::read(&mp4).unwrap()[4..8], b"ftyp");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&mp4).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }

    for target in [&dir.0, &source, &mp4, &backup] {
        for found in [find_backups(target, true), find_all_backups(target, true)] {
            assert_eq!(found.len(), 1, "{}", target.display());
            assert_eq!((&found[0].original, &found[0].backup), (&source, &backup));
        }
    }
    rollback_backup(&source, &backup).expect("undo");
    assert_eq!(dir.names(), ["movie.mkv", "movie.nfo", "movie.srt"]);
    assert_eq!(fs::read(&source).unwrap(), original);
}

#[test]
fn undo_given_the_mp4_also_restores_the_mkv() {
    let dir = TempDir::new("undo_mp4");
    let source = movie(&dir);
    let original = fs::read(&source).unwrap();
    apply(&mp4_plan(&source));
    rollback_backup(&dir.join("movie.mp4"), &dir.join("movie.mkv.bak")).expect("undo");
    assert_eq!(dir.names(), ["movie.mkv"]);
    assert_eq!(fs::read(&source).unwrap(), original);
}

#[test]
fn without_backup_only_the_mp4_stays() {
    let dir = TempDir::new("no_backup");
    let plan = mp4_plan(&movie(&dir));
    let outcome = run(&plan, &ToolAvailability::detect(), false);
    assert!(outcome.succeeded, "{:?}", outcome.error);
    assert_eq!(outcome.backup_path, None);
    assert_eq!(dir.names(), ["movie.mp4"]);
}

#[test]
fn hevc_gets_the_tag_apple_devices_need() {
    let dir = TempDir::new("hevc");
    let source = dir.join("movie.mkv");
    let hevc = [
        "-c:v",
        "libx265",
        "-pix_fmt",
        "yuv420p10le",
        "-x265-params",
        "log-level=error:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc",
        "-color_primaries",
        "bt2020",
        "-color_trc",
        "smpte2084",
        "-colorspace",
        "bt2020nc",
    ];
    ffmpeg(&[VIDEO, &hevc], &source);
    let packets = video_md5(&source, "hevc_mp4toannexb");
    let plan = mp4_plan(&source);
    let args = build_ffmpeg_args(&plan, Path::new("out.mp4"));
    assert!(args.windows(2).any(|w| w == ["-tag:v", "hvc1"]));
    assert!(args.windows(2).any(|w| w == ["-movflags", "+faststart"]));
    assert!(!args.contains(&"0:t?".to_string()));
    apply(&plan);

    let mp4 = dir.join("movie.mp4");
    let video = &probe(&mp4)["streams"][0];
    assert_eq!(video["codec_tag_string"], "hvc1");
    assert_eq!(video["pix_fmt"], "yuv420p10le");
    assert_eq!(video["color_transfer"], "smpte2084");
    assert_eq!(video_md5(&mp4, "hevc_mp4toannexb"), packets);
}

#[test]
fn dts_blocks_until_its_ac3_copy_replaces_it() {
    let dir = TempDir::new("dts");
    let source = movie_with_audio(&dir, "dca");
    let original = fs::read(&source).unwrap();
    let srt = dir.join("movie.es.srt");
    fs::write(&srt, SRT).unwrap();
    let mut media = inspect(&source);
    media.external_subtitles.push(ExternalSubtitle {
        path: srt.clone(),
        file_name: "movie.es.srt".into(),
        format: "srt".into(),
        detected_language: "spa".into(),
        forced: false,
        match_reason: String::new(),
    });
    let rule = BatchRule {
        attach_external_subtitles: true,
        ..Default::default()
    };
    let mut plan = plan_file(&media, &rule);
    add_audio_conversion(&mut plan, &media, 0, AudioTarget::Ac3, 6, true).unwrap();

    let before = plan.clone();
    let err = change_container_to_mp4(&mut plan, &media).expect_err("DTS stays");
    assert!(err.contains("DTS") && err.contains("AC3"), "{err}");
    assert_eq!(plan, before, "a refusal must not touch the plan");

    plan.audio_ops[0].action = TrackAction::Drop;
    change_container_to_mp4(&mut plan, &media).expect("only the AC3 stays");
    apply(&plan);
    let streams = probe(&dir.join("movie.mp4"))["streams"].clone();
    let codecs: Vec<_> = streams
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["codec_name"].as_str().unwrap())
        .collect();
    assert_eq!(codecs, ["h264", "ac3", "mov_text"]);
    assert_eq!(fs::read_to_string(&srt).unwrap(), SRT);

    rollback_backup(&source, &dir.join("movie.mkv.bak")).unwrap();
    assert_eq!(fs::read(&source).unwrap(), original);
}

#[test]
fn names_flags_chapters_and_tags_survive_or_are_announced() {
    let dir = TempDir::new("metadata");
    let (srt, meta) = (dir.join("in.srt"), dir.join("meta.txt"));
    fs::write(&srt, SRT).unwrap();
    fs::write(
        &meta,
        ";FFMETADATA1\ntitle=Película\ncomment=nota\nDIRECTOR=Alguien\n\
         [CHAPTER]\nTIMEBASE=1/1000\nSTART=300\nEND=1000\ntitle=Uno\n\
         [CHAPTER]\nTIMEBASE=1/1000\nSTART=1000\nEND=2000\ntitle=Dos\n",
    )
    .unwrap();
    let source = dir.join("movie.mkv");
    let inputs = ["-i", srt.to_str().unwrap(), "-i", meta.to_str().unwrap()];
    let maps = "-map 0:v -map 1:a -map 1:a -map 1:a -map 2:s -map 2:s -map_metadata 3 \
                -map_chapters 3 -c:a aac -c:s subrip -disposition:a:0 default+original \
                -disposition:a:1 comment -disposition:a:2 visual_impaired+dub \
                -disposition:s:0 forced -disposition:s:1 hearing_impaired \
                -metadata:s:a:0 language=jpn -metadata:s:a:1 language=spa \
                -metadata:s:a:2 language=glg -metadata:s:s:0 language=spa \
                -metadata:s:s:1 language=eng -metadata:s:a:1 title=Comentarios \
                -metadata:s:s:1 title=SDH -metadata:s:v:0 title=Vídeo \
                -metadata creation_time=2020-01-02T03:04:05Z";
    let maps: Vec<_> = maps.split_whitespace().collect();
    ffmpeg(&[VIDEO, AUDIO, &inputs, &maps, H264], &source);

    let plan = mp4_plan(&source);
    let warnings = plan.warnings.join("\n");
    assert!(warnings.contains("DIRECTOR"), "{warnings}");
    assert!(!warnings.contains("comment"), "{warnings}");
    assert!(warnings.contains("dub"), "{warnings}");
    // Original language, default subtitle, first chapter, dub mark and tags.
    assert_eq!(plan.warnings.len(), 5, "{warnings}");
    let shown = plan.diff_lines.iter();
    assert_eq!(shown.filter(|l| l.kind == DiffKind::Warning).count(), 5);
    apply(&plan);

    let result = probe(&dir.join("movie.mp4"));
    let stream = |i: usize| &result["streams"][i];
    let has = |i: usize, flag: &str| stream(i)["disposition"][flag] == 1;
    assert!(has(1, "default") && has(2, "comment"));
    assert!(has(3, "visual_impaired"));
    assert!(has(4, "forced") && has(5, "hearing_impaired"));
    for (i, lang) in [(1, "jpn"), (2, "spa"), (3, "glg"), (4, "spa"), (5, "eng")] {
        assert_eq!(stream(i)["tags"]["language"], lang);
    }
    assert_eq!(stream(0)["tags"]["handler_name"], "Vídeo");
    assert_eq!(stream(2)["tags"]["handler_name"], "Comentarios");
    assert_eq!(stream(5)["tags"]["handler_name"], "SDH");
    let tags = &result["format"]["tags"];
    assert_eq!(
        (&tags["title"], &tags["comment"]),
        (&"Película".into(), &"nota".into())
    );
    assert!(
        tags["creation_time"]
            .as_str()
            .unwrap()
            .starts_with("2020-01-02")
    );
    assert_eq!(result["chapters"].as_array().unwrap().len(), 2);
    assert_eq!(result["chapters"][1]["tags"]["title"], "Dos");
}

#[test]
fn every_track_mp4_cannot_keep_is_a_blocker() {
    let check = |label: &str, args: &[&[&str]], reason: &str| {
        let dir = TempDir::new(label);
        let source = dir.join("movie.mkv");
        ffmpeg(args, &source);
        let media = inspect(&source);
        let mut plan = plan_file(&media, &BatchRule::default());
        let blockers = mp4_blockers(&plan, &media);
        assert_eq!(blockers.len(), 1, "{label}: {blockers:?}");
        assert!(blockers[0].contains(reason), "{label}: {blockers:?}");
        assert!(change_container_to_mp4(&mut plan, &media).is_err());
        assert_eq!(plan.target_container, None);

        // A plan that skipped the check is refused before anything is written.
        plan.target_container = Some(ContainerKind::Mp4);
        plan.has_changes = true;
        let err = assert_fails_clean(&dir, &plan, &ToolAvailability::detect());
        assert!(err.contains(reason), "{label}: {err}");

        // Dropping the audio or subtitle on purpose is the user's decision.
        let tracks = plan.audio_ops.iter_mut().chain(&mut plan.subtitle_ops);
        let mut dropped = 0;
        for track in tracks {
            track.action = TrackAction::Drop;
            dropped += 1;
        }
        if dropped > 0 {
            assert_eq!(mp4_blockers(&plan, &media), Vec::<String>::new(), "{label}");
            apply(&plan);
        }
    };

    for (encoder, name) in [
        ("dca", "DTS"),
        ("truehd", "TRUEHD"),
        ("libvorbis", "VORBIS"),
        ("pcm_s16le", "PCM"),
        ("mp2", "MP2"),
    ] {
        let codec = ["-c:a", encoder, "-strict", "-2", "-ac", "2", "-ar", "48000"];
        check(encoder, &[VIDEO, AUDIO, H264, &codec], name);
    }
    for (encoder, name) in [
        ("mpeg2video", "MPEG2"),
        ("libvpx-vp9", "VP9"),
        ("mpeg4", "MPEG4"),
    ] {
        let codec = ["-r", "25", "-c:v", encoder];
        check(encoder, &[VIDEO, &codec], name);
    }

    let files = TempDir::new("blocker_inputs");
    let srt = files.join("in.srt");
    fs::write(&srt, SRT).unwrap();
    let subs = ["-i", srt.to_str().unwrap(), "-map", "0:v", "-map", "1:s"];
    check("ass", &[VIDEO, &subs, H264, &["-c:s", "ass"]], "ASS");
    let font = files.join("font.ttf");
    fs::write(&font, "not a real font").unwrap();
    let attach = [
        "-attach",
        font.to_str().unwrap(),
        "-metadata:s:t",
        "mimetype=application/x-truetype-font",
    ];
    check("font", &[VIDEO, H264, &attach], "font.ttf");
}

#[test]
fn image_subtitles_unknown_counts_and_missing_video_block() {
    let dir = TempDir::new("synthetic");
    let source = movie(&dir);
    let safe = inspect(&source);
    let blockers = |media: &MediaFile| {
        let plan = plan_file(media, &BatchRule::default());
        mp4_blockers(&plan, media)
    };
    assert_eq!(blockers(&safe), Vec::<String>::new());

    let mut media = safe.clone();
    media.subtitle_tracks[0].codec = "pgs".into();
    media.subtitle_tracks[0].is_bitmap = true;
    assert_eq!(blockers(&media).len(), 1);
    let rule = BatchRule {
        drop_bitmap_subtitles: true,
        ..Default::default()
    };
    let plan = plan_file(&media, &rule);
    assert_eq!(mp4_blockers(&plan, &media), Vec::<String>::new());

    let mut media = safe.clone();
    media.chapter_count = None;
    assert_eq!(blockers(&media).len(), 1);
    media.attachment_count = None;
    assert_eq!(blockers(&media).len(), 2);

    // More chapters than ffmpeg sees: some are nested or hidden.
    let mut media = safe.clone();
    media.chapter_count = Some(3);
    assert_eq!(blockers(&media).len(), 1);

    let mut media = safe.clone();
    media.audio_tracks[0].language = "xx".into();
    assert_eq!(blockers(&media).len(), 1);

    let mut media = safe.clone();
    media.external_subtitles.push(ExternalSubtitle {
        path: dir.join("movie.ass"),
        file_name: "movie.ass".into(),
        format: "ass".into(),
        detected_language: "spa".into(),
        forced: false,
        match_reason: String::new(),
    });
    let rule = BatchRule {
        attach_external_subtitles: true,
        ..Default::default()
    };
    let plan = plan_file(&media, &rule);
    let found = mp4_blockers(&plan, &media);
    assert!(
        found.len() == 1 && found[0].contains("movie.ass"),
        "{found:?}"
    );

    let audio_only = dir.join("song.mkv");
    ffmpeg(&[AUDIO, &["-c:a", "aac"]], &audio_only);
    assert_eq!(blockers(&inspect(&audio_only)).len(), 1);

    let mp4 = dir.join("other.mp4");
    ffmpeg(&[VIDEO, H264], &mp4);
    assert_eq!(blockers(&inspect(&mp4)).len(), 1);
}

#[test]
fn an_existing_mp4_is_never_touched() {
    let dir = TempDir::new("target_exists");
    let source = movie(&dir);
    let plan = mp4_plan(&source);
    let mp4 = dir.join("movie.mp4");
    fs::write(&mp4, "someone else's film").unwrap();
    let media = inspect(&source);
    let err = change_container_to_mp4(&mut plan.clone(), &media).expect_err("taken");
    assert!(err.contains("movie.mp4"), "{err}");
    let err = assert_fails_clean(&dir, &plan, &ToolAvailability::detect());
    assert!(err.contains("movie.mp4"), "{err}");
    assert_eq!(fs::read(&mp4).unwrap(), b"someone else's film");

    // A broken link is somebody's name too.
    #[cfg(unix)]
    {
        fs::remove_file(&mp4).unwrap();
        std::os::unix::fs::symlink(dir.join("missing"), &mp4).unwrap();
        assert_eq!(mp4_blockers(&plan, &media).len(), 1);
    }
}

#[cfg(unix)]
#[test]
fn an_mp4_that_appears_during_the_remux_is_kept() {
    let dir = TempDir::new("race");
    let source = movie(&dir);
    let original = fs::read(&source).unwrap();
    let plan = mp4_plan(&source);
    let mp4 = dir.join("movie.mp4");
    let body = format!(
        "ffmpeg \"$@\" || exit 1\nprintf intruder > '{}'",
        mp4.display()
    );
    let tools = fake_ffmpeg(&dir, &body);
    for keep_backup in [true, false] {
        let outcome = run(&plan, &tools, keep_backup);
        assert!(!outcome.succeeded);
        assert!(outcome.error.unwrap().contains("movie.mp4"));
        assert_eq!(fs::read(&mp4).unwrap(), b"intruder");
        assert_eq!(fs::read(&source).unwrap(), original);
        assert_eq!(dir.names(), ["fake-ffmpeg.sh", "movie.mkv", "movie.mp4"]);
        fs::remove_file(&mp4).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn failures_during_the_remux_leave_everything_as_it_was() {
    let dir = TempDir::new("failures");
    let plan = mp4_plan(&movie(&dir));
    for (body, reason) in [
        // Fails midway, writes garbage, writes nothing.
        ("head -c 5000 /dev/zero > \"$out\"; exit 1", "exit="),
        ("head -c 5000 /dev/zero > \"$out\"", "ffprobe"),
        (": > \"$out\"", "0 bytes"),
        ("exit 0", ""),
        // A real Matroska file with an MP4 name.
        (
            "ffmpeg -v error -i movie.mkv -map 0 -c copy -f matroska \"$out\"",
            "MP4",
        ),
        // Real MP4 files that lost the audio, half the video and the subtitle language.
        (
            "ffmpeg -v error -i movie.mkv -map 0:v -map 0:s -c copy -c:s mov_text \"$out\"",
            "audio",
        ),
        (
            "ffmpeg -v error -i movie.mkv -t 1 -map 0 -c copy -c:s mov_text \"$out\"",
            " ms",
        ),
        (
            "ffmpeg -v error -i movie.mkv -map 0 -c copy -c:s mov_text -metadata:s:s:0 language=fra \"$out\"",
            "fra",
        ),
        // Another resolution and another bit depth.
        (
            "ffmpeg -v error -i movie.mkv -map 0 -c copy -c:v libx264 -s 80x60 -c:s mov_text \"$out\"",
            "width",
        ),
        (
            "ffmpeg -v error -i movie.mkv -map 0 -c copy -c:v libx264 -pix_fmt yuv420p10le -c:s mov_text \"$out\"",
            "pix_fmt",
        ),
    ] {
        let body = format!("cd '{}'\n{body}", dir.0.display());
        let tools = fake_ffmpeg(&dir, &body);
        let error = assert_fails_clean(&dir, &plan, &tools);
        assert!(error.contains(reason), "{body}: {error}");
    }
}

#[cfg(unix)]
#[test]
fn cancelling_leaves_everything_as_it_was() {
    let dir = TempDir::new("cancel");
    let source = movie(&dir);
    let original = fs::read(&source).unwrap();
    let plan = mp4_plan(&source);
    let tools = fake_ffmpeg(&dir, "echo partial > \"$out\"; exec sleep 30");
    let cancel = AtomicBool::new(false);
    let outcome = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            cancel.store(true, Ordering::Relaxed);
        });
        let options = RemuxOptions::default();
        execute_plan(&plan, &tools, &options, None, Some(&cancel), None)
    });
    assert!(outcome.cancelled && !outcome.succeeded);
    assert_eq!(dir.names(), ["fake-ffmpeg.sh", "movie.mkv"]);
    assert_eq!(fs::read(&source).unwrap(), original);
}

#[test]
fn subtitles_that_ffmpeg_would_drop_are_an_error() {
    for (label, content) in [
        (
            "latin1",
            b"1\n00:00:00,200 --> 00:00:01,000\nA\xf1o\n".to_vec(),
        ),
        (
            "same_time",
            b"1\n00:00:00,200 --> 00:00:01,000\nuno\n\n2\n00:00:00,200 --> 00:00:01,000\ndos\n"
                .to_vec(),
        ),
    ] {
        let dir = TempDir::new(label);
        let source = movie_with_audio(&dir, "aac");
        let srt = dir.join("movie.es.srt");
        fs::write(&srt, content).unwrap();
        let mut media = inspect(&source);
        media.external_subtitles.push(ExternalSubtitle {
            path: srt,
            file_name: "movie.es.srt".into(),
            format: "srt".into(),
            detected_language: "spa".into(),
            forced: false,
            match_reason: String::new(),
        });
        let rule = BatchRule {
            attach_external_subtitles: true,
            ..Default::default()
        };
        let mut plan = plan_file(&media, &rule);
        change_container_to_mp4(&mut plan, &media).unwrap();
        assert_fails_clean(&dir, &plan, &ToolAvailability::detect());
    }
}

#[test]
fn a_changed_source_and_a_dry_run_write_nothing() {
    let dir = TempDir::new("stale");
    let source = movie(&dir);
    let original = fs::read(&source).unwrap();
    let plan = mp4_plan(&source);
    let options = RemuxOptions {
        dry_run: true,
        ..Default::default()
    };
    let tools = ToolAvailability::detect();
    let outcome = execute_plan(&plan, &tools, &options, None, None, None);
    assert!(outcome.succeeded && outcome.skipped);
    assert!(outcome.command_preview.contains("mov_text"));
    assert_eq!(dir.names(), ["movie.mkv"]);
    assert_eq!(fs::read(&source).unwrap(), original);

    age(&source, 1_000_000);
    assert_fails_clean(&dir, &plan, &tools);
}

#[test]
fn undo_is_refused_when_the_mp4_or_the_source_name_changed() {
    let dir = TempDir::new("undo_refused");
    let source = movie(&dir);
    let original = fs::read(&source).unwrap();
    apply(&mp4_plan(&source));
    let (mp4, backup) = (dir.join("movie.mp4"), dir.join("movie.mkv.bak"));

    // Another movie.mkv arrived: neither of them may be lost.
    fs::write(&source, "another film").unwrap();
    let names = dir.names();
    let err = rollback_backup(&source, &backup).expect_err("the name is taken");
    assert!(err.contains("movie.mkv"), "{err}");
    assert_eq!(dir.names(), names);
    assert_eq!(fs::read(&source).unwrap(), b"another film");
    fs::remove_file(&source).unwrap();

    let names = dir.names();
    fs::write(&mp4, "edited later").unwrap();
    let err = rollback_backup(&source, &backup).expect_err("the MP4 changed");
    assert!(err.contains("movie.mp4"), "{err}");
    assert_eq!(dir.names(), names);
    assert_eq!(fs::read(&mp4).unwrap(), b"edited later");
    assert_eq!(fs::read(&backup).unwrap(), original);

    // Out of the way, the original comes back and the edited file stays.
    fs::rename(&mp4, dir.join("edited.mp4")).unwrap();
    rollback_backup(&source, &backup).unwrap();
    assert_eq!(dir.names(), ["edited.mp4", "movie.mkv"]);
    assert_eq!(fs::read(&source).unwrap(), original);
}

#[test]
fn a_later_change_of_the_mp4_is_undone_first() {
    let dir = TempDir::new("chain");
    let source = movie(&dir);
    let original = fs::read(&source).unwrap();
    // Three changes in a row: tags in MKV, MKV to MP4, tags in MP4.
    let retag = |path: &Path, lang: &str| {
        let media = inspect(path);
        let rule = BatchRule {
            remap_languages: [(media.audio_tracks[0].language.clone(), lang.to_string())].into(),
            ..Default::default()
        };
        apply(&plan_file(&media, &rule));
    };
    retag(&source, "jpn");
    let retagged = fs::read(&source).unwrap();
    apply(&mp4_plan(&source));
    let mp4 = dir.join("movie.mp4");
    let converted = fs::read(&mp4).unwrap();
    retag(&mp4, "fra");

    assert_eq!(find_all_backups(&dir.0, true).len(), 3);
    for expected in [(&mp4, converted), (&source, retagged), (&source, original)] {
        let found = find_backups(&dir.0, true);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(&found[0].original, expected.0);
        rollback_backup(&found[0].original, &found[0].backup).unwrap();
        assert_eq!(fs::read(expected.0).unwrap(), expected.1);
    }
    assert_eq!(dir.names(), ["movie.mkv"]);
}

#[test]
fn prune_deletes_converted_backups_but_never_the_last_copy() {
    let dir = TempDir::new("prune");
    let source = movie(&dir);
    let mp4 = dir.join("movie.mp4");
    // An older backup of the MKV: `original` is gone for both once it is an MP4.
    let media = inspect(&source);
    let rule = BatchRule {
        remap_languages: [("spa".to_string(), "jpn".to_string())].into(),
        ..Default::default()
    };
    apply(&plan_file(&media, &rule));
    apply(&mp4_plan(&source));
    let backups = find_all_backups(&dir.0, true);
    assert_eq!(backups.len(), 2);

    let away = dir.join("away");
    fs::rename(&mp4, &away).unwrap();
    for backup in &backups {
        prune_backup(backup).expect_err("the only copy left");
        assert!(backup.backup.exists());
    }
    fs::rename(&away, &mp4).unwrap();
    for backup in &backups {
        assert!(prune_backup(backup).unwrap() > 0);
    }
    assert_eq!(dir.names(), ["movie.mp4"]);
}

#[test]
fn backups_of_earlier_versions_still_work() {
    let dir = TempDir::new("old_format");
    let source = dir.join("movie.mkv");
    let backup = dir.join("movie.mkv.bak");
    let install = || {
        fs::write(&source, "cleaned").unwrap();
        fs::write(&backup, "original").unwrap();
        age(&source, 1_700_000_000);
        fs::write(dir.join("movie.mkv.bak.rollback-meta"), "7 1700000000 0\n").unwrap();
        // Unrelated to that backup, even with this name.
        fs::write(dir.join("movie.mp4"), "unrelated").unwrap();
    };
    install();
    assert!(find_backups(&dir.join("movie.mp4"), true).is_empty());
    let found = find_backups(&dir.0, true);
    assert_eq!(found.len(), 1);
    rollback_backup(&found[0].original, &found[0].backup).unwrap();
    assert_eq!(fs::read(&source).unwrap(), b"original");
    assert_eq!(dir.names(), ["movie.mkv", "movie.mp4"]);

    install();
    assert_eq!(prune_backup(&find_all_backups(&source, true)[0]), Ok(8));
    assert_eq!(dir.names(), ["movie.mkv", "movie.mp4"]);
}

#[test]
fn a_crash_between_the_steps_never_hides_the_original() {
    let dir = TempDir::new("crash");
    let source = movie(&dir);
    let original = fs::read(&source).unwrap();
    apply(&mp4_plan(&source));
    let (mp4, backup) = (dir.join("movie.mp4"), dir.join("movie.mkv.bak"));

    // Step 3 done and step 4 not: the original has its name and the marker no backup.
    fs::rename(&backup, &source).unwrap();
    assert!(find_all_backups(&dir.0, true).is_empty());
    assert_eq!(fs::read(&source).unwrap(), original);
    let media = inspect(&source);
    let plan = plan_file(&media, &BatchRule::default());
    assert_eq!(mp4_blockers(&plan, &media).len(), 1);

    // Step 2 done and step 3 not: trying again works, the old marker does not matter.
    fs::remove_file(&mp4).unwrap();
    apply(&mp4_plan(&source));
    rollback_backup(&source, &backup).unwrap();
    assert_eq!(dir.names(), ["movie.mkv"]);
    assert_eq!(fs::read(&source).unwrap(), original);
}

#[test]
fn plans_saved_without_a_target_container_keep_the_same_one() {
    let dir = TempDir::new("serde");
    let plan = mp4_plan(&movie(&dir));
    let mut value = serde_json::to_value(&plan).unwrap();
    assert_eq!(
        serde_json::from_value::<FilePlan>(value.clone()).unwrap(),
        plan
    );
    value.as_object_mut().unwrap().remove("target_container");
    let old: FilePlan = serde_json::from_value(value).unwrap();
    assert_eq!(old.target_container, None);
    assert_eq!(old.output_path(), old.source_path);

    let mut other = plan;
    other.target_container = Some(ContainerKind::Avi);
    let outcome = run(&other, &ToolAvailability::detect(), true);
    assert!(!outcome.succeeded && outcome.error.is_some());
}
