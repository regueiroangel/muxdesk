#[cfg(unix)]
use muxdesk_core::rollback_backup;
use muxdesk_core::{
    AudioTrack, BatchRule, ChromaFormat, ClipPreset, ClipRequest, CompatStatus, ContainerKind,
    MediaFile, ParserSource, RemuxOptions, ScanOptions, SubtitleTrack, ToolAvailability,
    TrackFlags, VideoTrack, builtin_profiles, evaluate_directplay, execute_plan, export_clip,
    find_profile, inspect_media_file, plan_file, scan_directory,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(unix)]
use std::sync::{Arc, atomic::AtomicBool};
use std::thread;
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("muxdesk_defects_{label}_{pid}_{id}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn run_ffmpeg(args: &[&str]) {
    let out = Command::new("ffmpeg")
        .args(args)
        .output()
        .expect("spawn ffmpeg");
    assert!(
        out.status.success(),
        "ffmpeg failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn generate_h264_mp4(dir: &Path, name: &str, profile: &str, pix_fmt: &str) -> PathBuf {
    let out = dir.join(name);
    let out_s = out.to_string_lossy().into_owned();
    run_ffmpeg(&[
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "color=c=blue:s=64x64:d=0.2:r=10",
        "-c:v",
        "libx264",
        "-profile:v",
        profile,
        "-pix_fmt",
        pix_fmt,
        "-preset",
        "ultrafast",
        &out_s,
    ]);
    out
}

fn generate_multi_audio_mkv(dir: &Path, name: &str, audio_langs: &[&str]) -> PathBuf {
    let out = dir.join(name);
    let out_s = out.to_string_lossy().into_owned();
    let mut args: Vec<String> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        "color=c=red:s=64x64:d=0.4:r=10".into(),
    ];
    for (i, _) in audio_langs.iter().enumerate() {
        args.extend([
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            format!("sine=frequency={}:duration=0.4", 300 + i * 100),
        ]);
    }
    args.extend([
        "-map".into(),
        "0:v:0".into(),
        "-c:v".into(),
        "libx264".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-preset".into(),
        "ultrafast".into(),
    ]);
    for (i, lang) in audio_langs.iter().enumerate() {
        args.extend([
            "-map".into(),
            format!("{}:a:0", i + 1),
            "-c:a".into(),
            "aac".into(),
            "-ac".into(),
            "2".into(),
            format!("-metadata:s:a:{i}"),
            format!("language={lang}"),
            format!("-disposition:a:{i}"),
            if i == 0 { "default" } else { "0" }.into(),
        ]);
    }
    args.push(out_s);
    let borrowed: Vec<&str> = args.iter().map(String::as_str).collect();
    run_ffmpeg(&borrowed);
    out
}

fn video_only_media(codec: &str, bit_depth: Option<u8>, chroma: Option<ChromaFormat>) -> MediaFile {
    MediaFile {
        path: PathBuf::from("/generated/test.mp4"),
        file_name: "test.mp4".into(),
        size_bytes: 1000,
        mtime_secs: 1,
        container: ContainerKind::Mp4,
        duration_ms: Some(10_000),
        title: None,
        video_tracks: vec![VideoTrack {
            track_index: 0,
            stream_index: 0,
            track_number: 1,
            codec: codec.into(),
            codec_raw: codec.into(),
            width: Some(1920),
            height: Some(1080),
            bit_depth,
            chroma,
            hdr: false,
            fps: Some(24.0),
            language: "und".into(),
            title: None,
            flags: TrackFlags::default(),
        }],
        audio_tracks: vec![],
        subtitle_tracks: vec![],
        attachments: vec![],
        external_subtitles: vec![],
        chapter_count: None,
        attachment_count: None,
        parser_source: ParserSource::NativeMp4,
        parse_warning: None,
    }
}

#[cfg(unix)]
fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}

#[cfg(unix)]
fn fake_tool(dir: &Path, body: &str) -> ToolAvailability {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("fake-ffmpeg.sh");
    fs::write(&script, format!("#!/bin/sh\n{body}\n")).expect("write fake tool");
    let mut perms = fs::metadata(&script).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&script, perms).unwrap();
    ToolAvailability {
        ffmpeg: muxdesk_core::ToolInfo {
            name: "ffmpeg".into(),
            available: true,
            path: Some(script),
            version: None,
        },
        ffprobe: muxdesk_core::ToolInfo {
            name: "ffprobe".into(),
            available: false,
            path: None,
            version: None,
        },
        mkvmerge: muxdesk_core::ToolInfo {
            name: "mkvmerge".into(),
            available: false,
            path: None,
            version: None,
        },
        alass: muxdesk_core::ToolInfo {
            name: "alass".into(),
            available: false,
            path: None,
            version: None,
        },
    }
}

