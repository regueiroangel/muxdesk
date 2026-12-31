use crate::cache::MetadataCache;
use crate::model::ContainerKind;
use crate::parser::inspect_media_file;
use crate::rules::FilePlan;
use crate::tools::ToolAvailability;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;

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
        Err("Ni ffmpeg ni mkvmerge están instalados en el sistema (instala al menos uno para ejecutar remux).".to_string())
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
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    parent.join(format!(".{stem}.muxdesk.tmp.{pid}.{nanos}.{ext}"))
}

pub fn build_backup_path(source: &Path) -> PathBuf {
    let base = PathBuf::from(format!("{}.bak", source.display()));
    if !base.exists() {
        return base;
    }
    for n in 1..1000 {
        let candidate = PathBuf::from(format!("{}.bak.{n}", source.display()));
        if !candidate.exists() {
            return candidate;
        }
    }
    base
}

/// Build lossless `ffmpeg` arguments (`-c copy`) for a FilePlan.
pub fn build_ffmpeg_args(plan: &FilePlan, temp_output: &Path) -> Vec<String> {
    let mut args = vec![
        "-y".to_string(),
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "warning".to_string(),
        "-progress".to_string(),
        "pipe:1".to_string(),
        "-nostats".to_string(),
        "-i".to_string(),
        plan.source_path.to_string_lossy().into_owned(),
    ];

    for ext in &plan.external_subs_to_add {
        args.push("-i".to_string());
        args.push(ext.path.to_string_lossy().into_owned());
    }

    // Map video streams verbatim
    for v in &plan.video_ops {
        args.push("-map".to_string());
        args.push(format!("0:v:{}", v.orig_stream_index));
    }

    // Map kept audio streams in desired order
    let kept_audio = plan.kept_audio_ordered();
    for a in &kept_audio {
        args.push("-map".to_string());
        args.push(format!("0:a:{}", a.orig_stream_index));
    }

    // Map kept internal subtitles in desired order
    let kept_subs = plan.kept_subtitles_ordered();
    for s in &kept_subs {
        args.push("-map".to_string());
        args.push(format!("0:s:{}", s.orig_stream_index));
    }

    // Map newly attached external subtitles (input indices 1..=N)
    for (idx, _ext) in plan.external_subs_to_add.iter().enumerate() {
        args.push("-map".to_string());
        args.push(format!("{}:0", idx + 1));
    }

    // Keep fonts/attachments for MKV containers
    if plan.container == ContainerKind::Mkv {
        args.push("-map".to_string());
        args.push("0:t?".to_string());
    }

    // Stream-copy everything losslessly!
    args.push("-c".to_string());
    args.push("copy".to_string());

    // MP4/MOV/M4V containers require mov_text for text subtitles when attaching .srt/.ass
    let is_mp4_family = matches!(
        plan.container,
        ContainerKind::Mp4 | ContainerKind::M4v | ContainerKind::Mov
    );
    if is_mp4_family && !plan.external_subs_to_add.is_empty() {
        args.push("-c:s".to_string());
        args.push("mov_text".to_string());
    }

    // Apply audio metadata & dispositions on OUTPUT stream indices
    for (out_idx, a) in kept_audio.iter().enumerate() {
        args.push(format!("-metadata:s:a:{out_idx}"));
        args.push(format!("language={}", a.new_language));
        if let Some(title) = &a.new_title {
            args.push(format!("-metadata:s:a:{out_idx}"));
            args.push(format!("title={title}"));
        }
        args.push(format!("-disposition:a:{out_idx}"));
        args.push(ffmpeg_disposition(a.new_default, a.new_forced));
    }

    // Apply internal subtitle metadata & dispositions on OUTPUT stream indices
    for (out_idx, s) in kept_subs.iter().enumerate() {
        args.push(format!("-metadata:s:s:{out_idx}"));
        args.push(format!("language={}", s.new_language));
        if let Some(title) = &s.new_title {
            args.push(format!("-metadata:s:s:{out_idx}"));
            args.push(format!("title={title}"));
        }
        args.push(format!("-disposition:s:{out_idx}"));
        args.push(ffmpeg_disposition(s.new_default, s.new_forced));
    }

    // Apply external subtitle metadata & dispositions
    let ext_offset = kept_subs.len();
    for (i, ext) in plan.external_subs_to_add.iter().enumerate() {
        let out_idx = ext_offset + i;
        args.push(format!("-metadata:s:s:{out_idx}"));
        args.push(format!("language={}", ext.language));
        if let Some(title) = &ext.title {
            args.push(format!("-metadata:s:s:{out_idx}"));
            args.push(format!("title={title}"));
        }
        args.push(format!("-disposition:s:{out_idx}"));
        args.push(ffmpeg_disposition(ext.default, ext.forced));
    }

    if is_mp4_family {
        args.push("-movflags".to_string());
        args.push("+faststart".to_string());
    }

    args.push(temp_output.to_string_lossy().into_owned());
    args
}

