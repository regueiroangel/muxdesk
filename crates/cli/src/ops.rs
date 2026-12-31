//! What the commands do, shared by the terminal output, `--json` and the MCP
//! server. Nothing here prints: under MCP, stdout belongs to the protocol.

use muxdesk_core::{
    AutoAlignProposal, BackupEntry, BatchRule, ClipOutcome, CompatCounts, CompatStatus,
    DirectPlayProfile, DirectPlayReport, FilePlan, FixOptions, FixProposal, JellyfinConfig,
    MediaFile, MetadataCache, PathMapping, PlaybackSession, RemuxOptions, RemuxOutcome,
    ScanOptions, ScanResult, SubtitleCue, SubtitleDocument, SyncResult, ToolAvailability,
    WaveformData, active_sessions, builtin_profiles, cues_near, evaluate_directplay,
    execute_batch_plans, extract_internal_subtitle, extract_waveform, find_profile,
    inspect_media_file, load_cached_waveform, load_profile_from_file, map_server_path,
    parse_subtitle_file, plan_file, propose_auto_align, propose_fix, prune_backup, rollback_backup,
    save_cached_waveform, scan_path, shift_internal_subtitle_lossless, shift_subtitle_file,
    trigger_library_refresh,
};
use muxdesk_core::{tr, ts};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub fn ensure_path_exists(path: &Path) -> Result<(), String> {
    if path.exists() {
        return Ok(());
    }
    Err(tr!(
        "la ruta no existe: {}",
        "path does not exist: {}",
        path.display()
    ))
}

/// Scan a folder or a single file. Unreadable files inside a folder are listed in
/// the result; a single file that cannot be read is an error.
pub fn scan(
    path: &Path,
    recursive: bool,
    use_cache: bool,
    threads: Option<usize>,
    cache: Option<&MetadataCache>,
) -> Result<ScanResult, String> {
    ensure_path_exists(path)?;
    let options = ScanOptions {
        recursive,
        use_cache,
        allow_ffprobe_fallback: muxdesk_core::tools::find_in_path("ffprobe").is_some(),
        max_threads: threads,
    };
    let result = scan_path(path, &options, cache, None, None);
    match result.errors.first() {
        Some((_, err)) if !path.is_dir() => Err(format!("{}: {err}", path.display())),
        _ => Ok(result),
    }
}

pub fn errors_json(errors: &[(PathBuf, String)]) -> Vec<Value> {
    errors
        .iter()
        .map(|(path, err)| json!({"path": path.display().to_string(), "error": err}))
        .collect()
}

/// JSON is UTF-8 and file names may not be. Without this, one odd name would make
/// the whole library impossible to print. Only for output, never before opening it.
pub trait Printable {
    fn make_printable(&mut self);
}

impl Printable for PathBuf {
    fn make_printable(&mut self) {
        if self.to_str().is_none() {
            *self = PathBuf::from(self.to_string_lossy().into_owned());
        }
    }
}

impl Printable for MediaFile {
    fn make_printable(&mut self) {
        self.path.make_printable();
        for sub in &mut self.external_subtitles {
            sub.path.make_printable();
        }
    }
}

impl Printable for FilePlan {
    fn make_printable(&mut self) {
        self.source_path.make_printable();
        for sub in &mut self.external_subs_to_add {
            sub.path.make_printable();
        }
    }
}

impl Printable for FixProposal {
    fn make_printable(&mut self) {
        if let Some(plan) = &mut self.plan {
            plan.make_printable();
        }
    }
}

impl Printable for RemuxOutcome {
    fn make_printable(&mut self) {
        self.source_path.make_printable();
        if let Some(backup) = &mut self.backup_path {
            backup.make_printable();
        }
    }
}

pub fn printable<T: Printable>(mut items: Vec<T>) -> Vec<T> {
    items.iter_mut().for_each(T::make_printable);
    items
}

pub fn tools_json() -> Result<Value, String> {
    let tools = ToolAvailability::detect();
    let mut value = serde_json::to_value(&tools).map_err(|e| e.to_string())?;
    value["missing"] = json!(tools.missing_tools());
    Ok(value)
}

