use crate::cache::MetadataCache;
use crate::fsutil::converted_output;
use crate::model::ContainerKind;
use crate::parser::inspect_media_file;
use crate::rules::{
    FilePlan, MP4_TAGS, Probe, has_disposition, mp4_blockers, refuse_if_blocked, side_data, tag,
};
use crate::tools::{ToolAvailability, ToolInfo};
use crate::{tr, ts};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;
use walkdir::WalkDir;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RemuxEngine {
    Mkvmerge,
    Ffmpeg,
}

impl RemuxEngine {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mkvmerge => "mkvmerge",
            Self::Ffmpeg => "ffmpeg",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RemuxOptions {
    pub keep_backup: bool,
    pub dry_run: bool,
    /// Optional forced engine override (primarily for tests or user preference).
    pub force_engine: Option<RemuxEngine>,
}

impl Default for RemuxOptions {
    fn default() -> Self {
        Self {
            keep_backup: true,
            dry_run: false,
            force_engine: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RemuxProgress {
    pub file_name: String,
    /// 0.0 ..= 1.0
    pub fraction: f32,
    pub stage: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemuxOutcome {
    pub source_path: PathBuf,
    pub engine: RemuxEngine,
    pub command_preview: String,
    pub succeeded: bool,
    pub skipped: bool,
    pub cancelled: bool,
    pub backup_path: Option<PathBuf>,
    pub log: String,
    pub error: Option<String>,
}

/// Build the exact command preview and arguments for a FilePlan without executing it.
pub fn select_engine(
    plan: &FilePlan,
    tools: &ToolAvailability,
    override_engine: Option<RemuxEngine>,
) -> Result<RemuxEngine, String> {
    if let Some(target) = &plan.target_container {
        if *target != ContainerKind::Mp4 {
            return Err(tr!(
                "No se puede cambiar el contenedor a {target}; solo a MP4.",
                "The container cannot be changed to {target}; only to MP4."
            ));
        }
        if matches!(override_engine, Some(RemuxEngine::Mkvmerge)) {
            return Err(ts!(
                "mkvmerge no puede escribir MP4; usa ffmpeg.",
                "mkvmerge cannot write MP4; use ffmpeg."
            )
            .to_string());
        }
        if !tools.ffmpeg.available || !tools.ffprobe.available {
            return Err(ts!(
                "Para pasar a MP4 hacen falta ffmpeg y ffprobe.",
                "Moving to MP4 needs ffmpeg and ffprobe."
            )
            .to_string());
        }
        return Ok(RemuxEngine::Ffmpeg);
    }
    if !plan.audio_to_add.is_empty() {
        if plan.container == ContainerKind::WebM {
            return Err(ts!(
                "WebM no admite audio AAC ni AC3.",
                "WebM cannot hold AAC or AC3 audio."
            )
            .to_string());
        }
        if matches!(override_engine, Some(RemuxEngine::Mkvmerge)) {
            return Err(ts!(
                "mkvmerge no puede añadir una pista de audio convertida; usa ffmpeg.",
                "mkvmerge cannot add a converted audio track; use ffmpeg."
            )
            .to_string());
        }
        if !tools.ffmpeg.available {
            return Err(ts!(
                "Para añadir una pista de audio convertida hace falta ffmpeg.",
                "Adding a converted audio track needs ffmpeg."
            )
            .to_string());
        }
        return Ok(RemuxEngine::Ffmpeg);
    }
    if let Some(eng) = override_engine {
        match eng {
            RemuxEngine::Mkvmerge if tools.mkvmerge.available => return Ok(RemuxEngine::Mkvmerge),
            RemuxEngine::Ffmpeg if tools.ffmpeg.available => return Ok(RemuxEngine::Ffmpeg),
            _ => {
                return Err(format!(
                    "Requested engine '{}' is not installed",
                    eng.as_str()
                ));
            }
        }
    }
    if plan.container.is_matroska_family() && tools.mkvmerge.available {
        Ok(RemuxEngine::Mkvmerge)
    } else if tools.ffmpeg.available {
        Ok(RemuxEngine::Ffmpeg)
    } else {
        Err(ts!("Ni ffmpeg ni mkvmerge están instalados en el sistema (instala al menos uno para ejecutar remux).", "Neither ffmpeg nor mkvmerge is installed (install at least one to remux).").to_string())
    }
}

pub fn build_temp_path(source: &Path) -> PathBuf {
    let parent = source.parent().unwrap_or_else(|| Path::new("."));
    let stem = source
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "output".to_string());
    let ext = source
        .extension()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "mkv".to_string());
    let unique = crate::fsutil::unique_suffix();
    parent.join(format!(".{stem}.muxdesk.tmp.{unique}.{ext}"))
}

pub fn build_backup_path(source: &Path) -> Result<PathBuf, String> {
    crate::fsutil::build_backup_path(source)
}

/// Build lossless `ffmpeg` arguments (`-c copy`) for a FilePlan.
///
/// Paths that are not valid Unicode are only approximated here; `execute_plan` passes
/// them to the tool as they are.
pub fn build_ffmpeg_args(plan: &FilePlan, temp_output: &Path) -> Vec<String> {
    lossy_args(&ffmpeg_args(plan, temp_output))
}

fn ffmpeg_args(plan: &FilePlan, temp_output: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "warning".into(),
        "-progress".into(),
        "pipe:1".into(),
        "-nostats".into(),
        "-i".into(),
        plan.source_path.clone().into(),
    ];

    for ext in &plan.external_subs_to_add {
        args.push("-i".into());
        args.push(ext.path.clone().into());
    }

    // Map video streams verbatim. Only `ffprobe` reads the other containers, and it leaves
    // cover art out of the count, which is what `V` means for ffmpeg.
    let video_kind = match plan.container {
        ContainerKind::Mkv
        | ContainerKind::WebM
        | ContainerKind::Mp4
        | ContainerKind::M4v
        | ContainerKind::Mov => "v",
        _ => "V",
    };
    for v in &plan.video_ops {
        args.push("-map".into());
        args.push(format!("0:{video_kind}:{}", v.orig_stream_index).into());
    }

    // Map kept audio streams in desired order
    let kept_audio = plan.kept_audio_ordered();
    for a in &kept_audio {
        args.push("-map".into());
        args.push(format!("0:a:{}", a.orig_stream_index).into());
    }

    // Map newly converted audio tracks after the kept audio tracks
    for conv in &plan.audio_to_add {
        args.push("-map".into());
        args.push(format!("0:a:{}", conv.source_stream_index).into());
    }

    // Map kept internal subtitles in desired order
    let kept_subs = plan.kept_subtitles_ordered();
    for s in &kept_subs {
        args.push("-map".into());
        args.push(format!("0:s:{}", s.orig_stream_index).into());
    }

    // Map newly attached external subtitles (input indices 1..=N)
    for (idx, _ext) in plan.external_subs_to_add.iter().enumerate() {
        args.push("-map".into());
        args.push(format!("{}:0", idx + 1).into());
    }

    // Keep fonts/attachments for MKV containers
    let to_mp4 = plan.target_container.is_some();
    if *plan.output_container() == ContainerKind::Mkv {
        args.push("-map".into());
        args.push("0:t?".into());
    }

    // Stream-copy everything losslessly!
    args.push("-c".into());
    args.push("copy".into());

    // MP4/MOV/M4V containers require mov_text for text subtitles when attaching .srt/.ass
    let is_mp4_family = is_mp4_family(plan.output_container());
    if is_mp4_family && (to_mp4 || !plan.external_subs_to_add.is_empty()) {
        args.push("-c:s".into());
        args.push("mov_text".into());
    }
    if to_mp4 {
        // A subtitle line that cannot be converted is an error, not something to skip.
        args.push("-xerror".into());
        // Named explicitly, ffmpeg also keeps the creation date.
        args.push("-map_metadata".into());
        args.push("0".into());
        // Apple devices only play HEVC in MP4 with this tag.
        for (out_idx, v) in plan.video_ops.iter().enumerate() {
            if v.codec == "hevc" {
                args.push(match plan.video_ops.len() {
                    1 => "-tag:v".into(),
                    _ => format!("-tag:v:{out_idx}").into(),
                });
                args.push("hvc1".into());
            }
        }
        // Many programs show the handler name of an MP4 track as its title.
        for (spec, title) in expected_titles(plan) {
            args.push(format!("-metadata:s:{spec}").into());
            args.push(format!("handler_name={title}").into());
        }
    }

    // Encode only the newly added audio tracks; everything else stays copied.
    for (i, conv) in plan.audio_to_add.iter().enumerate() {
        let out_idx = kept_audio.len() + i;
        args.push(format!("-c:a:{out_idx}").into());
        args.push(conv.target.as_str().into());
        args.push(format!("-b:a:{out_idx}").into());
        args.push(format!("{}k", conv.bitrate_kbps).into());
        args.push(format!("-ac:a:{out_idx}").into());
        args.push(conv.channels.to_string().into());
    }

    // Apply video dispositions on OUTPUT stream indices
    for (out_idx, v) in plan.video_ops.iter().enumerate() {
        args.push(format!("-disposition:v:{out_idx}").into());
        args.push(ffmpeg_track_disposition(v.new_default, v.new_forced, v).into());
    }

    // Apply audio metadata & dispositions on OUTPUT stream indices
    for (out_idx, a) in kept_audio.iter().enumerate() {
        args.push(format!("-metadata:s:a:{out_idx}").into());
        args.push(format!("language={}", a.new_language).into());
        if let Some(title) = &a.new_title {
            args.push(format!("-metadata:s:a:{out_idx}").into());
            args.push(format!("title={title}").into());
        }
        args.push(format!("-disposition:a:{out_idx}").into());
        args.push(ffmpeg_track_disposition(a.new_default, a.new_forced, a).into());
    }

    // Apply metadata & dispositions to the newly added audio tracks
    let audio_add_offset = kept_audio.len();
    for (i, conv) in plan.audio_to_add.iter().enumerate() {
        let out_idx = audio_add_offset + i;
        args.push(format!("-metadata:s:a:{out_idx}").into());
        args.push(format!("language={}", conv.language).into());
        if let Some(title) = &conv.title {
            args.push(format!("-metadata:s:a:{out_idx}").into());
            args.push(format!("title={title}").into());
        }
        args.push(format!("-disposition:a:{out_idx}").into());
        args.push(ffmpeg_disposition(conv.default, false).into());
    }

    // Apply internal subtitle metadata & dispositions on OUTPUT stream indices
    for (out_idx, s) in kept_subs.iter().enumerate() {
        args.push(format!("-metadata:s:s:{out_idx}").into());
        args.push(format!("language={}", s.new_language).into());
        if let Some(title) = &s.new_title {
            args.push(format!("-metadata:s:s:{out_idx}").into());
            args.push(format!("title={title}").into());
        }
        args.push(format!("-disposition:s:{out_idx}").into());
        args.push(ffmpeg_track_disposition(s.new_default, s.new_forced, s).into());
    }

    // Apply external subtitle metadata & dispositions
    let ext_offset = kept_subs.len();
    for (i, ext) in plan.external_subs_to_add.iter().enumerate() {
        let out_idx = ext_offset + i;
        args.push(format!("-metadata:s:s:{out_idx}").into());
        args.push(format!("language={}", ext.language).into());
        if let Some(title) = &ext.title {
            args.push(format!("-metadata:s:s:{out_idx}").into());
            args.push(format!("title={title}").into());
        }
        args.push(format!("-disposition:s:{out_idx}").into());
        args.push(ffmpeg_disposition(ext.default, ext.forced).into());
    }

    if is_mp4_family {
        args.push("-movflags".into());
        args.push("+faststart".into());
    }

    args.push(temp_output.into());
    args
}

fn is_mp4_family(container: &ContainerKind) -> bool {
    matches!(
        container,
        ContainerKind::Mp4 | ContainerKind::M4v | ContainerKind::Mov
    )
}

/// Output stream (`a:0`) and title of every track that has one.
fn expected_titles(plan: &FilePlan) -> Vec<(String, &str)> {
    let video = plan.video_ops.iter().map(|t| &t.new_title);
    let audio = plan.kept_audio_ordered().into_iter().map(|t| &t.new_title);
    let audio = audio.chain(plan.audio_to_add.iter().map(|t| &t.title));
    let subs = plan
        .kept_subtitles_ordered()
        .into_iter()
        .map(|t| &t.new_title);
    let subs = subs.chain(plan.external_subs_to_add.iter().map(|t| &t.title));
    let mut titles: Vec<(String, &Option<String>)> = Vec::new();
    titles.extend(video.enumerate().map(|(i, t)| (format!("v:{i}"), t)));
    titles.extend(audio.enumerate().map(|(i, t)| (format!("a:{i}"), t)));
    titles.extend(subs.enumerate().map(|(i, t)| (format!("s:{i}"), t)));
    titles
        .into_iter()
        .filter_map(|(spec, title)| Some((spec, title.as_deref().filter(|t| !t.is_empty())?)))
        .collect()
}

fn ffmpeg_track_disposition(
    default: bool,
    forced: bool,
    track: &crate::rules::PlannedTrack,
) -> String {
    ffmpeg_disposition_flags(
        default,
        forced,
        track.commentary,
        track.hearing_impaired,
        track.visual_impaired,
        track.original,
        track.dub,
    )
}

#[allow(clippy::too_many_arguments)]
fn ffmpeg_disposition_flags(
    default: bool,
    forced: bool,
    commentary: bool,
    hearing_impaired: bool,
    visual_impaired: bool,
    original: bool,
    dub: bool,
) -> String {
    let mut flags = Vec::new();
    if default {
        flags.push("default");
    }
    if forced {
        flags.push("forced");
    }
    if commentary {
        flags.push("comment");
    }
    if hearing_impaired {
        flags.push("hearing_impaired");
    }
    if visual_impaired {
        flags.push("visual_impaired");
    }
    if original {
        flags.push("original");
    }
    if dub {
        flags.push("dub");
    }
    if flags.is_empty() {
        "0".to_string()
    } else {
        flags.join("+")
    }
}

fn ffmpeg_disposition(default: bool, forced: bool) -> String {
    ffmpeg_disposition_flags(default, forced, false, false, false, false, false)
}

/// Build lossless `mkvmerge` arguments for a FilePlan (MKV/WebM).
///
/// Paths that are not valid Unicode are approximated, as in `build_ffmpeg_args`.
pub fn build_mkvmerge_args(plan: &FilePlan, temp_output: &Path) -> Vec<String> {
    lossy_args(&mkvmerge_args(plan, temp_output))
}

fn lossy_args(args: &[OsString]) -> Vec<String> {
    args.iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect()
}

fn mkvmerge_args(plan: &FilePlan, temp_output: &Path) -> Vec<OsString> {
    if !plan.audio_to_add.is_empty() {
        // mkvmerge cannot encode audio. `select_engine` never picks it for this plan;
        // fail loudly here too instead of silently dropping the requested track.
        return vec!["--muxdesk-add-audio-requires-ffmpeg".into()];
    }
    if plan.target_container.is_some() {
        return vec!["--muxdesk-mp4-requires-ffmpeg".into()];
    }
    let mut args: Vec<OsString> = vec!["--gui-mode".into(), "-o".into(), temp_output.into()];

    let kept_audio = plan.kept_audio_ordered();
    let kept_subs = plan.kept_subtitles_ordered();

    if kept_audio.is_empty() {
        args.push("--no-audio".into());
    } else {
        let ids: Vec<String> = kept_audio
            .iter()
            .map(|a| a.orig_track_index.to_string())
            .collect();
        args.push("--audio-tracks".into());
        args.push(ids.join(",").into());
    }

    if kept_subs.is_empty() {
        args.push("--no-subtitles".into());
    } else {
        let ids: Vec<String> = kept_subs
            .iter()
            .map(|s| s.orig_track_index.to_string())
            .collect();
        args.push("--subtitle-tracks".into());
        args.push(ids.join(",").into());
    }

    for a in &kept_audio {
        let tid = a.orig_track_index;
        args.push("--language".into());
        args.push(format!("{tid}:{}", a.new_language).into());
        if let Some(title) = &a.new_title {
            args.push("--track-name".into());
            args.push(format!("{tid}:{title}").into());
        }
        args.push("--default-track-flag".into());
        args.push(format!("{tid}:{}", if a.new_default { "yes" } else { "no" }).into());
        args.push("--forced-display-flag".into());
        args.push(format!("{tid}:{}", if a.new_forced { "yes" } else { "no" }).into());
    }

    for s in &kept_subs {
        let tid = s.orig_track_index;
        args.push("--language".into());
        args.push(format!("{tid}:{}", s.new_language).into());
        if let Some(title) = &s.new_title {
            args.push("--track-name".into());
            args.push(format!("{tid}:{title}").into());
        }
        args.push("--default-track-flag".into());
        args.push(format!("{tid}:{}", if s.new_default { "yes" } else { "no" }).into());
        args.push("--forced-display-flag".into());
        args.push(format!("{tid}:{}", if s.new_forced { "yes" } else { "no" }).into());
    }

    args.push(plan.source_path.clone().into());

    for ext in &plan.external_subs_to_add {
        args.push("--language".into());
        args.push(format!("0:{}", ext.language).into());
        if let Some(title) = &ext.title {
            args.push("--track-name".into());
            args.push(format!("0:{title}").into());
        }
        args.push("--default-track-flag".into());
        args.push(format!("0:{}", if ext.default { "yes" } else { "no" }).into());
        args.push("--forced-display-flag".into());
        args.push(format!("0:{}", if ext.forced { "yes" } else { "no" }).into());
        args.push(ext.path.clone().into());
    }

    // Track order specification
    let mut order_spec = Vec::new();
    for v in &plan.video_ops {
        order_spec.push(format!("0:{}", v.orig_track_index));
    }
    for a in &kept_audio {
        order_spec.push(format!("0:{}", a.orig_track_index));
    }
    for s in &kept_subs {
        order_spec.push(format!("0:{}", s.orig_track_index));
    }
    for (idx, _) in plan.external_subs_to_add.iter().enumerate() {
        order_spec.push(format!("{}:0", idx + 1));
    }
    if !order_spec.is_empty() {
        args.push("--track-order".into());
        args.push(order_spec.join(",").into());
    }

    args
}

/// Execute a single FilePlan safely:
/// 1. Writes to a temporary file on the SAME filesystem.
/// 2. Streams real progress & checks cancellation continuously.
/// 3. Validates the output file exists, is non-empty, and parses with valid expected tracks.
/// 4. Atomically replaces the original (preserving `.bak` if `keep_backup` is true).
/// 5. Never destroys the original if anything fails or is cancelled.
///
/// With `target_container` the result is `FilePlan::output_path`, which must not exist,
/// and the original goes to its `.bak`.
pub fn execute_plan(
    plan: &FilePlan,
    tools: &ToolAvailability,
    options: &RemuxOptions,
    cache: Option<&MetadataCache>,
    cancel: Option<&AtomicBool>,
    on_progress: Option<&(dyn Fn(RemuxProgress) + Send + Sync)>,
) -> RemuxOutcome {
    let engine = match select_engine(plan, tools, options.force_engine) {
        Ok(e) => e,
        Err(err) => {
            return RemuxOutcome {
                source_path: plan.source_path.clone(),
                engine: RemuxEngine::Ffmpeg,
                command_preview: String::new(),
                succeeded: false,
                skipped: false,
                cancelled: false,
                backup_path: None,
                log: String::new(),
                error: Some(err),
            };
        }
    };

    if !plan.has_changes {
        return RemuxOutcome {
            source_path: plan.source_path.clone(),
            engine,
            command_preview: String::new(),
            succeeded: true,
            skipped: true,
            cancelled: false,
            backup_path: None,
            log: ts!("Sin cambios necesarios.", "No changes needed.").to_string(),
            error: None,
        };
    }

    if let Err(err) = verify_source_matches_plan(plan).and_then(|()| check_mp4_plan(plan)) {
        return RemuxOutcome {
            source_path: plan.source_path.clone(),
            engine,
            command_preview: String::new(),
            succeeded: false,
            skipped: false,
            cancelled: false,
            backup_path: None,
            log: String::new(),
            error: Some(err),
        };
    }

    let temp_output = build_temp_path(&plan.output_path());
    let (bin_path, args) = match engine {
        RemuxEngine::Mkvmerge => (
            tools
                .mkvmerge
                .path
                .clone()
                .unwrap_or_else(|| PathBuf::from("mkvmerge")),
            mkvmerge_args(plan, &temp_output),
        ),
        RemuxEngine::Ffmpeg => (
            tools
                .ffmpeg
                .path
                .clone()
                .unwrap_or_else(|| PathBuf::from("ffmpeg")),
            ffmpeg_args(plan, &temp_output),
        ),
    };

    let command_preview = format!(
        "{} {}",
        bin_path.display(),
        shell_preview(&lossy_args(&args))
    );

    if options.dry_run {
        return RemuxOutcome {
            source_path: plan.source_path.clone(),
            engine,
            command_preview,
            succeeded: true,
            skipped: true,
            cancelled: false,
            backup_path: None,
            log: ts!(
                "DRY-RUN: comando no ejecutado.",
                "DRY-RUN: command not executed."
            )
            .to_string(),
            error: None,
        };
    }

    let temp_dir = plan
        .source_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let required_space = estimated_temp_space(plan.source_size_bytes)
        .saturating_add(estimated_added_audio_bytes(plan));
    if let Err(space_err) = ensure_sufficient_free_space(temp_dir, required_space) {
        return RemuxOutcome {
            source_path: plan.source_path.clone(),
            engine,
            command_preview,
            succeeded: false,
            skipped: false,
            cancelled: false,
            backup_path: None,
            log: String::new(),
            error: Some(space_err),
        };
    }

    if let Some(cb) = on_progress {
        cb(RemuxProgress {
            file_name: plan.file_name.clone(),
            fraction: 0.0,
            stage: format!("Remux ({})...", engine.as_str()),
        });
    }

    let mut child = match crate::tools::command(&bin_path)
        .args(&args)
        // ffmpeg reads its stdin, which may be a script or the MCP conversation.
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            return RemuxOutcome {
                source_path: plan.source_path.clone(),
                engine,
                command_preview,
                succeeded: false,
                skipped: false,
                cancelled: false,
                backup_path: None,
                log: String::new(),
                error: Some(tr!(
                    "No se pudo lanzar {}: {e}",
                    "Could not start {}: {e}",
                    bin_path.display()
                )),
            };
        }
    };

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    // Drain stderr concurrently so the child never blocks on pipe buffers
    let stderr_handle = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(err_stream) = stderr {
            let reader = BufReader::new(err_stream);
            for line in reader.lines().map_while(Result::ok) {
                buf.push_str(&line);
                buf.push('\n');
            }
        }
        buf
    });

    let duration_us = plan
        .duration_ms
        .map(|ms| ms.saturating_mul(1000))
        .unwrap_or(0);
    let (stdout_log, status, cancelled) = thread::scope(|scope| {
        let stdout_handle = scope.spawn(move || {
            let mut log = String::new();
            if let Some(out_stream) = stdout {
                let reader = BufReader::new(out_stream);
                for line in reader.lines().map_while(Result::ok) {
                    match engine {
                        RemuxEngine::Ffmpeg => {
                            if let Some(val) = line.strip_prefix("out_time_us=") {
                                if let Ok(us) = val.trim().parse::<u64>()
                                    && duration_us > 0
                                {
                                    let frac = (us as f32 / duration_us as f32).clamp(0.0, 0.99);
                                    if let Some(cb) = on_progress {
                                        cb(RemuxProgress {
                                            file_name: plan.file_name.clone(),
                                            fraction: frac,
                                            stage: format!(
                                                "Remux {}%",
                                                (frac * 100.0).round() as u32
                                            ),
                                        });
                                    }
                                }
                            } else if !line.starts_with("frame=")
                                && !line.starts_with("fps=")
                                && !line.starts_with("stream_")
                                && !line.starts_with("bitrate=")
                                && !line.starts_with("total_size=")
                                && !line.starts_with("out_time")
                                && !line.starts_with("dup_frames=")
                                && !line.starts_with("drop_frames=")
                                && !line.starts_with("speed=")
                                && !line.starts_with("progress=")
                            {
                                log.push_str(&line);
                                log.push('\n');
                            }
                        }
                        RemuxEngine::Mkvmerge => {
                            if let Some(rest) = line.strip_prefix("#GUI#progress ") {
                                if let Some(pct_str) = rest.trim().strip_suffix('%')
                                    && let Ok(pct) = pct_str.parse::<f32>()
                                {
                                    let frac = (pct / 100.0).clamp(0.0, 0.99);
                                    if let Some(cb) = on_progress {
                                        cb(RemuxProgress {
                                            file_name: plan.file_name.clone(),
                                            fraction: frac,
                                            stage: format!("Remux {}%", pct.round() as u32),
                                        });
                                    }
                                }
                            } else {
                                log.push_str(&line);
                                log.push('\n');
                            }
                        }
                    }
                }
            }
            log
        });

        let mut cancelled = false;
        let status = loop {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                cancelled = true;
                let _ = child.kill();
                break child.wait();
            }
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) => thread::sleep(Duration::from_millis(20)),
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(e);
                }
            }
        };
        let log = stdout_handle.join().unwrap_or_default();
        (log, status, cancelled)
    });
    let stderr_log = stderr_handle.join().unwrap_or_default();
    let full_log = format!("{stdout_log}{stderr_log}").trim().to_string();

    if cancelled || cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        let _ = fs::remove_file(&temp_output);
        return RemuxOutcome {
            source_path: plan.source_path.clone(),
            engine,
            command_preview,
            succeeded: false,
            skipped: false,
            cancelled: true,
            backup_path: None,
            log: full_log,
            error: Some(
                ts!(
                    "Operación cancelada por el usuario (archivo original intacto).",
                    "Cancelled by the user (original file untouched)."
                )
                .to_string(),
            ),
        };
    }

    // mkvmerge exits with 0 (ok) or 1 (warnings, output still valid), 2 (error)
    let exit_ok = match &status {
        Ok(st) => match engine {
            RemuxEngine::Mkvmerge => st.code() == Some(0) || st.code() == Some(1),
            RemuxEngine::Ffmpeg => st.success(),
        },
        Err(_) => false,
    };

    if !exit_ok {
        let _ = fs::remove_file(&temp_output);
        return RemuxOutcome {
            source_path: plan.source_path.clone(),
            engine,
            command_preview,
            succeeded: false,
            skipped: false,
            cancelled: false,
            backup_path: None,
            log: full_log.clone(),
            error: Some(tr!(
                "{} falló (exit={:?}); archivo original intacto. {}",
                "{} failed (exit={:?}); original file untouched. {}",
                engine.as_str(),
                status.ok().and_then(|s| s.code()),
                full_log.lines().last().unwrap_or("")
            )),
        };
    }

    // Post-remux validation: output must exist, be non-empty, and contain valid tracks!
    if let Some(cb) = on_progress {
        cb(RemuxProgress {
            file_name: plan.file_name.clone(),
            fraction: 0.99,
            stage: ts!(
                "Validando pistas del archivo generado...",
                "Checking the tracks of the new file..."
            )
            .to_string(),
        });
    }

    if let Err(validation_err) = validate_remuxed_output(&temp_output, plan, &tools.ffprobe) {
        let _ = fs::remove_file(&temp_output);
        return RemuxOutcome {
            source_path: plan.source_path.clone(),
            engine,
            command_preview,
            succeeded: false,
            skipped: false,
            cancelled: false,
            backup_path: None,
            log: full_log,
            error: Some(tr!(
                "Validación fallida (original intacto): {validation_err}",
                "Validation failed (original untouched): {validation_err}"
            )),
        };
    }

    // Check again immediately before replacing the original.
    if let Err(stale_err) = verify_source_matches_plan(plan) {
        let _ = fs::remove_file(&temp_output);
        return RemuxOutcome {
            source_path: plan.source_path.clone(),
            engine,
            command_preview,
            succeeded: false,
            skipped: false,
            cancelled: false,
            backup_path: None,
            log: full_log,
            error: Some(stale_err),
        };
    }

    // Safe atomic replacement on the same filesystem
    let replaced = if plan.target_container.is_some() {
        crate::fsutil::install_converted_file(
            &plan.source_path,
            &temp_output,
            &plan.output_path(),
            options.keep_backup,
        )
    } else {
        crate::fsutil::safe_replace_file(&plan.source_path, &temp_output, options.keep_backup)
    };
    let backup_path = match replaced {
        Ok(bp) => bp,
        Err(replace_err) => {
            let _ = fs::remove_file(&temp_output);
            return RemuxOutcome {
                source_path: plan.source_path.clone(),
                engine,
                command_preview,
                succeeded: false,
                skipped: false,
                cancelled: false,
                backup_path: None,
                log: full_log,
                error: Some(tr!(
                    "Error al reemplazar archivo: {replace_err}",
                    "Error replacing the file: {replace_err}"
                )),
            };
        }
    };

    if let Some(db) = cache {
        let _ = db.invalidate(&plan.source_path);
    }

    if let Some(cb) = on_progress {
        cb(RemuxProgress {
            file_name: plan.file_name.clone(),
            fraction: 1.0,
            stage: ts!("Completado", "Done").to_string(),
        });
    }

    RemuxOutcome {
        source_path: plan.source_path.clone(),
        engine,
        command_preview,
        succeeded: true,
        skipped: false,
        cancelled: false,
        backup_path,
        log: full_log,
        error: None,
    }
}