fn ffmpeg_disposition(default: bool, forced: bool) -> String {
    match (default, forced) {
        (true, true) => "default+forced".to_string(),
        (true, false) => "default".to_string(),
        (false, true) => "forced".to_string(),
        (false, false) => "0".to_string(),
    }
}

/// Build lossless `mkvmerge` arguments for a FilePlan (MKV/WebM).
pub fn build_mkvmerge_args(plan: &FilePlan, temp_output: &Path) -> Vec<String> {
    let mut args = vec![
        "--gui-mode".to_string(),
        "-o".to_string(),
        temp_output.to_string_lossy().into_owned(),
    ];

    let kept_audio = plan.kept_audio_ordered();
    let kept_subs = plan.kept_subtitles_ordered();

    if kept_audio.is_empty() {
        args.push("--no-audio".to_string());
    } else {
        let ids: Vec<String> = kept_audio
            .iter()
            .map(|a| a.orig_track_index.to_string())
            .collect();
        args.push("--audio-tracks".to_string());
        args.push(ids.join(","));
    }

    if kept_subs.is_empty() {
        args.push("--no-subtitles".to_string());
    } else {
        let ids: Vec<String> = kept_subs
            .iter()
            .map(|s| s.orig_track_index.to_string())
            .collect();
        args.push("--subtitle-tracks".to_string());
        args.push(ids.join(","));
    }

    for a in &kept_audio {
        let tid = a.orig_track_index;
        args.push("--language".to_string());
        args.push(format!("{tid}:{}", a.new_language));
        if let Some(title) = &a.new_title {
            args.push("--track-name".to_string());
            args.push(format!("{tid}:{title}"));
        }
        args.push("--default-track-flag".to_string());
        args.push(format!(
            "{tid}:{}",
            if a.new_default { "yes" } else { "no" }
        ));
        args.push("--forced-display-flag".to_string());
        args.push(format!("{tid}:{}", if a.new_forced { "yes" } else { "no" }));
    }

    for s in &kept_subs {
        let tid = s.orig_track_index;
        args.push("--language".to_string());
        args.push(format!("{tid}:{}", s.new_language));
        if let Some(title) = &s.new_title {
            args.push("--track-name".to_string());
            args.push(format!("{tid}:{title}"));
        }
        args.push("--default-track-flag".to_string());
        args.push(format!(
            "{tid}:{}",
            if s.new_default { "yes" } else { "no" }
        ));
        args.push("--forced-display-flag".to_string());
        args.push(format!("{tid}:{}", if s.new_forced { "yes" } else { "no" }));
    }

    args.push(plan.source_path.to_string_lossy().into_owned());

    for ext in &plan.external_subs_to_add {
        args.push("--language".to_string());
        args.push(format!("0:{}", ext.language));
        if let Some(title) = &ext.title {
            args.push("--track-name".to_string());
            args.push(format!("0:{title}"));
        }
        args.push("--default-track-flag".to_string());
        args.push(format!("0:{}", if ext.default { "yes" } else { "no" }));
        args.push("--forced-display-flag".to_string());
        args.push(format!("0:{}", if ext.forced { "yes" } else { "no" }));
        args.push(ext.path.to_string_lossy().into_owned());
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
        args.push("--track-order".to_string());
        args.push(order_spec.join(","));
    }

    args
}

