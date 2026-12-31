//! The changes backend over real files made by ffmpeg. No window, no user settings or cache.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, SystemTime};

use muxdesk_core::BatchRule;
use muxdesk_ui::model::*;
use muxdesk_ui::{Backend, ErrorKind, Job, Reply, Result};

use crate::backend::Local;
use crate::backend::settings::Store;

/// Tests that change the environment write here; the others that start `ffmpeg` read.
pub static ENV_LOCK: RwLock<()> = RwLock::new(());
static NEXT_JOB: AtomicU64 = AtomicU64::new(1);
static NEXT_TEMP: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let n = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("muxdesk-changes-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn local() -> Local {
    Local::with_cache(Store::new(None), None)
}

fn next_job() -> JobId {
    JobId(NEXT_JOB.fetch_add(1, Ordering::Relaxed))
}

fn recv<T>(rx: Receiver<Result<T>>) -> Result<T> {
    rx.recv_timeout(Duration::from_secs(120))
        .expect("the backend answered")
}

fn scan(local: &Local, folder: &Path, profile: Option<&str>) -> Library {
    let (tx, rx) = mpsc::channel();
    let job = Job {
        id: next_job(),
        progress: Box::new(|_| {}),
        done: Box::new(move |answer| {
            let _ = tx.send(answer);
        }),
    };
    local.scan(
        folder.to_string_lossy().into_owned(),
        Ask {
            profile: profile.map(str::to_owned),
            lang: Lang::En,
        },
        job,
    );
    recv(rx).expect("scan")
}

fn plan(local: &Local, request: PlanRequest) -> Result<Plan> {
    let (tx, rx) = mpsc::channel();
    local.plan(
        request,
        Box::new(move |answer| {
            let _ = tx.send(answer);
        }),
    );
    recv(rx)
}

fn apply_job(
    local: &Local,
    plan: PlanId,
    options: ApplyOptions,
    progress: Option<Arc<Mutex<Vec<Progress>>>>,
) -> (JobId, Receiver<Result<ApplyReport>>) {
    let id = next_job();
    let (tx, rx) = mpsc::channel();
    let on_progress: muxdesk_ui::OnProgress = match progress {
        Some(progress) => Box::new(move |item| {
            progress.lock().unwrap().push(item);
        }),
        None => Box::new(|_| {}),
    };
    let done: Reply<ApplyReport> = Box::new(move |answer| {
        let _ = tx.send(answer);
    });
    local.apply(
        plan,
        options,
        Job {
            id,
            progress: on_progress,
            done,
        },
    );
    (id, rx)
}

fn apply(local: &Local, plan: PlanId, options: ApplyOptions) -> Result<ApplyReport> {
    let (_, rx) = apply_job(local, plan, options, None);
    recv(rx)
}

fn undo(local: &Local, run: RunId) -> Result<BackupReport> {
    let (tx, rx) = mpsc::channel();
    local.undo(
        run,
        Box::new(move |answer| {
            let _ = tx.send(answer);
        }),
    );
    recv(rx)
}

fn backups(local: &Local) -> Result<Vec<Backup>> {
    let (tx, rx) = mpsc::channel();
    local.backups(Box::new(move |answer| {
        let _ = tx.send(answer);
    }));
    recv(rx)
}

fn restore(local: &Local, ids: Vec<BackupId>) -> Result<BackupReport> {
    let (tx, rx) = mpsc::channel();
    local.restore_backups(
        ids,
        Box::new(move |answer| {
            let _ = tx.send(answer);
        }),
    );
    recv(rx)
}

fn delete(local: &Local, ids: Vec<BackupId>) -> Result<BackupReport> {
    let (tx, rx) = mpsc::channel();
    local.delete_backups(
        ids,
        Box::new(move |answer| {
            let _ = tx.send(answer);
        }),
    );
    recv(rx)
}

fn read_rule(local: &Local, text: &str) -> Result<Rule> {
    let (tx, rx) = mpsc::channel();
    local.read_rule(
        text.to_owned(),
        Box::new(move |answer| {
            let _ = tx.send(answer);
        }),
    );
    recv(rx)
}

fn write_rule(local: &Local, rule: Rule) -> Result<String> {
    let (tx, rx) = mpsc::channel();
    local.write_rule(
        rule,
        Box::new(move |answer| {
            let _ = tx.send(answer);
        }),
    );
    recv(rx)
}

fn file_id(library: &Library, needle: &str) -> FileId {
    library
        .files
        .iter()
        .find(|file| file.name.contains(needle))
        .unwrap_or_else(|| panic!("{needle} is not in the library"))
        .id
        .clone()
}

fn make_video(path: &Path, audio_codec: &str, channels: u32) -> bool {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let channels = channels.to_string();
    let mut command = Command::new("ffmpeg");
    command
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .args(["testsrc2=size=320x180:rate=24:duration=2", "-f", "lavfi"])
        .args(["-i", "sine=frequency=440:duration=2"])
        .args(["-ac", &channels])
        .args([
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            audio_codec,
        ]);
    if audio_codec == "dca" {
        command.args(["-strict", "-2"]);
    }
    command
        .arg(path)
        .status()
        .is_ok_and(|status| status.success())
}

fn make_two_audio_video(path: &Path) -> bool {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .args(["testsrc2=size=320x180:rate=24:duration=2", "-f", "lavfi"])
        .args(["-i", "sine=frequency=440:duration=2", "-f", "lavfi"])
        .args(["-i", "sine=frequency=880:duration=2"])
        .args(["-map", "0:v", "-map", "1:a", "-map", "2:a"])
        .args(["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"])
        .args(["-metadata:s:a:0", "language=spa"])
        .args(["-metadata:s:a:1", "language=eng"])
        .arg(path)
        .status()
        .is_ok_and(|status| status.success())
}