/// A plan may have changed, or come from a file, since its move to MP4 was approved.
fn check_mp4_plan(plan: &FilePlan) -> Result<(), String> {
    if plan.target_container.is_none() {
        return Ok(());
    }
    let media = inspect_media_file(&plan.source_path, true)?;
    refuse_if_blocked(&mp4_blockers(plan, &media))
}

pub(crate) fn estimated_temp_space(source_bytes: u64) -> u64 {
    source_bytes
        .saturating_add(source_bytes / 20)
        .saturating_add(1_048_576)
}

/// Extra temporary space needed by the newly encoded audio tracks (bitrate * duration).
fn estimated_added_audio_bytes(plan: &FilePlan) -> u64 {
    let duration_ms = plan.duration_ms.unwrap_or(0);
    plan.audio_to_add.iter().fold(0u64, |total, conv| {
        let bits = u64::from(conv.bitrate_kbps).saturating_mul(duration_ms);
        let bytes = bits.saturating_add(7) / 8;
        total.saturating_add(bytes)
    })
}

pub(crate) fn ensure_sufficient_free_space(
    directory: &Path,
    required_bytes: u64,
) -> Result<(), String> {
    let available = fs2::available_space(directory).map_err(|e| {
        tr!(
            "no se pudo consultar el espacio libre en {}: {e}",
            "could not check free space in {}: {e}",
            directory.display()
        )
    })?;
    if available < required_bytes {
        return Err(tr!(
            "espacio libre insuficiente en {}: se necesitan {} para el archivo temporal y solo hay {} disponibles",
            "not enough free space in {}: the temporary file needs {} and only {} are available",
            directory.display(),
            crate::model::format_bytes(required_bytes),
            crate::model::format_bytes(available)
        ));
    }
    Ok(())
}

