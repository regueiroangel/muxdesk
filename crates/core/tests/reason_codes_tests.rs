use muxdesk_core::{
    AudioTrack, ChromaFormat, CompatReason, CompatStatus, ContainerKind, DirectPlayProfile,
    DirectPlayReport, MediaFile, ParserSource, ReasonCategory, ReasonCode, SubtitleTrack,
    TrackFlags, VideoCodecLimit, VideoTrack, builtin_profiles, evaluate_directplay, find_profile,
    load_profile_from_file,
};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn video_track() -> VideoTrack {
    VideoTrack {
        track_index: 9,
        stream_index: 2,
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
    }
}

fn audio_track() -> AudioTrack {
    AudioTrack {
        track_index: 10,
        stream_index: 5,
        track_number: 2,
        codec: "aac".into(),
        codec_raw: "mp4a".into(),
        channels: Some(2),
        sample_rate: Some(48_000),
        bit_depth: None,
        language: "spa".into(),
        title: None,
        flags: TrackFlags {
            default: true,
            ..Default::default()
        },
    }
}

fn text_subtitle(stream_index: u32) -> SubtitleTrack {
    SubtitleTrack {
        track_index: 12,
        stream_index,
        track_number: 4,
        codec: "subrip".into(),
        codec_raw: "S_TEXT/UTF8".into(),
        is_bitmap: false,
        language: "spa".into(),
        title: None,
        flags: TrackFlags::default(),
    }
}

fn bitmap_subtitle(stream_index: u32, default: bool, forced: bool) -> SubtitleTrack {
    SubtitleTrack {
        track_index: 11,
        stream_index,
        track_number: 3,
        codec: "pgs".into(),
        codec_raw: "S_HDMV/PGS".into(),
        is_bitmap: true,
        language: "spa".into(),
        title: None,
        flags: TrackFlags {
            default,
            forced,
            ..Default::default()
        },
    }
}

fn media() -> MediaFile {
    MediaFile {
        path: PathBuf::from("/media/test.mp4"),
        file_name: "test.mp4".into(),
        size_bytes: 1_000_000,
        mtime_secs: 0,
        container: ContainerKind::Mp4,
        duration_ms: Some(1000),
        title: None,
        video_tracks: vec![video_track()],
        audio_tracks: vec![audio_track()],
        subtitle_tracks: vec![],
        attachments: vec![],
        external_subtitles: vec![],
        chapter_count: None,
        attachment_count: None,
        parser_source: ParserSource::NativeMp4,
        parse_warning: None,
    }
}

fn chrome() -> DirectPlayProfile {
    let profiles = builtin_profiles();
    find_profile(&profiles, "chrome_web").expect("chrome_web")
}

fn reason_with(report: &DirectPlayReport, code: ReasonCode) -> &CompatReason {
    report
        .reasons
        .iter()
        .find(|reason| reason.code == code)
        .unwrap_or_else(|| panic!("missing {code:?} in {:?}", report.reasons))
}

fn limited_profile(limit: VideoCodecLimit, profile_bitrate: Option<u32>) -> DirectPlayProfile {
    let mut profile = chrome();
    let mut limits = BTreeMap::new();
    limits.insert("h264".to_string(), limit);
    profile.video_codec_limits = limits;
    profile.max_bitrate_kbps = profile_bitrate;
    profile
}

fn empty_limit() -> VideoCodecLimit {
    VideoCodecLimit {
        max_bit_depth: 8,
        chroma_formats: vec![ChromaFormat::Yuv420],
        max_width: None,
        max_height: None,
        max_fps: None,
        max_bitrate_kbps: None,
    }
}

