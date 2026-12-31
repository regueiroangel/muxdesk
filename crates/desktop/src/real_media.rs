//! Pictures, sound, waveforms, subtitles, alignment and clips over real files made by ffmpeg.
//! Skipped without ffmpeg. Settings and caches stay in temp folders.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Once};
use std::time::Duration;

use muxdesk_ui::model::*;
use muxdesk_ui::{Backend, ErrorKind, Job, Reply, Result};

use crate::backend::Local;
use crate::backend::settings::Store;
use crate::real_changes::{ENV_LOCK, prepend_path, script};
use crate::real_library::TempDir;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// `muxdesk-core` keeps waveform caches under the platform cache folder. Point it at a temp
/// folder for this test binary so no test touches the person's own cache.
fn isolate_cache() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let dir =
            std::env::temp_dir().join(format!("muxdesk-desktop-cache-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        // SAFETY: tests in this binary run in one process and no thread reads the cache
        // environment before this call in any test that uses the cache.
        unsafe {
            std::env::set_var("XDG_CACHE_HOME", &dir);
        }
    });
}

fn local() -> Arc<Local> {
    isolate_cache();
    Arc::new(Local::with_cache(Store::new(None), None))
}

fn next_job_id() -> JobId {
    JobId(NEXT_ID.fetch_add(1, Ordering::Relaxed))
}

fn reply_channel<T: Send + 'static>() -> (Reply<T>, Receiver<Result<T>>) {
    let (tx, rx) = mpsc::channel();
    (
        Box::new(move |answer| {
            let _ = tx.send(answer);
        }),
        rx,
    )
}

fn wait<T>(rx: &Receiver<Result<T>>) -> Result<T> {
    rx.recv_timeout(Duration::from_secs(120))
        .expect("the backend did not answer in time")
}

fn plain_job<T: Send + 'static>() -> (Job<T>, Receiver<Result<T>>) {
    let (done, rx) = reply_channel();
    (
        Job {
            id: next_job_id(),
            progress: Box::new(|_| {}),
            done,
        },
        rx,
    )
}

fn scan(local: &Local, path: &Path) -> Library {
    let (job, done) = plain_job();
    local.scan(
        path.to_string_lossy().into_owned(),
        Ask {
            profile: None,
            lang: Lang::En,
        },
        job,
    );
    wait(&done).expect("scan works")
}

fn frame(local: &Local, file: &FileId, at_ms: u64, max_width: u32) -> Result<Frame> {
    let (reply, rx) = reply_channel();
    local.frame(file.clone(), at_ms, max_width, reply);
    wait(&rx)
}

fn waveform(local: &Local, file: &FileId, audio: u32) -> Result<Waveform> {
    let (job, done) = plain_job();
    local.waveform(file.clone(), audio, job);
    wait(&done)
}

fn cues(local: &Local, file: &FileId, subtitle: u32) -> Result<Vec<Cue>> {
    let (reply, rx) = reply_channel();
    local.cues(file.clone(), subtitle, reply);
    wait(&rx)
}

fn clip(local: &Local, request: ClipRequest) -> Result<ClipResult> {
    let (job, done) = plain_job();
    local.clip(request, job);
    wait(&done)
}

fn ffmpeg(args: &[&str]) -> bool {
    Command::new("ffmpeg")
        .arg("-v")
        .arg("error")
        .arg("-y")
        .args(args)
        .status()
        .is_ok_and(|status| status.success())
}

fn make_video(path: &Path, seconds: u32, tone: bool) -> bool {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let video = format!("testsrc2=size=320x180:rate=24:duration={seconds}");
    let audio = if tone {
        format!("sine=frequency=440:duration={seconds}")
    } else {
        format!("aevalsrc=0:s=44100:d={seconds}")
    };
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        &video,
        "-f",
        "lavfi",
        "-i",
        &audio,
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
        "-shortest",
        &path.to_string_lossy(),
    ])
}

fn write_file(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(path, bytes).unwrap();
}

fn only_file(library: &Library) -> FileId {
    assert_eq!(library.files.len(), 1, "expected one video");
    library.files[0].id.clone()
}