fn verify_source_matches_plan(plan: &FilePlan) -> Result<(), String> {
    let meta = fs::metadata(&plan.source_path).map_err(|e| {
        tr!(
            "no se pudo leer el archivo de origen: {e}",
            "could not read the source file: {e}"
        )
    })?;
    let modified = meta.modified().ok();
    let mtime_secs = modified
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let mtime_nanos = modified
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mtime_changed = if plan.source_mtime_nanos != 0 {
        mtime_nanos != plan.source_mtime_nanos
    } else {
        mtime_secs != plan.source_mtime_secs
    };
    if meta.len() != plan.source_size_bytes || mtime_changed {
        return Err(tr!(
            "el archivo de origen cambió después de crear el plan (tamaño {} vs {}, mtime {} vs {}); vuelve a escanear antes de aplicar",
            "the source file changed after the plan was made (size {} vs {}, mtime {} vs {}); scan again before applying",
            meta.len(),
            plan.source_size_bytes,
            mtime_secs,
            plan.source_mtime_secs
        ));
    }
    Ok(())
}

/// Execute a slice of `FilePlan`s with bounded parallelism (clamped to `1..=4`;
/// `0` selects the conservative HDD-friendly default of 2 workers).
/// Results are returned in the exact same order as `plans`.
/// Cache invalidation happens once on the calling thread after the batch finishes.
pub fn execute_batch_plans(
    plans: &[FilePlan],
    tools: &ToolAvailability,
    options: &RemuxOptions,
    cache: Option<&MetadataCache>,
    cancel: Option<&AtomicBool>,
    on_progress: Option<&(dyn Fn(usize, usize, RemuxProgress) + Send + Sync)>,
    max_workers: usize,
) -> Vec<RemuxOutcome> {
    let total = plans.len();
    if total == 0 {
        return Vec::new();
    }
    let workers = if max_workers == 0 {
        2
    } else {
        max_workers.clamp(1, 4)
    }
    .min(total);
    let completed = AtomicUsize::new(0);

    let run_one = |(idx, plan): (usize, &FilePlan)| -> RemuxOutcome {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            let engine =
                select_engine(plan, tools, options.force_engine).unwrap_or(RemuxEngine::Ffmpeg);
            let done = completed.fetch_add(1, Ordering::Relaxed) + 1;
            if let Some(cb) = on_progress {
                cb(
                    done,
                    total,
                    RemuxProgress {
                        file_name: plan.file_name.clone(),
                        fraction: 0.0,
                        stage: ts!("Cancelado", "Cancelled").to_string(),
                    },
                );
            }
            return RemuxOutcome {
                source_path: plan.source_path.clone(),
                engine,
                command_preview: String::new(),
                succeeded: false,
                skipped: false,
                cancelled: true,
                backup_path: None,
                log: String::new(),
                error: Some(
                    ts!(
                        "Operación cancelada por el usuario (archivo original intacto).",
                        "Cancelled by the user (original file untouched)."
                    )
                    .to_string(),
                ),
            };
        }

        let per_plan_cb = |progress: RemuxProgress| {
            if let Some(cb) = on_progress {
                cb(idx + 1, total, progress);
            }
        };
        let progress_ref: Option<&(dyn Fn(RemuxProgress) + Send + Sync)> = if on_progress.is_some()
        {
            Some(&per_plan_cb)
        } else {
            None
        };

        let outcome = execute_plan(plan, tools, options, None, cancel, progress_ref);
        let done = completed.fetch_add(1, Ordering::Relaxed) + 1;
        if let Some(cb) = on_progress {
            let (fraction, stage) = if outcome.cancelled {
                (0.0, ts!("Cancelado", "Cancelled").to_string())
            } else if outcome.skipped {
                (1.0, ts!("Sin cambios", "No changes").to_string())
            } else if outcome.succeeded {
                (1.0, ts!("Completado", "Done").to_string())
            } else {
                (0.0, "Error".to_string())
            };
            cb(
                done,
                total,
                RemuxProgress {
                    file_name: plan.file_name.clone(),
                    fraction,
                    stage,
                },
            );
        }
        outcome
    };

    let outcomes: Vec<RemuxOutcome> = match rayon::ThreadPoolBuilder::new()
        .num_threads(workers)
        .start_handler(crate::i18n::speak_as_caller())
        .build()
    {
        Ok(pool) => pool.install(|| plans.par_iter().enumerate().map(run_one).collect()),
        Err(_) => plans.iter().enumerate().map(run_one).collect(),
    };

    if let Some(db) = cache {
        for outcome in &outcomes {
            if outcome.succeeded && !outcome.skipped && !outcome.cancelled {
                let _ = db.invalidate(&outcome.source_path);
            }
        }
    }

    outcomes
}

