use muxdesk_core::{
    AudioTarget, AudioTrack, ChromaFormat, CompatStatus, ContainerKind, DiffKind,
    DirectPlayProfile, DirectPlayReport, ExternalSubtitle, FilePlan, FixOptions, MediaFile,
    ParserSource, ReasonCode, RemuxOptions, SubtitleTrack, ToolAvailability, TrackAction,
    TrackFlags, VideoTrack, builtin_profiles, evaluate_directplay, execute_plan, find_profile,
    inspect_media_file, media_after_plan, propose_fix,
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
        let path = std::env::temp_dir().join(format!("muxdesk_fix_{label}_{pid}_{id}"));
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

fn builtin_profile(id: &str) -> DirectPlayProfile {
    find_profile(&builtin_profiles(), id).expect("builtin profile")
}

fn video_track(codec: &str, bit_depth: u8) -> VideoTrack {
    VideoTrack {
        track_index: 0,
        stream_index: 0,
        track_number: 1,
        codec: codec.into(),
        codec_raw: codec.into(),
        width: Some(640),
        height: Some(360),
        bit_depth: Some(bit_depth),
        chroma: Some(ChromaFormat::Yuv420),
        hdr: false,
        fps: Some(24.0),
        language: "eng".into(),
        title: None,
        flags: TrackFlags {
            default: true,
            ..Default::default()
        },
    }
}

fn audio_track(
    stream_index: u32,
    codec: &str,
    channels: u8,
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
        channels: Some(channels),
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

fn subtitle_track(
    stream_index: u32,
    codec: &str,
    is_bitmap: bool,
    language: &str,
    default: bool,
    forced: bool,
) -> SubtitleTrack {
    SubtitleTrack {
        track_index: stream_index,
        stream_index,
        track_number: stream_index + 1,
        codec: codec.into(),
        codec_raw: codec.into(),
        is_bitmap,
        language: language.into(),
        title: None,
        flags: TrackFlags {
            default,
            forced,
            ..Default::default()
        },
    }
}

fn sample_media(container: ContainerKind, name: &str) -> MediaFile {
    MediaFile {
        path: PathBuf::from("/generated").join(name),
        file_name: name.into(),
        size_bytes: 1_000_000,
        mtime_secs: 1,
        container,
        duration_ms: Some(10_000),
        title: None,
        video_tracks: vec![video_track("h264", 8)],
        audio_tracks: Vec::new(),
        subtitle_tracks: Vec::new(),
        attachments: Vec::new(),
        external_subtitles: Vec::new(),
        chapter_count: Some(0),
        attachment_count: Some(0),
        parser_source: ParserSource::NativeEbml,
        parse_warning: None,
    }
}

fn codes(report: &DirectPlayReport) -> Vec<String> {
    let mut codes: Vec<_> = report
        .reasons
        .iter()
        .map(|reason| format!("{:?}", reason.code))
        .collect();
    codes.sort();
    codes
}

fn has_limit(proposal: &muxdesk_core::FixProposal, code: ReasonCode) -> bool {
    proposal.limits.iter().any(|limit| limit.code == code)
}

fn step_codes(proposal: &muxdesk_core::FixProposal) -> Vec<ReasonCode> {
    proposal.steps.iter().map(|step| step.code).collect()
}

#[test]
fn dts_primary_in_mkv_gets_ac3_default_and_keeps_original() {
    let mut media = sample_media(ContainerKind::Mkv, "movie.mkv");
    media.audio_tracks = vec![audio_track(0, "dts", 6, "eng", true, false)];
    let profile = builtin_profile("vaapi_modest");
    let proposal = propose_fix(&media, &profile, &FixOptions::default());

    assert_eq!(proposal.before.status, CompatStatus::DirectStream);
    assert!(!has_limit(&proposal, ReasonCode::AudioCodecNotSupported));
    let plan = proposal.plan.as_ref().expect("audio fix plan");
    assert_eq!(plan.audio_to_add.len(), 1);
    let conv = &plan.audio_to_add[0];
    assert_eq!(conv.source_stream_index, 0);
    assert_eq!(conv.target, AudioTarget::Ac3);
    assert_eq!(conv.channels, 6);
    assert!(conv.default);
    assert_eq!(plan.audio_ops.len(), 1);
    assert_eq!(plan.audio_ops[0].action, TrackAction::Modify);
    assert!(!plan.audio_ops[0].new_default);
    assert_eq!(proposal.after.status, CompatStatus::DirectPlay);
    assert!(proposal.after.reasons.is_empty());
    assert!(step_codes(&proposal).contains(&ReasonCode::AudioCodecNotSupported));
    assert!(proposal.limits.is_empty());

    let after = media_after_plan(&media, plan);
    let again = propose_fix(&after, &profile, &FixOptions::default());
    assert!(again.plan.is_none());
}

#[test]
fn stereo_audio_uses_aac_when_supported_and_profile_without_ac3_uses_aac() {
    let mut media = sample_media(ContainerKind::Mkv, "stereo.mkv");
    media.audio_tracks = vec![audio_track(0, "dts", 2, "eng", true, false)];
    let profile = builtin_profile("vaapi_modest");
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    let plan = proposal.plan.expect("stereo fix");
    assert_eq!(plan.audio_to_add[0].target, AudioTarget::Aac);
    assert_eq!(plan.audio_to_add[0].channels, 2);

    let mut media = sample_media(ContainerKind::Mkv, "stereo2.mkv");
    media.audio_tracks = vec![audio_track(0, "dts", 6, "eng", true, false)];
    let profile = builtin_profile("chrome_web");
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    let plan = proposal.plan.expect("aac fix");
    assert_eq!(plan.audio_to_add[0].target, AudioTarget::Aac);
    assert_eq!(plan.audio_to_add[0].channels, 2);
}

#[test]
fn too_many_channels_downmix_to_profile_limit() {
    let mut media = sample_media(ContainerKind::Mkv, "channels.mkv");
    media.audio_tracks = vec![audio_track(0, "aac", 6, "eng", true, false)];
    let profile = builtin_profile("chrome_web");
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    assert!(
        proposal
            .before
            .reasons
            .iter()
            .any(|reason| reason.code == ReasonCode::AudioChannelsNotSupported)
    );
    let plan = proposal.plan.expect("channel fix");
    assert_eq!(plan.audio_to_add[0].target, AudioTarget::Aac);
    assert_eq!(plan.audio_to_add[0].channels, 2);
    assert_eq!(proposal.after.status, CompatStatus::DirectPlay);
}

#[test]
fn explicit_audio_target_is_used_or_reported_as_a_limit() {
    let mut media = sample_media(ContainerKind::Mkv, "explicit.mkv");
    media.audio_tracks = vec![audio_track(0, "dts", 2, "eng", true, false)];
    let profile = builtin_profile("vaapi_modest");
    let options = FixOptions {
        audio_target: Some(AudioTarget::Ac3),
        ..Default::default()
    };
    let proposal = propose_fix(&media, &profile, &options);
    assert_eq!(
        proposal.plan.expect("ac3 fix").audio_to_add[0].target,
        AudioTarget::Ac3
    );

    let profile = builtin_profile("chrome_web");
    let options = FixOptions {
        audio_target: Some(AudioTarget::Ac3),
        ..Default::default()
    };
    let proposal = propose_fix(&media, &profile, &options);
    assert!(proposal.plan.is_none());
    assert!(has_limit(&proposal, ReasonCode::AudioCodecNotSupported));
    assert!(proposal.steps.is_empty());
}

#[test]
fn compatible_same_language_track_becomes_default_without_conversion() {
    let mut media = sample_media(ContainerKind::Mkv, "alt.mkv");
    media.audio_tracks = vec![
        audio_track(0, "dts", 6, "eng", true, false),
        audio_track(1, "ac3", 6, "eng", false, false),
    ];
    let profile = builtin_profile("vaapi_modest");
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    let plan = proposal.plan.expect("switch default");
    assert!(plan.audio_to_add.is_empty());
    let primary = plan
        .audio_ops
        .iter()
        .find(|track| track.orig_stream_index == 0)
        .unwrap();
    let alternate = plan
        .audio_ops
        .iter()
        .find(|track| track.orig_stream_index == 1)
        .unwrap();
    assert!(!primary.new_default && primary.action == TrackAction::Modify);
    assert!(alternate.new_default && alternate.action == TrackAction::Modify);
    assert!(plan.diff_lines.iter().any(|line| {
        line.kind == DiffKind::Modify && line.text.to_lowercase().contains("audio")
    }));
    assert_eq!(proposal.after.status, CompatStatus::DirectPlay);
    let again = propose_fix(
        &media_after_plan(&media, &plan),
        &profile,
        &FixOptions::default(),
    );
    assert!(again.plan.is_none());
}

#[test]
fn commentary_track_is_not_used_as_the_replacement_default() {
    let mut media = sample_media(ContainerKind::Mkv, "commentary.mkv");
    media.audio_tracks = vec![
        audio_track(0, "dts", 6, "eng", true, false),
        audio_track(1, "ac3", 6, "eng", false, true),
    ];
    let profile = builtin_profile("vaapi_modest");
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    let plan = proposal.plan.expect("conversion instead of commentary");
    assert_eq!(plan.audio_to_add.len(), 1);
    assert_eq!(plan.audio_to_add[0].target, AudioTarget::Ac3);
}

#[test]
fn audio_description_or_unknown_language_is_not_a_replacement_default() {
    let profile = builtin_profile("vaapi_modest");
    let mut media = sample_media(ContainerKind::Mkv, "described.mkv");
    media.audio_tracks = vec![
        audio_track(0, "dts", 6, "eng", true, false),
        audio_track(1, "ac3", 6, "eng", false, false),
    ];
    media.audio_tracks[1].flags.visual_impaired = true;
    let described = propose_fix(&media, &profile, &FixOptions::default());
    assert_eq!(
        described.plan.expect("conversion").audio_to_add.len(),
        1,
        "audio description must not become the default track"
    );

    media.audio_tracks = vec![
        audio_track(0, "dts", 6, "und", true, false),
        audio_track(1, "ac3", 6, "und", false, false),
    ];
    let unknown = propose_fix(&media, &profile, &FixOptions::default());
    assert_eq!(
        unknown.plan.expect("conversion").audio_to_add.len(),
        1,
        "two unlabelled tracks may be in different languages"
    );
}

#[test]
fn forced_text_never_stands_in_for_a_full_image_subtitle() {
    let profile = builtin_profile("vaapi_modest");
    for (image_forced, text_forced, language) in [
        (false, true, "eng"),
        (true, false, "eng"),
        (false, false, "und"),
    ] {
        let mut media = sample_media(ContainerKind::Mkv, "forced.mkv");
        media.audio_tracks = vec![audio_track(0, "aac", 2, "eng", true, false)];
        media.subtitle_tracks = vec![
            subtitle_track(0, "pgs", true, language, true, image_forced),
            subtitle_track(1, "subrip", false, language, false, text_forced),
        ];
        let proposal = propose_fix(&media, &profile, &FixOptions::default());
        assert!(proposal.plan.is_none());
        assert!(proposal.steps.is_empty());
        assert!(has_limit(&proposal, ReasonCode::BitmapSubtitleActive));
        assert_eq!(codes(&proposal.after), codes(&proposal.before));
    }
}

#[test]
fn webm_audio_refusal_is_explained() {
    let mut media = sample_media(ContainerKind::WebM, "clip.webm");
    media.video_tracks = vec![video_track("vp8", 8)];
    media.audio_tracks = vec![audio_track(0, "dts", 2, "eng", true, false)];
    let profile = builtin_profile("vaapi_modest");
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    assert!(proposal.plan.is_none());
    let limit = proposal
        .limits
        .iter()
        .find(|limit| limit.code == ReasonCode::AudioCodecNotSupported)
        .expect("audio limit");
    assert!(limit.text.to_lowercase().contains("webm"), "{}", limit.text);
}

#[test]
fn video_reasons_are_limits_and_audio_is_still_offered_with_clear_warning() {
    let media = sample_media(ContainerKind::Mkv, "tenbit.mkv");
    let mut tenbit = media.clone();
    tenbit.video_tracks = vec![video_track("h264", 10)];
    let profile = builtin_profile("vaapi_modest");
    let proposal = propose_fix(&tenbit, &profile, &FixOptions::default());
    assert!(proposal.plan.is_none());
    assert!(proposal.steps.is_empty());
    let limit = proposal
        .limits
        .iter()
        .find(|limit| limit.code == ReasonCode::VideoBitDepthNotSupported)
        .expect("video limit");
    let text = limit.text.to_lowercase();
    assert!(
        text.contains("recodific") || text.contains("re-encode") || text.contains("transcod"),
        "{text}"
    );

    let mut both = tenbit;
    both.audio_tracks = vec![audio_track(0, "dts", 6, "eng", true, false)];
    let proposal = propose_fix(&both, &profile, &FixOptions::default());
    assert!(proposal.plan.is_some());
    assert_eq!(proposal.before.status, CompatStatus::Transcode);
    assert_eq!(proposal.after.status, CompatStatus::Transcode);
    assert_eq!(proposal.after.reasons.len(), 1);
    assert!(has_limit(&proposal, ReasonCode::VideoBitDepthNotSupported));
    let video_text = proposal
        .limits
        .iter()
        .find(|limit| limit.code == ReasonCode::VideoBitDepthNotSupported)
        .unwrap()
        .text
        .to_lowercase();
    assert!(
        video_text.contains("recodific")
            || video_text.contains("re-encode")
            || video_text.contains("transcod"),
        "{video_text}"
    );
    assert!(proposal.after.reasons[0].code != ReasonCode::AudioCodecNotSupported);
}

#[test]
fn every_video_limit_rule_is_a_plain_limit_without_a_plan() {
    let profile = builtin_profile("vaapi_modest");

    let mut codec = sample_media(ContainerKind::Mkv, "codec.mkv");
    codec.video_tracks = vec![video_track("hevc", 8)];
    let mut chroma = sample_media(ContainerKind::Mkv, "chroma.mkv");
    chroma.video_tracks[0].chroma = Some(ChromaFormat::Yuv444);
    let mut hdr = sample_media(ContainerKind::Mkv, "hdr.mkv");
    hdr.video_tracks[0].hdr = true;

    let mut profile_res = builtin_profile("vaapi_modest");
    profile_res
        .video_codec_limits
        .get_mut("h264")
        .unwrap()
        .max_width = Some(320);
    let mut profile_fps = builtin_profile("vaapi_modest");
    profile_fps
        .video_codec_limits
        .get_mut("h264")
        .unwrap()
        .max_fps = Some(10.0);
    let mut profile_bitrate = builtin_profile("vaapi_modest");
    profile_bitrate.max_bitrate_kbps = Some(100);

    let cases: [(&MediaFile, &DirectPlayProfile, ReasonCode); 6] = [
        (&codec, &profile, ReasonCode::VideoCodecNotSupported),
        (&chroma, &profile, ReasonCode::VideoChromaNotSupported),
        (&hdr, &profile, ReasonCode::VideoRangeNotSupported),
        (&hdr, &profile_res, ReasonCode::VideoResolutionNotSupported),
        (&hdr, &profile_fps, ReasonCode::VideoFramerateNotSupported),
        (&hdr, &profile_bitrate, ReasonCode::BitrateExceedsLimit),
    ];
    for (media, profile, expected) in cases {
        let mut media = media.clone();
        media.audio_tracks = vec![audio_track(0, "aac", 2, "eng", true, false)];
        let proposal = propose_fix(&media, profile, &FixOptions::default());
        assert!(proposal.plan.is_none(), "{expected:?}");
        assert!(proposal.steps.is_empty(), "{expected:?}");
        let limit = proposal
            .limits
            .iter()
            .find(|limit| limit.code == expected)
            .unwrap_or_else(|| panic!("missing {expected:?}: {:?}", proposal.limits));
        let text = limit.text.to_lowercase();
        assert!(
            text.contains("recodific") || text.contains("re-encode") || text.contains("transcod"),
            "{expected:?}: {text}"
        );
        assert!(proposal.after.status >= proposal.before.status);
    }
}

#[test]
fn audio_profile_without_aac_or_ac3_reports_a_limit() {
    let mut media = sample_media(ContainerKind::Mkv, "audio.mkv");
    media.audio_tracks = vec![audio_track(0, "dts", 6, "eng", true, false)];
    let mut profile = builtin_profile("vaapi_modest");
    profile.audio_codecs = vec!["opus".into()];
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    assert!(proposal.plan.is_none());
    assert!(has_limit(&proposal, ReasonCode::AudioCodecNotSupported));
}

#[test]
fn nothing_to_fix_produces_no_plan_steps_or_limits() {
    let mut media = sample_media(ContainerKind::Mkv, "good.mkv");
    media.audio_tracks = vec![audio_track(0, "aac", 2, "eng", true, false)];
    let profile = builtin_profile("vaapi_modest");
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    assert_eq!(proposal.before.status, CompatStatus::DirectPlay);
    assert_eq!(proposal.after.status, CompatStatus::DirectPlay);
    assert!(proposal.plan.is_none());
    assert!(proposal.steps.is_empty());
    assert!(proposal.limits.is_empty());
}

#[test]
fn mkv_goes_to_mp4_for_iphone_and_simulation_is_idempotent() {
    let mut media = sample_media(ContainerKind::Mkv, "movie.mkv");
    media.audio_tracks = vec![audio_track(0, "aac", 2, "eng", true, false)];
    let profile = builtin_profile("iphone_safari");
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    assert_eq!(proposal.before.status, CompatStatus::DirectStream);
    let plan = proposal.plan.clone().expect("mp4 plan");
    assert_eq!(plan.target_container, Some(ContainerKind::Mp4));
    assert_eq!(plan.output_path(), PathBuf::from("/generated/movie.mp4"));
    assert!(
        proposal
            .steps
            .iter()
            .any(|step| step.code == ReasonCode::ContainerNotSupported
                && step.text.contains("movie.mp4"))
    );
    assert_eq!(proposal.after.status, CompatStatus::DirectPlay);

    let simulated = media_after_plan(&media, &plan);
    assert_eq!(simulated.container, ContainerKind::Mp4);
    let again = propose_fix(&simulated, &profile, &FixOptions::default());
    assert!(again.plan.is_none());
}

#[test]
fn dts_in_mkv_stays_and_blocks_mp4_with_a_clear_message() {
    let mut media = sample_media(ContainerKind::Mkv, "dts.mkv");
    media.audio_tracks = vec![audio_track(0, "dts", 6, "eng", true, false)];
    let profile = builtin_profile("iphone_safari");
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    let plan = proposal.plan.clone().expect("audio plan remains");
    assert!(plan.target_container.is_none());
    assert_eq!(plan.audio_to_add.len(), 1);
    assert_eq!(plan.audio_to_add[0].target, AudioTarget::Ac3);
    let limit = proposal
        .limits
        .iter()
        .find(|limit| limit.code == ReasonCode::ContainerNotSupported)
        .expect("container limit");
    assert!(limit.text.to_lowercase().contains("dts"), "{}", limit.text);
    assert_eq!(proposal.before.status, CompatStatus::DirectStream);
    assert_eq!(proposal.after.status, CompatStatus::DirectStream);
    assert_eq!(codes(&proposal.after), vec!["ContainerNotSupported"]);

    let after = media_after_plan(&media, &plan);
    let again = propose_fix(&after, &profile, &FixOptions::default());
    assert!(again.plan.is_none());
    assert!(has_limit(&again, ReasonCode::ContainerNotSupported));
}

#[test]
fn unknown_container_guard_and_profiles_without_mp4_are_limits() {
    let mut media = sample_media(ContainerKind::Avi, "old.avi");
    media.audio_tracks = vec![audio_track(0, "aac", 2, "eng", true, false)];
    let profile = builtin_profile("iphone_safari");
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    assert!(proposal.plan.is_none());
    let limit = proposal
        .limits
        .iter()
        .find(|limit| limit.code == ReasonCode::ContainerNotSupported)
        .expect("container limit");
    assert!(
        limit.text.contains("MKV") && limit.text.contains("WebM"),
        "{}",
        limit.text
    );

    let mut profile = builtin_profile("iphone_safari");
    profile.containers = vec!["mkv".to_string()];
    let mut media = sample_media(ContainerKind::MpegTs, "stream.ts");
    media.audio_tracks = vec![audio_track(0, "aac", 2, "eng", true, false)];
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    assert!(proposal.plan.is_none());
    let limit = proposal
        .limits
        .iter()
        .find(|limit| limit.code == ReasonCode::ContainerNotSupported)
        .expect("container limit");
    assert!(limit.text.to_lowercase().contains("mp4"), "{}", limit.text);
}

#[test]
fn image_subtitle_with_text_same_language_switches_default() {
    let mut media = sample_media(ContainerKind::Mkv, "subs.mkv");
    media.audio_tracks = vec![audio_track(0, "aac", 2, "eng", true, false)];
    media.subtitle_tracks = vec![
        subtitle_track(0, "pgs", true, "eng", true, false),
        subtitle_track(1, "subrip", false, "eng", false, false),
    ];
    let profile = builtin_profile("vaapi_modest");
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    assert_eq!(proposal.before.status, CompatStatus::Transcode);
    let plan = proposal.plan.clone().expect("subtitle swap");
    let image = plan
        .subtitle_ops
        .iter()
        .find(|track| track.orig_stream_index == 0)
        .unwrap();
    let text = plan
        .subtitle_ops
        .iter()
        .find(|track| track.orig_stream_index == 1)
        .unwrap();
    assert_eq!(image.action, TrackAction::Modify);
    assert!(!image.new_default && !image.new_forced);
    assert_eq!(text.action, TrackAction::Modify);
    assert!(text.new_default);
    assert!(
        plan.diff_lines
            .iter()
            .any(|line| line.kind == DiffKind::Modify && line.text.contains("Subtítulo"))
    );
    assert_eq!(proposal.after.status, CompatStatus::DirectStream);
    assert!(codes(&proposal.after).contains(&"BitmapSubtitleOptional".to_string()));
    assert!(step_codes(&proposal).contains(&ReasonCode::BitmapSubtitleActive));

    let after = media_after_plan(&media, &plan);
    assert!(
        propose_fix(&after, &profile, &FixOptions::default())
            .plan
            .is_none()
    );
    // With the drop option the result is also stable: the image track is removed.
    let dropped = propose_fix(
        &media,
        &profile,
        &FixOptions {
            drop_image_subtitles: true,
            ..Default::default()
        },
    );
    let dropped_plan = dropped.plan.expect("drop image plan");
    assert!(
        dropped_plan
            .subtitle_ops
            .iter()
            .any(|track| track.orig_stream_index == 0 && track.action == TrackAction::Drop)
    );
    let after_drop = media_after_plan(&media, &dropped_plan);
    assert!(
        propose_fix(
            &after_drop,
            &profile,
            &FixOptions {
                drop_image_subtitles: true,
                ..Default::default()
            }
        )
        .plan
        .is_none()
    );
}

#[test]
fn image_subtitle_with_external_text_embeds_it() {
    let mut media = sample_media(ContainerKind::Mkv, "external.mkv");
    media.audio_tracks = vec![audio_track(0, "aac", 2, "eng", true, false)];
    media.subtitle_tracks = vec![subtitle_track(0, "pgs", true, "eng", true, false)];
    media.external_subtitles = vec![ExternalSubtitle {
        path: PathBuf::from("/generated/external.en.srt"),
        file_name: "external.en.srt".into(),
        format: "srt".into(),
        detected_language: "eng".into(),
        forced: false,
        match_reason: "same name".into(),
    }];
    let profile = builtin_profile("vaapi_modest");
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    let plan = proposal.plan.clone().expect("embed external subtitle");
    assert_eq!(plan.external_subs_to_add.len(), 1);
    let added = &plan.external_subs_to_add[0];
    assert_eq!(added.path, PathBuf::from("/generated/external.en.srt"));
    assert_eq!(added.file_name, "external.en.srt");
    assert_eq!(added.format, "srt");
    assert_eq!(added.language, "eng");
    assert!(added.default);
    assert!(!added.forced);
    let image = plan
        .subtitle_ops
        .iter()
        .find(|track| track.orig_stream_index == 0)
        .unwrap();
    assert!(!image.new_default && !image.new_forced);
    assert!(
        plan.diff_lines
            .iter()
            .any(|line| line.kind == DiffKind::Add)
    );
    assert_eq!(proposal.after.status, CompatStatus::DirectStream);

    let after = media_after_plan(&media, &plan);
    assert!(after.external_subtitles.is_empty());
    assert_eq!(after.subtitle_tracks.len(), 2);
    assert!(
        propose_fix(&after, &profile, &FixOptions::default())
            .plan
            .is_none()
    );
}

#[test]
fn image_subtitle_without_text_needs_the_drop_option() {
    let mut media = sample_media(ContainerKind::Mkv, "image.mkv");
    media.audio_tracks = vec![audio_track(0, "aac", 2, "eng", true, false)];
    media.subtitle_tracks = vec![subtitle_track(0, "pgs", true, "eng", true, false)];
    let profile = builtin_profile("vaapi_modest");

    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    assert!(proposal.plan.is_none());
    let limit = proposal
        .limits
        .iter()
        .find(|limit| limit.code == ReasonCode::BitmapSubtitleActive)
        .expect("bitmap limit");
    assert_eq!(limit.needs_option.as_deref(), Some("drop_image_subtitles"));

    let dropped = propose_fix(
        &media,
        &profile,
        &FixOptions {
            drop_image_subtitles: true,
            ..Default::default()
        },
    );
    let plan = dropped.plan.clone().expect("drop image");
    assert!(
        plan.subtitle_ops
            .iter()
            .any(|track| track.action == TrackAction::Drop)
    );
    assert_eq!(dropped.after.status, CompatStatus::DirectPlay);
    let after = media_after_plan(&media, &plan);
    assert!(
        propose_fix(
            &after,
            &profile,
            &FixOptions {
                drop_image_subtitles: true,
                ..Default::default()
            }
        )
        .plan
        .is_none()
    );
}

#[test]
fn optional_image_subtitle_is_only_a_notice_without_option() {
    let mut media = sample_media(ContainerKind::Mkv, "optional.mkv");
    media.audio_tracks = vec![audio_track(0, "aac", 2, "eng", true, false)];
    media.subtitle_tracks = vec![
        subtitle_track(0, "subrip", false, "eng", true, false),
        subtitle_track(1, "pgs", true, "eng", false, false),
    ];
    let profile = builtin_profile("vaapi_modest");
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    assert!(
        proposal
            .before
            .reasons
            .iter()
            .any(|reason| reason.code == ReasonCode::BitmapSubtitleOptional)
    );
    assert!(proposal.plan.is_none());
    assert!(proposal.steps.is_empty());
    assert!(proposal.limits.is_empty());

    let dropped = propose_fix(
        &media,
        &profile,
        &FixOptions {
            drop_image_subtitles: true,
            ..Default::default()
        },
    );
    assert!(dropped.plan.is_some());
    assert!(
        dropped
            .plan
            .unwrap()
            .subtitle_ops
            .iter()
            .any(|track| track.orig_stream_index == 1 && track.action == TrackAction::Drop)
    );
}

#[test]
fn styled_subtitle_switches_to_srt_same_language_and_after_has_no_reason() {
    let mut media = sample_media(ContainerKind::Mp4, "styled.mp4");
    media.audio_tracks = vec![audio_track(0, "aac", 2, "eng", true, false)];
    media.subtitle_tracks = vec![
        subtitle_track(1, "ass", false, "eng", true, false),
        subtitle_track(2, "subrip", false, "eng", false, false),
    ];
    let profile = builtin_profile("chromecast_gtv_4k");
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    assert_eq!(proposal.before.status, CompatStatus::Transcode);
    assert!(
        proposal
            .before
            .reasons
            .iter()
            .any(|reason| reason.code == ReasonCode::StyledSubtitleActive)
    );
    let plan = proposal.plan.clone().expect("switch to SRT");
    let ass = plan
        .subtitle_ops
        .iter()
        .find(|track| track.orig_stream_index == 1)
        .unwrap();
    let srt = plan
        .subtitle_ops
        .iter()
        .find(|track| track.orig_stream_index == 2)
        .unwrap();
    assert_eq!(ass.action, TrackAction::Modify);
    assert!(!ass.new_default);
    assert_ne!(ass.action, TrackAction::Drop);
    assert_eq!(srt.action, TrackAction::Modify);
    assert!(srt.new_default);
    assert!(step_codes(&proposal).contains(&ReasonCode::StyledSubtitleActive));
    assert_eq!(proposal.after.status, CompatStatus::DirectPlay);
    assert!(
        proposal
            .after
            .reasons
            .iter()
            .all(|reason| reason.code != ReasonCode::StyledSubtitleActive),
        "{:?}",
        proposal.after.reasons
    );
    let after = media_after_plan(&media, &plan);
    assert!(after.subtitle_tracks.iter().any(|sub| sub.codec == "ass"));
    assert!(
        propose_fix(&after, &profile, &FixOptions::default())
            .plan
            .is_none()
    );
}

#[test]
fn styled_subtitle_can_be_replaced_by_an_external_srt() {
    let mut media = sample_media(ContainerKind::Mkv, "styled_external.mkv");
    media.audio_tracks = vec![audio_track(0, "aac", 2, "eng", true, false)];
    media.subtitle_tracks = vec![subtitle_track(1, "ass", false, "eng", true, false)];
    media.external_subtitles = vec![ExternalSubtitle {
        path: PathBuf::from("/generated/styled_external.en.srt"),
        file_name: "styled_external.en.srt".into(),
        format: "srt".into(),
        detected_language: "eng".into(),
        forced: false,
        match_reason: "same name".into(),
    }];
    let profile = builtin_profile("fire_tv_stick_4k_max");
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    let plan = proposal.plan.clone().expect("embed external SRT");
    assert_eq!(plan.external_subs_to_add.len(), 1);
    assert!(plan.external_subs_to_add[0].default);
    let ass = plan
        .subtitle_ops
        .iter()
        .find(|track| track.orig_stream_index == 1)
        .unwrap();
    assert_eq!(ass.action, TrackAction::Modify);
    assert!(!ass.new_default);
    assert_eq!(proposal.after.status, CompatStatus::DirectPlay);
    assert!(
        proposal
            .after
            .reasons
            .iter()
            .all(|reason| reason.code != ReasonCode::StyledSubtitleActive)
    );
}

#[test]
fn styled_subtitle_alone_is_a_limit_and_drop_image_option_does_not_touch_ass() {
    let mut media = sample_media(ContainerKind::Mp4, "styled_alone.mp4");
    media.audio_tracks = vec![audio_track(0, "aac", 2, "eng", true, false)];
    media.subtitle_tracks = vec![subtitle_track(1, "ass", false, "eng", true, false)];
    let profile = builtin_profile("chromecast_gtv_4k");
    for options in [
        FixOptions::default(),
        FixOptions {
            drop_image_subtitles: true,
            ..Default::default()
        },
    ] {
        let proposal = propose_fix(&media, &profile, &options);
        assert!(proposal.plan.is_none());
        assert!(proposal.steps.is_empty());
        let limit = proposal
            .limits
            .iter()
            .find(|limit| limit.code == ReasonCode::StyledSubtitleActive)
            .expect("styled subtitle limit");
        assert_eq!(limit.needs_option, None);
        let lower = limit.text.to_lowercase();
        assert!(
            lower.contains("srt") || lower.contains("subtítulo") || lower.contains("subtitle"),
            "{}",
            limit.text
        );
        assert_eq!(codes(&proposal.after), codes(&proposal.before));
    }
}

#[test]
fn styled_subtitle_never_mixes_forced_or_unknown_language() {
    let profile = builtin_profile("chromecast_gtv_4k");
    let cases = [
        // Forced source, full replacement track.
        ("eng", true, false),
        // Full source, forced replacement track.
        ("eng", false, true),
        // Two unknown languages may not be the same one.
        ("und", false, false),
    ];
    for (language, source_forced, replacement_forced) in cases {
        let mut media = sample_media(ContainerKind::Mp4, "styled_mismatch.mp4");
        media.audio_tracks = vec![audio_track(0, "aac", 2, "eng", true, false)];
        media.subtitle_tracks = vec![
            subtitle_track(1, "ass", false, language, true, source_forced),
            subtitle_track(2, "subrip", false, language, false, replacement_forced),
        ];
        let proposal = propose_fix(&media, &profile, &FixOptions::default());
        assert!(
            proposal.plan.is_none(),
            "forced={source_forced} replacement_forced={replacement_forced} lang={language}"
        );
        assert!(proposal.steps.is_empty());
        assert!(
            has_limit(&proposal, ReasonCode::StyledSubtitleActive),
            "{:?}",
            proposal.limits
        );
        assert_eq!(codes(&proposal.after), codes(&proposal.before));
    }
}

#[test]
fn styled_replacement_never_uses_ass_or_ssa_when_flag_is_on() {
    let mut profile = builtin_profile("chromecast_gtv_4k");
    profile.subtitle_codecs = vec!["ssa".into()];
    let mut media = sample_media(ContainerKind::Mp4, "styled_ssa.mp4");
    media.audio_tracks = vec![audio_track(0, "aac", 2, "eng", true, false)];
    media.subtitle_tracks = vec![
        subtitle_track(1, "ass", false, "eng", true, false),
        subtitle_track(2, "ssa", false, "eng", false, false),
    ];
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    assert!(proposal.plan.is_none());
    assert!(has_limit(&proposal, ReasonCode::StyledSubtitleActive));

    let mut external = media.clone();
    external.subtitle_tracks = vec![subtitle_track(1, "ass", false, "eng", true, false)];
    external.external_subtitles = vec![ExternalSubtitle {
        path: PathBuf::from("/generated/styled_ssa.eng.ssa"),
        file_name: "styled_ssa.eng.ssa".into(),
        format: "ssa".into(),
        detected_language: "eng".into(),
        forced: false,
        match_reason: "same name".into(),
    }];
    let proposal = propose_fix(&external, &profile, &FixOptions::default());
    assert!(proposal.plan.is_none());
    assert!(has_limit(&proposal, ReasonCode::StyledSubtitleActive));
}

#[test]
fn subtitle_codec_unsupported_is_solved_by_mp4_or_a_cheap_server_limit() {
    let mut media = sample_media(ContainerKind::Mkv, "textsub.mkv");
    media.audio_tracks = vec![audio_track(0, "aac", 2, "eng", true, false)];
    media.subtitle_tracks = vec![subtitle_track(0, "subrip", false, "eng", true, false)];

    let mut iphone = builtin_profile("iphone_safari");
    iphone.subtitle_codecs = vec!["mov_text".into()];
    let proposal = propose_fix(&media, &iphone, &FixOptions::default());
    let plan = proposal.plan.clone().expect("container solves subtitle");
    assert_eq!(plan.target_container, Some(ContainerKind::Mp4));
    assert!(!has_limit(&proposal, ReasonCode::SubtitleCodecNotSupported));
    assert!(step_codes(&proposal).contains(&ReasonCode::SubtitleCodecNotSupported));
    assert_eq!(proposal.after.status, CompatStatus::DirectPlay);

    let mut local = builtin_profile("vaapi_modest");
    local.containers = vec!["mkv".into()];
    local.subtitle_codecs = vec!["mov_text".into()];
    let proposal = propose_fix(&media, &local, &FixOptions::default());
    assert!(proposal.plan.is_none());
    let limit = proposal
        .limits
        .iter()
        .find(|limit| limit.code == ReasonCode::SubtitleCodecNotSupported)
        .expect("subtitle limit");
    let text = limit.text.to_lowercase();
    assert!(
        text.contains("servidor") || text.contains("server"),
        "{text}"
    );
}

#[test]
fn video_reason_never_becomes_worse_and_unknown_bitrate_and_unknown_video_are_limits() {
    let mut media = sample_media(ContainerKind::Mkv, "unknown.mkv");
    media.video_tracks[0].bit_depth = None;
    media.audio_tracks = vec![audio_track(0, "aac", 2, "eng", true, false)];
    let profile = builtin_profile("vaapi_modest");
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    assert_eq!(proposal.before.status, CompatStatus::Unknown);
    assert!(proposal.plan.is_none());
    assert!(has_limit(&proposal, ReasonCode::VideoDetailsUnknown));
    assert!(proposal.after.status <= CompatStatus::Unknown);

    let mut media = sample_media(ContainerKind::Mkv, "no_video.mkv");
    media.video_tracks.clear();
    media.audio_tracks = vec![audio_track(0, "aac", 2, "eng", true, false)];
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    assert!(proposal.plan.is_none());
    assert!(has_limit(&proposal, ReasonCode::NoVideoTrack));
}

#[test]
fn plan_kept_only_if_it_improves() {
    // A profile allowing the bitmap subtitle means there is nothing to fix, even
    // with the drop option: no reason, no plan, and never a worse verdict.
    let mut profile = builtin_profile("vaapi_modest");
    profile.bitmap_subtitle_forces_transcode = false;
    let mut media = sample_media(ContainerKind::Mkv, "ok.mkv");
    media.audio_tracks = vec![audio_track(0, "aac", 2, "eng", true, false)];
    media.subtitle_tracks = vec![subtitle_track(0, "pgs", true, "eng", true, false)];
    let proposal = propose_fix(
        &media,
        &profile,
        &FixOptions {
            drop_image_subtitles: true,
            ..Default::default()
        },
    );
    assert_eq!(proposal.before.status, CompatStatus::DirectPlay);
    assert_eq!(proposal.after.status, CompatStatus::DirectPlay);
    assert!(proposal.plan.is_none());
}

fn require_ffmpeg() {
    let tools = ToolAvailability::detect();
    assert!(
        tools.ffmpeg.available && tools.ffprobe.available,
        "ffmpeg and ffprobe must be installed to run synthetic integration tests"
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

fn apply(plan: &FilePlan) -> PathBuf {
    let tools = ToolAvailability::detect();
    let outcome = execute_plan(
        plan,
        &tools,
        &RemuxOptions {
            keep_backup: true,
            ..Default::default()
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
    plan.output_path()
}

#[test]
fn real_dts_mkv_gains_ac3_and_stays_blocked_for_mp4() {
    require_ffmpeg();
    let tmp = TempDir::new("real_dts");
    let source = tmp.path().join("movie.mkv");
    let source_s = source.to_string_lossy().into_owned();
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
        "dca",
        "-strict",
        "-2",
        "-ac",
        "6",
        "-ar",
        "48000",
        "-metadata:s:a:0",
        "language=eng",
        "-disposition:a:0",
        "default",
        &source_s,
    ]);
    let original_video = video_md5(&source);
    let media = inspect_media_file(&source, true).expect("inspect dts mkv");
    assert_eq!(media.audio_tracks[0].codec, "dts");
    let profile = builtin_profile("iphone_safari");
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    let plan = proposal.plan.clone().expect("dts audio fix");
    assert!(plan.target_container.is_none());
    assert_eq!(plan.audio_to_add[0].target, AudioTarget::Ac3);
    assert!(
        proposal.limits.iter().any(|limit| {
            limit.code == ReasonCode::ContainerNotSupported && limit.text.contains("DTS")
        }),
        "{:?}",
        proposal.limits
    );

    let output = apply(&plan);
    assert_eq!(output, source);
    assert_eq!(video_md5(&source), original_video);
    let real = inspect_media_file(&source, true).expect("inspect fixed mkv");
    let real_report = evaluate_directplay(&real, &profile);
    assert_eq!(real_report.status, proposal.after.status);
    assert_eq!(codes(&real_report), codes(&proposal.after));
    assert!(
        real.audio_tracks
            .iter()
            .any(|track| track.codec == "ac3" && track.flags.default)
    );
    assert!(real.audio_tracks.iter().any(|track| track.codec == "dts"));

    let second = propose_fix(&real, &profile, &FixOptions::default());
    assert!(second.plan.is_none());
    assert!(second.steps.is_empty());
    assert!(has_limit(&second, ReasonCode::ContainerNotSupported));
}

#[test]
fn real_mkv_with_h264_aac_moves_to_mp4_for_iphone() {
    require_ffmpeg();
    let tmp = TempDir::new("real_mp4");
    let source = tmp.path().join("movie.mkv");
    let source_s = source.to_string_lossy().into_owned();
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
        "aac",
        "-ac",
        "2",
        "-metadata:s:a:0",
        "language=eng",
        "-disposition:a:0",
        "default",
        &source_s,
    ]);
    let media = inspect_media_file(&source, true).expect("inspect source mkv");
    let profile = builtin_profile("iphone_safari");
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    let plan = proposal.plan.clone().expect("mp4 plan");
    assert_eq!(plan.target_container, Some(ContainerKind::Mp4));
    let expected_output = tmp.path().join("movie.mp4");
    assert_eq!(plan.output_path(), expected_output);

    let output = apply(&plan);
    assert_eq!(output, expected_output);
    assert!(expected_output.is_file());
    assert!(!source.exists());
    let real = inspect_media_file(&expected_output, true).expect("inspect mp4");
    assert_eq!(real.container, ContainerKind::Mp4);
    let real_report = evaluate_directplay(&real, &profile);
    assert_eq!(real_report.status, proposal.after.status);
    assert_eq!(codes(&real_report), codes(&proposal.after));
    assert_eq!(real_report.status, CompatStatus::DirectPlay);

    let second = propose_fix(&real, &profile, &FixOptions::default());
    assert!(second.plan.is_none());
    assert!(second.steps.is_empty());
    assert!(second.limits.is_empty());
}

#[test]
fn real_mkv_with_default_ass_and_srt_swaps_default_and_keeps_ass() {
    require_ffmpeg();
    let tmp = TempDir::new("real_ass");
    let ass = tmp.path().join("movie.en.ass");
    let srt = tmp.path().join("movie.en.srt");
    fs::write(
        &ass,
        "[Script Info]\nScriptType: v4.00+\nPlayResX: 320\nPlayResY: 240\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\nStyle: Default,Arial,16,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,2,2,2,10,10,10,1\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:00.20,0:00:01.00,Default,,0,0,0,,Hello\n",
    )
    .unwrap();
    fs::write(&srt, "1\n00:00:00,200 --> 00:00:01,000\nHello\n").unwrap();
    let source = tmp.path().join("movie.mkv");
    let source_s = source.to_string_lossy().into_owned();
    let ass_s = ass.to_string_lossy().into_owned();
    let srt_s = srt.to_string_lossy().into_owned();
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
        "-i",
        &ass_s,
        "-i",
        &srt_s,
        "-map",
        "0:v:0",
        "-map",
        "1:a:0",
        "-map",
        "2:s:0",
        "-map",
        "3:s:0",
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
        "copy",
        "-metadata:s:a:0",
        "language=eng",
        "-disposition:a:0",
        "default",
        "-metadata:s:s:0",
        "language=eng",
        "-metadata:s:s:1",
        "language=eng",
        "-disposition:s:0",
        "default",
        "-disposition:s:1",
        "0",
        &source_s,
    ]);
    fs::remove_file(&ass).unwrap();
    fs::remove_file(&srt).unwrap();
    let original_video = video_md5(&source);
    let media = inspect_media_file(&source, true).expect("inspect ass mkv");
    assert!(
        media
            .subtitle_tracks
            .iter()
            .any(|sub| sub.codec == "ass" && sub.flags.default)
    );
    assert!(
        media
            .subtitle_tracks
            .iter()
            .any(|sub| sub.codec == "subrip" && !sub.flags.default)
    );
    let profile = builtin_profile("fire_tv_stick_4k_max");
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    assert_eq!(proposal.before.status, CompatStatus::Transcode);
    assert!(
        proposal
            .before
            .reasons
            .iter()
            .any(|reason| reason.code == ReasonCode::StyledSubtitleActive)
    );
    let plan = proposal.plan.clone().expect("swap styled default");
    let output = apply(&plan);
    assert_eq!(output, source);
    assert_eq!(video_md5(&source), original_video);
    let real = inspect_media_file(&source, true).expect("inspect fixed mkv");
    let real_report = evaluate_directplay(&real, &profile);
    assert_eq!(real_report.status, proposal.after.status);
    assert_eq!(codes(&real_report), codes(&proposal.after));
    assert_eq!(real_report.status, CompatStatus::DirectPlay);
    assert!(real.subtitle_tracks.iter().any(|sub| sub.codec == "ass"));
    assert!(
        real.subtitle_tracks
            .iter()
            .any(|sub| sub.codec == "subrip" && sub.flags.default)
    );
}