pub fn resolve_profile(profile_arg: &str) -> Result<DirectPlayProfile, String> {
    let as_path = Path::new(profile_arg);
    if as_path.is_file() {
        return load_profile_from_file(as_path);
    }
    let builtins = builtin_profiles();
    find_profile(&builtins, profile_arg).ok_or_else(|| {
        let valid: Vec<_> = builtins.iter().map(|p| p.id.as_str()).collect();
        tr!(
            "Perfil '{}' no encontrado. Disponibles: {} (o ruta a .toml/.json)",
            "Profile '{}' not found. Available: {} (or a path to a .toml/.json)",
            profile_arg,
            valid.join(", ")
        )
    })
}

pub struct Check {
    pub profile: DirectPlayProfile,
    pub scan: ScanResult,
    pub reports: Vec<DirectPlayReport>,
    /// Over every file, whatever is shown afterwards.
    pub counts: CompatCounts,
}

pub fn check(path: &Path, profile: &str, recursive: bool) -> Result<Check, String> {
    ensure_path_exists(path)?;
    let profile = resolve_profile(profile)?;
    let cache = MetadataCache::open_default().ok();
    let scan = scan(path, recursive, true, None, cache.as_ref())?;
    let reports: Vec<_> = scan
        .files
        .iter()
        .map(|f| evaluate_directplay(f, &profile))
        .collect();
    Ok(Check {
        counts: CompatCounts::tally(&reports),
        profile,
        scan,
        reports,
    })
}

impl Check {
    /// Files whose status is in `only`, or all of them when it is empty.
    pub fn matching(&self, only: &[CompatStatus]) -> Vec<(&MediaFile, &DirectPlayReport)> {
        self.scan
            .files
            .iter()
            .zip(&self.reports)
            .filter(|(_, report)| only.is_empty() || only.contains(&report.status))
            .collect()
    }

    pub fn summary_json(&self) -> Value {
        json!({
            "profile": {"id": self.profile.id, "name": self.profile.name},
            "total": self.counts.total,
            "counts": self.counts,
            "elapsed_ms": self.scan.elapsed_ms as u64,
            "errors": errors_json(&self.scan.errors),
        })
    }
}

pub fn report_json((file, report): &(&MediaFile, &DirectPlayReport)) -> Value {
    json!({
        "path": file.path.display().to_string(),
        "file_name": file.file_name,
        "report": report,
    })
}

pub fn fix_item_json(item: &FixItem) -> Value {
    let mut proposal = item.proposal.clone();
    proposal.make_printable();
    let output_path = proposal
        .plan
        .as_ref()
        .map(|plan| plan.output_path().display().to_string());
    json!({
        "path": item.path.display().to_string(),
        "file_name": item.file_name,
        "before": proposal.before,
        "after": proposal.after,
        "plan": proposal.plan,
        "output_path": output_path,
        "steps": proposal.steps,
        "limits": proposal.limits,
    })
}

pub fn fix_items_json(items: &[FixItem]) -> Vec<Value> {
    items.iter().map(fix_item_json).collect()
}

/// A rule applied to a library: what would change, and the means to do it.
pub struct Batch {
    pub rule: BatchRule,
    pub plans: Vec<FilePlan>,
    pub errors: Vec<(PathBuf, String)>,
    tools: ToolAvailability,
    cache: Option<MetadataCache>,
}

pub fn plan_batch(path: &Path, recursive: bool, rule: BatchRule) -> Result<Batch, String> {
    let cache = MetadataCache::open_default().ok();
    let scan = scan(path, recursive, true, None, cache.as_ref())?;
    Ok(Batch {
        plans: scan.files.iter().map(|f| plan_file(f, &rule)).collect(),
        errors: scan.errors,
        tools: ToolAvailability::detect_fast(),
        rule,
        cache,
    })
}

impl Batch {
    pub fn changed(&self) -> Vec<FilePlan> {
        self.plans
            .iter()
            .filter(|p| p.has_changes)
            .cloned()
            .collect()
    }

