//! Plans, applying them, undo and backups over `muxdesk-core`.
//!
//! A plan made here stays in the service under its [`PlanId`] with the size and date of every file
//! it is about. `apply` looks it up, checks that nothing changed since (`ErrorKind::PlanOutdated`)
//! and that no other job is writing (`ErrorKind::Busy`).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

use muxdesk_core::remux::build_backup_path;
use muxdesk_core::{
    BackupEntry, BatchRule, DirectPlayProfile, FilePlan as CoreFilePlan, FixOptions, MediaFile,
    RemuxOptions, ToolAvailability, execute_batch_plans, find_all_backups, find_backups,
    inspect_media_file, plan_file, propose_fix, prune_backup, rollback_backup,
    shift_internal_subtitle_lossless, shift_subtitle_file,
};
use muxdesk_ui::model::*;
use muxdesk_ui::{Error, ErrorKind, Result};

use super::{Control, Service, adapt, lock};

const MAX_PLANS: usize = 16;

/// The plans still available to `apply`.
#[derive(Default)]
pub(super) struct Plans {
    next: u64,
    entries: VecDeque<StoredPlan>,
}

/// Runs whose backups can still be put back.
#[derive(Default)]
pub(super) struct Runs {
    next: u64,
    entries: HashMap<RunId, StoredRun>,
}

#[derive(Clone)]
struct StoredPlan {
    id: PlanId,
    lang: Lang,
    work: PlanWork,
    files: Vec<CheckedFile>,
}

#[derive(Clone)]
enum PlanWork {
    Remux { files: Vec<(FileId, CoreFilePlan)> },
    Offset { action: OffsetAction },
}

#[derive(Clone)]
struct OffsetAction {
    file: FileId,
    name: String,
    offset_ms: i64,
    target: OffsetTarget,
}

#[derive(Clone)]
enum OffsetTarget {
    Internal { video: PathBuf, stream_index: u32 },
    External { subtitle: PathBuf },
}

/// Size and modification date of a file the plan touches.
#[derive(Clone)]
struct CheckedFile {
    path: PathBuf,
    size: u64,
    modified: Option<(u64, u32)>,
}

impl CheckedFile {
    fn read(path: &Path) -> Result<Self> {
        let meta = fs::metadata(path).map_err(|error| io_error(path, &error))?;
        Ok(Self {
            path: path.to_path_buf(),
            size: meta.len(),
            modified: modified(&meta),
        })
    }

    fn unchanged(&self) -> bool {
        match fs::metadata(&self.path) {
            Ok(meta) => meta.len() == self.size && modified(&meta) == self.modified,
            Err(_) => false,
        }
    }
}

fn modified(meta: &fs::Metadata) -> Option<(u64, u32)> {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| (duration.as_secs(), duration.subsec_nanos()))
}

fn io_error(path: &Path, error: &std::io::Error) -> Error {
    let kind = match error.kind() {
        std::io::ErrorKind::NotFound => ErrorKind::NotFound,
        std::io::ErrorKind::PermissionDenied => ErrorKind::NotAllowed,
        _ => ErrorKind::Other,
    };
    Error::new(kind, format!("{}: {error}", path.display()))
}

#[derive(Clone)]
struct StoredRun {
    items: Vec<RunItem>,
    had_backup: bool,
}

#[derive(Clone)]
struct RunItem {
    original: PathBuf,
    backup: PathBuf,
    mode: RestoreMode,
    label: String,
}

#[derive(Clone)]
enum RestoreMode {
    /// Made by core: has its `.rollback-meta` fingerprint.
    Managed,
    /// A plain copy of a separate subtitle file, and that file as this run left it.
    Plain { result: CheckedFile },
}

impl Plans {
    fn insert(&mut self, mut plan: StoredPlan) -> PlanId {
        self.next += 1;
        let id = PlanId(self.next);
        plan.id = id;
        self.entries.push_back(plan);
        while self.entries.len() > MAX_PLANS {
            self.entries.pop_front();
        }
        id
    }

    fn get(&self, id: PlanId) -> Option<StoredPlan> {
        self.entries.iter().find(|plan| plan.id == id).cloned()
    }
}

impl Runs {
    fn insert(&mut self, run: StoredRun) -> RunId {
        self.next += 1;
        let id = RunId(self.next);
        self.entries.insert(id, run);
        id
    }
}

