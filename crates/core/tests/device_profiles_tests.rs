use muxdesk_core::{
    AudioTrack, ChromaFormat, CompatStatus, ContainerKind, DirectPlayProfile, MediaFile,
    ParserSource, ReasonCategory, ReasonCode, SubtitleTrack, TrackFlags, VideoTrack,
    builtin_profiles, evaluate_directplay, find_profile,
};
use std::path::PathBuf;

/// Video codec names the muxdesk parsers really produce
/// (parser/ebml.rs, parser/mp4.rs and parser/mod.rs).
const PARSER_VIDEO_CODECS: &[&str] = &["h264", "hevc", "av1", "vp9", "vp8", "mpeg2", "mpeg4"];
/// Audio codec names the parsers produce.
const PARSER_AUDIO_CODECS: &[&str] = &[
    "aac", "ac3", "eac3", "opus", "flac", "truehd", "mp3", "mp2", "vorbis", "dts", "pcm",
];
/// Subtitle codec names the parsers produce (text and bitmap).
const PARSER_SUBTITLE_CODECS: &[&str] = &[
    "subrip", "ass", "ssa", "webvtt", "mov_text", "pgs", "vobsub", "dvbsub",
];
/// Container names the parsers produce (`ContainerKind::as_str`).
const PARSER_CONTAINERS: &[&str] = &["mkv", "webm", "mp4", "m4v", "mov", "avi", "ts"];

const NEW_PROFILE_IDS: &[&str] = &[
    "apple_tv_4k",
    "chromecast_gtv_4k",
    "chromecast_3rd_gen",
    "fire_tv_stick_4k_max",
    "lg_webos_uhd",
    "samsung_tizen_uhd",
];

fn new_profile(id: &str) -> DirectPlayProfile {
    let profiles = builtin_profiles();
    find_profile(&profiles, id).expect("new profile exists")
}

/// Test media with the codec/container names the parsers really produce.
#[allow(clippy::too_many_arguments)]
fn media_file(
    container: ContainerKind,
    codec: &str,
    bit_depth: u8,
    width: u32,
    height: u32,
    fps: f32,
    audio_codec: &str,
    channels: u8,
    size_bytes: u64,
) -> MediaFile {
    MediaFile {
        path: PathBuf::from("/media/sample.mkv"),
        file_name: "sample.mkv".into(),
        size_bytes,
        mtime_secs: 0,
        container,
        duration_ms: Some(1000),
        title: None,
        video_tracks: vec![VideoTrack {
            track_index: 0,
            stream_index: 0,
            track_number: 1,
            codec: codec.into(),
            codec_raw: codec.into(),
            width: Some(width),
            height: Some(height),
            bit_depth: Some(bit_depth),
            chroma: Some(ChromaFormat::Yuv420),
            hdr: false,
            fps: Some(fps),
            language: "und".into(),
            title: None,
            flags: TrackFlags::default(),
        }],
        audio_tracks: vec![AudioTrack {
            track_index: 1,
            stream_index: 1,
            track_number: 2,
            codec: audio_codec.into(),
            codec_raw: audio_codec.into(),
            channels: Some(channels),
            sample_rate: Some(48_000),
            bit_depth: None,
            language: "und".into(),
            title: None,
            flags: TrackFlags::default(),
        }],
        subtitle_tracks: vec![],
        attachments: vec![],
        external_subtitles: vec![],
        chapter_count: None,
        attachment_count: None,
        parser_source: ParserSource::NativeEbml,
        parse_warning: None,
    }
}

fn bitmap_subtitle() -> SubtitleTrack {
    SubtitleTrack {
        track_index: 2,
        stream_index: 2,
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
    }
}

fn text_subtitle(codec: &str) -> SubtitleTrack {
    SubtitleTrack {
        codec: codec.into(),
        codec_raw: codec.into(),
        is_bitmap: false,
        ..bitmap_subtitle()
    }
}