fn leftover_temp_files(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().contains(".muxdesk.tmp"))
                .unwrap_or(false)
        })
        .collect()
}

fn rule_with_changes() -> BatchRule {
    BatchRule {
        name: "defect test".into(),
        drop_unmatched_audio: false,
        drop_unmatched_subtitles: false,
        remap_languages: BTreeMap::from([("und".into(), "spa".into())]),
        keep_audio_languages: vec![],
        keep_subtitle_languages: vec![],
        ..Default::default()
    }
}

#[test]
fn h264_high444_reports_real_8bit_depth_and_444_chroma() {
    let tmp = TempDir::new("bit_depth");
    let path = generate_h264_mp4(tmp.path(), "high444.mp4", "high444", "yuv444p");
    let media = inspect_media_file(&path, false).expect("native parse high444 mp4");
    let video = &media.video_tracks[0];
    assert_eq!(
        video.bit_depth,
        Some(8),
        "High 4:4:4 Predictive with yuv444p is 8-bit, not inferred from profile id"
    );
    assert_eq!(
        video.chroma,
        Some(ChromaFormat::Yuv444),
        "chroma format must come from avcC high-profile extension"
    );
}

#[test]
fn h264_10bit_generic_tv_is_not_directplay() {
    let tmp = TempDir::new("directplay_10bit");
    let path = generate_h264_mp4(tmp.path(), "high10.mp4", "high10", "yuv420p10le");
    let media = inspect_media_file(&path, false).expect("native parse high10 mp4");
    assert_eq!(media.video_tracks[0].bit_depth, Some(10));
    let profiles = builtin_profiles();
    let tv = find_profile(&profiles, "generic_tv").expect("generic_tv profile");
    let report = evaluate_directplay(&media, &tv);
    assert_ne!(
        report.status,
        CompatStatus::DirectPlay,
        "10-bit H.264 must not be DirectPlay on generic_tv"
    );
    assert!(
        report
            .reasons
            .iter()
            .any(|r| r.message.to_ascii_lowercase().contains("h264")),
        "expected a video reason, got {:?}",
        report.reasons
    );
}

#[test]
fn h264_444_generic_tv_is_not_directplay() {
    let tmp = TempDir::new("directplay_444");
    let path = generate_h264_mp4(tmp.path(), "high444.mp4", "high444", "yuv444p");
    let media = inspect_media_file(&path, false).expect("native parse high444 mp4");
    let profiles = builtin_profiles();
    let tv = find_profile(&profiles, "generic_tv").expect("generic_tv profile");
    let report = evaluate_directplay(&media, &tv);
    assert_ne!(
        report.status,
        CompatStatus::DirectPlay,
        "4:4:4 H.264 must not be DirectPlay on generic_tv"
    );
    assert!(!report.reasons.is_empty());
}

#[test]
fn unknown_codec_info_does_not_directplay() {
    let profiles = builtin_profiles();
    let tv = find_profile(&profiles, "generic_tv").expect("generic_tv profile");
    let media = video_only_media("h264", None, None);
    let report = evaluate_directplay(&media, &tv);
    assert_ne!(
        report.status,
        CompatStatus::DirectPlay,
        "unknown bit depth/chroma must not be reported as DirectPlay"
    );
    assert!(!report.reasons.is_empty());

    let known_depth = video_only_media("h264", Some(8), None);
    let report_known_depth = evaluate_directplay(&known_depth, &tv);
    assert_ne!(
        report_known_depth.status,
        CompatStatus::DirectPlay,
        "unknown chroma must not be reported as DirectPlay"
    );
}