    /// Remux `changed` in place, keeping backups when the rule says so.
    pub fn run(&self, changed: &[FilePlan], jobs: usize) -> Vec<RemuxOutcome> {
        execute_changed(
            changed,
            &self.tools,
            self.cache.as_ref(),
            self.rule.keep_backup,
            jobs,
        )
    }
}

fn execute_changed(
    changed: &[FilePlan],
    tools: &ToolAvailability,
    cache: Option<&MetadataCache>,
    keep_backup: bool,
    jobs: usize,
) -> Vec<RemuxOutcome> {
    let options = RemuxOptions {
        keep_backup,
        dry_run: false,
        force_engine: None,
    };
    execute_batch_plans(
        changed,
        tools,
        &options,
        cache,
        None,
        None,
        jobs.clamp(1, 4),
    )
}

/// One file with its verdict before, predicted after and optional plan.
pub struct FixItem {
    pub path: PathBuf,
    pub file_name: String,
    pub proposal: FixProposal,
}

/// A library checked against a profile, with a fix proposal per file.
pub struct FixBatch {
    pub profile: DirectPlayProfile,
    pub items: Vec<FixItem>,
    pub errors: Vec<(PathBuf, String)>,
    tools: ToolAvailability,
    cache: Option<MetadataCache>,
    keep_backup: bool,
}

pub fn plan_fix_batch(
    path: &Path,
    recursive: bool,
    profile_arg: &str,
    options: &FixOptions,
    keep_backup: bool,
) -> Result<FixBatch, String> {
    ensure_path_exists(path)?;
    let profile = resolve_profile(profile_arg)?;
    let cache = MetadataCache::open_default().ok();
    let scan = scan(path, recursive, true, None, cache.as_ref())?;
    let items = scan
        .files
        .iter()
        .map(|media| FixItem {
            path: media.path.clone(),
            file_name: media.file_name.clone(),
            proposal: propose_fix(media, &profile, options),
        })
        .collect();
    Ok(FixBatch {
        profile,
        items,
        errors: scan.errors,
        tools: ToolAvailability::detect_fast(),
        cache,
        keep_backup,
    })
}

impl FixBatch {
    pub fn changed(&self) -> Vec<FilePlan> {
        self.items
            .iter()
            .filter_map(|item| item.proposal.plan.as_ref())
            .filter(|plan| plan.has_changes)
            .cloned()
            .collect()
    }

    pub fn run(&self, changed: &[FilePlan], jobs: usize) -> Vec<RemuxOutcome> {
        execute_changed(
            changed,
            &self.tools,
            self.cache.as_ref(),
            self.keep_backup,
            jobs,
        )
    }
}

/// Point `cfg` at `url` and tell whether that is another server than the saved one.
/// The saved key is an administrator's and only for the saved server, so it is dropped.
pub fn use_server(cfg: &mut JellyfinConfig, url: String) -> bool {
    let saved = cfg.normalized_base_url();
    cfg.base_url = url;
    let other = cfg.normalized_base_url() != saved;
    if other {
        cfg.api_key.clear();
    }
    other
}

/// What happened with the library refresh asked for after a batch.
pub enum Refresh {
    NotRequested,
    /// No file changed, so there was nothing to tell the server.
    Skipped,
    Sent(Result<String, String>),
}

impl Refresh {
    pub fn after_batch(cfg: Option<JellyfinConfig>, succeeded: usize) -> Self {
        match cfg {
            None => Self::NotRequested,
            Some(_) if succeeded == 0 => Self::Skipped,
            Some(cfg) => Self::Sent(trigger_library_refresh(&cfg)),
        }
    }

    pub fn json(&self) -> Value {
        match self {
            Self::NotRequested => Value::Null,
            Self::Skipped => json!({"refreshed": false, "message": Self::skipped_text()}),
            Self::Sent(Ok(msg)) => json!({"refreshed": true, "message": msg}),
            Self::Sent(Err(err)) => json!({"refreshed": false, "error": err}),
        }
    }

    pub fn skipped_text() -> &'static str {
        ts!(
            "no se disparó el refresh porque no se aplicó ningún archivo.",
            "no refresh sent because no file was applied."
        )
    }
}

