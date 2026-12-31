//! The whole app over real files, without a window: videos made by ffmpeg, read by
//! `muxdesk-core` on worker threads and drawn by the interface. Skipped without ffmpeg.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};
use std::{fs, thread};

use muxdesk_ui::Start;
use muxdesk_ui::model::Settings;
use rune::{Env, Runtime};

use crate::backend::Local;
use crate::backend::settings::Store;
use crate::real_changes::ENV_LOCK;

/// A folder of its own for a test, gone at the end.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("muxdesk-desktop-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Two seconds of test pattern and tone. False without ffmpeg.
fn video(path: &Path, audio: &[&str]) -> bool {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .args(["testsrc2=size=320x180:rate=24:duration=2", "-f", "lavfi"])
        .args(["-i", "sine=frequency=440:duration=2", "-ac", "2"])
        .args(["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a"])
        .args(audio)
        .arg(path)
        .status()
        .is_ok_and(|status| status.success())
}

/// Settings and cache stay off, so the person's own are never touched.
fn open(path: &Path) -> Runtime<muxdesk_ui::State> {
    let backend = Local::with_cache(Store::new(None), None);
    let start = Start {
        settings: Settings::default(),
        open: Some(path.to_string_lossy().into_owned()),
    };
    muxdesk_ui::app(Rc::new(backend), start)
        .headless_runtime_with_on_ready((1280.0, 800.0), Env::new(false, 1.0))
}

/// Draws until `text` is on screen.
fn wait_for(rt: &mut Runtime<muxdesk_ui::State>, text: &str) -> String {
    let start = Instant::now();
    loop {
        rt.frame(1.0 / 60.0);
        let screen = rt.accessibility_json().to_string();
        if screen.contains(text) {
            return screen;
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "{text:?} never came up: {screen}"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_real_folder_reaches_the_screen() {
    let _env = ENV_LOCK.read().unwrap_or_else(|poison| poison.into_inner());
    let dir = TempDir::new("folder");
    let season = dir.0.join("Harbour Lights/Season 1");
    let good = season.join("Harbour Lights - S01E01 - Low Tide.mkv");
    let vorbis = season.join("Harbour Lights - S01E02 - Fog Signal.mkv");
    if !video(&good, &["aac"]) || !video(&vorbis, &["libvorbis"]) {
        eprintln!("skipped: no ffmpeg with x264 and Vorbis");
        return;
    }
    fs::write(dir.0.join("Broken.mkv"), b"not a video").unwrap();

    let mut rt = open(&dir.0);
    let screen = wait_for(&mut rt, "1 of 3 videos");
    for text in [
        "Harbour Lights",
        "S01E01",
        "Low Tide",
        "Vorbis 2.0 not supported",
        "Broken.mkv",
    ] {
        assert!(screen.contains(text), "{text:?} is missing: {screen}");
    }

    // Opening a video reads its folder and selects it.
    let mut rt = open(&vorbis);
    let screen = wait_for(&mut rt, "1 of 2 videos");
    assert!(screen.contains("Harbour Lights - S01E02 - Fog Signal.mkv"));
}

#[test]
fn a_folder_that_is_gone_says_so() {
    let _env = ENV_LOCK.read().unwrap_or_else(|poison| poison.into_inner());
    let dir = TempDir::new("gone");
    let mut rt = open(&dir.0.join("Films"));
    wait_for(&mut rt, "It is not there");
}