#[test]
fn unknown_status_is_distinct_from_transcode_and_directplay() {
    muxdesk_core::i18n::set_lang(muxdesk_core::i18n::Lang::Es);
    let profiles = builtin_profiles();
    let chrome = find_profile(&profiles, "chrome_web").expect("chrome_web");
    let unknown = video_only_media("vp9", None, None);
    let report = evaluate_directplay(&unknown, &chrome);
    assert_eq!(report.status, CompatStatus::Unknown);
    assert_eq!(report.status.label(), "Sin verificar");
    let video_reason = report
        .reasons
        .iter()
        .find(|r| r.severity == CompatStatus::Unknown)
        .expect("unknown reason");
    assert!(
        video_reason
            .message
            .to_ascii_lowercase()
            .contains("bits por color")
            || video_reason
                .message
                .to_ascii_lowercase()
                .contains("submuestreo"),
        "unknown reason must say what is missing: {}",
        video_reason.message
    );
    assert!(
        !video_reason
            .message
            .to_ascii_lowercase()
            .contains("transcod"),
        "unknown reason must not claim a transcode: {}",
        video_reason.message
    );

    let mut direct_stream_container = unknown.clone();
    direct_stream_container.container = ContainerKind::Mkv;
    let report_ds = evaluate_directplay(&direct_stream_container, &chrome);
    assert_eq!(
        report_ds.status,
        CompatStatus::Unknown,
        "DirectStream + unknown video must be Unknown"
    );

    let mut transcode = unknown.clone();
    transcode.subtitle_tracks.push(SubtitleTrack {
        track_index: 1,
        stream_index: 0,
        track_number: 2,
        codec: "pgs".into(),
        codec_raw: "S_HDMV/PGS".into(),
        is_bitmap: true,
        language: "spa".into(),
        title: None,
        flags: TrackFlags {
            default: true,
            ..Default::default()
        },
    });
    let report_tc = evaluate_directplay(&transcode, &chrome);
    assert_eq!(
        report_tc.status,
        CompatStatus::Transcode,
        "proven Transcode must win over Unknown"
    );
}

#[test]
fn remux_preserves_extra_track_dispositions() {
    let tmp = TempDir::new("flags");
    let source = tmp.path().join("flags.mkv");
    let source_s = source.to_string_lossy().into_owned();
    run_ffmpeg(&[
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "color=c=red:s=64x64:d=0.4:r=10",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:duration=0.4",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=520:duration=0.4",
        "-map",
        "0:v:0",
        "-map",
        "1:a:0",
        "-map",
        "2:a:0",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-preset",
        "ultrafast",
        "-c:a",
        "aac",
        "-ac",
        "2",
        "-metadata:s:a:0",
        "language=jpn",
        "-metadata:s:a:1",
        "language=eng",
        "-disposition:a:0",
        "default+comment+hearing_impaired+visual_impaired+original",
        "-disposition:a:1",
        "0",
        &source_s,
    ]);
    let media = inspect_media_file(&source, false).expect("parse flagged source");
    assert!(media.audio_tracks[0].flags.commentary);
    assert!(media.audio_tracks[0].flags.hearing_impaired);
    assert!(media.audio_tracks[0].flags.visual_impaired);
    assert!(media.audio_tracks[0].flags.original);

    let rule = BatchRule {
        name: "flag preservation".into(),
        drop_unmatched_audio: false,
        drop_unmatched_subtitles: false,
        remap_languages: BTreeMap::new(),
        keep_audio_languages: vec![],
        keep_subtitle_languages: vec![],
        audio_titles: BTreeMap::from([("jpn".to_string(), "Japones".to_string())]),
        ..Default::default()
    };
    let plan = plan_file(&media, &rule);
    assert!(plan.has_changes);
    let tools = ToolAvailability::detect();
    let outcome = execute_plan(
        &plan,
        &tools,
        &RemuxOptions {
            keep_backup: true,
            dry_run: false,
            force_engine: Some(muxdesk_core::RemuxEngine::Ffmpeg),
        },
        None,
        None,
        None,
    );
    assert!(
        outcome.succeeded,
        "remux failed: {:?}\n{}",
        outcome.error, outcome.log
    );
    let after = inspect_media_file(&source, false).expect("parse remuxed flags");
    let flags = &after.audio_tracks[0].flags;
    assert!(flags.commentary, "comment flag lost: {flags:?}");
    assert!(flags.hearing_impaired, "hearing_impaired lost: {flags:?}");
    assert!(flags.visual_impaired, "visual_impaired lost: {flags:?}");
    assert!(flags.original, "original flag lost: {flags:?}");
}