struct BusyGuard<'a>(&'a AtomicBool);

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn acquire(s: &Service) -> Result<BusyGuard<'_>> {
    s.writing
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .map(|_| BusyGuard(&s.writing))
        .map_err(|_| ErrorKind::Busy.into())
}

fn chosen_profile(s: &Service, ask: &Ask) -> DirectPlayProfile {
    let profiles = lock(&s.profiles);
    let wanted = ask.profile.as_deref().unwrap_or("generic_tv");
    profiles
        .iter()
        .find(|profile| profile.id == wanted)
        .unwrap_or(&profiles[0])
        .clone()
}

// Planning ----------------------------------------------------------------------------------------

pub fn plan(s: &Service, request: PlanRequest) -> Result<Plan> {
    match request {
        PlanRequest::Fix { files, ask } => plan_fix(s, &files, &ask),
        PlanRequest::Clean { files, rule, lang } => plan_clean(s, &files, &rule, lang),
        PlanRequest::Offset {
            file,
            subtitle,
            offset_ms,
            lang,
        } => plan_offset(s, file, subtitle, offset_ms, lang),
    }
}

/// The file behind an id as it is on disk now: read again when it changed since the scan. A plan
/// made from the old tracks could remove the wrong one.
fn current_media(s: &Service, id: &FileId) -> Result<MediaFile> {
    let known = s.media(id)?;
    let meta = fs::metadata(&known.path).map_err(|error| io_error(&known.path, &error))?;
    let seconds = modified(&meta).map_or(0, |(seconds, _)| seconds as i64);
    if meta.len() == known.size_bytes && seconds == known.mtime_secs {
        return Ok(known);
    }
    let mut media = inspect_media_file(&known.path, true)
        .map_err(|error| Error::new(ErrorKind::Unreadable, error))?;
    // Separate subtitle files are found by the scan, not in the video.
    media.external_subtitles = known.external_subtitles;
    Ok(media)
}

fn plan_fix(s: &Service, ids: &[FileId], ask: &Ask) -> Result<Plan> {
    let lang = ask.lang;
    let profile = chosen_profile(s, ask);
    let mut files = Vec::new();
    let mut core_plans = Vec::new();
    let mut checks = Vec::new();
    let mut seen = HashSet::new();
    let mut unchanged = 0usize;
    let mut space_needed = 0u64;

    for id in ids {
        if !seen.insert(id.clone()) {
            continue;
        }
        let media = current_media(s, id)?;
        let proposal = s.speaking(lang, || {
            propose_fix(&media, &profile, &FixOptions::default())
        });
        let predicted = adapt::status(proposal.after.status);
        let limits = proposal
            .limits
            .iter()
            .map(|limit| limit.text.clone())
            .collect::<Vec<_>>();
        match proposal.plan {
            Some(core) if core.has_changes => {
                add_fingerprints(&mut checks, &core)?;
                space_needed = space_needed.saturating_add(estimated_space_for(&core));
                files.push(adapt::file_plan(&core, id.clone(), Some(predicted), limits));
                core_plans.push((id.clone(), core));
            }
            _ => unchanged += 1,
        }
    }

    let tools = ToolAvailability::detect_fast();
    let missing_tool = missing_tool_for_plans(core_plans.iter().map(|(_, p)| p), &tools);
    Ok(store_plan(
        s,
        lang,
        PlanWork::Remux { files: core_plans },
        checks,
        Plan {
            id: PlanId(0),
            files,
            unchanged,
            space_needed,
            missing_tool,
        },
    ))
}

fn plan_clean(s: &Service, ids: &[FileId], rule: &Rule, lang: Lang) -> Result<Plan> {
    let core_rule = to_core_rule(rule)?;
    let mut files = Vec::new();
    let mut core_plans = Vec::new();
    let mut checks = Vec::new();
    let mut seen = HashSet::new();
    let mut unchanged = 0usize;
    let mut space_needed = 0u64;

    for id in ids {
        if !seen.insert(id.clone()) {
            continue;
        }
        let media = current_media(s, id)?;
        let core = s.speaking(lang, || plan_file(&media, &core_rule));
        if core.has_changes {
            add_fingerprints(&mut checks, &core)?;
            space_needed = space_needed.saturating_add(estimated_space_for(&core));
            files.push(adapt::file_plan(&core, id.clone(), None, Vec::new()));
            core_plans.push((id.clone(), core));
        } else {
            unchanged += 1;
        }
    }

    let tools = ToolAvailability::detect_fast();
    let missing_tool = missing_tool_for_plans(core_plans.iter().map(|(_, p)| p), &tools);
    Ok(store_plan(
        s,
        lang,
        PlanWork::Remux { files: core_plans },
        checks,
        Plan {
            id: PlanId(0),
            files,
            unchanged,
            space_needed,
            missing_tool,
        },
    ))
}

