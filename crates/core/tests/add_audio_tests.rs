use muxdesk_core::remux::{build_ffmpeg_args, build_mkvmerge_args, select_engine};
use muxdesk_core::{
    AudioTarget, AudioTrack, BatchRule, ContainerKind, DiffKind, MediaFile, ParserSource,
    PlannedAudioConversion, RemuxEngine, RemuxOptions, ToolAvailability, ToolInfo, TrackFlags,
    add_audio_conversion, execute_plan, inspect_media_file, plan_file, rollback_backup,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("muxdesk_add_audio_{label}_{pid}_{id}"));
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

fn require_ffmpeg() {
    let tools = ToolAvailability::detect();
    assert!(
        tools.ffmpeg.available,
        "ffmpeg must be installed to run synthetic integration tests"
    );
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

fn video_md5(path: &Path) -> String {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-map", "0:v", "-c", "copy", "-f", "md5", "-"])
        .output()
        .expect("spawn ffmpeg md5");
    assert!(
        out.status.success(),
        "ffmpeg md5 failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn generate_audio_mkv(
    dir: &Path,
    name: &str,
    codec: &str,
    channels: u8,
    language: &str,
) -> PathBuf {
    let out = dir.join(name);
    let out_s = out.to_string_lossy().into_owned();
    let ac = channels.to_string();
    run_ffmpeg(&[
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "color=c=blue:s=160x120:d=2:r=12",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:duration=2",
        "-map",
        "0:v:0",
        "-map",
        "1:a:0",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-preset",
        "ultrafast",
        "-c:a",
        codec,
        "-strict",
        "-2",
        "-ac",
        &ac,
        "-metadata:s:a:0",
        &format!("language={language}"),
        "-disposition:a:0",
        "default",
        &out_s,
    ]);
    out
}

fn generate_webm(dir: &Path, name: &str) -> PathBuf {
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
        "color=c=blue:s=160x120:d=1:r=12",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:duration=1",
        "-map",
        "0:v:0",
        "-map",
        "1:a:0",
        "-c:v",
        "libvpx-vp9",
        "-c:a",
        "libopus",
        &out_s,
    ]);
    out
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

fn tool(name: &str, available: bool, path: Option<&Path>) -> ToolInfo {
    ToolInfo {
        name: name.into(),
        available,
        path: path.map(Path::to_path_buf),
        version: None,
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
        ffmpeg: tool("ffmpeg", true, Some(&script)),
        ffprobe: tool("ffprobe", false, None),
        mkvmerge: tool("mkvmerge", false, None),
        alass: tool("alass", false, None),
    }
}

fn audio_rule(target: AudioTarget) -> BatchRule {
    BatchRule {
        add_compatible_audio: Some(target),
        ..Default::default()
    }
}

fn audio_track(
    stream_index: u32,
    codec: &str,
    channels: Option<u8>,
    language: &str,
    default: bool,
    commentary: bool,
) -> AudioTrack {
    AudioTrack {
        track_index: stream_index,
        stream_index,
        track_number: stream_index + 1,
        codec: codec.into(),
        codec_raw: codec.into(),
        channels,
        sample_rate: Some(48_000),
        bit_depth: None,
        language: language.into(),
        title: None,
        flags: TrackFlags {
            default,
            commentary,
            ..Default::default()
        },
    }
}

fn sample_media(container: ContainerKind, audio: Vec<AudioTrack>) -> MediaFile {
    MediaFile {
        path: PathBuf::from("/generated/synthetic.mkv"),
        file_name: "synthetic.mkv".into(),
        size_bytes: 1024,
        mtime_secs: 1,
        container,
        duration_ms: Some(10_000),
        title: None,
        video_tracks: vec![],
        audio_tracks: audio,
        subtitle_tracks: vec![],
        attachments: vec![],
        external_subtitles: vec![],
        chapter_count: None,
        attachment_count: None,
        parser_source: ParserSource::NativeEbml,
        parse_warning: None,
    }
}

#[test]
fn dts_in_mkv_gains_ac3_and_video_packets_stay_identical() {
    require_ffmpeg();
    let tmp = TempDir::new("dts_ac3");
    let source = generate_audio_mkv(tmp.path(), "dts_movie.mkv", "dca", 6, "eng");
    let original = fs::read(&source).expect("read original");
    let original_video_md5 = video_md5(&source);

    let media = inspect_media_file(&source, false).expect("inspect dts source");
    assert_eq!(media.audio_tracks.len(), 1);
    assert_eq!(media.audio_tracks[0].codec, "dts");
    assert_eq!(media.audio_tracks[0].channels, Some(6));
    assert_eq!(media.audio_tracks[0].language, "eng");

    let rule = audio_rule(AudioTarget::Ac3);
    let plan = plan_file(&media, &rule);
    assert!(plan.has_changes);
    assert_eq!(plan.audio_to_add.len(), 1);
    let conv = &plan.audio_to_add[0];
    assert_eq!(conv.source_stream_index, 0);
    assert_eq!(conv.source_codec, "dts");
    assert_eq!(conv.target, AudioTarget::Ac3);
    assert_eq!(conv.channels, 6);
    assert_eq!(conv.bitrate_kbps, 640);
    assert_eq!(conv.language, "eng");
    assert_eq!(conv.title.as_deref(), Some("AC3 5.1 (compatible)"));
    assert!(conv.default);
    assert!(
        plan.diff_lines
            .iter()
            .any(|d| d.kind == DiffKind::Add && d.text.contains("AC3") && d.text.contains("5.1"))
    );
    assert!(!plan.audio_ops[0].new_default);

    // The arguments copy everything and encode only the added audio stream.
    let args = build_ffmpeg_args(&plan, tmp.path().join("out.mkv").as_path());
    let joined = args.join(" ");
    assert!(joined.contains("-c copy"));
    assert!(joined.contains("-c:a:1 ac3"));
    assert!(joined.contains("-b:a:1 640k"));
    assert!(joined.contains("-ac:a:1 6"));
    assert!(joined.contains("-disposition:a:1 default"));

    let tools = ToolAvailability::detect();
    let outcome = execute_plan(&plan, &tools, &RemuxOptions::default(), None, None, None);
    assert!(
        outcome.succeeded,
        "remux failed: {:?}\nlog: {}",
        outcome.error, outcome.log
    );

    let after = inspect_media_file(&source, false).expect("inspect remuxed mkv");
    assert_eq!(after.audio_tracks.len(), 2);
    assert_eq!(after.audio_tracks[0].codec, "dts");
    assert_eq!(after.audio_tracks[0].channels, Some(6));
    assert_eq!(after.audio_tracks[0].language, "eng");
    assert!(!after.audio_tracks[0].flags.default);
    assert_eq!(after.audio_tracks[1].codec, "ac3");
    assert_eq!(after.audio_tracks[1].channels, Some(6));
    assert_eq!(after.audio_tracks[1].language, "eng");
    assert_eq!(
        after.audio_tracks[1].title.as_deref(),
        Some("AC3 5.1 (compatible)")
    );
    assert!(after.audio_tracks[1].flags.default);
    assert_eq!(
        video_md5(&source),
        original_video_md5,
        "video packets must be copied unchanged"
    );

    let backup = outcome.backup_path.expect("backup path");
    assert!(backup.exists());
    assert_eq!(fs::read(&backup).expect("read backup"), original);

    // Running the same rule again plans nothing.
    let second = plan_file(&after, &rule);
    assert!(!second.has_changes);
    assert!(second.audio_to_add.is_empty());
}

#[test]
fn truehd_to_aac_keeps_stereo_and_rollback_restores_exact_bytes() {
    require_ffmpeg();
    let tmp = TempDir::new("truehd_aac");
    let source = generate_audio_mkv(tmp.path(), "truehd_movie.mkv", "truehd", 2, "spa");
    let original = fs::read(&source).expect("read original");

    let media = inspect_media_file(&source, false).expect("inspect truehd source");
    assert_eq!(media.audio_tracks[0].codec, "truehd");
    assert_eq!(media.audio_tracks[0].channels, Some(2));

    let rule = audio_rule(AudioTarget::Aac);
    let plan = plan_file(&media, &rule);
    assert_eq!(plan.audio_to_add.len(), 1);
    let conv = &plan.audio_to_add[0];
    assert_eq!(conv.target, AudioTarget::Aac);
    assert_eq!(conv.channels, 2);
    assert_eq!(conv.bitrate_kbps, 192);
    assert_eq!(conv.language, "spa");
    assert_eq!(conv.title.as_deref(), Some("AAC 2.0 (compatible)"));
    assert!(conv.default);

    let tools = ToolAvailability::detect();
    let outcome = execute_plan(&plan, &tools, &RemuxOptions::default(), None, None, None);
    assert!(
        outcome.succeeded,
        "remux failed: {:?}\nlog: {}",
        outcome.error, outcome.log
    );

    let after = inspect_media_file(&source, false).expect("inspect remuxed truehd mkv");
    assert_eq!(after.audio_tracks.len(), 2);
    assert_eq!(after.audio_tracks[0].codec, "truehd");
    assert!(!after.audio_tracks[0].flags.default);
    assert_eq!(after.audio_tracks[1].codec, "aac");
    assert_eq!(after.audio_tracks[1].channels, Some(2));
    assert_eq!(after.audio_tracks[1].language, "spa");
    assert_eq!(
        after.audio_tracks[1].title.as_deref(),
        Some("AAC 2.0 (compatible)")
    );
    assert!(after.audio_tracks[1].flags.default);

    let second = plan_file(&after, &rule);
    assert!(!second.has_changes);
    assert!(second.audio_to_add.is_empty());

    let backup = outcome.backup_path.expect("backup path");
    assert!(backup.exists());
    assert_eq!(fs::read(&backup).expect("read backup"), original);

    rollback_backup(&source, &backup).expect("rollback");
    assert_eq!(fs::read(&source).expect("read restored"), original);
    assert!(!backup.exists());
}

#[test]
fn dry_run_with_audio_conversion_writes_nothing() {
    require_ffmpeg();
    let tmp = TempDir::new("dry_run");
    let source = generate_audio_mkv(tmp.path(), "dry.mkv", "dca", 6, "eng");
    let original = fs::read(&source).expect("read original");
    let media = inspect_media_file(&source, false).expect("inspect source");
    let plan = plan_file(&media, &audio_rule(AudioTarget::Ac3));
    assert!(plan.has_changes);

    let tools = ToolAvailability::detect();
    let outcome = execute_plan(
        &plan,
        &tools,
        &RemuxOptions {
            dry_run: true,
            ..Default::default()
        },
        None,
        None,
        None,
    );
    assert!(outcome.succeeded && outcome.skipped);
    assert_eq!(fs::read(&source).expect("read after dry run"), original);
    assert!(leftover_temp_files(tmp.path()).is_empty());
    assert!(
        !tmp.path()
            .join(format!(
                "{}.bak",
                source.file_name().unwrap().to_string_lossy()
            ))
            .exists()
    );
}

#[test]
fn missing_ffmpeg_and_forced_mkvmerge_are_refused() {
    let tmp = TempDir::new("engine_refusals");
    let media = sample_media(
        ContainerKind::Mkv,
        vec![audio_track(0, "dts", Some(6), "eng", true, false)],
    );
    let plan = plan_file(&media, &audio_rule(AudioTarget::Ac3));
    assert_eq!(plan.audio_to_add.len(), 1);

    let no_ffmpeg = ToolAvailability {
        ffmpeg: tool("ffmpeg", false, None),
        ffprobe: tool("ffprobe", false, None),
        mkvmerge: tool("mkvmerge", true, Some(Path::new("/bin/false"))),
        alass: tool("alass", false, None),
    };
    let err = select_engine(&plan, &no_ffmpeg, None).expect_err("ffmpeg is required");
    assert!(err.to_ascii_lowercase().contains("ffmpeg"), "{err}");

    let with_both = ToolAvailability {
        ffmpeg: tool("ffmpeg", true, Some(Path::new("/bin/false"))),
        ffprobe: tool("ffprobe", false, None),
        mkvmerge: tool("mkvmerge", true, Some(Path::new("/bin/false"))),
        alass: tool("alass", false, None),
    };
    assert_eq!(
        select_engine(&plan, &with_both, None).expect("auto selects ffmpeg"),
        RemuxEngine::Ffmpeg
    );
    let err = select_engine(&plan, &with_both, Some(RemuxEngine::Mkvmerge))
        .expect_err("mkvmerge cannot encode the added track");
    assert!(err.contains("mkvmerge"), "{err}");

    // mkvmerge args never silently drop the conversion.
    let mkv_args = build_mkvmerge_args(&plan, tmp.path().join("out.mkv").as_path());
    assert!(
        mkv_args.iter().any(|a| a.contains("requires-ffmpeg")),
        "unexpected mkvmerge args: {mkv_args:?}"
    );
}

#[test]
fn conversion_respects_channels_bitrates_and_codec_variants() {
    // AC3 never goes above 6 channels, even with an 8-channel source.
    let dts8 = sample_media(
        ContainerKind::Mkv,
        vec![audio_track(0, "dts", Some(8), "eng", true, false)],
    );
    let plan = plan_file(&dts8, &audio_rule(AudioTarget::Ac3));
    let conv = &plan.audio_to_add[0];
    assert_eq!((conv.channels, conv.bitrate_kbps), (6, 640));
    assert!(conv.default);
    assert!(!plan.audio_ops[0].new_default);

    let rule = BatchRule {
        add_compatible_audio: Some(AudioTarget::Ac3),
        compatible_audio_max_channels: Some(2),
        ..Default::default()
    };
    let plan = plan_file(&dts8, &rule);
    let conv = &plan.audio_to_add[0];
    assert_eq!((conv.channels, conv.bitrate_kbps), (2, 192));
    assert_eq!(conv.title.as_deref(), Some("AC3 2.0 (compatible)"));

    // AAC: 192 up to stereo, 384 up to 6 channels, 512 above.
    let truehd8 = sample_media(
        ContainerKind::Mkv,
        vec![audio_track(0, "truehd", Some(8), "eng", true, false)],
    );
    let plan = plan_file(&truehd8, &audio_rule(AudioTarget::Aac));
    let conv = &plan.audio_to_add[0];
    assert_eq!((conv.channels, conv.bitrate_kbps), (6, 384));

    let rule = BatchRule {
        add_compatible_audio: Some(AudioTarget::Aac),
        compatible_audio_max_channels: Some(8),
        ..Default::default()
    };
    let plan = plan_file(&truehd8, &rule);
    let conv = &plan.audio_to_add[0];
    assert_eq!((conv.channels, conv.bitrate_kbps), (8, 512));

    let truehd_unknown = sample_media(
        ContainerKind::Mkv,
        vec![audio_track(0, "truehd", None, "eng", true, false)],
    );
    let plan = plan_file(&truehd_unknown, &audio_rule(AudioTarget::Aac));
    let conv = &plan.audio_to_add[0];
    assert_eq!((conv.channels, conv.bitrate_kbps), (2, 192));

    // MLP and DTS variants are recognized as convertible sources.
    let mlp = sample_media(
        ContainerKind::Mkv,
        vec![audio_track(0, "mlp", Some(6), "eng", true, false)],
    );
    assert_eq!(
        plan_file(&mlp, &audio_rule(AudioTarget::Aac))
            .audio_to_add
            .len(),
        1
    );

    let dts_variant = sample_media(
        ContainerKind::Mkv,
        vec![audio_track(0, "dts_hd_ma", Some(6), "eng", true, false)],
    );
    assert_eq!(
        plan_file(&dts_variant, &audio_rule(AudioTarget::Ac3))
            .audio_to_add
            .len(),
        1
    );

    // make_default = false leaves the existing default flags alone.
    let mut plan = plan_file(&dts8, &BatchRule::default());
    add_audio_conversion(&mut plan, &dts8, 0, AudioTarget::Ac3, 6, false).expect("add conversion");
    assert!(!plan.audio_to_add[0].default);
    assert!(plan.audio_ops[0].new_default);
}

#[test]
fn existing_compatible_track_in_same_language_prevents_duplicate() {
    // Already has a non-commentary AC3 in English within the channel limit.
    let media = sample_media(
        ContainerKind::Mkv,
        vec![
            audio_track(0, "dts", Some(6), "eng", true, false),
            audio_track(1, "ac3", Some(6), "eng", false, false),
        ],
    );
    let plan = plan_file(&media, &audio_rule(AudioTarget::Ac3));
    assert!(plan.audio_to_add.is_empty());
    assert!(!plan.has_changes);

    // EAC3 and AAC also satisfy compatibility.
    for codec in ["eac3", "aac"] {
        let media = sample_media(
            ContainerKind::Mkv,
            vec![
                audio_track(0, "truehd", Some(8), "eng", true, false),
                audio_track(1, codec, Some(2), "eng", false, false),
            ],
        );
        assert!(
            plan_file(&media, &audio_rule(AudioTarget::Aac))
                .audio_to_add
                .is_empty()
        );
    }

    // Commentary, another language, or too many channels do not count.
    let commentary = sample_media(
        ContainerKind::Mkv,
        vec![
            audio_track(0, "dts", Some(6), "eng", true, false),
            audio_track(1, "ac3", Some(6), "eng", false, true),
        ],
    );
    assert_eq!(
        plan_file(&commentary, &audio_rule(AudioTarget::Ac3))
            .audio_to_add
            .len(),
        1
    );

    let other_lang = sample_media(
        ContainerKind::Mkv,
        vec![
            audio_track(0, "dts", Some(6), "eng", true, false),
            audio_track(1, "ac3", Some(6), "fra", false, false),
        ],
    );
    assert_eq!(
        plan_file(&other_lang, &audio_rule(AudioTarget::Ac3))
            .audio_to_add
            .len(),
        1
    );

    let too_many_channels = sample_media(
        ContainerKind::Mkv,
        vec![
            audio_track(0, "dts", Some(6), "eng", true, false),
            audio_track(1, "ac3", Some(8), "eng", false, false),
        ],
    );
    let rule = BatchRule {
        add_compatible_audio: Some(AudioTarget::Ac3),
        compatible_audio_max_channels: Some(6),
        ..Default::default()
    };
    assert_eq!(plan_file(&too_many_channels, &rule).audio_to_add.len(), 1);
}

#[test]
fn dropped_or_missing_source_track_is_rejected() {
    let media = sample_media(
        ContainerKind::Mkv,
        vec![
            audio_track(0, "dts", Some(6), "eng", true, false),
            audio_track(1, "dts", Some(6), "spa", false, false),
        ],
    );
    let rule = BatchRule {
        remove_audio_languages: vec!["spa".into()],
        ..Default::default()
    };
    let mut plan = plan_file(&media, &rule);
    assert!(plan.has_changes, "dropping the sphere track is a change");
    let changes_before = plan.diff_lines.len();
    let err = add_audio_conversion(&mut plan, &media, 1, AudioTarget::Ac3, 6, true)
        .expect_err("dropped source must fail");
    assert!(err.to_ascii_lowercase().contains("audio"), "{err}");
    assert!(plan.audio_to_add.is_empty());
    assert_eq!(plan.diff_lines.len(), changes_before);

    let err = add_audio_conversion(&mut plan, &media, 99, AudioTarget::Ac3, 6, true)
        .expect_err("missing source must fail");
    assert!(err.to_ascii_lowercase().contains("audio"), "{err}");
    assert!(plan.audio_to_add.is_empty());
    assert_eq!(plan.diff_lines.len(), changes_before);
}

#[cfg(unix)]
#[test]
fn ffmpeg_failure_midway_leaves_original_and_no_temp() {
    require_ffmpeg();
    let tmp = TempDir::new("ffmpeg_fail");
    let source = generate_audio_mkv(tmp.path(), "fail.mkv", "dca", 6, "eng");
    let original = fs::read(&source).expect("read original");
    let media = inspect_media_file(&source, false).expect("inspect source");
    let plan = plan_file(&media, &audio_rule(AudioTarget::Ac3));
    assert!(plan.has_changes);

    let tools = fake_tool(
        tmp.path(),
        "for last; do :; done\nprintf 'partial' > \"$last\"\nexit 1",
    );
    let outcome = execute_plan(
        &plan,
        &tools,
        &RemuxOptions {
            keep_backup: true,
            dry_run: false,
            force_engine: Some(RemuxEngine::Ffmpeg),
        },
        None,
        None,
        None,
    );
    assert!(!outcome.succeeded);
    assert_eq!(fs::read(&source).expect("read after failure"), original);
    assert!(leftover_temp_files(tmp.path()).is_empty());
    assert!(
        !tmp.path()
            .join(format!(
                "{}.bak",
                source.file_name().unwrap().to_string_lossy()
            ))
            .exists()
    );
}

#[cfg(unix)]
#[test]
fn validator_rejects_missing_or_mismatched_added_track() {
    require_ffmpeg();
    let tmp = TempDir::new("validation");
    let source = generate_audio_mkv(tmp.path(), "source.mkv", "dca", 6, "eng");
    let original = fs::read(&source).expect("read original");
    let media = inspect_media_file(&source, false).expect("inspect source");
    let plan = plan_file(&media, &audio_rule(AudioTarget::Ac3));
    assert!(plan.has_changes);

    // Output lacking the new track: fake ffmpeg just copies the source.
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
            force_engine: Some(RemuxEngine::Ffmpeg),
        },
        None,
        None,
        None,
    );
    assert!(
        !outcome.succeeded,
        "missing added track must fail validation"
    );
    let err = outcome.error.unwrap_or_default().to_ascii_lowercase();
    assert!(err.contains("audio"), "{err}");
    assert_eq!(fs::read(&source).expect("read original"), original);
    assert!(leftover_temp_files(tmp.path()).is_empty());

    // Output with the added track but wrong channel count must also be rejected.
    let wrong = tmp.path().join("wrong_channels.mkv");
    let wrong_s = wrong.to_string_lossy().into_owned();
    let source_s = source.to_string_lossy().into_owned();
    run_ffmpeg(&[
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-i",
        &source_s,
        "-map",
        "0:v:0",
        "-map",
        "0:a:0",
        "-map",
        "0:a:0",
        "-c",
        "copy",
        "-c:a:1",
        "ac3",
        "-b:a:1",
        "192k",
        "-ac:a:1",
        "2",
        "-disposition:a:0",
        "0",
        "-metadata:s:a:0",
        "language=eng",
        "-disposition:a:1",
        "default",
        "-metadata:s:a:1",
        "language=eng",
        &wrong_s,
    ]);
    let script_body = format!("for last; do :; done\ncp {} \"$last\"", shell_quote(&wrong));
    let tools = fake_tool(tmp.path(), &script_body);
    let outcome = execute_plan(
        &plan,
        &tools,
        &RemuxOptions {
            keep_backup: true,
            dry_run: false,
            force_engine: Some(RemuxEngine::Ffmpeg),
        },
        None,
        None,
        None,
    );
    assert!(!outcome.succeeded, "wrong channels must fail validation");
    let err = outcome.error.unwrap_or_default().to_ascii_lowercase();
    assert!(err.contains("audio"), "{err}");
    assert_eq!(fs::read(&source).expect("read original"), original);
    assert!(leftover_temp_files(tmp.path()).is_empty());
}