/// What muxdesk could say about the local copy of a Jellyfin session's file.
pub enum LocalCheck {
    Inspected {
        path: PathBuf,
        report: DirectPlayReport,
    },
    /// Not an error: Jellyfin may see paths from another machine or container.
    Missing {
        path: PathBuf,
    },
    NoPath,
    Error {
        path: PathBuf,
        error: String,
    },
}

pub struct SessionReport {
    pub session: PlaybackSession,
    pub local: LocalCheck,
}

pub struct SessionsReport {
    pub profile: DirectPlayProfile,
    pub sessions: Vec<SessionReport>,
}

pub fn jellyfin_sessions(
    cfg: &JellyfinConfig,
    profile_arg: &str,
    mappings: &[PathMapping],
) -> Result<SessionsReport, String> {
    let profile = resolve_profile(profile_arg)?;
    let sessions = active_sessions(cfg)?;
    let allow_ffprobe = muxdesk_core::tools::find_in_path("ffprobe").is_some();
    let sessions = sessions
        .into_iter()
        .map(|session| {
            let local = match session.server_path.as_deref() {
                None => LocalCheck::NoPath,
                Some(server_path) => {
                    let path = map_server_path(server_path, mappings)
                        .unwrap_or_else(|| PathBuf::from(server_path));
                    if !path.is_file() {
                        LocalCheck::Missing { path }
                    } else {
                        match inspect_media_file(&path, allow_ffprobe) {
                            Ok(media) => LocalCheck::Inspected {
                                report: evaluate_directplay(&media, &profile),
                                path,
                            },
                            Err(error) => LocalCheck::Error { path, error },
                        }
                    }
                }
            };
            SessionReport { session, local }
        })
        .collect();
    Ok(SessionsReport { profile, sessions })
}

impl SessionReport {
    pub fn json(&self) -> Value {
        let session = &self.session;
        let reasons: Vec<Value> = session
            .transcode_reasons
            .iter()
            .map(|reason| {
                json!({
                    "name": reason.name,
                    "explanation": reason.explanation(),
                })
            })
            .collect();
        let (local_path, local_state, muxdesk, error) = match &self.local {
            LocalCheck::Inspected { path, report } => (
                Some(path.display().to_string()),
                "inspected",
                Some(report),
                None,
            ),
            LocalCheck::Missing { path } => {
                (Some(path.display().to_string()), "missing", None, None)
            }
            LocalCheck::NoPath => (None, "no_path", None, None),
            LocalCheck::Error { path, error } => (
                Some(path.display().to_string()),
                "error",
                None,
                Some(error.as_str()),
            ),
        };
        json!({
            "client": session.client,
            "device_name": session.device_name,
            "item_name": session.item_name,
            "series_name": session.series_name,
            "server_path": session.server_path,
            "play_method": session.play_method,
            "transcode_reasons": reasons,
            "video_direct": session.video_direct,
            "audio_direct": session.audio_direct,
            "target_container": session.target_container,
            "target_video_codec": session.target_video_codec,
            "target_audio_codec": session.target_audio_codec,
            "target_bitrate": session.target_bitrate,
            "local_path": local_path,
            "local_state": local_state,
            "muxdesk": muxdesk,
            "error": error,
        })
    }
}

impl SessionsReport {
    pub fn json(&self) -> Value {
        json!({
            "profile": {"id": self.profile.id, "name": self.profile.name},
            "sessions": self.sessions.iter().map(SessionReport::json).collect::<Vec<_>>(),
        })
    }
}

pub fn total_bytes(backups: &[BackupEntry]) -> u64 {
    backups.iter().map(|b| b.size_bytes).sum()
}

/// `failure` is the reason this backup could not be restored or deleted.
fn backup_json(entry: &BackupEntry, failure: Option<&String>) -> Value {
    json!({
        "original": entry.original.display().to_string(),
        "backup": entry.backup.display().to_string(),
        "meta_path": entry.meta_path.display().to_string(),
        "size_bytes": entry.size_bytes,
        "error": failure,
    })
}

/// Restore every backup; one result per entry, in the same order.
pub fn restore_all(backups: &[BackupEntry]) -> Vec<Result<(), String>> {
    backups
        .iter()
        .map(|b| rollback_backup(&b.original, &b.backup))
        .collect()
}

