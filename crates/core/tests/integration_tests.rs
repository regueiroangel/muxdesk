use muxdesk_core::{
    AudioTrack, BatchRule, ChromaFormat, ClipPreset, ClipRequest, CompatStatus, ContainerKind,
    DiffKind, JellyfinConfig, MediaFile, MetadataCache, ParserSource, RemuxOptions, ScanOptions,
    SubtitleFormat, SubtitleTrack, ToolAvailability, TrackFlags, VideoTrack, builtin_profiles,
    evaluate_directplay, execute_batch_plans, execute_plan, export_clip, extract_internal_subtitle,
    extract_preview_frame, extract_waveform, find_profile, inspect_media_file,
    load_cached_waveform, load_profile_from_file, match_external_subtitles, parse_subtitle_file,
    plan_file, propose_auto_align, rollback_backup, save_cached_waveform, scan_directory,
    shift_internal_subtitle_lossless, shift_srt_file, shift_subtitle_file, trigger_library_refresh,
};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("muxdesk_test_{label}_{pid}_{id}"));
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

fn write_sample_srt(path: &Path, text: &str) {
    let srt = format!("1\n00:00:00,100 --> 00:00:00,900\n{text}\n");
    fs::write(path, srt).expect("write srt");
}

/// Generate a tiny real MKV with 1 H.264 video track, 4 audio tracks (jpn, eng, fra, und),
/// and 2 internal SRT subtitle tracks (eng, fra).
fn generate_synthetic_multi_track_mkv(dir: &Path, file_name: &str) -> PathBuf {
    let sub_eng = dir.join("_gen_eng.srt");
    let sub_fra = dir.join("_gen_fra.srt");
    write_sample_srt(&sub_eng, "Hello world");
    write_sample_srt(&sub_fra, "Bonjour le monde");

    let out_path = dir.join(file_name);
    let out_str = out_path.to_string_lossy().into_owned();
    let sub_eng_s = sub_eng.to_string_lossy().into_owned();
    let sub_fra_s = sub_fra.to_string_lossy().into_owned();

    run_ffmpeg(&[
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "color=c=blue:s=320x240:d=1:r=24",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:duration=1",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=520:duration=1",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=600:duration=1",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=680:duration=1",
        "-i",
        &sub_eng_s,
        "-i",
        &sub_fra_s,
        "-map",
        "0:v:0",
        "-map",
        "1:a:0",
        "-map",
        "2:a:0",
        "-map",
        "3:a:0",
        "-map",
        "4:a:0",
        "-map",
        "5:s:0",
        "-map",
        "6:s:0",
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
        "-c:s",
        "srt",
        "-metadata:s:a:0",
        "language=jpn",
        "-metadata:s:a:0",
        "title=Japanese",
        "-metadata:s:a:1",
        "language=eng",
        "-metadata:s:a:2",
        "language=fra",
        "-metadata:s:a:3",
        "language=und",
        "-disposition:a:0",
        "0",
        "-disposition:a:1",
        "default",
        "-disposition:a:2",
        "0",
        "-disposition:a:3",
        "0",
        "-metadata:s:s:0",
        "language=eng",
        "-metadata:s:s:1",
        "language=fra",
        "-disposition:s:0",
        "default",
        "-disposition:s:1",
        "0",
        &out_str,
    ]);

    let _ = fs::remove_file(&sub_eng);
    let _ = fs::remove_file(&sub_fra);
    out_path
}

fn generate_synthetic_mp4(dir: &Path, file_name: &str) -> PathBuf {
    let out_path = dir.join(file_name);
    let out_str = out_path.to_string_lossy().into_owned();
    run_ffmpeg(&[
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "color=c=green:s=320x240:d=1:r=24",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:duration=1",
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
        "language=spa",
        &out_str,
    ]);
    out_path
}

#[test]
fn test_native_header_scanning_and_cache() {
    require_ffmpeg();
    let tmp = TempDir::new("scan_cache");
    let mkv_path = generate_synthetic_multi_track_mkv(tmp.path(), "Anime.S01E01.mkv");
    let mp4_path = generate_synthetic_mp4(tmp.path(), "Clip.mp4");

    // Verify pure-Rust native parsing with ffprobe fallback DISABLED
    let mkv = inspect_media_file(&mkv_path, false).expect("native EBML parse");
    assert_eq!(mkv.parser_source, ParserSource::NativeEbml);
    assert_eq!(mkv.container, ContainerKind::Mkv);
    assert_eq!(mkv.video_tracks.len(), 1);
    assert_eq!(mkv.video_tracks[0].codec, "h264");
    assert_eq!(mkv.video_tracks[0].width, Some(320));
    assert_eq!(mkv.video_tracks[0].height, Some(240));
    assert_eq!(mkv.audio_tracks.len(), 4);
    let audio_langs: Vec<_> = mkv
        .audio_tracks
        .iter()
        .map(|a| a.language.as_str())
        .collect();
    assert_eq!(audio_langs, vec!["jpn", "eng", "fra", "und"]);
    assert_eq!(mkv.subtitle_tracks.len(), 2);
    assert_eq!(mkv.subtitle_tracks[0].language, "eng");
    assert_eq!(mkv.subtitle_tracks[1].language, "fra");
    assert!(mkv.duration_ms.unwrap_or(0) >= 800);

    let mp4 = inspect_media_file(&mp4_path, false).expect("native MP4 parse");
    assert_eq!(mp4.parser_source, ParserSource::NativeMp4);
    assert_eq!(mp4.container, ContainerKind::Mp4);
    assert_eq!(mp4.video_tracks.len(), 1);
    assert_eq!(mp4.video_tracks[0].codec, "h264");
    assert_eq!(mp4.video_tracks[0].width, Some(320));
    assert_eq!(mp4.audio_tracks.len(), 1);
    assert_eq!(mp4.audio_tracks[0].codec, "aac");
    assert_eq!(mp4.audio_tracks[0].language, "spa");

    // Scan directory twice with the metadata cache
    let cache = MetadataCache::open_in_memory().expect("in-memory cache");
    let opts = ScanOptions {
        recursive: true,
        use_cache: true,
        allow_ffprobe_fallback: false,
        ..Default::default()
    };

    let first = scan_directory(tmp.path(), &opts, Some(&cache), None, None);
    assert_eq!(first.files.len(), 2);
    assert_eq!(first.cache_hits, 0);

    let second = scan_directory(tmp.path(), &opts, Some(&cache), None, None);
    assert_eq!(second.files.len(), 2);
    assert_eq!(second.cache_hits, 2);
    assert!(
        second
            .files
            .iter()
            .all(|f| f.parser_source == ParserSource::Cached)
    );
}