fn video_md5(path: &Path) -> String {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-c", "copy", "-f", "md5", "-"])
        .output()
        .expect("ffmpeg");
    assert!(output.status.success());
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn probe(path: &Path) -> serde_json::Value {
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-print_format", "json", "-show_streams"])
        .arg(path)
        .output()
        .expect("ffprobe");
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).expect("ffprobe json")
}

fn streams<'a>(value: &'a serde_json::Value, kind: &str) -> Vec<&'a serde_json::Value> {
    value["streams"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|stream| stream["codec_type"] == kind)
        .collect()
}

fn snapshot(dir: &Path) -> BTreeMap<PathBuf, (u64, Option<SystemTime>)> {
    let mut out = BTreeMap::new();
    fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, (u64, Option<SystemTime>)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let meta = entry.metadata().unwrap();
            if meta.is_dir() {
                walk(&path, out);
            } else {
                out.insert(path, (meta.len(), meta.modified().ok()));
            }
        }
    }
    walk(dir, &mut out);
    out
}

fn has_temp_leftovers(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.contains(".muxdesk.tmp")
            || name.starts_with(".muxdesk.tmp.")
            || name.contains(".muxdesk.sync.tmp")
        {
            found.push(name);
        }
    }
    found
}

fn which(name: &str) -> PathBuf {
    for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return candidate;
        }
    }
    panic!("{name} is not on PATH");
}

pub struct VarGuard {
    name: &'static str,
    old: Option<OsString>,
}

impl VarGuard {
    fn set(name: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
        let old = std::env::var_os(name);
        // Tests that change the environment hold ENV_LOCK.
        unsafe { std::env::set_var(name, value) };
        Self { name, old }
    }
}

impl Drop for VarGuard {
    fn drop(&mut self) {
        match &self.old {
            Some(old) => unsafe { std::env::set_var(self.name, old) },
            None => unsafe { std::env::remove_var(self.name) },
        }
    }
}

pub fn prepend_path(dir: &Path) -> VarGuard {
    let old = std::env::var_os("PATH");
    let mut dirs = vec![dir.to_path_buf()];
    if let Some(old) = &old {
        dirs.extend(std::env::split_paths(old));
    }
    VarGuard::set("PATH", std::env::join_paths(dirs).unwrap())
}

pub fn script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
struct ModeGuard {
    path: PathBuf,
    mode: u32,
}

#[cfg(unix)]
impl ModeGuard {
    fn set(path: &Path, mode: u32) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let old = fs::metadata(path).unwrap().permissions().mode();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        Self {
            path: path.to_path_buf(),
            mode: old,
        }
    }
}

#[cfg(unix)]
impl Drop for ModeGuard {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(self.mode));
    }
}

#[test]
fn fix_dts_adds_compatible_audio_and_keeps_video() {
    let _guard = ENV_LOCK
        .write()
        .unwrap_or_else(|poison| poison.into_inner());
    let dir = TempDir::new("dts");
    let video = dir.0.join("Dts.mkv");
    if !make_video(&video, "dca", 6) {
        panic!("ffmpeg with libx264 and DTS is needed");
    }
    let original = fs::read(&video).unwrap();
    let original_md5 = video_md5(&video);

    let backend = local();
    let library = scan(&backend, &dir.0, Some("vaapi_modest"));
    let id = file_id(&library, "Dts.mkv");
    let before = snapshot(&dir.0);
    let planned = plan(
        &backend,
        PlanRequest::Fix {
            files: vec![id.clone()],
            ask: Ask {
                profile: Some("vaapi_modest".to_owned()),
                lang: Lang::En,
            },
        },
    )
    .expect("plan");
    assert_eq!(snapshot(&dir.0), before, "plan must not write anything");
    assert_eq!(planned.files.len(), 1);
    assert_eq!(planned.files[0].after, Some(Status::Direct));
    assert!(!planned.files[0].changes.is_empty());
    let predicted = planned.files[0].after;

    let report = apply(
        &backend,
        planned.id,
        ApplyOptions {
            keep_backup: true,
            parallel: 1,
        },
    )
    .expect("apply");
    assert_eq!(report.files.len(), 1);
    assert_eq!(report.files[0].outcome, Outcome::Done, "{:?}", report.files);
    assert!(report.can_undo);
    assert_eq!(
        report.files[0].output_path.as_deref(),
        Some(video.to_string_lossy().as_ref())
    );

    let backup = dir.0.join("Dts.mkv.bak");
    assert!(backup.exists(), "backup exists");
    assert_eq!(fs::read(&backup).unwrap(), original);

    let probed = probe(&video);
    let audio = streams(&probed, "audio");
    assert_eq!(audio.len(), 2, "the original track and the added one");
    let codecs: Vec<&str> = audio
        .iter()
        .map(|stream| stream["codec_name"].as_str().unwrap())
        .collect();
    assert!(
        codecs.contains(&"dts") && codecs.contains(&"ac3"),
        "{codecs:?}"
    );
    for stream in audio {
        let is_dts = stream["codec_name"] == "dts";
        let is_default = stream["disposition"]["default"] == 1;
        if is_dts {
            assert!(!is_default, "the original track stays, no longer default");
        } else {
            assert!(is_default, "the added track is default");
        }
    }
    assert_eq!(video_md5(&video), original_md5);

    let rescan = scan(&backend, &dir.0, Some("vaapi_modest"));
    let verdict = rescan
        .files
        .iter()
        .find(|file| file.id == id)
        .expect("file after apply")
        .verdict
        .status;
    assert_eq!(Some(verdict), predicted);
    assert!(has_temp_leftovers(&dir.0).is_empty());
}