fn plan_offset(
    s: &Service,
    file: FileId,
    subtitle: u32,
    offset_ms: i64,
    lang: Lang,
) -> Result<Plan> {
    let media = current_media(s, &file)?;
    if offset_ms == 0 {
        return Ok(store_plan(
            s,
            lang,
            PlanWork::Remux { files: Vec::new() },
            Vec::new(),
            Plan {
                id: PlanId(0),
                files: Vec::new(),
                unchanged: 1,
                space_needed: 0,
                missing_tool: None,
            },
        ));
    }

    let internal = media
        .subtitle_tracks
        .iter()
        .find(|track| track.stream_index == subtitle)
        .or_else(|| media.subtitle_tracks.get(subtitle as usize));
    let (target, label, missing_tool, space_needed, paths) = if let Some(track) = internal {
        if track.is_bitmap {
            return Err(Error::new(
                ErrorKind::Unreadable,
                "image subtitles cannot be moved in time",
            ));
        }
        let tools = ToolAvailability::detect_fast();
        let name = s.speaking(lang, || muxdesk_core::language_name(&track.language));
        let target = OffsetTarget::Internal {
            video: media.path.clone(),
            stream_index: track.stream_index,
        };
        let space = estimated_video_space(media.size_bytes);
        (
            target,
            name,
            (!tools.ffmpeg.available).then_some(Tool::Ffmpeg),
            space,
            vec![media.path.clone()],
        )
    } else {
        let index = subtitle as usize - media.subtitle_tracks.len();
        let Some(ext) = media.external_subtitles.get(index) else {
            return Err(Error::new(
                ErrorKind::NotFound,
                format!("no subtitle {} in {}", subtitle, file.0),
            ));
        };
        let target = OffsetTarget::External {
            subtitle: ext.path.clone(),
        };
        (
            target,
            ext.file_name.clone(),
            None,
            0,
            vec![media.path.clone(), ext.path.clone()],
        )
    };

    let text = s.speaking(lang, || {
        muxdesk_core::tr!(
            "Desplazar el subtítulo {} {:+} ms",
            "Move subtitle {} by {:+} ms",
            label,
            offset_ms
        )
    });
    let mut checks = Vec::new();
    let mut seen = HashSet::new();
    for path in &paths {
        if seen.insert(path.clone()) {
            checks.push(CheckedFile::read(path)?);
        }
    }
    let action = OffsetAction {
        file: file.clone(),
        name: media.file_name.clone(),
        offset_ms,
        target,
    };
    Ok(store_plan(
        s,
        lang,
        PlanWork::Offset { action },
        checks,
        Plan {
            id: PlanId(0),
            files: vec![FilePlan {
                file,
                name: media.file_name,
                changes: vec![Change {
                    kind: ChangeKind::Modify,
                    layer: Layer::Subtitles,
                    text,
                }],
                warnings: Vec::new(),
                after: None,
                limits: Vec::new(),
                output_name: None,
            }],
            unchanged: 0,
            space_needed,
            missing_tool,
        },
    ))
}

fn store_plan(
    s: &Service,
    lang: Lang,
    work: PlanWork,
    files: Vec<CheckedFile>,
    mut plan: Plan,
) -> Plan {
    let id = lock(&s.plans).insert(StoredPlan {
        id: PlanId(0),
        lang,
        work,
        files,
    });
    plan.id = id;
    plan
}

fn add_fingerprints(checks: &mut Vec<CheckedFile>, plan: &CoreFilePlan) -> Result<()> {
    let mut seen: HashSet<PathBuf> = checks.iter().map(|check| check.path.clone()).collect();
    if seen.insert(plan.source_path.clone()) {
        checks.push(CheckedFile::read(&plan.source_path)?);
    }
    for external in &plan.external_subs_to_add {
        if seen.insert(external.path.clone()) {
            checks.push(CheckedFile::read(&external.path)?);
        }
    }
    Ok(())
}

fn missing_tool_for_plans<'a>(
    plans: impl Iterator<Item = &'a CoreFilePlan>,
    tools: &ToolAvailability,
) -> Option<Tool> {
    plans
        .into_iter()
        .find_map(|plan| missing_tool_for_plan(plan, tools))
}

