//! Built-in profiles for popular streaming devices, researched from the
//! manufacturer's own documents and the official Jellyfin client sources.
//!
//! Every filled field carries at least one [`ProfileSource`] whose URL was
//! opened while writing the profile; values the sources do not state stay
//! `None` or are left out instead of being guessed.
//!
//! Two limits of the comparison itself, which no profile can express:
//! - `max_bitrate_kbps` holds the maximum the maker documents, while muxdesk
//!   compares the average of the whole file. A file below the limit can still
//!   have peaks above it.
//! - A codec has one resolution and one frame rate limit. When the maker allows
//!   4K at 30 fps and 1080p at 60 fps, both maxima are listed (4K, 60 fps), so
//!   that ordinary 1080p60 files are not reported as a transcode.

use crate::directplay::{DirectPlayProfile, ProfileSource, VideoCodecLimit};
use crate::model::ChromaFormat;
use crate::ts;
use std::collections::BTreeMap;

/// URLs opened while researching the profiles.
const APPLE_TV_4K_SPECS: &str = "https://support.apple.com/111839";
const HLS_AUTHORING_SPEC: &str = "https://developer.apple.com/documentation/http-live-streaming/hls-authoring-specification-for-apple-devices";
const CAST_SUPPORTED_MEDIA: &str = "https://developers.google.com/cast/docs/media";
const CAST_DEVICE_SPECS: &str = "https://support.google.com/chromecast/answer/3046409";
const JELLYFIN_CHROMECAST_PROFILE: &str = "https://github.com/jellyfin/jellyfin-chromecast/blob/c2677827f830d905b5dee95315928086a3b264af/src/components/deviceprofileBuilder.ts";
const FIRE_TV_4K_MAX_SPECS: &str = "https://developer.amazon.com/docs/device-specs/device-specifications-fire-tv-streaming-media-player.html";
const JELLYFIN_ANDROIDTV_PROFILE: &str = "https://github.com/jellyfin/jellyfin-androidtv/blob/v0.20.3/app/src/main/java/org/jellyfin/androidtv/util/profile/deviceProfile.kt";
const LG_WEBOS_AV_FORMAT: &str =
    "https://webostv.developer.lge.com/develop/specifications/video-audio-60";
const JELLYFIN_WEB_PROFILE: &str = "https://github.com/jellyfin/jellyfin-web/blob/553a3459acd865bd36a5d95608afdee71623501e/src/scripts/browserDeviceProfile.js";
const SAMSUNG_2023_VIDEO_SPECS: &str = "https://developer.samsung.com/smarttv/develop/specifications/media-specifications/2023-tv-video-specifications.html";
/// How the server picks the delivery of a subtitle (`GetSubtitleProfile`).
const JELLYFIN_STREAM_BUILDER: &str = "https://github.com/jellyfin/jellyfin/blob/208076efc56bcabe0168e56a6fca7d0262cf08dd/MediaBrowser.Model/Dlna/StreamBuilder.cs";
const SWIFTFIN_AVPLAYER_PROFILE: &str = "https://github.com/jellyfin/Swiftfin/blob/677a2cc1053d2349e1861e5ce6a35dd9073dc4bc/Shared/Objects/MediaPlayerType/MediaPlayerType%2BAVPlayer.swift";

fn source(field: &str, url: &str, note: &str) -> ProfileSource {
    ProfileSource {
        field: field.to_string(),
        url: url.to_string(),
        note: note.to_string(),
    }
}