#[test]
fn stale_plan_is_refused_before_and_during_execution() {
    muxdesk_core::i18n::set_lang(muxdesk_core::i18n::Lang::Es);
    let tmp = TempDir::new("stale");
    let source = generate_multi_audio_mkv(tmp.path(), "stale.mkv", &["und", "eng"]);
    let scan = scan_directory(
        tmp.path(),
        &ScanOptions {
            recursive: true,
            use_cache: false,
            allow_ffprobe_fallback: false,
            ..Default::default()
        },
        None,
        None,
        None,
    );
    assert_eq!(scan.files.len(), 1);
    let rule = rule_with_changes();
    let plan = plan_file(&scan.files[0], &rule);
    assert!(plan.has_changes);

    // Modified after the plan was created: must be refused untouched.
    let mut changed = fs::read(&source).unwrap();
    changed.extend_from_slice(b"changed-after-plan");
    fs::write(&source, &changed).unwrap();
    let tools = ToolAvailability::detect();
    let outcome = execute_plan(&plan, &tools, &RemuxOptions::default(), None, None, None);
    assert!(!outcome.succeeded, "stale plan must fail");
    assert!(
        outcome
            .error
            .as_deref()
            .is_some_and(|e| e.to_lowercase().contains("cambi")),
        "expected stale-source error, got {:?}",
        outcome.error
    );
    assert_eq!(fs::read(&source).unwrap(), changed);
    assert!(leftover_temp_files(tmp.path()).is_empty());

    // Same size but different mtime (immediate rewrite) must also be refused.
    let source2 = generate_multi_audio_mkv(tmp.path(), "stale2.mkv", &["und", "eng"]);
    let media2 = inspect_media_file(&source2, false).unwrap();
    let plan2 = plan_file(&media2, &rule);
    let mut same_len = fs::read(&source2).unwrap();
    let last = same_len.len() - 1;
    same_len[last] ^= 0x01;
    thread::sleep(Duration::from_millis(5));
    fs::write(&source2, &same_len).unwrap();
    let outcome2 = execute_plan(&plan2, &tools, &RemuxOptions::default(), None, None, None);
    assert!(
        !outcome2.succeeded,
        "same-size mtime change must also invalidate the plan"
    );
}

#[cfg(unix)]
#[test]
fn source_change_during_remux_is_refused_before_replacement() {
    let tmp = TempDir::new("stale_during");
    let source = generate_multi_audio_mkv(tmp.path(), "during.mkv", &["jpn", "eng"]);
    let scan = scan_directory(
        tmp.path(),
        &ScanOptions {
            recursive: true,
            use_cache: false,
            allow_ffprobe_fallback: false,
            ..Default::default()
        },
        None,
        None,
        None,
    );
    let rule = BatchRule {
        name: "no changes".into(),
        drop_unmatched_audio: false,
        drop_unmatched_subtitles: false,
        remap_languages: BTreeMap::new(),
        keep_audio_languages: vec![],
        keep_subtitle_languages: vec![],
        default_audio_language: None,
        default_subtitle_language: None,
        attach_external_subtitles: false,
        ..Default::default()
    };
    let mut plan = plan_file(&scan.files[0], &rule);
    plan.has_changes = true; // Force execution while expectations still match source.
    let original = fs::read(&source).unwrap();
    let script_body = format!(
        "for last; do :; done\ncp {} \"$last\"\nprintf 'changed-during-remux' >> {}",
        shell_quote(&source),
        shell_quote(&source)
    );
    let tools = fake_tool(tmp.path(), &script_body);
    let outcome = execute_plan(
        &plan,
        &tools,
        &RemuxOptions {
            keep_backup: true,
            dry_run: false,
            force_engine: Some(muxdesk_core::RemuxEngine::Ffmpeg),
        },
        None,
        None,
        None,
    );
    assert!(!outcome.succeeded, "source changed during remux must fail");
    let mut expected = original;
    expected.extend_from_slice(b"changed-during-remux");
    assert_eq!(
        fs::read(&source).unwrap(),
        expected,
        "original must not be replaced after changing mid-remux"
    );
    assert!(leftover_temp_files(tmp.path()).is_empty());
}