#[test]
fn test_directplay_xray_profiles() {
    muxdesk_core::i18n::set_lang(muxdesk_core::i18n::Lang::Es);
    let profiles = builtin_profiles();
    let chrome = find_profile(&profiles, "chrome_web").expect("chrome profile");
    let tv = find_profile(&profiles, "generic_tv").expect("tv profile");
    let vaapi = find_profile(&profiles, "vaapi_modest").expect("vaapi profile");

    // Case 1: Clean MP4 H.264 8-bit + AAC 2.0 => DirectPlay on Chrome Web
    let clean_mp4 = MediaFile {
        path: PathBuf::from("/media/clean.mp4"),
        file_name: "clean.mp4".into(),
        size_bytes: 1_000_000,
        mtime_secs: 1,
        container: ContainerKind::Mp4,
        duration_ms: Some(60_000),
        title: None,
        video_tracks: vec![VideoTrack {
            track_index: 0,
            stream_index: 0,
            track_number: 1,
            codec: "h264".into(),
            codec_raw: "avc1".into(),
            width: Some(1920),
            height: Some(1080),
            bit_depth: Some(8),
            chroma: Some(ChromaFormat::Yuv420),
            hdr: false,
            fps: Some(24.0),
            language: "und".into(),
            title: None,
            flags: TrackFlags::default(),
        }],
        audio_tracks: vec![AudioTrack {
            track_index: 1,
            stream_index: 0,
            track_number: 2,
            codec: "aac".into(),
            codec_raw: "mp4a".into(),
            channels: Some(2),
            sample_rate: Some(48000),
            bit_depth: None,
            language: "spa".into(),
            title: None,
            flags: TrackFlags {
                default: true,
                ..Default::default()
            },
        }],
        subtitle_tracks: vec![],
        attachments: vec![],
        external_subtitles: vec![],
        chapter_count: None,
        attachment_count: None,
        parser_source: ParserSource::NativeMp4,
        parse_warning: None,
    };
    let rep_clean = evaluate_directplay(&clean_mp4, &chrome);
    assert_eq!(rep_clean.status, CompatStatus::DirectPlay);
    assert!(rep_clean.reasons.is_empty());

    // Case 2: HEVC 10-bit + TrueHD 7.1 + PGS bitmap sub => Transcode on VAAPI & TV
    let heavy_mkv = MediaFile {
        path: PathBuf::from("/media/remux.mkv"),
        file_name: "remux.mkv".into(),
        size_bytes: 20_000_000_000,
        mtime_secs: 2,
        container: ContainerKind::Mkv,
        duration_ms: Some(7_200_000),
        title: None,
        video_tracks: vec![VideoTrack {
            track_index: 0,
            stream_index: 0,
            track_number: 1,
            codec: "hevc".into(),
            codec_raw: "V_MPEGH/ISO/HEVC".into(),
            width: Some(3840),
            height: Some(2160),
            bit_depth: Some(10),
            chroma: Some(ChromaFormat::Yuv420),
            hdr: true,
            fps: Some(23.976),
            language: "eng".into(),
            title: None,
            flags: TrackFlags::default(),
        }],
        audio_tracks: vec![AudioTrack {
            track_index: 1,
            stream_index: 0,
            track_number: 2,
            codec: "truehd".into(),
            codec_raw: "A_TRUEHD".into(),
            channels: Some(8),
            sample_rate: Some(48000),
            bit_depth: Some(24),
            language: "eng".into(),
            title: None,
            flags: TrackFlags {
                default: true,
                ..Default::default()
            },
        }],
        subtitle_tracks: vec![SubtitleTrack {
            track_index: 2,
            stream_index: 0,
            track_number: 3,
            codec: "pgs".into(),
            codec_raw: "S_HDMV/PGS".into(),
            is_bitmap: true,
            language: "spa".into(),
            title: None,
            flags: TrackFlags {
                default: true,
                ..Default::default()
            },
        }],
        attachments: vec![],
        external_subtitles: vec![],
        chapter_count: None,
        attachment_count: None,
        parser_source: ParserSource::NativeEbml,
        parse_warning: None,
    };

    let rep_vaapi = evaluate_directplay(&heavy_mkv, &vaapi);
    assert_eq!(rep_vaapi.status, CompatStatus::Transcode);
    assert!(
        rep_vaapi
            .reasons
            .iter()
            .any(|r| r.message.contains("HEVC") && r.message.contains("10 bits"))
    );
    assert!(
        rep_vaapi
            .reasons
            .iter()
            .any(|r| r.message.contains("TRUEHD") && r.message.contains("7.1"))
    );
    assert!(
        rep_vaapi
            .reasons
            .iter()
            .any(|r| r.message.contains("PGS") && r.message.contains("de imagen"))
    );

    // On Generic TV, HEVC 10-bit is OK, TrueHD 7.1 triggers downmix, and PGS still triggers burn-in Transcode
    let rep_tv = evaluate_directplay(&heavy_mkv, &tv);
    assert_eq!(rep_tv.status, CompatStatus::Transcode);
    assert!(rep_tv.reasons.iter().any(|r| r.message.contains("PGS")));
    assert!(rep_tv.reasons.iter().any(|r| r.message.contains("TRUEHD")));

    // Load custom example profile TOML and example batch rule TOML from repo
    let example_path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../profiles/example-custom.toml");
    let custom = load_profile_from_file(&example_path).expect("load example TOML profile");
    assert_eq!(custom.id, "homelab_h264_vaapi");

    let example_rule_path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../rules/anime-es-gl.toml");
    let loaded_rule =
        BatchRule::load_from_file(&example_rule_path).expect("load example TOML rule");
    assert!(loaded_rule.attach_external_subtitles);
    assert_eq!(
        loaded_rule.remap_languages.get("und").map(String::as_str),
        Some("glg")
    );
}

