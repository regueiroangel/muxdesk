//! CLI tests for `muxdesk jellyfin sessions` against a fake HTTP server on
//! 127.0.0.1 port 0. No real Jellyfin server is used.

use serde_json::Value;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);
const SECRET: &str = "super-secret-api-key-12345";

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("muxdesk_cli_sessions_{label}_{pid}_{id}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn config_dir(&self) -> PathBuf {
        self.path.join("config")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn run_cli(tmp: &TempDir, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_muxdesk"))
        .env("MUXDESK_CONFIG_DIR", tmp.config_dir())
        .env("MUXDESK_LANG", "en")
        .env("HOME", tmp.path())
        .args(args)
        .output()
        .expect("spawn muxdesk binary")
}

fn stdout_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

struct FakeServer {
    url: String,
    handle: Option<thread::JoinHandle<String>>,
}

impl FakeServer {
    fn start(response: Vec<u8>) -> Self {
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
        Self {
            url: format!("http://{addr}"),
            handle: Some(handle),
        }
    }

    fn with_body(status: &str, body: &str) -> Self {
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes();
        Self::start(response)
    }

    fn chunked(body: &str) -> Self {
        let split = body.len() / 2;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{}\r\n{:x}\r\n{}\r\n0\r\n\r\n",
            split,
            &body[..split],
            body.len() - split,
            &body[split..]
        )
        .into_bytes();
        Self::start(response)
    }

    fn request(mut self) -> String {
        self.handle
            .take()
            .expect("request handle")
            .join()
            .expect("server thread")
    }
}

fn sessions_fixture(server_path: &str) -> String {
    format!(
        r#"[
  {{
    "PlayState": {{"PlayMethod": "Transcode"}},
    "Client": "Fake Web",
    "DeviceName": "Test TV",
    "UserName": "private-user",
    "UserId": "11111111-2222-3333-4444-555555555555",
    "RemoteEndPoint": "192.168.1.77",
    "NowPlayingItem": {{
      "Name": "Sample.mp4",
      "SeriesName": "Test Show",
      "Path": "{server_path}"
    }},
    "TranscodingInfo": {{
      "AudioCodec": "aac",
      "VideoCodec": "h264",
      "Container": "mp4",
      "IsVideoDirect": false,
      "IsAudioDirect": true,
      "Bitrate": 5000000,
      "TranscodeReasons": ["ContainerNotSupported", "VideoCodecNotSupported"]
    }}
  }},
  {{
    "Client": "Idle",
    "DeviceName": "Spare TV",
    "NowPlayingItem": null
  }}
]"#
    )
}

fn generate_sample_mp4(dir: &Path, name: &str) -> PathBuf {
    fs::create_dir_all(dir).expect("create sample folder");
    let out_path = dir.join(name);
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=2:size=160x120:rate=24",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=2",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-shortest",
        ])
        .arg(&out_path)
        .status()
        .expect("spawn ffmpeg");
    assert!(status.success(), "ffmpeg failed generating sample video");
    out_path
}

fn save_jellyfin_config(tmp: &TempDir, url: &str, key: &str) {
    let dir = tmp.config_dir();
    fs::create_dir_all(&dir).expect("create config dir");
    fs::write(
        dir.join("jellyfin.toml"),
        format!("enabled = true\nbase_url = \"{url}\"\napi_key = \"{key}\"\n"),
    )
    .expect("write config");
}

