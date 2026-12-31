//! Fixture tests for Jellyfin session parsing and the local HTTP `/Sessions` reader.
//! No real Jellyfin server is used: requests go to a listener on 127.0.0.1.

use muxdesk_core::i18n::{Lang, set_lang};
use muxdesk_core::{
    JellyfinConfig, PathMapping, PlayMethod, PlaybackSession, TranscodeReason, active_sessions,
    map_server_path, parse_path_mapping, parse_sessions,
};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

fn cfg(url: String, key: &str) -> JellyfinConfig {
    JellyfinConfig {
        enabled: true,
        base_url: url,
        api_key: key.to_string(),
        library_id: None,
    }
}

fn serve_once(response: Vec<u8>) -> (String, thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake server");
    let addr = listener.local_addr().expect("local addr");
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept request");
        let mut request = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = stream.read(&mut buf).expect("read request");
            if n == 0 {
                break;
            }
            request.extend_from_slice(&buf[..n]);
            if request.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        stream.write_all(&response).expect("write response");
        let _ = stream.flush();
        let _ = stream.shutdown(std::net::Shutdown::Both);
        String::from_utf8_lossy(&request).into_owned()
    });
    (format!("http://{addr}"), handle)
}

fn http_response(status: &str, headers: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

const DIRECT_PLAY_FIXTURE: &str = r#"[
  {
    "PlayState": {"PlayMethod": "DirectPlay"},
    "Client": "Jellyfin Web",
    "DeviceName": "Living Room TV",
    "UserName": "alice-private",
    "UserId": "11111111-2222-3333-4444-555555555555",
    "RemoteEndPoint": "192.168.1.50",
    "NowPlayingItem": {
      "Name": "Movie.mp4",
      "SeriesName": null,
      "Path": "/media/movies/Movie.mp4"
    },
    "TranscodingInfo": null
  },
  {
    "PlayState": {"PlayMethod": "DirectPlay"},
    "Client": "Idle Client",
    "DeviceName": "Bedroom",
    "NowPlayingItem": null
  },
  {
    "Client": "No PlayState",
    "DeviceName": "Kitchen"
  }
]"#;

#[test]
fn parses_direct_play_and_ignores_idle_sessions() {
    let sessions = parse_sessions(DIRECT_PLAY_FIXTURE).expect("parse sessions");
    assert_eq!(sessions.len(), 1);
    let session = &sessions[0];
    assert_eq!(session.client, "Jellyfin Web");
    assert_eq!(session.device_name, "Living Room TV");
    assert_eq!(session.item_name, "Movie.mp4");
    assert_eq!(session.series_name, None);
    assert_eq!(
        session.server_path.as_deref(),
        Some("/media/movies/Movie.mp4")
    );
    assert_eq!(session.play_method, PlayMethod::DirectPlay);
    assert_eq!(session.play_method.as_str(), "direct_play");
    assert!(session.transcode_reasons.is_empty());
    assert_eq!(session.video_direct, None);
    assert_eq!(session.audio_direct, None);
    assert_eq!(session.target_container, None);
    assert_eq!(session.target_video_codec, None);
    assert_eq!(session.target_audio_codec, None);
    assert_eq!(session.target_bitrate, None);

    let json = serde_json::to_string(session).expect("serialize session");
    for private in [
        "alice-private",
        "11111111-2222-3333-4444-555555555555",
        "192.168.1.50",
    ] {
        assert!(!json.contains(private), "leaked {private}: {json}");
    }
}