#[test]
fn fix_mkv_for_iphone_becomes_mp4_and_undo_returns_mkv() {
    let _guard = ENV_LOCK
        .write()
        .unwrap_or_else(|poison| poison.into_inner());
    let dir = TempDir::new("mp4");
    let video = dir.0.join("Movie.mkv");
    if !make_video(&video, "aac", 2) {
        panic!("ffmpeg with libx264 and AAC is needed");
    }
    let original = fs::read(&video).unwrap();

    let backend = local();
    let library = scan(&backend, &dir.0, Some("iphone_safari"));
    let id = file_id(&library, "Movie.mkv");
    let planned = plan(
        &backend,
        PlanRequest::Fix {
            files: vec![id],
            ask: Ask {
                profile: Some("iphone_safari".to_owned()),
                lang: Lang::En,
            },
        },
    )
    .expect("plan");
    assert_eq!(planned.files.len(), 1, "{planned:?}");
    assert_eq!(planned.files[0].output_name.as_deref(), Some("Movie.mp4"));

    let report = apply(
        &backend,
        planned.id,
        ApplyOptions {
            keep_backup: true,
            parallel: 1,
        },
    )
    .expect("apply");
    assert_eq!(report.files[0].outcome, Outcome::Done, "{:?}", report.files);
    let mp4 = dir.0.join("Movie.mp4");
    assert!(mp4.exists());
    assert_eq!(
        report.files[0].output_path.as_deref(),
        Some(mp4.to_string_lossy().as_ref())
    );
    assert!(!video.exists(), "the source moved to its backup");
    assert!(dir.0.join("Movie.mkv.bak").exists());

    let undone = undo(&backend, report.run).expect("undo");
    assert_eq!(undone.done, 1, "{undone:?}");
    assert!(undone.failed.is_empty());
    assert!(video.exists(), "the MKV is back");
    assert_eq!(fs::read(&video).unwrap(), original);
    assert!(!mp4.exists(), "the MP4 is removed");
    assert!(!dir.0.join("Movie.mkv.bak").exists());
}

#[test]
fn plan_writes_nothing_and_outdated_or_unknown_plan_is_refused() {
    let _guard = ENV_LOCK
        .write()
        .unwrap_or_else(|poison| poison.into_inner());
    let dir = TempDir::new("outdated");
    let video = dir.0.join("Dts.mkv");
    if !make_video(&video, "dca", 6) {
        panic!("ffmpeg with libx264 and DTS is needed");
    }
    let backend = local();
    let library = scan(&backend, &dir.0, Some("vaapi_modest"));
    let id = file_id(&library, "Dts.mkv");
    let before = snapshot(&dir.0);
    let planned = plan(
        &backend,
        PlanRequest::Fix {
            files: vec![id],
            ask: Ask {
                profile: Some("vaapi_modest".to_owned()),
                lang: Lang::En,
            },
        },
    )
    .expect("plan");
    assert_eq!(snapshot(&dir.0), before, "plan writes nothing");

    // Change a file after the plan.
    let mut changed = fs::read(&video).unwrap();
    changed.extend_from_slice(b"changed-after-plan");
    fs::write(&video, &changed).unwrap();
    let after_change = snapshot(&dir.0);
    let error = apply(
        &backend,
        planned.id,
        ApplyOptions {
            keep_backup: true,
            parallel: 1,
        },
    )
    .expect_err("outdated plan");
    assert_eq!(error.kind, ErrorKind::PlanOutdated);
    assert_eq!(snapshot(&dir.0), after_change, "nothing was touched");

    let error = apply(
        &backend,
        PlanId(9_999_999),
        ApplyOptions {
            keep_backup: true,
            parallel: 1,
        },
    )
    .expect_err("unknown plan");
    assert_eq!(error.kind, ErrorKind::NotFound);
    assert_eq!(snapshot(&dir.0), after_change);
}

#[test]
fn a_plan_reads_again_a_file_that_changed_since_the_scan() {
    let _guard = ENV_LOCK.read().unwrap_or_else(|poison| poison.into_inner());
    let dir = TempDir::new("stale");
    let video = dir.0.join("Dts.mkv");
    assert!(make_video(&video, "dca", 6), "ffmpeg with DTS is needed");
    let backend = local();
    let library = scan(&backend, &dir.0, Some("vaapi_modest"));
    let request = PlanRequest::Fix {
        files: vec![file_id(&library, "Dts.mkv")],
        ask: Ask {
            profile: Some("vaapi_modest".to_owned()),
            lang: Lang::En,
        },
    };
    assert_eq!(plan(&backend, request.clone()).unwrap().files.len(), 1);

    // Another program puts a video that already plays in its place.
    assert!(make_video(&video, "aac", 2));
    let again = plan(&backend, request.clone()).unwrap();
    assert!(again.files.is_empty(), "{:?}", again.files);
    assert_eq!(again.unchanged, 1);

    fs::remove_file(&video).unwrap();
    assert_eq!(
        plan(&backend, request).unwrap_err().kind,
        ErrorKind::NotFound
    );
}