#[test]
fn test_episode_and_external_subtitle_matching() {
    let tmp = TempDir::new("matcher");
    let subs_dir = tmp.path().join("Subs");
    fs::create_dir_all(&subs_dir).expect("create Subs dir");

    let video = tmp.path().join("Frieren - S01E03 [1080p].mkv");
    let sub_exact = tmp.path().join("Frieren - S01E03 [1080p].gl.srt");
    let sub_ep = subs_dir.join("Frieren_1x03_spa.forced.ass");
    let sub_other_ep = tmp.path().join("Frieren - S01E04.spa.srt");

    fs::write(&video, b"").unwrap();
    fs::write(&sub_exact, b"").unwrap();
    fs::write(&sub_ep, b"").unwrap();
    fs::write(&sub_other_ep, b"").unwrap();

    let matched =
        match_external_subtitles(&video, &[sub_exact.clone(), sub_ep.clone(), sub_other_ep]);
    assert_eq!(matched.len(), 2);

    let gl = matched
        .iter()
        .find(|s| s.path == sub_exact)
        .expect("gl sub");
    assert_eq!(gl.detected_language, "glg");
    assert!(!gl.forced);

    let es = matched.iter().find(|s| s.path == sub_ep).expect("es sub");
    assert_eq!(es.detected_language, "spa");
    assert!(es.forced);
    assert!(es.match_reason.contains("S01E03"));
}

#[test]
fn test_dry_run_real_lossless_remux_and_rollback() {
    muxdesk_core::i18n::set_lang(muxdesk_core::i18n::Lang::Es);
    require_ffmpeg();
    let tmp = TempDir::new("remux");
    let mkv_path = generate_synthetic_multi_track_mkv(tmp.path(), "Series.S01E01.mkv");
    let ext_srt = tmp.path().join("Series.S01E01.spa.srt");
    write_sample_srt(&ext_srt, "Hola desde subtítulo externo");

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
    let media = &scan.files[0];
    assert_eq!(media.external_subtitles.len(), 1);

    // Rule matching user specification:
    // Keep jpn, spa, glg; drop rest; remap und -> glg; mark jpn default audio & spa default sub; attach external .srt
    let rule = BatchRule {
        name: "Test Anime Rule".into(),
        description: String::new(),
        keep_audio_languages: vec!["jpn".into(), "spa".into(), "glg".into()],
        keep_subtitle_languages: vec!["spa".into(), "glg".into()],
        remove_audio_languages: vec![],
        remove_subtitle_languages: vec![],
        drop_unmatched_audio: true,
        drop_unmatched_subtitles: true,
        drop_bitmap_subtitles: false,
        allow_drop_all_audio: false,
        remap_languages: BTreeMap::from([("und".into(), "glg".into())]),
        preferred_audio_order: vec!["jpn".into(), "spa".into(), "glg".into()],
        preferred_subtitle_order: vec!["spa".into(), "glg".into()],
        default_audio_language: Some("jpn".into()),
        default_subtitle_language: Some("spa".into()),
        forced_subtitle_language: None,
        clear_other_defaults: true,
        audio_titles: BTreeMap::from([("glg".into(), "Galego".into())]),
        subtitle_titles: BTreeMap::from([("spa".into(), "Español".into())]),
        attach_external_subtitles: true,
        external_subtitle_default_language: "spa".into(),
        keep_backup: true,
        add_compatible_audio: None,
        compatible_audio_max_channels: None,
    };

    // 1. Verify DRY-RUN diff
    let plan = plan_file(media, &rule);
    assert!(plan.has_changes);
    assert!(
        plan.diff_lines
            .iter()
            .any(|d| d.kind == DiffKind::Remove && d.text.contains("Inglés"))
    );
    assert!(
        plan.diff_lines
            .iter()
            .any(|d| d.kind == DiffKind::Remove && d.text.contains("Francés"))
    );
    assert!(
        plan.diff_lines
            .iter()
            .any(|d| d.kind == DiffKind::Modify && d.text.contains("Sin idioma → Gallego"))
    );
    assert!(
        plan.diff_lines
            .iter()
            .any(|d| d.kind == DiffKind::Add && d.text.contains("Series.S01E01.spa.srt"))
    );

    // 2. Execute real lossless remux
    let tools = ToolAvailability::detect();
    let outcome = execute_plan(
        &plan,
        &tools,
        &RemuxOptions {
            keep_backup: true,
            dry_run: false,
            force_engine: None,
        },
        None,
        None,
        None,
    );
    assert!(
        outcome.succeeded,
        "remux failed: {:?}\nlog: {}",
        outcome.error, outcome.log
    );
    let backup = outcome.backup_path.clone().expect("backup file created");
    assert!(backup.exists());

    // 3. Verify output file tracks using native EBML parser (zero ffprobe!)
    let after = inspect_media_file(&mkv_path, false).expect("re-parse remuxed MKV");
    assert_eq!(after.video_tracks.len(), 1);
    assert_eq!(after.video_tracks[0].codec, "h264");

    assert_eq!(after.audio_tracks.len(), 2);
    assert_eq!(after.audio_tracks[0].language, "jpn");
    assert!(after.audio_tracks[0].flags.default);
    assert_eq!(after.audio_tracks[1].language, "glg");
    assert!(!after.audio_tracks[1].flags.default);
    assert_eq!(after.audio_tracks[1].title.as_deref(), Some("Galego"));

    assert_eq!(after.subtitle_tracks.len(), 1);
    assert_eq!(after.subtitle_tracks[0].language, "spa");
    assert!(after.subtitle_tracks[0].flags.default);
    assert_eq!(after.subtitle_tracks[0].title.as_deref(), Some("Español"));

    // 4. Verify rollback restores original 4-audio file cleanly
    rollback_backup(&mkv_path, &backup).expect("rollback succeeds");
    assert!(!backup.exists());
    let restored = inspect_media_file(&mkv_path, false).expect("re-parse restored MKV");
    assert_eq!(restored.audio_tracks.len(), 4);
    assert_eq!(restored.subtitle_tracks.len(), 2);
}