fn missing_tool_for_plan(plan: &CoreFilePlan, tools: &ToolAvailability) -> Option<Tool> {
    if plan.target_container.is_some() {
        if !tools.ffmpeg.available {
            return Some(Tool::Ffmpeg);
        }
        if !tools.ffprobe.available {
            return Some(Tool::Ffprobe);
        }
    } else if !plan.audio_to_add.is_empty() {
        if !tools.ffmpeg.available {
            return Some(Tool::Ffmpeg);
        }
    } else if plan.container.is_matroska_family() && tools.mkvmerge.available {
        return None;
    } else if !tools.ffmpeg.available {
        return Some(Tool::Ffmpeg);
    }
    None
}

fn estimated_video_space(source_bytes: u64) -> u64 {
    source_bytes
        .saturating_add(source_bytes / 20)
        .saturating_add(1_048_576)
}

fn estimated_space_for(plan: &CoreFilePlan) -> u64 {
    let audio = plan.audio_to_add.iter().fold(0u64, |total, conv| {
        let bits = u64::from(conv.bitrate_kbps).saturating_mul(plan.duration_ms.unwrap_or(0));
        total.saturating_add(bits.saturating_add(7) / 8)
    });
    estimated_video_space(plan.source_size_bytes).saturating_add(audio)
}

// Applying ----------------------------------------------------------------------------------------

pub fn apply(
    s: &Service,
    plan_id: PlanId,
    options: ApplyOptions,
    control: &Control,
) -> Result<ApplyReport> {
    let _busy = acquire(s)?;
    let stored = lock(&s.plans).get(plan_id).ok_or_else(|| {
        Error::new(
            ErrorKind::NotFound,
            format!("no plan with id {}", plan_id.0),
        )
    })?;
    if stored.files.iter().any(|check| !check.unchanged()) {
        return Err(ErrorKind::PlanOutdated.into());
    }

    let tools = ToolAvailability::detect_fast();
    let lang = stored.lang;
    let (outcomes, items) = s.speaking(lang, || match &stored.work {
        PlanWork::Remux { files } => apply_remux(s, files, options, control, &tools),
        PlanWork::Offset { action } => apply_offset(s, action, options, control, &tools),
    })?;

    let can_undo = !items.is_empty();
    let run = lock(&s.runs).insert(StoredRun {
        items,
        had_backup: options.keep_backup,
    });
    Ok(ApplyReport {
        run,
        files: outcomes,
        can_undo,
    })
}