/// Delete every backup for good; the freed bytes per entry, in the same order.
pub fn prune_all(backups: &[BackupEntry]) -> Vec<Result<u64, String>> {
    backups.iter().map(prune_backup).collect()
}

/// `results` is `None` when nothing was touched.
pub fn undo_json(backups: &[BackupEntry], results: Option<&[Result<(), String>]>) -> Value {
    let done = results.unwrap_or_default();
    let failed = done.iter().filter(|r| r.is_err()).count();
    json!({
        "dry_run": results.is_none(),
        "total_backups": backups.len(),
        "total_bytes": total_bytes(backups),
        "restored": done.len() - failed,
        "failed": failed,
        "items": backup_items(backups, done),
    })
}

/// `results` is `None` when nothing was touched.
pub fn backups_json(
    backups: &[BackupEntry],
    prune: bool,
    results: Option<&[Result<u64, String>]>,
) -> Value {
    let done = results.unwrap_or_default();
    let failed = done.iter().filter(|r| r.is_err()).count();
    json!({
        "prune": prune,
        "dry_run": results.is_none(),
        "total_backups": backups.len(),
        "total_bytes": total_bytes(backups),
        "pruned": done.len() - failed,
        "failed": failed,
        "freed_bytes": done.iter().flatten().sum::<u64>(),
        "items": backup_items(backups, done),
    })
}

fn backup_items<T>(backups: &[BackupEntry], results: &[Result<T, String>]) -> Vec<Value> {
    backups
        .iter()
        .enumerate()
        .map(|(i, b)| backup_json(b, results.get(i).and_then(|r| r.as_ref().err())))
        .collect()
}

pub enum SyncTarget {
    External {
        subtitle: PathBuf,
        /// Defaults to replacing the subtitle itself.
        out: Option<PathBuf>,
        /// Let `out` replace a file that is not the subtitle itself.
        overwrite: bool,
    },
    /// Zero-based subtitle track inside the video.
    Internal(u32),
}

pub struct SyncRequest {
    pub video: PathBuf,
    pub target: SyncTarget,
    /// Without it the offset is detected.
    pub offset_ms: Option<i64>,
    pub audio_stream: u32,
    pub max_search_ms: i64,
    pub dry_run: bool,
}

pub struct SyncReport {
    pub offset_ms: i64,
    pub method: String,
    /// Present when the offset was detected instead of given.
    pub proposal: Option<AutoAlignProposal>,
    /// Lines around the middle of the subtitle with the offset applied (dry run only).
    pub nearby_cues: Vec<SubtitleCue>,
    /// `None` on a dry run.
    pub result: Option<SyncResult>,
}

/// The output is replaced without a backup, so a mixed-up path could cost a movie, a
/// settings file or another subtitle.
fn check_sync_output(subtitle: &Path, output: &Path, overwrite: bool) -> Result<(), String> {
    const EXTENSIONS: [&str; 4] = ["srt", "ass", "ssa", "vtt"];
    let is_subtitle = output
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            EXTENSIONS
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        });
    if !is_subtitle {
        return Err(tr!(
            "la salida debe ser un subtítulo (.srt, .ass, .ssa o .vtt): {}",
            "the output must be a subtitle (.srt, .ass, .ssa or .vtt): {}",
            output.display()
        ));
    }
    // Unlike `exists`, this also sees a link whose target is missing.
    let taken = output.symlink_metadata().is_ok();
    if taken && !overwrite && !is_same_file(subtitle, output) {
        return Err(tr!(
            "el archivo de salida ya existe: {} (usa --overwrite, o overwrite: true en MCP, para reemplazarlo)",
            "the output file already exists: {} (use --overwrite, or overwrite: true in MCP, to replace it)",
            output.display()
        ));
    }
    Ok(())
}

fn is_same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