#[test]
fn test_safe_error_handling_never_deletes_original() {
    require_ffmpeg();
    let tmp = TempDir::new("safe_err");
    let mkv_path = generate_synthetic_multi_track_mkv(tmp.path(), "Protected.mkv");
    let original_bytes = fs::read(&mkv_path).expect("read original");

    let mut media = inspect_media_file(&mkv_path, false).expect("parse original");
    // Inject a bogus missing external subtitle so ffmpeg MUST fail!
    media
        .external_subtitles
        .push(muxdesk_core::ExternalSubtitle {
            path: tmp.path().join("does_not_exist.srt"),
            file_name: "does_not_exist.srt".into(),
            format: "srt".into(),
            detected_language: "spa".into(),
            forced: false,
            match_reason: "injected".into(),
        });

    let rule = BatchRule {
        attach_external_subtitles: true,
        drop_unmatched_audio: false,
        drop_unmatched_subtitles: false,
        remap_languages: BTreeMap::new(),
        keep_audio_languages: vec![],
        keep_subtitle_languages: vec![],
        ..Default::default()
    };
    let plan = plan_file(&media, &rule);
    assert!(plan.has_changes);

    let tools = ToolAvailability::detect();
    let outcome = execute_plan(&plan, &tools, &RemuxOptions::default(), None, None, None);

    assert!(
        !outcome.succeeded,
        "expected remux to fail on missing external sub"
    );
    assert!(outcome.error.is_some());
    assert!(mkv_path.exists(), "original file MUST still exist!");
    assert_eq!(
        fs::read(&mkv_path).expect("read after failure"),
        original_bytes,
        "original file bytes MUST be completely untouched"
    );

    // Ensure no stray .muxdesk.tmp files remain in directory
    let leftover_temps: Vec<_> = fs::read_dir(tmp.path())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".muxdesk.tmp"))
        .collect();
    assert!(
        leftover_temps.is_empty(),
        "temp file must be cleaned up on failure"
    );
}

#[test]
fn test_srt_manual_sync_offset() {
    let tmp = TempDir::new("sync_srt");
    let src = tmp.path().join("test.srt");
    let dst = tmp.path().join("test_shifted.srt");
    fs::write(
        &src,
        "1\n00:00:01,500 --> 00:00:03,000\nPrimera línea\n\n2\n00:00:05,000 --> 00:00:06,250\nSegunda línea\n",
    )
    .unwrap();

    let res = shift_srt_file(&src, &dst, 1250).expect("shift +1250ms");
    assert_eq!(res.shifted_cues, 2);
    let content = fs::read_to_string(&dst).unwrap();
    assert!(content.contains("00:00:02,750 --> 00:00:04,250"));
    assert!(content.contains("00:00:06,250 --> 00:00:07,500"));
}

/// Generate a 3-second MKV with a silence -> tone (1s..2s) -> silence audio pattern.
fn generate_silence_tone_silence_mkv(dir: &Path, file_name: &str) -> PathBuf {
    let out_path = dir.join(file_name);
    let out_str = out_path.to_string_lossy().into_owned();
    run_ffmpeg(&[
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "aevalsrc='if(between(t,1.0,2.0),0.5*sin(2*PI*440*t),0)':s=48000:d=3",
        "-f",
        "lavfi",
        "-i",
        "color=c=blue:s=160x120:d=3:r=24",
        "-map",
        "1:v:0",
        "-map",
        "0:a:0",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
        "-shortest",
        &out_str,
    ]);
    out_path
}

/// Generate a 6-second MKV whose audio has speech-like bursts at 2.0..3.5s and 4.2..5.2s.
fn generate_burst_audio_mkv(dir: &Path, file_name: &str) -> PathBuf {
    let out_path = dir.join(file_name);
    let out_str = out_path.to_string_lossy().into_owned();
    run_ffmpeg(&[
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "aevalsrc='if(between(t,2.0,3.5)+between(t,4.2,5.2),0.5*sin(2*PI*440*t),0)':s=48000:d=6",
        "-f",
        "lavfi",
        "-i",
        "color=c=blue:s=160x120:d=6:r=24",
        "-map",
        "1:v:0",
        "-map",
        "0:a:0",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
        "-shortest",
        &out_str,
    ]);
    out_path
}