fn apply_remux(
    s: &Service,
    files: &[(FileId, CoreFilePlan)],
    options: ApplyOptions,
    control: &Control,
    tools: &ToolAvailability,
) -> Result<(Vec<FileOutcome>, Vec<RunItem>)> {
    for (_, plan) in files {
        if let Some(missing) = missing_tool_for_plan(plan, tools) {
            return Err(Error::new(
                ErrorKind::MissingTool(missing),
                format!("{} needs {}", plan.file_name, missing_name(missing)),
            ));
        }
    }
    check_space(
        files
            .iter()
            .map(|(_, plan)| (plan.source_path.as_path(), estimated_space_for(plan))),
        // Without backups each finished file gives its space back to the next one.
        if options.keep_backup {
            usize::MAX
        } else {
            options.parallel.clamp(1, 4)
        },
    )?;

    if files.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }

    let writable: Vec<bool> = files
        .iter()
        .map(|(_, plan)| directory_writable(&plan.source_path))
        .collect();
    if writable.iter().all(|ok| !ok) {
        return Err(Error::new(
            ErrorKind::NotAllowed,
            "the folder of every file in this plan is not writable",
        ));
    }

    let writable_message = muxdesk_core::ts!(
        "La carpeta no tiene permiso de escritura",
        "The folder is not writable"
    )
    .to_string();
    let mut results: Vec<Option<FileOutcome>> = (0..files.len()).map(|_| None).collect();
    let mut runnable = Vec::new();
    for (index, ((id, plan), can_write)) in files.iter().zip(&writable).enumerate() {
        if *can_write {
            runnable.push(index);
        } else {
            results[index] = Some(FileOutcome {
                file: id.clone(),
                name: plan.file_name.clone(),
                outcome: Outcome::Failed,
                message: Some(writable_message.clone()),
                log: writable_message.clone(),
                output_path: None,
            });
        }
    }

    let core_plans: Vec<CoreFilePlan> = runnable.iter().map(|&i| files[i].1.clone()).collect();
    let remux_options = RemuxOptions {
        keep_backup: options.keep_backup,
        dry_run: false,
        force_engine: None,
    };
    let total = files.len();
    let on_progress = |index: usize, _total: usize, progress: muxdesk_core::RemuxProgress| {
        let done = if progress.fraction >= 1.0 {
            index
        } else {
            index.saturating_sub(1)
        };
        control.progress(|| Progress {
            done,
            total: Some(total),
            fraction: Some(progress.fraction.clamp(0.0, 1.0)),
            item: progress.file_name,
        });
    };
    let outcomes = execute_batch_plans(
        &core_plans,
        tools,
        &remux_options,
        s.cache.as_ref(),
        Some(control.flag()),
        Some(&on_progress),
        options.parallel.clamp(1, 4),
    );

    let mut items = Vec::new();
    for (index, outcome) in runnable.into_iter().zip(outcomes) {
        let (file_id, plan) = &files[index];
        let result = if outcome.cancelled {
            Outcome::Cancelled
        } else if outcome.skipped {
            Outcome::Skipped
        } else if outcome.succeeded {
            Outcome::Done
        } else {
            Outcome::Failed
        };
        let message = match result {
            Outcome::Failed => Some(
                outcome
                    .error
                    .clone()
                    .unwrap_or_else(|| "the tool failed".to_string()),
            ),
            Outcome::Cancelled => outcome.error.clone(),
            _ => None,
        };
        let log = if outcome.log.is_empty() {
            message.clone().unwrap_or_default()
        } else {
            outcome.log.clone()
        };
        if result == Outcome::Done
            && let Some(backup) = outcome.backup_path
        {
            items.push(RunItem {
                original: plan.source_path.clone(),
                backup,
                mode: RestoreMode::Managed,
                label: plan.file_name.clone(),
            });
        }
        results[index] = Some(FileOutcome {
            file: file_id.clone(),
            name: plan.file_name.clone(),
            outcome: result,
            message,
            log,
            output_path: (result == Outcome::Done).then(|| path_text(&plan.output_path())),
        });
    }

    let outcomes = results
        .into_iter()
        .map(|outcome| outcome.expect("every file has an outcome"))
        .collect();
    Ok((outcomes, items))
}

