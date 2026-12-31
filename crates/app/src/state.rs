use eframe::egui;
use muxdesk_core::{
    AutoAlignProposal, BackupEntry, BatchRule, ClipOutcome, ClipPreset, ClipRequest, CompatReason,
    CompatStatus, ContainerKind, DirectPlayProfile, DirectPlayReport, FilePlan, JellyfinConfig,
    MediaFile, MetadataCache, ParserSource, PreviewFrame, ReasonCategory, RemuxOptions,
    RemuxOutcome, ScanOptions, ScanProgress, SubtitleCue, SubtitleDocument, SyncResult,
    ToolAvailability, WaveformData, builtin_profiles, cues_near, evaluate_directplay,
    execute_batch_plans, export_clip, extract_internal_subtitle, extract_preview_frame,
    extract_short_audio_preview, extract_waveform, find_all_backups, find_backups, format_bytes,
    format_timecode, load_cached_waveform, load_jellyfin_config, load_profile_from_file,
    normalize_language, parse_subtitle_file, parse_timecode, plan_file,
    play_short_preview_external, propose_auto_align, prune_backup, rollback_backup,
    save_cached_waveform, save_jellyfin_config, scan_directory, shift_internal_subtitle_lossless,
    shift_subtitle_file, test_connection, trigger_library_refresh,
};
use muxdesk_core::{tr, ts};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Instant;
use tokito_ui::components::ToastStack;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RightTab {
    Inspector,
    BatchEditor,
    Clips,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusFilter {
    All,
    DirectPlay,
    DirectStream,
    Transcode,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortColumn {
    Name,
    Duration,
    Size,
    Video,
    Status,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubtitleTarget {
    /// 0-based subtitle stream ordinal (`0:s:<sub_index>`), not container stream id.
    Internal {
        sub_index: u32,
    },
    External {
        path: PathBuf,
    },
}

impl SubtitleTarget {
    pub fn key(&self) -> String {
        match self {
            Self::Internal { sub_index } => format!("internal:{sub_index}"),
            Self::External { path } => format!("external:{}", path.display()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncDragMode {
    Pan,
    Offset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JellyfinOperation {
    Test,
    Refresh,
}

/// What the person was shown when asked to apply without a backup. The question
/// is withdrawn as soon as the folder, the selection or the rule changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingNoBackupApply {
    pub folder: PathBuf,
    pub file_count: usize,
}

#[derive(Debug, Clone)]
pub struct FileEntry {
    pub media: MediaFile,
    pub report: DirectPlayReport,
}

#[derive(Debug)]
pub enum BgEvent {
    FolderPicked(PathBuf),
    ProfileLoaded(Result<DirectPlayProfile, String>),
    RuleLoaded(Result<BatchRule, String>),
    RuleSaved(Result<PathBuf, String>),
    ScanProgress {
        scan_id: u64,
        progress: ScanProgress,
    },
    ScanFinished {
        scan_id: u64,
        root: PathBuf,
        files: Vec<MediaFile>,
        errors: Vec<(PathBuf, String)>,
        cache_hits: usize,
        elapsed_ms: u128,
        cancelled: bool,
    },
    RemuxFileProgress {
        index: usize,
        total: usize,
        file_name: String,
        fraction: f32,
        file_fraction: f32,
        stage: String,
    },
    RemuxFileOutcome(RemuxOutcome),
    RemuxFinished {
        cancelled: bool,
    },
    BackupsLoaded {
        request_id: u64,
        restorable: Vec<BackupEntry>,
        all: Vec<BackupEntry>,
    },
    BackupsRestored {
        folder: Option<PathBuf>,
        /// Backups that are back in place as the original.
        restored: Vec<PathBuf>,
        failed: Vec<String>,
    },
    BackupsPruned {
        folder: PathBuf,
        deleted: Vec<PathBuf>,
        freed_bytes: u64,
        failed: Vec<String>,
    },
    WaveformProgress {
        job_id: u64,
        fraction: f32,
    },
    WaveformLoaded {
        job_id: u64,
        file_path: PathBuf,
        audio_stream_index: u32,
        cancelled: bool,
        result: Result<WaveformData, String>,
    },
    SyncDocLoaded {
        job_id: u64,
        target_key: String,
        result: Result<SubtitleDocument, String>,
    },
    AutoAlignDone {
        job_id: u64,
        file_path: PathBuf,
        target_key: String,
        audio_stream_index: u32,
        result: Result<AutoAlignProposal, String>,
    },
    SyncApplied {
        job_id: u64,
        /// Folder that was open when the job started.
        folder: Option<PathBuf>,
        file_path: PathBuf,
        target_key: String,
        internal: bool,
        result: Result<SyncResult, String>,
    },
    PreviewFrameReady {
        request_id: u64,
        file_path: PathBuf,
        cancelled: bool,
        result: Result<PreviewFrame, String>,
    },
    AudioPreviewDone {
        job_id: u64,
        result: Result<(), String>,
    },
    ClipProgress {
        job_id: u64,
        fraction: f32,
        stage: String,
    },
    ClipDone {
        job_id: u64,
        /// Folder that was open when the export started.
        source_dir: Option<PathBuf>,
        source_path: PathBuf,
        outcome: ClipOutcome,
    },
    JellyfinDone {
        operation: JellyfinOperation,
        result: Result<String, String>,
    },
}

/// Editable text fields backing the BatchRule editor UI so users can type smoothly.
#[derive(Debug, Clone)]
pub struct RuleFormDraft {
    pub name: String,
    pub keep_audio_csv: String,
    pub keep_subs_csv: String,
    pub remove_audio_csv: String,
    pub remove_subs_csv: String,
    pub drop_unmatched_audio: bool,
    pub drop_unmatched_subs: bool,
    pub drop_bitmap_subs: bool,
    pub remap_from: String,
    pub remap_to: String,
    /// Remaps beyond the one the form can edit; they survive a round trip.
    extra_remaps: BTreeMap<String, String>,
    pub audio_order_csv: String,
    pub sub_order_csv: String,
    pub default_audio_lang: String,
    pub default_sub_lang: String,
    pub forced_sub_lang: String,
    pub clear_other_defaults: bool,
    pub attach_external_subs: bool,
    pub ext_sub_default_lang: String,
    pub keep_backup: bool,
}

impl RuleFormDraft {
    pub fn from_rule(rule: &BatchRule) -> Self {
        let (remap_from, remap_to) = rule
            .remap_languages
            .iter()
            .next()
            .map(|(k, v)| (k.clone(), v.clone()))
            .unwrap_or_default();
        Self {
            name: rule.name.clone(),
            keep_audio_csv: rule.keep_audio_languages.join(", "),
            keep_subs_csv: rule.keep_subtitle_languages.join(", "),
            remove_audio_csv: rule.remove_audio_languages.join(", "),
            remove_subs_csv: rule.remove_subtitle_languages.join(", "),
            drop_unmatched_audio: rule.drop_unmatched_audio,
            drop_unmatched_subs: rule.drop_unmatched_subtitles,
            drop_bitmap_subs: rule.drop_bitmap_subtitles,
            remap_from,
            remap_to,
            extra_remaps: rule
                .remap_languages
                .iter()
                .skip(1)
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            audio_order_csv: rule.preferred_audio_order.join(", "),
            sub_order_csv: rule.preferred_subtitle_order.join(", "),
            default_audio_lang: rule.default_audio_language.clone().unwrap_or_default(),
            default_sub_lang: rule.default_subtitle_language.clone().unwrap_or_default(),
            forced_sub_lang: rule.forced_subtitle_language.clone().unwrap_or_default(),
            clear_other_defaults: rule.clear_other_defaults,
            attach_external_subs: rule.attach_external_subtitles,
            ext_sub_default_lang: rule.external_subtitle_default_language.clone(),
            keep_backup: rule.keep_backup,
        }
    }

    pub fn to_rule(&self, base: &BatchRule) -> BatchRule {
        let mut rule = base.clone();
        rule.name = self.name.trim().to_string();
        rule.keep_audio_languages = split_csv(&self.keep_audio_csv);
        rule.keep_subtitle_languages = split_csv(&self.keep_subs_csv);
        rule.remove_audio_languages = split_csv(&self.remove_audio_csv);
        rule.remove_subtitle_languages = split_csv(&self.remove_subs_csv);
        rule.drop_unmatched_audio = self.drop_unmatched_audio;
        rule.drop_unmatched_subtitles = self.drop_unmatched_subs;
        rule.drop_bitmap_subtitles = self.drop_bitmap_subs;
        rule.remap_languages = self.extra_remaps.clone();
        if !self.remap_from.trim().is_empty() && !self.remap_to.trim().is_empty() {
            rule.remap_languages.insert(
                self.remap_from.trim().to_string(),
                self.remap_to.trim().to_string(),
            );
        }
        rule.preferred_audio_order = split_csv(&self.audio_order_csv);
        rule.preferred_subtitle_order = split_csv(&self.sub_order_csv);
        rule.default_audio_language = opt_str(&self.default_audio_lang);
        rule.default_subtitle_language = opt_str(&self.default_sub_lang);
        rule.forced_subtitle_language = opt_str(&self.forced_sub_lang);
        rule.clear_other_defaults = self.clear_other_defaults;
        rule.attach_external_subtitles = self.attach_external_subs;
        rule.external_subtitle_default_language = if self.ext_sub_default_lang.trim().is_empty() {
            "und".to_string()
        } else {
            self.ext_sub_default_lang.trim().to_string()
        };
        rule.keep_backup = self.keep_backup;
        rule
    }

    /// Whether the plan keeps this audio language. Without a keep list every
    /// language stays unless it was unticked.
    pub fn keeps_audio_lang(&self, lang: &str) -> bool {
        keeps_language(
            &self.keep_audio_csv,
            self.drop_unmatched_audio,
            &self.remove_audio_csv,
            lang,
        )
    }

    pub fn keeps_subs_lang(&self, lang: &str) -> bool {
        keeps_language(
            &self.keep_subs_csv,
            self.drop_unmatched_subs,
            &self.remove_subs_csv,
            lang,
        )
    }

    /// Tick or untick an audio language. Languages already present in the rule
    /// are kept even if the current folder does not contain them.
    pub fn set_keep_audio_lang(&mut self, lang: &str, keep: bool) {
        set_language(
            &mut self.keep_audio_csv,
            self.drop_unmatched_audio,
            &mut self.remove_audio_csv,
            lang,
            keep,
        );
    }

    /// Tick or untick a subtitle language.
    pub fn set_keep_subs_lang(&mut self, lang: &str, keep: bool) {
        set_language(
            &mut self.keep_subs_csv,
            self.drop_unmatched_subs,
            &mut self.remove_subs_csv,
            lang,
            keep,
        );
    }
}

fn csv_has_language(csv: &str, lang: &str) -> bool {
    let target = normalize_language(lang);
    split_csv(csv)
        .iter()
        .any(|l| normalize_language(l) == target)
}

fn keeps_language(keep_csv: &str, drop_unmatched: bool, remove_csv: &str, lang: &str) -> bool {
    let has_keep_list = drop_unmatched && !split_csv(keep_csv).is_empty();
    !csv_has_language(remove_csv, lang) && (!has_keep_list || csv_has_language(keep_csv, lang))
}

fn set_language(
    keep_csv: &mut String,
    drop_unmatched: bool,
    remove_csv: &mut String,
    lang: &str,
    keep: bool,
) {
    *remove_csv = update_language_csv(remove_csv, lang, !keep);
    let has_keep_list = drop_unmatched && !split_csv(keep_csv).is_empty();
    if !has_keep_list {
        return;
    }
    let next = update_language_csv(keep_csv, lang, keep);
    // An empty keep list means "keep everything", so the last language stays
    // listed and the remove list takes it out.
    if !next.is_empty() {
        *keep_csv = next;
    }
}

fn update_language_csv(csv: &str, lang: &str, keep: bool) -> String {
    let mut langs = split_csv(csv);
    let target = normalize_language(lang);
    let existing = langs.iter().position(|l| normalize_language(l) == target);
    if keep {
        if existing.is_none() {
            langs.push(target);
        }
    } else if let Some(idx) = existing {
        langs.remove(idx);
    }
    langs.join(", ")
}

fn split_csv(raw: &str) -> Vec<String> {
    raw.split([',', ';', ' '])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn opt_str(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

#[derive(Debug, Clone, PartialEq)]
struct FilterCacheKey {
    entries_rev: u64,
    search: String,
    status: StatusFilter,
    sort: SortColumn,
    asc: bool,
}

fn default_subtitle_target(media: &MediaFile) -> Option<SubtitleTarget> {
    if let Some((idx, _)) = media
        .subtitle_tracks
        .iter()
        .enumerate()
        .find(|(_, s)| !s.is_bitmap)
    {
        return Some(SubtitleTarget::Internal {
            sub_index: idx as u32,
        });
    }
    if let Some((idx, _)) = media.subtitle_tracks.iter().enumerate().next() {
        return Some(SubtitleTarget::Internal {
            sub_index: idx as u32,
        });
    }
    media
        .external_subtitles
        .first()
        .map(|ext| SubtitleTarget::External {
            path: ext.path.clone(),
        })
}

fn target_is_valid(media: &MediaFile, target: &SubtitleTarget) -> bool {
    match target {
        SubtitleTarget::Internal { sub_index } => {
            (*sub_index as usize) < media.subtitle_tracks.len()
        }
        SubtitleTarget::External { path } => {
            media.external_subtitles.iter().any(|ext| &ext.path == path)
        }
    }
}

pub struct AppState {
    pub tx: Sender<BgEvent>,
    pub rx: Receiver<BgEvent>,

    pub tools: Option<ToolAvailability>,

    pub folder_input: String,
    /// The folder `entries` came from.
    pub current_folder: Option<PathBuf>,
    /// The folder being scanned. It becomes `current_folder` only if the scan
    /// finishes, so cancelling keeps the list that was already loaded.
    pub pending_scan_folder: Option<PathBuf>,
    /// Files in `current_folder` changed while another folder was being
    /// scanned; it needs a rescan if that scan is cancelled.
    current_folder_stale: bool,
    pub entries: Vec<FileEntry>,
    pub scan_errors: Vec<(PathBuf, String)>,
    pub scan_elapsed_ms: Option<u128>,
    pub scan_cache_hits: usize,

    pub is_scanning: bool,
    pub scan_progress: Option<ScanProgress>,
    pub scan_cancel: Option<Arc<AtomicBool>>,
    /// Identifies the running scan, so events of a replaced one are ignored.
    scan_id: u64,
    /// File to select when the scan of its folder finishes.
    pending_select: Option<PathBuf>,

    pub profiles: Vec<DirectPlayProfile>,
    pub selected_profile_idx: usize,

    pub search_query: String,
    pub focus_search: bool,
    pub status_filter: StatusFilter,

    pub entries_rev: u64,
    pub sort_column: SortColumn,
    pub sort_asc: bool,
    pub cached_filtered_indices: Vec<usize>,
    filter_cache_key: Option<FilterCacheKey>,
    pub scroll_to_active: bool,

    pub active_file_path: Option<PathBuf>,
    pub checked_paths: HashSet<PathBuf>,
    pub right_tab: RightTab,

    pub rule: BatchRule,
    pub rule_draft: RuleFormDraft,
    pub dry_run_plans: Vec<FilePlan>,
    pub plans_dirty: bool,
    pub batch_workers: usize,

    pub is_remuxing: bool,
    pub remux_cancel: Option<Arc<AtomicBool>>,
    pub remux_progress_text: String,
    pub remux_progress_frac: f32,
    pub remux_current_file: String,
    pub remux_current_fraction: f32,
    pub remux_current_index: usize,
    pub remux_total: usize,
    pub remux_stage: String,
    pub remux_outcomes: Vec<RemuxOutcome>,
    pub expanded_log_idx: Option<usize>,
    pub pending_apply_without_backup: Option<PendingNoBackupApply>,

    // --- Backups on disk in the current folder, whoever made them ---
    /// Newest backup of every file, the only one that can be restored.
    pub folder_restore_backups: Vec<BackupEntry>,
    /// Every backup, older numbered ones included.
    pub folder_all_backups: Vec<BackupEntry>,
    /// A restore or a cleanup is running.
    pub backups_busy: bool,
    pub pending_restore_folder_backups: bool,
    pub pending_prune_folder_backups: bool,
    backups_loading: bool,
    backups_request_id: u64,

    pub toast_message: Option<(String, bool)>,
    pub toasts: ToastStack,
    /// The language changed and the window title still has the old one.
    pub title_dirty: bool,
    pub show_jellyfin_dialog: bool,

    // --- Phase 2: waveform + subtitle sync panel ---
    pub show_sync_panel: bool,
    pub sync_file_path: Option<PathBuf>,
    pub sync_audio_stream_index: u32,
    pub sync_target: Option<SubtitleTarget>,
    pub sync_doc: Option<SubtitleDocument>,
    pub sync_doc_key: Option<String>,
    pub sync_doc_loading_key: Option<String>,
    pub sync_doc_failed_key: Option<String>,
    pub sync_doc_error: Option<String>,
    sync_doc_job_id: u64,
    pub sync_offset_ms: i64,
    pub sync_offset_text: String,
    pub waveform: Option<WaveformData>,
    /// Precomputed max-pool LOD levels of `waveform.peaks` (2x, 4x, 8x…).
    /// Avoids rescanning millions of peaks on every waveform repaint.
    pub waveform_lod: Vec<Vec<f32>>,
    pub waveform_key: Option<(PathBuf, u32)>,
    pub waveform_loading_key: Option<(PathBuf, u32)>,
    pub waveform_failed_key: Option<(PathBuf, u32)>,
    pub waveform_cancel: Option<Arc<AtomicBool>>,
    pub waveform_progress: f32,
    pub waveform_error: Option<String>,
    waveform_job_id: u64,
    pub waveform_peaks_per_sec: u32,
    pub sync_view_start_ms: f64,
    pub sync_view_span_ms: f64,
    pub sync_cursor_ms: i64,
    pub sync_drag_mode: Option<SyncDragMode>,
    pub sync_drag_remainder_ms: f64,
    pub sync_auto_running: bool,
    pub sync_auto_proposal: Option<AutoAlignProposal>,
    pub sync_auto_error: Option<String>,
    sync_auto_job_id: u64,
    pub sync_apply_running: bool,
    sync_apply_job_id: u64,
    pub sync_last_result: Option<(String, bool)>,
    sync_near_key: Option<String>,
    sync_near_offset_ms: i64,
    sync_near_cursor_ms: i64,
    pub sync_near_cues: Vec<SubtitleCue>,

    // --- Phase 3: quick preview ---
    pub show_preview: bool,
    pub preview_ms: u64,
    pub preview_request_id: u64,
    pub preview_in_flight: bool,
    pub preview_requested_ms: Option<u64>,
    pub preview_error: Option<String>,
    pub preview_error_ms: Option<u64>,
    pub preview_scrubbing: bool,
    pub preview_last_scrub_at: Option<Instant>,
    pub preview_frame: Option<PreviewFrame>,
    pub preview_frame_tex: Option<egui::TextureHandle>,
    pub preview_tex_ms: u64,
    pub preview_tex_path: Option<PathBuf>,
    pub preview_cancel: Option<Arc<AtomicBool>>,
    pub preview_audio_running: bool,
    preview_audio_job_id: u64,
    pub preview_audio_msg: Option<(String, bool)>,

    // --- Phase 3: clips ---
    pub clip_in_ms: Option<u64>,
    pub clip_out_ms: Option<u64>,
    pub clip_in_text: String,
    pub clip_out_text: String,
    pub clip_preset: ClipPreset,
    pub clip_audio_idx: Option<u32>,
    pub clip_output_path: String,
    pub clip_output_auto: bool,
    pub clip_exporting: bool,
    clip_job_id: u64,
    pub clip_cancel: Option<Arc<AtomicBool>>,
    pub clip_progress: f32,
    pub clip_stage: String,
    pub clip_last_outcome: Option<ClipOutcome>,

    // --- Jellyfin hook ---
    /// Saved settings, the only ones used outside the dialog.
    pub jellyfin: JellyfinConfig,
    /// What the open dialog shows; it reaches `jellyfin` only through Save.
    pub jellyfin_draft: JellyfinConfig,
    pub jellyfin_draft_library_id: String,
    pub jellyfin_api_key_visible: bool,
    pub jellyfin_busy: bool,
    pub jellyfin_status: Option<(String, bool)>,
    pub jellyfin_op_in_flight: Option<JellyfinOperation>,
}

impl AppState {
    /// `initial_path` is a folder to open, or a video to open and select.
    pub fn new(initial_path: Option<PathBuf>) -> Self {
        let (tx, rx) = mpsc::channel();

        // PATH-only probe: avoids spawning a worker thread and 4 version subprocesses at startup.
        let tools = Some(ToolAvailability::detect_fast());

        let profiles = builtin_profiles();
        let default_profile_idx = profiles
            .iter()
            .position(|p| p.id == "generic_tv")
            .unwrap_or(0);
        let rule = BatchRule::default();
        let rule_draft = RuleFormDraft::from_rule(&rule);
        let jellyfin = load_jellyfin_config();

        let mut state = Self {
            tx,
            rx,
            tools,
            folder_input: initial_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            current_folder: None,
            pending_scan_folder: None,
            current_folder_stale: false,
            entries: Vec::new(),
            scan_errors: Vec::new(),
            scan_elapsed_ms: None,
            scan_cache_hits: 0,
            is_scanning: false,
            scan_progress: None,
            scan_cancel: None,
            scan_id: 0,
            pending_select: None,
            profiles,
            selected_profile_idx: default_profile_idx,
            search_query: String::new(),
            focus_search: false,
            status_filter: StatusFilter::All,
            entries_rev: 0,
            sort_column: SortColumn::Name,
            sort_asc: true,
            cached_filtered_indices: Vec::new(),
            filter_cache_key: None,
            scroll_to_active: false,
            active_file_path: None,
            checked_paths: HashSet::new(),
            right_tab: RightTab::Inspector,
            rule,
            rule_draft,
            dry_run_plans: Vec::new(),
            plans_dirty: true,
            batch_workers: 2,
            is_remuxing: false,
            remux_cancel: None,
            remux_progress_text: String::new(),
            remux_progress_frac: 0.0,
            remux_current_file: String::new(),
            remux_current_fraction: 0.0,
            remux_current_index: 0,
            remux_total: 0,
            remux_stage: String::new(),
            remux_outcomes: Vec::new(),
            expanded_log_idx: None,
            pending_apply_without_backup: None,
            folder_restore_backups: Vec::new(),
            folder_all_backups: Vec::new(),
            backups_busy: false,
            pending_restore_folder_backups: false,
            pending_prune_folder_backups: false,
            backups_loading: false,
            backups_request_id: 0,
            toast_message: None,
            toasts: ToastStack::default(),
            title_dirty: false,
            show_jellyfin_dialog: false,
            show_sync_panel: false,
            sync_file_path: None,
            sync_audio_stream_index: 0,
            sync_target: None,
            sync_doc: None,
            sync_doc_key: None,
            sync_doc_loading_key: None,
            sync_doc_failed_key: None,
            sync_doc_error: None,
            sync_doc_job_id: 0,
            sync_offset_ms: 0,
            sync_offset_text: "0".to_string(),
            waveform: None,
            waveform_lod: Vec::new(),
            waveform_key: None,
            waveform_loading_key: None,
            waveform_failed_key: None,
            waveform_cancel: None,
            waveform_progress: 0.0,
            waveform_error: None,
            waveform_job_id: 0,
            waveform_peaks_per_sec: 25,
            sync_view_start_ms: 0.0,
            sync_view_span_ms: 60_000.0,
            sync_cursor_ms: 0,
            sync_drag_mode: None,
            sync_drag_remainder_ms: 0.0,
            sync_auto_running: false,
            sync_auto_proposal: None,
            sync_auto_error: None,
            sync_auto_job_id: 0,
            sync_apply_running: false,
            sync_apply_job_id: 0,
            sync_last_result: None,
            sync_near_key: None,
            sync_near_offset_ms: 0,
            sync_near_cursor_ms: 0,
            sync_near_cues: Vec::new(),
            show_preview: false,
            preview_ms: 0,
            preview_request_id: 0,
            preview_in_flight: false,
            preview_requested_ms: None,
            preview_error: None,
            preview_error_ms: None,
            preview_scrubbing: false,
            preview_last_scrub_at: None,
            preview_frame: None,
            preview_frame_tex: None,
            preview_tex_ms: 0,
            preview_tex_path: None,
            preview_cancel: None,
            preview_audio_running: false,
            preview_audio_job_id: 0,
            preview_audio_msg: None,
            clip_in_ms: None,
            clip_out_ms: None,
            clip_in_text: String::new(),
            clip_out_text: String::new(),
            clip_preset: ClipPreset::LosslessCopy,
            clip_audio_idx: None,
            clip_output_path: String::new(),
            clip_output_auto: true,
            clip_exporting: false,
            clip_job_id: 0,
            clip_cancel: None,
            clip_progress: 0.0,
            clip_stage: String::new(),
            clip_last_outcome: None,
            jellyfin_draft: jellyfin.clone(),
            jellyfin_draft_library_id: jellyfin.library_id.clone().unwrap_or_default(),
            jellyfin,
            jellyfin_api_key_visible: false,
            jellyfin_busy: false,
            jellyfin_status: None,
            jellyfin_op_in_flight: None,
        };

        if let Some(path) = initial_path {
            state.open_path(path);
        }
        state
    }

    pub fn active_profile(&self) -> &DirectPlayProfile {
        &self.profiles[self
            .selected_profile_idx
            .min(self.profiles.len().saturating_sub(1))]
    }

    /// A job that writes, replaces or deletes files is running.
    pub fn has_mutating_job(&self) -> bool {
        self.is_remuxing || self.backups_busy || self.sync_apply_running || self.clip_exporting
    }

    /// Why no job that touches files can start now, for tooltips and messages.
    pub fn mutation_blocked_reason(&self) -> Option<&'static str> {
        if !self.has_mutating_job() && !self.is_scanning {
            return None;
        }
        Some(if self.is_remuxing {
            ts!(
                "Espera a que termine el lote en curso.",
                "Wait for the running batch to finish."
            )
        } else if self.backups_busy {
            ts!(
                "Espera a que terminen las copias de seguridad.",
                "Wait for the backups to finish."
            )
        } else if self.sync_apply_running {
            ts!(
                "Espera a que se guarde el desplazamiento de subtítulos.",
                "Wait for the subtitle offset to be saved."
            )
        } else if self.clip_exporting {
            ts!(
                "Espera a que termine de exportarse el clip.",
                "Wait for the clip export to finish."
            )
        } else {
            ts!(
                "Espera a que termine el escaneo de la carpeta.",
                "Wait for the folder scan to finish."
            )
        })
    }

    /// Guard for every job that touches files: says why and returns true when
    /// it must not start.
    fn reject_mutating_job(&mut self) -> bool {
        let Some(reason) = self.mutation_blocked_reason() else {
            return false;
        };
        self.toast_message = Some((reason.into(), true));
        true
    }

    /// A dialog is open, so the window behind it must not react to input.
    pub fn has_modal_open(&self) -> bool {
        self.show_preview
            || self.show_jellyfin_dialog
            || self.pending_apply_without_backup.is_some()
            || self.pending_restore_folder_backups
            || self.pending_prune_folder_backups
    }

    /// The rule, the selection or the files changed: plan again, and withdraw a
    /// confirmation that was about the previous plan.
    pub fn mark_plans_dirty(&mut self) {
        self.plans_dirty = true;
        self.pending_apply_without_backup = None;
    }

    /// Switch the interface language and rebuild every text already computed.
    pub fn set_language(&mut self, lang: muxdesk_core::i18n::Lang) {
        if let Err(err) = muxdesk_core::i18n::save_lang(lang) {
            self.toast_message = Some((
                tr!("No se pudo guardar: {err}", "Could not save: {err}"),
                true,
            ));
        }
        for fresh in builtin_profiles() {
            if let Some(slot) = self.profiles.iter_mut().find(|p| p.id == fresh.id) {
                *slot = fresh;
            }
        }
        self.reevaluate_all_directplay();
        self.title_dirty = true;
        self.mark_plans_dirty();
    }

    pub fn reevaluate_all_directplay(&mut self) {
        let profile = self.active_profile().clone();
        for entry in &mut self.entries {
            entry.report = evaluate_directplay(&entry.media, &profile);
        }
        self.entries_rev = self.entries_rev.wrapping_add(1);
    }

    /// Recompute the filtered + sorted row index cache only when relevant inputs change.
    pub fn ensure_filtered_cache(&mut self) {
        let needs_recompute = match &self.filter_cache_key {
            Some(key) => {
                key.entries_rev != self.entries_rev
                    || key.search != self.search_query
                    || key.status != self.status_filter
                    || key.sort != self.sort_column
                    || key.asc != self.sort_asc
            }
            None => true,
        };
        if !needs_recompute {
            return;
        }

        let q = self.search_query.trim().to_ascii_lowercase();
        self.cached_filtered_indices.clear();
        for (idx, entry) in self.entries.iter().enumerate() {
            let status_ok = match self.status_filter {
                StatusFilter::All => true,
                StatusFilter::DirectPlay => entry.report.status == CompatStatus::DirectPlay,
                StatusFilter::DirectStream => entry.report.status == CompatStatus::DirectStream,
                StatusFilter::Transcode => entry.report.status == CompatStatus::Transcode,
                StatusFilter::Unknown => entry.report.status == CompatStatus::Unknown,
            };
            if !status_ok {
                continue;
            }
            if !q.is_empty() {
                let matches = entry.media.file_name.to_ascii_lowercase().contains(&q)
                    || entry
                        .media
                        .primary_video_summary()
                        .to_ascii_lowercase()
                        .contains(&q)
                    || entry
                        .media
                        .audio_summary()
                        .to_ascii_lowercase()
                        .contains(&q)
                    || entry
                        .media
                        .subtitle_summary()
                        .to_ascii_lowercase()
                        .contains(&q);
                if !matches {
                    continue;
                }
            }
            self.cached_filtered_indices.push(idx);
        }

        let entries = &self.entries;
        let sort = self.sort_column;
        let asc = self.sort_asc;
        self.cached_filtered_indices.sort_by(|&a, &b| {
            let ea = &entries[a];
            let eb = &entries[b];
            let ord = match sort {
                SortColumn::Name => ea
                    .media
                    .file_name
                    .to_ascii_lowercase()
                    .cmp(&eb.media.file_name.to_ascii_lowercase()),
                SortColumn::Duration => ea
                    .media
                    .duration_ms
                    .unwrap_or(0)
                    .cmp(&eb.media.duration_ms.unwrap_or(0)),
                SortColumn::Size => ea.media.size_bytes.cmp(&eb.media.size_bytes),
                SortColumn::Video => ea
                    .media
                    .primary_video_summary()
                    .to_ascii_lowercase()
                    .cmp(&eb.media.primary_video_summary().to_ascii_lowercase()),
                SortColumn::Status => {
                    status_rank(ea.report.status).cmp(&status_rank(eb.report.status))
                }
            };
            let ord = if asc { ord } else { ord.reverse() };
            ord.then_with(|| {
                ea.media
                    .file_name
                    .to_ascii_lowercase()
                    .cmp(&eb.media.file_name.to_ascii_lowercase())
            })
        });

        self.filter_cache_key = Some(FilterCacheKey {
            entries_rev: self.entries_rev,
            search: self.search_query.clone(),
            status: self.status_filter,
            sort: self.sort_column,
            asc: self.sort_asc,
        });
    }

    pub fn navigate_selection(&mut self, delta: i32) {
        self.ensure_filtered_cache();
        if self.cached_filtered_indices.is_empty() {
            return;
        }
        let current_pos = self.active_file_path.as_ref().and_then(|p| {
            self.cached_filtered_indices
                .iter()
                .position(|&idx| &self.entries[idx].media.path == p)
        });
        let next_pos = match current_pos {
            Some(pos) => {
                (pos as i32 + delta).clamp(0, self.cached_filtered_indices.len() as i32 - 1)
            }
            None => {
                if delta >= 0 {
                    0
                } else {
                    self.cached_filtered_indices.len() as i32 - 1
                }
            }
        } as usize;
        let idx = self.cached_filtered_indices[next_pos];
        let path = self.entries[idx].media.path.clone();
        self.select_active_path(path);
        self.scroll_to_active = true;
    }

    pub fn select_active_path(&mut self, path: PathBuf) {
        if self.active_file_path.as_ref() == Some(&path) {
            return;
        }
        self.active_file_path = Some(path);
        self.mark_plans_dirty();
        self.reset_file_scoped_state();
    }

    /// Select a file the person opened by name, making sure the table shows it.
    fn select_opened_file(&mut self, path: PathBuf) {
        self.select_active_path(path);
        self.ensure_filtered_cache();
        let visible = self
            .cached_filtered_indices
            .iter()
            .any(|&idx| Some(&self.entries[idx].media.path) == self.active_file_path.as_ref());
        if !visible {
            self.search_query.clear();
            self.status_filter = StatusFilter::All;
        }
        self.scroll_to_active = true;
    }

    pub fn active_entry(&self) -> Option<&FileEntry> {
        let path = self.active_file_path.as_ref()?;
        self.entries.iter().find(|e| &e.media.path == path)
    }

    /// Reset transient per-file UI/background state when the active file changes.
    fn reset_file_scoped_state(&mut self) {
        self.clear_preview_frame();
        self.preview_ms = 0;
        self.forget_preview_audio();

        self.clip_audio_idx = None;
        self.clip_last_outcome = None;
        self.clip_output_auto = true;
        let duration = self.active_entry().and_then(|e| e.media.duration_ms);
        self.clip_in_ms = Some(0);
        self.clip_in_text = format_timecode(0);
        if let Some(dur) = duration {
            self.clip_out_ms = Some(dur);
            self.clip_out_text = format_timecode(dur);
        } else {
            self.clip_out_ms = None;
            self.clip_out_text.clear();
        }
        self.update_clip_output_suggestion();
    }

    pub fn start_folder_picker(&self) {
        let tx = self.tx.clone();
        thread::spawn(move || {
            if let Some(dir) = rfd::FileDialog::new()
                .set_title(ts!("Abrir carpeta de vídeos", "Open video folder"))
                .pick_folder()
            {
                let _ = tx.send(BgEvent::FolderPicked(dir));
            }
        });
    }

    pub fn start_load_profile_dialog(&self) {
        let tx = self.tx.clone();
        thread::spawn(move || {
            if let Some(path) = rfd::FileDialog::new()
                .set_title(ts!(
                    "Cargar perfil DirectPlay (TOML/JSON)",
                    "Load DirectPlay profile (TOML/JSON)"
                ))
                .add_filter(ts!("Perfiles", "Profiles"), &["toml", "json"])
                .pick_file()
            {
                let res = load_profile_from_file(&path);
                let _ = tx.send(BgEvent::ProfileLoaded(res));
            }
        });
    }

    pub fn start_load_rule_dialog(&self) {
        let tx = self.tx.clone();
        thread::spawn(move || {
            if let Some(path) = rfd::FileDialog::new()
                .set_title(ts!(
                    "Cargar regla por lote (TOML/JSON)",
                    "Load batch rule (TOML/JSON)"
                ))
                .add_filter(ts!("Reglas", "Rules"), &["toml", "json"])
                .pick_file()
            {
                let res = BatchRule::load_from_file(&path);
                let _ = tx.send(BgEvent::RuleLoaded(res));
            }
        });
    }

    pub fn save_rule_dialog(&mut self) {
        self.sync_rule_from_draft();
        let tx = self.tx.clone();
        let toml_str = match self.rule.to_toml_pretty() {
            Ok(toml_str) => toml_str,
            Err(err) => {
                let _ = tx.send(BgEvent::RuleSaved(Err(err)));
                return;
            }
        };
        thread::spawn(move || {
            if let Some(path) = rfd::FileDialog::new()
                .set_title(ts!(
                    "Guardar regla por lote (TOML)",
                    "Save batch rule (TOML)"
                ))
                .set_file_name("regla-muxdesk.toml")
                .add_filter("TOML", &["toml"])
                .save_file()
            {
                let _ = tx.send(BgEvent::RuleSaved(write_rule_file(path, &toml_str)));
            }
        });
    }

    /// Open a folder, or the folder of a video and select that video.
    pub fn open_path(&mut self, path: PathBuf) {
        // `movie.mkv` alone has an empty parent, which cannot be scanned.
        let path = std::path::absolute(&path).unwrap_or(path);
        match path.parent() {
            Some(folder) if path.is_file() => {
                self.start_scan(folder.to_path_buf());
                self.pending_select = Some(path);
            }
            _ => self.start_scan(path),
        }
    }

    pub fn start_scan(&mut self, dir: PathBuf) {
        if !dir.exists() {
            self.toast_message = Some((
                tr!(
                    "La ruta no existe: {}",
                    "Path does not exist: {}",
                    dir.display()
                ),
                true,
            ));
            return;
        }
        if let Some(prev) = self.scan_cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        self.pending_restore_folder_backups = false;
        self.pending_prune_folder_backups = false;
        self.pending_apply_without_backup = None;
        if self.current_folder.as_ref() != Some(&dir) {
            // The backups belong to the folder that is being left. They are
            // listed again if this scan is cancelled.
            self.folder_restore_backups.clear();
            self.folder_all_backups.clear();
            self.backups_loading = false;
            self.backups_request_id = self.backups_request_id.wrapping_add(1);
        }
        // Refreshing the same folder still owes the selection.
        self.pending_select
            .take_if(|file| !file.parent().is_some_and(|p| paths_match(p, &dir)));
        self.pending_scan_folder = Some(dir.clone());
        self.is_scanning = true;
        self.scan_id = self.scan_id.wrapping_add(1);
        let scan_id = self.scan_id;
        self.scan_progress = None;

        let cancel = Arc::new(AtomicBool::new(false));
        self.scan_cancel = Some(cancel.clone());
        let tx = self.tx.clone();
        let allow_ffprobe = self
            .tools
            .as_ref()
            .map(|t| t.ffprobe.available)
            .unwrap_or(false);

        thread::spawn(move || {
            let cache = MetadataCache::open_default().ok();
            let opts = ScanOptions {
                recursive: true,
                use_cache: true,
                allow_ffprobe_fallback: allow_ffprobe,
                ..Default::default()
            };
            let tx_prog = tx.clone();
            let res = scan_directory(
                &dir,
                &opts,
                cache.as_ref(),
                Some(&cancel),
                Some(&move |progress| {
                    let _ = tx_prog.send(BgEvent::ScanProgress { scan_id, progress });
                }),
            );
            let _ = tx.send(BgEvent::ScanFinished {
                scan_id,
                root: res.root,
                files: res.files,
                errors: res.errors,
                cache_hits: res.cache_hits,
                elapsed_ms: res.elapsed_ms,
                cancelled: res.cancelled,
            });
        });
    }

    /// Scan again whatever folder is open, or being opened.
    pub fn refresh_folder(&mut self) {
        let folder = self.pending_scan_folder.as_ref();
        if let Some(dir) = folder.or(self.current_folder.as_ref()).cloned() {
            self.start_scan(dir);
        }
    }

    /// A job changed files in `folder`: list them again if it is still open.
    /// Never replaces the scan of another folder the person is opening.
    fn rescan_if_open(&mut self, folder: Option<&PathBuf>) {
        let Some(folder) = folder else {
            return;
        };
        if self
            .pending_scan_folder
            .as_ref()
            .is_some_and(|p| p != folder)
        {
            self.current_folder_stale |= self.current_folder.as_ref() == Some(folder);
        } else if self.pending_scan_folder.is_some() || self.current_folder.as_ref() == Some(folder)
        {
            self.start_scan(folder.clone());
        }
    }

    pub fn cancel_scan(&mut self) {
        if let Some(cancel) = &self.scan_cancel {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn sync_rule_from_draft(&mut self) {
        self.rule = self.rule_draft.to_rule(&self.rule);
        self.mark_plans_dirty();
    }

    pub fn recompute_dry_run_if_needed(&mut self) {
        if !self.plans_dirty {
            return;
        }
        self.plans_dirty = false;
        let targets: Vec<&MediaFile> = if !self.checked_paths.is_empty() {
            self.entries
                .iter()
                .filter(|e| self.checked_paths.contains(&e.media.path))
                .map(|e| &e.media)
                .collect()
        } else if let Some(active) = self.active_entry() {
            vec![&active.media]
        } else {
            Vec::new()
        };

        self.dry_run_plans = targets
            .into_iter()
            .map(|m| plan_file(m, &self.rule))
            .collect();
    }

    /// Ask before a batch that deletes the originals for good.
    pub fn request_apply_without_backup(&mut self) {
        self.sync_rule_from_draft();
        self.recompute_dry_run_if_needed();
        let file_count = self.dry_run_plans.iter().filter(|p| p.has_changes).count();
        if file_count > 0
            && !self.reject_mutating_job()
            && let Some(folder) = self.current_folder.clone()
        {
            self.pending_apply_without_backup = Some(PendingNoBackupApply { folder, file_count });
        }
    }

    /// The person confirmed. Nothing starts unless the batch is still the one
    /// the question was about.
    pub fn confirm_apply_without_backup(&mut self) {
        let Some(asked) = self.pending_apply_without_backup.take() else {
            return;
        };
        self.sync_rule_from_draft();
        self.recompute_dry_run_if_needed();
        let file_count = self.dry_run_plans.iter().filter(|p| p.has_changes).count();
        if self.current_folder.as_ref() == Some(&asked.folder) && file_count == asked.file_count {
            self.start_batch_remux();
        } else {
            self.toast_message = Some((
                ts!(
                    "El lote cambió desde la pregunta. Revísalo y vuelve a aplicar.",
                    "The batch changed since the question. Check it and apply again."
                )
                .into(),
                true,
            ));
        }
    }

    pub fn start_batch_remux(&mut self) {
        if self.reject_mutating_job() {
            return;
        }
        self.sync_rule_from_draft();
        self.recompute_dry_run_if_needed();

        let plans: Vec<FilePlan> = self
            .dry_run_plans
            .iter()
            .filter(|p| p.has_changes)
            .cloned()
            .collect();

        if plans.is_empty() {
            self.toast_message = Some((
                ts!(
                    "No hay cambios pendientes en los archivos seleccionados.",
                    "The selected files have no pending changes."
                )
                .into(),
                false,
            ));
            return;
        }

        let Some(tools) = self.tools.clone() else {
            self.toast_message = Some((
                ts!(
                    "Esperando detección de herramientas...",
                    "Waiting for tool detection..."
                )
                .into(),
                true,
            ));
            return;
        };

        self.is_remuxing = true;
        self.remux_outcomes.clear();
        self.expanded_log_idx = None;
        self.remux_progress_frac = 0.0;
        self.remux_current_file.clear();
        self.remux_current_fraction = 0.0;
        self.remux_current_index = 0;
        self.remux_total = plans.len();
        self.remux_stage.clear();
        self.remux_progress_text = tr!(
            "Iniciando lote ({} archivos)...",
            "Starting batch ({} files)...",
            plans.len()
        );

        let cancel = Arc::new(AtomicBool::new(false));
        self.remux_cancel = Some(cancel.clone());
        let tx = self.tx.clone();
        let keep_backup = self.rule.keep_backup;
        let workers = self.batch_workers.clamp(1, 4);

        thread::spawn(move || {
            let cache = MetadataCache::open_default().ok();
            let opts = RemuxOptions {
                keep_backup,
                dry_run: false,
                force_engine: None,
            };
            let total = plans.len();
            let tx_prog = tx.clone();
            let outcomes = execute_batch_plans(
                &plans,
                &tools,
                &opts,
                cache.as_ref(),
                Some(cancel.as_ref()),
                Some(&move |idx, tot, p| {
                    let overall = ((idx.saturating_sub(1)) as f32 + p.fraction) / tot.max(1) as f32;
                    let _ = tx_prog.send(BgEvent::RemuxFileProgress {
                        index: idx,
                        total: tot,
                        file_name: p.file_name,
                        fraction: overall.clamp(0.0, 1.0),
                        file_fraction: p.fraction.clamp(0.0, 1.0),
                        stage: p.stage,
                    });
                }),
                workers,
            );
            for outcome in outcomes {
                let _ = tx.send(BgEvent::RemuxFileOutcome(outcome));
            }
            let _ = tx.send(BgEvent::RemuxFinished {
                cancelled: cancel.load(Ordering::Relaxed),
            });
            let _ = total;
        });
    }

    pub fn cancel_remux(&mut self) {
        if let Some(c) = &self.remux_cancel {
            c.store(true, Ordering::Relaxed);
            self.remux_progress_text =
                ts!("Cancelando de forma segura...", "Cancelling safely...").to_string();
        }
    }

    /// Restore every original that still has a backup from the last batch.
    pub fn start_undo_last_batch(&mut self) {
        if self.reject_mutating_job() {
            return;
        }
        let backups: Vec<(PathBuf, PathBuf)> = self
            .remux_outcomes
            .iter()
            .filter_map(|o| Some((o.source_path.clone(), o.backup_path.clone()?)))
            .collect();
        self.spawn_restore(backups);
    }

    /// Put each `(original, backup)` back on a background thread.
    fn spawn_restore(&mut self, backups: Vec<(PathBuf, PathBuf)>) {
        if backups.is_empty() {
            return;
        }
        self.backups_busy = true;
        let folder = self.current_folder.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let cache = MetadataCache::open_default().ok();
            let mut restored = Vec::new();
            let mut failed = Vec::new();
            for (original, backup) in backups {
                match rollback_backup(&original, &backup) {
                    Ok(()) => {
                        if let Some(cache) = &cache {
                            let _ = cache.invalidate(&original);
                        }
                        restored.push(backup);
                    }
                    Err(err) => failed.push(format!("{}: {err}", file_label(&original))),
                }
            }
            let _ = tx.send(BgEvent::BackupsRestored {
                folder,
                restored,
                failed,
            });
        });
    }

    // ------------------------------------------------------------------
    // Backups on disk in the current folder
    // ------------------------------------------------------------------

    /// Look for backups in the current folder on a background thread.
    pub fn refresh_folder_backups(&mut self) {
        let Some(dir) = self.current_folder.clone() else {
            return;
        };
        self.backups_request_id = self.backups_request_id.wrapping_add(1);
        self.backups_loading = true;
        let request_id = self.backups_request_id;
        let tx = self.tx.clone();
        thread::spawn(move || {
            let _ = tx.send(BgEvent::BackupsLoaded {
                request_id,
                restorable: find_backups(&dir, true),
                all: find_all_backups(&dir, true),
            });
        });
    }

    /// Put back the newest backup of every file in the folder.
    pub fn start_restore_folder_backups(&mut self) {
        self.pending_restore_folder_backups = false;
        if self.reject_mutating_job() {
            return;
        }
        let backups = self
            .folder_restore_backups
            .iter()
            .map(|entry| (entry.original.clone(), entry.backup.clone()))
            .collect();
        self.spawn_restore(backups);
    }

    /// Delete every backup in the folder for good.
    pub fn start_prune_folder_backups(&mut self) {
        self.pending_prune_folder_backups = false;
        let Some(folder) = self.current_folder.clone() else {
            return;
        };
        if self.reject_mutating_job() || self.folder_all_backups.is_empty() {
            return;
        }
        self.backups_busy = true;
        let backups = self.folder_all_backups.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let mut deleted = Vec::new();
            let mut freed_bytes = 0;
            let mut failed = Vec::new();
            for entry in backups {
                match prune_backup(&entry) {
                    Ok(bytes) => {
                        freed_bytes += bytes;
                        deleted.push(entry.backup);
                    }
                    Err(err) => failed.push(err),
                }
            }
            let _ = tx.send(BgEvent::BackupsPruned {
                folder,
                deleted,
                freed_bytes,
                failed,
            });
        });
    }

    /// These backups are gone from disk: the last batch can no longer undo with
    /// them. Returns the outcomes that used one.
    fn forget_backups<'a>(
        &'a mut self,
        gone: &'a [PathBuf],
    ) -> impl Iterator<Item = &'a mut RemuxOutcome> {
        self.remux_outcomes.iter_mut().filter_map(|outcome| {
            outcome
                .backup_path
                .take_if(|backup| gone.contains(backup))?;
            Some(outcome)
        })
    }

    // ------------------------------------------------------------------
    // Subtitle synchronization / waveform
    // ------------------------------------------------------------------

    pub fn sync_target_key(&self) -> Option<String> {
        self.sync_target.as_ref().map(SubtitleTarget::key)
    }

    /// Drop the subtitle document and ignore the load in progress, if any.
    fn clear_sync_doc(&mut self) {
        next_id(&mut self.sync_doc_job_id);
        self.sync_doc = None;
        self.sync_doc_key = None;
        self.sync_doc_loading_key = None;
        self.sync_doc_failed_key = None;
        self.sync_doc_error = None;
        self.sync_near_key = None;
        self.sync_near_cues = Vec::new();
    }

    /// Stop the waveform worker, if any, and ignore whatever it still sends.
    fn stop_waveform_load(&mut self) {
        if let Some(prev) = self.waveform_cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        next_id(&mut self.waveform_job_id);
        self.waveform_loading_key = None;
        self.waveform_progress = 0.0;
    }

    /// Drop the waveform and stop the load in progress, if any.
    fn clear_waveform(&mut self) {
        self.stop_waveform_load();
        self.waveform = None;
        self.waveform_lod = Vec::new();
        self.waveform_key = None;
        self.waveform_failed_key = None;
        self.waveform_error = None;
    }

    /// The person pressed Cancel: do not start again until they retry.
    pub fn cancel_waveform_load(&mut self) {
        let Some(key) = self.waveform_loading_key.clone() else {
            return;
        };
        self.stop_waveform_load();
        self.waveform_failed_key = Some(key);
        self.waveform_error = Some(
            ts!(
                "Cálculo de forma de onda cancelado.",
                "Waveform computation cancelled."
            )
            .to_string(),
        );
    }

    /// A proposal only makes sense for the file, subtitle and audio it was
    /// computed from.
    fn clear_auto_align(&mut self) {
        next_id(&mut self.sync_auto_job_id);
        self.sync_auto_running = false;
        self.sync_auto_proposal = None;
        self.sync_auto_error = None;
    }

    fn reset_sync_for_file(&mut self, path: PathBuf) {
        let (default_target, duration_ms, default_audio) = {
            let Some(entry) = self.entries.iter().find(|e| e.media.path == path) else {
                return;
            };
            let default_audio = entry
                .media
                .audio_tracks
                .iter()
                .position(|a| a.flags.default)
                .unwrap_or(0) as u32;
            (
                default_subtitle_target(&entry.media),
                entry.media.duration_ms,
                default_audio,
            )
        };
        self.sync_file_path = Some(path);
        self.sync_audio_stream_index = default_audio;
        self.sync_target = default_target;
        self.clear_sync_doc();
        self.clear_waveform();
        self.clear_auto_align();
        self.sync_offset_ms = 0;
        self.sync_offset_text = "0".to_string();
        self.sync_view_start_ms = 0.0;
        let span = duration_ms.unwrap_or(60_000).max(1000) as f64;
        self.sync_view_span_ms = span;
        self.sync_cursor_ms = 0;
        self.sync_drag_mode = None;
        self.sync_drag_remainder_ms = 0.0;
        // `sync_apply_running` stays: that job is still writing its own file.
        self.sync_last_result = None;
    }

    /// Release reloadable waveform and subtitle buffers when neither the sync
    /// panel nor the preview modal is visible.
    pub fn release_inactive_sync_buffers(&mut self) {
        if self.show_sync_panel
            || self.show_preview
            || self.sync_auto_running
            || self.sync_apply_running
            || self.waveform_loading_key.is_some()
            || self.sync_doc_loading_key.is_some()
        {
            return;
        }
        if self.waveform.is_some() || !self.waveform_lod.is_empty() {
            self.waveform = None;
            self.waveform_lod = Vec::new();
            self.waveform_key = None;
        }
        if self.sync_doc.is_some() || !self.sync_near_cues.is_empty() {
            self.sync_doc = None;
            self.sync_doc_key = None;
            self.sync_near_key = None;
            self.sync_near_cues = Vec::new();
        }
    }

    pub fn set_sync_audio_index(&mut self, idx: u32) {
        if self.sync_audio_stream_index == idx {
            return;
        }
        self.sync_audio_stream_index = idx;
        self.clear_waveform();
        self.clear_auto_align();
    }

    pub fn set_sync_target(&mut self, target: Option<SubtitleTarget>) {
        if self.sync_target == target {
            return;
        }
        self.sync_target = target;
        self.clear_sync_doc();
        self.clear_auto_align();
        self.sync_offset_ms = 0;
        self.sync_offset_text = "0".to_string();
        self.sync_last_result = None;
    }

    pub fn retry_sync_loads(&mut self) {
        self.sync_doc_failed_key = None;
        self.sync_doc_error = None;
        // A load that is still running keeps going.
        if self.waveform_loading_key.is_none() {
            next_id(&mut self.waveform_job_id);
            self.waveform_failed_key = None;
            self.waveform_error = None;
        }
    }

    /// Point the audio and subtitle selection at the active file and make sure
    /// both exist in it. Returns the file.
    fn prepare_sync_selection(&mut self) -> Option<PathBuf> {
        let path = self.active_entry().map(|e| e.media.path.clone())?;
        if self.sync_file_path.as_ref() != Some(&path) {
            self.reset_sync_for_file(path.clone());
        }

        // Validate audio / subtitle selections against current media metadata.
        let (audio_len, default_target, needs_target_fix) = {
            let entry = self.active_entry()?;
            let default_target = default_subtitle_target(&entry.media);
            let needs_fix = match &self.sync_target {
                Some(t) => !target_is_valid(&entry.media, t),
                None => default_target.is_some(),
            };
            (entry.media.audio_tracks.len(), default_target, needs_fix)
        };
        if self.sync_audio_stream_index != 0
            && (audio_len == 0 || self.sync_audio_stream_index as usize >= audio_len)
        {
            self.set_sync_audio_index(0);
        }
        if needs_target_fix {
            self.set_sync_target(default_target);
        }
        Some(path)
    }

    /// Lazily load the selected subtitle of the active file on a background
    /// thread. Reads only the subtitle, never the audio.
    pub fn ensure_sync_subtitle(&mut self) {
        let Some(path) = self.prepare_sync_selection() else {
            return;
        };
        if let Some(target) = self.sync_target.clone() {
            let key = target.key();
            let need_doc = self.sync_doc_key.as_deref() != Some(key.as_str())
                && self.sync_doc_loading_key.as_deref() != Some(key.as_str())
                && self.sync_doc_failed_key.as_deref() != Some(key.as_str());
            if need_doc {
                let tools = self.tools.clone();
                let can_spawn = match &target {
                    SubtitleTarget::External { .. } => true,
                    SubtitleTarget::Internal { .. } => {
                        tools.is_some() && tools.as_ref().is_some_and(|t| t.ffmpeg.available)
                    }
                };
                if can_spawn {
                    self.sync_doc_loading_key = Some(key.clone());
                    self.sync_doc_error = None;
                    let job_id = next_id(&mut self.sync_doc_job_id);
                    let tx = self.tx.clone();
                    let video_path = path;
                    thread::spawn(move || {
                        let result = match &target {
                            SubtitleTarget::Internal { sub_index } => match tools.as_ref() {
                                Some(t) => extract_internal_subtitle(&video_path, *sub_index, t),
                                None => Err(ts!(
                                    "Esperando detección de herramientas...",
                                    "Waiting for tool detection..."
                                )
                                .to_string()),
                            },
                            SubtitleTarget::External { path: sp } => parse_subtitle_file(sp),
                        };
                        let _ = tx.send(BgEvent::SyncDocLoaded {
                            job_id,
                            target_key: key,
                            result,
                        });
                    });
                } else if self.tools.is_some() {
                    self.sync_doc_failed_key = Some(key.clone());
                    let msg = ts!(
                        "ffmpeg no está instalado; no se pueden extraer subtítulos internos.",
                        "ffmpeg is not installed; internal subtitles cannot be extracted."
                    )
                    .to_string();
                    self.sync_doc_error = Some(msg.clone());
                    self.toast_message = Some((msg, true));
                }
            }
        }

        // Recompute nearby cues only when doc/offset/cursor changed
        let near_doc_key = self.sync_doc_key.clone();
        let near_needs = near_doc_key.is_some()
            && (self.sync_near_key != near_doc_key
                || self.sync_near_offset_ms != self.sync_offset_ms
                || self.sync_near_cursor_ms != self.sync_cursor_ms);
        if near_needs {
            let cues = self
                .sync_doc
                .as_ref()
                .map(|doc| cues_near(doc, self.sync_cursor_ms, self.sync_offset_ms, 14));
            if let Some(cues) = cues {
                self.sync_near_cues = cues;
                self.sync_near_key = near_doc_key;
                self.sync_near_offset_ms = self.sync_offset_ms;
                self.sync_near_cursor_ms = self.sync_cursor_ms;
            }
        } else if self.sync_doc.is_none() && self.sync_near_key.is_some() {
            self.sync_near_key = None;
            self.sync_near_cues.clear();
        }
    }

    /// Lazily load the waveform of the selected audio, from the cache or by
    /// decoding the whole track on a background thread.
    pub fn ensure_sync_waveform(&mut self) {
        let Some(path) = self.prepare_sync_selection() else {
            return;
        };
        let wkey = (path.clone(), self.sync_audio_stream_index);
        let need_wave = self.waveform_key.as_ref() != Some(&wkey)
            && self.waveform_loading_key.as_ref() != Some(&wkey)
            && self.waveform_failed_key.as_ref() != Some(&wkey);
        if need_wave && self.tools.is_some() {
            self.stop_waveform_load();
            let job_id = self.waveform_job_id;
            let cancel = Arc::new(AtomicBool::new(false));
            self.waveform_cancel = Some(cancel.clone());
            self.waveform_loading_key = Some(wkey.clone());
            self.waveform_error = None;

            let tx = self.tx.clone();
            let path2 = path;
            let audio_idx = self.sync_audio_stream_index;
            let pps = self.waveform_peaks_per_sec;
            let duration_hint = self.active_entry().and_then(|e| e.media.duration_ms);
            let tools = self.tools.clone();
            let last_pct = Arc::new(AtomicU32::new(u32::MAX));
            thread::spawn(move || {
                if let Some(cached) = load_cached_waveform(&path2, audio_idx, pps) {
                    let _ = tx.send(BgEvent::WaveformLoaded {
                        job_id,
                        file_path: path2,
                        audio_stream_index: audio_idx,
                        cancelled: false,
                        result: Ok(cached),
                    });
                    return;
                }
                let result = match tools.as_ref().filter(|t| t.ffmpeg.available) {
                    Some(t) => {
                        let tx_cb = tx.clone();
                        let last = last_pct;
                        let cb = move |frac: f32| {
                            let pct = (frac.clamp(0.0, 1.0) * 100.0) as u32;
                            if last.swap(pct, Ordering::Relaxed) != pct {
                                let _ = tx_cb.send(BgEvent::WaveformProgress {
                                    job_id,
                                    fraction: frac,
                                });
                            }
                        };
                        let res = extract_waveform(
                            &path2,
                            audio_idx,
                            pps,
                            duration_hint,
                            t,
                            Some(cancel.as_ref()),
                            Some(&cb),
                        );
                        if res.is_ok()
                            && !cancel.load(Ordering::Relaxed)
                            && let Ok(ref data) = res
                        {
                            let _ = save_cached_waveform(&path2, data);
                        }
                        res
                    }
                    None => Err(ts!(
                        "ffmpeg no está instalado; no se puede calcular la forma de onda.",
                        "ffmpeg is not installed; the waveform cannot be computed."
                    )
                    .to_string()),
                };
                let _ = tx.send(BgEvent::WaveformLoaded {
                    job_id,
                    file_path: path2,
                    audio_stream_index: audio_idx,
                    cancelled: cancel.load(Ordering::Relaxed),
                    result,
                });
            });
        }
    }

    pub fn sync_total_ms(&self) -> u64 {
        let media_ms = self
            .active_entry()
            .and_then(|e| e.media.duration_ms)
            .unwrap_or(0);
        let wave_ms = self.waveform.as_ref().map(|w| w.duration_ms).unwrap_or(0);
        let cue_ms = self
            .sync_doc
            .as_ref()
            .and_then(|d| d.cues.last())
            .map(|c| c.end_ms.saturating_add(self.sync_offset_ms).max(0) as u64)
            .unwrap_or(0);
        media_ms.max(wave_ms).max(cue_ms).max(1000)
    }

    pub fn preview_duration_ms(&self) -> u64 {
        let media_ms = self
            .active_entry()
            .and_then(|e| e.media.duration_ms)
            .unwrap_or(0);
        let wave_ms = self.waveform.as_ref().map(|w| w.duration_ms).unwrap_or(0);
        let cue_ms = self
            .sync_doc
            .as_ref()
            .and_then(|d| d.cues.last())
            .map(|c| c.end_ms.max(0) as u64)
            .unwrap_or(0);
        media_ms.max(wave_ms).max(cue_ms).max(1000)
    }

    pub fn start_auto_align(&mut self) {
        if self.sync_auto_running || self.sync_apply_running {
            return;
        }
        let Some(path) = self.active_entry().map(|e| e.media.path.clone()) else {
            self.toast_message = Some((
                ts!("Selecciona un vídeo primero.", "Select a video first.").into(),
                true,
            ));
            return;
        };
        let Some(doc) = self.sync_doc.clone() else {
            self.toast_message = Some((
                ts!(
                    "Espera a que se cargue el subtítulo para auto-alinear.",
                    "Wait for the subtitle to load before auto-aligning."
                )
                .into(),
                true,
            ));
            return;
        };
        let Some(waveform) = self.waveform.clone() else {
            self.toast_message = Some((
                ts!(
                    "Espera a que se calcule la forma de onda para auto-alinear.",
                    "Wait for the waveform before auto-aligning."
                )
                .into(),
                true,
            ));
            return;
        };
        let Some(tools) = self.tools.clone() else {
            self.toast_message = Some((
                ts!(
                    "Esperando detección de herramientas...",
                    "Waiting for tool detection..."
                )
                .into(),
                true,
            ));
            return;
        };

        let Some(target_key) = self.sync_target_key() else {
            return;
        };

        self.clear_auto_align();
        self.sync_auto_running = true;
        self.sync_last_result = None;

        let job_id = self.sync_auto_job_id;
        let audio_stream_index = self.sync_audio_stream_index;
        let tx = self.tx.clone();
        let video_path = path;
        thread::spawn(move || {
            let result = propose_auto_align(&video_path, &doc, &waveform, 20_000, &tools);
            let _ = tx.send(BgEvent::AutoAlignDone {
                job_id,
                file_path: video_path,
                target_key,
                audio_stream_index,
                result,
            });
        });
    }

    pub fn start_apply_sync_offset(&mut self) {
        if self.sync_auto_running || self.reject_mutating_job() {
            return;
        }
        let Some(path) = self.active_entry().map(|e| e.media.path.clone()) else {
            self.toast_message = Some((
                ts!("Selecciona un vídeo primero.", "Select a video first.").into(),
                true,
            ));
            return;
        };
        let Some(target) = self.sync_target.clone() else {
            self.toast_message = Some((
                ts!(
                    "No hay subtítulo seleccionado para aplicar el desplazamiento.",
                    "No subtitle selected to apply the offset to."
                )
                .into(),
                true,
            ));
            return;
        };
        if self.sync_offset_ms == 0 {
            self.toast_message = Some((
                ts!(
                    "Offset actual es 0 ms; nada que aplicar.",
                    "The offset is 0 ms; nothing to apply."
                )
                .into(),
                false,
            ));
            return;
        }
        let Some(tools) = self.tools.clone() else {
            self.toast_message = Some((
                ts!(
                    "Esperando detección de herramientas...",
                    "Waiting for tool detection..."
                )
                .into(),
                true,
            ));
            return;
        };
        if matches!(target, SubtitleTarget::Internal { .. }) && !tools.ffmpeg.available {
            self.toast_message = Some((
                ts!(
                    "ffmpeg no está instalado; necesario para desplazar subtítulos internos.",
                    "ffmpeg is not installed; it is needed to shift internal subtitles."
                )
                .into(),
                true,
            ));
            return;
        }

        self.sync_apply_running = true;
        let job_id = next_id(&mut self.sync_apply_job_id);
        let folder = self.current_folder.clone();
        self.sync_auto_proposal = None;
        self.sync_last_result = None;

        let offset_ms = self.sync_offset_ms;
        let keep_backup = self.rule.keep_backup;
        let tx = self.tx.clone();
        let video_path = path.clone();
        let target_key = target.key();
        let internal = matches!(target, SubtitleTarget::Internal { .. });
        thread::spawn(move || {
            let result = match &target {
                SubtitleTarget::Internal { sub_index } => shift_internal_subtitle_lossless(
                    &video_path,
                    *sub_index,
                    offset_ms,
                    keep_backup,
                    &tools,
                ),
                SubtitleTarget::External { path: sub_path } => {
                    let backup_result = if keep_backup && sub_path.exists() {
                        let bak = PathBuf::from(format!("{}.bak", sub_path.display()));
                        if bak.exists() {
                            Ok(Some(bak))
                        } else {
                            std::fs::copy(sub_path, &bak)
                                .map(|_| Some(bak))
                                .map_err(|e| {
                                    tr!(
                                        "no se pudo crear copia de seguridad: {e}",
                                        "could not create a backup: {e}"
                                    )
                                })
                        }
                    } else {
                        Ok(None)
                    };
                    match backup_result {
                        Err(e) => Err(e),
                        Ok(backup) => {
                            shift_subtitle_file(sub_path, sub_path, offset_ms).map(|mut res| {
                                if let Some(b) = backup {
                                    res.log.push_str(&tr!(
                                        " Copia de seguridad: {}",
                                        " Backup: {}",
                                        b.display()
                                    ));
                                }
                                res
                            })
                        }
                    }
                }
            };
            let _ = tx.send(BgEvent::SyncApplied {
                job_id,
                folder,
                file_path: video_path,
                target_key,
                internal,
                result,
            });
        });
    }

    // ------------------------------------------------------------------
    // Quick preview
    // ------------------------------------------------------------------

    fn cancel_preview_inflight(&mut self) {
        if let Some(cancel) = self.preview_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        next_id(&mut self.preview_request_id);
        self.preview_in_flight = false;
        self.preview_scrubbing = false;
        self.preview_last_scrub_at = None;
    }

    /// Forget the frame on screen and any on its way.
    fn clear_preview_frame(&mut self) {
        self.cancel_preview_inflight();
        self.preview_requested_ms = None;
        self.preview_error = None;
        self.preview_error_ms = None;
        self.preview_frame = None;
        self.preview_frame_tex = None;
        self.preview_tex_ms = 0;
        self.preview_tex_path = None;
    }

    /// Ignore the end of a playback started for another file or preview.
    fn forget_preview_audio(&mut self) {
        next_id(&mut self.preview_audio_job_id);
        self.preview_audio_running = false;
        self.preview_audio_msg = None;
    }

    pub fn toggle_preview(&mut self) {
        if self.show_preview {
            self.show_preview = false;
            // Release the GPU preview texture and any pending decoded frame promptly.
            self.clear_preview_frame();
            self.forget_preview_audio();
        } else {
            if self.active_entry().is_none() {
                self.toast_message = Some((
                    ts!(
                        "Selecciona un vídeo para abrir la vista previa.",
                        "Select a video to open the preview."
                    )
                    .into(),
                    true,
                ));
                return;
            }
            self.show_preview = true;
            self.preview_error = None;
            self.preview_error_ms = None;
            self.preview_requested_ms = None;
            self.preview_audio_msg = None;
            self.preview_last_scrub_at = None;
            self.preview_scrubbing = false;
            let duration = self.preview_duration_ms();
            if self.preview_ms > duration {
                self.preview_ms = duration;
            }
        }
    }

    pub fn request_preview_now(&mut self) {
        self.preview_last_scrub_at = None;
        self.preview_error_ms = None;
    }

    /// Spawn a debounced single-flight frame extraction for the active video.
    pub fn ensure_preview_frame(&mut self) {
        if !self.show_preview {
            return;
        }
        let Some(path) = self.active_entry().map(|e| e.media.path.clone()) else {
            return;
        };
        if self.preview_tex_path.as_ref() != Some(&path) {
            self.preview_frame_tex = None;
            self.preview_tex_path = None;
            self.preview_tex_ms = 0;
            self.preview_requested_ms = None;
            self.preview_error = None;
            self.preview_error_ms = None;
        }
        if self.preview_in_flight {
            return;
        }
        let duration = self.preview_duration_ms();
        if self.preview_ms > duration {
            self.preview_ms = duration;
        }
        let target_ms = self.preview_ms;
        if self.preview_tex_ms == target_ms && self.preview_tex_path.as_ref() == Some(&path) {
            self.preview_last_scrub_at = None;
            return;
        }
        if self.preview_error_ms == Some(target_ms) {
            self.preview_last_scrub_at = None;
            return;
        }
        if self.preview_scrubbing {
            return;
        }
        if let Some(at) = self.preview_last_scrub_at
            && at.elapsed().as_millis() < 70
        {
            return;
        }
        self.preview_last_scrub_at = None;
        let Some(tools) = self.tools.clone() else {
            return;
        };
        if !tools.ffmpeg.available {
            self.preview_error = Some(
                ts!(
                    "ffmpeg no está instalado; no se puede mostrar la vista previa.",
                    "ffmpeg is not installed; the preview cannot be shown."
                )
                .to_string(),
            );
            self.preview_error_ms = Some(target_ms);
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.preview_cancel = Some(cancel.clone());
        self.preview_in_flight = true;
        let request_id = next_id(&mut self.preview_request_id);
        self.preview_requested_ms = Some(target_ms);
        self.preview_error = None;
        let tx = self.tx.clone();
        let video_path = path.clone();
        thread::spawn(move || {
            let result =
                extract_preview_frame(&video_path, target_ms, 960, &tools, Some(cancel.as_ref()));
            let _ = tx.send(BgEvent::PreviewFrameReady {
                request_id,
                file_path: video_path,
                cancelled: cancel.load(Ordering::Relaxed),
                result,
            });
        });
    }

    pub fn play_preview_audio(&mut self) {
        if self.preview_audio_running {
            return;
        }
        let Some(path) = self.active_entry().map(|e| e.media.path.clone()) else {
            return;
        };
        let Some(tools) = self.tools.clone() else {
            self.preview_audio_msg = Some((
                ts!(
                    "Esperando detección de herramientas...",
                    "Waiting for tool detection..."
                )
                .to_string(),
                true,
            ));
            return;
        };
        if !tools.ffmpeg.available {
            self.preview_audio_msg = Some((
                ts!(
                    "ffmpeg no está disponible para el preview de audio.",
                    "ffmpeg is not available for the audio preview."
                )
                .to_string(),
                true,
            ));
            return;
        }
        let audio_idx = self.sync_audio_stream_index;
        let start_ms = self.preview_ms;
        self.preview_audio_running = true;
        let job_id = next_id(&mut self.preview_audio_job_id);
        self.preview_audio_msg = Some((
            ts!(
                "Preparando audio de 3 segundos...",
                "Preparing 3 seconds of audio..."
            )
            .to_string(),
            false,
        ));
        let tx = self.tx.clone();
        thread::spawn(move || {
            let result = extract_short_audio_preview(&path, start_ms, 3000, audio_idx, &tools)
                .and_then(|wav| {
                    let play_res = play_short_preview_external(&wav);
                    let _ = std::fs::remove_file(&wav);
                    play_res
                });
            let _ = tx.send(BgEvent::AudioPreviewDone { job_id, result });
        });
    }

    pub fn active_subtitle_text(&self, at_ms: u64) -> Option<String> {
        let doc = self.sync_doc.as_ref()?;
        let at = at_ms as i64;
        let mut best: Option<&SubtitleCue> = None;
        for cue in &doc.cues {
            let start = cue.start_ms.saturating_add(self.sync_offset_ms).max(0);
            let end = cue
                .end_ms
                .saturating_add(self.sync_offset_ms)
                .max(start + 10);
            if at >= start && at <= end && best.is_none_or(|b| cue.start_ms >= b.start_ms) {
                best = Some(cue);
            }
        }
        best.map(|c| c.text.replace("\\N", "\n").replace("\\n", "\n"))
    }

    // ------------------------------------------------------------------
    // Clips
    // ------------------------------------------------------------------

    pub fn set_clip_in(&mut self, ms: u64) {
        self.clip_in_ms = Some(ms);
        self.clip_in_text = format_timecode(ms);
    }

    pub fn set_clip_out(&mut self, ms: u64) {
        self.clip_out_ms = Some(ms);
        self.clip_out_text = format_timecode(ms);
    }

    pub fn clip_preset_tag(preset: ClipPreset) -> &'static str {
        match preset {
            ClipPreset::LosslessCopy => "lossless",
            ClipPreset::Discord10Mb => "discord",
            ClipPreset::Shorts9x16 => "shorts",
            ClipPreset::H264VaapiSafe => "h264",
        }
    }

    pub fn suggested_clip_output_path(&self) -> String {
        let Some(entry) = self.active_entry() else {
            return String::new();
        };
        let source = &entry.media.path;
        let stem = source
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "clip".to_string());
        let ext = match self.clip_preset {
            ClipPreset::LosslessCopy => source
                .extension()
                .map(|e| e.to_string_lossy().into_owned())
                .unwrap_or_else(|| "mkv".to_string()),
            _ => "mp4".to_string(),
        };
        let tag = Self::clip_preset_tag(self.clip_preset);
        let file_name = format!("{stem}_clip_{tag}.{ext}");
        source
            .parent()
            .map(|p| p.join(&file_name))
            .unwrap_or_else(|| PathBuf::from(file_name))
            .display()
            .to_string()
    }

    pub fn update_clip_output_suggestion(&mut self) {
        if self.clip_output_auto {
            self.clip_output_path = self.suggested_clip_output_path();
        } else if self.clip_output_path.trim().is_empty() {
            self.clip_output_path = self.suggested_clip_output_path();
            self.clip_output_auto = true;
        }
    }

    pub fn on_clip_preset_changed(&mut self) {
        if self.clip_output_auto {
            self.clip_output_path = self.suggested_clip_output_path();
        }
    }

    pub fn parse_clip_range(&self) -> Result<(u64, u64), String> {
        let start = parse_timecode(&self.clip_in_text)
            .map_err(|e| tr!("Inicio inválido: {e}", "Invalid start: {e}"))?;
        let end = parse_timecode(&self.clip_out_text)
            .map_err(|e| tr!("Fin inválido: {e}", "Invalid end: {e}"))?;
        if end <= start {
            return Err(ts!(
                "El fin debe ser mayor que el inicio.",
                "The end must come after the start."
            )
            .to_string());
        }
        Ok((start, end))
    }

    pub fn start_clip_export(&mut self) {
        if self.reject_mutating_job() {
            return;
        }
        let Some(entry) = self.active_entry() else {
            self.toast_message = Some((
                ts!(
                    "Selecciona un vídeo para recortar.",
                    "Select a video to clip."
                )
                .into(),
                true,
            ));
            return;
        };
        let (start_ms, end_ms) = match self.parse_clip_range() {
            Ok(range) => range,
            Err(e) => {
                self.toast_message = Some((e, true));
                return;
            }
        };
        let output_text = self.clip_output_path.trim().to_string();
        if output_text.is_empty() {
            self.toast_message = Some((
                ts!(
                    "Indica una ruta de salida para el clip.",
                    "Enter an output path for the clip."
                )
                .into(),
                true,
            ));
            return;
        }
        let Some(tools) = self.tools.clone() else {
            self.toast_message = Some((
                ts!(
                    "Esperando detección de herramientas...",
                    "Waiting for tool detection..."
                )
                .into(),
                true,
            ));
            return;
        };
        if !tools.ffmpeg.available {
            self.toast_message = Some((
                ts!(
                    "ffmpeg no está instalado; necesario para exportar clips.",
                    "ffmpeg is not installed; it is needed to export clips."
                )
                .into(),
                true,
            ));
            return;
        }
        let request = ClipRequest {
            source_path: entry.media.path.clone(),
            output_path: PathBuf::from(output_text),
            start_ms,
            end_ms,
            preset: self.clip_preset,
            audio_stream_index: self.clip_audio_idx,
            subtitle_stream_index: None,
            use_hw_if_available: true,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.clip_cancel = Some(cancel.clone());
        self.clip_exporting = true;
        let job_id = next_id(&mut self.clip_job_id);
        let source_dir = self.current_folder.clone();
        self.clip_progress = 0.0;
        self.clip_stage = ts!("Preparando exportación...", "Preparing export...").to_string();
        self.clip_last_outcome = None;
        let tx = self.tx.clone();
        thread::spawn(move || {
            let tx_prog = tx.clone();
            let outcome = export_clip(
                &request,
                &tools,
                Some(cancel.as_ref()),
                Some(&move |fraction, stage| {
                    let _ = tx_prog.send(BgEvent::ClipProgress {
                        job_id,
                        fraction,
                        stage: stage.to_string(),
                    });
                }),
            );
            let _ = tx.send(BgEvent::ClipDone {
                job_id,
                source_dir,
                source_path: request.source_path,
                outcome,
            });
        });
    }

    pub fn cancel_clip_export(&mut self) {
        if let Some(cancel) = &self.clip_cancel {
            cancel.store(true, Ordering::Relaxed);
            self.clip_stage =
                ts!("Cancelando de forma segura...", "Cancelling safely...").to_string();
        }
    }

    // ------------------------------------------------------------------
    // Jellyfin
    // ------------------------------------------------------------------

    /// Open the settings on a copy of the saved ones, so closing without
    /// saving changes nothing.
    pub fn open_jellyfin_dialog(&mut self) {
        self.jellyfin_draft = self.jellyfin.clone();
        self.jellyfin_draft_library_id = self.jellyfin.library_id.clone().unwrap_or_default();
        if !self.jellyfin_busy {
            // It may be about edits that were discarded.
            self.jellyfin_status = None;
        }
        self.show_jellyfin_dialog = true;
    }

    fn jellyfin_config_from_draft(&self) -> JellyfinConfig {
        let library = self.jellyfin_draft_library_id.trim();
        JellyfinConfig {
            enabled: self.jellyfin_draft.enabled,
            base_url: self.jellyfin_draft.base_url.trim().to_string(),
            api_key: self.jellyfin_draft.api_key.trim().to_string(),
            library_id: (!library.is_empty()).then(|| library.to_string()),
        }
    }

    pub fn save_jellyfin_draft(&mut self) {
        let cfg = self.jellyfin_config_from_draft();
        match save_jellyfin_config(&cfg) {
            Ok(()) => {
                self.jellyfin = cfg;
                self.jellyfin_status = Some((
                    ts!("Configuración guardada.", "Settings saved.").to_string(),
                    false,
                ));
                self.toast_message = Some((
                    ts!(
                        "Configuración de Jellyfin guardada.",
                        "Jellyfin settings saved."
                    )
                    .into(),
                    false,
                ));
            }
            Err(e) => {
                self.jellyfin_status =
                    Some((tr!("No se pudo guardar: {e}", "Could not save: {e}"), true));
                self.toast_message = Some((
                    tr!(
                        "Error guardando Jellyfin: {e}",
                        "Error saving Jellyfin settings: {e}"
                    ),
                    true,
                ));
            }
        }
    }

    pub fn start_jellyfin_test(&mut self) {
        if self.jellyfin_busy {
            return;
        }
        let cfg = self.jellyfin_config_from_draft();
        self.jellyfin_busy = true;
        self.jellyfin_op_in_flight = Some(JellyfinOperation::Test);
        self.jellyfin_status = Some((
            ts!(
                "Probando conexión con Jellyfin...",
                "Testing the Jellyfin connection..."
            )
            .to_string(),
            false,
        ));
        let tx = self.tx.clone();
        thread::spawn(move || {
            let result = test_connection(&cfg);
            let _ = tx.send(BgEvent::JellyfinDone {
                operation: JellyfinOperation::Test,
                result,
            });
        });
    }

    pub fn start_jellyfin_refresh(&mut self) {
        if self.jellyfin_busy {
            return;
        }
        let cfg = self.jellyfin_config_from_draft();
        if cfg.normalized_base_url().is_empty() {
            self.jellyfin_status = Some((
                ts!(
                    "La URL base de Jellyfin está vacía.",
                    "The Jellyfin base URL is empty."
                )
                .to_string(),
                true,
            ));
            return;
        }
        self.jellyfin_busy = true;
        self.jellyfin_op_in_flight = Some(JellyfinOperation::Refresh);
        self.jellyfin_status = Some((
            ts!(
                "Enviando orden de refresco a Jellyfin...",
                "Sending the refresh request to Jellyfin..."
            )
            .to_string(),
            false,
        ));
        let tx = self.tx.clone();
        thread::spawn(move || {
            let result = trigger_library_refresh(&cfg);
            let _ = tx.send(BgEvent::JellyfinDone {
                operation: JellyfinOperation::Refresh,
                result,
            });
        });
    }

    fn maybe_trigger_jellyfin_after_batch(&mut self) {
        if self.jellyfin_busy {
            return;
        }
        let cfg = self.jellyfin.clone();
        if !cfg.enabled || cfg.normalized_base_url().is_empty() {
            return;
        }
        self.jellyfin_busy = true;
        self.jellyfin_op_in_flight = Some(JellyfinOperation::Refresh);
        self.jellyfin_status = Some((
            ts!(
                "Refrescando biblioteca Jellyfin tras el lote...",
                "Refreshing the Jellyfin library after the batch..."
            )
            .to_string(),
            false,
        ));
        let tx = self.tx.clone();
        thread::spawn(move || {
            let result = trigger_library_refresh(&cfg);
            let _ = tx.send(BgEvent::JellyfinDone {
                operation: JellyfinOperation::Refresh,
                result,
            });
        });
    }

    /// True when background work is active and the UI should keep repainting.
    pub fn has_background_work(&self) -> bool {
        self.is_scanning
            || self.is_remuxing
            || self.backups_busy
            || self.backups_loading
            || self.tools.is_none()
            || self.waveform_loading_key.is_some()
            || self.sync_doc_loading_key.is_some()
            || self.sync_auto_running
            || self.sync_apply_running
            || self.preview_in_flight
            || self.preview_scrubbing
            || self.preview_last_scrub_at.is_some()
            || self.preview_audio_running
            || self.clip_exporting
            || self.jellyfin_busy
    }

    /// The sync state is still about this file and this subtitle.
    fn is_sync_selection(&self, file_path: &Path, target_key: &str) -> bool {
        self.sync_file_path.as_deref() == Some(file_path)
            && self.sync_target_key().as_deref() == Some(target_key)
    }

    /// Drain all background events without ever blocking the UI loop.
    pub fn poll_events(&mut self) -> bool {
        let mut received_any = false;
        while let Ok(ev) = self.rx.try_recv() {
            received_any = true;
            match ev {
                BgEvent::FolderPicked(dir) => {
                    self.start_scan(dir);
                }
                BgEvent::ProfileLoaded(res) => match res {
                    Ok(prof) => {
                        let name = prof.name.clone();
                        self.profiles.push(prof);
                        self.selected_profile_idx = self.profiles.len() - 1;
                        self.reevaluate_all_directplay();
                        self.toast_message = Some((
                            tr!("Perfil '{name}' cargado.", "Profile '{name}' loaded."),
                            false,
                        ));
                    }
                    Err(e) => {
                        self.toast_message = Some((
                            tr!("Error cargando perfil: {e}", "Error loading profile: {e}"),
                            true,
                        ));
                    }
                },
                BgEvent::RuleLoaded(res) => match res {
                    Ok(rule) => {
                        let name = rule.name.clone();
                        self.rule_draft = RuleFormDraft::from_rule(&rule);
                        self.rule = rule;
                        self.mark_plans_dirty();
                        self.toast_message = Some((
                            tr!("Regla '{name}' cargada.", "Rule '{name}' loaded."),
                            false,
                        ));
                    }
                    Err(e) => {
                        self.toast_message = Some((
                            tr!("Error cargando regla: {e}", "Error loading rule: {e}"),
                            true,
                        ));
                    }
                },
                BgEvent::RuleSaved(res) => {
                    self.toast_message = Some(match res {
                        Ok(path) => (
                            tr!("Regla guardada en {}.", "Rule saved to {}.", path.display()),
                            false,
                        ),
                        Err(e) => (
                            tr!("Error guardando regla: {e}", "Error saving rule: {e}"),
                            true,
                        ),
                    });
                }
                BgEvent::ScanProgress { scan_id, progress } => {
                    if scan_id == self.scan_id {
                        self.scan_progress = Some(progress);
                    }
                }
                // A scan that was replaced by a newer one.
                BgEvent::ScanFinished { scan_id, .. } if scan_id != self.scan_id => {}
                BgEvent::ScanFinished {
                    scan_id: _,
                    root,
                    files,
                    errors,
                    cache_hits,
                    elapsed_ms,
                    cancelled,
                } => {
                    self.is_scanning = false;
                    self.scan_cancel = None;
                    self.pending_scan_folder = None;
                    let stale = std::mem::take(&mut self.current_folder_stale);
                    if cancelled {
                        // Keep the folder that was loaded, if any.
                        self.pending_select = None;
                        if stale {
                            self.refresh_folder();
                        }
                    } else {
                        let profile = self.active_profile().clone();
                        self.folder_input = root.display().to_string();
                        self.current_folder = Some(root);
                        let mut mapped: Vec<FileEntry> = files
                            .into_iter()
                            .map(|media| {
                                let report = evaluate_directplay(&media, &profile);
                                FileEntry { media, report }
                            })
                            .collect();
                        // Keep unreadable files in the list with their error instead of
                        // silently dropping them from the folder.
                        for (path, err) in &errors {
                            let file_name = path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| path.display().to_string());
                            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                            let size_bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                            let media = MediaFile {
                                path: path.clone(),
                                file_name,
                                size_bytes,
                                mtime_secs: 0,
                                container: ContainerKind::from_extension(ext),
                                duration_ms: None,
                                title: None,
                                video_tracks: Vec::new(),
                                audio_tracks: Vec::new(),
                                subtitle_tracks: Vec::new(),
                                attachments: Vec::new(),
                                external_subtitles: Vec::new(),
                                chapter_count: None,
                                attachment_count: None,
                                parser_source: ParserSource::FfprobeFallback,
                                parse_warning: Some(err.clone()),
                            };
                            let report = DirectPlayReport {
                                profile_id: profile.id.clone(),
                                profile_name: profile.name.clone(),
                                status: CompatStatus::Unknown,
                                reasons: vec![CompatReason {
                                    severity: CompatStatus::Unknown,
                                    category: ReasonCategory::Container,
                                    code: muxdesk_core::ReasonCode::NoVideoTrack,
                                    stream_index: None,
                                    message: tr!(
                                        "No se pudo leer el archivo: {err}",
                                        "Could not read the file: {err}"
                                    ),
                                }],
                            };
                            mapped.push(FileEntry { media, report });
                        }
                        mapped.sort_by(|a, b| a.media.path.cmp(&b.media.path));
                        self.entries = mapped;
                        self.scan_errors = errors;
                        self.scan_cache_hits = cache_hits;
                        self.scan_elapsed_ms = Some(elapsed_ms);
                        self.entries_rev = self.entries_rev.wrapping_add(1);

                        if let Some(target) = self.pending_select.take()
                            && let Some(path) = self
                                .entries
                                .iter()
                                .map(|e| &e.media.path)
                                .find(|path| paths_match(path, &target))
                                .cloned()
                        {
                            self.select_opened_file(path);
                        }

                        // Preserve active selection if still present, else select first file
                        let still_exists = self
                            .active_file_path
                            .as_ref()
                            .is_some_and(|p| self.entries.iter().any(|e| &e.media.path == p));
                        if !still_exists {
                            self.active_file_path =
                                self.entries.first().map(|e| e.media.path.clone());
                            self.reset_file_scoped_state();
                        } else if self.clip_in_text.trim().is_empty()
                            && self.clip_out_text.trim().is_empty()
                        {
                            self.clip_in_ms = Some(0);
                            self.clip_in_text = format_timecode(0);
                            if let Some(dur) = self.active_entry().and_then(|e| e.media.duration_ms)
                            {
                                self.clip_out_ms = Some(dur);
                                self.clip_out_text = format_timecode(dur);
                            }
                        }
                        // The files may have been rewritten under the same names:
                        // nothing read from them before the scan can be trusted.
                        self.clear_preview_frame();
                        self.clear_sync_doc();
                        self.clear_waveform();
                        self.clear_auto_align();
                        let audio_len = self
                            .active_entry()
                            .map_or(0, |e| e.media.audio_tracks.len());
                        self.clip_audio_idx
                            .take_if(|idx| *idx as usize >= audio_len);
                        self.update_clip_output_suggestion();

                        self.checked_paths
                            .retain(|p| self.entries.iter().any(|e| &e.media.path == p));
                        self.mark_plans_dirty();
                    }
                    // Also covers batches and restores, which end with a rescan.
                    self.refresh_folder_backups();
                }
                BgEvent::RemuxFileProgress {
                    index,
                    total,
                    file_name,
                    fraction,
                    file_fraction,
                    stage,
                } => {
                    self.remux_progress_frac = fraction;
                    self.remux_current_file = file_name.clone();
                    self.remux_current_fraction = file_fraction;
                    self.remux_current_index = index;
                    self.remux_total = total;
                    self.remux_stage = stage.clone();
                    self.remux_progress_text = format!("[{index}/{total}] {file_name} — {stage}");
                }
                BgEvent::RemuxFileOutcome(outcome) => {
                    self.remux_outcomes.push(outcome);
                }
                BgEvent::RemuxFinished { cancelled } => {
                    self.is_remuxing = false;
                    self.remux_cancel = None;
                    self.remux_progress_frac = if cancelled {
                        self.remux_progress_frac
                    } else {
                        1.0
                    };
                    let ok = self.remux_outcomes.iter().filter(|o| o.succeeded).count();
                    let fail = self
                        .remux_outcomes
                        .iter()
                        .filter(|o| !o.succeeded && !o.cancelled)
                        .count();
                    self.remux_progress_text = if cancelled {
                        tr!(
                            "Cancelado ({ok} completados, originales intactos)",
                            "Cancelled ({ok} finished, originals untouched)"
                        )
                    } else {
                        tr!(
                            "Lote terminado: {}, {}",
                            "Batch finished: {}, {}",
                            crate::ui::count_of(
                                ok,
                                ts!("correcto", "done"),
                                ts!("correctos", "done")
                            ),
                            crate::ui::count_of(
                                fail,
                                ts!("fallo", "failed"),
                                ts!("fallos", "failed")
                            )
                        )
                    };
                    self.remux_current_file.clear();
                    self.remux_current_fraction = 0.0;
                    self.remux_stage.clear();
                    self.toast_message = Some((self.remux_progress_text.clone(), fail > 0));
                    if !cancelled && ok > 0 {
                        self.maybe_trigger_jellyfin_after_batch();
                    }
                    // Re-scan current folder so UI immediately reflects updated tracks & DirectPlay badges!
                    let folder = self.current_folder.clone();
                    self.rescan_if_open(folder.as_ref());
                }
                BgEvent::BackupsLoaded {
                    request_id,
                    restorable,
                    all,
                } => {
                    if request_id == self.backups_request_id {
                        self.backups_loading = false;
                        self.folder_restore_backups = restorable;
                        self.folder_all_backups = all;
                    }
                }
                BgEvent::BackupsRestored {
                    folder,
                    restored,
                    failed,
                } => {
                    self.backups_busy = false;
                    for outcome in self.forget_backups(&restored) {
                        outcome.log.push_str(ts!(
                            "\n[DESHACER] Original restaurado desde la copia de seguridad.",
                            "\n[UNDO] Original restored from the backup."
                        ));
                    }
                    self.rescan_if_open(folder.as_ref());
                    let done = crate::ui::count_of(
                        restored.len(),
                        ts!("archivo restaurado", "file restored"),
                        ts!("archivos restaurados", "files restored"),
                    );
                    self.toast_message = Some(match failed.first() {
                        None => (format!("{done}."), false),
                        Some(first) => (
                            tr!(
                                "{done}, {} sin restaurar. {first}",
                                "{done}, {} not restored. {first}",
                                failed.len()
                            ),
                            true,
                        ),
                    });
                }
                BgEvent::BackupsPruned {
                    folder,
                    deleted,
                    freed_bytes,
                    failed,
                } => {
                    self.backups_busy = false;
                    self.forget_backups(&deleted).for_each(drop);
                    if self.current_folder.as_ref() == Some(&folder) {
                        self.refresh_folder_backups();
                    }
                    let done = crate::ui::count_of(
                        deleted.len(),
                        ts!("copia eliminada", "backup deleted"),
                        ts!("copias eliminadas", "backups deleted"),
                    );
                    let freed = format_bytes(freed_bytes);
                    self.toast_message = Some(match failed.first() {
                        None => (
                            tr!("{done}, {freed} liberados.", "{done}, {freed} freed."),
                            false,
                        ),
                        Some(first) => (
                            tr!(
                                "{done}, {freed} liberados, {} sin borrar. {first}",
                                "{done}, {freed} freed, {} not deleted. {first}",
                                failed.len()
                            ),
                            true,
                        ),
                    });
                }
                BgEvent::WaveformProgress { job_id, fraction } => {
                    if job_id == self.waveform_job_id && self.waveform_loading_key.is_some() {
                        self.waveform_progress = fraction.clamp(0.0, 1.0);
                    }
                }
                BgEvent::WaveformLoaded {
                    job_id,
                    file_path,
                    audio_stream_index,
                    cancelled,
                    result,
                } => {
                    let key = (file_path, audio_stream_index);
                    // Anything else belongs to a cancelled or replaced load.
                    if job_id == self.waveform_job_id
                        && self.waveform_loading_key.as_ref() == Some(&key)
                    {
                        self.waveform_loading_key = None;
                        self.waveform_cancel = None;
                        match result {
                            Ok(data) => {
                                self.waveform_lod = build_waveform_lod(&data.peaks);
                                self.waveform = Some(data);
                                self.waveform_key = Some(key);
                                self.waveform_progress = 1.0;
                                self.waveform_error = None;
                                self.waveform_failed_key = None;
                            }
                            Err(err) => {
                                if !cancelled {
                                    self.waveform_error = Some(err);
                                }
                                self.waveform_failed_key = Some(key);
                            }
                        }
                    }
                }
                BgEvent::SyncDocLoaded {
                    job_id,
                    target_key,
                    result,
                } => {
                    // The id changes with the file, the target and every reload.
                    if job_id == self.sync_doc_job_id {
                        self.sync_doc_loading_key = None;
                        match result {
                            Ok(doc) => {
                                self.sync_doc = Some(doc);
                                self.sync_doc_key = Some(target_key);
                                self.sync_doc_error = None;
                                self.sync_doc_failed_key = None;
                                self.sync_near_key = None;
                                self.sync_near_cues.clear();
                            }
                            Err(err) => {
                                self.sync_doc = None;
                                self.sync_doc_error = Some(err);
                                self.sync_doc_failed_key = Some(target_key);
                            }
                        }
                    }
                }
                BgEvent::AutoAlignDone {
                    job_id,
                    file_path,
                    target_key,
                    audio_stream_index,
                    result,
                } => {
                    if job_id == self.sync_auto_job_id {
                        self.sync_auto_running = false;
                    }
                    if job_id == self.sync_auto_job_id
                        && self.sync_audio_stream_index == audio_stream_index
                        && self.is_sync_selection(&file_path, &target_key)
                    {
                        match result {
                            Ok(proposal) => {
                                self.sync_auto_error = None;
                                self.sync_auto_proposal = Some(proposal);
                            }
                            Err(err) => {
                                self.sync_auto_proposal = None;
                                self.sync_auto_error = Some(err.clone());
                                self.toast_message = Some((
                                    tr!("Auto-alineación falló: {err}", "Auto-align failed: {err}"),
                                    true,
                                ));
                            }
                        }
                    }
                }
                BgEvent::SyncApplied { job_id, .. } if job_id != self.sync_apply_job_id => {}
                BgEvent::SyncApplied {
                    job_id: _,
                    folder,
                    file_path,
                    target_key,
                    internal,
                    result,
                } => {
                    self.sync_apply_running = false;
                    // The person may be looking at another file by now.
                    let is_current = self.is_sync_selection(&file_path, &target_key);
                    match result {
                        Ok(res) => {
                            let msg = format!("{} — {}", res.method, res.log);
                            self.toast_message = Some((msg.clone(), false));
                            if is_current {
                                self.sync_last_result = Some((msg, false));
                                self.sync_offset_ms = 0;
                                self.sync_offset_text = "0".to_string();
                                self.clear_auto_align();
                                self.clear_sync_doc();
                            }
                            if internal && let Ok(cache) = MetadataCache::open_default() {
                                let _ = cache.invalidate(&file_path);
                            }
                            self.rescan_if_open(folder.as_ref());
                        }
                        Err(err) => {
                            self.toast_message = Some((
                                tr!(
                                    "Error aplicando offset ({target_key}): {err}",
                                    "Error applying the offset ({target_key}): {err}"
                                ),
                                true,
                            ));
                            if is_current {
                                self.sync_last_result = Some((err, true));
                            }
                        }
                    }
                }
                BgEvent::PreviewFrameReady {
                    request_id,
                    file_path,
                    cancelled,
                    result,
                } => {
                    if self.preview_in_flight && request_id == self.preview_request_id {
                        self.preview_in_flight = false;
                        self.preview_cancel = None;
                        let is_current =
                            self.show_preview && self.active_file_path.as_ref() == Some(&file_path);
                        if is_current {
                            match result {
                                Ok(frame) => {
                                    self.preview_frame = Some(frame);
                                    self.preview_error = None;
                                    self.preview_error_ms = None;
                                }
                                Err(err) => {
                                    if !cancelled {
                                        self.preview_error = Some(err);
                                        self.preview_error_ms = self.preview_requested_ms;
                                    }
                                }
                            }
                        }
                    }
                }
                BgEvent::AudioPreviewDone { job_id, .. } if job_id != self.preview_audio_job_id => {
                }
                BgEvent::AudioPreviewDone { job_id: _, result } => {
                    self.preview_audio_running = false;
                    match result {
                        Ok(()) => {
                            self.preview_audio_msg = Some((
                                ts!("Reproducción de 3s finalizada.", "3 s playback finished.")
                                    .to_string(),
                                false,
                            ));
                        }
                        Err(err) => {
                            self.preview_audio_msg = Some((err, true));
                        }
                    }
                }
                BgEvent::ClipProgress {
                    job_id,
                    fraction,
                    stage,
                } => {
                    if self.clip_exporting && job_id == self.clip_job_id {
                        self.clip_progress = fraction.clamp(0.0, 1.0);
                        self.clip_stage = stage;
                    }
                }
                BgEvent::ClipDone { job_id, .. } if job_id != self.clip_job_id => {}
                BgEvent::ClipDone {
                    job_id: _,
                    source_dir,
                    source_path,
                    outcome,
                } => {
                    self.clip_exporting = false;
                    self.clip_cancel = None;
                    self.clip_progress = if outcome.succeeded {
                        1.0
                    } else {
                        self.clip_progress
                    };
                    let msg = if outcome.succeeded {
                        tr!(
                            "Clip exportado: {} ({})",
                            "Clip exported: {} ({})",
                            outcome.output_path.display(),
                            muxdesk_core::format_bytes(outcome.size_bytes)
                        )
                    } else if outcome.cancelled {
                        ts!("Exportación de clip cancelada.", "Clip export cancelled.").to_string()
                    } else {
                        outcome.error.clone().unwrap_or_else(|| {
                            ts!("Error exportando clip.", "Error exporting the clip.").to_string()
                        })
                    };
                    self.toast_message = Some((msg, !outcome.succeeded && !outcome.cancelled));
                    if outcome.succeeded {
                        self.rescan_if_open(source_dir.as_ref());
                    }
                    if self.active_file_path.as_ref() == Some(&source_path) {
                        self.clip_last_outcome = Some(outcome);
                    }
                }
                BgEvent::JellyfinDone { operation, result } => {
                    self.jellyfin_busy = false;
                    self.jellyfin_op_in_flight = None;
                    match result {
                        Ok(msg) => {
                            self.jellyfin_status = Some((msg.clone(), false));
                            if operation == JellyfinOperation::Refresh {
                                self.toast_message = Some((msg, false));
                            }
                        }
                        Err(err) => {
                            self.jellyfin_status = Some((err.clone(), true));
                            if operation == JellyfinOperation::Refresh {
                                self.toast_message = Some((format!("Jellyfin: {err}"), true));
                            }
                        }
                    }
                }
            }
        }
        received_any
    }
}

/// Advance a job id. Events that carry an older one are ignored.
fn next_id(id: &mut u64) -> u64 {
    *id = id.wrapping_add(1);
    *id
}

/// The same file or folder. Windows ignores the case of names, and a path typed
/// or dropped by hand may not match what the scan reads from disk.
fn paths_match(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
        lower(a) == lower(b)
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

fn write_rule_file(path: PathBuf, toml: &str) -> Result<PathBuf, String> {
    match std::fs::write(&path, toml) {
        Ok(()) => Ok(path),
        Err(err) => Err(format!("{}: {err}", path.display())),
    }
}

fn file_label(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn status_rank(status: CompatStatus) -> u8 {
    match status {
        CompatStatus::DirectPlay => 0,
        CompatStatus::DirectStream => 1,
        CompatStatus::Unknown => 2,
        CompatStatus::Transcode => 3,
    }
}

/// Build a small max-pool mipmap chain (2x, 4x, 8x…) over waveform peaks so
/// the renderer can draw a zoomed-out multi-hour waveform by reading only a
/// couple of bins per pixel column instead of scanning the whole peak array.
fn max_pool_half(input: &[f32]) -> Vec<f32> {
    input
        .chunks(2)
        .map(|pair| {
            let second = pair.get(1).copied().unwrap_or(pair[0]);
            pair[0].max(second)
        })
        .collect()
}

fn build_waveform_lod(peaks: &[f32]) -> Vec<Vec<f32>> {
    let mut levels = Vec::new();
    if peaks.len() < 4 {
        return levels;
    }
    let mut current = max_pool_half(peaks);
    while current.len() > 1 {
        let next = max_pool_half(&current);
        let progressed = next.len() < current.len();
        levels.push(current);
        if !progressed || next.len() <= 1 {
            break;
        }
        current = next;
    }
    levels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waveform_lod_preserves_max_and_shrinks() {
        let mut peaks = vec![0.0_f32; 10_000];
        peaks[7_777] = 1.0;
        let levels = build_waveform_lod(&peaks);
        assert!(levels.len() >= 5);
        let mut prev = peaks.len();
        for (idx, level) in levels.iter().enumerate() {
            assert!(level.len() < prev, "level {idx} must shrink");
            assert_eq!(level.iter().copied().fold(0.0_f32, f32::max), 1.0);
            prev = level.len();
        }
        assert!(build_waveform_lod(&[0.5, 0.25]).is_empty());
    }

    #[test]
    fn starting_rule_keeps_everything_and_unticking_removes_only_that_language() {
        let rule = BatchRule::default();
        let mut draft = RuleFormDraft::from_rule(&rule);
        assert!(draft.keeps_audio_lang("eng") && draft.keeps_subs_lang("und"));

        draft.set_keep_audio_lang("rus", false);
        assert!(!draft.keeps_audio_lang("rus"));
        assert!(draft.keeps_audio_lang("eng"));
        let next = draft.to_rule(&rule);
        assert_eq!(next.remove_audio_languages, vec!["rus".to_string()]);
        assert!(next.keep_audio_languages.is_empty());

        draft.set_keep_audio_lang("rus", true);
        assert!(draft.keeps_audio_lang("rus"));
        assert!(draft.to_rule(&rule).remove_audio_languages.is_empty());
    }

    #[test]
    fn unticking_the_last_kept_language_does_not_turn_into_keep_everything() {
        let rule = BatchRule {
            keep_subtitle_languages: vec!["spa".into()],
            drop_unmatched_subtitles: true,
            ..BatchRule::default()
        };
        let mut draft = RuleFormDraft::from_rule(&rule);
        draft.set_keep_subs_lang("spa", false);
        assert!(!draft.keeps_subs_lang("spa"));
        assert!(!draft.keeps_subs_lang("eng"));
    }

    #[test]
    fn extra_language_remaps_survive_the_form() {
        let rule = BatchRule {
            remap_languages: BTreeMap::from([
                ("mis".into(), "spa".into()),
                ("und".into(), "glg".into()),
            ]),
            ..BatchRule::default()
        };
        let draft = RuleFormDraft::from_rule(&rule);
        assert_eq!(draft.to_rule(&rule).remap_languages, rule.remap_languages);
    }

    #[test]
    fn language_checklist_writes_to_rule_and_keeps_absent_languages() {
        // Languages from a loaded rule that the current folder does not contain.
        let rule = BatchRule {
            keep_audio_languages: vec!["jpn".into(), "rus".into()],
            keep_subtitle_languages: vec!["spa".into(), "ukr".into()],
            drop_unmatched_audio: true,
            drop_unmatched_subtitles: true,
            default_audio_language: Some("jpn".into()),
            ..BatchRule::default()
        };

        let mut draft = RuleFormDraft::from_rule(&rule);
        // Ticking a language found in the files must not drop "rus".
        draft.set_keep_audio_lang("spa", true);
        // Unticking a language removes only that language.
        draft.set_keep_subs_lang("spa", false);
        // Adding a new subtitle language keeps the absent "ukr".
        draft.set_keep_subs_lang("eng", true);
        let next = draft.to_rule(&rule);

        assert_eq!(
            next.keep_audio_languages,
            vec!["jpn".to_string(), "rus".to_string(), "spa".to_string()]
        );
        assert_eq!(
            next.keep_subtitle_languages,
            vec!["ukr".to_string(), "eng".to_string()]
        );
        assert_eq!(next.default_audio_language.as_deref(), Some("jpn"));

        // Ticking an existing language twice does not duplicate it.
        draft.set_keep_audio_lang("spa", true);
        draft.set_keep_audio_lang("es", true);
        let next = draft.to_rule(&rule);
        assert_eq!(
            next.keep_audio_languages,
            vec!["jpn".to_string(), "rus".to_string(), "spa".to_string()]
        );

        // A subset of the rule survives editing controls unrelated to the list.
        draft.default_audio_lang = "spa".into();
        draft.keep_backup = false;
        let next = draft.to_rule(&rule);
        assert_eq!(
            next.keep_audio_languages,
            vec!["jpn".to_string(), "rus".to_string(), "spa".to_string()]
        );
        assert_eq!(next.default_audio_language.as_deref(), Some("spa"));
        assert!(!next.keep_backup);
    }

    /// Temporary folder, deleted at the end of the test.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("muxdesk_app_{tag}_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn write(&self, name: &str, content: &str) -> PathBuf {
            let path = self.0.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, content).unwrap();
            path
        }

        /// A cleaned `name` with the backup and fingerprint muxdesk leaves.
        fn cleaned(&self, name: &str, original: &str) -> PathBuf {
            let path = self.write(name, "clean");
            self.write(&format!("{name}.bak"), original);
            let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
            let since = modified.duration_since(std::time::UNIX_EPOCH).unwrap();
            self.write(
                &format!("{name}.bak.rollback-meta"),
                &format!("5 {} {}\n", since.as_secs(), since.subsec_nanos()),
            );
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn settle(state: &mut AppState) {
        for _ in 0..400 {
            state.poll_events();
            if !state.has_background_work() {
                return;
            }
            thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("background work did not finish");
    }

    fn outcome(source: &Path) -> RemuxOutcome {
        let mut backup = source.as_os_str().to_os_string();
        backup.push(".bak");
        RemuxOutcome {
            source_path: source.to_path_buf(),
            engine: muxdesk_core::RemuxEngine::Ffmpeg,
            command_preview: String::new(),
            succeeded: true,
            skipped: false,
            cancelled: false,
            backup_path: Some(backup.into()),
            log: String::new(),
            error: None,
        }
    }

    #[test]
    fn launching_with_a_file_selects_it_when_the_scan_finishes() {
        let tmp = TempDir::new("launch");
        tmp.write("a.mkv", "x");
        let target = tmp.write("b.mkv", "x");
        let mut state = AppState::new(Some(target.clone()));
        assert_eq!(state.pending_scan_folder.as_ref(), Some(&tmp.0));
        assert_eq!(state.current_folder, None);
        assert_eq!(state.active_file_path, None);
        settle(&mut state);
        assert_eq!(state.entries.len(), 2);
        assert_eq!(state.active_file_path.as_ref(), Some(&target));
        assert!(state.scroll_to_active);

        // A later refresh respects what the person selected since.
        let other = tmp.0.join("a.mkv");
        state.select_active_path(other.clone());
        state.start_scan(tmp.0.clone());
        settle(&mut state);
        assert_eq!(state.active_file_path, Some(other));
    }

    #[test]
    fn opening_a_folder_selects_its_first_file() {
        let tmp = TempDir::new("folder");
        let first = tmp.write("a.mkv", "x");
        tmp.write("b.mkv", "x");
        let mut state = AppState::new(Some(tmp.0.clone()));
        settle(&mut state);
        assert_eq!(state.active_file_path, Some(first));
    }

    #[test]
    fn a_dropped_file_replaces_the_selection_and_the_running_scan() {
        let tmp = TempDir::new("drop");
        tmp.write("one/a.mkv", "x");
        tmp.write("two/a.mkv", "x");
        let target = tmp.write("two/b.mkv", "x");
        let mut state = AppState::new(Some(tmp.0.join("one")));
        let replaced = state.scan_id;
        state.search_query = "nothing matches this".into();
        state.open_path(target.clone());

        // The end of the replaced scan must not count as the end of this one.
        for cancelled in [true, false] {
            state
                .tx
                .send(BgEvent::ScanFinished {
                    scan_id: replaced,
                    root: tmp.0.join("one"),
                    files: Vec::new(),
                    errors: Vec::new(),
                    cache_hits: 0,
                    elapsed_ms: 0,
                    cancelled,
                })
                .unwrap();
        }
        settle(&mut state);
        assert_eq!(state.current_folder, Some(tmp.0.join("two")));
        assert_eq!(state.active_file_path, Some(target));
        assert!(state.search_query.is_empty(), "the file must be visible");
    }

    #[test]
    fn a_missing_path_reports_an_error_and_scans_nothing() {
        let tmp = TempDir::new("missing");
        let state = AppState::new(Some(tmp.0.join("gone.mkv")));
        assert!(!state.is_scanning && state.current_folder.is_none());
        assert!(state.toast_message.is_some_and(|(_, is_err)| is_err));
    }

    #[test]
    fn backups_left_by_other_tools_are_found_and_restored() {
        let tmp = TempDir::new("restore");
        let movie = tmp.cleaned("Movie.mkv", "original");
        let edited = tmp.cleaned("Season 1/Show.mkv", "original");
        let mut state = AppState::new(Some(tmp.0.clone()));
        settle(&mut state);
        assert_eq!(state.folder_restore_backups.len(), 2);
        assert_eq!(state.folder_all_backups.len(), 2);

        // Changed after the cleanup, so restoring it would lose work.
        std::fs::write(&edited, "edited later").unwrap();
        state.remux_outcomes = vec![outcome(&movie), outcome(&edited)];
        state.pending_restore_folder_backups = true;
        state.start_restore_folder_backups();
        assert!(state.backups_busy && !state.pending_restore_folder_backups);
        settle(&mut state);

        assert_eq!(std::fs::read_to_string(&movie).unwrap(), "original");
        assert_eq!(std::fs::read_to_string(&edited).unwrap(), "edited later");
        assert!(!state.backups_busy);
        assert_eq!(state.folder_restore_backups.len(), 1);
        assert_eq!(state.folder_restore_backups[0].original, edited);
        assert_eq!(state.remux_outcomes[0].backup_path, None);
        assert!(state.remux_outcomes[1].backup_path.is_some());
        let (message, is_err) = state.toast_message.clone().expect("result message");
        assert!(is_err && message.contains("Show.mkv"), "{message}");
    }

    #[test]
    fn cleaning_backups_keeps_the_only_copy_left() {
        let tmp = TempDir::new("prune");
        let movie = tmp.cleaned("Movie.mkv", "original");
        let lost = tmp.cleaned("Lost.mkv", "original");
        std::fs::remove_file(&lost).unwrap();
        let mut state = AppState::new(Some(tmp.0.clone()));
        settle(&mut state);
        assert_eq!(state.folder_all_backups.len(), 2);

        state.remux_outcomes = vec![outcome(&movie)];
        state.pending_prune_folder_backups = true;
        state.start_prune_folder_backups();
        assert!(state.backups_busy && !state.pending_prune_folder_backups);
        settle(&mut state);

        assert_eq!(std::fs::read_to_string(&movie).unwrap(), "clean");
        assert!(!tmp.0.join("Movie.mkv.bak").exists());
        assert_eq!(state.folder_all_backups.len(), 1);
        assert_eq!(state.folder_all_backups[0].original, lost);
        assert_eq!(state.remux_outcomes[0].backup_path, None);
        let (message, is_err) = state.toast_message.clone().expect("result message");
        assert!(is_err && message.contains(&format_bytes(8)), "{message}");
    }

    #[test]
    fn backup_actions_wait_for_other_work_and_lists_follow_the_folder() {
        let tmp = TempDir::new("guards");
        let movie = tmp.cleaned("one/Movie.mkv", "original");
        tmp.write("two/Other.mkv", "x");
        let mut state = AppState::new(Some(tmp.0.join("one")));
        settle(&mut state);

        state.is_remuxing = true;
        state.start_restore_folder_backups();
        state.start_prune_folder_backups();
        assert!(!state.backups_busy);
        state.is_remuxing = false;

        // Leaving the folder forgets its backups, even if a late list arrives.
        let late = BgEvent::BackupsLoaded {
            request_id: state.backups_request_id,
            restorable: state.folder_restore_backups.clone(),
            all: state.folder_all_backups.clone(),
        };
        state.pending_prune_folder_backups = true;
        state.start_scan(tmp.0.join("two"));
        assert!(state.folder_all_backups.is_empty() && !state.pending_prune_folder_backups);
        state.tx.send(late).unwrap();
        settle(&mut state);
        assert!(state.folder_all_backups.is_empty() && state.folder_restore_backups.is_empty());
        assert!(movie.with_extension("mkv.bak").exists());
    }

    fn audio(index: u32, language: &str) -> muxdesk_core::AudioTrack {
        muxdesk_core::AudioTrack {
            track_index: index + 1,
            stream_index: index,
            track_number: index + 2,
            codec: "aac".into(),
            codec_raw: "A_AAC".into(),
            channels: Some(2),
            sample_rate: Some(48_000),
            bit_depth: None,
            language: language.into(),
            title: None,
            flags: Default::default(),
        }
    }

    fn external(path: &Path) -> muxdesk_core::ExternalSubtitle {
        muxdesk_core::ExternalSubtitle {
            path: path.to_path_buf(),
            file_name: file_label(path),
            format: "srt".into(),
            detected_language: "spa".into(),
            forced: false,
            match_reason: String::new(),
        }
    }

    const SRT: &str = "1\n00:00:01,000 --> 00:00:02,000\nHola\n";

    /// `a.mkv` and `b.mkv` with two audio tracks and two external subtitles
    /// each, `a.mkv` active. The tracks are made up; the files are not videos.
    fn loaded(tmp: &TempDir) -> AppState {
        for name in ["a", "b"] {
            tmp.cleaned(&format!("{name}.mkv"), "original");
            tmp.write(&format!("{name}.srt"), SRT);
            tmp.write(&format!("{name}.en.srt"), SRT);
        }
        let mut state = AppState::new(Some(tmp.0.clone()));
        settle(&mut state);
        assert_eq!(state.entries.len(), 2);
        for entry in &mut state.entries {
            let media = &mut entry.media;
            media.duration_ms = Some(10_000);
            media.audio_tracks = vec![audio(0, "eng"), audio(1, "rus")];
            let srt = media.path.with_extension("srt");
            let other = media.path.with_extension("en.srt");
            media.external_subtitles = vec![external(&srt), external(&other)];
        }
        state.select_active_path(tmp.0.join("b.mkv"));
        state.select_active_path(tmp.0.join("a.mkv"));
        state
    }

    fn send(state: &mut AppState, event: BgEvent) {
        state.tx.send(event).unwrap();
        state.poll_events();
    }

    fn running_jobs(state: &AppState) -> [bool; 4] {
        [
            state.is_remuxing,
            state.backups_busy,
            state.sync_apply_running,
            state.clip_exporting,
        ]
    }

    /// Everything each job needs to start, so only the guard can stop it.
    fn ready_for_every_job(tmp: &TempDir) -> AppState {
        let mut state = loaded(tmp);
        state.tools.as_mut().unwrap().ffmpeg.available = true;
        state.rule_draft.set_keep_audio_lang("rus", false);
        state.remux_outcomes = vec![outcome(&tmp.0.join("a.mkv"))];
        state.ensure_sync_subtitle();
        state.sync_offset_ms = 250;
        state.set_clip_in(0);
        state.set_clip_out(1_000);
        state
    }

    type Start = fn(&mut AppState);
    /// Every way to start a job that touches files, and the flag it raises.
    const STARTS: [(Start, usize); 6] = [
        (AppState::start_batch_remux, 0),
        (AppState::start_undo_last_batch, 1),
        (AppState::start_restore_folder_backups, 1),
        (AppState::start_prune_folder_backups, 1),
        (AppState::start_apply_sync_offset, 2),
        (AppState::start_clip_export, 3),
    ];

    #[test]
    fn only_one_job_touches_files_at_a_time() {
        let block: [Start; 5] = [
            |s| s.is_remuxing = true,
            |s| s.backups_busy = true,
            |s| s.sync_apply_running = true,
            |s| s.clip_exporting = true,
            |s| s.is_scanning = true,
        ];
        let tmp = TempDir::new("exclusive");
        let mut state = ready_for_every_job(&tmp);
        for (kind, set) in block.into_iter().enumerate() {
            set(&mut state);
            let before = running_jobs(&state);
            assert_eq!(state.has_mutating_job(), kind < 4);
            assert!(state.mutation_blocked_reason().is_some());
            for (start, _) in STARTS {
                state.toast_message = None;
                start(&mut state);
                assert_eq!(running_jobs(&state), before);
                assert!(state.toast_message.is_some(), "the person is told why");
            }
            state.request_apply_without_backup();
            assert_eq!(state.pending_apply_without_backup, None);
            state.is_remuxing = false;
            state.backups_busy = false;
            state.sync_apply_running = false;
            state.clip_exporting = false;
            state.is_scanning = false;
        }
        assert!(tmp.0.join("a.mkv.bak").exists());

        // The same calls do start when nothing else is running.
        for (i, (start, flag)) in STARTS.into_iter().enumerate() {
            let tmp = TempDir::new(&format!("exclusive_{i}"));
            let mut state = ready_for_every_job(&tmp);
            start(&mut state);
            let mut expected = [false; 4];
            expected[flag] = true;
            assert_eq!(running_jobs(&state), expected, "job {i}");
            settle(&mut state);
            assert!(!state.has_mutating_job());
        }
    }

    #[test]
    fn undoing_a_batch_restores_its_originals_in_the_background() {
        let tmp = TempDir::new("undo");
        let mut state = ready_for_every_job(&tmp);
        state.start_undo_last_batch();
        settle(&mut state);
        let read = |name: &str| std::fs::read_to_string(tmp.0.join(name)).unwrap();
        assert_eq!(read("a.mkv"), "original");
        assert_eq!(read("b.mkv"), "clean", "it was not part of the batch");
        assert_eq!(state.remux_outcomes[0].backup_path, None);
    }

    fn applied(state: &AppState, tmp: &TempDir, job_id: u64) -> BgEvent {
        BgEvent::SyncApplied {
            job_id,
            folder: state.current_folder.clone(),
            file_path: tmp.0.join("a.mkv"),
            target_key: format!("external:{}", tmp.0.join("a.srt").display()),
            internal: false,
            result: Ok(SyncResult {
                output_path: tmp.0.join("a.srt"),
                method: "srt".into(),
                shifted_cues: 1,
                log: String::new(),
            }),
        }
    }

    #[test]
    fn a_finished_offset_only_resets_the_subtitle_it_was_applied_to() {
        let tmp = TempDir::new("applied");
        let mut state = loaded(&tmp);
        state.ensure_sync_subtitle();
        state.sync_apply_running = true;
        state.sync_apply_job_id = 7;
        state.sync_offset_ms = 250;

        // A job that is not the running one says nothing about it.
        let event = applied(&state, &tmp, 6);
        send(&mut state, event);
        assert!(state.sync_apply_running && state.sync_offset_ms == 250);

        // Another file is on screen: the job is still running, then ends
        // without touching what the person is doing there.
        state.select_active_path(tmp.0.join("b.mkv"));
        state.ensure_sync_subtitle();
        assert!(state.sync_apply_running);
        state.sync_offset_ms = 90;
        let event = applied(&state, &tmp, 7);
        send(&mut state, event);
        assert!(!state.sync_apply_running && state.is_scanning);
        assert_eq!(state.sync_offset_ms, 90);
        assert_eq!(state.sync_last_result, None);
        settle(&mut state);

        // Another subtitle of the same file.
        let mut state = loaded(&tmp);
        state.ensure_sync_subtitle();
        state.set_sync_target(Some(SubtitleTarget::External {
            path: tmp.0.join("a.en.srt"),
        }));
        state.sync_offset_ms = 40;
        state.sync_apply_running = true;
        let event = applied(&state, &tmp, 0);
        send(&mut state, event);
        assert!(!state.sync_apply_running);
        assert_eq!(state.sync_offset_ms, 40);
        settle(&mut state);

        // The one it was applied to.
        let mut state = loaded(&tmp);
        state.ensure_sync_subtitle();
        state.sync_offset_ms = 250;
        state.sync_apply_running = true;
        let event = applied(&state, &tmp, 0);
        send(&mut state, event);
        assert_eq!(state.sync_offset_ms, 0);
        assert!(state.sync_last_result.is_some());
        settle(&mut state);
    }

    #[test]
    fn a_late_alignment_never_reaches_another_file_subtitle_or_audio() {
        let tmp = TempDir::new("align");
        let mut state = loaded(&tmp);
        state.ensure_sync_subtitle();
        let done = |state: &AppState| BgEvent::AutoAlignDone {
            job_id: state.sync_auto_job_id,
            file_path: state.sync_file_path.clone().unwrap(),
            target_key: state.sync_target_key().unwrap(),
            audio_stream_index: state.sync_audio_stream_index,
            result: Ok(AutoAlignProposal {
                offset_ms: 500,
                confidence: 1.0,
                method: "test".into(),
                notes: String::new(),
            }),
        };

        let event = done(&state);
        state.sync_auto_running = true;
        send(&mut state, event);
        assert!(!state.sync_auto_running && state.sync_auto_proposal.is_some());

        let changes: [Start; 3] = [
            |s| s.set_sync_audio_index(1),
            |s| {
                let path = s.active_file_path.as_ref().unwrap();
                let path = path.with_extension("en.srt");
                s.set_sync_target(Some(SubtitleTarget::External { path }));
            },
            |s| {
                let path = s.active_file_path.as_ref().unwrap();
                s.select_active_path(path.with_file_name("b.mkv"));
                s.ensure_sync_subtitle();
            },
        ];
        for change in changes {
            let event = done(&state);
            state.sync_auto_running = true;
            change(&mut state);
            assert!(!state.sync_auto_running && state.sync_auto_proposal.is_none());
            // The id alone is enough, and so is the selection it carries.
            let mut same_id = done(&state);
            if let (
                BgEvent::AutoAlignDone {
                    file_path,
                    target_key,
                    audio_stream_index,
                    ..
                },
                BgEvent::AutoAlignDone {
                    file_path: old_file,
                    target_key: old_target,
                    audio_stream_index: old_audio,
                    ..
                },
            ) = (&mut same_id, &event)
            {
                *file_path = old_file.clone();
                *target_key = old_target.clone();
                *audio_stream_index = *old_audio;
            }
            send(&mut state, event);
            send(&mut state, same_id);
            assert!(state.sync_auto_proposal.is_none());
        }
        settle(&mut state);
    }

    #[test]
    fn a_cancelled_waveform_cannot_end_the_retry() {
        let tmp = TempDir::new("waveform");
        let mut state = loaded(&tmp);
        state.tools.as_mut().unwrap().ffmpeg.available = false;
        let event = |state: &AppState, cancelled, result| {
            let (file_path, audio_stream_index) = state.waveform_loading_key.clone().unwrap();
            BgEvent::WaveformLoaded {
                job_id: state.waveform_job_id,
                file_path,
                audio_stream_index,
                cancelled,
                result,
            }
        };
        state.ensure_sync_waveform();
        let late = event(&state, true, Err("cancelled".into()));
        state.cancel_waveform_load();
        assert!(state.waveform_loading_key.is_none() && state.waveform_failed_key.is_some());
        // Not started again on its own.
        state.ensure_sync_waveform();
        assert!(state.waveform_loading_key.is_none());

        state.retry_sync_loads();
        state.ensure_sync_waveform();
        // Both the late event below and the first worker's are now queued.
        state.waveform_job_id += 1;
        send(&mut state, late);
        assert!(state.waveform_loading_key.is_some() && state.waveform_error.is_none());

        // Cancelling is not an error, whatever language the message is in.
        let current = event(&state, true, Err("waveform extraction cancelled".into()));
        send(&mut state, current);
        assert!(state.waveform_loading_key.is_none() && state.waveform_error.is_none());
    }

    #[test]
    fn a_subtitle_of_the_previous_file_is_ignored() {
        let tmp = TempDir::new("doc");
        let mut state = loaded(&tmp);
        state.ensure_sync_subtitle();
        let late = |state: &AppState| BgEvent::SyncDocLoaded {
            job_id: state.sync_doc_job_id,
            target_key: "internal:0".into(),
            result: Err("from another file".into()),
        };
        let stale = late(&state);
        state.select_active_path(tmp.0.join("b.mkv"));
        state.ensure_sync_subtitle();
        state.tx.send(stale).unwrap();
        settle(&mut state);
        assert!(state.sync_doc.is_some() && state.sync_doc_error.is_none());
    }

    #[test]
    fn a_finished_clip_is_reported_on_its_own_file_only() {
        let tmp = TempDir::new("clip");
        let mut state = loaded(&tmp);
        let done = |job_id, source_dir| BgEvent::ClipDone {
            job_id,
            source_dir,
            source_path: tmp.0.join("a.mkv"),
            outcome: ClipOutcome {
                output_path: tmp.0.join("clip.mkv"),
                size_bytes: 1,
                duration_ms: 1,
                preset: ClipPreset::LosslessCopy,
                command_preview: String::new(),
                succeeded: true,
                cancelled: false,
                log: String::new(),
                error: None,
            },
        };
        state.clip_exporting = true;
        state.clip_job_id = 3;
        send(&mut state, done(2, None));
        assert!(state.clip_exporting);

        state.select_active_path(tmp.0.join("b.mkv"));
        send(&mut state, done(3, Some(tmp.0.join("elsewhere"))));
        assert!(!state.clip_exporting && !state.is_scanning);
        assert!(state.clip_last_outcome.is_none() && state.toast_message.is_some());

        state.select_active_path(tmp.0.join("a.mkv"));
        send(&mut state, done(3, Some(tmp.0.clone())));
        assert!(state.clip_last_outcome.is_some() && state.is_scanning);
        settle(&mut state);
    }

    #[test]
    fn a_rescan_drops_everything_read_from_the_old_files() {
        let tmp = TempDir::new("rescan");
        let mut state = loaded(&tmp);
        state.show_preview = true;
        state.preview_in_flight = true;
        state.preview_request_id = 5;
        state.clip_audio_idx = Some(1);
        state.waveform_key = Some((tmp.0.join("a.mkv"), 0));
        state.waveform = Some(WaveformData {
            duration_ms: 10_000,
            sample_rate_hz: 25,
            peaks: vec![0.5; 8],
            audio_stream_index: 0,
        });
        let frame = BgEvent::PreviewFrameReady {
            request_id: 5,
            file_path: tmp.0.join("a.mkv"),
            cancelled: false,
            result: Ok(PreviewFrame {
                timestamp_ms: 0,
                width: 1,
                height: 1,
                rgba: vec![0; 4],
            }),
        };
        // The files on disk have no audio, as after a batch that removed it.
        state.start_scan(tmp.0.clone());
        settle(&mut state);
        send(&mut state, frame);
        assert!(state.preview_frame.is_none() && !state.preview_in_flight);
        assert!(state.waveform.is_none() && state.waveform_key.is_none());
        assert_eq!(state.clip_audio_idx, None);
    }

    #[test]
    fn the_sound_of_a_closed_preview_does_not_report_on_the_next_one() {
        let tmp = TempDir::new("sound");
        let mut state = loaded(&tmp);
        state.toggle_preview();
        state.preview_audio_running = true;
        let job_id = state.preview_audio_job_id;
        state.toggle_preview();
        assert!(!state.preview_audio_running);
        state.toggle_preview();
        state.preview_audio_running = true;
        let result = Err("late".into());
        send(&mut state, BgEvent::AudioPreviewDone { job_id, result });
        assert!(state.preview_audio_running && state.preview_audio_msg.is_none());
    }

    #[test]
    fn cancelling_a_scan_keeps_the_folder_that_was_open() {
        let tmp = TempDir::new("cancel");
        tmp.write("one/a.mkv", "x");
        let next = tmp.write("two/b.mkv", "x");
        let (one, two) = (tmp.0.join("one"), tmp.0.join("two"));
        let cancelled = |state: &AppState, root: &Path| BgEvent::ScanFinished {
            scan_id: state.scan_id,
            root: root.to_path_buf(),
            files: Vec::new(),
            errors: Vec::new(),
            cache_hits: 0,
            elapsed_ms: 0,
            cancelled: true,
        };

        // Nothing was open yet: back to the start, not to an empty folder.
        let mut state = AppState::new(None);
        state.start_scan(one.clone());
        state.scan_id += 1;
        let event = cancelled(&state, &one);
        send(&mut state, event);
        assert!(!state.is_scanning);
        assert!(state.current_folder.is_none() && state.scan_elapsed_ms.is_none());

        state.start_scan(one.clone());
        settle(&mut state);
        state.open_path(next.clone());
        assert_eq!(state.current_folder.as_ref(), Some(&one));
        assert_eq!(state.pending_scan_folder.as_ref(), Some(&two));
        state.scan_id += 1;
        let event = cancelled(&state, &two);
        send(&mut state, event);
        assert_eq!(state.current_folder.as_ref(), Some(&one));
        assert_eq!(state.entries.len(), 1);
        assert!(state.pending_scan_folder.is_none() && state.pending_select.is_none());

        // A job that ends meanwhile does not replace the scan, but the files
        // it changed are listed again once that scan is cancelled.
        state.start_scan(two.clone());
        state.rescan_if_open(Some(&one));
        assert_eq!(state.pending_scan_folder.as_ref(), Some(&two));
        state.scan_id += 1;
        let event = cancelled(&state, &two);
        send(&mut state, event);
        assert_eq!(state.pending_scan_folder.as_ref(), Some(&one));
        settle(&mut state);
        assert_eq!(state.current_folder, Some(one));
    }

    #[test]
    fn applying_without_a_backup_is_asked_again_when_the_batch_changes() {
        let tmp = TempDir::new("nobackup");
        let mut state = loaded(&tmp);
        state.rule_draft.keep_backup = false;
        state.rule_draft.set_keep_audio_lang("rus", false);
        state.request_apply_without_backup();
        let asked = PendingNoBackupApply {
            folder: tmp.0.clone(),
            file_count: 1,
        };
        assert_eq!(state.pending_apply_without_backup, Some(asked.clone()));
        assert!(state.has_modal_open());

        let changes: [Start; 3] = [
            |s| s.sync_rule_from_draft(),
            |s| {
                let path = s.active_file_path.as_ref().unwrap();
                s.select_active_path(path.with_file_name("b.mkv"));
            },
            |s| s.refresh_folder(),
        ];
        for change in changes {
            state.pending_apply_without_backup = Some(asked.clone());
            change(&mut state);
            assert_eq!(state.pending_apply_without_backup, None);
        }
        settle(&mut state);

        // Confirming a question about another batch starts nothing.
        let mut state = loaded(&tmp);
        state.rule_draft.keep_backup = false;
        state.pending_apply_without_backup = Some(asked);
        state.confirm_apply_without_backup();
        assert!(!state.is_remuxing && state.pending_apply_without_backup.is_none());
    }

    #[test]
    fn closing_the_jellyfin_dialog_without_saving_changes_nothing() {
        let mut state = AppState::new(None);
        let saved = JellyfinConfig {
            enabled: false,
            base_url: "http://saved:8096".into(),
            api_key: "saved".into(),
            library_id: Some("films".into()),
        };
        state.jellyfin = saved.clone();
        state.open_jellyfin_dialog();
        assert!(state.has_modal_open());
        assert_eq!(state.jellyfin_draft_library_id, "films");
        state.jellyfin_draft.enabled = true;
        state.jellyfin_draft.base_url = "http://typo:1".into();
        state.jellyfin_draft_library_id.clear();
        state.show_jellyfin_dialog = false;

        assert_eq!(state.jellyfin, saved);
        // The refresh after a batch follows the saved settings: disabled.
        state.maybe_trigger_jellyfin_after_batch();
        assert!(!state.jellyfin_busy);
        state.open_jellyfin_dialog();
        assert_eq!(state.jellyfin_draft, saved);
        assert_eq!(state.jellyfin_draft_library_id, "films");
    }

    #[test]
    fn saving_a_rule_reports_what_really_happened() {
        let tmp = TempDir::new("rule");
        let path = tmp.0.join("rule.toml");
        assert_eq!(write_rule_file(path.clone(), "x"), Ok(path.clone()));
        let failed = write_rule_file(tmp.0.join("missing/rule.toml"), "x");
        assert!(failed.is_err());

        let mut state = AppState::new(None);
        for (result, is_error) in [(Ok(path), false), (failed, true)] {
            send(&mut state, BgEvent::RuleSaved(result));
            assert_eq!(state.toast_message.take().unwrap().1, is_error);
        }
    }

    #[test]
    fn file_names_are_compared_as_the_system_does() {
        let same_name = paths_match(Path::new("/tv/Show.mkv"), Path::new("/TV/show.MKV"));
        assert_eq!(same_name, cfg!(windows));
        assert!(paths_match(Path::new("/tv/a.mkv"), Path::new("/tv/a.mkv")));
    }
}
