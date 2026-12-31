# Built-in device profiles

The profiles in `crates/core/src/device_profiles.rs` describe how muxdesk judges
whether a file plays directly on a popular streaming device. Every filled value
points to a page that was actually opened while writing the profile
(`ProfileSource`, consulted 2026-12-31); values the pages do not state stay
`None` or are left out instead of being guessed. Codec and container names are
the normalized names muxdesk's parsers produce (`h264`, `hevc`, `eac3`,
`subrip`, ...).

Sources in order of trust:

1. Manufacturer documents (links below).
2. The official Jellyfin client for that platform, pinned to the revision that
   was read: [jellyfin-web](https://github.com/jellyfin/jellyfin-web/blob/553a3459acd865bd36a5d95608afdee71623501e/src/scripts/browserDeviceProfile.js) (LG and Samsung), [jellyfin-chromecast](https://github.com/jellyfin/jellyfin-chromecast/blob/c2677827f830d905b5dee95315928086a3b264af/src/components/deviceprofileBuilder.ts),
   [jellyfin-androidtv](https://github.com/jellyfin/jellyfin-androidtv/blob/v0.20.3/app/src/main/java/org/jellyfin/androidtv/util/profile/deviceProfile.kt) (the client Fire TV runs) and [Swiftfin with AVPlayer](https://github.com/jellyfin/Swiftfin/blob/677a2cc1053d2349e1861e5ce6a35dd9073dc4bc/Shared/Objects/MediaPlayerType/MediaPlayerType%2BAVPlayer.swift) (Apple TV).
3. The Jellyfin server, for how subtitles are delivered: [StreamBuilder.cs](https://github.com/jellyfin/jellyfin/blob/208076efc56bcabe0168e56a6fca7d0262cf08dd/MediaBrowser.Model/Dlna/StreamBuilder.cs).

A codec that the maker lists but the Jellyfin client does not declare is left
out, because the server would re-encode it anyway.

## How to read the limits

- **Bitrate.** Makers document a maximum. muxdesk compares the average of the
  whole file, audio included. A file under the limit can still have peaks over
  it, and a file over the limit may play fine: the Jellyfin clients send one
  general limit (100 to 120 Mbps), not one per codec.
- **Resolution and frame rate.** A codec has one maximum of each. Google and LG,
  and Samsung in its basic range, allow H.264 at 4K30 and at 1080p60. The
  profiles list 4K and 60 fps, so 1080p60 files get the right verdict. The cost:
  a 4K H.264 file at 50 or 60 fps is reported as DirectPlay although those
  devices do not promise it.
- **HDR.** muxdesk only knows whether a video is HDR, not which kind. Dolby
  Vision profile 5 has no HDR10 fallback: Samsung TVs cannot play it, and the
  verdict does not say so.
- **Channels.** One limit for all audio codecs.

## Text subtitles

muxdesk reports a default text subtitle outside `subtitle_codecs` as
"Remux / Audio". That would be wrong for SRT on these clients.
`GetSubtitleProfile` in the server looks for a delivery that keeps direct play:

- LG, Samsung and Chromecast declare WebVTT as `External`. The server converts
  the SRT or `mov_text` track to a separate WebVTT file and sends the video
  untouched, so both are listed.
- Fire TV declares SRT as `Embed`: the player reads it from the MKV. `mov_text`
  is accepted the same way.
- Apple's player does not open MKV. The file is remuxed because of the
  container, and the SRT goes along as WebVTT inside HLS, so SRT is not listed.
  `mov_text` in MP4 is listed.

ASS/SSA cannot be converted to WebVTT. jellyfin-web draws it itself (LG,
Samsung). Chromecast, and Fire TV with its default settings, need it burned into
the video.

`DirectPlayProfile.styled_subtitle_forces_transcode` says that a default
ASS/SSA track the profile does not list is burned into the video instead of
being converted. It is `true` for Chromecast with Google TV 4K, Chromecast
3rd Gen, Fire TV Stick 4K Max and Apple TV 4K. Swiftfin's AVPlayer profile does
not name `ass` or `ssa`, and the server falls back to encoding a text track that
it can neither send nor convert. It is `false` for LG and Samsung (they list
`ass` and `ssa`, and jellyfin-web draws them itself) and for the four legacy
profiles. The field defaults to
`false` when an old custom profile file does not have it, so those profiles
keep the verdict they had before.

When the field is `true` and a default ASS/SSA track is not in
`subtitle_codecs`, muxdesk reports `StyledSubtitleActive` as a transcode. The
fix switches to a text subtitle the player accepts with the same language and
forced flag (inside or next to the file); it never converts ASS to SRT or
removes the styled track. Without such a replacement it reports a limit and
says what the person can do.

## Apple TV 4K — `apple_tv_4k`

Apple TV 4K (3rd generation, 2022) with Apple's own player (AVPlayer).

| Value | Source | Note |
| --- | --- | --- |
| Containers: mp4, m4v, mov | [Tech specs](https://support.apple.com/111839), [Swiftfin](https://github.com/jellyfin/Swiftfin/blob/677a2cc1053d2349e1861e5ce6a35dd9073dc4bc/Shared/Objects/MediaPlayerType/MediaPlayerType%2BAVPlayer.swift) | MKV is on neither list. |
| Video: h264 (8-bit), hevc (10-bit), both 3840x2160 at 60 fps | [Tech specs](https://support.apple.com/111839) | "SDR video with AVC/HEVC (Main/Main 10 profile) up to 2160p, 60 fps". Swiftfin also asks for the `hvc1` tag in HEVC, which muxdesk does not check. |
| HDR allowed | [Tech specs](https://support.apple.com/111839) | Dolby Vision (Profile 5), HDR10+, HDR10, HLG. |
| Audio: aac, ac3, eac3, mp3, flac, 8 channels | [Tech specs](https://support.apple.com/111839) | "E-AC-3 (Dolby Digital Plus 7.1 surround sound)". No DTS or TrueHD. |
| Subtitles: webvtt, mov_text; bitmap subtitles and styled ASS/SSA force a transcode | [HLS authoring specification](https://developer.apple.com/documentation/http-live-streaming/hls-authoring-specification-for-apple-devices), [StreamBuilder.cs](https://github.com/jellyfin/jellyfin/blob/208076efc56bcabe0168e56a6fca7d0262cf08dd/MediaBrowser.Model/Dlna/StreamBuilder.cs), [Swiftfin](https://github.com/jellyfin/Swiftfin/blob/677a2cc1053d2349e1861e5ce6a35dd9073dc4bc/Shared/Objects/MediaPlayerType/MediaPlayerType%2BAVPlayer.swift) | "Subtitles MUST be WebVTT [...] or IMSC1". See "Text subtitles" for `mov_text` and ASS/SSA. |

## Chromecast with Google TV 4K — `chromecast_gtv_4k`

Chromecast with Google TV (4K, 2020), receiving through Cast.

| Value | Source | Note |
| --- | --- | --- |
| Containers: mp4, m4v, webm | [Cast supported media](https://developers.google.com/cast/docs/media), [jellyfin-chromecast](https://github.com/jellyfin/jellyfin-chromecast/blob/c2677827f830d905b5dee95315928086a3b264af/src/components/deviceprofileBuilder.ts) | Google also lists MP2T, without HEVC; the client direct-plays only MP4 and WebM. |
| Video: h264 (8-bit), hevc (10-bit), vp9 (10-bit), all 3840x2160 at 60 fps | [Cast supported media](https://developers.google.com/cast/docs/media) | "H.264 High Profile up to level 5.1 (4Kx2K/30fps)", "HEVC / H.265 Main and Main10 Profiles up to level 5.1 (4Kx2K@60fps)", "VP9 Profile-2 up to 4Kx2K@60fps". See "How to read the limits" for H.264. |
| HDR allowed | [Device specs](https://support.google.com/chromecast/answer/3046409) | "Dolby Vision, VP9, and HLG decode", "HDR10 and HDR10+ wide color space". |
| Audio: aac, mp3, opus, vorbis, 2 channels | [Cast supported media](https://developers.google.com/cast/docs/media), [codecSupportHelper.ts](https://github.com/jellyfin/jellyfin-chromecast/blob/c2677827f830d905b5dee95315928086a3b264af/src/components/codecSupportHelper.ts) | AC-3 and E-AC-3 are passthrough only. The client notes that Cast does not support AAC 5.1. FLAC is declared for music, not for video. |
| Subtitles: webvtt, subrip, mov_text; bitmap subtitles force a transcode; styled ASS/SSA forces a burn-in transcode | [jellyfin-chromecast](https://github.com/jellyfin/jellyfin-chromecast/blob/c2677827f830d905b5dee95315928086a3b264af/src/components/deviceprofileBuilder.ts), [StreamBuilder.cs](https://github.com/jellyfin/jellyfin/blob/208076efc56bcabe0168e56a6fca7d0262cf08dd/MediaBrowser.Model/Dlna/StreamBuilder.cs) | The client declares only WebVTT. |

## Chromecast 3rd Gen — `chromecast_3rd_gen`

Chromecast (3rd generation, 2018, 1080p). Containers, audio and subtitles as above.

| Value | Source | Note |
| --- | --- | --- |
| Video: h264 (8-bit, 1920x1080, 60 fps), vp8 (8-bit, 1920x1080, 30 fps) | [Cast supported media](https://developers.google.com/cast/docs/media) | "H.264 High Profile up to level 4.2 (1080p/60fps)", "VP8 (720p/60fps or 1080p/30fps)". No HEVC. VP8 at 720p60 is reported as a transcode, although it plays. |
| HDR blocked | [Cast supported media](https://developers.google.com/cast/docs/media) | HDR is only listed for Chromecast Ultra. |

## Fire TV Stick 4K Max — `fire_tv_stick_4k_max`

Fire TV Stick 4K Max (2nd generation, 2023), with the Jellyfin Android TV client.

| Value | Source | Note |
| --- | --- | --- |
| Containers: mkv, mp4, m4v, mov, webm, ts | [jellyfin-androidtv](https://github.com/jellyfin/jellyfin-androidtv/blob/v0.20.3/app/src/main/java/org/jellyfin/androidtv/util/profile/deviceProfile.kt) | Amazon lists no file containers. |
| Video: h264 (8-bit, 20 Mbps), hevc (10-bit, 35 Mbps), vp9 (10-bit, 30 Mbps), av1 (10-bit, 100 Mbps), all 3840x2160 at 60 fps; mpeg2 (1080p60), vp8 (1080p30) | [Amazon device specifications](https://developer.amazon.com/docs/device-specs/device-specifications-fire-tv-streaming-media-player.html) | MPEG-4 is listed by Amazon but not declared by the client. For 10-bit H.264 see "What could not be confirmed". |
| HDR allowed | [Amazon device specifications](https://developer.amazon.com/docs/device-specs/device-specifications-fire-tv-streaming-media-player.html) | HDR10, HDR10+, HLG, Dolby Vision. The client avoids files with both Dolby Vision and HDR10+ on this model because of a known defect. |
| Audio: aac, ac3, eac3, mp3, flac, opus, vorbis, pcm, 8 channels | [Amazon device specifications](https://developer.amazon.com/docs/device-specs/device-specifications-fire-tv-streaming-media-player.html) | AC3 and EAC3 are listed without "passthrough"; TrueHD, DTS and DTS-HD are listed as passthrough. |
| Subtitles: subrip, webvtt, mov_text; bitmap subtitles do **not** force a transcode; styled ASS/SSA forces a burn-in transcode | [jellyfin-androidtv](https://github.com/jellyfin/jellyfin-androidtv/blob/v0.20.3/app/src/main/java/org/jellyfin/androidtv/util/profile/deviceProfile.kt), [StreamBuilder.cs](https://github.com/jellyfin/jellyfin/blob/208076efc56bcabe0168e56a6fca7d0262cf08dd/MediaBrowser.Model/Dlna/StreamBuilder.cs) | PGS (on by default), VobSub and DVB are declared as `Embed`. ASS/SSA are declared as `Encode` unless the user turns on libass. |

## LG webOS TV 4K — `lg_webos_uhd`

LG Ultra HD models with webOS 6.0 (2021).

| Value | Source | Note |
| --- | --- | --- |
| Containers: mkv, mp4, m4v, ts | [AV Format on webOS TV 6.0](https://webostv.developer.lge.com/develop/specifications/video-audio-60) | WebM is not on LG's page. |
| Video: h264 (8-bit, 50 Mbps), hevc (10-bit, 60 Mbps), vp9 and av1 (10-bit, 50 Mbps), all 3840x2160 at 60 fps | [AV Format on webOS TV 6.0](https://webostv.developer.lge.com/develop/specifications/video-audio-60) | Rate table for "Ultra HD models". H.264 is 4K30 on all of them and 4K60 on some. |
| HDR allowed | [jellyfin-web](https://github.com/jellyfin/jellyfin-web/blob/553a3459acd865bd36a5d95608afdee71623501e/src/scripts/browserDeviceProfile.js) | HDR10 and HLG on webOS. LG's page does not mention HDR. |
| Audio: aac, ac3, eac3, 6 channels | [AV Format on webOS TV 6.0](https://webostv.developer.lge.com/develop/specifications/video-audio-60) | The general MKV row also lists DTS, MP3 and PCM. jellyfin-web says DTS does not work on webOS 5.0 to 22. |
| Subtitles: webvtt, subrip, mov_text, ass, ssa; bitmap subtitles force a transcode; styled ASS/SSA does not force a transcode | [jellyfin-web](https://github.com/jellyfin/jellyfin-web/blob/553a3459acd865bd36a5d95608afdee71623501e/src/scripts/browserDeviceProfile.js), [StreamBuilder.cs](https://github.com/jellyfin/jellyfin/blob/208076efc56bcabe0168e56a6fca7d0262cf08dd/MediaBrowser.Model/Dlna/StreamBuilder.cs) | jellyfin-web can draw PGS, but the option is off by default. It declares `ass` and `ssa` as External subtitle profiles by default, so the TV renders them. |

## Samsung Tizen TV 4K — `samsung_tizen_uhd`

Samsung UHD models from 2023 (Tizen 7.0). Samsung publishes one table per range.
The profile takes the lowest value of each row, which is that of
23TV_BASIC1 (UHD), because it cannot know the range.

| Value | Source | Note |
| --- | --- | --- |
| Containers: mkv, mp4, m4v, ts, webm | [2023 TV video specifications](https://developer.samsung.com/smarttv/develop/specifications/media-specifications/2023-tv-video-specifications.html), [jellyfin-web](https://github.com/jellyfin/jellyfin-web/blob/553a3459acd865bd36a5d95608afdee71623501e/src/scripts/browserDeviceProfile.js) | "HEVC: Supported only for MKV/MP4/TS containers", so AVI, MOV and the rest are left out. |
| Video: h264 (8-bit, 50 Mbps), hevc (10-bit, 50 Mbps), vp9 (10-bit, 50 Mbps), av1 (10-bit, 40 Mbps), all 3840x2160 at 60 fps; mpeg2 and vp8 (1080p60, 20 Mbps) | [2023 TV video specifications](https://developer.samsung.com/smarttv/develop/specifications/media-specifications/2023-tv-video-specifications.html) | Higher ranges reach 100 Mbps, and 120 fps in HEVC and AV1. MPEG-4 is not declared by jellyfin-web. |
| HDR allowed | [jellyfin-web](https://github.com/jellyfin/jellyfin-web/blob/553a3459acd865bd36a5d95608afdee71623501e/src/scripts/browserDeviceProfile.js) | HDR10, HDR10+ and HLG. "Tizen TV does not support Dolby Vision at all, but it can safely play the HDR fallback". |
| Audio: aac, ac3, eac3, mp3, pcm, opus, vorbis, 6 channels | [2023 TV video specifications](https://developer.samsung.com/smarttv/develop/specifications/media-specifications/2023-tv-video-specifications.html) | "DD+: 5.1 channel supported". No DTS since 2023. |
| Subtitles: webvtt, subrip, mov_text, ass, ssa; bitmap subtitles force a transcode; styled ASS/SSA does not force a transcode | [jellyfin-web](https://github.com/jellyfin/jellyfin-web/blob/553a3459acd865bd36a5d95608afdee71623501e/src/scripts/browserDeviceProfile.js), [StreamBuilder.cs](https://github.com/jellyfin/jellyfin/blob/208076efc56bcabe0168e56a6fca7d0262cf08dd/MediaBrowser.Model/Dlna/StreamBuilder.cs) | Same client as LG. |

`max_bitrate_kbps` is not set in any profile: no maker documents a general limit.

## What could not be confirmed

- **10-bit H.264 on Fire TV.** The H.264 row says "High 10 Profile Level 5.2",
  but the color format row of the same device says "Support 8bit-10bit color
  depth (HEVC/VP9/AV1)". The profile stays at 8-bit. The Jellyfin client asks the
  device at run time.
- **LG and the codecs of Ultra HD models.** The rate table includes VP9 and AV1
  for them; a later constraint names only H.264 and HEVC, and only AAC and Dolby
  audio. MPEG-2, VP8, MP3 and PCM are left out, though they may well play.
- **10-bit VP9 on LG and 10-bit AV1 on LG and Samsung.** It comes from
  jellyfin-web, not from the makers.
- **LG audio channels.** LG gives no limit for AAC or Dolby in video files.
  6 channels is an assumption.
- **`mov_text` on Apple TV.** The Jellyfin server sends the file untouched. No
  Apple page consulted says that the subtitle is shown.
- **ASS/SSA on Apple TV.** The burn-in follows from the server code, not from a
  statement in the Swiftfin profile.
- **Chroma sub-sampling.** No page spells out 4:2:0. It follows from the codec
  profiles they name.
- Nothing here was tested on real hardware.

## Where another player gives another verdict

- **Apple TV.** Swiftfin's default player in the revision read is mpv, which
  opens MKV and decodes DTS. With it, many files the profile reports as
  "Remux / Audio" play directly.
- **Chromecast with Google TV.** It can also run the Jellyfin Android TV app,
  which opens MKV. The profile describes casting.
- **DTS and TrueHD on Fire TV.** The Jellyfin client can decode them in software.
  The profile follows Amazon, which lists them as passthrough.