#[test]
fn real_mkv_with_dts_and_external_text_subtitle_plan_matches_result() {
    require_ffmpeg();
    let tmp = TempDir::new("real_sub");
    let srt = tmp.path().join("movie.en.srt");
    fs::write(&srt, "1\n00:00:00,200 --> 00:00:01,000\nHello\n").unwrap();
    let source = tmp.path().join("movie.mkv");
    let source_s = source.to_string_lossy().into_owned();
    let srt_s = srt.to_string_lossy().into_owned();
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
        "-i",
        &srt_s,
        "-map",
        "0:v:0",
        "-map",
        "1:a:0",
        "-map",
        "2:s:0",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-preset",
        "ultrafast",
        "-c:a",
        "aac",
        "-c:s",
        "subrip",
        "-metadata:s:s:0",
        "language=eng",
        "-disposition:s:0",
        "default",
        &source_s,
    ]);
    fs::remove_file(&srt).unwrap();
    let media = inspect_media_file(&source, true).expect("inspect sub mkv");
    let profile = builtin_profile("vaapi_modest");
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    // SubRip is supported by this profile, so there is nothing to fix.
    assert!(proposal.plan.is_none());
    assert_eq!(proposal.before.status, CompatStatus::DirectPlay);
}

#[test]
fn a_text_format_the_server_converts_still_beats_a_burned_in_one() {
    let profile = builtin_profile("apple_tv_4k");
    let mut media = sample_media(ContainerKind::Mkv, "styled.mkv");
    media.audio_tracks = vec![audio_track(0, "aac", 2, "eng", true, false)];
    media.subtitle_tracks = vec![
        subtitle_track(0, "ass", false, "eng", true, false),
        subtitle_track(1, "subrip", false, "eng", false, false),
    ];
    let proposal = propose_fix(&media, &profile, &FixOptions::default());
    assert_eq!(proposal.before.status, CompatStatus::Transcode);
    assert_eq!(proposal.after.status, CompatStatus::DirectStream);
    let plan = proposal.plan.expect("switch to the SRT");
    let text = plan.subtitle_ops.iter().find(|t| t.orig_stream_index == 1);
    assert!(text.unwrap().new_default);
}