fn validate_remuxed_output(
    temp_output: &Path,
    plan: &FilePlan,
    ffprobe: &ToolInfo,
) -> Result<(), String> {
    let meta = fs::metadata(temp_output).map_err(|e| {
        tr!(
            "el archivo temporal no existe: {e}",
            "the temporary file does not exist: {e}"
        )
    })?;
    if meta.len() == 0 {
        return Err(ts!(
            "el archivo temporal generado está vacío (0 bytes)",
            "the temporary file is empty (0 bytes)"
        )
        .to_string());
    }
    if plan.target_container.is_some() {
        let ffprobe = ffprobe.path.as_deref().unwrap_or(Path::new("ffprobe"));
        return validate_mp4_output(temp_output, meta.len(), plan, ffprobe);
    }
    let inspected = inspect_media_file(temp_output, ffprobe.available).map_err(|e| {
        tr!(
            "no se pudieron leer las cabeceras del archivo generado: {e}",
            "could not read the headers of the new file: {e}"
        )
    })?;
    validate_media_against_plan(&inspected, plan)
}

/// Check that the MP4 holds everything the plan keeps, by asking `ffprobe` the same
/// questions about the source and the result.
fn validate_mp4_output(
    temp_output: &Path,
    size_bytes: u64,
    plan: &FilePlan,
    ffprobe: &Path,
) -> Result<(), String> {
    let source = Probe::read(ffprobe, &plan.source_path)?;
    let output = Probe::read(ffprobe, temp_output)?;
    let is_mp4 = output.format()["format_name"]
        .as_str()
        .is_some_and(|names| names.split(',').any(|name| name == "mp4"))
        && tag(output.format(), "major_brand").is_some_and(|brand| brand.trim() != "qt");
    if !is_mp4 {
        return Err(ts!("el resultado no es un MP4", "the result is not an MP4").to_string());
    }

    // The native parser does not count chapters and takes their track for a subtitle.
    let mut inspected = crate::parser::probe_with_ffprobe(temp_output, size_bytes, 0)?;
    inspected.chapter_count = Some(output.chapters().len() as u32);
    inspected.attachment_count = Some(output.attachment_count() as u32);
    validate_media_against_plan(&inspected, plan)?;

    let lost = |what: &str, expected: &str, actual: &str| {
        tr!(
            "el MP4 no conserva {what} (esperado {expected}, encontrado {actual})",
            "the MP4 does not keep {what} (expected {expected}, found {actual})"
        )
    };
    // Values the source does not tell are not compared.
    let same = |from: &Value, to: &Value, spec: &str, fields: &[&str]| {
        for field in fields {
            let text = |v: &Value| match &v[*field] {
                Value::Null => String::new(),
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let (expected, actual) = (text(from), text(to));
            let unknown = matches!(expected.as_str(), "" | "unknown" | "0:1");
            if !unknown && expected != actual {
                return Err(lost(&format!("{field} ({spec})"), &expected, &actual));
            }
        }
        Ok(())
    };

    let in_video = source.streams("video");
    let out_video = output.streams("video");
    let kept_audio = plan.kept_audio_ordered();
    let kept_subs = plan.kept_subtitles_ordered();
    let kinds = [
        ("v", in_video, &out_video, plan.video_ops.iter().collect()),
        (
            "a",
            source.streams("audio"),
            &output.streams("audio"),
            kept_audio,
        ),
        (
            "s",
            source.streams("subtitle"),
            &output.streams("subtitle"),
            kept_subs,
        ),
    ];
    for (kind, from_streams, to_streams, tracks) in kinds {
        for (index, track) in tracks.into_iter().enumerate() {
            let spec = format!("{kind}:{index}");
            let (Some(from), Some(to)) = (
                from_streams.get(track.orig_stream_index as usize),
                to_streams.get(index),
            ) else {
                return Err(lost(&spec, "1", "0"));
            };
            match kind {
                "v" => {
                    let fields = [
                        "codec_name",
                        "width",
                        "height",
                        "pix_fmt",
                        "bits_per_raw_sample",
                        "sample_aspect_ratio",
                        // HDR
                        "color_transfer",
                        "color_primaries",
                        "color_space",
                    ];
                    same(from, to, &spec, &fields)?;
                    if from["color_range"] == "pc" {
                        same(from, to, &spec, &["color_range"])?;
                    }
                    let kept = side_data(to);
                    if let Some(gone) = side_data(from)
                        .into_iter()
                        .find(|k| *k != "CPB properties" && !kept.contains(k))
                    {
                        return Err(lost(&spec, gone, "-"));
                    }
                    if track.codec == "hevc" && to["codec_tag_string"] != "hvc1" {
                        return Err(lost(&spec, "hvc1", &to["codec_tag_string"].to_string()));
                    }
                }
                "a" => same(from, to, &spec, &["codec_name", "channels", "sample_rate"])?,
                _ => {}
            }
            for (wanted, name) in [
                (track.commentary, "comment"),
                (track.hearing_impaired, "hearing_impaired"),
                (track.visual_impaired, "visual_impaired"),
                (track.dub, "dub"),
            ] {
                if wanted && !has_disposition(to, name) {
                    return Err(lost(&spec, name, "-"));
                }
            }
        }
    }

    for (spec, title) in expected_titles(plan) {
        let (kind, index) = spec.split_once(':').unwrap_or_default();
        let kind = match kind {
            "v" => "video",
            "a" => "audio",
            _ => "subtitle",
        };
        let streams = output.streams(kind);
        let stream = index.parse().ok().and_then(|i: usize| streams.get(i));
        // ffmpeg writes the title as `name`; other versions read it back as `title`.
        let found = ["title", "name", "handler_name"]
            .iter()
            .any(|key| stream.is_some_and(|s| tag(s, key) == Some(title)));
        if !found {
            return Err(lost(&spec, title, "-"));
        }
    }

    // The first chapter of an MP4 always starts at zero.
    let pairs = source.chapters().into_iter().zip(output.chapters());
    for (index, ((start, title), (new_start, new_title))) in pairs.enumerate() {
        if title != new_title || (index > 0 && (start - new_start).abs() > 0.1) {
            let show = |start: f64, title: &str| format!("{start:.3} {title}");
            return Err(lost(
                &tr!("el capítulo {}", "chapter {}", index + 1),
                &show(start, title),
                &show(new_start, new_title),
            ));
        }
    }
    for name in MP4_TAGS {
        let expected = tag(source.format(), name).map(str::trim);
        let actual = tag(output.format(), name).map(str::trim);
        if expected.is_some_and(|text| !text.is_empty()) && expected != actual {
            return Err(lost(
                name,
                expected.unwrap_or_default(),
                actual.unwrap_or("-"),
            ));
        }
    }
    Ok(())
}

fn validate_media_against_plan(
    inspected: &crate::model::MediaFile,
    plan: &FilePlan,
) -> Result<(), String> {
    let expected_audio = plan.kept_audio_ordered();
    let expected_subs = plan.kept_subtitles_ordered();

    if inspected.video_tracks.len() != plan.video_ops.len() {
        return Err(tr!(
            "recuento de pistas de vídeo inesperado (esperadas {}, encontradas {})",
            "unexpected video track count (expected {}, found {})",
            plan.video_ops.len(),
            inspected.video_tracks.len()
        ));
    }
    let expected_audio_count = expected_audio.len() + plan.audio_to_add.len();
    if inspected.audio_tracks.len() != expected_audio_count {
        return Err(tr!(
            "recuento de pistas de audio inesperado (esperadas {expected_audio_count}, encontradas {})",
            "unexpected audio track count (expected {expected_audio_count}, found {})",
            inspected.audio_tracks.len()
        ));
    }
    let expected_sub_count = expected_subs.len() + plan.external_subs_to_add.len();
    if inspected.subtitle_tracks.len() != expected_sub_count {
        return Err(tr!(
            "recuento de subtítulos inesperado (esperados {expected_sub_count}, encontrados {})",
            "unexpected subtitle count (expected {expected_sub_count}, found {})",
            inspected.subtitle_tracks.len()
        ));
    }

    let is_mp4_family = is_mp4_family(plan.output_container());
    // ffmpeg marks the first MP4 track of a kind when none is the default, because a
    // player needs one to start with. That mark is expected, not a mistake.
    let expected_default = |pos: usize, wanted: bool, any_wanted: bool, actual: bool| {
        if is_mp4_family && pos == 0 && !any_wanted {
            actual
        } else {
            wanted
        }
    };
    let any_video = plan.video_ops.iter().any(|t| t.new_default);
    let any_audio =
        expected_audio.iter().any(|t| t.new_default) || plan.audio_to_add.iter().any(|t| t.default);
    let any_sub = expected_subs.iter().any(|t| t.new_default)
        || plan.external_subs_to_add.iter().any(|t| t.default);

    for (pos, (actual, expected)) in inspected
        .video_tracks
        .iter()
        .zip(plan.video_ops.iter())
        .enumerate()
    {
        validate_track_fields(
            ts!("vídeo", "video"),
            pos,
            &actual.codec,
            &expected.codec,
            &actual.language,
            &expected.new_language,
            actual.flags.default,
            expected_default(pos, expected.new_default, any_video, actual.flags.default),
            actual.flags.forced,
            expected.new_forced,
        )?;
    }

    for (pos, (actual, expected)) in inspected
        .audio_tracks
        .iter()
        .zip(expected_audio.iter())
        .enumerate()
    {
        validate_track_fields(
            "audio",
            pos,
            &actual.codec,
            &expected.codec,
            &actual.language,
            &expected.new_language,
            actual.flags.default,
            expected_default(pos, expected.new_default, any_audio, actual.flags.default),
            actual.flags.forced,
            expected.new_forced,
        )?;
    }

    let audio_add_offset = expected_audio.len();
    for (i, conv) in plan.audio_to_add.iter().enumerate() {
        let pos = audio_add_offset + i;
        let Some(actual) = inspected.audio_tracks.get(pos) else {
            return Err(tr!(
                "falta la pista de audio añadida en la posición {pos}",
                "added audio track missing at position {pos}"
            ));
        };
        validate_track_fields(
            "audio",
            pos,
            &actual.codec,
            conv.target.as_str(),
            &actual.language,
            &conv.language,
            actual.flags.default,
            expected_default(pos, conv.default, any_audio, actual.flags.default),
            actual.flags.forced,
            false,
        )?;
        if actual.channels != Some(conv.channels) {
            let found = actual
                .channels
                .map(|c| c.to_string())
                .unwrap_or_else(|| ts!("desconocidos", "unknown").to_string());
            return Err(tr!(
                "audio #{pos}: canales inesperados (esperados {}, encontrados {found})",
                "audio #{pos}: unexpected channels (expected {}, found {found})",
                conv.channels
            ));
        }
    }

    let force_mov_text =
        is_mp4_family && (plan.target_container.is_some() || !plan.external_subs_to_add.is_empty());
    for (pos, (actual, expected)) in inspected
        .subtitle_tracks
        .iter()
        .zip(expected_subs.iter())
        .enumerate()
    {
        let expected_codec = if force_mov_text {
            "mov_text"
        } else {
            expected.codec.as_str()
        };
        validate_track_fields(
            ts!("subtítulo", "subtitle"),
            pos,
            &actual.codec,
            expected_codec,
            &actual.language,
            &expected.new_language,
            actual.flags.default,
            expected_default(pos, expected.new_default, any_sub, actual.flags.default),
            actual.flags.forced,
            expected.new_forced,
        )?;
    }
    let ext_offset = expected_subs.len();
    for (i, external) in plan.external_subs_to_add.iter().enumerate() {
        let pos = ext_offset + i;
        let Some(actual) = inspected.subtitle_tracks.get(pos) else {
            return Err(tr!(
                "falta el subtítulo externo en la posición {pos}",
                "external subtitle missing at position {pos}"
            ));
        };
        let expected_codec = if force_mov_text {
            "mov_text".to_string()
        } else {
            expected_external_subtitle_codec(&external.format)
        };
        validate_track_fields(
            ts!("subtítulo", "subtitle"),
            pos,
            &actual.codec,
            &expected_codec,
            &actual.language,
            &external.language,
            actual.flags.default,
            expected_default(pos, external.default, any_sub, actual.flags.default),
            actual.flags.forced,
            external.forced,
        )?;
    }

    if let Some(expected_chapters) = plan.chapter_count {
        let actual = inspected.chapter_count.ok_or_else(|| {
            ts!(
                "no se pudo verificar el recuento de capítulos del archivo generado",
                "could not verify the chapter count of the new file"
            )
            .to_string()
        })?;
        if actual != expected_chapters {
            return Err(tr!(
                "recuento de capítulos inesperado (esperados {expected_chapters}, encontrados {actual})",
                "unexpected chapter count (expected {expected_chapters}, found {actual})"
            ));
        }
    }
    if let Some(expected_attachments) = plan.attachment_count {
        let actual = inspected
            .attachment_count
            .unwrap_or(inspected.attachments.len() as u32);
        if actual != expected_attachments {
            return Err(tr!(
                "recuento de adjuntos inesperado (esperados {expected_attachments}, encontrados {actual})",
                "unexpected attachment count (expected {expected_attachments}, found {actual})"
            ));
        }
    }
    if let Some(expected_duration) = plan.duration_ms {
        let actual = inspected.duration_ms.ok_or_else(|| {
            ts!(
                "no se pudo verificar la duración del archivo generado",
                "could not verify the duration of the new file"
            )
            .to_string()
        })?;
        let tolerance = (expected_duration / 100).clamp(250, 5_000);
        if actual.abs_diff(expected_duration) > tolerance {
            return Err(tr!(
                "duración inesperada (esperada {expected_duration} ms, encontrada {actual} ms)",
                "unexpected duration (expected {expected_duration} ms, found {actual} ms)"
            ));
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn validate_track_fields(
    kind: &str,
    pos: usize,
    actual_codec: &str,
    expected_codec: &str,
    actual_language: &str,
    expected_language: &str,
    actual_default: bool,
    expected_default: bool,
    actual_forced: bool,
    expected_forced: bool,
) -> Result<(), String> {
    if !same_codec(actual_codec, expected_codec) {
        return Err(tr!(
            "{kind} #{pos}: códec inesperado (esperado {expected_codec}, encontrado {actual_codec})",
            "{kind} #{pos}: unexpected codec (expected {expected_codec}, found {actual_codec})"
        ));
    }
    if !actual_language.eq_ignore_ascii_case(expected_language) {
        return Err(tr!(
            "{kind} #{pos}: idioma inesperado (esperado {expected_language}, encontrado {actual_language})",
            "{kind} #{pos}: unexpected language (expected {expected_language}, found {actual_language})"
        ));
    }
    if actual_default != expected_default {
        return Err(tr!(
            "{kind} #{pos}: flag default inesperado (esperado {expected_default}, encontrado {actual_default})",
            "{kind} #{pos}: unexpected default flag (expected {expected_default}, found {actual_default})"
        ));
    }
    if actual_forced != expected_forced {
        return Err(tr!(
            "{kind} #{pos}: flag forced inesperado (esperado {expected_forced}, encontrado {actual_forced})",
            "{kind} #{pos}: unexpected forced flag (expected {expected_forced}, found {actual_forced})"
        ));
    }
    Ok(())
}

/// Tools write the same script subtitles as `ass` or `ssa` depending on their version.
fn same_codec(actual: &str, expected: &str) -> bool {
    let is_script = |codec: &str| ["ass", "ssa"].iter().any(|c| codec.eq_ignore_ascii_case(c));
    actual.eq_ignore_ascii_case(expected) || (is_script(actual) && is_script(expected))
}

fn expected_external_subtitle_codec(format: &str) -> String {
    match format.to_ascii_lowercase().as_str() {
        "srt" | "subrip" => "subrip".to_string(),
        "ass" | "ssa" => "ass".to_string(),
        "vtt" | "webvtt" => "webvtt".to_string(),
        "mov_text" => "mov_text".to_string(),
        other => other.to_string(),
    }
}

/// Restore a `.bak` backup created by `execute_plan` back over `original`.
pub fn rollback_backup(original: &Path, backup: &Path) -> Result<(), String> {
    crate::fsutil::rollback_backup(original, backup)
}

/// A backup made by muxdesk: `name.ext.bak` with its `.rollback-meta` fingerprint.
/// `original` is the name it goes back to, also when an MP4 has taken its place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupEntry {
    pub original: PathBuf,
    pub backup: PathBuf,
    pub meta_path: PathBuf,
    pub size_bytes: u64,
}

/// Orders the backups of one file from oldest to newest.
type BackupAge = ((u64, u32), u32);

/// Recognizes `name.ext.bak[.N].rollback-meta` with its backup present. A `.bak`
/// without fingerprint belongs to someone else and is never listed.
fn managed_backup(meta_path: &Path) -> Option<(BackupAge, BackupEntry)> {
    if meta_path.extension()? != "rollback-meta" {
        return None;
    }
    let backup = meta_path.with_extension("");
    let (original, number) = crate::fsutil::split_backup_path(&backup)?;
    let meta = fs::metadata(&backup).ok().filter(|m| m.is_file())?;
    let age = (crate::fsutil::replaced_at(&backup), number);
    let entry = BackupEntry {
        original,
        backup,
        meta_path: meta_path.to_path_buf(),
        size_bytes: meta.len(),
    };
    Some((age, entry))
}

/// Backups under a folder, or those of a single file. `target` may also be one
/// `.bak` file, which then is the only result.
fn list_backups(target: &Path, recursive: bool) -> Vec<(BackupAge, BackupEntry)> {
    let markers = |folder: &Path, depth: usize| {
        WalkDir::new(folder)
            .max_depth(depth)
            .follow_links(false)
            .into_iter()
            .flatten()
            .filter(|entry| entry.file_type().is_file())
    };
    let mut found: Vec<_> = if target.is_dir() {
        markers(target, if recursive { usize::MAX } else { 1 })
            .filter_map(|entry| managed_backup(entry.path()))
            .collect()
    } else {
        let folder = target
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        markers(folder, 1)
            .filter_map(|entry| managed_backup(&target.with_file_name(entry.file_name())))
            .filter(|(_, entry)| {
                entry.original == target
                    || entry.backup == target
                    || converted_output(&entry.backup).is_some_and(|mp4| mp4 == target)
            })
            .collect()
    };
    found.sort_by(|(age_a, a), (age_b, b)| (&a.original, age_a).cmp(&(&b.original, age_b)));
    found
}

/// The newest muxdesk backup of every file under `target`, which is the only one
/// that can be put back safely. `target` is a folder, a video or a `.bak` file.
pub fn find_backups(target: &Path, recursive: bool) -> Vec<BackupEntry> {
    // Sorted from oldest to newest, so the last one of each file stays.
    let newest: BTreeMap<_, _> = list_backups(target, recursive)
        .into_iter()
        .map(|(age, entry)| (entry.original.clone(), (age, entry)))
        .collect();
    // movie.mkv became movie.mp4, which was changed later: that change is undone first.
    let is_covered = |age: &BackupAge, entry: &BackupEntry| {
        converted_output(&entry.backup)
            .and_then(|mp4| newest.get(&mp4))
            .is_some_and(|(newer, _)| newer > age)
    };
    newest
        .values()
        .filter(|(age, entry)| !is_covered(age, entry))
        .map(|(_, entry)| entry.clone())
        .collect()
}

/// Every muxdesk backup under `target`, older numbered ones included.
pub fn find_all_backups(target: &Path, recursive: bool) -> Vec<BackupEntry> {
    list_backups(target, recursive)
        .into_iter()
        .map(|(_, entry)| entry)
        .collect()
}

/// Delete a backup and its fingerprint for good and return the freed bytes.
///
/// Refuses anything muxdesk did not create, and the last copy of a video whose
/// original is gone.
pub fn prune_backup(entry: &BackupEntry) -> Result<u64, String> {
    let shown = entry.backup.display();
    let is_ours = entry.meta_path == crate::fsutil::replacement_marker_path(&entry.backup)
        && entry.meta_path.is_file();
    if !is_ours {
        return Err(tr!(
            "{shown} no es una copia de muxdesk (falta su .rollback-meta); no se borra",
            "{shown} is not a muxdesk backup (its .rollback-meta is missing); not deleted"
        ));
    }
    let has_replacement = match converted_output(&entry.backup) {
        Some(mp4) => mp4.exists(),
        // An older backup of a video that moved to MP4 later has no file with its name.
        None => {
            entry.original.exists()
                || list_backups(&entry.original, false)
                    .iter()
                    .filter_map(|(_, other)| converted_output(&other.backup))
                    .any(|mp4| mp4.exists())
        }
    };
    if !has_replacement {
        return Err(tr!(
            "{shown} es la única copia que queda porque el original ya no existe; no se borra",
            "{shown} is the only copy left because the original is gone; not deleted"
        ));
    }
    let failed = |path: &Path, e: std::io::Error| {
        tr!(
            "no se pudo borrar {}: {e}",
            "could not delete {}: {e}",
            path.display()
        )
    };
    let freed = fs::metadata(&entry.backup)
        .map_err(|e| failed(&entry.backup, e))?
        .len();
    // The fingerprint goes last: without it a leftover backup could not be managed.
    fs::remove_file(&entry.backup).map_err(|e| failed(&entry.backup, e))?;
    fs::remove_file(&entry.meta_path).map_err(|e| failed(&entry.meta_path, e))?;
    Ok(freed)
}

fn shell_preview(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            if a.contains(' ') || a.contains('\'') || a.contains('"') {
                format!("{a:?}")
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_when_free_space_is_insufficient() {
        crate::i18n::set_lang(crate::i18n::Lang::Es);
        let dir = std::env::temp_dir();
        let err = ensure_sufficient_free_space(&dir, u64::MAX)
            .expect_err("impossible requirement must fail");
        assert!(
            err.to_ascii_lowercase().contains("espacio"),
            "expected clear free-space error, got: {err}"
        );
    }

    #[test]
    fn ass_and_ssa_are_the_same_codec() {
        assert!(same_codec("ass", "ssa") && same_codec("SSA", "ass"));
        assert!(same_codec("aac", "AAC") && !same_codec("ass", "subrip"));
    }

    #[test]
    fn temp_paths_never_repeat() {
        let source = Path::new("/media/Movie.mkv");
        let paths: std::collections::HashSet<_> = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        (0..500)
                            .map(|_| build_temp_path(source))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            workers
                .into_iter()
                .flat_map(|worker| worker.join().unwrap())
                .collect()
        });
        assert_eq!(paths.len(), 2000);
    }

    #[test]
    fn accepts_small_space_requirement() {
        let dir = std::env::temp_dir();
        ensure_sufficient_free_space(&dir, 1).expect("1 byte should be available");
    }
}