#[test]
fn parses_transcode_with_several_reasons_and_target() {
    let json = r#"[
      {
        "PlayState": {"PlayMethod": "Transcode"},
        "Client": "Findroid",
        "DeviceName": "Phone",
        "NowPlayingItem": {
          "Name": "Episode.mkv",
          "SeriesName": "Some Show",
          "Path": "/media/tv/Some Show/S01E01.mkv"
        },
        "TranscodingInfo": {
          "AudioCodec": "aac",
          "VideoCodec": "h264",
          "Container": "mp4",
          "IsVideoDirect": false,
          "IsAudioDirect": true,
          "Bitrate": 6000000,
          "TranscodeReasons": [
            "ContainerNotSupported",
            "VideoCodecNotSupported",
            "AudioChannelsNotSupported"
          ]
        }
      }
    ]"#;
    let sessions = parse_sessions(json).expect("parse transcode session");
    assert_eq!(sessions.len(), 1);
    let session = &sessions[0];
    assert_eq!(session.play_method, PlayMethod::Transcode);
    assert_eq!(
        session
            .transcode_reasons
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>(),
        [
            "ContainerNotSupported",
            "VideoCodecNotSupported",
            "AudioChannelsNotSupported"
        ]
    );
    assert_eq!(session.video_direct, Some(false));
    assert_eq!(session.audio_direct, Some(true));
    assert_eq!(session.target_container.as_deref(), Some("mp4"));
    assert_eq!(session.target_video_codec.as_deref(), Some("h264"));
    assert_eq!(session.target_audio_codec.as_deref(), Some("aac"));
    assert_eq!(session.target_bitrate, Some(6_000_000));
    assert_eq!(session.series_name.as_deref(), Some("Some Show"));
}

#[test]
fn parses_string_reason_form_and_unknown_reasons() {
    let json = r#"[
      {
        "PlayState": {"PlayMethod": "Transcode"},
        "Client": "Old Client",
        "NowPlayingItem": {"Name": "A.mkv", "Path": "/media/A.mkv"},
        "TranscodingInfo": {
          "TranscodeReasons": "ContainerNotSupported, VideoCodecNotSupported"
        }
      },
      {
        "PlayState": {"PlayMethod": "Transcode"},
        "Client": "New Server Client",
        "NowPlayingItem": {"Name": "B.mkv"},
        "TranscodingInfo": {
          "TranscodeReasons": ["FutureReasonFromNewerServer"]
        }
      }
    ]"#;
    let sessions = parse_sessions(json).expect("parse string reasons");
    assert_eq!(
        sessions[0]
            .transcode_reasons
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>(),
        ["ContainerNotSupported", "VideoCodecNotSupported"]
    );
    let unknown = &sessions[1].transcode_reasons[0];
    assert_eq!(unknown.name, "FutureReasonFromNewerServer");
    assert!(!unknown.is_known());
    assert_eq!(unknown.explanation(), "FutureReasonFromNewerServer");
}

#[test]
fn missing_and_null_fields_are_accepted() {
    let json = r#"[
      {
        "PlayState": null,
        "Client": null,
        "DeviceName": null,
        "NowPlayingItem": {
          "Name": null,
          "SeriesName": null,
          "Path": null
        },
        "TranscodingInfo": null
      },
      {
        "NowPlayingItem": {"Name": "NullInfo.mkv"},
        "TranscodingInfo": {
          "Container": null,
          "VideoCodec": null,
          "AudioCodec": null,
          "IsVideoDirect": null,
          "IsAudioDirect": null,
          "Bitrate": null,
          "TranscodeReasons": null
        }
      }
    ]"#;
    let sessions = parse_sessions(json).expect("parse null fields");
    assert_eq!(sessions.len(), 2);
    let first = &sessions[0];
    assert_eq!(first.client, "");
    assert_eq!(first.device_name, "");
    assert_eq!(first.item_name, "");
    assert_eq!(first.series_name, None);
    assert_eq!(first.server_path, None);
    assert_eq!(first.play_method, PlayMethod::Unknown);
    assert!(first.transcode_reasons.is_empty());
    assert_eq!(first.video_direct, None);
    assert_eq!(first.audio_direct, None);

    let second = &sessions[1];
    assert_eq!(second.target_container, None);
    assert_eq!(second.target_video_codec, None);
    assert_eq!(second.target_audio_codec, None);
    assert_eq!(second.target_bitrate, None);
    assert!(second.transcode_reasons.is_empty());
}