/// Generate a 3-second H.264/AAC MP4 (320x240) suitable for preview/clip tests.
fn generate_three_second_mp4(dir: &Path, file_name: &str) -> PathBuf {
    let out_path = dir.join(file_name);
    let out_str = out_path.to_string_lossy().into_owned();
    run_ffmpeg(&[
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=320x240:rate=24:duration=3",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:duration=3",
        "-map",
        "0:v:0",
        "-map",
        "1:a:0",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
        "-ac",
        "2",
        "-shortest",
        &out_str,
    ]);
    out_path
}

/// Generate a 2-second MKV with one H.264 video, one AAC audio and one internal SRT subtitle.
fn generate_internal_subtitle_mkv(dir: &Path, file_name: &str) -> PathBuf {
    let sub_path = dir.join("_internal.srt");
    fs::write(
        &sub_path,
        "1\n00:00:00,200 --> 00:00:01,000\nHello internal\n",
    )
    .expect("write internal srt");
    let out_path = dir.join(file_name);
    let out_str = out_path.to_string_lossy().into_owned();
    let sub_str = sub_path.to_string_lossy().into_owned();
    run_ffmpeg(&[
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "color=c=green:s=160x120:d=2:r=24",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:duration=2",
        "-i",
        &sub_str,
        "-map",
        "0:v:0",
        "-map",
        "1:a:0",
        "-map",
        "2:s:0",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
        "-c:s",
        "srt",
        &out_str,
    ]);
    let _ = fs::remove_file(&sub_path);
    out_path
}

/// Generate a lightweight 1-second MKV with 1 H.264 video and 2 AAC audio tracks (jpn, eng).
fn generate_small_batch_mkv(dir: &Path, file_name: &str) -> PathBuf {
    let out_path = dir.join(file_name);
    let out_str = out_path.to_string_lossy().into_owned();
    run_ffmpeg(&[
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "color=c=black:s=64x64:d=1:r=12",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:duration=1",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=660:duration=1",
        "-map",
        "0:v:0",
        "-map",
        "1:a:0",
        "-map",
        "2:a:0",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
        "-ac",
        "1",
        "-metadata:s:a:0",
        "language=jpn",
        "-metadata:s:a:1",
        "language=eng",
        "-disposition:a:0",
        "0",
        "-disposition:a:1",
        "0",
        "-shortest",
        &out_str,
    ]);
    out_path
}

#[test]
fn test_waveform_extraction_and_disk_cache() {
    require_ffmpeg();
    let tmp = TempDir::new("waveform");
    let mkv_path = generate_silence_tone_silence_mkv(tmp.path(), "tone.mkv");
    let tools = ToolAvailability::detect();

    let wave = extract_waveform(&mkv_path, 0, 25, Some(3000), &tools, None, None)
        .expect("extract waveform");
    assert_eq!(wave.sample_rate_hz, 25);
    assert_eq!(wave.audio_stream_index, 0);
    assert!(
        wave.duration_ms >= 2500,
        "duration_ms = {}",
        wave.duration_ms
    );
    assert!(!wave.peaks.is_empty(), "peaks must not be empty");
    assert!(
        wave.peaks
            .iter()
            .all(|&p| p.is_finite() && (0.0..=1.0).contains(&p)),
        "peak values out of range"
    );
    assert!(
        wave.peaks.iter().copied().fold(0.0_f32, f32::max) > 0.9,
        "normalized loudness should peak near 1.0"
    );

    let bin_ms = wave.bin_duration_ms();
    let mean_between = |from_ms: u64, to_ms: u64| -> f32 {
        let start = ((from_ms as f32 / bin_ms).floor() as usize).min(wave.peaks.len());
        let end = ((to_ms as f32 / bin_ms).ceil() as usize).min(wave.peaks.len());
        assert!(end > start, "empty bin range {from_ms}..{to_ms}ms");
        wave.peaks[start..end].iter().sum::<f32>() / (end - start) as f32
    };
    let tone_mean = mean_between(1200, 1800);
    let silence_mean = mean_between(200, 700);
    assert!(
        tone_mean > 0.3,
        "tone region mean {tone_mean} should be clearly audible"
    );
    assert!(
        silence_mean < 0.1,
        "silence region mean {silence_mean} should be near zero"
    );
    assert!(
        tone_mean > silence_mean * 5.0,
        "tone mean {tone_mean} must dominate silence mean {silence_mean}"
    );

    let cache_path = save_cached_waveform(&mkv_path, &wave).expect("save cached waveform");
    assert!(cache_path.exists(), "cache file must exist after save");
    let loaded = load_cached_waveform(&mkv_path, 0, 25).expect("load cached waveform");
    assert_eq!(loaded.duration_ms, wave.duration_ms);
    assert_eq!(loaded.sample_rate_hz, wave.sample_rate_hz);
    assert_eq!(loaded.audio_stream_index, wave.audio_stream_index);
    assert_eq!(
        loaded.peaks, wave.peaks,
        "cached waveform must roundtrip exactly"
    );

    fs::remove_file(&cache_path).expect("cleanup waveform cache entry");
}