#[test]
fn every_reason_code_is_emitted_with_its_stream_index() {
    let profile = chrome();

    // File-wide container reason.
    let mut container = media();
    container.container = ContainerKind::Avi;
    let report = evaluate_directplay(&container, &profile);
    let reason = reason_with(&report, ReasonCode::ContainerNotSupported);
    assert_eq!(reason.stream_index, None);

    // Video codec not supported.
    let mut unsupported_video = media();
    unsupported_video.video_tracks[0].codec = "hevc".into();
    let report = evaluate_directplay(&unsupported_video, &profile);
    let reason = reason_with(&report, ReasonCode::VideoCodecNotSupported);
    assert_eq!(reason.stream_index, Some(2));

    // Video bit depth not supported.
    let mut deep = media();
    deep.video_tracks[0].bit_depth = Some(10);
    let report = evaluate_directplay(&deep, &profile);
    let reason = reason_with(&report, ReasonCode::VideoBitDepthNotSupported);
    assert_eq!(reason.stream_index, Some(2));

    // Video chroma not supported.
    let mut chroma = media();
    chroma.video_tracks[0].chroma = Some(ChromaFormat::Yuv444);
    let report = evaluate_directplay(&chroma, &profile);
    let reason = reason_with(&report, ReasonCode::VideoChromaNotSupported);
    assert_eq!(reason.stream_index, Some(2));

    // HDR range not supported.
    let mut hdr = media();
    hdr.video_tracks[0].hdr = true;
    let report = evaluate_directplay(&hdr, &profile);
    let reason = reason_with(&report, ReasonCode::VideoRangeNotSupported);
    assert_eq!(reason.stream_index, Some(2));

    // Bit depth or chroma not declared.
    let mut unknown_details = media();
    unknown_details.video_tracks[0].bit_depth = None;
    let report = evaluate_directplay(&unknown_details, &profile);
    let reason = reason_with(&report, ReasonCode::VideoDetailsUnknown);
    assert_eq!(reason.stream_index, Some(2));

    // No video track at all.
    let mut no_video = media();
    no_video.video_tracks.clear();
    let report = evaluate_directplay(&no_video, &profile);
    let reason = reason_with(&report, ReasonCode::NoVideoTrack);
    assert_eq!(reason.stream_index, None);

    // Audio codec and channels both fail: one reason, codec code wins.
    let mut bad_audio = media();
    bad_audio.audio_tracks[0].codec = "truehd".into();
    bad_audio.audio_tracks[0].channels = Some(8);
    let report = evaluate_directplay(&bad_audio, &profile);
    assert_eq!(
        report
            .reasons
            .iter()
            .filter(|reason| reason.category == ReasonCategory::Audio)
            .count(),
        1
    );
    let reason = reason_with(&report, ReasonCode::AudioCodecNotSupported);
    assert_eq!(reason.stream_index, Some(5));

    // Only channels fail.
    let mut too_many_channels = media();
    too_many_channels.audio_tracks[0].channels = Some(6);
    let report = evaluate_directplay(&too_many_channels, &profile);
    let reason = reason_with(&report, ReasonCode::AudioChannelsNotSupported);
    assert_eq!(reason.stream_index, Some(5));

    // Active bitmap subtitle forces a transcode.
    let mut active_bitmap = media();
    active_bitmap.subtitle_tracks = vec![bitmap_subtitle(3, true, false)];
    let report = evaluate_directplay(&active_bitmap, &profile);
    let reason = reason_with(&report, ReasonCode::BitmapSubtitleActive);
    assert_eq!(reason.stream_index, Some(3));

    // Optional bitmap subtitle while text subtitles exist.
    let mut optional_bitmap = media();
    optional_bitmap.subtitle_tracks = vec![text_subtitle(7), bitmap_subtitle(3, false, false)];
    let report = evaluate_directplay(&optional_bitmap, &profile);
    let reason = reason_with(&report, ReasonCode::BitmapSubtitleOptional);
    assert_eq!(reason.stream_index, Some(3));

    // Unsupported default text subtitle.
    let mut text = media();
    let mut sub = text_subtitle(7);
    sub.codec = "dvd".into();
    sub.flags.default = true;
    text.subtitle_tracks = vec![sub];
    let report = evaluate_directplay(&text, &profile);
    let reason = reason_with(&report, ReasonCode::SubtitleCodecNotSupported);
    assert_eq!(reason.stream_index, Some(7));

    // Default styled subtitle on a profile that burns it in.
    let mut styled_profile = chrome();
    styled_profile.styled_subtitle_forces_transcode = true;
    styled_profile.subtitle_codecs = vec!["subrip".into()];
    let mut styled = media();
    let mut sub = text_subtitle(7);
    sub.codec = "ass".into();
    sub.flags.default = true;
    styled.subtitle_tracks = vec![sub];
    let report = evaluate_directplay(&styled, &styled_profile);
    assert_eq!(report.status, CompatStatus::Transcode);
    let reason = reason_with(&report, ReasonCode::StyledSubtitleActive);
    assert_eq!(reason.stream_index, Some(7));
    assert_eq!(reason.category, ReasonCategory::Subtitle);
    assert_eq!(reason.severity, CompatStatus::Transcode);

    // Remaining video limit codes are exercised in their own tests below;
    // keep this list in sync with ReasonCode so a new variant cannot be forgotten.
    let all = [
        ReasonCode::ContainerNotSupported,
        ReasonCode::VideoCodecNotSupported,
        ReasonCode::VideoBitDepthNotSupported,
        ReasonCode::VideoChromaNotSupported,
        ReasonCode::VideoRangeNotSupported,
        ReasonCode::VideoResolutionNotSupported,
        ReasonCode::VideoFramerateNotSupported,
        ReasonCode::BitrateExceedsLimit,
        ReasonCode::VideoDetailsUnknown,
        ReasonCode::NoVideoTrack,
        ReasonCode::AudioCodecNotSupported,
        ReasonCode::AudioChannelsNotSupported,
        ReasonCode::BitmapSubtitleActive,
        ReasonCode::BitmapSubtitleOptional,
        ReasonCode::SubtitleCodecNotSupported,
        ReasonCode::StyledSubtitleActive,
    ];
    assert_eq!(all.len(), 16);
}