#[test]
fn play_method_accepts_known_names_and_falls_back_to_unknown() {
    let json = r#"[
      {"PlayState":{"PlayMethod":"DirectStream"},"NowPlayingItem":{"Name":"a"}},
      {"PlayState":{"PlayMethod":"direct_play"},"NowPlayingItem":{"Name":"b"}},
      {"PlayState":{"PlayMethod":"SomethingNew"},"NowPlayingItem":{"Name":"c"}},
      {"PlayState":{"PlayMethod":2},"NowPlayingItem":{"Name":"d"}}
    ]"#;
    let methods: Vec<_> = parse_sessions(json)
        .expect("parse methods")
        .into_iter()
        .map(|s| s.play_method)
        .collect();
    assert_eq!(
        methods,
        [
            PlayMethod::DirectStream,
            PlayMethod::DirectPlay,
            PlayMethod::Unknown,
            PlayMethod::DirectPlay
        ]
    );
}

#[test]
fn malformed_json_is_an_error() {
    assert!(parse_sessions("{not json").is_err());
    assert!(parse_sessions("{}").is_err());
    assert!(parse_sessions(r#"[{"NowPlayingItem": "not an object"}]"#).is_err());
    assert!(parse_sessions("").is_err());
}

#[test]
fn every_jellyfin_transcode_reason_has_spanish_and_english_explanations() {
    let reasons = [
        "ContainerNotSupported",
        "VideoCodecNotSupported",
        "AudioCodecNotSupported",
        "SubtitleCodecNotSupported",
        "AudioIsExternal",
        "SecondaryAudioNotSupported",
        "StreamCountExceedsLimit",
        "VideoProfileNotSupported",
        "VideoRangeTypeNotSupported",
        "VideoCodecTagNotSupported",
        "VideoLevelNotSupported",
        "VideoResolutionNotSupported",
        "VideoBitDepthNotSupported",
        "VideoFramerateNotSupported",
        "VideoRotationNotSupported",
        "RefFramesNotSupported",
        "AnamorphicVideoNotSupported",
        "InterlacedVideoNotSupported",
        "AudioChannelsNotSupported",
        "AudioProfileNotSupported",
        "AudioSampleRateNotSupported",
        "AudioBitDepthNotSupported",
        "ContainerBitrateExceedsLimit",
        "VideoBitrateNotSupported",
        "AudioBitrateNotSupported",
        "UnknownVideoStreamInfo",
        "UnknownAudioStreamInfo",
        "DirectPlayError",
    ];
    set_lang(Lang::Es);
    let spanish: Vec<String> = reasons
        .iter()
        .map(|name| {
            let reason = TranscodeReason::new(*name);
            assert!(reason.is_known(), "missing Spanish explanation for {name}");
            let text = reason.explanation();
            assert_ne!(text, *name, "Spanish explanation missing for {name}");
            text
        })
        .collect();
    set_lang(Lang::En);
    for (name, es) in reasons.iter().zip(&spanish) {
        let reason = TranscodeReason::new(*name);
        assert!(reason.is_known(), "missing English explanation for {name}");
        let en = reason.explanation();
        assert_ne!(en, *name, "English explanation missing for {name}");
        assert_ne!(en, *es, "{name} should differ between languages");
    }
}

#[test]
fn active_sessions_requests_sessions_and_reads_chunked_json() {
    let body = DIRECT_PLAY_FIXTURE;
    let split = body.len() / 2;
    let chunked = format!(
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{}\r\n{:x}\r\n{}\r\n0\r\n\r\n",
        split,
        &body[..split],
        body.len() - split,
        &body[split..]
    )
    .into_bytes();
    let (url, handle) = serve_once(chunked);
    let sessions = active_sessions(&cfg(url, "secret-token")).expect("active sessions");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].item_name, "Movie.mp4");
    let request = handle.join().expect("server thread");
    assert!(
        request.starts_with("GET /Sessions HTTP/1.1\r\n"),
        "{request}"
    );
    assert!(request.contains("Authorization: MediaBrowser Token=\"secret-token\"\r\n"));
}