fn reason_codes(report: &muxdesk_core::DirectPlayReport) -> Vec<ReasonCode> {
    report.reasons.iter().map(|reason| reason.code).collect()
}

fn has_reason(report: &muxdesk_core::DirectPlayReport, code: ReasonCode) -> bool {
    report.reasons.iter().any(|reason| reason.code == code)
}

/// The four legacy profiles keep their positions and stay untouched.
#[test]
fn legacy_profiles_come_first_and_keep_their_shape() {
    let profiles = builtin_profiles();
    let legacy: Vec<&str> = profiles[..4].iter().map(|p| p.id.as_str()).collect();
    assert_eq!(
        legacy,
        ["chrome_web", "iphone_safari", "generic_tv", "vaapi_modest"]
    );
    for profile in &profiles[..4] {
        assert!(profile.sources.is_empty(), "{}", profile.id);
        assert!(
            !NEW_PROFILE_IDS.contains(&profile.id.as_str()),
            "{}",
            profile.id
        );
    }
}

/// Every new profile fills only fields the parsers name and the parsers really
/// produce: codecs, containers and subtitle formats must be from that set.
#[test]
fn codec_and_container_names_come_from_the_parsers() {
    for id in NEW_PROFILE_IDS {
        let profile = new_profile(id);
        for codec in &profile.video_codecs {
            assert!(
                PARSER_VIDEO_CODECS.contains(&codec.as_str()),
                "{id}: unknown video codec {codec}"
            );
        }
        for codec in &profile.audio_codecs {
            assert!(
                PARSER_AUDIO_CODECS.contains(&codec.as_str()),
                "{id}: unknown audio codec {codec}"
            );
        }
        for codec in &profile.subtitle_codecs {
            assert!(
                PARSER_SUBTITLE_CODECS.contains(&codec.as_str()),
                "{id}: unknown subtitle codec {codec}"
            );
        }
        for codec in profile.video_codec_limits.keys() {
            assert!(
                PARSER_VIDEO_CODECS.contains(&codec.as_str()),
                "{id}: unknown limited video codec {codec}"
            );
        }
        for container in &profile.containers {
            assert!(
                PARSER_CONTAINERS.contains(&container.as_str()),
                "{id}: unknown container {container}"
            );
        }
    }
}

/// Field paths walked for the source rule below.
fn filled_fields(profile: &DirectPlayProfile) -> Vec<String> {
    let mut fields = Vec::new();
    if !profile.containers.is_empty() {
        fields.push("containers".to_string());
    }
    if !profile.video_codecs.is_empty() {
        fields.push("video_codecs".to_string());
    }
    for (codec, limit) in &profile.video_codec_limits {
        fields.push(format!("video_codec_limits.{codec}.max_bit_depth"));
        if !limit.chroma_formats.is_empty() {
            fields.push(format!("video_codec_limits.{codec}.chroma_formats"));
        }
        if limit.max_width.is_some() {
            fields.push(format!("video_codec_limits.{codec}.max_width"));
        }
        if limit.max_height.is_some() {
            fields.push(format!("video_codec_limits.{codec}.max_height"));
        }
        if limit.max_fps.is_some() {
            fields.push(format!("video_codec_limits.{codec}.max_fps"));
        }
        if limit.max_bitrate_kbps.is_some() {
            fields.push(format!("video_codec_limits.{codec}.max_bitrate_kbps"));
        }
    }
    fields.push("max_video_bit_depth".to_string());
    fields.push("allow_hdr".to_string());
    if !profile.audio_codecs.is_empty() {
        fields.push("audio_codecs".to_string());
    }
    fields.push("max_audio_channels".to_string());
    if !profile.subtitle_codecs.is_empty() {
        fields.push("subtitle_codecs".to_string());
    }
    fields.push("bitmap_subtitle_forces_transcode".to_string());
    fields.push("styled_subtitle_forces_transcode".to_string());
    if profile.max_bitrate_kbps.is_some() {
        fields.push("max_bitrate_kbps".to_string());
    }
    fields
}