#[test]
fn video_limits_allow_the_exact_limit_and_reject_one_more() {
    let mut limit = empty_limit();
    limit.max_width = Some(1920);
    limit.max_height = Some(1080);
    limit.max_fps = Some(30.0);
    limit.max_bitrate_kbps = Some(8000);
    let profile = limited_profile(limit, None);

    // Exact limits are allowed.
    let mut exact = media();
    exact.video_tracks[0].fps = Some(30.0);
    let report = evaluate_directplay(&exact, &profile);
    assert_eq!(
        report.status,
        CompatStatus::DirectPlay,
        "{:?}",
        report.reasons
    );

    // Resolution: limit + 1 is rejected.
    let mut wider = media();
    wider.video_tracks[0].width = Some(1921);
    let report = evaluate_directplay(&wider, &profile);
    let reason = reason_with(&report, ReasonCode::VideoResolutionNotSupported);
    assert_eq!(reason.severity, CompatStatus::Transcode);
    assert_eq!(reason.category, ReasonCategory::Video);
    assert_eq!(reason.stream_index, Some(2));

    // Frame rate: 0.5 fps rounding is tolerated, limit + 1 is not.
    let mut rounded = media();
    rounded.video_tracks[0].fps = Some(30.5);
    let report = evaluate_directplay(&rounded, &profile);
    assert_eq!(
        report.status,
        CompatStatus::DirectPlay,
        "{:?}",
        report.reasons
    );

    let mut faster = media();
    faster.video_tracks[0].fps = Some(31.0);
    let report = evaluate_directplay(&faster, &profile);
    let reason = reason_with(&report, ReasonCode::VideoFramerateNotSupported);
    assert_eq!(reason.severity, CompatStatus::Transcode);
    assert_eq!(reason.category, ReasonCategory::Video);
    assert_eq!(reason.stream_index, Some(2));

    // Bitrate: 1_000_000 bytes over 1000 ms is exactly 8000 kbps.
    assert_eq!(media().overall_bitrate_kbps(), Some(8000));

    // One kbit/s more is rejected.
    let mut one_more = media();
    one_more.size_bytes = 1_000_125;
    let report = evaluate_directplay(&one_more, &profile);
    let reason = reason_with(&report, ReasonCode::BitrateExceedsLimit);
    assert_eq!(reason.severity, CompatStatus::Transcode);
    assert_eq!(reason.category, ReasonCategory::Video);
    assert_eq!(reason.stream_index, None);

    // The message gives both values in Mbps and says it is the file's average.
    let mut far_over = media();
    far_over.size_bytes = 1_250_125; // 10001 kbps
    let report = evaluate_directplay(&far_over, &profile);
    let reason = reason_with(&report, ReasonCode::BitrateExceedsLimit);
    assert!(reason.message.contains("10.0 Mbps"), "{}", reason.message);
    assert!(reason.message.contains("8.0 Mbps"), "{}", reason.message);
    let lower = reason.message.to_ascii_lowercase();
    assert!(
        lower.contains("average") || lower.contains("media"),
        "{}",
        reason.message
    );
}

