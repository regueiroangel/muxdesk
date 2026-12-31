use muxdesk_core::{
    ChromaFormat, CompatStatus, ParserSource, builtin_profiles, evaluate_directplay, find_profile,
    inspect_media_file,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("muxdesk_matrix_{label}_{pid}_{id}_{stamp}"));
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

fn run_ffmpeg(args: &[String]) {
    let out = Command::new("ffmpeg")
        .args(args)
        .output()
        .expect("spawn ffmpeg");
    assert!(
        out.status.success(),
        "ffmpeg failed: {}\nstdout: {}\nstderr: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn encoder_available(name: &str) -> bool {
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .expect("spawn ffmpeg -encoders");
    String::from_utf8_lossy(&out.stdout).contains(name)
}

fn ffprobe_pix_fmt(path: &Path) -> String {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=pix_fmt",
            "-of",
            "default=nw=1:nk=1",
        ])
        .arg(path)
        .output()
        .expect("spawn ffprobe");
    assert!(
        out.status.success(),
        "ffprobe failed for {}: {}",
        path.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn expectations_from_pix_fmt(pix_fmt: &str) -> (u8, ChromaFormat) {
    let pf = pix_fmt.to_ascii_lowercase();
    let depth = if pf.contains("16le") || pf.contains("16be") || pf.contains("p016") {
        16
    } else if pf.contains("12le") || pf.contains("12be") || pf.contains("p012") {
        12
    } else if pf.contains("10le") || pf.contains("10be") || pf.contains("p010") {
        10
    } else {
        8
    };
    let chroma = if pf.contains("444") {
        ChromaFormat::Yuv444
    } else if pf.contains("422") {
        ChromaFormat::Yuv422
    } else if pf.contains("420")
        || pf.contains("nv12")
        || pf.contains("nv21")
        || pf.contains("p010")
        || pf.contains("p016")
    {
        ChromaFormat::Yuv420
    } else if pf.starts_with("gray") || pf.starts_with("mono") {
        ChromaFormat::Monochrome
    } else {
        panic!("unhandled ffprobe pix_fmt '{pix_fmt}'")
    };
    (depth, chroma)
}

struct Variant {
    key: &'static str,
    codec: &'static str,
    containers: &'static [&'static str],
    args: Vec<String>,
}

struct Job {
    key: &'static str,
    codec: &'static str,
    container: &'static str,
    output: PathBuf,
    args: Vec<String>,
}