#[test]
fn second_apply_is_busy_and_cancel_keeps_remaining_files_intact() {
    let _guard = ENV_LOCK
        .write()
        .unwrap_or_else(|poison| poison.into_inner());
    let dir = TempDir::new("busy-cancel");
    let one = dir.0.join("One.mkv");
    let two = dir.0.join("Two.mkv");
    if !make_video(&one, "dca", 6) || !make_video(&two, "dca", 6) {
        panic!("ffmpeg with libx264 and DTS is needed");
    }
    let two_original = fs::read(&two).unwrap();
    let backend = local();
    let ask = Ask {
        profile: Some("vaapi_modest".to_owned()),
        lang: Lang::En,
    };
    let library = scan(&backend, &dir.0, Some("vaapi_modest"));
    let ids = vec![file_id(&library, "One.mkv"), file_id(&library, "Two.mkv")];
    let planned = plan(
        &backend,
        PlanRequest::Fix {
            files: ids.clone(),
            ask: ask.clone(),
        },
    )
    .expect("plan");
    assert_eq!(planned.files.len(), 2);

    let real_ffmpeg = which("ffmpeg");
    let bin = dir.0.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let two_started = bin.join("two-started");
    script(
        &bin.join("ffmpeg"),
        &format!(
            "case \"$*\" in *Two.mkv*) touch \"{}\"; exec sleep 30;; esac\nexec \"{}\" \"$@\"",
            two_started.display(),
            real_ffmpeg.display()
        ),
    );
    let _path = prepend_path(&bin);

    let progress = Arc::new(Mutex::new(Vec::new()));
    let (job, rx) = apply_job(
        &backend,
        planned.id,
        ApplyOptions {
            keep_backup: true,
            parallel: 1,
        },
        Some(progress.clone()),
    );

    // Wait until the first file is done and the second has started.
    let start = std::time::Instant::now();
    while !two_started.exists() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "second file never started: {:?}",
            progress.lock().unwrap()
        );
        thread::sleep(Duration::from_millis(20));
    }

    let busy = apply(
        &backend,
        planned.id,
        ApplyOptions {
            keep_backup: true,
            parallel: 1,
        },
    )
    .expect_err("another apply is running");
    assert_eq!(busy.kind, ErrorKind::Busy);

    // Everything else still answers, in its own language.
    let (tx, answers) = mpsc::channel();
    backend.profiles(Lang::Es, Box::new(move |answer| tx.send(answer).unwrap()));
    let profiles = answers
        .recv_timeout(Duration::from_secs(5))
        .expect("a running apply does not hold the others back")
        .unwrap();
    assert!(!profiles.is_empty());

    backend.cancel(job);
    let report = recv(rx).expect("cancelled apply report");
    assert_eq!(report.files.len(), 2);
    assert_eq!(report.files[0].outcome, Outcome::Done, "{:?}", report.files);
    assert_eq!(
        report.files[1].outcome,
        Outcome::Cancelled,
        "{:?}",
        report.files
    );
    assert!(one.exists());
    assert!(dir.0.join("One.mkv.bak").exists());
    assert_eq!(fs::read(&two).unwrap(), two_original);
    assert!(!dir.0.join("Two.mkv.bak").exists());
    assert!(
        has_temp_leftovers(&dir.0).is_empty(),
        "{:?}",
        has_temp_leftovers(&dir.0)
    );
}

#[test]
fn failing_file_does_not_damage_others_or_leave_leftovers() {
    let _guard = ENV_LOCK
        .write()
        .unwrap_or_else(|poison| poison.into_inner());
    let dir = TempDir::new("failure");
    let bad = dir.0.join("Bad.mkv");
    let good = dir.0.join("Good.mkv");
    if !make_video(&bad, "dca", 6) || !make_video(&good, "dca", 6) {
        panic!("ffmpeg with libx264 and DTS is needed");
    }
    let bad_original = fs::read(&bad).unwrap();
    let good_original = fs::read(&good).unwrap();
    let backend = local();
    let ask = Ask {
        profile: Some("vaapi_modest".to_owned()),
        lang: Lang::En,
    };
    let library = scan(&backend, &dir.0, Some("vaapi_modest"));
    let ids = vec![file_id(&library, "Bad.mkv"), file_id(&library, "Good.mkv")];
    let planned = plan(&backend, PlanRequest::Fix { files: ids, ask }).expect("plan");
    assert_eq!(planned.files.len(), 2);

    let real_ffmpeg = which("ffmpeg");
    let bin = dir.0.join("bin");
    fs::create_dir_all(&bin).unwrap();
    script(
        &bin.join("ffmpeg"),
        &format!(
            "case \"$*\" in *Bad.mkv*) echo 'injected ffmpeg failure' >&2; exit 2;; esac\nexec \"{}\" \"$@\"",
            real_ffmpeg.display()
        ),
    );
    let _path = prepend_path(&bin);

    let report = apply(
        &backend,
        planned.id,
        ApplyOptions {
            keep_backup: true,
            parallel: 1,
        },
    )
    .expect("apply with one failure");
    assert_eq!(report.files.len(), 2);
    assert_eq!(
        report.files[0].outcome,
        Outcome::Failed,
        "{:?}",
        report.files
    );
    assert!(
        report.files[0].log.contains("injected ffmpeg failure")
            || report.files[0]
                .message
                .as_deref()
                .is_some_and(|m| m.contains("ffmpeg")),
        "{:?}",
        report.files[0]
    );
    assert_eq!(report.files[1].outcome, Outcome::Done, "{:?}", report.files);
    assert_eq!(fs::read(&bad).unwrap(), bad_original);
    assert!(!dir.0.join("Bad.mkv.bak").exists());
    assert_ne!(fs::read(&good).unwrap(), good_original);
    assert!(dir.0.join("Good.mkv.bak").exists());
    assert!(
        has_temp_leftovers(&dir.0).is_empty(),
        "{:?}",
        has_temp_leftovers(&dir.0)
    );
}