fn svec(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

/// Consumer 4:2:0 limit with explicit geometry and bitrate.
fn limit(
    max_bit_depth: u8,
    max_width: u32,
    max_height: u32,
    max_fps: f32,
    max_bitrate_kbps: Option<u32>,
) -> VideoCodecLimit {
    VideoCodecLimit {
        max_bit_depth,
        chroma_formats: vec![ChromaFormat::Yuv420],
        max_width: Some(max_width),
        max_height: Some(max_height),
        max_fps: Some(max_fps),
        max_bitrate_kbps,
    }
}

fn limits(entries: &[(&str, VideoCodecLimit)]) -> BTreeMap<String, VideoCodecLimit> {
    entries
        .iter()
        .map(|(codec, value)| ((*codec).to_string(), value.clone()))
        .collect()
}

/// Adds the sources that are derived from the same page as the other values:
/// one per codec for the 4:2:0 chroma assumption and one for the profile-wide
/// maximum bit depth.
fn add_derived_sources(
    mut profile: DirectPlayProfile,
    url: &str,
    max_depth_note: &str,
) -> DirectPlayProfile {
    let codecs: Vec<String> = profile.video_codec_limits.keys().cloned().collect();
    for codec in codecs {
        profile.sources.push(source(
            &format!("video_codec_limits.{codec}.chroma_formats"),
            url,
            "The page does not spell out chroma sub-sampling; 4:2:0 follows from the codec profile constraints (Main/Main 10, High, Profile 2) and consumer decoder practice, the conservative consumer value. Consulted 2026-12-31.",
        ));
    }
    // The pages state one 3840x2160 (or 1920x1080) geometry per codec, which
    // covers both axes: mirror each max_width source as a max_height source.
    let geometry: Vec<(String, String, String)> = profile
        .sources
        .iter()
        .filter(|source| source.field.ends_with(".max_width"))
        .map(|source| {
            (
                source.field.clone(),
                source.url.clone(),
                source.note.clone(),
            )
        })
        .collect();
    for (field, url, note) in geometry {
        profile.sources.push(source(
            &field.replace(".max_width", ".max_height"),
            &url,
            &note,
        ));
    }
    profile
        .sources
        .push(source("max_video_bit_depth", url, max_depth_note));
    profile
}

/// The new device profiles, after the four legacy ones in
/// [`crate::directplay::builtin_profiles`].
pub fn device_profiles() -> Vec<DirectPlayProfile> {
    vec![
        apple_tv_4k(),
        chromecast_gtv_4k(),
        chromecast_3rd_gen(),
        fire_tv_stick_4k_max(),
        lg_webos_uhd(),
        samsung_tizen_uhd(),
    ]
}

fn apple_tv_4k() -> DirectPlayProfile {
    // Apple TV 4K (3rd generation, 2022), tech specs at support.apple.com.
    // Local files open through the TV app / Home Sharing (AVPlayer).
    add_derived_sources(DirectPlayProfile {
        id: "apple_tv_4k".to_string(),
        name: "Apple TV 4K".to_string(),
        description: ts!(
            "Apple TV 4K (3.ª gen., 2022) con el reproductor de Apple: MP4/MOV, H.264 de 8 bits y HEVC de 10 bits hasta 4K60 con HDR, audio AAC/AC3/EAC3 hasta 7.1. No abre MKV ni reproduce DTS o TrueHD.",
            "Apple TV 4K (3rd gen, 2022) with Apple's own player: MP4/MOV, 8-bit H.264 and 10-bit HEVC up to 4K60 with HDR, AAC/AC3/EAC3 audio up to 7.1. It does not open MKV or play DTS or TrueHD."
        )
        .to_string(),
        containers: svec(&["mp4", "m4v", "mov"]),
        video_codecs: svec(&["h264", "hevc"]),
        max_video_bit_depth: 10,
        video_codec_limits: limits(&[
            ("h264", limit(8, 3840, 2160, 60.0, None)),
            ("hevc", limit(10, 3840, 2160, 60.0, None)),
        ]),
        allow_hdr: true,
        audio_codecs: svec(&["aac", "ac3", "eac3", "mp3", "flac"]),
        max_audio_channels: 8,
        subtitle_codecs: svec(&["webvtt", "mov_text"]),
        bitmap_subtitle_forces_transcode: true,
        styled_subtitle_forces_transcode: true,
        max_bitrate_kbps: None,
        sources: vec![
            source(
                "containers",
                APPLE_TV_4K_SPECS,
                "Apple TV 4K (3rd gen) tech specs: H.264 and MPEG-4 video in .m4v, .mp4 and .mov file formats. Consulted 2026-12-31.",
            ),
            source(
                "containers",
                SWIFTFIN_AVPLAYER_PROFILE,
                "Swiftfin with AVPlayer direct-plays mp4, m4v and mov, not mkv. Swiftfin's other player (mpv) does open MKV; this profile describes Apple's player. Consulted 2026-12-31.",
            ),
            source(
                "video_codecs",
                APPLE_TV_4K_SPECS,
                "SDR video with AVC/HEVC (Main/Main 10 profile) up to 2160p 60 fps; Dolby Vision Profile 5 and HDR10+/HDR10/HLG with HEVC Main 10 up to 2160p 60 fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.h264.max_bit_depth",
                APPLE_TV_4K_SPECS,
                "SDR AVC (Main profile) up to 2160p 60 fps; muxdesk cannot check the H.264 profile, so any H.264 within the geometry limits is accepted. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.h264.max_width",
                APPLE_TV_4K_SPECS,
                "AVC/HEVC up to 2160p 60 fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.h264.max_fps",
                APPLE_TV_4K_SPECS,
                "AVC/HEVC up to 2160p 60 fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.hevc.max_bit_depth",
                APPLE_TV_4K_SPECS,
                "SDR with HEVC Main/Main 10 and HDR with HEVC Main 10 profile. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.hevc.max_width",
                APPLE_TV_4K_SPECS,
                "HEVC up to 2160p 60 fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.hevc.max_fps",
                APPLE_TV_4K_SPECS,
                "HEVC up to 2160p 60 fps. Consulted 2026-12-31.",
            ),
            source(
                "allow_hdr",
                APPLE_TV_4K_SPECS,
                "Dolby Vision (Profile 5) and HDR10+/HDR10/HLG with HEVC Main 10, up to 2160p 60 fps. Consulted 2026-12-31.",
            ),
            source(
                "audio_codecs",
                APPLE_TV_4K_SPECS,
                "Audio formats: AAC, AC-3 (Dolby Digital 5.1), E-AC-3 (Dolby Digital Plus 7.1), MP3, FLAC, Apple Lossless. Consulted 2026-12-31.",
            ),
            source(
                "max_audio_channels",
                APPLE_TV_4K_SPECS,
                "E-AC-3 listed as Dolby Digital Plus 7.1 surround sound, i.e. up to 8 channels. Consulted 2026-12-31.",
            ),
            source(
                "subtitle_codecs",
                HLS_AUTHORING_SPEC,
                "HLS authoring specification for Apple devices, subtitle requirements: subtitles MUST be WebVTT or IMSC1; no bitmap subtitle format is supported. Consulted 2026-12-31.",
            ),
            source(
                "subtitle_codecs",
                JELLYFIN_STREAM_BUILDER,
                "mov_text inside MP4: Swiftfin declares an embedded text format (TTML) for AVPlayer and GetSubtitleProfile accepts any convertible text subtitle as Embed, so the MP4 plays directly. SRT is not listed: it lives in MKV, which AVPlayer does not open, and it arrives as WebVTT in the HLS remux. Whether the TV app shows mov_text is not stated by Apple (unconfirmed). Consulted 2026-12-31.",
            ),
            source(
                "bitmap_subtitle_forces_transcode",
                HLS_AUTHORING_SPEC,
                "Only text subtitles (WebVTT, IMSC1) are supported by Apple players, so PGS/VobSub have to be burned in. Consulted 2026-12-31.",
            ),
            source(
                "styled_subtitle_forces_transcode",
                JELLYFIN_STREAM_BUILDER,
                "Swiftfin's AVPlayer profile does not list ass or ssa. The server cannot convert them (SupportsSubtitleConversionTo) and falls back to Encode for a text track without a match, so they are burned in. Consulted 2026-12-31.",
            ),
        ],
    },
    APPLE_TV_4K_SPECS,
    "HEVC Main 10 is the highest profile listed, 10-bit. Consulted 2026-12-31.",
)
}

fn chromecast_gtv_4k() -> DirectPlayProfile {
    // Chromecast with Google TV (4K), 2020: Google Cast "Supported media" page
    // plus the device specs on support.google.com and the Jellyfin Cast client.
    add_derived_sources(DirectPlayProfile {
        id: "chromecast_gtv_4k".to_string(),
        name: "Chromecast with Google TV 4K".to_string(),
        description: ts!(
            "Chromecast con Google TV 4K (2020), enviando el vídeo por Cast: MP4/WebM, H.264 de 8 bits, HEVC y VP9 de 10 bits hasta 4K60 con HDR, audio AAC/MP3 estéreo. El sonido Dolby depende de la tele o del equipo conectado.",
            "Chromecast with Google TV 4K (2020), casting to it: MP4/WebM, 8-bit H.264, 10-bit HEVC and VP9 up to 4K60 with HDR, AAC/MP3 stereo audio. Dolby sound depends on the connected TV or receiver."
        )
        .to_string(),
        containers: svec(&["mp4", "m4v", "webm"]),
        video_codecs: svec(&["h264", "hevc", "vp9"]),
        max_video_bit_depth: 10,
        video_codec_limits: limits(&[
            ("h264", limit(8, 3840, 2160, 60.0, None)),
            ("hevc", limit(10, 3840, 2160, 60.0, None)),
            ("vp9", limit(10, 3840, 2160, 60.0, None)),
        ]),
        allow_hdr: true,
        audio_codecs: svec(&["aac", "mp3", "opus", "vorbis"]),
        max_audio_channels: 2,
        subtitle_codecs: svec(&["webvtt", "subrip", "mov_text"]),
        bitmap_subtitle_forces_transcode: true,
        styled_subtitle_forces_transcode: true,
        max_bitrate_kbps: None,
        sources: vec![
            source(
                "containers",
                CAST_SUPPORTED_MEDIA,
                "Google Cast supported media: container formats MP2T, MP3, MP4, OGG, WAV, WebM; HEVC is not supported on Transport Stream containers, so the profile keeps MP4/WebM only. Jellyfin's Cast client direct-plays MP4 and WebM. Consulted 2026-12-31.",
            ),
            source(
                "video_codecs",
                CAST_SUPPORTED_MEDIA,
                "Chromecast with Google TV: H.264 High Profile up to level 5.1 (4K/30fps), HEVC Main and Main10 up to level 5.1 (4K/60fps), VP9 Profile-2 up to 4K/60fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.h264.max_bit_depth",
                CAST_SUPPORTED_MEDIA,
                "Only 8-bit H.264 media type strings (avc1) are listed for MP4; Main10 HEVC carries the 10-bit cases. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.h264.max_width",
                CAST_SUPPORTED_MEDIA,
                "H.264 High Profile up to level 5.1, 4Kx2K/30fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.h264.max_fps",
                CAST_SUPPORTED_MEDIA,
                "H.264 High Profile up to level 5.1 (4Kx2K/30fps). Level 5.1 also covers 1080p at 60 fps, and muxdesk has one fps limit per codec, so 60 is used; a 4K H.264 file above 30 fps is over the documented limit and is not flagged. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.hevc.max_bit_depth",
                CAST_SUPPORTED_MEDIA,
                "HEVC Main and Main10 profiles up to level 5.1. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.hevc.max_width",
                CAST_SUPPORTED_MEDIA,
                "HEVC Main and Main10 up to 4Kx2K@60fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.hevc.max_fps",
                CAST_SUPPORTED_MEDIA,
                "HEVC Main and Main10 up to 4Kx2K@60fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp9.max_bit_depth",
                CAST_SUPPORTED_MEDIA,
                "VP9 Profile-2 is the 10-bit profile; the device supports VP9 Profile-2 up to 4K@60fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp9.max_width",
                CAST_SUPPORTED_MEDIA,
                "VP9 Profile-2 up to 4Kx2K@60fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp9.max_fps",
                CAST_SUPPORTED_MEDIA,
                "VP9 Profile-2 up to 4Kx2K@60fps. Consulted 2026-12-31.",
            ),
            source(
                "allow_hdr",
                CAST_DEVICE_SPECS,
                "Chromecast with Google TV (4K) specs: Dolby Vision, VP9 and HLG decode, HDR10 and HDR10+ wide color space, up to 4K HDR at 60 fps. Consulted 2026-12-31.",
            ),
            source(
                "audio_codecs",
                CAST_SUPPORTED_MEDIA,
                "Media type strings: AAC and MP3 in MP4, Vorbis in WebM. AC-3/E-AC-3 appear only as audio passthrough, which depends on the connected TV or receiver, so they are not listed. Consulted 2026-12-31.",
            ),
            source(
                "audio_codecs",
                JELLYFIN_CHROMECAST_PROFILE,
                "codecSupportHelper.ts of the same client declares aac and mp3 for MP4, vorbis and opus for WebM. FLAC is declared for music files only, not for video. Consulted 2026-12-31.",
            ),
            source(
                "max_audio_channels",
                JELLYFIN_CHROMECAST_PROFILE,
                "jellyfin-chromecast deviceprofileBuilder.ts: Google Cast does not support AAC 5.1 as officially stated by Google (issuetracker 69112577) and downmixes everything that is not Opus or a Dolby codec to stereo, so non-Dolby codecs are capped at 2 channels. Consulted 2026-12-31.",
            ),
            source(
                "subtitle_codecs",
                CAST_SUPPORTED_MEDIA,
                "Google Cast subtitles: TTML, WebVTT and CEA-608/708. Jellyfin's Cast client only declares WebVTT (vtt external/HLS). Consulted 2026-12-31.",
            ),
            source(
                "subtitle_codecs",
                JELLYFIN_STREAM_BUILDER,
                "StreamBuilder.GetSubtitleProfile: an embedded text subtitle (SRT, mov_text) is converted to the WebVTT file the client declares as External, and External does not stop direct play, so the video is sent untouched. ASS/SSA cannot be converted to WebVTT. Consulted 2026-12-31.",
            ),
            source(
                "bitmap_subtitle_forces_transcode",
                JELLYFIN_CHROMECAST_PROFILE,
                "jellyfin-chromecast subtitle profiles only declare WebVTT text tracks; bitmap subtitles must be burned in by the server. Consulted 2026-12-31.",
            ),
            source(
                "styled_subtitle_forces_transcode",
                JELLYFIN_STREAM_BUILDER,
                "GetSubtitleProfile falls back to SubtitleDeliveryMethod.Encode when no Embed, External or HLS profile takes the track, and MediaStream.SupportsSubtitleConversionTo refuses ass and ssa; with the Cast client declaring only WebVTT, a default ASS/SSA track is burned into the video. Consulted 2026-12-31.",
            ),
        ],
    },
    CAST_SUPPORTED_MEDIA,
    "HEVC Main10 and VP9 Profile-2 are the highest profiles listed, 10-bit. Consulted 2026-12-31.",
)
}

fn chromecast_3rd_gen() -> DirectPlayProfile {
    // Chromecast 3rd Gen (2018, 1080p): Google Cast "Supported media" page.
    add_derived_sources(DirectPlayProfile {
        id: "chromecast_3rd_gen".to_string(),
        name: "Chromecast 3rd Gen".to_string(),
        description: ts!(
            "Chromecast de 3.ª gen. (2018): MP4/WebM, H.264 de 8 bits hasta 1080p60 y VP8 hasta 1080p30, audio AAC/MP3 estéreo. Sin HEVC ni HDR.",
            "Chromecast 3rd Gen (2018): MP4/WebM, 8-bit H.264 up to 1080p60 and VP8 up to 1080p30, AAC/MP3 stereo audio. No HEVC, no HDR."
        )
        .to_string(),
        containers: svec(&["mp4", "m4v", "webm"]),
        video_codecs: svec(&["h264", "vp8"]),
        max_video_bit_depth: 8,
        video_codec_limits: limits(&[
            ("h264", limit(8, 1920, 1080, 60.0, None)),
            ("vp8", limit(8, 1920, 1080, 30.0, None)),
        ]),
        allow_hdr: false,
        audio_codecs: svec(&["aac", "mp3", "opus", "vorbis"]),
        max_audio_channels: 2,
        subtitle_codecs: svec(&["webvtt", "subrip", "mov_text"]),
        bitmap_subtitle_forces_transcode: true,
        styled_subtitle_forces_transcode: true,
        max_bitrate_kbps: None,
        sources: vec![
            source(
                "containers",
                CAST_SUPPORTED_MEDIA,
                "Google Cast supported media: container formats MP2T, MP3, MP4, OGG, WAV, WebM. The profile keeps MP4/WebM (Jellyfin's Cast client direct-plays those; HEVC cannot ride TS). Consulted 2026-12-31.",
            ),
            source(
                "video_codecs",
                CAST_SUPPORTED_MEDIA,
                "Chromecast 3rd Gen: H.264 High Profile up to level 4.2 (1080p/60fps) and VP8 (720p/60fps or 1080p/30fps); no HEVC decoder is listed. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.h264.max_bit_depth",
                CAST_SUPPORTED_MEDIA,
                "H.264 High Profile level 4.2 media type strings (avc1) are 8-bit. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.h264.max_width",
                CAST_SUPPORTED_MEDIA,
                "H.264 High Profile up to level 4.2: 1080p/60fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.h264.max_fps",
                CAST_SUPPORTED_MEDIA,
                "H.264 High Profile up to level 4.2: 1080p/60fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp8.max_width",
                CAST_SUPPORTED_MEDIA,
                "VP8 at 720p/60fps or 1080p/30fps; muxdesk cannot express the resolution/fps pair, so the conservative 1080p/30fps bound is used. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp8.max_bit_depth",
                CAST_SUPPORTED_MEDIA,
                "The VP8 section lists no 10-bit variant; VP8 is an 8-bit codec. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp8.max_fps",
                CAST_SUPPORTED_MEDIA,
                "VP8 at 720p/60fps or 1080p/30fps; the conservative 30 fps bound is used because 1080p/60 is not supported. Consulted 2026-12-31.",
            ),
            source(
                "allow_hdr",
                CAST_SUPPORTED_MEDIA,
                "HDR (Dolby Vision, HDR10) is only listed for Chromecast Ultra on the supported-media page; the 3rd Gen section lists none. Consulted 2026-12-31.",
            ),
            source(
                "audio_codecs",
                CAST_SUPPORTED_MEDIA,
                "Media type strings: AAC and MP3 in MP4, Vorbis in WebM. AC-3/E-AC-3 appear only as audio passthrough, which depends on the connected TV or receiver, so they are not listed. Consulted 2026-12-31.",
            ),
            source(
                "audio_codecs",
                JELLYFIN_CHROMECAST_PROFILE,
                "codecSupportHelper.ts of the same client declares aac and mp3 for MP4, vorbis and opus for WebM. FLAC is declared for music files only, not for video. Consulted 2026-12-31.",
            ),
            source(
                "max_audio_channels",
                JELLYFIN_CHROMECAST_PROFILE,
                "jellyfin-chromecast deviceprofileBuilder.ts: Google Cast does not support AAC 5.1 (Google issue tracker) and downmixes non-Opus, non-Dolby codecs to stereo. Consulted 2026-12-31.",
            ),
            source(
                "subtitle_codecs",
                CAST_SUPPORTED_MEDIA,
                "Google Cast subtitles: TTML, WebVTT and CEA-608/708. Jellyfin's Cast client only declares WebVTT. Consulted 2026-12-31.",
            ),
            source(
                "subtitle_codecs",
                JELLYFIN_STREAM_BUILDER,
                "StreamBuilder.GetSubtitleProfile: an embedded text subtitle (SRT, mov_text) is converted to the WebVTT file the client declares as External, and External does not stop direct play, so the video is sent untouched. ASS/SSA cannot be converted to WebVTT. Consulted 2026-12-31.",
            ),
            source(
                "bitmap_subtitle_forces_transcode",
                JELLYFIN_CHROMECAST_PROFILE,
                "jellyfin-chromecast subtitle profiles only declare WebVTT text tracks; bitmap subtitles must be burned in by the server. Consulted 2026-12-31.",
            ),
            source(
                "styled_subtitle_forces_transcode",
                JELLYFIN_STREAM_BUILDER,
                "GetSubtitleProfile falls back to SubtitleDeliveryMethod.Encode when no Embed, External or HLS profile takes the track, and MediaStream.SupportsSubtitleConversionTo refuses ass and ssa; with the Cast client declaring only WebVTT, a default ASS/SSA track is burned into the video. Consulted 2026-12-31.",
            ),
        ],
    },
    CAST_SUPPORTED_MEDIA,
    "H.264 High Profile and VP8 are 8-bit codecs. Consulted 2026-12-31.",
)
}

fn fire_tv_stick_4k_max() -> DirectPlayProfile {
    // Fire TV Stick 4K Max (2nd generation, 2023): Amazon device
    // specifications page plus the Jellyfin Android TV client profile.
    add_derived_sources(DirectPlayProfile {
        id: "fire_tv_stick_4k_max".to_string(),
        name: "Fire TV Stick 4K Max".to_string(),
        description: ts!(
            "Fire TV Stick 4K Max (2.ª gen., 2023): MKV/MP4/TS, H.264 de 8 bits hasta 20 Mbps, HEVC de 10 bits hasta 35, VP9 hasta 30 y AV1 hasta 100, 4K60 con HDR. DTS y TrueHD dependen de la tele o del equipo conectado.",
            "Fire TV Stick 4K Max (2nd gen, 2023): MKV/MP4/TS, 8-bit H.264 up to 20 Mbps, 10-bit HEVC up to 35, VP9 up to 30 and AV1 up to 100, 4K60 with HDR. DTS and TrueHD depend on the connected TV or receiver."
        )
        .to_string(),
        containers: svec(&["mkv", "mp4", "m4v", "mov", "webm", "ts"]),
        video_codecs: svec(&["h264", "hevc", "vp9", "vp8", "av1", "mpeg2"]),
        max_video_bit_depth: 10,
        video_codec_limits: limits(&[
            ("h264", limit(8, 3840, 2160, 60.0, Some(20_000))),
            ("hevc", limit(10, 3840, 2160, 60.0, Some(35_000))),
            ("vp9", limit(10, 3840, 2160, 60.0, Some(30_000))),
            ("av1", limit(10, 3840, 2160, 60.0, Some(100_000))),
            ("mpeg2", limit(8, 1920, 1080, 60.0, None)),
            ("vp8", limit(8, 1920, 1080, 30.0, None)),
        ]),
        allow_hdr: true,
        audio_codecs: svec(&["aac", "ac3", "eac3", "mp3", "flac", "opus", "vorbis", "pcm"]),
        max_audio_channels: 8,
        subtitle_codecs: svec(&["subrip", "webvtt", "mov_text"]),
        bitmap_subtitle_forces_transcode: false,
        styled_subtitle_forces_transcode: true,
        max_bitrate_kbps: None,
        sources: vec![
            source(
                "containers",
                JELLYFIN_ANDROIDTV_PROFILE,
                "Jellyfin Android TV client, video direct play containers include m4v, mkv, mov, mp4, ts and webm (Fire TV runs this client). Amazon's page does not list file containers. Consulted 2026-12-31.",
            ),
            source(
                "video_codecs",
                FIRE_TV_4K_MAX_SPECS,
                "Fire TV Stick 4K Max (2nd Gen, 2023) specifications: H.265/HEVC, H.264, VP9, AV1, MPEG-2, MPEG-4 and VP8. MPEG-4 is left out because the Jellyfin client does not declare it for direct play. Consulted 2026-12-31.",
            ),
            source(
                "video_codecs",
                JELLYFIN_ANDROIDTV_PROFILE,
                "Direct play video codecs: av1, h264, hevc, mpeg, mpeg2video, vc1, vp8, vp9. mpeg4 (Xvid/DivX) is not there, so the server re-encodes it. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.h264.max_bit_depth",
                FIRE_TV_4K_MAX_SPECS,
                "The page contradicts itself: the H.264 row says \"High 10 Profile Level 5.2\", but the color format row limits 8-bit/10-bit color depth to \"HEVC/VP9/AV1\". The conservative 8-bit is used; 10-bit H.264 is unconfirmed. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.h264.max_width",
                FIRE_TV_4K_MAX_SPECS,
                "H.264 up to 3840x2160p @ 60 fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.h264.max_fps",
                FIRE_TV_4K_MAX_SPECS,
                "H.264 up to 3840x2160p @ 60 fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.h264.max_bitrate_kbps",
                FIRE_TV_4K_MAX_SPECS,
                "H.264 up to 20 Mbps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.hevc.max_bit_depth",
                FIRE_TV_4K_MAX_SPECS,
                "HEVC: Main 10 Profile Level 5.1, color space 8-bit and 10-bit input with HDR10, HDR10+ and HLG. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.hevc.max_width",
                FIRE_TV_4K_MAX_SPECS,
                "HEVC hardware accelerated up to 3840x2160p (4K) @ 60fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.hevc.max_fps",
                FIRE_TV_4K_MAX_SPECS,
                "HEVC hardware accelerated up to 3840x2160p (4K) @ 60fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.hevc.max_bitrate_kbps",
                FIRE_TV_4K_MAX_SPECS,
                "HEVC up to 35 Mbps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp9.max_bit_depth",
                FIRE_TV_4K_MAX_SPECS,
                "VP9 Profile 2, color space 8-bit and 10-bit input with HDR10 and HLG. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp9.max_width",
                FIRE_TV_4K_MAX_SPECS,
                "VP9 hardware accelerated up to 4K @ 60fps, Profile 2. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp9.max_fps",
                FIRE_TV_4K_MAX_SPECS,
                "VP9 hardware accelerated up to 4K @ 60fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp9.max_bitrate_kbps",
                FIRE_TV_4K_MAX_SPECS,
                "VP9 Profile 2 up to 30 Mbps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.av1.max_bit_depth",
                FIRE_TV_4K_MAX_SPECS,
                "AV1: Main Profile Level 5.1, color space 8-bit and 10-bit input with HDR10, HDR10+ and HLG. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.av1.max_width",
                FIRE_TV_4K_MAX_SPECS,
                "AV1 hardware accelerated up to 3840x2160p (4K) @ 60fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.av1.max_fps",
                FIRE_TV_4K_MAX_SPECS,
                "AV1 hardware accelerated up to 4K @ 60fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.av1.max_bitrate_kbps",
                FIRE_TV_4K_MAX_SPECS,
                "AV1 up to 100 Mbps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.mpeg2.max_width",
                FIRE_TV_4K_MAX_SPECS,
                "MPEG-2 hardware accelerated up to 1080p @ 60fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.mpeg2.max_fps",
                FIRE_TV_4K_MAX_SPECS,
                "MPEG-2 hardware accelerated up to 1080p @ 60fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp8.max_width",
                FIRE_TV_4K_MAX_SPECS,
                "VP8 supported up to 1080p 30fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.mpeg2.max_bit_depth",
                FIRE_TV_4K_MAX_SPECS,
                "The MPEG-2 row mentions no 10-bit variant; MPEG-2 is an 8-bit codec. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp8.max_bit_depth",
                FIRE_TV_4K_MAX_SPECS,
                "The VP8 row mentions no 10-bit variant; VP8 is an 8-bit codec. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp8.max_fps",
                FIRE_TV_4K_MAX_SPECS,
                "VP8 supported up to 1080p 30fps. Consulted 2026-12-31.",
            ),
            source(
                "allow_hdr",
                FIRE_TV_4K_MAX_SPECS,
                "HDR list: HDR10, HDR10+, HLG and Dolby Vision (profiles 4-MEL, 5, 8, 9 and 10). Consulted 2026-12-31.",
            ),
            source(
                "audio_codecs",
                FIRE_TV_4K_MAX_SPECS,
                "Audio codecs: AC3, EAC3 and Atmos (DDP+JOC) are listed without the word passthrough, unlike Dolby TrueHD, DTS and DTS-HD, which are \"passthrough\" and depend on the connected TV or receiver, so those are left out. AAC up to 8 channels, FLAC, MP3, Vorbis, PCM and Opus are listed too. Consulted 2026-12-31.",
            ),
            source(
                "max_audio_channels",
                FIRE_TV_4K_MAX_SPECS,
                "AAC profiles and EAC3 support up to 8 channels; FLAC is 2 channels and MP3 is 2 channels, but muxdesk cannot set per-codec channel limits, so 8 is the documented maximum. Consulted 2026-12-31.",
            ),
            source(
                "subtitle_codecs",
                JELLYFIN_ANDROIDTV_PROFILE,
                "The client declares srt/subrip, vtt/webvtt and ttml as Embed and External. ASS/SSA are declared as Encode unless the user turns on libass, so they are not listed. Consulted 2026-12-31.",
            ),
            source(
                "subtitle_codecs",
                JELLYFIN_STREAM_BUILDER,
                "GetSubtitleProfile accepts mov_text as Embed because it is a convertible text subtitle and the client declares embedded text formats, so the file plays directly. Consulted 2026-12-31.",
            ),
            source(
                "bitmap_subtitle_forces_transcode",
                JELLYFIN_ANDROIDTV_PROFILE,
                "PGS (on by default in the app settings), VobSub (dvdsub) and DVB subtitles are declared as Embed, so the player draws them and the video is not re-encoded. Consulted 2026-12-31.",
            ),
            source(
                "styled_subtitle_forces_transcode",
                JELLYFIN_ANDROIDTV_PROFILE,
                "The client declares ASS/SSA as Encode unless the user turns on libass; GetSubtitleProfile then burns a default ASS/SSA track into the video. Consulted 2026-12-31.",
            ),
        ],
    },
    FIRE_TV_4K_MAX_SPECS,
    "HEVC Main 10 and AV1 accept 10-bit input. Consulted 2026-12-31.",
)
}

fn lg_webos_uhd() -> DirectPlayProfile {
    // LG webOS TV Ultra HD models: LG's "AV Format on webOS TV 6.0" page,
    // whose data rate table gives the limits of the Ultra HD models.
    add_derived_sources(DirectPlayProfile {
        id: "lg_webos_uhd".to_string(),
        name: "LG webOS TV 4K".to_string(),
        description: ts!(
            "TV LG 4K (webOS 6.0, 2021): MKV/MP4/TS, H.264 de 8 bits hasta 50 Mbps, HEVC de 10 bits hasta 60, VP9 y AV1 hasta 50, 4K60 con HDR, audio Dolby Digital, Dolby Digital Plus y AAC. Sin DTS.",
            "LG 4K TV (webOS 6.0, 2021): MKV/MP4/TS, 8-bit H.264 up to 50 Mbps, 10-bit HEVC up to 60, VP9 and AV1 up to 50, 4K60 with HDR, Dolby Digital, Dolby Digital Plus and AAC audio. No DTS."
        )
        .to_string(),
        containers: svec(&["mkv", "mp4", "m4v", "ts"]),
        video_codecs: svec(&["h264", "hevc", "vp9", "av1"]),
        max_video_bit_depth: 10,
        video_codec_limits: limits(&[
            ("h264", limit(8, 3840, 2160, 60.0, Some(50_000))),
            ("hevc", limit(10, 3840, 2160, 60.0, Some(60_000))),
            ("vp9", limit(10, 3840, 2160, 60.0, Some(50_000))),
            ("av1", limit(10, 3840, 2160, 60.0, Some(50_000))),
        ]),
        allow_hdr: true,
        audio_codecs: svec(&["aac", "ac3", "eac3"]),
        max_audio_channels: 6,
        subtitle_codecs: svec(&["webvtt", "subrip", "mov_text", "ass", "ssa"]),
        bitmap_subtitle_forces_transcode: true,
        styled_subtitle_forces_transcode: false,
        max_bitrate_kbps: None,
        sources: vec![
            source(
                "containers",
                LG_WEBOS_AV_FORMAT,
                "AV Format on webOS TV 6.0: the Ultra HD constraint names .mkv, .mp4 and .ts; the general table puts .m4v in the same row as .mp4. Consulted 2026-12-31.",
            ),
            source(
                "video_codecs",
                LG_WEBOS_AV_FORMAT,
                "Maximum data transmission rate, 4K Ultra HD, \"Ultra HD models\": H.264, HEVC, VP9 and AV1. The constraint further down names only H.264 and HEVC for those models, so the page is not consistent; the explicit rate table is followed. MPEG-2, MPEG-4 and VP8 only appear in the general MKV row and are left out. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.h264.max_bit_depth",
                LG_WEBOS_AV_FORMAT,
                "webOS TV 6.0 lists H.264/AVC without a Main 10 mention, 8-bit. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.h264.max_width",
                LG_WEBOS_AV_FORMAT,
                "Maximum data transmission rate, 4K Ultra HD: H.264 3840x2160@30P BP/MP/HP@L5.1 maximum 50 Mbps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.h264.max_fps",
                LG_WEBOS_AV_FORMAT,
                "H.264 1920x1080@60P and 3840x2160@30P on all Ultra HD models, 3840x2160@60P on some. muxdesk has one fps limit per codec, so 60 is used to keep 1080p60 right; 4K H.264 above 30 fps depends on the model and is not flagged. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.h264.max_bitrate_kbps",
                LG_WEBOS_AV_FORMAT,
                "H.264 3840x2160@30P maximum 50 Mbps. The Full HD row says 40 Mbps, which muxdesk cannot tell apart. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.hevc.max_bit_depth",
                LG_WEBOS_AV_FORMAT,
                "Maximum data transmission rate: HEVC Main/Main10, so 10-bit is supported. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.hevc.max_width",
                LG_WEBOS_AV_FORMAT,
                "Maximum data transmission rate, 4K Ultra HD: HEVC 3840x2160@60P Main/Main10@L5.1. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.hevc.max_fps",
                LG_WEBOS_AV_FORMAT,
                "Maximum data transmission rate, 4K Ultra HD: HEVC 3840x2160@60P. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.hevc.max_bitrate_kbps",
                LG_WEBOS_AV_FORMAT,
                "Maximum data transmission rate, 4K Ultra HD: HEVC 3840x2160@60P maximum 60 Mbps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp9.max_bit_depth",
                JELLYFIN_WEB_PROFILE,
                "LG states no bit depth for VP9. jellyfin-web allows VP9 with HDR10 and HLG on webOS, which is 10-bit video; LG does not confirm it. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp9.max_width",
                LG_WEBOS_AV_FORMAT,
                "Maximum data transmission rate, 4K Ultra HD: VP9 3840x2160@60P maximum 50 Mbps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp9.max_fps",
                LG_WEBOS_AV_FORMAT,
                "Maximum data transmission rate, 4K Ultra HD: VP9 3840x2160@60P maximum 50 Mbps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp9.max_bitrate_kbps",
                LG_WEBOS_AV_FORMAT,
                "Maximum data transmission rate, 4K Ultra HD: VP9 3840x2160@60P maximum 50 Mbps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.av1.max_bit_depth",
                JELLYFIN_WEB_PROFILE,
                "LG states no bit depth for AV1. jellyfin-web allows the AV1 Main profile (8-bit and 10-bit) on webOS 5 and later; LG does not confirm it. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.av1.max_width",
                LG_WEBOS_AV_FORMAT,
                "Maximum data transmission rate, 4K Ultra HD: AV1 3840x2160@60P maximum 50 Mbps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.av1.max_fps",
                LG_WEBOS_AV_FORMAT,
                "Maximum data transmission rate, 4K Ultra HD: AV1 3840x2160@60P maximum 50 Mbps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.av1.max_bitrate_kbps",
                LG_WEBOS_AV_FORMAT,
                "Maximum data transmission rate, 4K Ultra HD: AV1 3840x2160@60P maximum 50 Mbps. Consulted 2026-12-31.",
            ),
            source(
                "allow_hdr",
                JELLYFIN_WEB_PROFILE,
                "jellyfin-web browserDeviceProfile.js: supportsHdr10/supportsHlg return true for webOS, and LG TVs from 2020 onwards are treated as Dolby Vision profile 8 capable. Consulted 2026-12-31.",
            ),
            source(
                "audio_codecs",
                LG_WEBOS_AV_FORMAT,
                "AV Format on webOS TV 6.0, Ultra HD constraint: audio Dolby Digital, Dolby Digital Plus, AAC. The general MKV table also lists PCM, DTS and MP3, but the UHD constraint wins for 4K models. Consulted 2026-12-31.",
            ),
            source(
                "max_audio_channels",
                LG_WEBOS_AV_FORMAT,
                "webOS TV 6.0 does not document channel limits for video containers; the profile assumes 5.1 (6 channels) and marks it as unconfirmed. Consulted 2026-12-31.",
            ),
            source(
                "subtitle_codecs",
                LG_WEBOS_AV_FORMAT,
                "AV Format on webOS TV 6.0, subtitle format table: only WebVTT (.vtt) is listed. Consulted 2026-12-31.",
            ),
            source(
                "subtitle_codecs",
                JELLYFIN_STREAM_BUILDER,
                "StreamBuilder.GetSubtitleProfile: an embedded text subtitle (SRT, mov_text) is converted to the WebVTT file the client declares as External, and External does not stop direct play, so the video is sent untouched. Consulted 2026-12-31.",
            ),
            source(
                "subtitle_codecs",
                JELLYFIN_WEB_PROFILE,
                "jellyfin-web browserDeviceProfile.js declares vtt, ass and ssa as external subtitle profiles rendered by the webOS client; other text formats are converted server-side. Consulted 2026-12-31.",
            ),
            source(
                "bitmap_subtitle_forces_transcode",
                LG_WEBOS_AV_FORMAT,
                "webOS TV 6.0 subtitle table lists only WebVTT text subtitles; bitmap formats (PGS/VobSub/DVB) are not supported and must be burned in. Consulted 2026-12-31.",
            ),
            source(
                "styled_subtitle_forces_transcode",
                JELLYFIN_WEB_PROFILE,
                "jellyfin-web declares ass and ssa as External subtitle profiles by default (enableSsaRender is on), so the TV client draws them and the video is not re-encoded. Consulted 2026-12-31.",
            ),
        ],
    },
    LG_WEBOS_AV_FORMAT,
    "HEVC Main10 is the highest profile listed, 10-bit. Consulted 2026-12-31.",
)
}

fn samsung_tizen_uhd() -> DirectPlayProfile {
    // Samsung Tizen TV UHD: the lowest value of each row over the UHD tables of
    // the 2023 TV video specifications (Tizen 7.0), because the profile does
    // not know which range the TV belongs to. It matches 23TV_BASIC1 (UHD).
    add_derived_sources(DirectPlayProfile {
        id: "samsung_tizen_uhd".to_string(),
        name: "Samsung Tizen TV 4K".to_string(),
        description: ts!(
            "TV Samsung 4K (Tizen 7.0, 2023), con los límites de la gama más sencilla: MKV/MP4/TS/WebM, H.264 de 8 bits y HEVC de 10 bits hasta 50 Mbps, VP9 hasta 50 y AV1 hasta 40, 4K60 con HDR, audio AAC/AC3/EAC3/MP3/Opus. Sin DTS.",
            "Samsung 4K TV (Tizen 7.0, 2023), with the limits of the most basic range: MKV/MP4/TS/WebM, 8-bit H.264 and 10-bit HEVC up to 50 Mbps, VP9 up to 50 and AV1 up to 40, 4K60 with HDR, AAC/AC3/EAC3/MP3/Opus audio. No DTS."
        )
        .to_string(),
        containers: svec(&["mkv", "mp4", "m4v", "ts", "webm"]),
        video_codecs: svec(&["h264", "hevc", "vp9", "vp8", "av1", "mpeg2"]),
        max_video_bit_depth: 10,
        video_codec_limits: limits(&[
            ("h264", limit(8, 3840, 2160, 60.0, Some(50_000))),
            ("hevc", limit(10, 3840, 2160, 60.0, Some(50_000))),
            ("vp9", limit(10, 3840, 2160, 60.0, Some(50_000))),
            ("vp8", limit(8, 1920, 1080, 60.0, Some(20_000))),
            ("av1", limit(10, 3840, 2160, 60.0, Some(40_000))),
            ("mpeg2", limit(8, 1920, 1080, 60.0, Some(20_000))),
        ]),
        allow_hdr: true,
        audio_codecs: svec(&["aac", "ac3", "eac3", "mp3", "pcm", "opus", "vorbis"]),
        max_audio_channels: 6,
        subtitle_codecs: svec(&["webvtt", "subrip", "mov_text", "ass", "ssa"]),
        bitmap_subtitle_forces_transcode: true,
        styled_subtitle_forces_transcode: false,
        max_bitrate_kbps: None,
        sources: vec![
            source(
                "containers",
                SAMSUNG_2023_VIDEO_SPECS,
                "2023 TV video specifications, every UHD table: file extensions .avi .mkv .asf .wmv .mp4 .mov .3gp .vro .mpg .mpeg .ts .tp .trp .flv .vob .svi .m2ts .mts and .webm. The profile keeps MKV/MP4/TS/WebM so that HEVC (only supported in MKV/MP4/TS per the decoder limitations) is never accepted in the narrower containers. Consulted 2026-12-31.",
            ),
            source(
                "containers",
                JELLYFIN_WEB_PROFILE,
                "jellyfin-web direct-plays mkv, ts, webm and \"mp4,m4v\" on Tizen. Samsung does not name the .m4v extension. Consulted 2026-12-31.",
            ),
            source(
                "video_codecs",
                SAMSUNG_2023_VIDEO_SPECS,
                "Every 2023 UHD table lists H.264 BP/MP/HP, HEVC, AV1, MPEG-2, VP9 (Profile 0/2, WebM) and VP8 (WebM). MPEG-4 SP/ASP is listed too, but jellyfin-web does not declare it for Tizen, so it is left out. Consulted 2026-12-31.",
            ),
            source(
                "video_codecs",
                JELLYFIN_WEB_PROFILE,
                "On Tizen, MKV and MP4 declare h264, hevc, mpeg2video, vc1, msmpeg4v2, vp9 and av1, but not mpeg4 (\"New Samsung TV don't support XviD/DivX\"), so the server re-encodes MPEG-4. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.h264.max_bit_depth",
                SAMSUNG_2023_VIDEO_SPECS,
                "UHD tables: H.264 BP/MP/HP, all of them 8-bit profiles. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.h264.max_width",
                SAMSUNG_2023_VIDEO_SPECS,
                "23TV_BASIC1 (UHD), the lowest UHD range: H.264 BP/MP/HP 3840x2160 at 30 fps and 1920x1080 at 60 fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.h264.max_fps",
                SAMSUNG_2023_VIDEO_SPECS,
                "23TV_BASIC1 (UHD), the lowest UHD range: H.264 BP/MP/HP 3840x2160 at 30 fps and 1920x1080 at 60 fps. muxdesk has one fps limit per codec, so 60 is used to keep 1080p60 right; 4K H.264 above 30 fps depends on the range (30 fps in BASIC1 and BASIC3, 60 in the others) and is not flagged. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.h264.max_bitrate_kbps",
                SAMSUNG_2023_VIDEO_SPECS,
                "23TV_BASIC1 (UHD), the lowest UHD range: H.264 BP/MP/HP 50 Mbps. The other UHD ranges say 60 to 100 Mbps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.hevc.max_bit_depth",
                SAMSUNG_2023_VIDEO_SPECS,
                "23TV_BASIC1, BASIC2 and BASIC3 (UHD): HEVC Main, Main10; STANDARD1: Main10. PREMIUM3 and PREMIUM4 write only \"Main\", although they are the higher ranges. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.hevc.max_width",
                SAMSUNG_2023_VIDEO_SPECS,
                "23TV_BASIC1 (UHD), the lowest UHD range: HEVC (H.265 - Main, Main10) 3840x2160 at 60 fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.hevc.max_fps",
                SAMSUNG_2023_VIDEO_SPECS,
                "23TV_BASIC1 (UHD), the lowest UHD range: HEVC (H.265 - Main, Main10) 3840x2160 at 60 fps. 120 fps is listed only for some ranges (PREMIUM3, PREMIUM4 and BASIC2). Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.hevc.max_bitrate_kbps",
                SAMSUNG_2023_VIDEO_SPECS,
                "23TV_BASIC1 (UHD), the lowest UHD range: HEVC (H.265 - Main, Main10) 50 Mbps. The other UHD ranges say 80 to 100 Mbps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp9.max_bit_depth",
                SAMSUNG_2023_VIDEO_SPECS,
                "UHD tables: VP9 (Profile 0/2), and Profile 2 is the 10-bit profile. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp9.max_width",
                SAMSUNG_2023_VIDEO_SPECS,
                "23TV_BASIC1 (UHD), the lowest UHD range: VP9 (Profile 0/2) 3840x2160 at 60 fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp9.max_fps",
                SAMSUNG_2023_VIDEO_SPECS,
                "23TV_BASIC1 (UHD), the lowest UHD range: VP9 (Profile 0/2) 3840x2160 at 60 fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp9.max_bitrate_kbps",
                SAMSUNG_2023_VIDEO_SPECS,
                "23TV_BASIC1 (UHD), the lowest UHD range: VP9 (Profile 0/2) 50 Mbps. The other UHD ranges say 80 to 100 Mbps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp8.max_width",
                SAMSUNG_2023_VIDEO_SPECS,
                "23TV_BASIC1 (UHD), the lowest UHD range: VP8 1920x1080 at 60 fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp8.max_fps",
                SAMSUNG_2023_VIDEO_SPECS,
                "23TV_BASIC1 (UHD), the lowest UHD range: VP8 1920x1080 at 60 fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp8.max_bitrate_kbps",
                SAMSUNG_2023_VIDEO_SPECS,
                "23TV_BASIC1 (UHD), the lowest UHD range: VP8 20 Mbps. The other UHD ranges say 20 to 70 Mbps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.av1.max_bit_depth",
                JELLYFIN_WEB_PROFILE,
                "Samsung states no bit depth for AV1. jellyfin-web allows the AV1 Main profile (8-bit and 10-bit) on Tizen 5.5 and later; Samsung does not confirm it. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.av1.max_width",
                SAMSUNG_2023_VIDEO_SPECS,
                "23TV_BASIC1 (UHD), the lowest UHD range: AV1 3840x2160 at 60 fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.av1.max_fps",
                SAMSUNG_2023_VIDEO_SPECS,
                "23TV_BASIC1 (UHD), the lowest UHD range: AV1 3840x2160 at 60 fps. 120 fps is listed only for some ranges (PREMIUM3, PREMIUM4 and BASIC2). Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.av1.max_bitrate_kbps",
                SAMSUNG_2023_VIDEO_SPECS,
                "23TV_BASIC1 (UHD), the lowest UHD range: AV1 40 Mbps. The other UHD ranges say 40 to 100 Mbps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.mpeg2.max_width",
                SAMSUNG_2023_VIDEO_SPECS,
                "23TV_BASIC1 (UHD), the lowest UHD range: MPEG-2 1920x1080 at 60 fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.mpeg2.max_fps",
                SAMSUNG_2023_VIDEO_SPECS,
                "23TV_BASIC1 (UHD), the lowest UHD range: MPEG-2 1920x1080 at 60 fps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.mpeg2.max_bitrate_kbps",
                SAMSUNG_2023_VIDEO_SPECS,
                "23TV_BASIC1 (UHD), the lowest UHD range: MPEG-2 20 Mbps. The other UHD ranges say 20 to 70 Mbps. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.vp8.max_bit_depth",
                SAMSUNG_2023_VIDEO_SPECS,
                "The VP8 row mentions no 10-bit variant; VP8 is an 8-bit codec. Consulted 2026-12-31.",
            ),
            source(
                "video_codec_limits.mpeg2.max_bit_depth",
                SAMSUNG_2023_VIDEO_SPECS,
                "The MPEG-2 row mentions no 10-bit variant; MPEG-2 is an 8-bit codec. Consulted 2026-12-31.",
            ),
            source(
                "allow_hdr",
                JELLYFIN_WEB_PROFILE,
                "jellyfin-web browserDeviceProfile.js: supportsHdr10/supportsHlg return true for Tizen (HDR10, HDR10+, HLG) and note that Tizen TVs do not support Dolby Vision at all. Consulted 2026-12-31.",
            ),
            source(
                "audio_codecs",
                SAMSUNG_2023_VIDEO_SPECS,
                "UHD tables, audio column: AC3, LPCM, ADPCM, AAC, HE-AAC, WMA, DD+, MP3, MPEG-H, AC-4, OPUS, G.711, and Vorbis for WebM. DTS is not supported since the 2023 models. FLAC is not listed, and jellyfin-web notes that it plays with a delay on Tizen. Consulted 2026-12-31.",
            ),
            source(
                "max_audio_channels",
                SAMSUNG_2023_VIDEO_SPECS,
                "2023 TV video specifications, audio decoder limitations: Vorbis, DD+ and WMA 10 Pro are documented as 5.1 channel supported. Consulted 2026-12-31.",
            ),
            source(
                "subtitle_codecs",
                JELLYFIN_WEB_PROFILE,
                "jellyfin-web browserDeviceProfile.js declares vtt, ass and ssa as external subtitle profiles rendered by the Tizen client. Consulted 2026-12-31.",
            ),
            source(
                "subtitle_codecs",
                JELLYFIN_STREAM_BUILDER,
                "StreamBuilder.GetSubtitleProfile: an embedded text subtitle (SRT, mov_text) is converted to the WebVTT file the client declares as External, and External does not stop direct play, so the video is sent untouched. Consulted 2026-12-31.",
            ),
            source(
                "bitmap_subtitle_forces_transcode",
                SAMSUNG_2023_VIDEO_SPECS,
                "The 2023 UHD tables list no bitmap subtitle format; jellyfin-web only renders vtt/ass/ssa text tracks on Tizen, so PGS/VobSub must be burned in. Consulted 2026-12-31.",
            ),
            source(
                "styled_subtitle_forces_transcode",
                JELLYFIN_WEB_PROFILE,
                "jellyfin-web declares ass and ssa as External subtitle profiles by default (enableSsaRender is on), so the Tizen client draws them and the video is not re-encoded. Consulted 2026-12-31.",
            ),
        ],
    },
    SAMSUNG_2023_VIDEO_SPECS,
    "HEVC Main10 and VP9 Profile 2 are the highest profiles listed, 10-bit. Consulted 2026-12-31.",
)
}