fn apply_offset(
    s: &Service,
    action: &OffsetAction,
    options: ApplyOptions,
    control: &Control,
    tools: &ToolAvailability,
) -> Result<(Vec<FileOutcome>, Vec<RunItem>)> {
    let target_path = match &action.target {
        OffsetTarget::Internal { video, .. } => video.clone(),
        OffsetTarget::External { subtitle, .. } => subtitle.clone(),
    };
    if matches!(action.target, OffsetTarget::Internal { .. }) && !tools.ffmpeg.available {
        return Err(Error::new(
            ErrorKind::MissingTool(Tool::Ffmpeg),
            "moving an inside subtitle needs ffmpeg",
        ));
    }
    if !directory_writable(&target_path) {
        return Err(Error::new(
            ErrorKind::NotAllowed,
            format!("the folder of {} is not writable", target_path.display()),
        ));
    }
    match &action.target {
        OffsetTarget::Internal { video, .. } => {
            let size = fs::metadata(video).map(|meta| meta.len()).unwrap_or(0);
            check_space(
                std::iter::once((video.as_path(), estimated_video_space(size))),
                1,
            )?;
        }
        OffsetTarget::External { .. } => {}
    }

    let output_path = match &action.target {
        OffsetTarget::Internal { video, .. } => path_text(video),
        OffsetTarget::External { subtitle, .. } => path_text(subtitle),
    };
    if control.cancelled() {
        return Ok((
            vec![FileOutcome {
                file: action.file.clone(),
                name: action.name.clone(),
                outcome: Outcome::Cancelled,
                message: Some(muxdesk_core::ts!("Cancelado", "Cancelled").to_string()),
                log: String::new(),
                output_path: None,
            }],
            Vec::new(),
        ));
    }

    control.progress(|| Progress {
        done: 0,
        total: Some(1),
        fraction: Some(0.0),
        item: action.name.clone(),
    });

    let mut items = Vec::new();
    let (result, message, log) = match &action.target {
        OffsetTarget::Internal {
            video,
            stream_index,
        } => {
            let before: HashSet<PathBuf> = find_all_backups(video, false)
                .into_iter()
                .map(|entry| entry.backup)
                .collect();
            match shift_internal_subtitle_lossless(
                video,
                *stream_index,
                action.offset_ms,
                options.keep_backup,
                tools,
            ) {
                Ok(sync) => {
                    for entry in find_all_backups(video, false) {
                        if entry.original == *video && !before.contains(&entry.backup) {
                            items.push(RunItem {
                                original: entry.original,
                                backup: entry.backup,
                                mode: RestoreMode::Managed,
                                label: action.name.clone(),
                            });
                        }
                    }
                    (Outcome::Done, None, sync.log)
                }
                Err(error) => (Outcome::Failed, Some(error.clone()), error),
            }
        }
        OffsetTarget::External { subtitle, .. } => {
            let backup = if options.keep_backup {
                match build_backup_path(subtitle).and_then(|path| {
                    fs::copy(subtitle, &path)
                        .map(|_| path.clone())
                        .map_err(|error| format!("{}: {error}", path.display()))
                }) {
                    Ok(path) => Some(path),
                    Err(error) => {
                        return Ok((
                            vec![FileOutcome {
                                file: action.file.clone(),
                                name: action.name.clone(),
                                outcome: Outcome::Failed,
                                message: Some(error.clone()),
                                log: error,
                                output_path: None,
                            }],
                            Vec::new(),
                        ));
                    }
                }
            } else {
                None
            };
            match shift_subtitle_file(subtitle, subtitle, action.offset_ms) {
                Ok(sync) => {
                    let mut log = sync.log;
                    if let Some(path) = &backup {
                        log.push_str(&format!(" Backup: {}", path.display()));
                        items.push(RunItem {
                            original: subtitle.clone(),
                            backup: path.clone(),
                            mode: RestoreMode::Plain {
                                result: CheckedFile::read(subtitle)?,
                            },
                            label: action.name.clone(),
                        });
                    }
                    (Outcome::Done, None, log)
                }
                Err(error) => {
                    if let Some(path) = &backup {
                        let _ = fs::remove_file(path);
                    }
                    (Outcome::Failed, Some(error.clone()), error)
                }
            }
        }
    };
    if result == Outcome::Done
        && let Some(cache) = &s.cache
    {
        let _ = cache.invalidate(&target_path);
    }
    control.progress(|| Progress {
        done: 1,
        total: Some(1),
        fraction: Some(1.0),
        item: action.name.clone(),
    });
    Ok((
        vec![FileOutcome {
            file: action.file.clone(),
            name: action.name.clone(),
            outcome: result,
            message,
            log,
            output_path: (result == Outcome::Done).then_some(output_path),
        }],
        items,
    ))
}

fn missing_name(tool: Tool) -> &'static str {
    match tool {
        Tool::Ffmpeg => "ffmpeg",
        Tool::Ffprobe => "ffprobe",
        Tool::Mkvmerge => "mkvmerge",
        Tool::Alass => "alass",
    }
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn directory_writable(file: &Path) -> bool {
    let dir = file
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let Ok(meta) = fs::metadata(dir) else {
        return false;
    };
    if !meta.is_dir() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o222 == 0 {
            return false;
        }
    }
    !meta.permissions().readonly()
}

/// Free space for the `at_once` largest results of each folder.
fn check_space<'a>(items: impl Iterator<Item = (&'a Path, u64)>, at_once: usize) -> Result<()> {
    let mut needed: BTreeMap<PathBuf, Vec<u64>> = BTreeMap::new();
    for (path, bytes) in items {
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        needed.entry(dir).or_default().push(bytes);
    }
    for (dir, mut sizes) in needed {
        sizes.sort_unstable_by_key(|bytes| std::cmp::Reverse(*bytes));
        let bytes = sizes
            .into_iter()
            .take(at_once)
            .fold(0u64, |total, bytes| total.saturating_add(bytes));
        let available = fs2::available_space(&dir).map_err(|error| {
            Error::new(
                ErrorKind::Other,
                format!("could not check free space in {}: {error}", dir.display()),
            )
        })?;
        if available < bytes {
            return Err(Error::new(
                ErrorKind::NoSpace,
                format!(
                    "{} needs {} bytes and only {} are free",
                    dir.display(),
                    bytes,
                    available
                ),
            ));
        }
    }
    Ok(())
}

// Undo and backups --------------------------------------------------------------------------------

