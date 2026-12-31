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
        let path = std::env::temp_dir().join(format!("muxdesk_cli_test_{label}_{pid}_{id}"));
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

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_muxdesk"))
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

fn generate_sample_mp4(dir: &Path, name: &str) -> PathBuf {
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

#[test]
fn cli_smoke_bench_sync_and_clip() {
    let tmp = TempDir::new("smoke");
    let video = generate_sample_mp4(tmp.path(), "sample.mp4");

    // tools + profiles exit cleanly with useful output.
    let tools = run_cli(&["tools"]);
    assert!(
        tools.status.success(),
        "tools failed: {}",
        stderr_of(&tools)
    );
    assert!(stdout_of(&tools).contains("ffmpeg"));

    let profiles = run_cli(&["profiles"]);
    assert!(
        profiles.status.success(),
        "profiles failed: {}",
        stderr_of(&profiles)
    );
    assert!(stdout_of(&profiles).contains("vaapi_modest"));

    // bench creates/cleans its temporary cache directory and succeeds.
    let bench = run_cli(&["bench", tmp.path().to_str().unwrap()]);
    assert!(
        bench.status.success(),
        "bench failed: {}",
        stderr_of(&bench)
    );
    let bench_out = stdout_of(&bench);
    assert!(bench_out.contains("Benchmark de escaneo"), "{bench_out}");
    assert!(bench_out.contains("Caliente"), "{bench_out}");

    // sync --auto --dry-run detects an offset without modifying the subtitle.
    let srt_path = tmp.path().join("subs.srt");
    let original_srt = "1\n00:00:00,200 --> 00:00:01,000\nHola mundo\n";
    fs::write(&srt_path, original_srt).expect("write srt");
    let sync = run_cli(&[
        "sync",
        video.to_str().unwrap(),
        srt_path.to_str().unwrap(),
        "--auto",
        "--dry-run",
    ]);
    assert!(sync.status.success(), "sync failed: {}", stderr_of(&sync));
    let sync_out = stdout_of(&sync);
    assert!(sync_out.contains("[DRY-RUN]"), "{sync_out}");
    assert!(sync_out.contains("Offset detectado"), "{sync_out}");
    assert_eq!(
        fs::read_to_string(&srt_path).expect("read srt"),
        original_srt,
        "dry-run must not modify the subtitle"
    );

    // clip --preset lossless produces a non-empty output file.
    let clip_out = tmp.path().join("clip.mp4");
    let clip = run_cli(&[
        "clip",
        video.to_str().unwrap(),
        "--start",
        "0",
        "--end",
        "1",
        "--preset",
        "lossless",
        "--out",
        clip_out.to_str().unwrap(),
    ]);
    assert!(clip.status.success(), "clip failed: {}", stderr_of(&clip));
    assert!(clip_out.is_file(), "clip output missing");
    assert!(
        fs::metadata(&clip_out)
            .map(|m| m.len() > 0)
            .unwrap_or(false),
        "clip output empty"
    );
    assert!(stdout_of(&clip).contains("Clip exportado con preset"));

    // No temporary clip/sync files left behind.
    let leftovers: Vec<_> = fs::read_dir(tmp.path())
        .unwrap()
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.contains(".muxdesk.")
        })
        .collect();
    assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
}

#[test]
fn cli_apply_requires_confirmation_without_yes() {
    let tmp = TempDir::new("apply_confirm");
    let video = generate_sample_mp4(tmp.path(), "confirm.mp4");
    let original = fs::read(&video).expect("read source video");
    let rule = tmp.path().join("rule.toml");
    fs::write(
        &rule,
        "name = \"confirmation test\"\n\n[remap_languages]\nund = \"spa\"\n",
    )
    .expect("write rule");

    let help = run_cli(&["apply", "--help"]);
    assert!(help.status.success(), "apply help failed");
    let help_out = stdout_of(&help);
    assert!(
        help_out.contains("--yes"),
        "help must document --yes: {help_out}"
    );
    assert!(
        help_out.contains("Elimina permanentemente"),
        "help must document --no-backup as permanent deletion: {help_out}"
    );

    let denied = run_cli(&[
        "apply",
        tmp.path().to_str().unwrap(),
        "--rule",
        rule.to_str().unwrap(),
        "--no-recursive",
        "--jobs",
        "1",
    ]);
    assert!(
        !denied.status.success(),
        "apply without terminal or --yes must refuse, stdout={}",
        stdout_of(&denied)
    );
    let denied_err = stderr_of(&denied);
    assert!(
        denied_err.to_ascii_lowercase().contains("--yes")
            || denied_err.to_ascii_lowercase().contains("confirm"),
        "expected clear confirmation error, got: {denied_err}"
    );
    assert_eq!(
        fs::read(&video).expect("read after refusal"),
        original,
        "refused apply must not touch the original"
    );

    let accepted = run_cli(&[
        "apply",
        tmp.path().to_str().unwrap(),
        "--rule",
        rule.to_str().unwrap(),
        "--no-recursive",
        "--jobs",
        "1",
        "--yes",
    ]);
    assert!(
        accepted.status.success(),
        "apply --yes failed: stdout={} stderr={}",
        stdout_of(&accepted),
        stderr_of(&accepted)
    );
    assert!(stdout_of(&accepted).contains("Resultado: 1 aplicados"));
    assert!(
        tmp.path().join("confirm.mp4.bak").is_file(),
        "default apply should keep .bak backup"
    );
}

#[test]
fn cli_errors_return_nonzero_exit_codes() {
    let tmp = TempDir::new("errors");
    let missing_dir = tmp.path().join("does-not-exist");
    let missing_str = missing_dir.to_str().unwrap();
    let present_str = tmp.path().to_str().unwrap();

    for args in [
        vec!["scan", missing_str],
        vec!["check", missing_str],
        vec!["bench", missing_str],
        vec!["check", present_str, "--profile", "not-a-real-profile"],
        vec!["sync", missing_str, missing_str, "--offset-ms", "100"],
        vec!["jellyfin", "test", "--url", "not-a-url", "--key", "x"],
    ] {
        let out = run_cli(&args);
        assert!(
            !out.status.success(),
            "expected failure for {args:?}, got success stdout={}",
            stdout_of(&out)
        );
        assert!(
            !stderr_of(&out).trim().is_empty(),
            "expected clean stderr error for {args:?}"
        );
    }

    // clip with an inverted range fails cleanly.
    let video = generate_sample_mp4(tmp.path(), "sample.mp4");
    let out_path = tmp.path().join("bad.mp4");
    let clip = run_cli(&[
        "clip",
        video.to_str().unwrap(),
        "--start",
        "2",
        "--end",
        "1",
        "--preset",
        "lossless",
        "--out",
        out_path.to_str().unwrap(),
    ]);
    assert!(!clip.status.success(), "inverted clip range must fail");
    assert!(
        !out_path.exists(),
        "failed clip must not leave an output file"
    );
}