#[test]
fn codec_matrix_matches_ffprobe_pix_fmt() {
    let tmp = TempDir::new("codecs");
    let mut variants = vec![
        Variant {
            key: "h264_8",
            codec: "h264",
            containers: &["mkv", "mp4"],
            args: vec![
                "-c:v".into(),
                "libx264".into(),
                "-preset".into(),
                "ultrafast".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ],
        },
        Variant {
            key: "h264_10",
            codec: "h264",
            containers: &["mkv", "mp4"],
            args: vec![
                "-c:v".into(),
                "libx264".into(),
                "-preset".into(),
                "ultrafast".into(),
                "-profile:v".into(),
                "high10".into(),
                "-pix_fmt".into(),
                "yuv420p10le".into(),
            ],
        },
        Variant {
            key: "h264_444",
            codec: "h264",
            containers: &["mkv", "mp4"],
            args: vec![
                "-c:v".into(),
                "libx264".into(),
                "-preset".into(),
                "ultrafast".into(),
                "-profile:v".into(),
                "high444".into(),
                "-pix_fmt".into(),
                "yuv444p".into(),
            ],
        },
        Variant {
            key: "hevc_8",
            codec: "hevc",
            containers: &["mkv", "mp4"],
            args: vec![
                "-c:v".into(),
                "libx265".into(),
                "-preset".into(),
                "ultrafast".into(),
                "-x265-params".into(),
                "log-level=error".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ],
        },
        Variant {
            key: "hevc_10",
            codec: "hevc",
            containers: &["mkv", "mp4"],
            args: vec![
                "-c:v".into(),
                "libx265".into(),
                "-preset".into(),
                "ultrafast".into(),
                "-x265-params".into(),
                "log-level=error".into(),
                "-pix_fmt".into(),
                "yuv420p10le".into(),
            ],
        },
        Variant {
            key: "vp8",
            codec: "vp8",
            containers: &["mkv", "webm"],
            args: vec![
                "-c:v".into(),
                "libvpx".into(),
                "-b:v".into(),
                "50k".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ],
        },
        Variant {
            key: "vp9",
            codec: "vp9",
            containers: &["mkv", "mp4", "webm"],
            args: vec![
                "-c:v".into(),
                "libvpx-vp9".into(),
                "-b:v".into(),
                "50k".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ],
        },
        Variant {
            key: "mpeg4",
            codec: "mpeg4",
            containers: &["mkv", "mp4"],
            args: vec![
                "-c:v".into(),
                "mpeg4".into(),
                "-q:v".into(),
                "5".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ],
        },
    ];
    if encoder_available("libsvtav1") {
        variants.push(Variant {
            key: "av1",
            codec: "av1",
            containers: &["mkv", "mp4", "webm"],
            args: vec![
                "-c:v".into(),
                "libsvtav1".into(),
                "-preset".into(),
                "13".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ],
        });
    } else if encoder_available("libaom-av1") {
        variants.push(Variant {
            key: "av1",
            codec: "av1",
            containers: &["mkv", "mp4", "webm"],
            args: vec![
                "-c:v".into(),
                "libaom-av1".into(),
                "-cpu-used".into(),
                "8".into(),
                "-b:v".into(),
                "50k".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ],
        });
    }

    let mut jobs = Vec::new();
    for variant in &variants {
        for container in variant.containers {
            let output = tmp.path().join(format!("{}.{}", variant.key, container));
            let mut args = vec![
                "-y".into(),
                "-hide_banner".into(),
                "-loglevel".into(),
                "error".into(),
                "-f".into(),
                "lavfi".into(),
                "-i".into(),
                "color=c=blue:s=64x64:d=0.2:r=10".into(),
            ];
            args.extend(variant.args.iter().cloned());
            args.push(output.to_string_lossy().into_owned());
            jobs.push(Job {
                key: variant.key,
                codec: variant.codec,
                container,
                output,
                args,
            });
        }
    }

    let workers = thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2)
        .clamp(1, 6);
    let next = AtomicUsize::new(0);
    thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let idx = next.fetch_add(1, Ordering::Relaxed);
                    if idx >= jobs.len() {
                        break;
                    }
                    run_ffmpeg(&jobs[idx].args);
                }
            });
        }
    });

    let profiles = builtin_profiles();
    let tv = find_profile(&profiles, "generic_tv").expect("generic_tv");
    let chrome = find_profile(&profiles, "chrome_web").expect("chrome_web");

    let mut rows = Vec::new();
    for job in &jobs {
        let pix_fmt = ffprobe_pix_fmt(&job.output);
        let (want_depth, want_chroma) = expectations_from_pix_fmt(&pix_fmt);
        let media = inspect_media_file(&job.output, false).expect("native parse matrix media");
        assert_eq!(
            media.parser_source,
            match job.container {
                "mp4" => ParserSource::NativeMp4,
                _ => ParserSource::NativeEbml,
            },
            "unexpected parser for {} {}",
            job.key,
            job.container
        );
        let video = media.video_tracks.first().expect("video track");
        assert_eq!(video.codec, job.codec, "codec {}", job.output.display());
        let got_depth = video.bit_depth.unwrap_or_else(|| {
            panic!(
                "{} {} ({}): expected known bit depth from ffprobe pix_fmt {pix_fmt}",
                job.key,
                job.container,
                job.output.display()
            )
        });
        assert_eq!(
            got_depth, want_depth,
            "bit depth mismatch for {} {}: ffprobe pix_fmt={pix_fmt}, ours={}",
            job.key, job.container, got_depth
        );
        let got_chroma = video.chroma.unwrap_or_else(|| {
            panic!(
                "{} {} ({}): expected known chroma from ffprobe pix_fmt {pix_fmt}",
                job.key,
                job.container,
                job.output.display()
            )
        });
        assert_eq!(
            got_chroma,
            want_chroma,
            "chroma mismatch for {} {}: ffprobe pix_fmt={pix_fmt}, ours={}",
            job.key,
            job.container,
            got_chroma.label()
        );

        let tv_status = evaluate_directplay(&media, &tv).status;
        let chrome_status = evaluate_directplay(&media, &chrome).status;
        match job.codec {
            "vp8" => assert_ne!(
                chrome_status,
                CompatStatus::Transcode,
                "ordinary VP8 must not transcode on chrome_web"
            ),
            "vp9" => {
                assert_ne!(
                    tv_status,
                    CompatStatus::Transcode,
                    "ordinary VP9 must not transcode on generic_tv"
                );
                assert_ne!(
                    chrome_status,
                    CompatStatus::Transcode,
                    "ordinary VP9 must not transcode on chrome_web"
                );
            }
            "mpeg4" => assert_eq!(
                tv_status,
                CompatStatus::DirectPlay,
                "ordinary MPEG-4 must direct-play on generic_tv"
            ),
            _ => {}
        }
        rows.push((
            job.key,
            job.container,
            pix_fmt,
            format!("{want_depth}-bit"),
            want_chroma.label().to_string(),
            tv_status.label().to_string(),
            chrome_status.label().to_string(),
        ));
    }

    println!(
        "\n| Codec | Container | ffprobe pix_fmt | Ours depth | Ours chroma | generic_tv | chrome_web |"
    );
    println!("|---|---|---|---|---|---|---|");
    for (key, container, pix_fmt, depth, chroma, tv_status, chrome_status) in rows {
        println!(
            "| {key} | {container} | {pix_fmt} | {depth} | {chroma} | {tv_status} | {chrome_status} |"
        );
    }
}