/// Every filled field of every new profile has at least one source with an
/// https URL. Legacy profiles are excluded: they predate the sources rule.
#[test]
fn every_filled_field_of_new_profiles_has_an_https_source() {
    for id in NEW_PROFILE_IDS {
        let profile = new_profile(id);
        for field in filled_fields(&profile) {
            let matching = profile
                .sources
                .iter()
                .filter(|source| source.field == field)
                .count();
            assert!(
                matching > 0,
                "{id}: field {field} has no ProfileSource; sources: {:?}",
                profile
                    .sources
                    .iter()
                    .map(|s| s.field.as_str())
                    .collect::<Vec<_>>()
            );
            for source in profile.sources.iter().filter(|s| s.field == field) {
                assert!(
                    source.url.starts_with("https://"),
                    "{id}: field {field} has a non-https source {}",
                    source.url
                );
                assert!(!source.note.trim().is_empty(), "{id}: {field} has no note");
            }
        }
        // No leftovers either: a source must point to a field that is filled.
        let filled = filled_fields(&profile);
        for source in &profile.sources {
            assert!(
                filled.contains(&source.field),
                "{id}: source for the empty field {}",
                source.field
            );
        }
        // Every codec has its limits, and no limit belongs to an unlisted codec.
        let mut codecs = profile.video_codecs.clone();
        codecs.sort();
        let limited: Vec<String> = profile.video_codec_limits.keys().cloned().collect();
        assert_eq!(codecs, limited, "{id}");
    }
}

/// Queries used today still resolve the same way, and the new ids resolve too.
#[test]
fn lookup_queries_find_the_expected_profiles() {
    let profiles = builtin_profiles();
    let assert_lookup = |query: &str, expected: &str| {
        assert_eq!(
            find_profile(&profiles, query).map(|p| p.id),
            Some(expected.to_string()),
            "query {query}"
        );
    };
    assert_lookup("chrome_web", "chrome_web");
    assert_lookup("generic_tv", "generic_tv");
    assert_lookup("vaapi_modest", "vaapi_modest");
    assert_lookup("iphone_safari", "iphone_safari");
    assert_lookup("apple_tv", "apple_tv_4k");
    assert_lookup("apple_tv_4k", "apple_tv_4k");
    // Short queries that worked before the new profiles were added.
    assert_lookup("tv", "generic_tv");
    assert_lookup("TV Gen", "generic_tv");
    assert_lookup("chrome", "chrome_web");
    assert_lookup("web", "chrome_web");
    assert_lookup("safari", "iphone_safari");
    assert_lookup("iphone", "iphone_safari");
    assert_lookup("vaapi", "vaapi_modest");
    // Substring matching picks the first listed Chromecast profile.
    assert_lookup("chromecast", "chromecast_gtv_4k");
    assert_lookup("chromecast_3rd_gen", "chromecast_3rd_gen");
    assert_lookup("fire_tv", "fire_tv_stick_4k_max");
    assert_lookup("lg_webos", "lg_webos_uhd");
    assert_lookup("samsung_tizen", "samsung_tizen_uhd");
}

