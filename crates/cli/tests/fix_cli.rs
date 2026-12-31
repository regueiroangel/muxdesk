use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("muxdesk_fix_cli_{label}_{pid}_{id}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_muxdesk"))
        .env("MUXDESK_LANG", "en")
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

fn parse_json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout is not valid JSON: {e}\nstdout: {}\nstderr: {}",
            stdout_of(out),
            stderr_of(out)
        )
    })
}

fn listing(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .expect("read folder")
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn generate_mkv(dir: &Path, name: &str, audio_codec: &str, channels: u8) -> PathBuf {
    let output = dir.join(name);
    let output_s = output.to_string_lossy().into_owned();
    let channels_s = channels.to_string();
    let status = Command::new("ffmpeg")
        .args([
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
            audio_codec,
            "-strict",
            "-2",
            "-ac",
            &channels_s,
            "-ar",
            "48000",
            "-metadata:s:a:0",
            "language=eng",
            "-disposition:a:0",
            "default",
            &output_s,
        ])
        .status()
        .expect("spawn ffmpeg");
    assert!(status.success(), "ffmpeg failed generating {name}");
    output
}

fn reason_codes(report: &Value) -> Vec<String> {
    let mut codes: Vec<_> = report["reasons"]
        .as_array()
        .expect("reasons array")
        .iter()
        .map(|reason| reason["code"].as_str().expect("reason code").to_string())
        .collect();
    codes.sort();
    codes
}

#[test]
fn fix_dry_run_writes_nothing_and_json_is_valid() {
    let tmp = TempDir::new("dry_run");
    let video = generate_mkv(tmp.path(), "movie.mkv", "aac", 2);
    let original = fs::read(&video).expect("read original");
    let before = listing(tmp.path());
    let path = video.to_str().unwrap();

    let dry = run_cli(&["fix", path, "--profile", "iphone_safari", "--dry-run"]);
    assert!(dry.status.success(), "stderr: {}", stderr_of(&dry));
    let text = stdout_of(&dry);
    assert!(text.contains("[DRY-RUN]"), "{text}");
    assert!(text.contains("Before"), "{text}");
    assert!(text.contains("Changes"), "{text}");
    assert!(text.contains("After (predicted)"), "{text}");
    assert!(text.contains("movie.mp4"), "{text}");
    assert_eq!(listing(tmp.path()), before);
    assert_eq!(fs::read(&video).expect("read after dry-run"), original);

    let json = run_cli(&[
        "--json",
        "fix",
        path,
        "--profile",
        "iphone_safari",
        "--dry-run",
    ]);
    assert!(json.status.success(), "stderr: {}", stderr_of(&json));
    let value = parse_json(&json);
    assert_eq!(value["dry_run"], true);
    assert_eq!(value["changed_files"], 1);
    assert_eq!(value["total_files"], 1);
    assert_eq!(value["files"][0]["before"]["status"], "direct_stream");
    assert_eq!(value["files"][0]["after"]["status"], "direct_play");
    assert!(
        value["files"][0]["output_path"]
            .as_str()
            .unwrap()
            .ends_with("movie.mp4")
    );
    assert!(!value["files"][0]["steps"].as_array().unwrap().is_empty());
    assert_eq!(value["errors"], serde_json::json!([]));
    assert_eq!(listing(tmp.path()), before);
    assert_eq!(fs::read(&video).expect("read after json dry-run"), original);
}

#[test]
fn fix_refuses_without_yes_then_applies_undoes_and_backs_up_container_change() {
    let tmp = TempDir::new("apply_undo");
    let video = generate_mkv(tmp.path(), "movie.mkv", "aac", 2);
    let original = fs::read(&video).expect("read original");
    let path = video.to_str().unwrap();

    let refused = run_cli(&["fix", path, "--profile", "iphone_safari", "--jobs", "1"]);
    assert!(!refused.status.success(), "fix without --yes must fail");
    let err = stderr_of(&refused).to_lowercase();
    assert!(err.contains("--yes") || err.contains("confirm"), "{err}");
    assert_eq!(fs::read(&video).expect("read after refusal"), original);
    assert_eq!(listing(tmp.path()), ["movie.mkv"]);

    let applied = run_cli(&[
        "--json",
        "fix",
        path,
        "--profile",
        "iphone_safari",
        "--yes",
        "--jobs",
        "1",
    ]);
    assert!(applied.status.success(), "stderr: {}", stderr_of(&applied));
    let value = parse_json(&applied);
    assert_eq!(value["dry_run"], false);
    assert_eq!(value["changed_files"], 1);
    assert_eq!(value["succeeded"], 1);
    assert_eq!(value["failed"], 0);
    let predicted_after = value["files"][0]["after"].clone();
    let mp4 = tmp.join("movie.mp4");
    let backup = tmp.join("movie.mkv.bak");
    assert!(mp4.is_file());
    assert!(backup.is_file());
    assert!(!video.exists());
    assert_eq!(fs::read(&backup).expect("read backup"), original);
    assert_eq!(
        listing(tmp.path()),
        ["movie.mkv.bak", "movie.mkv.bak.rollback-meta", "movie.mp4"]
    );

    // The real result matches the predicted verdict, status and reason codes.
    let check = run_cli(&[
        "--json",
        "check",
        mp4.to_str().unwrap(),
        "--profile",
        "iphone_safari",
    ]);
    assert!(check.status.success(), "stderr: {}", stderr_of(&check));
    let report = &parse_json(&check)[0]["report"];
    assert_eq!(report["status"], predicted_after["status"]);
    assert_eq!(reason_codes(report), reason_codes(&predicted_after));

    // A second run sees nothing to change and leaves the backup alone.
    let root = tmp.path().to_str().unwrap();
    let again = run_cli(&[
        "--json",
        "fix",
        root,
        "--profile",
        "iphone_safari",
        "--yes",
        "--jobs",
        "1",
    ]);
    assert!(again.status.success(), "stderr: {}", stderr_of(&again));
    let second = parse_json(&again);
    assert_eq!(second["changed_files"], 0);
    assert_eq!(second["succeeded"], 0);
    assert_eq!(
        listing(tmp.path()),
        ["movie.mkv.bak", "movie.mkv.bak.rollback-meta", "movie.mp4"]
    );

    let backups = run_cli(&["--json", "backups", path]);
    assert!(backups.status.success(), "stderr: {}", stderr_of(&backups));
    let backups_json = parse_json(&backups);
    assert_eq!(backups_json["total_backups"], 1);
    assert_eq!(
        backups_json["items"][0]["backup"].as_str().unwrap(),
        backup.to_str().unwrap()
    );
    assert_eq!(
        backups_json["items"][0]["original"].as_str().unwrap(),
        video.to_str().unwrap()
    );

    let undone = run_cli(&["undo", path, "--yes"]);
    assert!(undone.status.success(), "stderr: {}", stderr_of(&undone));
    assert_eq!(fs::read(&video).expect("restored bytes"), original);
    assert!(!mp4.exists());
    assert_eq!(listing(tmp.path()), ["movie.mkv"]);
    let none = run_cli(&["--json", "undo", path, "--yes"]);
    assert!(none.status.success(), "stderr: {}", stderr_of(&none));
    assert_eq!(parse_json(&none)["total_backups"], 0);
}

#[test]
fn fix_real_dts_mkv_adds_audio_and_reports_limits_then_stops() {
    let tmp = TempDir::new("dts");
    let video = generate_mkv(tmp.path(), "dts.mkv", "dca", 6);
    let original = fs::read(&video).expect("read original");
    let path = video.to_str().unwrap();

    let dry = run_cli(&["fix", path, "--profile", "iphone_safari", "--dry-run"]);
    assert!(dry.status.success(), "stderr: {}", stderr_of(&dry));
    let text = stdout_of(&dry);
    assert!(text.contains("Limits"), "{text}");
    assert!(text.contains("DTS"), "{text}");
    assert!(text.contains("AC3"), "{text}");
    assert!(!text.contains("movie.mp4"), "{text}");
    assert_eq!(fs::read(&video).expect("unchanged after dry-run"), original);

    let applied = run_cli(&[
        "fix",
        path,
        "--profile",
        "iphone_safari",
        "--yes",
        "--jobs",
        "1",
    ]);
    assert!(applied.status.success(), "stderr: {}", stderr_of(&applied));
    let out = stdout_of(&applied);
    assert!(out.contains("Result: 1 applied, 0 failed."), "{out}");
    assert!(out.contains("DTS"), "{out}");
    assert!(!fs::read(&video).expect("video rewritten").is_empty());
    assert!(tmp.join("dts.mkv.bak").is_file());

    let check = run_cli(&["--json", "check", path, "--profile", "vaapi_modest"]);
    assert!(check.status.success(), "stderr: {}", stderr_of(&check));
    let report = &parse_json(&check)[0]["report"];
    assert_eq!(report["status"], "direct_play");

    let second = run_cli(&[
        "--json",
        "fix",
        path,
        "--profile",
        "iphone_safari",
        "--yes",
        "--jobs",
        "1",
    ]);
    assert!(second.status.success(), "stderr: {}", stderr_of(&second));
    let second_json = parse_json(&second);
    assert_eq!(second_json["changed_files"], 0);
    assert_eq!(second_json["succeeded"], 0);
}

#[test]
fn fix_audio_option_and_drop_image_subs_are_accepted() {
    let tmp = TempDir::new("options");
    let video = generate_mkv(tmp.path(), "movie.mkv", "dca", 2);
    let path = video.to_str().unwrap();
    let json = run_cli(&[
        "--json",
        "fix",
        path,
        "--profile",
        "vaapi_modest",
        "--audio",
        "ac3",
        "--drop-image-subs",
        "--dry-run",
    ]);
    assert!(json.status.success(), "stderr: {}", stderr_of(&json));
    let value = parse_json(&json);
    assert_eq!(
        value["files"][0]["plan"]["audio_to_add"][0]["target"],
        "ac3"
    );
}

#[test]
fn apply_add_audio_flag_reaches_the_rule_and_plan() {
    let tmp = TempDir::new("apply_add_audio");
    let video = generate_mkv(tmp.path(), "movie.mkv", "dca", 6);
    let path = video.to_str().unwrap();
    let json = run_cli(&["--json", "apply", path, "--add-audio", "ac3", "--dry-run"]);
    assert!(json.status.success(), "stderr: {}", stderr_of(&json));
    let value = parse_json(&json);
    assert_eq!(value["rule"]["add_compatible_audio"], "ac3");
    assert_eq!(value["plans"][0]["audio_to_add"][0]["target"], "ac3");
    let bad = run_cli(&["apply", path, "--add-audio", "mp3", "--dry-run"]);
    assert!(!bad.status.success());
}

#[cfg(unix)]
#[test]
fn fix_failing_ffmpeg_leaves_original_intact_and_exits_one() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new("fail_ffmpeg");
    let videos = tmp.join("videos");
    fs::create_dir_all(&videos).expect("videos dir");
    let video = generate_mkv(&videos, "movie.mkv", "aac", 2);
    let original = fs::read(&video).expect("read original");
    let before = listing(&videos);
    let bin = tmp.join("bin");
    fs::create_dir_all(&bin).expect("bin dir");
    let fake = bin.join("ffmpeg");
    fs::write(&fake, "#!/bin/sh\nexit 1\n").expect("write fake ffmpeg");
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).expect("chmod fake");
    let path_env = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    let output = Command::new(env!("CARGO_BIN_EXE_muxdesk"))
        .env("MUXDESK_LANG", "en")
        .env("PATH", path_env)
        .args([
            "fix",
            video.to_str().unwrap(),
            "--profile",
            "iphone_safari",
            "--yes",
            "--jobs",
            "1",
        ])
        .output()
        .expect("spawn muxdesk");
    assert_eq!(
        output.status.code(),
        Some(1),
        "stderr: {}",
        stderr_of(&output)
    );
    assert!(!stderr_of(&output).trim().is_empty());
    assert_eq!(fs::read(&video).expect("original intact"), original);
    assert_eq!(listing(&videos), before);
}