#[test]
fn sessions_with_map_hit_uses_saved_settings_and_shows_both_verdicts() {
    let tmp = TempDir::new("hit");
    let fixture = sessions_fixture("/data/movies/Sample.mp4");
    let server = FakeServer::chunked(&fixture);
    save_jellyfin_config(&tmp, &server.url, SECRET);

    let library = tmp.path().join("library");
    generate_sample_mp4(&library.join("movies"), "Sample.mp4");
    let mapping = format!("/data={}", library.display());
    let out = run_cli(
        &tmp,
        &[
            "jellyfin",
            "sessions",
            "--profile",
            "chrome_web",
            "--map",
            &mapping,
        ],
    );
    let stdout = stdout_of(&out);
    let stderr = stderr_of(&out);
    assert!(out.status.success(), "stdout={stdout} stderr={stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    assert!(stdout.contains("Active Jellyfin sessions: 1"), "{stdout}");
    assert!(stdout.contains("Sample.mp4"), "{stdout}");
    assert!(stdout.contains("Test Show"), "{stdout}");
    assert!(stdout.contains("ContainerNotSupported"), "{stdout}");
    assert!(stdout.contains("container format"), "{stdout}");
    assert!(stdout.contains("muxdesk [Chrome Web]"), "{stdout}");
    assert!(stdout.contains("DirectPlay"), "{stdout}");
    assert!(
        stdout.contains(&library.join("movies/Sample.mp4").display().to_string()),
        "{stdout}"
    );
    for output in [&stdout, &stderr] {
        assert!(!output.contains(SECRET), "API key leaked: {output}");
    }
    let request = server.request();
    assert!(
        request.starts_with("GET /Sessions HTTP/1.1\r\n"),
        "{request}"
    );
    assert!(
        request.contains(&format!("MediaBrowser Token=\"{SECRET}\"")),
        "{request}"
    );
}

#[test]
fn sessions_without_sessions_prints_plain_message_and_exits_zero() {
    let tmp = TempDir::new("empty");
    let server = FakeServer::with_body("200 OK", "[]");
    let out = run_cli(
        &tmp,
        &[
            "jellyfin",
            "sessions",
            "--url",
            &server.url,
            "--key",
            SECRET,
        ],
    );
    let stdout = stdout_of(&out);
    let stderr = stderr_of(&out);
    assert!(out.status.success(), "stdout={stdout} stderr={stderr}");
    assert_eq!(stdout.trim(), "No active Jellyfin sessions.");
    assert!(stderr.is_empty(), "{stderr}");
    assert!(!stdout.contains(SECRET) && !stderr.contains(SECRET));
    let request = server.request();
    assert!(
        request.starts_with("GET /Sessions HTTP/1.1\r\n"),
        "{request}"
    );
}

#[test]
fn sessions_401_fails_without_leaking_the_key() {
    let tmp = TempDir::new("401");
    let server = FakeServer::with_body(
        "401 Unauthorized",
        &format!("{{\"error\":\"unauthorized key {SECRET}\"}}"),
    );
    let out = run_cli(
        &tmp,
        &[
            "jellyfin",
            "sessions",
            "--url",
            &server.url,
            "--key",
            SECRET,
        ],
    );
    let stdout = stdout_of(&out);
    let stderr = stderr_of(&out);
    assert!(!out.status.success(), "stdout={stdout} stderr={stderr}");
    assert!(stderr.contains("401"), "{stderr}");
    assert!(!stdout.contains(SECRET) && !stderr.contains(SECRET));
    let request = server.request();
    assert!(
        request.contains(&format!("MediaBrowser Token=\"{SECRET}\"")),
        "{request}"
    );
}

#[test]
fn sessions_map_miss_reports_missing_file_and_suggests_map_without_error() {
    let tmp = TempDir::new("miss");
    let fixture = sessions_fixture("/data/movies/Sample.mp4");

    // A mapping whose local folder does not contain the file.
    let server = FakeServer::with_body("200 OK", &fixture);
    let missing_root = tmp.path().join("missing-library");
    let mapping = format!("/data={}", missing_root.display());
    let out = run_cli(
        &tmp,
        &[
            "jellyfin",
            "sessions",
            "--url",
            &server.url,
            "--key",
            SECRET,
            "--map",
            &mapping,
        ],
    );
    let stdout = stdout_of(&out);
    let stderr = stderr_of(&out);
    assert!(out.status.success(), "stdout={stdout} stderr={stderr}");
    assert!(stdout.contains("local file not found"), "{stdout}");
    assert!(stdout.contains("--map"), "{stdout}");
    assert!(!stdout.contains(SECRET) && !stderr.contains(SECRET));
    server.request();

    // No mapping at all: the server path is tried locally and also reported as missing.
    let server = FakeServer::with_body("200 OK", &fixture);
    let out = run_cli(
        &tmp,
        &[
            "jellyfin",
            "sessions",
            "--url",
            &server.url,
            "--key",
            SECRET,
        ],
    );
    let stdout = stdout_of(&out);
    let stderr = stderr_of(&out);
    assert!(out.status.success(), "stdout={stdout} stderr={stderr}");
    assert!(stdout.contains("local file not found"), "{stdout}");
    assert!(stdout.contains("--map"), "{stdout}");
    assert!(!stdout.contains(SECRET) && !stderr.contains(SECRET));
    server.request();
}

#[test]
fn sessions_json_prints_jellyfin_details_and_muxdesk_verdict() {
    let tmp = TempDir::new("json");
    let fixture = sessions_fixture("/data/movies/Sample.mp4");
    let server = FakeServer::with_body("200 OK", &fixture);
    let library = tmp.path().join("library");
    generate_sample_mp4(&library.join("movies"), "Sample.mp4");
    let mapping = format!("/data={}", library.display());
    let out = run_cli(
        &tmp,
        &[
            "jellyfin",
            "sessions",
            "--url",
            &server.url,
            "--key",
            SECRET,
            "--profile",
            "chrome_web",
            "--map",
            &mapping,
            "--json",
        ],
    );
    let stdout = stdout_of(&out);
    let stderr = stderr_of(&out);
    assert!(out.status.success(), "stdout={stdout} stderr={stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    assert!(!stdout.contains(SECRET) && !stderr.contains(SECRET));
    let json: Value = serde_json::from_str(&stdout).expect("json output");
    assert_eq!(json["profile"]["id"], "chrome_web");
    let sessions = json["sessions"].as_array().expect("sessions array");
    assert_eq!(sessions.len(), 1);
    let session = &sessions[0];
    assert_eq!(session["client"], "Fake Web");
    assert_eq!(session["device_name"], "Test TV");
    assert_eq!(session["item_name"], "Sample.mp4");
    assert_eq!(session["series_name"], "Test Show");
    assert_eq!(session["play_method"], "transcode");
    assert_eq!(session["video_direct"], false);
    assert_eq!(session["audio_direct"], true);
    assert_eq!(session["target_container"], "mp4");
    assert_eq!(session["target_video_codec"], "h264");
    assert_eq!(session["target_audio_codec"], "aac");
    assert_eq!(session["target_bitrate"], 5_000_000);
    let reasons = session["transcode_reasons"]
        .as_array()
        .expect("reasons array");
    assert_eq!(reasons[0]["name"], "ContainerNotSupported");
    assert!(
        reasons[0]["explanation"]
            .as_str()
            .is_some_and(|text| text.contains("container format")),
        "{reasons:?}"
    );
    assert_eq!(session["local_state"], "inspected");
    assert_eq!(session["muxdesk"]["status"], "direct_play");
    assert!(
        session["local_path"]
            .as_str()
            .is_some_and(|path| path.ends_with("movies/Sample.mp4")),
        "{session}"
    );
    server.request();
}
