//! The Jellyfin backend against a fake server on this machine. No window, and its settings and
//! key live in a folder of their own, never in the person's.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use muxdesk_ui::model::*;
use muxdesk_ui::{Backend, ErrorKind, Result};

use crate::backend::Local;
use crate::backend::settings::Store;

static ENV_LOCK: Mutex<()> = Mutex::new(());

/// `jellyfin.toml` goes here, not to the person's settings.
struct ConfigDir(PathBuf);

impl ConfigDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "muxdesk-jellyfin-{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for ConfigDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Runs `work` with `MUXDESK_CONFIG_DIR` pointed at a folder of the test's own.
fn with_config_dir<T>(name: &str, work: impl FnOnce(&ConfigDir) -> T) -> T {
    let dir = ConfigDir::new(name);
    let _alone = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Only this test touches the variable, under the lock above.
    unsafe { std::env::set_var("MUXDESK_CONFIG_DIR", &dir.0) };
    let answer = work(&dir);
    unsafe { std::env::remove_var("MUXDESK_CONFIG_DIR") };
    answer
}

fn local() -> Local {
    Local::with_cache(Store::new(None), None)
}

fn recv<T: Send + 'static>(rx: mpsc::Receiver<Result<T>>) -> Result<T> {
    rx.recv_timeout(Duration::from_secs(30))
        .expect("the backend answered")
}

/// Asks the backend and waits for the answer.
fn ask<T, F>(call: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce(muxdesk_ui::Reply<T>),
{
    let (tx, rx) = mpsc::channel();
    call(Box::new(move |answer| {
        let _ = tx.send(answer);
    }));
    recv(rx)
}

/// A server that answers `requests.len()` requests, one connection each, and hands back what it
/// was asked. The answer is `status` with `body`.
fn serve<const N: usize>(
    body: impl Fn() -> (u16, String) + Send + Sync + 'static,
) -> (String, thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let handle = thread::spawn(move || {
        let mut requests = Vec::new();
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]).into_owned();
            requests.push(request.clone());
            let (status, body) = body();
            let reason = if body.is_empty() { "No Content" } else { "OK" };
            let response = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            drop(stream);
            if requests.len() >= N {
                break;
            }
        }
        requests
    });
    (addr, handle)
}

const KEY: &str = "sekret-key";

fn settings(url: &str) -> JellyfinSettings {
    JellyfinSettings {
        refresh_after_changes: true,
        url: url.to_owned(),
        api_key: KEY.to_owned(),
        library_id: String::new(),
    }
}

fn save(local: &Local, settings: &JellyfinSettings) {
    assert_eq!(
        ask(|reply| local.save_jellyfin(settings.clone(), reply)),
        Ok(())
    );
}

fn live(local: &Local, lang: Lang) -> Result<Vec<LiveSession>> {
    ask(|reply| local.live_sessions(lang, reply))
}

#[test]
fn test_answers_with_the_server_name() {
    let (addr, requests) = serve::<1>(|| {
        (
            200,
            r#"{"ServerName":"Attic","Version":"10.9.0"}"#.to_owned(),
        )
    });
    let local = local();
    let name =
        ask(|reply| local.test_jellyfin(settings(&format!("http://{addr}")), reply)).unwrap();
    assert_eq!(name, "Attic");
    let requests = requests.join().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("GET /System/Info HTTP/1.1"));
    assert!(requests[0].contains(&format!("MediaBrowser Token=\"{KEY}\"")));
}

#[test]
fn a_wrong_key_says_so_and_never_shows_the_key() {
    let (addr, requests) = serve::<1>(|| (401, String::new()));
    let local = local();
    let error =
        ask(|reply| local.test_jellyfin(settings(&format!("http://{addr}")), reply)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::WrongKey);
    assert!(!error.detail.contains(KEY), "{}", error.detail);
    assert!(!format!("{error:?}").contains(KEY));
    requests.join().unwrap();
}

#[test]
fn an_off_server_is_unreachable() {
    // Port 1 on this machine: nothing listens, and the answer comes at once.
    let local = local();
    let error =
        ask(|reply| local.test_jellyfin(settings("http://127.0.0.1:1"), reply)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unreachable);
    assert!(!error.detail.contains(KEY), "{}", error.detail);
    assert!(!format!("{error:?}").contains(KEY));
}

#[test]
fn settings_and_the_key_survive_a_round_trip() {
    with_config_dir("round-trip", |dir| {
        let local = local();
        let settings = settings("http://192.0.2.10:8096");
        save(&local, &settings);
        let file = dir.0.join("jellyfin.toml");
        assert!(file.is_file());
        // The key is in its file, and the file is only for its owner.
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains(KEY), "{text}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&file).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let loaded = ask(|reply| local.jellyfin(reply)).unwrap();
        assert_eq!(loaded, settings);
        // Its Debug says there is a key, never what it is.
        let debug = format!("{loaded:?}");
        assert!(!debug.contains(KEY), "{debug}");
        assert!(debug.contains("[redacted]"), "{debug}");
    });
}