#[cfg(unix)]
#[test]
fn cancellation_leaves_original_and_no_temp() {
    require_ffmpeg();
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::thread;
    use std::time::Duration;

    let tmp = TempDir::new("cancel");
    let source = generate_audio_mkv(tmp.path(), "cancel.mkv", "dca", 6, "eng");
    let original = fs::read(&source).expect("read original");
    let media = inspect_media_file(&source, false).expect("inspect source");
    let plan = plan_file(&media, &audio_rule(AudioTarget::Ac3));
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
    let outcome = execute_plan(
        &plan,
        &tools,
        &RemuxOptions {
            keep_backup: true,
            dry_run: false,
            force_engine: Some(RemuxEngine::Ffmpeg),
        },
        None,
        Some(cancel.as_ref()),
        None,
    );
    trigger.join().unwrap();
    assert!(outcome.cancelled);
    assert!(!outcome.succeeded);
    assert_eq!(fs::read(&source).expect("read after cancel"), original);
    assert!(leftover_temp_files(tmp.path()).is_empty());
}

#[test]
fn source_changed_after_planning_is_refused() {
    require_ffmpeg();
    let tmp = TempDir::new("stale");
    let source = generate_audio_mkv(tmp.path(), "stale.mkv", "dca", 6, "eng");
    let media = inspect_media_file(&source, false).expect("inspect source");
    let plan = plan_file(&media, &audio_rule(AudioTarget::Ac3));
    assert!(plan.has_changes);

    let mut changed = fs::read(&source).expect("read original");
    changed.extend_from_slice(b"changed-after-plan");
    fs::write(&source, &changed).expect("write changed source");

    let tools = ToolAvailability::detect();
    let outcome = execute_plan(&plan, &tools, &RemuxOptions::default(), None, None, None);
    assert!(!outcome.succeeded, "stale plan must be refused");
    assert_eq!(fs::read(&source).expect("read source"), changed);
    assert!(leftover_temp_files(tmp.path()).is_empty());
}