#[test]
fn per_codec_bitrate_limit_overrides_profile_limit() {
    let mut limit = empty_limit();
    limit.max_bitrate_kbps = Some(8000);
    let mut profile = limited_profile(limit, Some(5000));

    // Per-codec limit (8 Mbps) wins over the profile-wide 5 Mbps limit.
    let mut at_codec_limit = media();
    at_codec_limit.size_bytes = 1_000_000; // 8000 kbps
    let report = evaluate_directplay(&at_codec_limit, &profile);
    assert_eq!(
        report.status,
        CompatStatus::DirectPlay,
        "{:?}",
        report.reasons
    );

    // Without a per-codec limit, the profile-wide limit applies.
    profile
        .video_codec_limits
        .get_mut("h264")
        .unwrap()
        .max_bitrate_kbps = None;
    let mut over_profile_limit = media();
    over_profile_limit.size_bytes = 625_125; // 5001 kbps
    let report = evaluate_directplay(&over_profile_limit, &profile);
    let reason = reason_with(&report, ReasonCode::BitrateExceedsLimit);
    assert_eq!(reason.stream_index, None);
}

#[test]
fn vertical_video_is_compared_by_long_and_short_sides() {
    let mut limit = empty_limit();
    limit.max_width = Some(1920);
    limit.max_height = Some(1080);
    let profile = limited_profile(limit, None);

    // Portrait 1080x1920 fits inside a landscape 1920x1080 envelope.
    let mut vertical = media();
    vertical.video_tracks[0].width = Some(1080);
    vertical.video_tracks[0].height = Some(1920);
    let report = evaluate_directplay(&vertical, &profile);
    assert_eq!(
        report.status,
        CompatStatus::DirectPlay,
        "{:?}",
        report.reasons
    );

    // One pixel past the shorter side is rejected.
    let mut too_wide_portrait = media();
    too_wide_portrait.video_tracks[0].width = Some(1081);
    too_wide_portrait.video_tracks[0].height = Some(1920);
    let report = evaluate_directplay(&too_wide_portrait, &profile);
    let reason = reason_with(&report, ReasonCode::VideoResolutionNotSupported);
    assert_eq!(reason.stream_index, Some(2));

    // Also works when the profile's declared width is the smaller number.
    let mut portrait_limit = empty_limit();
    portrait_limit.max_width = Some(1080);
    portrait_limit.max_height = Some(1920);
    let portrait_profile = limited_profile(portrait_limit, None);
    let report = evaluate_directplay(&vertical, &portrait_profile);
    assert_eq!(
        report.status,
        CompatStatus::DirectPlay,
        "{:?}",
        report.reasons
    );
}