#[test]
fn test_ass_subtitle_shift_and_builtin_auto_align() {
    require_ffmpeg();
    let tmp = TempDir::new("ass_align");
    let video = generate_burst_audio_mkv(tmp.path(), "speech.mkv");

    let srt_path = tmp.path().join("early.srt");
    fs::write(
        &srt_path,
        "1\n00:00:01,000 --> 00:00:02,500\nPrimera frase\n\n2\n00:00:03,200 --> 00:00:04,200\nSegunda frase\n",
    )
    .expect("write early srt");

    let mut tools = ToolAvailability::detect();
    // Force the deterministic pure-Rust built-in correlator regardless of host tools.
    tools.alass.available = false;
    tools.alass.path = None;

    let wave = extract_waveform(&video, 0, 25, Some(6000), &tools, None, None)
        .expect("extract burst waveform");
    let doc = parse_subtitle_file(&srt_path).expect("parse srt");
    assert_eq!(doc.format, SubtitleFormat::Srt);
    assert_eq!(doc.cues.len(), 2);

    let proposal =
        propose_auto_align(&video, &doc, &wave, 3000, &tools).expect("propose auto align");
    assert!(
        (proposal.offset_ms - 1000).abs() <= 200,
        "expected offset near +1000ms, got {}ms ({}; {})",
        proposal.offset_ms,
        proposal.method,
        proposal.notes
    );
    assert!(
        proposal.confidence > 0.2,
        "expected confidence > 0.2, got {} ({})",
        proposal.confidence,
        proposal.notes
    );

    // Real ASS file with override tags and two Dialogue lines.
    let ass_src = tmp.path().join("styled.ass");
    let ass_dst = tmp.path().join("styled_shifted.ass");
    let ass_content = concat!(
        "[Script Info]\n",
        "ScriptType: v4.00+\n",
        "PlayResX: 1920\n",
        "PlayResY: 1080\n",
        "\n",
        "[V4+ Styles]\n",
        "Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n",
        "Style: Default,Arial,48,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,2,0,2,10,10,10,1\n",
        "\n",
        "[Events]\n",
        "Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        "Dialogue: 0,0:00:01.00,0:00:02.50,Default,,0,0,0,,{\\i1}Hola{\\i0} mundo\n",
        "Dialogue: 0,0:00:03.00,0:00:04.25,Default,,0,0,0,,{\\an8}Segunda\\Nlinea\n",
    );
    fs::write(&ass_src, ass_content).expect("write ass file");

    let ass_doc = parse_subtitle_file(&ass_src).expect("parse ass");
    assert_eq!(ass_doc.format, SubtitleFormat::Ass);
    assert_eq!(ass_doc.cues.len(), 2);
    assert_eq!(ass_doc.cues[0].start_ms, 1000);
    assert_eq!(ass_doc.cues[0].end_ms, 2500);
    assert_eq!(ass_doc.cues[0].text, "Hola mundo");
    assert_eq!(ass_doc.cues[1].start_ms, 3000);
    assert_eq!(ass_doc.cues[1].end_ms, 4250);
    assert_eq!(ass_doc.cues[1].text, "Segunda\nlinea");

    let shift = shift_subtitle_file(&ass_src, &ass_dst, 500).expect("shift ass +500ms");
    assert_eq!(shift.shifted_cues, 2);
    let shifted = fs::read_to_string(&ass_dst).expect("read shifted ass");
    assert!(
        shifted
            .contains("Dialogue: 0,0:00:01.50,0:00:03.00,Default,,0,0,0,,{\\i1}Hola{\\i0} mundo"),
        "shifted ASS lost tags or timestamps:\n{shifted}"
    );
    assert!(
        shifted
            .contains("Dialogue: 0,0:00:03.50,0:00:04.75,Default,,0,0,0,,{\\an8}Segunda\\Nlinea"),
        "shifted ASS lost tags or timestamps:\n{shifted}"
    );
    assert!(shifted.contains("[Script Info]") && shifted.contains("[V4+ Styles]"));
    assert!(shifted.contains("Style: Default,Arial,48,"));
}

#[test]
fn test_internal_subtitle_extract_and_lossless_shift() {
    require_ffmpeg();
    let tmp = TempDir::new("internal_sub");
    let mkv_path = generate_internal_subtitle_mkv(tmp.path(), "embedded.mkv");
    let tools = ToolAvailability::detect();

    let before = inspect_media_file(&mkv_path, false).expect("inspect original mkv");
    assert_eq!(before.subtitle_tracks.len(), 1);
    assert_eq!(before.video_tracks[0].codec, "h264");

    let extracted =
        extract_internal_subtitle(&mkv_path, 0, &tools).expect("extract internal subtitle");
    assert_eq!(extracted.cues.len(), 1);
    let cue = &extracted.cues[0];
    assert_eq!(cue.text, "Hello internal");
    assert!(
        (cue.start_ms - 200).abs() <= 60,
        "expected start ~200ms, got {}",
        cue.start_ms
    );
    assert!(
        (cue.end_ms - 1000).abs() <= 60,
        "expected end ~1000ms, got {}",
        cue.end_ms
    );
    let orig_start = cue.start_ms;
    let orig_end = cue.end_ms;

    let outcome = shift_internal_subtitle_lossless(&mkv_path, 0, 500, true, &tools)
        .expect("lossless internal subtitle shift");
    assert!(
        outcome.shifted_cues >= 1,
        "expected at least one shifted cue, log: {}",
        outcome.log
    );

    let backup_path = PathBuf::from(format!("{}.bak", mkv_path.display()));
    assert!(
        backup_path.is_file(),
        "expected .bak backup at {}",
        backup_path.display()
    );

    let after = inspect_media_file(&mkv_path, false).expect("inspect shifted mkv");
    assert_eq!(after.video_tracks.len(), 1);
    assert_eq!(
        after.video_tracks[0].codec, "h264",
        "video stream must remain lossless h264"
    );
    assert_eq!(after.audio_tracks.len(), 1);
    assert_eq!(after.audio_tracks[0].codec, "aac");

    let reextracted =
        extract_internal_subtitle(&mkv_path, 0, &tools).expect("re-extract internal subtitle");
    assert_eq!(reextracted.cues.len(), 1);
    let shifted_cue = &reextracted.cues[0];
    assert_eq!(shifted_cue.text, "Hello internal");
    assert!(
        (shifted_cue.start_ms - (orig_start + 500)).abs() <= 80,
        "expected shifted start ~{}ms, got {}ms",
        orig_start + 500,
        shifted_cue.start_ms
    );
    assert!(
        (shifted_cue.end_ms - (orig_end + 500)).abs() <= 80,
        "expected shifted end ~{}ms, got {}ms",
        orig_end + 500,
        shifted_cue.end_ms
    );
}