#[test]
fn refresh_sends_the_order_and_refuses_no_address() {
    with_config_dir("refresh", |_| {
        let local = local();
        // Nothing saved: there is no address to refresh.
        assert!(ask(|reply| local.refresh_jellyfin(reply)).is_err());

        let (addr, requests) = serve::<1>(|| (204, String::new()));
        save(&local, &settings(&format!("http://{addr}")));
        ask(|reply| local.refresh_jellyfin(reply)).unwrap();
        let requests = requests.join().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].starts_with("POST /Library/Refresh HTTP/1.1"));
    });
}

#[test]
fn live_sessions_come_out_in_the_language_asked_for() {
    let body = r#"[{
        "PlayState": {"PlayMethod": "Transcode"},
        "Client": "Jellyfin Web",
        "DeviceName": "Google TV",
        "NowPlayingItem": {"Name": "Fog Signal", "SeriesName": "Harbour Lights"},
        "TranscodingInfo": {"IsVideoDirect": false, "TranscodeReasons": ["AudioCodecNotSupported", "UnknownReasonX"]}
    }]"#;
    with_config_dir("live", |_| {
        let (addr, requests) = serve::<1>(|| (200, body.to_owned()));
        let local = local();
        save(&local, &settings(&format!("http://{addr}")));
        let sessions = live(&local, Lang::En).unwrap();
        assert_eq!(sessions.len(), 1);
        let session = &sessions[0];
        // Nobody is watching a file of the open library (there is none open).
        assert_eq!(session.file, None);
        assert_eq!(session.device, "Google TV");
        assert_eq!(session.method, PlayMethod::Transcode);
        assert_eq!(session.reasons.len(), 2);
        assert!(
            session.reasons[0].contains("audio codec"),
            "{:?}",
            session.reasons
        );
        // A reason the server invented arrives as it came.
        assert_eq!(session.reasons[1], "UnknownReasonX");
        let requests = requests.join().unwrap();
        assert!(requests[0].starts_with("GET /Sessions HTTP/1.1"));
        assert!(requests[0].contains(&format!("MediaBrowser Token=\"{KEY}\"")));
    });
}

#[test]
fn a_session_of_an_open_video_names_it() {
    with_config_dir("live-match", |_| {
        let folder = std::env::temp_dir().join(format!(
            "muxdesk-jellyfin-scan-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let video = folder.join("Harbour Lights - S02E03.mkv");
        if !make_video(&video) {
            panic!("ffmpeg is needed for this test");
        }
        let body = sessions_body(&video);
        let (addr, requests) = serve::<1>(move || (200, body.clone()));
        let local = local();
        save(&local, &settings(&format!("http://{addr}")));
        let library = scan(&local, &video);
        assert_eq!(library.files.len(), 1);
        let id = library.files[0].id.clone();
        let sessions = live(&local, Lang::En).unwrap();
        assert_eq!(sessions[0].file.as_ref(), Some(&id));
        let requests = requests.join().unwrap();
        assert!(requests[0].starts_with("GET /Sessions HTTP/1.1"));
        let _ = fs::remove_dir_all(&folder);
    });
}

/// What the server would say about the video just made, playing with a transcode.
fn sessions_body(video: &Path) -> String {
    let path = video.to_string_lossy().replace('\\', "\\\\");
    format!(
        r#"[{{
            "PlayState": {{"PlayMethod": "Transcode"}},
            "Client": "Web",
            "DeviceName": "Attic TV",
            "NowPlayingItem": {{"Name": "Harbour Lights - S02E03", "Path": "{path}"}}
        }}]"#
    )
}

/// Reads the folder the way the interface would, on the backend's own worker.
fn scan(local: &Local, video: &Path) -> Library {
    let (tx, rx) = mpsc::channel();
    local.scan(
        video.to_string_lossy().into_owned(),
        Ask {
            profile: None,
            lang: Lang::En,
        },
        muxdesk_ui::Job {
            id: JobId(1),
            progress: Box::new(|_| {}),
            done: Box::new(move |answer| {
                let _ = tx.send(answer);
            }),
        },
    );
    rx.recv_timeout(Duration::from_secs(30))
        .expect("the scan answered")
        .expect("the folder was read")
}

fn make_video(path: &Path) -> bool {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .args(["testsrc2=size=320x180:rate=24:duration=2", "-f", "lavfi"])
        .args(["-i", "sine=frequency=440:duration=2"])
        .args([
            "-ac", "2", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac",
        ])
        .arg(path)
        .status()
        .is_ok_and(|status| status.success())
}