#[test]
fn webm_is_refused_without_touching_the_file() {
    require_ffmpeg();
    let tmp = TempDir::new("webm");
    let source = generate_webm(tmp.path(), "movie.webm");
    let original = fs::read(&source).expect("read original");
    let media = inspect_media_file(&source, false).expect("inspect webm");

    let rule = BatchRule {
        add_compatible_audio: Some(AudioTarget::Ac3),
        ..Default::default()
    };
    let mut plan = plan_file(&media, &rule);
    assert!(plan.audio_to_add.is_empty());
    let err = add_audio_conversion(&mut plan, &media, 0, AudioTarget::Ac3, 6, true)
        .expect_err("WebM must reject AAC/AC3");
    assert!(err.contains("WebM"), "{err}");
    assert!(plan.audio_to_add.is_empty());

    // Even a manually built plan with a conversion must be refused before running.
    let mut forced_plan = plan_file(&media, &BatchRule::default());
    forced_plan.audio_to_add.push(PlannedAudioConversion {
        source_stream_index: 0,
        source_codec: "opus".into(),
        target: AudioTarget::Ac3,
        channels: 6,
        bitrate_kbps: 640,
        language: "eng".into(),
        title: Some("AC3 5.1 (compatible)".into()),
        default: true,
    });
    forced_plan.has_changes = true;
    let tools = ToolAvailability::detect();
    let outcome = execute_plan(
        &forced_plan,
        &tools,
        &RemuxOptions::default(),
        None,
        None,
        None,
    );
    assert!(!outcome.succeeded);
    assert_eq!(fs::read(&source).expect("read after refusal"), original);
    assert!(leftover_temp_files(tmp.path()).is_empty());
}