#[test]
fn broken_mkvmerge_leaves_mkv_intact() {
    let _guard = ENV_LOCK
        .write()
        .unwrap_or_else(|poison| poison.into_inner());
    let dir = TempDir::new("mkvmerge");
    let video = dir.0.join("Tracks.mkv");
    if !make_two_audio_video(&video) {
        panic!("ffmpeg is needed");
    }
    let original = fs::read(&video).unwrap();
    let backend = local();
    let library = scan(&backend, &dir.0, Some("generic_tv"));
    let id = file_id(&library, "Tracks.mkv");
    let rule = Rule {
        name: "Keep Spanish".to_owned(),
        keep_audio: vec!["spa".to_owned()],
        single_default: true,
        ..Rule::default()
    };
    let planned = plan(
        &backend,
        PlanRequest::Clean {
            files: vec![id],
            rule: Box::new(rule),
            lang: Lang::En,
        },
    )
    .expect("clean plan");
    assert_eq!(planned.files.len(), 1, "{planned:?}");

    let bin = dir.0.join("bin");
    fs::create_dir_all(&bin).unwrap();
    script(&bin.join("mkvmerge"), "echo 'broken mkvmerge' >&2; exit 2");
    let _path = prepend_path(&bin);

    let report = apply(
        &backend,
        planned.id,
        ApplyOptions {
            keep_backup: true,
            parallel: 1,
        },
    )
    .expect("apply report");
    assert_eq!(report.files.len(), 1);
    assert_eq!(
        report.files[0].outcome,
        Outcome::Failed,
        "{:?}",
        report.files
    );
    assert_eq!(fs::read(&video).unwrap(), original);
    assert!(!dir.0.join("Tracks.mkv.bak").exists());
    assert!(has_temp_leftovers(&dir.0).is_empty());
}

#[cfg(unix)]
#[test]
fn read_only_folder_fails_that_file_and_typed_error_when_all_are_locked() {
    let _guard = ENV_LOCK
        .write()
        .unwrap_or_else(|poison| poison.into_inner());
    let dir = TempDir::new("readonly");
    let good = dir.0.join("Good.mkv");
    let locked_dir = dir.0.join("Locked");
    let locked = locked_dir.join("Locked.mkv");
    if !make_video(&good, "dca", 6) || !make_video(&locked, "dca", 6) {
        panic!("ffmpeg with libx264 and DTS is needed");
    }
    let locked_original = fs::read(&locked).unwrap();
    let backend = local();
    let ask = Ask {
        profile: Some("vaapi_modest".to_owned()),
        lang: Lang::En,
    };
    let library = scan(&backend, &dir.0, Some("vaapi_modest"));
    let ids = vec![
        file_id(&library, "Good.mkv"),
        file_id(&library, "Locked.mkv"),
    ];
    let planned = plan(
        &backend,
        PlanRequest::Fix {
            files: ids,
            ask: ask.clone(),
        },
    )
    .expect("plan");

    let _mode = ModeGuard::set(&locked_dir, 0o555);
    let report = apply(
        &backend,
        planned.id,
        ApplyOptions {
            keep_backup: true,
            parallel: 1,
        },
    )
    .expect("mixed apply");
    assert_eq!(report.files.len(), 2);
    assert_eq!(report.files[0].outcome, Outcome::Done, "{:?}", report.files);
    assert_eq!(
        report.files[1].outcome,
        Outcome::Failed,
        "{:?}",
        report.files
    );
    assert!(report.files[1].message.is_some());
    assert_eq!(fs::read(&locked).unwrap(), locked_original);
    assert!(has_temp_leftovers(&locked_dir).is_empty());
    assert!(!locked_dir.join("Locked.mkv.bak").exists());

    // A plan with only the locked file is refused with a typed error before writing.
    let library = scan(&backend, &dir.0, Some("vaapi_modest"));
    let locked_id = file_id(&library, "Locked.mkv");
    let locked_plan = plan(
        &backend,
        PlanRequest::Fix {
            files: vec![locked_id],
            ask,
        },
    )
    .expect("locked plan");
    let error = apply(
        &backend,
        locked_plan.id,
        ApplyOptions {
            keep_backup: true,
            parallel: 1,
        },
    )
    .expect_err("locked folder");
    assert_eq!(error.kind, ErrorKind::NotAllowed);
    assert_eq!(fs::read(&locked).unwrap(), locked_original);
}