#[test]
fn a_frame_has_the_expected_size_and_is_not_black() {
    let _env = ENV_LOCK.read().unwrap_or_else(|poison| poison.into_inner());
    let dir = TempDir::new("media-frame");
    let path = dir.0.join("sample.mkv");
    if !make_video(&path, 3, true) {
        eprintln!("skipped: no ffmpeg");
        return;
    }
    let local = local();
    let library = scan(&local, &dir.0);
    let file = only_file(&library);
    let frame = frame(&local, &file, 1_000, 160).expect("a frame");
    assert_eq!(frame.at_ms, 1_000);
    assert_eq!(frame.width, 160);
    assert!(frame.height > 0 && frame.height < 180);
    assert_eq!(frame.rgba.len(), (frame.width * frame.height * 4) as usize);
    let pixels = frame.rgba.as_chunks::<4>().0;
    let bright = pixels
        .iter()
        .any(|px| px[0] > 30 || px[1] > 30 || px[2] > 30);
    assert!(bright, "the frame looked black");
    assert!(pixels.iter().all(|px| px[3] == 255));
}

#[test]
#[cfg(unix)]
fn sound_is_played_and_cleaned_up() {
    let _env = ENV_LOCK
        .write()
        .unwrap_or_else(|poison| poison.into_inner());
    let dir = TempDir::new("media-listen");
    let path = dir.0.join("sample.mkv");
    if !make_video(&path, 2, true) {
        eprintln!("skipped: no ffmpeg");
        return;
    }
    // A player that makes no sound: it keeps what it was asked to play.
    let bin = dir.0.join("bin");
    let heard = bin.join("heard.wav");
    fs::create_dir_all(&bin).unwrap();
    script(
        &bin.join("ffplay"),
        &format!(
            "for last; do :; done; cp \"$last\" \"{}\"; echo \"$last\" > \"{}\"",
            heard.display(),
            bin.join("name").display()
        ),
    );
    let _path = prepend_path(&bin);
    let local = local();
    let file = only_file(&scan(&local, &dir.0));
    let (reply, rx) = reply_channel();
    local.listen(file, 0, 0, reply);
    let answer = wait(&rx).expect("sound");
    assert!(matches!(answer, Sound::PlayingElsewhere));
    let bytes = fs::read(&heard).expect("ffplay got a file");
    assert!(bytes.len() > 44);
    assert_eq!((&bytes[..4], &bytes[8..12]), (&b"RIFF"[..], &b"WAVE"[..]));
    let given = fs::read_to_string(bin.join("name")).unwrap();
    assert!(
        !Path::new(given.trim()).exists(),
        "the sound was left behind"
    );
}

#[test]
fn a_tone_has_peaks_and_silence_has_none() {
    let _env = ENV_LOCK.read().unwrap_or_else(|poison| poison.into_inner());
    let dir = TempDir::new("media-waveform");
    let tone = dir.0.join("tone.mkv");
    let silent = dir.0.join("silent.mkv");
    if !make_video(&tone, 2, true) || !make_video(&silent, 2, false) {
        eprintln!("skipped: no ffmpeg");
        return;
    }
    let local = local();
    let library = scan(&local, &dir.0);
    let tone_file = library
        .files
        .iter()
        .find(|f| f.name == "tone.mkv")
        .unwrap()
        .id
        .clone();
    let silent_file = library
        .files
        .iter()
        .find(|f| f.name == "silent.mkv")
        .unwrap()
        .id
        .clone();

    let (mut job, done) = plain_job();
    let (tx, progress) = mpsc::channel();
    job.progress = Box::new(move |p| {
        let _ = tx.send(p);
    });
    local.waveform(tone_file, 0, job);
    let wave = wait(&done).expect("waveform of tone");
    assert_eq!(wave.points_per_second, 25);
    assert!(!wave.peaks.is_empty());
    let loudest = wave.peaks.iter().copied().fold(0.0_f32, f32::max);
    assert!(loudest > 0.5, "no peaks in a tone: {loudest}");
    let seen: Vec<Progress> = progress.try_iter().collect();
    assert!(!seen.is_empty(), "the waveform reported no progress");

    let wave = waveform(&local, &silent_file, 0).expect("waveform of silence");
    let loudest = wave.peaks.iter().copied().fold(0.0_f32, f32::max);
    assert!(loudest < 0.001, "silence had peaks: {loudest}");
}