#[cfg(unix)]
#[test]
fn validation_rejects_same_track_count_with_wrong_language() {
    let tmp = TempDir::new("validation");
    let source = generate_multi_audio_mkv(tmp.path(), "source.mkv", &["und", "eng"]);
    let wrong = generate_multi_audio_mkv(tmp.path(), "wrong.mkv", &["eng", "eng"]);
    let scan = scan_directory(
        tmp.path(),
        &ScanOptions {
            recursive: true,
            use_cache: false,
            allow_ffprobe_fallback: false,
            ..Default::default()
        },
        None,
        None,
        None,
    );
    let media = scan
        .files
        .iter()
        .find(|m| m.path == source)
        .expect("source scanned");
    let rule = rule_with_changes();
    let plan = plan_file(media, &rule);
    assert!(plan.has_changes);
    let original = fs::read(&source).unwrap();
    let script_body = format!("for last; do :; done\ncp {} \"$last\"", shell_quote(&wrong));
    let tools = fake_tool(tmp.path(), &script_body);
    let outcome = execute_plan(
        &plan,
        &tools,
        &RemuxOptions {
            keep_backup: true,
            dry_run: false,
            force_engine: Some(muxdesk_core::RemuxEngine::Ffmpeg),
        },
        None,
        None,
        None,
    );
    assert!(
        !outcome.succeeded,
        "same track counts but wrong language must fail validation"
    );
    assert_eq!(
        fs::read(&source).unwrap(),
        original,
        "failed validation must leave the original untouched"
    );
    assert!(leftover_temp_files(tmp.path()).is_empty());
}

#[cfg(unix)]
#[test]
fn backup_path_exhaustion_errors_without_overwriting_backup() {
    let tmp = TempDir::new("backup_exhausted");
    let source = generate_multi_audio_mkv(tmp.path(), "exhausted.mkv", &["jpn", "eng"]);
    let scan = scan_directory(
        tmp.path(),
        &ScanOptions {
            recursive: true,
            use_cache: false,
            allow_ffprobe_fallback: false,
            ..Default::default()
        },
        None,
        None,
        None,
    );
    let rule = BatchRule {
        name: "no changes".into(),
        drop_unmatched_audio: false,
        drop_unmatched_subtitles: false,
        remap_languages: BTreeMap::new(),
        keep_audio_languages: vec![],
        keep_subtitle_languages: vec![],
        default_audio_language: None,
        default_subtitle_language: None,
        attach_external_subtitles: false,
        ..Default::default()
    };
    let mut plan = plan_file(&scan.files[0], &rule);
    plan.has_changes = true;
    let source_file_name = source.file_name().unwrap().to_os_string();
    let mut base_name = source_file_name.clone();
    base_name.push(".bak");
    let base = tmp.path().join(&base_name);
    fs::write(&base, b"preexisting-backup").unwrap();
    for n in 1..1000 {
        let mut name = source_file_name.clone();
        name.push(format!(".bak.{n}"));
        fs::write(tmp.path().join(name), b"x").unwrap();
    }
    let original = fs::read(&source).unwrap();
    let script_body = format!(
        "for last; do :; done\ncp {} \"$last\"",
        shell_quote(&source)
    );
    let tools = fake_tool(tmp.path(), &script_body);
    let outcome = execute_plan(
        &plan,
        &tools,
        &RemuxOptions {
            keep_backup: true,
            dry_run: false,
            force_engine: Some(muxdesk_core::RemuxEngine::Ffmpeg),
        },
        None,
        None,
        None,
    );
    assert!(!outcome.succeeded, "exhausted backup names must fail");
    assert_eq!(fs::read(&source).unwrap(), original);
    assert_eq!(fs::read(&base).unwrap(), b"preexisting-backup");
}