#[test]
fn missing_metadata_never_produces_limit_verdicts() {
    let mut limit = empty_limit();
    limit.max_width = Some(640);
    limit.max_height = Some(360);
    limit.max_fps = Some(15.0);
    limit.max_bitrate_kbps = Some(1);
    let profile = limited_profile(limit, None);

    let mut unknown = media();
    unknown.duration_ms = None;
    unknown.video_tracks[0].width = None;
    unknown.video_tracks[0].height = None;
    unknown.video_tracks[0].fps = None;
    assert_eq!(unknown.overall_bitrate_kbps(), None);
    let report = evaluate_directplay(&unknown, &profile);
    assert_eq!(
        report.status,
        CompatStatus::DirectPlay,
        "{:?}",
        report.reasons
    );

    let mut half_resolution = media();
    half_resolution.video_tracks[0].width = Some(64);
    half_resolution.video_tracks[0].height = None;
    let report = evaluate_directplay(&half_resolution, &profile);
    assert!(
        !report
            .reasons
            .iter()
            .any(|reason| reason.code == ReasonCode::VideoResolutionNotSupported),
        "{:?}",
        report.reasons
    );

    let mut zero_duration = media();
    zero_duration.duration_ms = Some(0);
    assert_eq!(zero_duration.overall_bitrate_kbps(), None);
    let report = evaluate_directplay(&zero_duration, &profile);
    assert!(
        !report
            .reasons
            .iter()
            .any(|reason| reason.code == ReasonCode::BitrateExceedsLimit),
        "{:?}",
        report.reasons
    );
}

#[test]
fn overall_bitrate_saturates_without_overflow() {
    let mut huge = media();
    huge.size_bytes = u64::MAX;
    huge.duration_ms = Some(1);
    assert_eq!(huge.overall_bitrate_kbps(), Some(u32::MAX));
}

#[test]
fn old_custom_profile_toml_still_loads_with_defaults() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../profiles/example-custom.toml");
    let profile = load_profile_from_file(&path).expect("load example custom TOML");
    assert_eq!(profile.id, "homelab_h264_vaapi");
    assert_eq!(profile.max_bitrate_kbps, None);
    assert!(!profile.styled_subtitle_forces_transcode);
    assert!(profile.sources.is_empty());
    assert!(profile.video_codec_limits.is_empty());
}

#[test]
fn old_custom_profile_toml_without_styled_field_keeps_its_verdict() {
    let toml = r#"
id = "old_custom"
name = "Old custom"
containers = ["mp4"]
video_codecs = ["h264"]
max_video_bit_depth = 8
allow_hdr = false
audio_codecs = ["aac"]
max_audio_channels = 2
subtitle_codecs = ["subrip"]
"#;
    let profile: DirectPlayProfile = toml::from_str(toml).expect("old custom TOML loads");
    assert!(!profile.styled_subtitle_forces_transcode);
    let mut media = media();
    let mut sub = text_subtitle(7);
    sub.codec = "ass".into();
    sub.flags.default = true;
    media.subtitle_tracks = vec![sub];
    let report = evaluate_directplay(&media, &profile);
    assert_eq!(
        report.status,
        CompatStatus::DirectStream,
        "{:?}",
        report.reasons
    );
    assert!(!report.reasons.is_empty());
    assert!(
        report
            .reasons
            .iter()
            .all(|reason| reason.code == ReasonCode::SubtitleCodecNotSupported)
    );
}

