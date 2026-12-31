use muxdesk_core::{
    BatchRule, RemuxOptions, ToolAvailability, execute_plan, inspect_media_file, plan_file,
};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("muxdesk_mp4_parse_{label}_{pid}_{id}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const VIDEO: &[&str] = &["-f", "lavfi", "-i", "testsrc=s=160x120:d=2:r=12"];
const AUDIO: &[&str] = &["-f", "lavfi", "-i", "sine=frequency=440:duration=2"];
const SINE: &[&str] = &["-f", "lavfi", "-i", "sine=frequency=440:duration=0.4"];
const H264: &[&str] = &[
    "-c:v",
    "libx264",
    "-preset",
    "ultrafast",
    "-pix_fmt",
    "yuv420p",
];

fn ffmpeg(args: &[&[&str]], out: &Path) {
    let output = Command::new("ffmpeg")
        .args(["-y", "-nostdin", "-hide_banner", "-loglevel", "error"])
        .args(args.concat())
        .arg(out)
        .output()
        .expect("ffmpeg must be installed to run these tests");
    assert!(
        output.status.success(),
        "ffmpeg failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn probe(path: &Path) -> Value {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-print_format", "json"])
        .args(["-show_streams", "-show_format", "-show_chapters"])
        .arg(path)
        .output()
        .expect("ffprobe must be installed to run these tests");
    assert!(out.status.success());
    serde_json::from_slice(&out.stdout).unwrap()
}