#[test]
fn undo_only_touches_its_own_run_and_backups_off_cannot_undo() {
    let _guard = ENV_LOCK
        .write()
        .unwrap_or_else(|poison| poison.into_inner());
    let dir = TempDir::new("undo");
    let a = dir.0.join("A.mkv");
    let b = dir.0.join("B.mkv");
    if !make_video(&a, "dca", 6) || !make_video(&b, "dca", 6) {
        panic!("ffmpeg with libx264 and DTS is needed");
    }
    let a_original = fs::read(&a).unwrap();
    let b_original = fs::read(&b).unwrap();
    let backend = local();
    let ask = Ask {
        profile: Some("vaapi_modest".to_owned()),
        lang: Lang::En,
    };

    let library = scan(&backend, &dir.0, Some("vaapi_modest"));
    let plan_a = plan(
        &backend,
        PlanRequest::Fix {
            files: vec![file_id(&library, "A.mkv")],
            ask: ask.clone(),
        },
    )
    .expect("plan A");
    let report_a = apply(
        &backend,
        plan_a.id,
        ApplyOptions {
            keep_backup: true,
            parallel: 1,
        },
    )
    .expect("apply A");

    let library = scan(&backend, &dir.0, Some("vaapi_modest"));
    let plan_b = plan(
        &backend,
        PlanRequest::Fix {
            files: vec![file_id(&library, "B.mkv")],
            ask: ask.clone(),
        },
    )
    .expect("plan B");
    let report_b = apply(
        &backend,
        plan_b.id,
        ApplyOptions {
            keep_backup: true,
            parallel: 1,
        },
    )
    .expect("apply B");
    assert_ne!(fs::read(&b).unwrap(), b_original);

    let undone = undo(&backend, report_a.run).expect("undo A");
    assert_eq!(undone.done, 1, "{undone:?}");
    assert_eq!(fs::read(&a).unwrap(), a_original);
    assert!(!dir.0.join("A.mkv.bak").exists());
    assert!(dir.0.join("B.mkv.bak").exists());
    assert_ne!(fs::read(&b).unwrap(), b_original, "B is not B's undo");

    let undone = undo(&backend, report_b.run).expect("undo B");
    assert_eq!(undone.done, 1);
    assert_eq!(fs::read(&b).unwrap(), b_original);

    // Apply again without backups: no backup is left and undo is refused.
    let library = scan(&backend, &dir.0, Some("vaapi_modest"));
    let plan_a = plan(
        &backend,
        PlanRequest::Fix {
            files: vec![file_id(&library, "A.mkv")],
            ask,
        },
    )
    .expect("plan A again");
    let report = apply(
        &backend,
        plan_a.id,
        ApplyOptions {
            keep_backup: false,
            parallel: 1,
        },
    )
    .expect("apply without backup");
    assert!(!report.can_undo);
    assert!(!dir.0.join("A.mkv.bak").exists());
    assert_ne!(fs::read(&a).unwrap(), a_original);
    let error = undo(&backend, report.run).expect_err("no backups to undo");
    assert!(
        error.detail.contains("without backups"),
        "detail says why: {error:?}"
    );
    assert_ne!(fs::read(&a).unwrap(), a_original, "nothing was put back");
}

#[test]
fn backups_are_listed_restored_deleted_and_foreign_ids_refused() {
    let _guard = ENV_LOCK
        .write()
        .unwrap_or_else(|poison| poison.into_inner());
    let dir = TempDir::new("backups");
    let video = dir.0.join("Movie.mkv");
    if !make_video(&video, "dca", 6) {
        panic!("ffmpeg with libx264 and DTS is needed");
    }
    let original = fs::read(&video).unwrap();
    let backend = local();
    let ask = Ask {
        profile: Some("vaapi_modest".to_owned()),
        lang: Lang::En,
    };
    let library = scan(&backend, &dir.0, Some("vaapi_modest"));
    let planned = plan(
        &backend,
        PlanRequest::Fix {
            files: vec![file_id(&library, "Movie.mkv")],
            ask: ask.clone(),
        },
    )
    .expect("plan");
    let report = apply(
        &backend,
        planned.id,
        ApplyOptions {
            keep_backup: true,
            parallel: 1,
        },
    )
    .expect("apply");
    assert_eq!(report.files[0].outcome, Outcome::Done);

    let listed = backups(&backend).expect("backups");
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0].name, "Movie.mkv");
    assert!(listed[0].restorable);
    assert_eq!(
        listed[0].size_bytes,
        fs::metadata(dir.0.join("Movie.mkv.bak")).unwrap().len()
    );
    assert!(listed[0].made_at.is_some());

    let restored = restore(&backend, vec![listed[0].id.clone()]).expect("restore");
    assert_eq!(restored.done, 1, "{restored:?}");
    assert!(restored.failed.is_empty());
    assert_eq!(fs::read(&video).unwrap(), original);
    assert!(backups(&backend).unwrap().is_empty());

    // Make another backup and delete it.
    let library = scan(&backend, &dir.0, Some("vaapi_modest"));
    let planned = plan(
        &backend,
        PlanRequest::Fix {
            files: vec![file_id(&library, "Movie.mkv")],
            ask,
        },
    )
    .expect("plan again");
    let report = apply(
        &backend,
        planned.id,
        ApplyOptions {
            keep_backup: true,
            parallel: 1,
        },
    )
    .expect("apply again");
    assert_eq!(report.files[0].outcome, Outcome::Done);
    let listed = backups(&backend).unwrap();
    assert_eq!(listed.len(), 1);
    let deleted = delete(&backend, vec![listed[0].id.clone()]).expect("delete");
    assert_eq!(deleted.done, 1, "{deleted:?}");
    assert!(deleted.freed_bytes > 0);
    assert!(!dir.0.join("Movie.mkv.bak").exists());
    assert!(video.exists(), "the cleaned video stays");

    // Something that is not a muxdesk backup can never be deleted or restored.
    let precious = dir.0.join("Precious.mkv");
    fs::write(&precious, b"not a backup").unwrap();
    let plain_bak = dir.0.join("Plain.mkv.bak");
    fs::write(&plain_bak, b"somebody else's backup").unwrap();
    let forged = vec![
        BackupId(precious.to_string_lossy().into_owned()),
        BackupId(plain_bak.to_string_lossy().into_owned()),
        BackupId(dir.0.join("../escape.mkv").to_string_lossy().into_owned()),
    ];
    let result = delete(&backend, forged.clone()).expect("delete report");
    assert_eq!(result.done, 0, "{result:?}");
    assert_eq!(result.failed.len(), 3, "{result:?}");
    assert!(precious.exists());
    assert!(plain_bak.exists());
    let result = restore(&backend, forged).expect("restore report");
    assert_eq!(result.done, 0, "{result:?}");
    assert_eq!(result.failed.len(), 3, "{result:?}");
}