#[cfg(unix)]
#[test]
fn rollback_refuses_when_current_file_changed() {
    muxdesk_core::i18n::set_lang(muxdesk_core::i18n::Lang::Es);
    let tmp = TempDir::new("rollback_changed");
    let source = generate_multi_audio_mkv(tmp.path(), "rollback.mkv", &["jpn", "eng"]);
    let scan = scan_directory(
        tmp.path(),
        &ScanOptions {
            recursive: true,
            use_cache: false,
            allow_ffprobe_fallback: false,
            ..Default::default()
        },
        None,
        None,
        None,
    );
    let rule = BatchRule {
        name: "no changes".into(),
        drop_unmatched_audio: false,
        drop_unmatched_subtitles: false,
        remap_languages: BTreeMap::new(),
        keep_audio_languages: vec![],
        keep_subtitle_languages: vec![],
        default_audio_language: None,
        default_subtitle_language: None,
        attach_external_subtitles: false,
        ..Default::default()
    };
    let mut plan = plan_file(&scan.files[0], &rule);
    plan.has_changes = true;
    let script_body = format!(
        "for last; do :; done\ncp {} \"$last\"",
        shell_quote(&source)
    );
    let tools = fake_tool(tmp.path(), &script_body);
    let outcome = execute_plan(
        &plan,
        &tools,
        &RemuxOptions {
            keep_backup: true,
            dry_run: false,
            force_engine: Some(muxdesk_core::RemuxEngine::Ffmpeg),
        },
        None,
        None,
        None,
    );
    assert!(
        outcome.succeeded,
        "initial remux failed: {:?}",
        outcome.error
    );
    let backup = outcome.backup_path.expect("backup path");
    let edited = b"user changed this after remux".to_vec();
    fs::write(&source, &edited).unwrap();
    let err = rollback_backup(&source, &backup).expect_err("rollback must refuse edited file");
    assert!(
        err.to_ascii_lowercase().contains("cambi"),
        "expected changed-file error, got {err}"
    );
    assert_eq!(fs::read(&source).unwrap(), edited);
    assert!(
        backup.exists(),
        "backup must be kept when rollback is refused"
    );
}

#[test]
fn clip_refuses_existing_output_and_source_overwrite() {
    let tmp = TempDir::new("clip_overwrite");
    let source = generate_h264_mp4(tmp.path(), "clip_source.mp4", "high", "yuv420p");
    let tools = ToolAvailability::detect();
    let existing = tmp.path().join("existing.mp4");
    fs::write(&existing, b"do-not-overwrite").unwrap();
    let req = ClipRequest {
        source_path: source.clone(),
        output_path: existing.clone(),
        start_ms: 0,
        end_ms: 100,
        preset: ClipPreset::LosslessCopy,
        audio_stream_index: None,
        subtitle_stream_index: None,
        use_hw_if_available: false,
    };
    let outcome = export_clip(&req, &tools, None, None);
    assert!(!outcome.succeeded, "clip must refuse existing destination");
    assert_eq!(fs::read(&existing).unwrap(), b"do-not-overwrite");

    let source_bytes = fs::read(&source).unwrap();
    let req_source = ClipRequest {
        output_path: source.clone(),
        ..req
    };
    let outcome_source = export_clip(&req_source, &tools, None, None);
    assert!(
        !outcome_source.succeeded,
        "clip must refuse overwriting source"
    );
    assert_eq!(fs::read(&source).unwrap(), source_bytes);
}