#[test]
fn cancelling_a_waveform_ends_with_cancelled() {
    let _env = ENV_LOCK.read().unwrap_or_else(|poison| poison.into_inner());
    let dir = TempDir::new("media-waveform-cancel");
    let path = dir.0.join("sample.mkv");
    if !make_video(&path, 8, true) {
        eprintln!("skipped: no ffmpeg");
        return;
    }
    let local = local();
    let file = only_file(&scan(&local, &dir.0));
    let id = next_job_id();
    let (done, rx) = reply_channel();
    let canceler = local.clone();
    let job = Job {
        id,
        progress: Box::new(move |_| {
            canceler.cancel(id);
        }),
        done,
    };
    local.waveform(file, 0, job);
    let answer = wait(&rx);
    assert_eq!(answer.unwrap_err().kind, ErrorKind::Cancelled);
}

#[test]
fn cues_come_from_inside_and_outside_the_video() {
    let _env = ENV_LOCK.read().unwrap_or_else(|poison| poison.into_inner());
    let dir = TempDir::new("media-cues");
    let video = dir.0.join("movie.mkv");
    let inside_srt = dir.0.join("inside.srt");
    let external_srt = dir.0.join("movie.srt");
    write_file(
        &inside_srt,
        b"1\n00:00:01,000 --> 00:00:02,500\nHola interna\n\n2\n00:00:03,000 --> 00:00:04,000\nSecond\n",
    );
    write_file(&external_srt, b"1\n00:00:05,000 --> 00:00:06,000\nFuera\n");
    let ok = ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=160x90:rate=12:duration=7",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:duration=7",
        "-i",
        &inside_srt.to_string_lossy(),
        "-map",
        "0:v",
        "-map",
        "1:a",
        "-map",
        "2:s",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
        "-c:s",
        "srt",
        "-metadata:s:s:0",
        "language=spa",
        "-t",
        "7",
        &video.to_string_lossy(),
    ]);
    if !ok {
        eprintln!("skipped: no ffmpeg with x264 and srt");
        return;
    }
    let local = local();
    let library = scan(&local, &dir.0);
    let file = only_file(&library);
    assert_eq!(library.files[0].subtitles.len(), 2);

    let internal = cues(&local, &file, 0).expect("internal cues");
    assert_eq!(internal.len(), 2);
    assert_eq!(internal[0].start_ms, 1_000);
    assert_eq!(internal[0].end_ms, 2_500);
    assert_eq!(internal[0].text, "Hola interna");
    assert_eq!(internal[1].text, "Second");

    let external = cues(&local, &file, 1).expect("external cues");
    assert_eq!(external.len(), 1);
    assert_eq!(external[0].start_ms, 5_000);
    assert_eq!(external[0].text, "Fuera");
}

#[test]
fn alignment_finds_a_shifted_subtitle() {
    let _env = ENV_LOCK.read().unwrap_or_else(|poison| poison.into_inner());
    let dir = TempDir::new("media-align");
    let video = dir.0.join("shifted.mkv");
    let srt = dir.0.join("shifted.srt");
    write_file(
        &srt,
        b"1\n00:00:00,200 --> 00:00:00,600\nUno\n\n2\n00:00:02,200 --> 00:00:02,600\nDos\n\n3\n00:00:04,200 --> 00:00:04,600\nTres\n\n4\n00:00:06,200 --> 00:00:06,600\nCuatro\n\n5\n00:00:08,200 --> 00:00:08,600\nCinco\n",
    );
    let audio = "aevalsrc='0.9*sin(2*PI*440*t)*(between(t,1.2,1.6)+between(t,3.2,3.6)+between(t,5.2,5.6)+between(t,7.2,7.6)+between(t,9.2,9.6))':s=44100:d=12";
    let ok = ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=160x90:rate=12:duration=12",
        "-f",
        "lavfi",
        "-i",
        audio,
        "-i",
        &srt.to_string_lossy(),
        "-map",
        "0:v",
        "-map",
        "1:a",
        "-map",
        "2:s",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
        "-c:s",
        "srt",
        "-t",
        "12",
        &video.to_string_lossy(),
    ]);
    if !ok {
        eprintln!("skipped: no ffmpeg with x264, srt and expressions");
        return;
    }
    let local = local();
    let file = only_file(&scan(&local, &dir.0));
    let (job, done) = plain_job();
    local.align(
        AlignRequest {
            file,
            audio: 0,
            subtitle: 0,
            lang: Lang::En,
        },
        job,
    );
    let proposal = match wait(&done) {
        Ok(proposal) => proposal,
        Err(error) => panic!("alignment failed: {:?}", error),
    };
    assert!(
        (proposal.offset_ms - 1_000).abs() <= 120,
        "expected about +1000 ms, got {} ms ({})",
        proposal.offset_ms,
        proposal.notes
    );
    assert!(
        proposal.confidence > 0.2,
        "low confidence: {}",
        proposal.confidence
    );
}