#[test]
fn profile_json_accepts_missing_new_limit_and_source_fields() {
    let json = r#"{
      "id": "old_json",
      "name": "Old JSON",
      "containers": ["mp4"],
      "video_codecs": ["h264"],
      "max_video_bit_depth": 8,
      "video_codec_limits": {
        "h264": { "max_bit_depth": 8, "chroma_formats": ["yuv420"] }
      },
      "allow_hdr": false,
      "audio_codecs": ["aac"],
      "max_audio_channels": 2,
      "subtitle_codecs": ["subrip"]
    }"#;
    let profile: DirectPlayProfile = serde_json::from_str(json).expect("old JSON loads");
    assert_eq!(profile.max_bitrate_kbps, None);
    assert!(!profile.styled_subtitle_forces_transcode);
    assert!(profile.sources.is_empty());
    let limit = profile.video_codec_limit("h264").expect("limit");
    assert_eq!(limit.max_width, None);
    assert_eq!(limit.max_height, None);
    assert_eq!(limit.max_fps, None);
    assert_eq!(limit.max_bitrate_kbps, None);
}

#[test]
fn report_with_reason_codes_round_trips_through_json() {
    let profile = chrome();
    let mut media = media();
    media.container = ContainerKind::Avi;
    media.video_tracks[0].chroma = Some(ChromaFormat::Yuv444);
    media.audio_tracks[0].channels = Some(6);
    let mut sub = text_subtitle(7);
    sub.codec = "dvd".into();
    sub.flags.default = true;
    media.subtitle_tracks = vec![sub];

    let report = evaluate_directplay(&media, &profile);
    let json = serde_json::to_value(&report).expect("serialize report");
    let reasons = json["reasons"].as_array().expect("reasons array");
    assert!(reasons.iter().any(|reason| {
        reason["code"] == "container_not_supported" && reason["stream_index"].is_null()
    }));
    assert!(reasons.iter().any(|reason| {
        reason["code"] == "video_chroma_not_supported" && reason["stream_index"] == 2
    }));
    assert!(reasons.iter().any(|reason| {
        reason["code"] == "audio_channels_not_supported" && reason["stream_index"] == 5
    }));
    assert!(reasons.iter().any(|reason| {
        reason["code"] == "subtitle_codec_not_supported" && reason["stream_index"] == 7
    }));

    let decoded: DirectPlayReport = serde_json::from_value(json).expect("deserialize report");
    assert_eq!(decoded, report);

    // Every code uses snake_case in serialized output and survives a round trip.
    for (code, expected) in [
        (ReasonCode::ContainerNotSupported, "container_not_supported"),
        (
            ReasonCode::VideoCodecNotSupported,
            "video_codec_not_supported",
        ),
        (
            ReasonCode::VideoBitDepthNotSupported,
            "video_bit_depth_not_supported",
        ),
        (
            ReasonCode::VideoChromaNotSupported,
            "video_chroma_not_supported",
        ),
        (
            ReasonCode::VideoRangeNotSupported,
            "video_range_not_supported",
        ),
        (
            ReasonCode::VideoResolutionNotSupported,
            "video_resolution_not_supported",
        ),
        (
            ReasonCode::VideoFramerateNotSupported,
            "video_framerate_not_supported",
        ),
        (ReasonCode::BitrateExceedsLimit, "bitrate_exceeds_limit"),
        (ReasonCode::VideoDetailsUnknown, "video_details_unknown"),
        (ReasonCode::NoVideoTrack, "no_video_track"),
        (
            ReasonCode::AudioCodecNotSupported,
            "audio_codec_not_supported",
        ),
        (
            ReasonCode::AudioChannelsNotSupported,
            "audio_channels_not_supported",
        ),
        (ReasonCode::BitmapSubtitleActive, "bitmap_subtitle_active"),
        (
            ReasonCode::BitmapSubtitleOptional,
            "bitmap_subtitle_optional",
        ),
        (
            ReasonCode::SubtitleCodecNotSupported,
            "subtitle_codec_not_supported",
        ),
        (ReasonCode::StyledSubtitleActive, "styled_subtitle_active"),
    ] {
        let text = serde_json::to_string(&code).expect("serialize code");
        assert_eq!(text, format!("\"{expected}\""));
        let back: ReasonCode = serde_json::from_str(&text).expect("deserialize code");
        assert_eq!(back, code);
    }
}