pub fn undo(s: &Service, run_id: RunId) -> Result<BackupReport> {
    let _busy = acquire(s)?;
    let stored =
        lock(&s.runs).entries.get(&run_id).cloned().ok_or_else(|| {
            Error::new(ErrorKind::NotFound, format!("no run with id {}", run_id.0))
        })?;
    if !stored.had_backup {
        return Err(Error::new(
            ErrorKind::Other,
            "this run was applied without backups and cannot be undone",
        ));
    }
    if stored.items.is_empty() {
        return Err(Error::new(
            ErrorKind::Other,
            "this run has no backups to put back",
        ));
    }

    let mut report = BackupReport::default();
    let mut restored: Vec<(PathBuf, PathBuf)> = Vec::new();
    for item in &stored.items {
        let result = match &item.mode {
            RestoreMode::Managed => rollback_backup(&item.original, &item.backup),
            RestoreMode::Plain { result } => restore_plain(result, &item.backup),
        };
        match result {
            Ok(()) => {
                if let Some(cache) = &s.cache {
                    let _ = cache.invalidate(&item.original);
                }
                report.done += 1;
                restored.push((item.original.clone(), item.backup.clone()));
            }
            Err(error) => report.failed.push((item.label.clone(), error)),
        }
    }

    let mut runs = lock(&s.runs);
    if let Some(entry) = runs.entries.get_mut(&run_id) {
        entry.items.retain(|item| {
            !restored
                .iter()
                .any(|(original, backup)| *original == item.original && *backup == item.backup)
        });
        if entry.items.is_empty() {
            runs.entries.remove(&run_id);
        }
    }
    Ok(report)
}

fn restore_plain(result: &CheckedFile, backup: &Path) -> std::result::Result<(), String> {
    let original = &result.path;
    if !result.unchanged() {
        return Err(format!(
            "{} changed after this run; its backup is still in {}",
            original.display(),
            backup.display()
        ));
    }
    fs::copy(backup, original).map_err(|error| {
        format!(
            "could not restore {} from {}: {error}",
            original.display(),
            backup.display()
        )
    })?;
    fs::remove_file(backup).map_err(|error| {
        format!(
            "could not remove restored backup {}: {error}",
            backup.display()
        )
    })?;
    Ok(())
}

pub fn backups(s: &Service) -> Result<Vec<Backup>> {
    let Some(root) = current_root(s) else {
        return Ok(Vec::new());
    };
    let restorable: HashSet<PathBuf> = find_backups(&root, true)
        .into_iter()
        .map(|entry| entry.backup)
        .collect();
    Ok(find_all_backups(&root, true)
        .iter()
        .map(|entry| adapt::backup(entry, restorable.contains(&entry.backup)))
        .collect())
}

pub fn restore(s: &Service, ids: &[BackupId]) -> Result<BackupReport> {
    let _busy = acquire(s)?;
    if ids.is_empty() {
        return Ok(BackupReport::default());
    }
    let root = current_root(s).ok_or_else(no_folder)?;
    let listed = listed_backups(&root);
    let mut report = BackupReport::default();
    for id in ids {
        let Some(entry) = listed.get(&id.0) else {
            report
                .failed
                .push((id.0.clone(), refused_backup(&root).to_string()));
            continue;
        };
        match rollback_backup(&entry.original, &entry.backup) {
            Ok(()) => {
                if let Some(cache) = &s.cache {
                    let _ = cache.invalidate(&entry.original);
                }
                report.done += 1;
            }
            Err(error) => report.failed.push((backup_label(entry), error)),
        }
    }
    Ok(report)
}

pub fn delete(s: &Service, ids: &[BackupId]) -> Result<BackupReport> {
    let _busy = acquire(s)?;
    if ids.is_empty() {
        return Ok(BackupReport::default());
    }
    let root = current_root(s).ok_or_else(no_folder)?;
    let listed = listed_backups(&root);
    let mut report = BackupReport::default();
    for id in ids {
        let Some(entry) = listed.get(&id.0) else {
            report
                .failed
                .push((id.0.clone(), refused_backup(&root).to_string()));
            continue;
        };
        match prune_backup(entry) {
            Ok(freed) => {
                report.done += 1;
                report.freed_bytes = report.freed_bytes.saturating_add(freed);
            }
            Err(error) => report.failed.push((backup_label(entry), error)),
        }
    }
    Ok(report)
}

fn current_root(s: &Service) -> Option<PathBuf> {
    lock(&s.root).clone()
}