/// Execute a single FilePlan safely:
/// 1. Writes to a temporary file on the SAME filesystem.
/// 2. Streams real progress & checks cancellation continuously.
/// 3. Validates the output file exists, is non-empty, and parses with valid expected tracks.
/// 4. Atomically replaces the original (preserving `.bak` if `keep_backup` is true).
/// 5. Never destroys the original if anything fails or is cancelled.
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
            log: "Sin cambios necesarios.".to_string(),
            error: None,
        };
    }

    let temp_output = build_temp_path(&plan.source_path);
    let (bin_path, args) = match engine {
        RemuxEngine::Mkvmerge => (
            tools
                .mkvmerge
                .path
                .clone()
                .unwrap_or_else(|| PathBuf::from("mkvmerge")),
            build_mkvmerge_args(plan, &temp_output),
        ),
        RemuxEngine::Ffmpeg => (
            tools
                .ffmpeg
                .path
                .clone()
                .unwrap_or_else(|| PathBuf::from("ffmpeg")),
            build_ffmpeg_args(plan, &temp_output),
        ),
    };

    let command_preview = format!("{} {}", bin_path.display(), shell_preview(&args));

    if options.dry_run {
        return RemuxOutcome {
            source_path: plan.source_path.clone(),
            engine,
            command_preview,
            succeeded: true,
            skipped: true,
            cancelled: false,
            backup_path: None,
            log: "DRY-RUN: comando no ejecutado.".to_string(),
            error: None,
        };
    }

    if let Some(cb) = on_progress {
        cb(RemuxProgress {
            file_name: plan.file_name.clone(),
            fraction: 0.0,
            stage: format!("Remux ({})...", engine.as_str()),
        });
    }

    let mut child = match Command::new(&bin_path)
        .args(&args)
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
                error: Some(format!("No se pudo lanzar {}: {e}", bin_path.display())),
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

    let mut stdout_log = String::new();
    let mut cancelled = false;

    if let Some(out_stream) = stdout {
        let reader = BufReader::new(out_stream);
        let duration_us = plan
            .duration_ms
            .map(|ms| ms.saturating_mul(1000))
            .unwrap_or(0);
        for line in reader.lines().map_while(Result::ok) {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                cancelled = true;
                let _ = child.kill();
                break;
            }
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
                                    stage: format!("Remux {}%", (frac * 100.0).round() as u32),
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
                        stdout_log.push_str(&line);
                        stdout_log.push('\n');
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
                        stdout_log.push_str(&line);
                        stdout_log.push('\n');
                    }
                }
            }
        }
    }

    let status = child.wait();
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
                "Operación cancelada por el usuario (archivo original intacto).".to_string(),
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
            error: Some(format!(
                "{} falló (exit={:?}); archivo original intacto. {}",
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
            stage: "Validando pistas del archivo generado...".to_string(),
        });
    }

    if let Err(validation_err) =
        validate_remuxed_output(&temp_output, plan, tools.ffprobe.available)
    {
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
            error: Some(format!(
                "Validación fallida (original intacto): {validation_err}"
            )),
        };
    }

    // Safe atomic replacement on the same filesystem
    let backup_path = match safe_replace_file(&plan.source_path, &temp_output, options.keep_backup)
    {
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
                error: Some(format!("Error al reemplazar archivo: {replace_err}")),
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
            stage: "Completado".to_string(),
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
                        stage: "Cancelado".to_string(),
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
                    "Operación cancelada por el usuario (archivo original intacto).".to_string(),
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
                (0.0, "Cancelado".to_string())
            } else if outcome.skipped {
                (1.0, "Sin cambios".to_string())
            } else if outcome.succeeded {
                (1.0, "Completado".to_string())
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

    let outcomes: Vec<RemuxOutcome> =
        match rayon::ThreadPoolBuilder::new().num_threads(workers).build() {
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
    allow_ffprobe_fallback: bool,
) -> Result<(), String> {
    let meta =
        fs::metadata(temp_output).map_err(|e| format!("el archivo temporal no existe: {e}"))?;
    if meta.len() == 0 {
        return Err("el archivo temporal generado está vacío (0 bytes)".to_string());
    }
    let inspected = inspect_media_file(temp_output, allow_ffprobe_fallback)
        .map_err(|e| format!("no se pudieron leer las cabeceras del archivo generado: {e}"))?;

    let expected_video = plan.video_ops.len();
    let expected_audio = plan.kept_audio_ordered().len();
    let expected_subs = plan.kept_subtitles_ordered().len() + plan.external_subs_to_add.len();

    if expected_video > 0 && inspected.video_tracks.len() < expected_video {
        return Err(format!(
            "faltan pistas de vídeo (esperadas {expected_video}, encontradas {})",
            inspected.video_tracks.len()
        ));
    }
    if expected_audio > 0 && inspected.audio_tracks.len() != expected_audio {
        return Err(format!(
            "recuento de pistas de audio inesperado (esperadas {expected_audio}, encontradas {})",
            inspected.audio_tracks.len()
        ));
    }
    if inspected.subtitle_tracks.len() != expected_subs {
        return Err(format!(
            "recuento de subtítulos inesperado (esperados {expected_subs}, encontrados {})",
            inspected.subtitle_tracks.len()
        ));
    }

    Ok(())
}

fn safe_replace_file(
    original: &Path,
    temp_output: &Path,
    keep_backup: bool,
) -> Result<Option<PathBuf>, String> {
    let backup = build_backup_path(original);
    fs::rename(original, &backup).map_err(|e| {
        format!(
            "no se pudo mover el original a backup {}: {e}",
            backup.display()
        )
    })?;

    if let Err(e) = fs::rename(temp_output, original) {
        // Restore original immediately on rename failure!
        let _ = fs::rename(&backup, original);
        return Err(format!("no se pudo instalar el archivo nuevo: {e}"));
    }

    if keep_backup {
        Ok(Some(backup))
    } else {
        let _ = fs::remove_file(&backup);
        Ok(None)
    }
}

/// Restore a `.bak` backup created by `execute_plan` back over `original`.
pub fn rollback_backup(original: &Path, backup: &Path) -> Result<(), String> {
    if !backup.exists() {
        return Err(format!(
            "no existe copia de seguridad en {}",
            backup.display()
        ));
    }
    let discarded = build_temp_path(original);
    if original.exists() {
        fs::rename(original, &discarded)
            .map_err(|e| format!("no se pudo apartar el archivo actual: {e}"))?;
    }
    if let Err(e) = fs::rename(backup, original) {
        if discarded.exists() {
            let _ = fs::rename(&discarded, original);
        }
        return Err(format!("no se pudo restaurar el backup: {e}"));
    }
    if discarded.exists() {
        let _ = fs::remove_file(&discarded);
    }
    Ok(())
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