#[test]
fn test_preview_frame_and_clip_presets() {
    require_ffmpeg();
    let tmp = TempDir::new("preview_clips");
    let source = generate_three_second_mp4(tmp.path(), "source.mp4");
    let tools = ToolAvailability::detect();

    let frame = extract_preview_frame(&source, 1000, 320, &tools, None).expect("preview frame");
    assert_eq!(frame.timestamp_ms, 1000);
    assert_eq!(frame.width, 320);
    assert_eq!(frame.height, 240);
    assert_eq!(frame.rgba.len(), 320 * 240 * 4);
    assert!(
        frame
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[..3] != [0, 0, 0])
    );

    let make_req =
        |output_name: &str, start_ms: u64, end_ms: u64, preset: ClipPreset| ClipRequest {
            source_path: source.clone(),
            output_path: tmp.path().join(output_name),
            start_ms,
            end_ms,
            preset,
            audio_stream_index: None,
            subtitle_stream_index: None,
            use_hw_if_available: true,
        };

    // 1. Lossless stream copy
    let lossless_out = tmp.path().join("lossless.mp4");
    let lossless = export_clip(
        &make_req("lossless.mp4", 0, 2000, ClipPreset::LosslessCopy),
        &tools,
        None,
        None,
    );
    assert!(
        lossless.succeeded,
        "LosslessCopy failed: {:?} log={}",
        lossless.error, lossless.log
    );
    let lossless_media = inspect_media_file(&lossless_out, false).expect("inspect lossless clip");
    assert_eq!(lossless_media.container, ContainerKind::Mp4);
    assert_eq!(lossless_media.video_tracks[0].codec, "h264");
    assert_eq!(lossless_media.audio_tracks[0].codec, "aac");

    // 2. Discord 10 MB auto-sized re-encode
    let discord_out = tmp.path().join("discord.mp4");
    let discord = export_clip(
        &make_req("discord.mp4", 0, 2000, ClipPreset::Discord10Mb),
        &tools,
        None,
        None,
    );
    assert!(
        discord.succeeded,
        "Discord10Mb failed: {:?} log={}",
        discord.error, discord.log
    );
    assert!(discord.size_bytes > 0);
    let discord_media = inspect_media_file(&discord_out, false).expect("inspect discord clip");
    assert_eq!(discord_media.container, ContainerKind::Mp4);
    assert_eq!(discord_media.video_tracks[0].codec, "h264");
    assert_eq!(discord_media.audio_tracks[0].codec, "aac");

    // 3. Shorts 9:16 vertical 1080x1920
    let shorts_out = tmp.path().join("shorts.mp4");
    let shorts = export_clip(
        &make_req("shorts.mp4", 0, 1000, ClipPreset::Shorts9x16),
        &tools,
        None,
        None,
    );
    assert!(
        shorts.succeeded,
        "Shorts9x16 failed: {:?} log={}",
        shorts.error, shorts.log
    );
    let shorts_media = inspect_media_file(&shorts_out, false).expect("inspect shorts clip");
    assert_eq!(shorts_media.container, ContainerKind::Mp4);
    assert_eq!(shorts_media.video_tracks[0].codec, "h264");
    assert_eq!(shorts_media.video_tracks[0].width, Some(1080));
    assert_eq!(shorts_media.video_tracks[0].height, Some(1920));
    assert_eq!(shorts_media.audio_tracks[0].codec, "aac");

    // 4. H.264 VAAPI-safe (auto-falls back to libx264 if VAAPI unavailable)
    let vaapi_out = tmp.path().join("vaapi_safe.mp4");
    let vaapi = export_clip(
        &make_req("vaapi_safe.mp4", 0, 1000, ClipPreset::H264VaapiSafe),
        &tools,
        None,
        None,
    );
    assert!(
        vaapi.succeeded,
        "H264VaapiSafe failed: {:?} log={}",
        vaapi.error, vaapi.log
    );
    assert!(vaapi.error.is_none());
    let vaapi_media = inspect_media_file(&vaapi_out, false).expect("inspect vaapi-safe clip");
    assert_eq!(vaapi_media.container, ContainerKind::Mp4);
    assert_eq!(vaapi_media.video_tracks[0].codec, "h264");
    assert_eq!(vaapi_media.audio_tracks[0].codec, "aac");
}