#[test]
fn a_clip_has_the_requested_length_and_never_touches_the_source() {
    let _env = ENV_LOCK.read().unwrap_or_else(|poison| poison.into_inner());
    let dir = TempDir::new("media-clip");
    let source = dir.0.join("source.mkv");
    if !make_video(&source, 4, true) {
        eprintln!("skipped: no ffmpeg");
        return;
    }
    let before = fs::read(&source).unwrap();
    let local = local();
    let file = only_file(&scan(&local, &dir.0));
    let (reply, rx) = reply_channel();
    local.suggest_clip(file.clone(), ClipPreset::Compatible, reply);
    let output = wait(&rx).expect("a suggested name");
    assert!(output.ends_with("_clip_h264.mp4"), "{output}");
    assert!(!Path::new(&output).exists());

    let result = clip(
        &local,
        ClipRequest {
            file: file.clone(),
            start_ms: 500,
            end_ms: 2_500,
            preset: ClipPreset::Compatible,
            audio: None,
            output: output.clone(),
            lang: Lang::En,
        },
    )
    .expect("clip");
    assert_eq!(result.output, output);
    assert!(result.size_bytes > 0);
    assert_eq!(result.duration_ms, 2_000);
    let output_path = Path::new(&result.output);
    assert_eq!(fs::metadata(output_path).unwrap().len(), result.size_bytes);
    let media = muxdesk_core::inspect_media_file(output_path, false).expect("read the clip");
    let length = media.duration_ms.expect("clip has a duration");
    assert!(
        (length as i64 - 2_000).abs() <= 300,
        "clip length was {length} ms"
    );
    assert_eq!(fs::read(&source).unwrap(), before, "the source changed");
}

#[test]
fn an_existing_target_is_refused_and_a_clip_cancel_leaves_nothing() {
    let _env = ENV_LOCK.read().unwrap_or_else(|poison| poison.into_inner());
    let dir = TempDir::new("media-clip-cancel");
    let source = dir.0.join("source.mkv");
    if !make_video(&source, 5, true) {
        eprintln!("skipped: no ffmpeg");
        return;
    }
    let before = fs::read(&source).unwrap();
    let local = local();
    let file = only_file(&scan(&local, &dir.0));

    let existing = dir.0.join("taken.mp4");
    write_file(&existing, b"keep me");
    let error = clip(
        &local,
        ClipRequest {
            file: file.clone(),
            start_ms: 0,
            end_ms: 1_000,
            preset: ClipPreset::Discord,
            audio: None,
            output: existing.to_string_lossy().into_owned(),
            lang: Lang::En,
        },
    )
    .expect_err("an existing target must be refused");
    assert_ne!(error.kind, ErrorKind::Cancelled);
    assert_eq!(fs::read(&existing).unwrap(), b"keep me");
    assert_eq!(fs::read(&source).unwrap(), before);

    let error = clip(
        &local,
        ClipRequest {
            file: file.clone(),
            start_ms: 0,
            end_ms: 1_000,
            preset: ClipPreset::Copy,
            audio: None,
            output: String::new(),
            lang: Lang::En,
        },
    )
    .expect_err("a clip needs an output");
    assert_ne!(error.kind, ErrorKind::Cancelled);
    let error = clip(
        &local,
        ClipRequest {
            file: file.clone(),
            start_ms: 0,
            end_ms: 1_000,
            preset: ClipPreset::Discord,
            audio: None,
            output: source.to_string_lossy().into_owned(),
            lang: Lang::En,
        },
    )
    .expect_err("a clip cannot replace its source");
    assert_ne!(error.kind, ErrorKind::Cancelled);
    assert_eq!(fs::read(&source).unwrap(), before);

    // The suggested name skips files that already exist.
    let taken = dir.0.join("source_clip_discord.mp4");
    write_file(&taken, b"already here");
    let (reply, rx) = reply_channel();
    local.suggest_clip(file.clone(), ClipPreset::Discord, reply);
    let suggestion = wait(&rx).expect("a free name");
    assert_ne!(Path::new(&suggestion), taken.as_path());
    assert!(!Path::new(&suggestion).exists());

    let output = dir.0.join("cancelled.mp4");
    let request = ClipRequest {
        file,
        start_ms: 0,
        end_ms: 4_000,
        preset: ClipPreset::Compatible,
        audio: None,
        output: output.to_string_lossy().into_owned(),
        lang: Lang::En,
    };
    let id = next_job_id();
    let (done, rx) = reply_channel();
    let canceler = local.clone();
    let job = Job {
        id,
        progress: Box::new(move |_| {
            canceler.cancel(id);
        }),
        done,
    };
    local.clip(request, job);
    let answer = wait(&rx);
    assert_eq!(answer.unwrap_err().kind, ErrorKind::Cancelled);
    assert!(!output.exists(), "a cancelled clip left its output file");
    let leftovers: Vec<String> = fs::read_dir(&dir.0)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".muxdesk.clip.tmp"))
        .collect();
    assert!(leftovers.is_empty(), "temporary files left: {leftovers:?}");
    assert_eq!(fs::read(&source).unwrap(), before, "the source changed");
}

