pub mod cache;
pub mod clip;
pub mod directplay;
mod fsutil;
pub mod i18n;
pub mod jellyfin;
pub mod matcher;
pub mod model;
pub mod parser;
pub mod preview;
pub mod remux;
pub mod rules;
pub mod scanner;
pub mod sync;
pub mod tools;
pub mod waveform;

pub use cache::MetadataCache;
pub use clip::{
    ClipOutcome, ClipPreset, ClipRequest, build_clip_args, discord_bitrates, export_clip,
};
pub use directplay::{
    CompatCounts, CompatReason, CompatStatus, DirectPlayProfile, DirectPlayReport, ReasonCategory,
    VideoCodecLimit, builtin_profiles, evaluate_directplay, find_profile, load_profile_from_file,
};
pub use jellyfin::{
    JellyfinConfig, JellyfinStatus, jellyfin_config_path, jellyfin_status, load_jellyfin_config,
    save_jellyfin_config, test_connection, trigger_library_refresh,
};
pub use matcher::{EpisodeKey, extract_episode_key, match_external_subtitles};
pub use model::{
    Attachment, AudioTrack, ChromaFormat, ContainerKind, ExternalSubtitle, MediaFile, ParserSource,
    SubtitleTrack, TrackFlags, VideoTrack, format_bytes, format_channels, format_duration,
    language_name, normalize_language,
};
pub use parser::inspect_media_file;
pub use preview::{
    PreviewFrame, extract_preview_frame, extract_short_audio_preview, format_timecode,
    parse_timecode, play_short_preview_external,
};
pub use remux::{
    BackupEntry, RemuxEngine, RemuxOptions, RemuxOutcome, RemuxProgress, execute_batch_plans,
    execute_plan, find_all_backups, find_backups, prune_backup, rollback_backup,
};
pub use rules::{
    BatchRule, DiffKind, DiffLine, FilePlan, PlannedExternalSub, PlannedTrack, TrackAction,
    TrackKind, plan_file,
};
pub use scanner::{ScanOptions, ScanProgress, ScanResult, scan_directory, scan_path};
pub use sync::{
    AutoAlignProposal, SubtitleCue, SubtitleDocument, SubtitleFormat, SyncResult,
    auto_align_with_alass, cues_near, extract_internal_subtitle, parse_subtitle_file,
    parse_subtitle_str, propose_auto_align, shift_internal_subtitle_lossless, shift_srt_file,
    shift_subtitle_file,
};
pub use tools::{ToolAvailability, ToolInfo};
pub use waveform::{
    WaveformData, extract_waveform, load_cached_waveform, save_cached_waveform, waveform_cache_dir,
    waveform_cache_key,
};