#[test]
fn test_parallel_batch_remux_and_cache_batch_perf() {
    require_ffmpeg();
    let tmp = TempDir::new("batch_perf");
    let media_dir = tmp.path().join("library");
    fs::create_dir_all(&media_dir).expect("create media dir");

    for i in 0..6 {
        generate_small_batch_mkv(&media_dir, &format!("Batch_{i:02}.mkv"));
    }

    let cache = MetadataCache::open_in_memory().expect("in-memory cache");
    let cold = scan_directory(
        &media_dir,
        &ScanOptions {
            recursive: true,
            use_cache: false,
            allow_ffprobe_fallback: false,
            max_threads: Some(2),
        },
        None,
        None,
        None,
    );
    assert_eq!(cold.files.len(), 6);
    assert!(cold.errors.is_empty());

    // Explicit single-transaction batch caching.
    cache
        .put_batch_owned(&cold.files)
        .expect("put_batch_owned should succeed");

    let warm = scan_directory(
        &media_dir,
        &ScanOptions {
            recursive: true,
            use_cache: true,
            allow_ffprobe_fallback: false,
            max_threads: Some(2),
        },
        Some(&cache),
        None,
        None,
    );
    assert_eq!(warm.files.len(), 6);
    assert_eq!(warm.cache_hits, 6, "warm cache hit rate must be 100%");
    assert!(
        warm.files
            .iter()
            .all(|f| f.parser_source == ParserSource::Cached)
    );

    let rule = BatchRule {
        name: "Parallel batch rule".into(),
        keep_audio_languages: vec!["jpn".into()],
        drop_unmatched_audio: true,
        drop_unmatched_subtitles: true,
        default_audio_language: Some("jpn".into()),
        clear_other_defaults: true,
        keep_backup: true,
        ..Default::default()
    };

    let plans: Vec<_> = cold.files.iter().map(|m| plan_file(m, &rule)).collect();
    assert_eq!(plans.len(), 6);
    assert!(plans.iter().all(|p| p.has_changes));

    let tools = ToolAvailability::detect();
    let outcomes = execute_batch_plans(
        &plans,
        &tools,
        &RemuxOptions {
            keep_backup: true,
            dry_run: false,
            force_engine: None,
        },
        Some(&cache),
        None,
        None,
        2,
    );
    assert_eq!(outcomes.len(), 6);

    for (index, outcome) in outcomes.iter().enumerate() {
        assert_eq!(
            outcome.source_path, plans[index].source_path,
            "outcomes must preserve plan order"
        );
        assert!(
            outcome.succeeded,
            "batch remux failed for {}: {:?} log={}",
            outcome.source_path.display(),
            outcome.error,
            outcome.log
        );
        assert!(!outcome.skipped && !outcome.cancelled);
        let backup = outcome
            .backup_path
            .as_ref()
            .expect("backup path must be recorded");
        assert!(backup.is_file(), "backup must exist: {}", backup.display());

        let after =
            inspect_media_file(&outcome.source_path, false).expect("inspect remuxed batch output");
        assert_eq!(after.video_tracks.len(), 1);
        assert_eq!(after.video_tracks[0].codec, "h264");
        assert_eq!(after.audio_tracks.len(), 1);
        assert_eq!(after.audio_tracks[0].language, "jpn");
        assert!(after.audio_tracks[0].flags.default);

        assert!(
            fs::metadata(backup).map(|m| m.len() > 0).unwrap_or(false),
            "backup must be non-empty: {}",
            backup.display()
        );
    }
}

#[test]
fn test_jellyfin_refresh_http_mock() {
    muxdesk_core::i18n::set_lang(muxdesk_core::i18n::Lang::Es);
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock jellyfin listener");
    let addr = listener.local_addr().expect("listener addr");
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept connection");
        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).expect("read request");
        let request = String::from_utf8_lossy(&buf[..n]).into_owned();
        stream
            .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
            .expect("write response");
        request
    });

    let cfg = JellyfinConfig {
        enabled: true,
        base_url: format!("http://{addr}"),
        api_key: "mock-jellyfin-token".to_string(),
        library_id: None,
    };
    let message = trigger_library_refresh(&cfg).expect("trigger library refresh");
    assert!(
        message.contains("biblioteca"),
        "unexpected refresh message: {message}"
    );

    let request = handle.join().expect("join mock server");
    assert!(
        request.starts_with("POST /Library/Refresh HTTP/1.1\r\n"),
        "unexpected request line: {request}"
    );
    assert!(
        request.contains("Authorization: MediaBrowser Token=\"mock-jellyfin-token\"\r\n"),
        "missing Authorization header: {request}"
    );
}

#[test]
fn test_corrupt_and_truncated_inputs_never_panic() {
    require_ffmpeg();
    let tmp = TempDir::new("corrupt");

    // Empty and garbage files for both native container parsers.
    let garbage = tmp.path().join("garbage.mkv");
    fs::write(&garbage, b"not a real matroska file at all").unwrap();
    let empty_mp4 = tmp.path().join("empty.mp4");
    fs::write(&empty_mp4, b"").unwrap();
    assert!(inspect_media_file(&garbage, false).is_err());
    assert!(inspect_media_file(&empty_mp4, false).is_err());

    // Truncate real files at many byte boundaries: parser must return Err, never panic.
    let mkv = generate_synthetic_multi_track_mkv(tmp.path(), "trunc.mkv");
    let mkv_bytes = fs::read(&mkv).unwrap();
    let mp4 = generate_synthetic_mp4(tmp.path(), "trunc.mp4");
    let mp4_bytes = fs::read(&mp4).unwrap();
    for (ext, bytes) in [("mkv", &mkv_bytes), ("mp4", &mp4_bytes)] {
        let cuts = [
            0usize,
            1,
            4,
            8,
            16,
            32,
            bytes.len() / 4,
            bytes.len() / 2,
            bytes.len().saturating_sub(1),
        ];
        for (i, cut) in cuts.into_iter().enumerate() {
            let path = tmp.path().join(format!("cut_{i}.{ext}"));
            fs::write(&path, &bytes[..cut.min(bytes.len())]).unwrap();
            let _ = inspect_media_file(&path, false);
        }
    }

    // Overflowing subtitle timestamps must be rejected cleanly, not panic.
    let srt = muxdesk_core::parse_subtitle_str(
        "1\n999999999999999:00:00,000 --> 999999999999999:00:01,000\nboom\n",
        SubtitleFormat::Srt,
    );
    assert!(srt.cues.is_empty());
    let ass = muxdesk_core::parse_subtitle_str(
        "[Events]\nDialogue: 0,999999999999999:00:00.00,999999999999999:00:01.00,Default,,0,0,0,,boom\n",
        SubtitleFormat::Ass,
    );
    assert!(ass.cues.is_empty());
}