#[test]
fn missing_ffmpeg_without_path_reports_missing_tool() {
    let _env = ENV_LOCK.read().unwrap_or_else(|poison| poison.into_inner());
    // Runs only in the child process of the test below, which has an empty PATH.
    if std::env::var_os("MUXDESK_TEST_CHILD").is_none() {
        return;
    }
    let video = PathBuf::from(std::env::var("MUXDESK_TEST_VIDEO").unwrap());
    let local = local();
    let library = scan(&local, &video);
    let file = only_file(&library);

    let error = match frame(&local, &file, 500, 160) {
        Ok(_) => panic!("a frame without ffmpeg"),
        Err(error) => error,
    };
    assert_eq!(error.kind, ErrorKind::MissingTool(Tool::Ffmpeg));

    let (answer, rx) = reply_channel();
    local.listen(file.clone(), 0, 500, answer);
    match wait(&rx) {
        Ok(_) => panic!("sound without ffmpeg"),
        Err(error) => assert_eq!(error.kind, ErrorKind::MissingTool(Tool::Ffmpeg)),
    }

    let error = waveform(&local, &file, 0).unwrap_err();
    assert_eq!(error.kind, ErrorKind::MissingTool(Tool::Ffmpeg));

    let output = video.parent().unwrap().join("should_not_exist.mp4");
    let error = clip(
        &local,
        ClipRequest {
            file,
            start_ms: 0,
            end_ms: 1_000,
            preset: ClipPreset::Discord,
            audio: None,
            output: output.to_string_lossy().into_owned(),
            lang: Lang::En,
        },
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::MissingTool(Tool::Ffmpeg));
    assert!(!output.exists());
}

#[test]
fn missing_ffmpeg_is_reported_by_a_process_without_path() {
    let _env = ENV_LOCK.read().unwrap_or_else(|poison| poison.into_inner());
    if std::env::var_os("MUXDESK_TEST_CHILD").is_some() {
        return;
    }
    let dir = TempDir::new("media-no-ffmpeg");
    let video = dir.0.join("sample.mkv");
    if !make_video(&video, 2, true) {
        eprintln!("skipped: no ffmpeg");
        return;
    }
    let exe = std::env::current_exe().unwrap();
    let status = Command::new(exe)
        .args([
            "--exact",
            "real_media::missing_ffmpeg_without_path_reports_missing_tool",
            "--nocapture",
        ])
        .env("MUXDESK_TEST_CHILD", "1")
        .env("MUXDESK_TEST_VIDEO", &video)
        .env("PATH", "")
        .status()
        .unwrap();
    assert!(status.success(), "the child without ffmpeg failed");
}