/// Each new profile direct-plays one researched file and flags another with
/// the expected reason.
#[test]
fn each_new_profile_plays_one_file_and_flags_another() {
    for id in NEW_PROFILE_IDS {
        let profile = new_profile(id);
        let (direct, (negative, expected)) = match *id {
            "apple_tv_4k" => (
                media_file(
                    ContainerKind::Mp4,
                    "hevc",
                    10,
                    3840,
                    2160,
                    60.0,
                    "ac3",
                    6,
                    1_000_000,
                ),
                (
                    media_file(
                        ContainerKind::Mp4,
                        "vp9",
                        8,
                        1920,
                        1080,
                        30.0,
                        "aac",
                        2,
                        1_000_000,
                    ),
                    ReasonCode::VideoCodecNotSupported,
                ),
            ),
            "chromecast_gtv_4k" => (
                media_file(
                    ContainerKind::Mp4,
                    "hevc",
                    10,
                    3840,
                    2160,
                    60.0,
                    "aac",
                    2,
                    1_000_000,
                ),
                (
                    media_file(
                        ContainerKind::Mp4,
                        "hevc",
                        10,
                        3840,
                        2160,
                        120.0,
                        "aac",
                        2,
                        1_000_000,
                    ),
                    ReasonCode::VideoFramerateNotSupported,
                ),
            ),
            "chromecast_3rd_gen" => (
                media_file(
                    ContainerKind::Mp4,
                    "h264",
                    8,
                    1920,
                    1080,
                    60.0,
                    "aac",
                    2,
                    1_000_000,
                ),
                (
                    media_file(
                        ContainerKind::Mp4,
                        "hevc",
                        10,
                        3840,
                        2160,
                        60.0,
                        "aac",
                        2,
                        1_000_000,
                    ),
                    ReasonCode::VideoCodecNotSupported,
                ),
            ),
            "fire_tv_stick_4k_max" => (
                media_file(
                    ContainerKind::Mkv,
                    "hevc",
                    10,
                    3840,
                    2160,
                    60.0,
                    "aac",
                    8,
                    4_375_000,
                ),
                (
                    media_file(
                        ContainerKind::Mkv,
                        "mpeg2",
                        8,
                        3840,
                        2160,
                        60.0,
                        "aac",
                        2,
                        1_000_000,
                    ),
                    ReasonCode::VideoResolutionNotSupported,
                ),
            ),
            "lg_webos_uhd" => (
                media_file(
                    ContainerKind::Mkv,
                    "hevc",
                    10,
                    3840,
                    2160,
                    60.0,
                    "eac3",
                    6,
                    7_500_000,
                ),
                (
                    media_file(
                        ContainerKind::Mkv,
                        "vp8",
                        8,
                        3840,
                        2160,
                        60.0,
                        "aac",
                        2,
                        1_000_000,
                    ),
                    ReasonCode::VideoCodecNotSupported,
                ),
            ),
            "samsung_tizen_uhd" => (
                media_file(
                    ContainerKind::Mkv,
                    "hevc",
                    10,
                    3840,
                    2160,
                    60.0,
                    "eac3",
                    6,
                    6_250_000,
                ),
                (
                    media_file(
                        ContainerKind::Mkv,
                        "mpeg2",
                        8,
                        3840,
                        2160,
                        60.0,
                        "aac",
                        2,
                        1_000_000,
                    ),
                    ReasonCode::VideoResolutionNotSupported,
                ),
            ),
            other => unreachable!("unknown profile {other}"),
        };
        let report = evaluate_directplay(&direct, &profile);
        assert_eq!(
            report.status,
            CompatStatus::DirectPlay,
            "{id}: expected direct play, got {:?}",
            report.reasons
        );
        let report = evaluate_directplay(&negative, &profile);
        assert_eq!(
            report.status,
            CompatStatus::Transcode,
            "{id}: expected transcode, got {:?}",
            report.reasons
        );
        assert!(
            has_reason(&report, expected),
            "{id}: expected reason {expected:?}, got {:?}",
            report.reasons
        );
    }
}

/// A default PGS subtitle forces a transcode, except on Fire TV, whose Jellyfin
/// client draws PGS, VobSub and DVB subtitles itself.
#[test]
fn bitmap_subtitles_force_a_transcode_on_new_profiles() {
    for id in NEW_PROFILE_IDS {
        let profile = new_profile(id);
        let mut media = media_file(
            ContainerKind::Mp4,
            "h264",
            8,
            1920,
            1080,
            30.0,
            "aac",
            2,
            1_000_000,
        );
        media.subtitle_tracks = vec![bitmap_subtitle()];
        let report = evaluate_directplay(&media, &profile);
        if *id == "fire_tv_stick_4k_max" {
            assert_eq!(report.status, CompatStatus::DirectPlay, "{id}");
            continue;
        }
        assert_eq!(report.status, CompatStatus::Transcode, "{id}");
        assert!(
            has_reason(&report, ReasonCode::BitmapSubtitleActive),
            "{id}: got {:?}",
            report.reasons
        );
    }
}