#[test]
fn active_sessions_rejects_a_truncated_response_without_returning_a_partial_list() {
    let partial = r#"[{"Client":"Fake","NowPlayingItem":{"Name":"Movie.mp4"}}]"#;
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{partial}",
        partial.len() + 500
    )
    .into_bytes();
    let (url, handle) = serve_once(response);
    let error = active_sessions(&cfg(url, "secret-token")).expect_err("truncated body must fail");
    assert!(!error.is_empty());
    handle.join().expect("server thread");

    let chunked =
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\n[{\"Cl"
            .to_vec();
    let (url, handle) = serve_once(chunked);
    assert!(active_sessions(&cfg(url, "secret-token")).is_err());
    handle.join().expect("server thread");
}

#[test]
fn active_sessions_401_error_never_contains_the_api_key() {
    let body = r#"{"error":"bad key secret-key-123"}"#;
    let (url, handle) = serve_once(http_response(
        "401 Unauthorized",
        "Content-Type: application/json\r\n",
        body,
    ));
    let error = active_sessions(&cfg(url, "secret-key-123")).expect_err("401 must fail");
    assert!(error.contains("401"), "{error}");
    assert!(!error.contains("secret-key-123"), "{error}");
    handle.join().expect("server thread");
}

#[test]
fn path_mapping_respects_component_boundaries_and_longest_prefix() {
    let mappings = vec![
        parse_path_mapping("/data=/mnt/data").expect("map data"),
        parse_path_mapping("/data/special=/mnt/special").expect("map special"),
        parse_path_mapping("/database=/mnt/database").expect("map database"),
        parse_path_mapping(r"D:\Media=/mnt/windows-media").expect("map windows"),
    ];
    let mapped = |path: &str| map_server_path(path, &mappings);

    assert_eq!(
        mapped("/data/movie.mkv"),
        Some("/mnt/data/movie.mkv".into())
    );
    assert_eq!(mapped("/data"), Some("/mnt/data".into()));
    assert_eq!(
        mapped("/database/movie.mkv"),
        Some("/mnt/database/movie.mkv".into()),
        "/data must not match /database"
    );
    assert_eq!(
        mapped("/data/special/extra.mkv"),
        Some("/mnt/special/extra.mkv".into()),
        "longest prefix wins"
    );
    assert_eq!(
        mapped("/data/special2/extra.mkv"),
        Some("/mnt/data/special2/extra.mkv".into())
    );
    assert_eq!(mapped("/other/movie.mkv"), None);
    assert_eq!(
        mapped(r"D:\Media\Show\Episode.mkv"),
        Some("/mnt/windows-media/Show/Episode.mkv".into())
    );
    assert_eq!(
        mapped(r"D:\Media/Show\Part.mkv"),
        Some("/mnt/windows-media/Show/Part.mkv".into())
    );
    assert_eq!(
        map_server_path(r"E:\Media\Film.mkv", &mappings),
        None,
        "other drives must not match"
    );

    let root = parse_path_mapping("/=/mnt/root").expect("map root");
    assert_eq!(
        map_server_path("/movies/a.mkv", &[root]),
        Some("/mnt/root/movies/a.mkv".into())
    );

    for bad in ["", "/data", "=local", "/data=", "="] {
        assert!(PathMapping::parse(bad).is_err(), "{bad:?} must be rejected");
    }
}

#[test]
fn path_mapping_does_not_escape_the_local_prefix() {
    let mapping = vec![parse_path_mapping("/data=/mnt/data").expect("map")];
    assert_eq!(map_server_path("/data/../etc/passwd", &mapping), None);
}

#[test]
fn play_method_serializes_with_expected_names() {
    let all = [
        (PlayMethod::DirectPlay, "direct_play"),
        (PlayMethod::DirectStream, "direct_stream"),
        (PlayMethod::Transcode, "transcode"),
        (PlayMethod::Unknown, "unknown"),
    ];
    for (method, expected) in all {
        assert_eq!(method.to_string(), expected);
        assert_eq!(
            serde_json::to_value(method).expect("serialize"),
            serde_json::json!(expected)
        );
    }
    let session: PlaybackSession = parse_sessions(
        r#"[{"NowPlayingItem":{"Name":"x"},"PlayState":{"PlayMethod":"DirectPlay"}}]"#,
    )
    .expect("parse")
    .remove(0);
    assert_eq!(session.play_method, PlayMethod::DirectPlay);
}