#[test]
fn rule_round_trip_and_unknown_fields_are_reported() {
    let _guard = ENV_LOCK
        .write()
        .unwrap_or_else(|poison| poison.into_inner());
    let backend = local();
    let rule = Rule {
        name: "Spanish only".to_owned(),
        keep_audio: vec!["spa".to_owned(), "eng".to_owned()],
        keep_subtitles: vec!["spa".to_owned()],
        audio_order: vec!["spa".to_owned(), "eng".to_owned()],
        subtitle_order: vec!["spa".to_owned()],
        default_audio: Some("spa".to_owned()),
        default_subtitle: Some("spa".to_owned()),
        single_default: true,
        drop_image_subtitles: true,
        rename_languages: vec![
            ("mis".to_owned(), "spa".to_owned()),
            ("und".to_owned(), "spa".to_owned()),
        ],
        embed_separate_subtitles: true,
        separate_subtitle_language: Some("spa".to_owned()),
        other_options: None,
    };
    let text = write_rule(&backend, rule.clone()).expect("write rule");
    assert!(text.contains("keep_audio_languages"));
    assert!(text.contains("drop_bitmap_subtitles"));
    let read = read_rule(&backend, &text).expect("read written rule");
    assert!(read.other_options.is_some());
    assert_eq!(
        Rule {
            other_options: None,
            ..read
        },
        rule
    );
    // The command line reads the same rule with the same effect.
    let core: BatchRule = toml::from_str(&text).unwrap();
    assert!(core.drop_unmatched_audio && core.drop_unmatched_subtitles);

    // The same fields as JSON also work.
    let json = r#"{
        "name": "Desde JSON",
        "keep_audio_languages": ["spa"],
        "drop_unmatched_audio": true,
        "preferred_audio_order": ["spa"],
        "default_audio_language": "spa",
        "remap_languages": {"und": "spa"}
    }"#;
    let parsed = read_rule(&backend, json).expect("read JSON rule");
    assert_eq!(parsed.name, "Desde JSON");
    assert_eq!(parsed.keep_audio, vec!["spa"]);
    assert_eq!(parsed.default_audio.as_deref(), Some("spa"));
    assert_eq!(parsed.rename_languages, vec![("und".into(), "spa".into())]);

    let unknown =
        read_rule(&backend, "name = \"x\"\nbogus_field = 3\n").expect_err("unknown TOML field");
    assert_eq!(unknown.kind, ErrorKind::Unreadable);
    assert!(unknown.detail.contains("bogus_field"), "{unknown:?}");
    let unknown =
        read_rule(&backend, r#"{"name": "x", "bogus_field": 3}"#).expect_err("unknown JSON field");
    assert_eq!(unknown.kind, ErrorKind::Unreadable);
    assert!(unknown.detail.contains("bogus_field"), "{unknown:?}");

    // A rule saved by the command line keeps what the form does not show.
    let saved = BatchRule {
        name: "CLI".to_owned(),
        description: "from the command line".to_owned(),
        keep_audio_languages: vec!["spa".to_owned()],
        remove_audio_languages: vec!["rus".to_owned()],
        keep_backup: false,
        ..BatchRule::default()
    };
    let mut rule = read_rule(&backend, &saved.to_toml_pretty().unwrap()).expect("CLI rule");
    assert!(rule.keep_audio.is_empty(), "that list removes nothing");
    let again: BatchRule = toml::from_str(&write_rule(&backend, rule.clone()).unwrap()).unwrap();
    assert_eq!(again, saved);
    rule.keep_audio = vec!["eng".to_owned()];
    let edited: BatchRule = toml::from_str(&write_rule(&backend, rule).unwrap()).unwrap();
    assert_eq!(edited.keep_audio_languages, ["eng"]);
    assert!(edited.drop_unmatched_audio);
    assert_eq!(edited.remove_audio_languages, ["rus"]);
}

#[test]
fn clean_plan_removes_unwanted_track_and_undo_restores_it() {
    let _guard = ENV_LOCK
        .write()
        .unwrap_or_else(|poison| poison.into_inner());
    let dir = TempDir::new("clean");
    let video = dir.0.join("Tracks.mkv");
    if !make_two_audio_video(&video) {
        panic!("ffmpeg is needed");
    }
    let original = fs::read(&video).unwrap();
    let backend = local();
    let library = scan(&backend, &dir.0, Some("generic_tv"));
    let id = file_id(&library, "Tracks.mkv");
    let rule = Rule {
        name: "Keep Spanish".to_owned(),
        keep_audio: vec!["spa".to_owned()],
        single_default: true,
        ..Rule::default()
    };
    let planned = plan(
        &backend,
        PlanRequest::Clean {
            files: vec![id.clone()],
            rule: Box::new(rule),
            lang: Lang::En,
        },
    )
    .expect("clean plan");
    assert_eq!(planned.files.len(), 1, "{planned:?}");
    assert!(
        planned.files[0]
            .changes
            .iter()
            .any(|change| change.kind == ChangeKind::Remove && change.layer == Layer::Audio),
        "{:?}",
        planned.files[0]
    );
    let report = apply(
        &backend,
        planned.id,
        ApplyOptions {
            keep_backup: true,
            parallel: 1,
        },
    )
    .expect("apply clean");
    assert_eq!(report.files[0].outcome, Outcome::Done, "{:?}", report.files);
    let probed = probe(&video);
    assert_eq!(streams(&probed, "audio").len(), 1);
    let undone = undo(&backend, report.run).expect("undo clean");
    assert_eq!(undone.done, 1);
    assert_eq!(fs::read(&video).unwrap(), original);
}