/// A default ASS/SSA subtitle is burned in only where the profile says so.
#[test]
fn styled_subtitles_force_a_transcode_only_where_configured() {
    let media_with_sub = |codec: &str, default: bool| {
        let mut media = media_file(
            ContainerKind::Mp4,
            "h264",
            8,
            1920,
            1080,
            30.0,
            "aac",
            2,
            1_000_000,
        );
        let mut sub = text_subtitle(codec);
        sub.flags.default = default;
        media.subtitle_tracks = vec![sub];
        media
    };

    for id in [
        "chromecast_gtv_4k",
        "chromecast_3rd_gen",
        "fire_tv_stick_4k_max",
        "apple_tv_4k",
    ] {
        let profile = new_profile(id);
        assert!(profile.styled_subtitle_forces_transcode, "{id}");
        for codec in ["ass", "ssa"] {
            let report = evaluate_directplay(&media_with_sub(codec, true), &profile);
            assert_eq!(report.status, CompatStatus::Transcode, "{id}/{codec}");
            let reason = report
                .reasons
                .iter()
                .find(|reason| reason.code == ReasonCode::StyledSubtitleActive)
                .unwrap_or_else(|| panic!("{id}/{codec}: {:?}", report.reasons));
            assert_eq!(reason.category, ReasonCategory::Subtitle, "{id}/{codec}");
            assert_eq!(reason.severity, CompatStatus::Transcode, "{id}/{codec}");
            assert_eq!(reason.stream_index, Some(2), "{id}/{codec}");
            assert!(reason.message.contains(&codec.to_ascii_uppercase()));

            let inactive = evaluate_directplay(&media_with_sub(codec, false), &profile);
            assert_eq!(
                inactive.status,
                CompatStatus::DirectPlay,
                "{id}/{codec} inactive: {:?}",
                inactive.reasons
            );
            assert!(inactive.reasons.is_empty(), "{id}/{codec} inactive");
        }
    }

    // LG and Samsung list ASS/SSA: their verdict does not change.
    for id in ["lg_webos_uhd", "samsung_tizen_uhd"] {
        let profile = new_profile(id);
        assert!(!profile.styled_subtitle_forces_transcode, "{id}");
        let report = evaluate_directplay(&media_with_sub("ass", true), &profile);
        assert_eq!(
            report.status,
            CompatStatus::DirectPlay,
            "{id}: {:?}",
            report.reasons
        );
        assert!(report.reasons.is_empty(), "{id}");
    }

    // Legacy profiles keep the old behavior too.
    for id in ["chrome_web", "iphone_safari", "generic_tv", "vaapi_modest"] {
        assert!(!new_profile(id).styled_subtitle_forces_transcode, "{id}");
    }
}