#[cfg(unix)]
#[test]
fn cancellation_kills_silent_remux_child_and_cleans_temp() {
    let tmp = TempDir::new("cancel_remux");
    let _source = generate_multi_audio_mkv(tmp.path(), "cancel.mkv", &["und", "eng"]);
    let scan = scan_directory(
        tmp.path(),
        &ScanOptions {
            recursive: true,
            use_cache: false,
            allow_ffprobe_fallback: false,
            ..Default::default()
        },
        None,
        None,
        None,
    );
    let plan = plan_file(&scan.files[0], &rule_with_changes());
    assert!(plan.has_changes);
    let pid_file = tmp.path().join("ffmpeg.pid");
    let script_body = format!("echo $$ > {}\nexec sleep 3", shell_quote(&pid_file));
    let tools = fake_tool(tmp.path(), &script_body);
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_thread = cancel.clone();
    let pid_wait = pid_file.clone();
    let trigger = thread::spawn(move || {
        for _ in 0..200 {
            if pid_wait.exists() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        thread::sleep(Duration::from_millis(100));
        cancel_thread.store(true, Ordering::Relaxed);
    });
    let started = Instant::now();
    let outcome = execute_plan(
        &plan,
        &tools,
        &RemuxOptions {
            keep_backup: true,
            dry_run: false,
            force_engine: Some(muxdesk_core::RemuxEngine::Ffmpeg),
        },
        None,
        Some(cancel.as_ref()),
        None,
    );
    let elapsed = started.elapsed();
    trigger.join().unwrap();
    assert!(outcome.cancelled, "expected cancelled outcome: {outcome:?}");
    assert!(!outcome.succeeded);
    assert!(
        elapsed < Duration::from_millis(1500),
        "cancellation took too long for silent child: {elapsed:?}"
    );
    assert!(leftover_temp_files(tmp.path()).is_empty());
    let pid = fs::read_to_string(&pid_file).expect("pid file");
    let pid = pid.trim();
    assert!(
        !Path::new("/proc").join(pid).exists(),
        "child process {pid} was not killed/reaped"
    );
}

#[cfg(unix)]
#[test]
fn cancellation_kills_silent_clip_child_and_cleans_temp() {
    let tmp = TempDir::new("cancel_clip");
    let source = generate_h264_mp4(tmp.path(), "clip_silent.mp4", "high", "yuv420p");
    let pid_file = tmp.path().join("ffmpeg.pid");
    let script_body = format!("echo $$ > {}\nexec sleep 3", shell_quote(&pid_file));
    let tools = fake_tool(tmp.path(), &script_body);
    let output = tmp.path().join("out.mp4");
    let req = ClipRequest {
        source_path: source,
        output_path: output.clone(),
        start_ms: 0,
        end_ms: 100,
        preset: ClipPreset::LosslessCopy,
        audio_stream_index: None,
        subtitle_stream_index: None,
        use_hw_if_available: false,
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_thread = cancel.clone();
    let pid_wait = pid_file.clone();
    let trigger = thread::spawn(move || {
        for _ in 0..200 {
            if pid_wait.exists() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        thread::sleep(Duration::from_millis(100));
        cancel_thread.store(true, Ordering::Relaxed);
    });
    let started = Instant::now();
    let outcome = export_clip(&req, &tools, Some(cancel.as_ref()), None);
    let elapsed = started.elapsed();
    trigger.join().unwrap();
    assert!(outcome.cancelled, "expected cancelled outcome: {outcome:?}");
    assert!(!outcome.succeeded);
    assert!(
        elapsed < Duration::from_millis(1500),
        "clip cancellation took too long for silent child: {elapsed:?}"
    );
    assert!(!output.exists());
    let leftovers: Vec<_> = fs::read_dir(tmp.path())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().contains(".muxdesk."))
                .unwrap_or(false)
        })
        .collect();
    assert!(leftovers.is_empty(), "leftover clip temps: {leftovers:?}");
    let pid = fs::read_to_string(&pid_file).expect("pid file");
    let pid = pid.trim();
    assert!(
        !Path::new("/proc").join(pid).exists(),
        "clip child process {pid} was not killed/reaped"
    );
}

#[test]
fn chapters_and_attachments_are_counted_validated_and_preserved() {
    let tmp = TempDir::new("chapters_attachments");
    let base = generate_multi_audio_mkv(tmp.path(), "base.mkv", &["und"]);
    let chapters = tmp.path().join("chapters.txt");
    fs::write(
        &chapters,
        ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=200\ntitle=One\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=200\nEND=400\ntitle=Two\n",
    )
    .unwrap();
    let chaptered = tmp.path().join("chaptered.mkv");
    run_ffmpeg(&[
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-i",
        base.to_str().unwrap(),
        "-i",
        chapters.to_str().unwrap(),
        "-map_metadata",
        "1",
        "-map_chapters",
        "1",
        "-c",
        "copy",
        chaptered.to_str().unwrap(),
    ]);
    let attach = tmp.path().join("font.ttf");
    fs::write(&attach, b"dummy attachment data").unwrap();
    let source = tmp.path().join("with_attach.mkv");
    run_ffmpeg(&[
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-i",
        chaptered.to_str().unwrap(),
        "-attach",
        attach.to_str().unwrap(),
        "-metadata:s:t",
        "mimetype=application/x-truetype-font",
        "-c",
        "copy",
        source.to_str().unwrap(),
    ]);
    let media = inspect_media_file(&source, false).expect("parse chapters/attachments");
    assert_eq!(media.chapter_count, Some(2), "chapter count from EBML");
    assert_eq!(
        media.attachment_count,
        Some(1),
        "attachment count from EBML"
    );
    assert_eq!(media.attachments.len(), 1);

    let rule = BatchRule {
        name: "preserve chapters".into(),
        drop_unmatched_audio: false,
        drop_unmatched_subtitles: false,
        remap_languages: BTreeMap::new(),
        keep_audio_languages: vec![],
        keep_subtitle_languages: vec![],
        default_audio_language: None,
        default_subtitle_language: None,
        attach_external_subtitles: false,
        audio_titles: BTreeMap::from([("und".to_string(), "Main".to_string())]),
        ..Default::default()
    };
    let plan = plan_file(&media, &rule);
    assert_eq!(plan.chapter_count, Some(2));
    assert_eq!(plan.attachment_count, Some(1));
    assert!(plan.has_changes);
    let tools = ToolAvailability::detect();
    let outcome = execute_plan(
        &plan,
        &tools,
        &RemuxOptions {
            keep_backup: true,
            dry_run: false,
            force_engine: Some(muxdesk_core::RemuxEngine::Ffmpeg),
        },
        None,
        None,
        None,
    );
    assert!(
        outcome.succeeded,
        "chapter/attachment remux failed: {:?}\n{}",
        outcome.error, outcome.log
    );
    let after = inspect_media_file(&source, false).expect("parse remuxed chapters/attachments");
    assert_eq!(after.chapter_count, Some(2));
    assert_eq!(after.attachment_count, Some(1));
}