pub fn sync(req: &SyncRequest) -> Result<SyncReport, String> {
    if !req.video.is_file() {
        return Err(tr!(
            "no existe el archivo de vídeo: {}",
            "video file does not exist: {}",
            req.video.display()
        ));
    }
    if let SyncTarget::External {
        subtitle,
        out,
        overwrite,
    } = &req.target
    {
        check_sync_output(subtitle, out.as_deref().unwrap_or(subtitle), *overwrite)?;
    }

    let tools = ToolAvailability::detect_fast();
    // A given offset is applied without reading the subtitle first.
    let doc = if req.dry_run || req.offset_ms.is_none() {
        Some(match &req.target {
            SyncTarget::External { subtitle, .. } => parse_subtitle_file(subtitle)?,
            SyncTarget::Internal(index) => extract_internal_subtitle(&req.video, *index, &tools)?,
        })
    } else {
        None
    };
    let (offset_ms, method, proposal) = match (req.offset_ms, &doc) {
        (None, Some(doc)) => {
            let waveform = load_or_extract_waveform(&req.video, req.audio_stream, &tools)?;
            let found = propose_auto_align(&req.video, doc, &waveform, req.max_search_ms, &tools)?;
            (
                found.offset_ms,
                format!("auto ({})", found.method),
                Some(found),
            )
        }
        (given, _) => {
            let ms = given.unwrap_or(0);
            (ms, format!("manual ({ms:+} ms)"), None)
        }
    };

    let result = if req.dry_run {
        None
    } else {
        Some(match &req.target {
            SyncTarget::External { subtitle, out, .. } => {
                shift_subtitle_file(subtitle, out.as_ref().unwrap_or(subtitle), offset_ms)?
            }
            SyncTarget::Internal(index) => {
                shift_internal_subtitle_lossless(&req.video, *index, offset_ms, true, &tools)?
            }
        })
    };
    Ok(SyncReport {
        nearby_cues: match &doc {
            Some(doc) if req.dry_run => middle_cues(doc, offset_ms),
            _ => Vec::new(),
        },
        offset_ms,
        method,
        proposal,
        result,
    })
}

fn middle_cues(doc: &SubtitleDocument, offset_ms: i64) -> Vec<SubtitleCue> {
    let center_ms = doc
        .cues
        .get(doc.cues.len() / 2)
        .map(|c| c.start_ms)
        .unwrap_or(0);
    cues_near(doc, center_ms, offset_ms, 5)
}

fn load_or_extract_waveform(
    video: &Path,
    audio_stream: u32,
    tools: &ToolAvailability,
) -> Result<WaveformData, String> {
    const PEAKS_PER_SEC: u32 = 25;
    if let Some(cached) = load_cached_waveform(video, audio_stream, PEAKS_PER_SEC) {
        return Ok(cached);
    }
    let waveform = extract_waveform(video, audio_stream, PEAKS_PER_SEC, None, tools, None, None)?;
    let _ = save_cached_waveform(video, &waveform);
    Ok(waveform)
}

impl SyncReport {
    pub fn json(&self) -> Value {
        json!({
            "dry_run": self.result.is_none(),
            "offset_ms": self.offset_ms,
            "method": self.method,
            "confidence": self.proposal.as_ref().map(|p| p.confidence),
            "notes": self.proposal.as_ref().map(|p| &p.notes),
            "nearby_cues": self.nearby_cues,
            "output_path": self.result.as_ref().map(|r| r.output_path.display().to_string()),
            "shifted_cues": self.result.as_ref().map(|r| r.shifted_cues),
            "log": self.result.as_ref().map(|r| &r.log),
        })
    }
}

pub fn clip_json(outcome: &ClipOutcome) -> Value {
    json!({
        "output_path": outcome.output_path.display().to_string(),
        "size_bytes": outcome.size_bytes,
        "duration_ms": outcome.duration_ms,
        "preset": outcome.preset,
        "command_preview": outcome.command_preview,
        "log": outcome.log,
    })
}

/// The clip, or why it could not be made.
pub fn clip_result(outcome: ClipOutcome) -> Result<ClipOutcome, String> {
    if outcome.succeeded {
        return Ok(outcome);
    }
    Err(outcome.error.unwrap_or_else(|| {
        ts!(
            "error desconocido al exportar el clip",
            "unknown error while exporting the clip"
        )
        .to_string()
    }))
}