/// The documented per-codec bitrate limits bite exactly at the limit and one
/// step over it: the overall file bitrate is checked against the limit of the
/// primary video codec.
#[test]
fn bitrate_limits_bite_at_and_just_over_the_limit() {
    // Fire TV Stick 4K Max: HEVC up to 35 Mbps. 1 second of 35_000 kbps.
    let fire = new_profile("fire_tv_stick_4k_max");
    let just_under = media_file(
        ContainerKind::Mkv,
        "hevc",
        10,
        3840,
        2160,
        60.0,
        "aac",
        8,
        35_000 * 125,
    );
    assert_eq!(
        evaluate_directplay(&just_under, &fire).status,
        CompatStatus::DirectPlay
    );
    let just_over = media_file(
        ContainerKind::Mkv,
        "hevc",
        10,
        3840,
        2160,
        60.0,
        "aac",
        8,
        35_000 * 125 + 125,
    );
    let report = evaluate_directplay(&just_over, &fire);
    assert_eq!(report.status, CompatStatus::Transcode);
    assert!(has_reason(&report, ReasonCode::BitrateExceedsLimit));

    // LG webOS 4K: HEVC up to 60 Mbps.
    let lg = new_profile("lg_webos_uhd");
    let just_under = media_file(
        ContainerKind::Mkv,
        "hevc",
        10,
        3840,
        2160,
        60.0,
        "eac3",
        6,
        60_000 * 125,
    );
    assert_eq!(
        evaluate_directplay(&just_under, &lg).status,
        CompatStatus::DirectPlay
    );
    let just_over = media_file(
        ContainerKind::Mkv,
        "hevc",
        10,
        3840,
        2160,
        60.0,
        "eac3",
        6,
        60_000 * 125 + 125,
    );
    let report = evaluate_directplay(&just_over, &lg);
    assert_eq!(report.status, CompatStatus::Transcode);
    assert!(has_reason(&report, ReasonCode::BitrateExceedsLimit));

    // Samsung Tizen 4K: HEVC up to 50 Mbps in the lowest UHD range.
    let samsung = new_profile("samsung_tizen_uhd");
    let just_under = media_file(
        ContainerKind::Mkv,
        "hevc",
        10,
        3840,
        2160,
        60.0,
        "eac3",
        6,
        50_000 * 125,
    );
    assert_eq!(
        evaluate_directplay(&just_under, &samsung).status,
        CompatStatus::DirectPlay
    );
    let just_over = media_file(
        ContainerKind::Mkv,
        "hevc",
        10,
        3840,
        2160,
        60.0,
        "eac3",
        6,
        50_000 * 125 + 125,
    );
    let report = evaluate_directplay(&just_over, &samsung);
    assert_eq!(report.status, CompatStatus::Transcode);
    assert!(has_reason(&report, ReasonCode::BitrateExceedsLimit));
}

/// The Cast receiver decodes only stereo AAC: 5.1 AAC audio becomes an
/// audio-only direct stream, not a video transcode.
#[test]
fn chromecast_multichannel_aac_is_audio_only() {
    let profile = new_profile("chromecast_gtv_4k");
    let media = media_file(
        ContainerKind::Mp4,
        "hevc",
        10,
        3840,
        2160,
        60.0,
        "aac",
        6,
        1_000_000,
    );
    let report = evaluate_directplay(&media, &profile);
    assert_eq!(report.status, CompatStatus::DirectStream);
    assert!(has_reason(&report, ReasonCode::AudioChannelsNotSupported));
}

/// Unsupported containers are a remux away, not a transcode.
#[test]
fn unsupported_containers_ask_for_a_remux() {
    let apple = new_profile("apple_tv_4k");
    let media = media_file(
        ContainerKind::Mkv,
        "hevc",
        10,
        3840,
        2160,
        60.0,
        "ac3",
        6,
        1_000_000,
    );
    let report = evaluate_directplay(&media, &apple);
    assert_eq!(report.status, CompatStatus::DirectStream);
    assert!(has_reason(&report, ReasonCode::ContainerNotSupported));
}

/// The most common library file: MKV, H.264 1080p, stereo AAC and a default SRT.
/// The SRT never costs a remux: the TVs get it as an external WebVTT file and
/// Fire TV reads it from the MKV.
#[test]
fn everyday_mkv_with_default_srt() {
    use ReasonCode::ContainerNotSupported;
    for (id, status, reasons) in [
        (
            "apple_tv_4k",
            CompatStatus::DirectStream,
            // AVPlayer does not open MKV; the SRT travels as WebVTT in the remux.
            vec![ContainerNotSupported, ReasonCode::SubtitleCodecNotSupported],
        ),
        (
            "chromecast_gtv_4k",
            CompatStatus::DirectStream,
            vec![ContainerNotSupported],
        ),
        (
            "chromecast_3rd_gen",
            CompatStatus::DirectStream,
            vec![ContainerNotSupported],
        ),
        ("fire_tv_stick_4k_max", CompatStatus::DirectPlay, vec![]),
        ("lg_webos_uhd", CompatStatus::DirectPlay, vec![]),
        ("samsung_tizen_uhd", CompatStatus::DirectPlay, vec![]),
    ] {
        // One second at 8 Mbps.
        let mut media = media_file(
            ContainerKind::Mkv,
            "h264",
            8,
            1920,
            1080,
            23.976,
            "aac",
            2,
            1_000_000,
        );
        media.subtitle_tracks = vec![text_subtitle("subrip")];
        let report = evaluate_directplay(&media, &new_profile(id));
        assert_eq!(report.status, status, "{id}: {:?}", report.reasons);
        assert_eq!(reason_codes(&report), reasons, "{id}");
    }
}