fn s(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// Small MP4 with 2 audio tracks, 2 subtitles, 2 chapters and disposition marks.
fn rich_mp4(dir: &TempDir) -> PathBuf {
    let one = dir.join("one.srt");
    let two = dir.join("two.srt");
    let chapters = dir.join("chapters.txt");
    fs::write(&one, "1\n00:00:00,200 --> 00:00:01,000\nHello\n").unwrap();
    fs::write(&two, "1\n00:00:00,300 --> 00:00:01,200\nBye\n").unwrap();
    fs::write(
        &chapters,
        ";FFMETADATA1\n\
         [CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1000\ntitle=One\n\
         [CHAPTER]\nTIMEBASE=1/1000\nSTART=1000\nEND=2000\ntitle=Two\n",
    )
    .unwrap();

    let out = dir.join("rich.mp4");
    let input_one = ["-i", s(&one)];
    let input_two = ["-i", s(&two)];
    let input_chapters = ["-i", s(&chapters)];
    let args: Vec<&[&str]> = vec![
        VIDEO,
        AUDIO,
        AUDIO,
        &input_one,
        &input_two,
        &input_chapters,
        &[
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:a",
            "-map",
            "3:s",
            "-map",
            "4:s",
            "-map_metadata",
            "5",
            "-map_chapters",
            "5",
        ],
        H264,
        &["-c:a", "aac", "-c:s", "mov_text"],
        &[
            "-metadata:s:a:0",
            "language=eng",
            "-metadata:s:a:1",
            "language=spa",
            "-disposition:a:0",
            "default+comment+dub",
            "-disposition:a:1",
            "hearing_impaired",
            "-metadata:s:s:0",
            "language=eng",
            "-metadata:s:s:1",
            "language=fra",
            "-disposition:s:0",
            "default+forced",
            "-disposition:s:1",
            "visual_impaired",
        ],
    ];
    ffmpeg(&args, &out);
    out
}

fn remux(path: &Path, from: &str, to: &str) {
    let media = inspect_media_file(path, false).expect("native inspect");
    let rule = BatchRule {
        remap_languages: [(from.to_string(), to.to_string())].into(),
        ..Default::default()
    };
    let plan = plan_file(&media, &rule);
    assert!(
        plan.has_changes,
        "remapping {from} to {to} must change the file"
    );
    let outcome = execute_plan(
        &plan,
        &ToolAvailability::detect(),
        &RemuxOptions {
            keep_backup: false,
            ..Default::default()
        },
        None,
        None,
        None,
    );
    assert!(
        outcome.succeeded,
        "remux failed: {:?}\n{}",
        outcome.error, outcome.log
    );
}

#[test]
fn chapter_track_is_not_a_subtitle_and_ffmpeg_subtitle_order_still_maps() {
    let dir = TempDir::new("chap");
    let path = rich_mp4(&dir);

    // ffmpeg treats the chapter track as data, not as a subtitle stream.
    let probed = probe(&path);
    let streams = probed["streams"].as_array().unwrap();
    let ffprobe_subs: Vec<_> = streams
        .iter()
        .filter(|s| s["codec_type"] == "subtitle")
        .collect();
    assert_eq!(ffprobe_subs.len(), 2);
    assert!(
        streams.iter().any(|s| s["codec_type"] == "data"),
        "ffmpeg reports the chapter track as data: {probed}"
    );

    let media = inspect_media_file(&path, false).expect("native parse");
    assert_eq!(media.subtitle_tracks.len(), 2);
    assert_eq!(media.chapter_count, Some(2));
    assert_eq!(
        media
            .subtitle_tracks
            .iter()
            .map(|t| (t.stream_index, t.language.as_str(), t.codec.as_str()))
            .collect::<Vec<_>>(),
        vec![(0, "eng", "mov_text"), (1, "fra", "mov_text")]
    );

    // ffmpeg's `0:s:1` must be the same subtitle as our second track.
    let map = |spec: &str| {
        let out = Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-i"])
            .arg(&path)
            .args(["-map", spec, "-c:s", "srt", "-f", "srt", "-"])
            .output()
            .expect("run ffmpeg map");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert!(map("0:s:0").contains("Hello"));
    assert!(map("0:s:1").contains("Bye"));

    // A later MP4 remux must keep the chapter count and track count.
    remux(&path, "eng", "jpn");
    let after = inspect_media_file(&path, false).expect("native parse after remux");
    assert_eq!(after.subtitle_tracks.len(), 2);
    assert_eq!(after.chapter_count, Some(2));
    assert_eq!(after.subtitle_tracks[0].language, "jpn");
    assert_eq!(after.subtitle_tracks[1].language, "fra");
}

#[test]
fn parser_matches_ffprobe_on_rich_mp4() {
    let dir = TempDir::new("match");
    let path = rich_mp4(&dir);
    let media = inspect_media_file(&path, false).expect("native parse");
    let probed = probe(&path);
    let streams = probed["streams"].as_array().unwrap();
    let of_type = |kind: &str| {
        streams
            .iter()
            .filter(|s| s["codec_type"] == kind)
            .collect::<Vec<_>>()
    };
    let (v, a, subs) = (of_type("video"), of_type("audio"), of_type("subtitle"));
    assert_eq!(
        (
            media.video_tracks.len(),
            media.audio_tracks.len(),
            media.subtitle_tracks.len()
        ),
        (v.len(), a.len(), subs.len())
    );
    assert_eq!((v.len(), a.len(), subs.len()), (1, 2, 2));
    assert_eq!(
        media.chapter_count,
        Some(probed["chapters"].as_array().unwrap().len() as u32)
    );

    let check =
        |actual_codec: &str, actual_language: &str, actual_default: bool, stream: &&Value| {
            assert_eq!(actual_codec, stream["codec_name"].as_str().unwrap());
            assert_eq!(
                actual_language,
                stream["tags"]["language"].as_str().unwrap_or("und")
            );
            assert_eq!(
                actual_default,
                stream["disposition"]["default"].as_i64().unwrap_or(0) != 0
            );
        };
    for (track, stream) in media.video_tracks.iter().zip(&v) {
        check(&track.codec, &track.language, track.flags.default, stream);
    }
    for (track, stream) in media.audio_tracks.iter().zip(&a) {
        check(&track.codec, &track.language, track.flags.default, stream);
    }
    for (track, stream) in media.subtitle_tracks.iter().zip(&subs) {
        check(&track.codec, &track.language, track.flags.default, stream);
    }
}

#[test]
fn mp4a_esds_object_type_names_audio_codecs() {
    let dir = TempDir::new("mp4a");
    let cases: Vec<(&str, &[&str], &str)> = vec![
        ("aac.mp4", &["-c:a", "aac"], "aac"),
        ("mp3.mp4", &["-c:a", "libmp3lame", "-ar", "44100"], "mp3"),
        (
            "dts.mp4",
            &["-c:a", "dca", "-strict", "-2", "-ar", "48000"],
            "dts",
        ),
    ];
    for (name, codec, expected) in cases {
        let out = dir.join(name);
        ffmpeg(&[SINE, codec], &out);
        let media = inspect_media_file(&out, false).expect("native parse");
        assert_eq!(media.audio_tracks.len(), 1, "{name}");
        assert_eq!(media.audio_tracks[0].codec_raw, "mp4a", "{name}");
        assert_eq!(media.audio_tracks[0].codec, expected, "{name}");
        let probed = probe(&out);
        assert_eq!(
            probed["streams"][0]["codec_name"].as_str(),
            Some(expected),
            "{name}"
        );
    }

    // MPEG audio with object type 0x69 is also MP3.
    let mp3 = dir.join("mp3.mp4");
    let mut bytes = fs::read(&mp3).unwrap();
    let at = find_box(&bytes, b"esds").expect("esds box");
    let payload = at + 8;
    let end = at + box_size(&bytes, at);
    let oti = (payload..end)
        .find(|&i| bytes[i] == 0x6b)
        .expect("MP3 object type");
    bytes[oti] = 0x69;
    let variant = dir.join("mp3_oti_69.mp4");
    fs::write(&variant, bytes).unwrap();
    let media = inspect_media_file(&variant, false).expect("native parse 0x69");
    assert_eq!(media.audio_tracks[0].codec, "mp3");
}

#[test]
fn mp4_kind_flags_are_read_and_survive_two_remuxes() {
    let dir = TempDir::new("kind_flags");
    let path = rich_mp4(&dir);
    let media = inspect_media_file(&path, false).expect("native parse");
    let check = |media: &muxdesk_core::MediaFile| {
        assert!(media.audio_tracks[0].flags.default);
        assert!(media.audio_tracks[0].flags.commentary);
        assert!(media.audio_tracks[0].flags.dub);
        assert!(media.audio_tracks[1].flags.hearing_impaired);
        assert!(media.subtitle_tracks[0].flags.default);
        assert!(media.subtitle_tracks[0].flags.forced);
        assert!(media.subtitle_tracks[1].flags.visual_impaired);
    };
    let check_probe = |path: &Path| {
        let probed = probe(path);
        let streams = probed["streams"].as_array().unwrap();
        let audio: Vec<_> = streams
            .iter()
            .filter(|s| s["codec_type"] == "audio")
            .collect();
        let subs: Vec<_> = streams
            .iter()
            .filter(|s| s["codec_type"] == "subtitle")
            .collect();
        assert_eq!(audio[0]["disposition"]["default"], 1);
        assert_eq!(audio[0]["disposition"]["comment"], 1);
        assert_eq!(audio[0]["disposition"]["dub"], 1);
        assert_eq!(audio[1]["disposition"]["hearing_impaired"], 1);
        assert_eq!(subs[0]["disposition"]["default"], 1);
        assert_eq!(subs[0]["disposition"]["forced"], 1);
        assert_eq!(subs[1]["disposition"]["visual_impaired"], 1);
    };
    check(&media);
    check_probe(&path);

    remux(&path, "eng", "jpn");
    let after_first = inspect_media_file(&path, false).expect("native parse after first");
    check(&after_first);
    check_probe(&path);

    remux(&path, "spa", "deu");
    let after_second = inspect_media_file(&path, false).expect("native parse after second");
    check(&after_second);
    check_probe(&path);
    assert_eq!(after_second.audio_tracks[1].language, "deu");
}

fn box_size(bytes: &[u8], start: usize) -> usize {
    u32::from_be_bytes(bytes[start..start + 4].try_into().unwrap()) as usize
}

/// First plausible box of this type, as (offset, size).
fn find_box(bytes: &[u8], fourcc: &[u8; 4]) -> Option<usize> {
    (8..bytes.len().saturating_sub(4)).find_map(|i| {
        if &bytes[i..i + 4] != fourcc {
            return None;
        }
        let start = i - 4;
        let size = box_size(bytes, start);
        (size >= 8 && start + size <= bytes.len()).then_some(start)
    })
}

#[test]
fn malformed_esds_kind_chap_chpl_and_truncation_are_safe() {
    let dir = TempDir::new("broken");
    let base = fs::read(rich_mp4(&dir)).unwrap();

    let write_and_parse = |name: &str, bytes: Vec<u8>| {
        let path = dir.join(name);
        fs::write(&path, bytes).unwrap();
        let _ = inspect_media_file(&path, false);
    };

    // esds with invalid descriptor lengths and a huge declared box size.
    let start = find_box(&base, b"esds").unwrap();
    let mut esds = base.clone();
    let payload = start + 8;
    esds[payload..payload + 9].copy_from_slice(&[0, 0, 0, 0, 3, 0x80, 0x80, 0x80, 0x7f]);
    for b in &mut esds[payload + 9..start + box_size(&base, start)] {
        *b = 0xff;
    }
    write_and_parse("bad_esds.mp4", esds.clone());
    let mut esds_huge = esds;
    esds_huge[start..start + 4].copy_from_slice(&0xffff_fff0u32.to_be_bytes());
    write_and_parse("bad_esds_size.mp4", esds_huge);

    // kind without NUL terminators, and kind with no room for version/flags.
    let start = find_box(&base, b"kind").unwrap();
    let mut kind = base.clone();
    let (payload, end) = (start + 8, start + box_size(&base, start));
    kind[payload..end].fill(0xff);
    write_and_parse("bad_kind.mp4", kind);
    let mut kind_short = base.clone();
    kind_short[start..start + 4].copy_from_slice(&9u32.to_be_bytes());
    write_and_parse("bad_kind_short.mp4", kind_short);

    // chap with bogus track identifiers and a truncated payload.
    let start = find_box(&base, b"chap").unwrap();
    let mut chap = base.clone();
    let (payload, end) = (start + 8, start + box_size(&base, start));
    for chunk in chap[payload..end].chunks_mut(4) {
        chunk.fill(0xff);
    }
    write_and_parse("bad_chap.mp4", chap);
    let mut chap_short = base.clone();
    chap_short[start..start + 4].copy_from_slice(&9u32.to_be_bytes());
    write_and_parse("bad_chap_short.mp4", chap_short);

    // chpl claiming 255 chapters in a tiny payload: rejected, falling back to the
    // chapter track's sample count instead of trusting the damaged box.
    let start = find_box(&base, b"chpl").unwrap();
    let mut chpl = base.clone();
    let payload = start + 8;
    chpl[payload + 8] = 255;
    let bad_chpl = dir.join("bad_chpl.mp4");
    fs::write(&bad_chpl, &chpl).unwrap();
    let media = inspect_media_file(&bad_chpl, false).expect("parse bad chpl");
    assert_eq!(media.chapter_count, Some(2));
    let mut chpl_short = base.clone();
    chpl_short[start..start + 4].copy_from_slice(&9u32.to_be_bytes());
    write_and_parse("bad_chpl_short.mp4", chpl_short);

    // Truncation at every interesting box boundary must not panic or over-read.
    for fourcc in [b"esds", b"kind", b"chap", b"chpl"] {
        let start = find_box(&base, fourcc).unwrap();
        for cut in [start, start + 1, start + 4, start + 8, start + 12] {
            write_and_parse(
                &format!("truncated_{}_{cut}.mp4", String::from_utf8_lossy(fourcc)),
                base[..cut].to_vec(),
            );
        }
    }
}