#[test]
fn subtitle_offset_external_and_internal_plan_apply_undo() {
    let _guard = ENV_LOCK
        .write()
        .unwrap_or_else(|poison| poison.into_inner());
    let dir = TempDir::new("offset");
    let external_video = dir.0.join("External.mkv");
    if !make_video(&external_video, "aac", 2) {
        panic!("ffmpeg with libx264 and AAC is needed");
    }
    let subtitle = dir.0.join("External.spa.srt");
    let original_srt =
        "1\n00:00:01,000 --> 00:00:03,000\nHola\n\n2\n00:00:04,000 --> 00:00:06,000\nAdiós\n";
    fs::write(&subtitle, original_srt).unwrap();

    let backend = local();
    let library = scan(&backend, &dir.0, Some("generic_tv"));
    let id = file_id(&library, "External.mkv");
    let external_track = library
        .files
        .iter()
        .find(|file| file.id == id)
        .unwrap()
        .subtitles
        .iter()
        .find(|track| track.separate_file.is_some())
        .expect("external subtitle was found")
        .index;
    let planned = plan(
        &backend,
        PlanRequest::Offset {
            file: id,
            subtitle: external_track,
            offset_ms: 1000,
            lang: Lang::En,
        },
    )
    .expect("offset plan");
    assert_eq!(planned.files.len(), 1, "{planned:?}");
    assert_eq!(
        planned.files[0].output_name, None,
        "the subtitle keeps its name"
    );
    let report = apply(
        &backend,
        planned.id,
        ApplyOptions {
            keep_backup: true,
            parallel: 1,
        },
    )
    .expect("apply offset");
    assert_eq!(report.files[0].outcome, Outcome::Done, "{:?}", report.files);
    assert_eq!(
        report.files[0].output_path.as_deref(),
        Some(subtitle.to_string_lossy().as_ref())
    );
    let shifted = fs::read_to_string(&subtitle).unwrap();
    assert_ne!(shifted, original_srt);
    assert!(shifted.contains("00:00:02,000"));
    let backup = dir.0.join("External.spa.srt.bak");
    assert!(backup.exists());
    assert_eq!(fs::read_to_string(&backup).unwrap(), original_srt);
    // An edit made after the run is never thrown away.
    fs::write(&subtitle, "edited by hand").unwrap();
    let refused = undo(&backend, report.run).expect("undo answers per file");
    assert_eq!((refused.done, refused.failed.len()), (0, 1), "{refused:?}");
    assert_eq!(fs::read_to_string(&subtitle).unwrap(), "edited by hand");
    assert!(backup.exists());

    fs::rename(&backup, &subtitle).unwrap();
    let library = scan(&backend, &dir.0, Some("generic_tv"));
    let planned = plan(
        &backend,
        PlanRequest::Offset {
            file: file_id(&library, "External.mkv"),
            subtitle: external_track,
            offset_ms: 1000,
            lang: Lang::En,
        },
    )
    .expect("second offset plan");
    let report = apply(
        &backend,
        planned.id,
        ApplyOptions {
            keep_backup: true,
            parallel: 1,
        },
    )
    .expect("apply second offset");
    let undone = undo(&backend, report.run).expect("undo external offset");
    assert_eq!(undone.done, 1, "{undone:?}");
    assert_eq!(fs::read_to_string(&subtitle).unwrap(), original_srt);
    assert!(!backup.exists());

    // An inside subtitle track, muxed into its own MKV. Core saves its metadata cache through
    // `dirs::cache_dir`, so this part points that at the test's own folder.
    let cache = dir.0.join("cache");
    let _cache = VarGuard::set("XDG_CACHE_HOME", &cache);
    let inside_video = dir.0.join("Inside.mkv");
    let srt = dir.0.join("inside.srt");
    fs::write(&srt, "1\n00:00:01,000 --> 00:00:03,000\nInside\n\n").unwrap();
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .args(["testsrc2=size=320x180:rate=24:duration=2", "-f", "lavfi"])
        .args(["-i", "sine=frequency=440:duration=2", "-i"])
        .arg(&srt)
        .args(["-map", "0:v", "-map", "1:a", "-map", "2:s"])
        .args(["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"])
        .args(["-c:s", "srt", "-metadata:s:s:0", "language=spa"])
        .arg(&inside_video)
        .status()
        .is_ok_and(|status| status.success());
    if !made {
        panic!("ffmpeg cannot mux an SRT inside MKV");
    }
    let inside_original = fs::read(&inside_video).unwrap();
    let library = scan(&backend, &dir.0, Some("generic_tv"));
    let inside_id = file_id(&library, "Inside.mkv");
    let internal_track = library
        .files
        .iter()
        .find(|file| file.id == inside_id)
        .unwrap()
        .subtitles
        .iter()
        .find(|track| track.separate_file.is_none())
        .expect("inside subtitle was found")
        .index;
    let planned = plan(
        &backend,
        PlanRequest::Offset {
            file: inside_id,
            subtitle: internal_track,
            offset_ms: 500,
            lang: Lang::En,
        },
    )
    .expect("inside offset plan");
    let report = apply(
        &backend,
        planned.id,
        ApplyOptions {
            keep_backup: true,
            parallel: 1,
        },
    )
    .expect("inside offset apply");
    assert_eq!(report.files[0].outcome, Outcome::Done, "{:?}", report.files);
    assert!(dir.0.join("Inside.mkv.bak").exists());
    assert_ne!(fs::read(&inside_video).unwrap(), inside_original);
    let undone = undo(&backend, report.run).expect("undo inside offset");
    assert_eq!(undone.done, 1, "{undone:?}");
    assert_eq!(fs::read(&inside_video).unwrap(), inside_original);
    assert!(!dir.0.join("Inside.mkv.bak").exists());
}