/// A 4K film: MKV, HEVC 10-bit HDR and E-AC-3 5.1.
#[test]
fn uhd_hdr_mkv_with_eac3() {
    use ReasonCode::{AudioCodecNotSupported, ContainerNotSupported, VideoCodecNotSupported};
    for (id, status, reasons) in [
        (
            "apple_tv_4k",
            CompatStatus::DirectStream,
            vec![ContainerNotSupported],
        ),
        (
            "chromecast_gtv_4k",
            CompatStatus::DirectStream,
            vec![ContainerNotSupported, AudioCodecNotSupported],
        ),
        (
            "chromecast_3rd_gen",
            CompatStatus::Transcode,
            vec![
                ContainerNotSupported,
                VideoCodecNotSupported,
                AudioCodecNotSupported,
            ],
        ),
        ("fire_tv_stick_4k_max", CompatStatus::DirectPlay, vec![]),
        ("lg_webos_uhd", CompatStatus::DirectPlay, vec![]),
        ("samsung_tizen_uhd", CompatStatus::DirectPlay, vec![]),
    ] {
        // One second at 24 Mbps.
        let mut media = media_file(
            ContainerKind::Mkv,
            "hevc",
            10,
            3840,
            2160,
            23.976,
            "eac3",
            6,
            3_000_000,
        );
        media.video_tracks[0].hdr = true;
        let report = evaluate_directplay(&media, &new_profile(id));
        assert_eq!(report.status, status, "{id}: {:?}", report.reasons);
        assert_eq!(reason_codes(&report), reasons, "{id}");
    }
}

/// mov_text is the usual subtitle of an MP4 and needs no remux on any device.
#[test]
fn mp4_with_default_mov_text_plays_directly() {
    for id in NEW_PROFILE_IDS {
        let mut media = media_file(
            ContainerKind::Mp4,
            "h264",
            8,
            1920,
            1080,
            // 1080p60 is within the documented limits of all six devices.
            60.0,
            "aac",
            2,
            1_000_000,
        );
        media.subtitle_tracks = vec![text_subtitle("mov_text")];
        let report = evaluate_directplay(&media, &new_profile(id));
        assert_eq!(
            report.status,
            CompatStatus::DirectPlay,
            "{id}: {:?}",
            report.reasons
        );
    }
}

/// Values the makers' pages do not clearly support stay on the safe side.
#[test]
fn doubtful_values_are_not_promised() {
    let fire = new_profile("fire_tv_stick_4k_max");
    assert_eq!(fire.max_video_bit_depth_for("h264"), 8);
    let samsung = new_profile("samsung_tizen_uhd");
    let media = media_file(
        ContainerKind::Mkv,
        "hevc",
        10,
        3840,
        2160,
        120.0,
        "eac3",
        6,
        1_000_000,
    );
    let report = evaluate_directplay(&media, &samsung);
    assert_eq!(
        reason_codes(&report),
        [ReasonCode::VideoFramerateNotSupported]
    );
    for id in ["fire_tv_stick_4k_max", "samsung_tizen_uhd"] {
        assert!(!new_profile(id).supports_video_codec("mpeg4"), "{id}");
    }
}