#[test]
fn legacy_custom_profiles_still_load() {
    let tmp = TempDir::new("legacy_profile");
    let toml_path = tmp.path().join("legacy.toml");
    fs::write(
        &toml_path,
        r#"id = "legacy"
name = "Legacy"
containers = ["mp4"]
video_codecs = ["h264"]
max_video_bit_depth = 8
allow_hdr = false
audio_codecs = ["aac"]
max_audio_channels = 2
subtitle_codecs = ["subrip"]
"#,
    )
    .unwrap();
    let toml_profile = muxdesk_core::load_profile_from_file(&toml_path).expect("load old TOML");
    assert_eq!(toml_profile.id, "legacy");

    let json_path = tmp.path().join("legacy.json");
    fs::write(
        &json_path,
        r#"{
  "id": "legacy_json",
  "name": "Legacy JSON",
  "containers": ["mp4"],
  "video_codecs": ["h264"],
  "max_video_bit_depth": 8,
  "allow_hdr": false,
  "audio_codecs": ["aac"],
  "max_audio_channels": 2,
  "subtitle_codecs": ["subrip"]
}"#,
    )
    .unwrap();
    let json_profile = muxdesk_core::load_profile_from_file(&json_path).expect("load old JSON");
    assert_eq!(json_profile.id, "legacy_json");
}

/// Damaged files have no tracks: they stay unverified, whichever profile is chosen.
#[test]
fn unreadable_file_is_never_reported_as_direct_play() {
    let mut media = video_only_media("h264", Some(8), None);
    media.video_tracks.clear();
    for profile in builtin_profiles() {
        let report = evaluate_directplay(&media, &profile);
        assert_eq!(report.status, CompatStatus::Unknown, "{}", profile.id);
    }
}

/// The starting rule changes nothing, and a remove list takes out only the
/// languages it names, without ever leaving the video silent.
#[test]
fn default_rule_is_neutral_and_remove_list_is_exact() {
    let mut media = video_only_media("h264", Some(8), None);
    media.audio_tracks = ["jpn", "eng", "und"]
        .iter()
        .enumerate()
        .map(|(i, lang)| AudioTrack {
            track_index: i as u32 + 1,
            stream_index: i as u32,
            track_number: i as u32 + 2,
            codec: "aac".into(),
            codec_raw: "A_AAC".into(),
            bit_depth: None,
            language: (*lang).into(),
            title: None,
            channels: Some(2),
            sample_rate: Some(48_000),
            flags: TrackFlags::default(),
        })
        .collect();
    assert!(!plan_file(&media, &BatchRule::default()).has_changes);

    let without = |langs: &[&str]| {
        let rule = BatchRule {
            remove_audio_languages: langs.iter().map(|l| (*l).to_string()).collect(),
            ..BatchRule::default()
        };
        plan_file(&media, &rule)
            .kept_audio_ordered()
            .iter()
            .map(|t| t.new_language.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(without(&["eng"]), ["jpn", "und"]);
    assert_eq!(without(&["en"]), ["jpn", "und"]);
    assert_eq!(without(&["jpn", "eng", "und"]), ["jpn", "eng", "und"]);
}