fn listed_backups(root: &Path) -> HashMap<String, BackupEntry> {
    find_all_backups(root, true)
        .into_iter()
        .map(|entry| (adapt::backup_id(&entry).0, entry))
        .collect()
}

fn no_folder() -> Error {
    Error::new(ErrorKind::NotFound, "no folder is open")
}

fn refused_backup(root: &Path) -> String {
    format!("not a muxdesk backup in {}", root.display())
}

fn backup_label(entry: &BackupEntry) -> String {
    entry
        .original
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

// Rules -------------------------------------------------------------------------------------------

/// The rule in the format of the command line. It starts from the file it was read from, so the
/// options the form does not show keep their value.
fn to_core_rule(rule: &Rule) -> Result<BatchRule> {
    let mut core = match &rule.other_options {
        Some(text) => parse_rule(text)?,
        None => BatchRule::default(),
    };
    core.name = rule.name.clone();
    // An empty list removes nothing. Then the list of the file, if any, stays there unused.
    core.drop_unmatched_audio = !rule.keep_audio.is_empty();
    if core.drop_unmatched_audio {
        core.keep_audio_languages = rule.keep_audio.clone();
    }
    core.drop_unmatched_subtitles = !rule.keep_subtitles.is_empty();
    if core.drop_unmatched_subtitles {
        core.keep_subtitle_languages = rule.keep_subtitles.clone();
    }
    core.preferred_audio_order = rule.audio_order.clone();
    core.preferred_subtitle_order = rule.subtitle_order.clone();
    core.default_audio_language = rule.default_audio.clone();
    core.default_subtitle_language = rule.default_subtitle.clone();
    core.clear_other_defaults = rule.single_default;
    core.drop_bitmap_subtitles = rule.drop_image_subtitles;
    core.remap_languages = rule.rename_languages.iter().cloned().collect();
    core.attach_external_subtitles = rule.embed_separate_subtitles;
    core.external_subtitle_default_language = rule
        .separate_subtitle_language
        .clone()
        .unwrap_or_else(|| "und".to_string());
    Ok(core)
}

fn parse_rule(text: &str) -> Result<BatchRule> {
    let parsed: std::result::Result<serde_json::Value, String> =
        if text.trim_start().starts_with('{') {
            serde_json::from_str(text).map_err(|error| format!("invalid rule JSON: {error}"))
        } else {
            toml::from_str(text).map_err(|error| format!("invalid rule TOML: {error}"))
        };
    let unreadable = |detail: String| Error::new(ErrorKind::Unreadable, detail);
    let value = parsed.map_err(unreadable)?;
    let known = serde_json::to_value(BatchRule::default())
        .map_err(|error| Error::new(ErrorKind::Other, error.to_string()))?;
    if let (Some(fields), Some(known)) = (value.as_object(), known.as_object())
        && let Some(field) = fields.keys().find(|field| !known.contains_key(*field))
    {
        return Err(unreadable(format!("unknown field in the rule: {field}")));
    }
    serde_json::from_value(value).map_err(|error| unreadable(format!("invalid rule: {error}")))
}

pub fn read_rule(text: &str) -> Result<Rule> {
    let core = parse_rule(text)?;
    let other_options = core
        .to_toml_pretty()
        .map_err(|error| Error::new(ErrorKind::Other, error))?;
    // Without `drop_unmatched_*` the list removes nothing, and showing it would say otherwise.
    let used = |list: Vec<String>, used: bool| if used { list } else { Vec::new() };
    Ok(Rule {
        name: core.name,
        keep_audio: used(core.keep_audio_languages, core.drop_unmatched_audio),
        keep_subtitles: used(core.keep_subtitle_languages, core.drop_unmatched_subtitles),
        audio_order: core.preferred_audio_order,
        subtitle_order: core.preferred_subtitle_order,
        default_audio: core.default_audio_language,
        default_subtitle: core.default_subtitle_language,
        single_default: core.clear_other_defaults,
        drop_image_subtitles: core.drop_bitmap_subtitles,
        rename_languages: core.remap_languages.into_iter().collect(),
        embed_separate_subtitles: core.attach_external_subtitles,
        separate_subtitle_language: Some(core.external_subtitle_default_language)
            .filter(|language| language != "und"),
        other_options: Some(other_options),
    })
}

pub fn write_rule(rule: &Rule) -> Result<String> {
    to_core_rule(rule)?
        .to_toml_pretty()
        .map_err(|error| Error::new(ErrorKind::Other, error))
}
