mod mcp;
mod ops;

use clap::{Args, Parser, Subcommand, ValueEnum};
use muxdesk_core::i18n::{self, Lang};
use muxdesk_core::{
    AudioTarget, BackupEntry, BatchRule, ClipPreset, ClipRequest, CompatCounts, CompatStatus,
    DiffKind, FilePlan, FixOptions, JellyfinConfig, MetadataCache, PathMapping, RemuxOutcome,
    ScanOptions, ToolAvailability, builtin_profiles, export_clip, find_all_backups, find_backups,
    format_bytes, format_duration, format_timecode, jellyfin_status, load_jellyfin_config,
    normalize_language, parse_path_mapping, parse_timecode, save_jellyfin_config, scan_directory,
    test_connection, trigger_library_refresh,
};
use muxdesk_core::{tr, ts};
use ops::{LocalCheck, Refresh, SyncReport, SyncRequest, SyncTarget};
use serde_json::{Value, json};
use std::io::{BufWriter, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Parser)]
#[command(
    name = "muxdesk",
    version,
    about = "See which videos your devices can play directly and clean their tracks in batch, without re-encoding"
)]
struct Cli {
    /// Output language: en or es (defaults to the system language)
    #[arg(long, global = true, value_name = "LANG", value_parser = parse_lang)]
    lang: Option<Lang>,
    /// Print JSON for scripts and agents; errors go to stderr as JSON too
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum ClipPresetArg {
    Lossless,
    Discord10mb,
    Shorts,
    #[value(alias = "vaapi_safe")]
    VaapiSafe,
}

impl ClipPresetArg {
    fn to_preset(self) -> ClipPreset {
        match self {
            Self::Lossless => ClipPreset::LosslessCopy,
            Self::Discord10mb => ClipPreset::Discord10Mb,
            Self::Shorts => ClipPreset::Shorts9x16,
            Self::VaapiSafe => ClipPreset::H264VaapiSafe,
        }
    }
}

/// Track edits given straight on the command line. Languages accept `es`, `spa` or `Spanish`.
#[derive(Args, Default)]
struct TrackEdits {
    /// Keep only these audio languages, for example en,es
    #[arg(long, value_delimiter = ',', value_name = "LANGS")]
    keep_audio: Vec<String>,
    /// Remove these audio languages
    #[arg(long, value_delimiter = ',', value_name = "LANGS")]
    drop_audio: Vec<String>,
    /// Keep only these subtitle languages
    #[arg(long, value_delimiter = ',', value_name = "LANGS")]
    keep_subs: Vec<String>,
    /// Remove these subtitle languages
    #[arg(long, value_delimiter = ',', value_name = "LANGS")]
    drop_subs: Vec<String>,
    /// Remove image subtitles (PGS, VobSub), which force the server to re-encode the video
    #[arg(long)]
    drop_image_subs: bool,
    /// Put matching .srt/.ass/.vtt files inside the video
    #[arg(long)]
    embed_subs: bool,
    /// Make this audio language the default track
    #[arg(long, value_name = "LANG")]
    default_audio: Option<String>,
    /// Make this subtitle language the default track
    #[arg(long, value_name = "LANG")]
    default_subs: Option<String>,
    /// Put audio tracks in this language order, for example ja,es
    #[arg(long, value_delimiter = ',', value_name = "LANGS")]
    audio_order: Vec<String>,
    /// Put subtitle tracks in this language order
    #[arg(long, value_delimiter = ',', value_name = "LANGS")]
    sub_order: Vec<String>,
    /// Mark the subtitles in this language as forced
    #[arg(long, value_name = "LANG")]
    forced_subs: Option<String>,
    /// Language of the external subtitles whose file name does not say it
    #[arg(long, value_name = "LANG")]
    ext_sub_lang: Option<String>,
    /// Relabel a language before anything else, for example und=es
    #[arg(long, value_name = "FROM=TO", value_parser = parse_relabel)]
    relabel: Vec<(String, String)>,
}

impl TrackEdits {
    /// The rule file, if any, with these edits on top.
    fn into_rule(self, file: Option<&Path>) -> Result<BatchRule, String> {
        let mut rule = match file {
            Some(path) => BatchRule::load_from_file(path)?,
            None => BatchRule::default(),
        };
        self.add_to(&mut rule);
        Ok(rule)
    }

    fn add_to(self, rule: &mut BatchRule) {
        let codes = |list: Vec<String>| {
            list.iter()
                .map(|l| normalize_language(l))
                .collect::<Vec<_>>()
        };
        if !self.keep_audio.is_empty() {
            rule.keep_audio_languages = codes(self.keep_audio);
            rule.drop_unmatched_audio = true;
        }
        if !self.keep_subs.is_empty() {
            rule.keep_subtitle_languages = codes(self.keep_subs);
            rule.drop_unmatched_subtitles = true;
        }
        rule.remove_audio_languages.extend(codes(self.drop_audio));
        rule.remove_subtitle_languages.extend(codes(self.drop_subs));
        rule.drop_bitmap_subtitles |= self.drop_image_subs;
        rule.attach_external_subtitles |= self.embed_subs;
        if let Some(lang) = self.default_audio {
            rule.default_audio_language = Some(normalize_language(&lang));
        }
        if let Some(lang) = self.default_subs {
            rule.default_subtitle_language = Some(normalize_language(&lang));
        }
        if !self.audio_order.is_empty() {
            rule.preferred_audio_order = codes(self.audio_order);
        }
        if !self.sub_order.is_empty() {
            rule.preferred_subtitle_order = codes(self.sub_order);
        }
        if let Some(lang) = self.forced_subs {
            rule.forced_subtitle_language = Some(normalize_language(&lang));
        }
        if let Some(lang) = self.ext_sub_lang {
            rule.external_subtitle_default_language = normalize_language(&lang);
        }
        rule.remap_languages.extend(self.relabel);
    }
}

fn parse_relabel(value: &str) -> Result<(String, String), String> {
    let (from, to) = value.split_once('=').ok_or("FROM=TO")?;
    Ok((normalize_language(from), normalize_language(to)))
}

fn parse_status(value: &str) -> Result<CompatStatus, String> {
    CompatStatus::parse_filter(value)
        .ok_or_else(|| "direct_play, direct_stream, transcode, unknown".to_string())
}

fn parse_lang(value: &str) -> Result<Lang, String> {
    Lang::from_locale(value).ok_or_else(|| "en, es".to_string())
}

fn parse_audio_target(value: &str) -> Result<AudioTarget, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "aac" => Ok(AudioTarget::Aac),
        "ac3" => Ok(AudioTarget::Ac3),
        _ => Err("aac or ac3".to_string()),
    }
}

#[derive(Subcommand)]
enum JellyfinAction {
    /// Show the saved connection, without the API key
    Status,
    /// Check a server and save its URL and API key for later (the key is read from stdin)
    Login {
        /// Jellyfin base URL, for example http://192.168.1.10:8096
        url: String,
    },
    /// Check the connection and the credentials against a Jellyfin server
    Test {
        /// Jellyfin base URL (defaults to the saved settings). The saved API key is
        /// never sent to another server: pass --key for that one
        #[arg(long)]
        url: Option<String>,
        /// Jellyfin API key (defaults to the saved settings)
        #[arg(long)]
        key: Option<String>,
    },
    /// Trigger a refresh of the library or of a single item
    Refresh {
        /// Jellyfin base URL (defaults to the saved settings). The saved API key is
        /// never sent to another server: pass --key for that one
        #[arg(long)]
        url: Option<String>,
        /// Jellyfin API key (defaults to the saved settings)
        #[arg(long)]
        key: Option<String>,
        /// Library or item ID to refresh (defaults to the whole library)
        #[arg(long)]
        library: Option<String>,
    },
    /// Show active playback sessions, why Jellyfin transcodes them, and muxdesk's verdict
    Sessions {
        /// Jellyfin base URL (defaults to the saved settings). The saved API key is
        /// never sent to another server: pass --key for that one
        #[arg(long)]
        url: Option<String>,
        /// Jellyfin API key (defaults to the saved settings)
        #[arg(long)]
        key: Option<String>,
        /// Built-in profile (run `muxdesk profiles` to list them) or path to a .toml/.json
        #[arg(long, default_value = "vaapi_modest")]
        profile: String,
        /// Map a server path to a local path, for Jellyfin in Docker (repeatable), e.g. /media=/mnt/media
        #[arg(long, value_name = "SERVER_PATH=LOCAL_PATH")]
        map: Vec<String>,
    },
}

#[derive(Args)]
struct ScanArgs {
    /// Folder or video file
    path: PathBuf,
    /// Stay in this folder, without entering subfolders
    #[arg(long)]
    no_recursive: bool,
    #[arg(long)]
    no_cache: bool,
    /// Maximum number of parser threads
    #[arg(long)]
    threads: Option<usize>,
    /// Show at most this many files
    #[arg(long, value_name = "N")]
    limit: Option<usize>,
}

#[derive(Args)]
struct CheckArgs {
    /// Folder or video file
    path: PathBuf,
    /// Built-in profile (run `muxdesk profiles` to list them) or path to a .toml/.json
    #[arg(long, default_value = "vaapi_modest")]
    profile: String,
    #[arg(long)]
    no_recursive: bool,
    /// Show only these statuses: direct_play, direct_stream, transcode, unknown
    #[arg(long, value_delimiter = ',', value_name = "STATUSES", value_parser = parse_status)]
    only: Vec<CompatStatus>,
    /// Show only the counts, always over every file
    #[arg(long)]
    summary: bool,
    /// Show at most this many files
    #[arg(long, value_name = "N")]
    limit: Option<usize>,
    /// Exit with an error when any file needs transcoding, shown or not
    #[arg(long)]
    fail_on_transcode: bool,
}

#[derive(Args)]
struct ApplyArgs {
    /// Folder or video file
    path: PathBuf,
    /// Rule file (.toml/.json). The options below are added on top of it
    #[arg(long)]
    rule: Option<PathBuf>,
    #[command(flatten)]
    edits: TrackEdits,
    /// Add a converted compatible audio track (aac or ac3) when the default track needs it
    #[arg(long, value_name = "CODEC", value_parser = parse_audio_target)]
    add_audio: Option<AudioTarget>,
    /// Show the exact plan without touching any file
    #[arg(long)]
    dry_run: bool,
    /// Delete the originals for good after a successful remux (no .bak copy)
    #[arg(long)]
    no_backup: bool,
    /// Apply without asking for confirmation
    #[arg(long)]
    yes: bool,
    #[arg(long)]
    no_recursive: bool,
    /// Lossless remuxes in parallel (1..=4)
    #[arg(long, default_value_t = 2)]
    jobs: usize,
    /// Jellyfin base URL, to refresh the library after the batch
    #[arg(long)]
    jellyfin_url: Option<String>,
    /// Jellyfin API key for that refresh
    #[arg(long)]
    jellyfin_key: Option<String>,
    /// Jellyfin library or item ID to refresh
    #[arg(long)]
    jellyfin_library: Option<String>,
    /// Refresh Jellyfin after the batch with the saved settings
    #[arg(long)]
    jellyfin: bool,
}

#[derive(Args)]
struct FixArgs {
    /// Folder or video file
    path: PathBuf,
    /// Built-in profile (run `muxdesk profiles` to list them) or path to a .toml/.json
    #[arg(long, default_value = "vaapi_modest")]
    profile: String,
    /// Codec for converted audio (aac or ac3). Defaults to what the profile supports best
    #[arg(long, value_name = "CODEC", value_parser = parse_audio_target)]
    audio: Option<AudioTarget>,
    /// Remove image subtitles instead of switching to a text subtitle
    #[arg(long)]
    drop_image_subs: bool,
    /// Show the plan without touching any file
    #[arg(long)]
    dry_run: bool,
    /// Delete the originals for good after a successful remux (no .bak copy)
    #[arg(long)]
    no_backup: bool,
    /// Apply without asking for confirmation
    #[arg(long)]
    yes: bool,
    #[arg(long)]
    no_recursive: bool,
    /// Lossless remuxes in parallel (1..=4)
    #[arg(long, default_value_t = 2)]
    jobs: usize,
    /// Jellyfin base URL, to refresh the library after the batch
    #[arg(long)]
    jellyfin_url: Option<String>,
    /// Jellyfin API key for that refresh
    #[arg(long)]
    jellyfin_key: Option<String>,
    /// Jellyfin library or item ID to refresh
    #[arg(long)]
    jellyfin_library: Option<String>,
    /// Refresh Jellyfin after the batch with the saved settings
    #[arg(long)]
    jellyfin: bool,
}

#[derive(Args)]
struct UndoArgs {
    /// Folder, video file or .bak file
    path: PathBuf,
    /// List what would be restored without touching any file
    #[arg(long)]
    dry_run: bool,
    /// Restore without asking for confirmation
    #[arg(long)]
    yes: bool,
    #[arg(long)]
    no_recursive: bool,
}

#[derive(Args)]
struct BackupsArgs {
    /// Folder, video file or .bak file
    path: PathBuf,
    /// Delete the listed backups for good to free their space
    #[arg(long)]
    prune: bool,
    /// With --prune, list what would be deleted without touching any file
    #[arg(long)]
    dry_run: bool,
    /// Delete without asking for confirmation
    #[arg(long)]
    yes: bool,
    #[arg(long)]
    no_recursive: bool,
}

#[derive(Args)]
struct SyncArgs {
    video: PathBuf,
    /// External subtitle (optional with --internal-sub)
    subtitle: Option<PathBuf>,
    /// Manual offset in milliseconds (for example +250 or -500)
    #[arg(long, allow_hyphen_values = true)]
    offset_ms: Option<i64>,
    /// Output .srt/.ass/.ssa/.vtt (defaults to safely replacing the input subtitle)
    #[arg(long)]
    out: Option<PathBuf>,
    /// Let --out replace a file that already exists
    #[arg(long)]
    overwrite: bool,
    /// Zero-based audio stream used for automatic alignment
    #[arg(long, default_value_t = 0)]
    audio_stream: u32,
    /// Find the offset automatically with alass or audio energy
    #[arg(long)]
    auto: bool,
    /// Show the offset and nearby lines without touching any file
    #[arg(long)]
    dry_run: bool,
    /// Widest offset to search for, in ms
    #[arg(long, default_value_t = 15000)]
    max_search_ms: i64,
    /// Zero-based internal subtitle to shift inside the video, losslessly. It takes
    /// neither an external subtitle nor --out
    #[arg(long)]
    internal_sub: Option<u32>,
}

#[derive(Subcommand)]
enum Commands {
    /// Scan a folder or a video in parallel, reading headers only
    Scan(ScanArgs),
    /// Tell which files a device can play directly, and why the others cannot
    Check(CheckArgs),
    /// Clean tracks and subtitles in batch without re-encoding, from options or a rule file
    Apply(Box<ApplyArgs>),
    /// Turn the verdict into a lossless plan that fixes what it can
    Fix(Box<FixArgs>),
    /// Put back the originals from the .bak copies of earlier batches
    Undo(UndoArgs),
    /// List the .bak copies muxdesk keeps and free their space
    Backups(BackupsArgs),
    /// Shift an external (.srt/.ass/.ssa) or internal subtitle by hand or automatically
    Sync(SyncArgs),
    /// Export a clip with a preset
    Clip {
        video: PathBuf,
        /// Start time (HH:MM:SS.mmm, MM:SS, seconds or 1500ms)
        #[arg(long)]
        start: String,
        /// End time
        #[arg(long)]
        end: String,
        /// Export preset
        #[arg(long, value_enum)]
        preset: ClipPresetArg,
        /// Output file
        #[arg(long)]
        out: PathBuf,
        /// Zero-based audio track to include
        #[arg(long)]
        audio_stream: Option<u32>,
        /// Do not use hardware encoding (VAAPI) even when available
        #[arg(long)]
        no_hw: bool,
    },
    /// Jellyfin: save the connection, test it, refresh the library
    Jellyfin {
        #[command(subcommand)]
        action: JellyfinAction,
    },
    /// Measure scan speed without and with the cache
    Bench { dir: PathBuf },
    /// Show which external tools are installed
    Tools,
    /// List the built-in device profiles
    Profiles,
    /// Serve muxdesk to AI agents over stdio with the Model Context Protocol
    ///
    /// Set MUXDESK_ALLOWED_ROOTS to one or more folders, separated like in PATH, to
    /// refuse every path outside them.
    Mcp,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Some(lang) = cli.lang {
        i18n::set_lang(lang);
    }
    let json = cli.json;
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            if json {
                eprintln!("{}", json!({"ok": false, "error": err}));
            } else {
                eprintln!("error: {err}");
            }
            ExitCode::FAILURE
        }
    }
}

/// Print a result on stdout. A reader that closes early, like `head`, is not an error.
fn print_json(value: &Value) -> Result<(), String> {
    print_text(serde_json::to_string_pretty(value))
}

fn print_text(text: serde_json::Result<String>) -> Result<(), String> {
    let text = text.map_err(|e| e.to_string())?;
    match writeln!(std::io::stdout().lock(), "{text}") {
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// Files that could not be read go to stderr, so stdout keeps only the results.
fn warn_unreadable(errors: &[(PathBuf, String)], json: bool) {
    for (path, err) in errors {
        if json {
            eprintln!(
                "{}",
                json!({"warning": err, "path": path.display().to_string()})
            );
        } else {
            eprintln!(
                "{}",
                tr!(
                    "  [aviso] {}: {err}",
                    "  [warning] {}: {err}",
                    path.display()
                )
            );
        }
    }
}

fn run(cli: Cli) -> Result<(), String> {
    let json = cli.json;
    match cli.command {
        Commands::Scan(args) => run_scan(args, json),
        Commands::Check(args) => run_check(args, json),
        Commands::Apply(args) => run_apply(*args, json),
        Commands::Fix(args) => run_fix(*args, json),
        Commands::Undo(args) => run_undo(args, json),
        Commands::Backups(args) => run_backups(args, json),
        Commands::Sync(args) => run_sync(args, json),
        Commands::Mcp => mcp::serve(),
        Commands::Tools if json => print_json(&ops::tools_json()?),
        Commands::Profiles if json => print_json(&json!(builtin_profiles())),
        Commands::Tools => {
            let tools = ToolAvailability::detect();
            for info in [&tools.ffmpeg, &tools.ffprobe, &tools.mkvmerge, &tools.alass] {
                let badge = if info.available { "✓" } else { "✗" };
                let path = info
                    .path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| ts!("no instalado", "not installed").to_string());
                let ver = info.version.as_deref().unwrap_or("-");
                println!("{badge} {:<10} | {path}\n    {ver}", info.name);
            }
            Ok(())
        }
        Commands::Profiles => {
            for p in builtin_profiles() {
                println!(
                    "{}",
                    tr!(
                        "{:<15} | {}\n    {}\n    Contenedores: {} | Vídeo: {} (<= {}b, HDR={}) | Audio: {} (<= {}ch)",
                        "{:<15} | {}\n    {}\n    Containers: {} | Video: {} (<= {}b, HDR={}) | Audio: {} (<= {}ch)",
                        p.id,
                        p.name,
                        p.description,
                        p.containers.join(","),
                        p.video_codecs.join(","),
                        p.max_video_bit_depth,
                        p.allow_hdr,
                        p.audio_codecs.join(","),
                        p.max_audio_channels
                    )
                );
            }
            Ok(())
        }
        Commands::Clip {
            video,
            start,
            end,
            preset,
            out,
            audio_stream,
            no_hw,
        } => {
            let start_ms = parse_timecode(&start)?;
            let end_ms = parse_timecode(&end)?;
            let clip_preset = preset.to_preset();
            let req = ClipRequest {
                source_path: video,
                output_path: out,
                start_ms,
                end_ms,
                preset: clip_preset,
                audio_stream_index: audio_stream,
                subtitle_stream_index: None,
                use_hw_if_available: !no_hw,
            };
            let tools = ToolAvailability::detect_fast();
            let progress = |fraction: f32, status: &str| {
                let mut stderr = std::io::stderr().lock();
                let _ = write!(stderr, "\r  {status} ({:.0}%)", fraction * 100.0);
                let _ = stderr.flush();
            };
            if json {
                let outcome = ops::clip_result(export_clip(&req, &tools, None, None))?;
                return print_json(&ops::clip_json(&outcome));
            }
            let outcome = export_clip(&req, &tools, None, Some(&progress));
            eprintln!();
            let outcome = ops::clip_result(outcome)?;
            let size_mb = outcome.size_bytes as f64 / (1024.0 * 1024.0);
            println!(
                "{}",
                tr!(
                    "✓ Clip exportado con preset {}",
                    "✓ Clip exported with preset {}",
                    outcome.preset.label()
                )
            );
            println!(
                "{}",
                tr!(
                    "  Salida: {}",
                    "  Output: {}",
                    outcome.output_path.display()
                )
            );
            println!(
                "{}",
                tr!(
                    "  Tamaño final: {:.2} MB ({})",
                    "  Final size: {:.2} MB ({})",
                    size_mb,
                    format_bytes(outcome.size_bytes)
                )
            );
            println!(
                "{}",
                tr!(
                    "  Duración: {}",
                    "  Length: {}",
                    format_duration(Some(outcome.duration_ms))
                )
            );
            println!(
                "{}",
                tr!("  Comando: {}", "  Command: {}", outcome.command_preview)
            );
            Ok(())
        }
        Commands::Jellyfin { action } => {
            let mut cfg = load_jellyfin_config();
            let msg = match action {
                JellyfinAction::Status => {
                    let status = jellyfin_status(&cfg);
                    if json {
                        return print_text(serde_json::to_string_pretty(&status));
                    }
                    let yes_no = |value| if value { ts!("sí", "yes") } else { "no" };
                    let or_dash = |text: Option<String>| text.unwrap_or_else(|| "-".to_string());
                    let url = Some(status.base_url).filter(|url| !url.is_empty());
                    let config = status.config_path.map(|p| p.display().to_string());
                    for (name, value) in [
                        ("URL:", or_dash(url)),
                        (
                            ts!("Activo:", "Enabled:"),
                            yes_no(status.enabled).to_string(),
                        ),
                        ("API key:", yes_no(status.has_api_key).to_string()),
                        (ts!("Biblioteca:", "Library:"), or_dash(status.library_id)),
                        (ts!("Ajustes:", "Settings:"), or_dash(config)),
                    ] {
                        println!("{name:<12} {value}");
                    }
                    return Ok(());
                }
                JellyfinAction::Login { url } => {
                    cfg.base_url = url;
                    cfg.api_key = read_api_key()?;
                    cfg.enabled = true;
                    if cfg.api_key.is_empty() {
                        return Err(ts!("falta la API key", "the API key is missing").to_string());
                    }
                    let msg = test_connection(&cfg)?;
                    save_jellyfin_config(&cfg)?;
                    msg
                }
                JellyfinAction::Test { url, key } => {
                    test_connection(&with_overrides(cfg, url, key, None))?
                }
                JellyfinAction::Refresh { url, key, library } => {
                    trigger_library_refresh(&with_overrides(cfg, url, key, library))?
                }
                JellyfinAction::Sessions {
                    url,
                    key,
                    profile,
                    map,
                } => {
                    let mappings = map
                        .iter()
                        .map(|spec| parse_path_mapping(spec))
                        .collect::<Result<Vec<PathMapping>, String>>()?;
                    let report = ops::jellyfin_sessions(
                        &with_overrides(cfg, url, key, None),
                        &profile,
                        &mappings,
                    )?;
                    if json {
                        return print_json(&report.json());
                    }
                    if report.sessions.is_empty() {
                        println!(
                            "{}",
                            ts!(
                                "No hay sesiones activas en Jellyfin.",
                                "No active Jellyfin sessions."
                            )
                        );
                        return Ok(());
                    }
                    print_sessions(&report);
                    return Ok(());
                }
            };
            if json {
                return print_json(&json!({"ok": true, "message": msg}));
            }
            println!("✓ {msg}");
            Ok(())
        }
        Commands::Bench { dir } => {
            ensure_directory(&dir)?;
            let allow_ffprobe = muxdesk_core::tools::find_in_path("ffprobe").is_some();

            let cold_opts = ScanOptions {
                recursive: true,
                use_cache: false,
                allow_ffprobe_fallback: allow_ffprobe,
                max_threads: None,
            };
            let cold = scan_directory(&dir, &cold_opts, None, None, None);

            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let bench_dir =
                std::env::temp_dir().join(format!("muxdesk-bench-{}-{stamp}", std::process::id()));
            std::fs::create_dir_all(&bench_dir).map_err(|e| {
                tr!(
                    "no se pudo crear directorio temporal: {e}",
                    "could not create temporary directory: {e}"
                )
            })?;
            let db_path = bench_dir.join("bench.cache");
            let cache = match MetadataCache::open(&db_path) {
                Ok(cache) => cache,
                Err(err) => {
                    let _ = std::fs::remove_dir_all(&bench_dir);
                    return Err(err);
                }
            };

            let warm_opts = ScanOptions {
                recursive: true,
                use_cache: true,
                allow_ffprobe_fallback: allow_ffprobe,
                max_threads: None,
            };
            // Populate the cache first, then measure the warm cached scan.
            let _ = scan_directory(&dir, &warm_opts, Some(&cache), None, None);
            let warm = scan_directory(&dir, &warm_opts, Some(&cache), None, None);
            drop(cache);
            let _ = std::fs::remove_dir_all(&bench_dir);

            let cold_rate = cold.files.len() as f64 / (cold.elapsed_ms.max(1) as f64 / 1000.0);
            let warm_rate = warm.files.len() as f64 / (warm.elapsed_ms.max(1) as f64 / 1000.0);
            if json {
                return print_json(&json!({
                    "path": dir.display().to_string(),
                    "cold": {
                        "elapsed_ms": cold.elapsed_ms as u64,
                        "files": cold.files.len(),
                        "files_per_sec": cold_rate,
                    },
                    "warm": {
                        "elapsed_ms": warm.elapsed_ms as u64,
                        "files": warm.files.len(),
                        "files_per_sec": warm_rate,
                        "cache_hits": warm.cache_hits,
                    },
                }));
            }
            println!(
                "{}",
                tr!(
                    "Benchmark de escaneo sobre {}",
                    "Scan benchmark on {}",
                    dir.display()
                )
            );
            println!(
                "{}",
                tr!(
                    "  Frío  (sin caché): {} ms — {} archivos, {:.1} archivos/s",
                    "  Cold (no cache): {} ms — {} files, {:.1} files/s",
                    cold.elapsed_ms,
                    cold.files.len(),
                    cold_rate
                )
            );
            println!(
                "{}",
                tr!(
                    "  Caliente (caché): {} ms — {} archivos ({} hits), {:.1} archivos/s",
                    "  Warm (cache): {} ms — {} files ({} hits), {:.1} files/s",
                    warm.elapsed_ms,
                    warm.files.len(),
                    warm.cache_hits,
                    warm_rate
                )
            );
            Ok(())
        }
    }
}

fn run_scan(args: ScanArgs, json: bool) -> Result<(), String> {
    ops::ensure_path_exists(&args.path)?;
    let cache = if args.no_cache {
        None
    } else {
        MetadataCache::open_default().ok()
    };
    let mut res = ops::scan(
        &args.path,
        !args.no_recursive,
        !args.no_cache,
        args.threads,
        cache.as_ref(),
    )?;
    let total = res.files.len();
    res.files.truncate(args.limit.unwrap_or(usize::MAX));
    if json {
        warn_unreadable(&res.errors, true);
        return print_text(serde_json::to_string_pretty(&ops::printable(res.files)));
    }

    let files_per_sec = total as f64 / (res.elapsed_ms.max(1) as f64 / 1000.0);
    let mut stdout = BufWriter::with_capacity(64 * 1024, std::io::stdout().lock());
    let _ = writeln!(
        stdout,
        "{}",
        tr!(
            "Escaneados {} archivos en {} ms ({} desde caché, {:.1} archivos/s):",
            "Scanned {} files in {} ms ({} from cache, {:.1} files/s):",
            total,
            res.elapsed_ms,
            res.cache_hits,
            files_per_sec
        )
    );
    let _ = writeln!(
        stdout,
        "{}",
        tr!(
            "{:<38} {:>8} {:>9}  {:<18} {:<16} Subtítulos",
            "{:<38} {:>8} {:>9}  {:<18} {:<16} Subtitles",
            ts!("Archivo", "File"),
            ts!("Duración", "Length"),
            ts!("Tamaño", "Size"),
            ts!("Vídeo", "Video"),
            ts!("Audios", "Audio")
        )
    );
    let _ = writeln!(stdout, "{}", "-".repeat(108));
    for f in &res.files {
        let _ = writeln!(
            stdout,
            "{:<38} {:>8} {:>9}  {:<18} {:<16} {}",
            truncate(&f.file_name, 38),
            format_duration(f.duration_ms),
            format_bytes(f.size_bytes),
            truncate(&f.primary_video_summary(), 18),
            truncate(&f.audio_summary(), 16),
            f.subtitle_summary()
        );
    }
    if let Some(note) = hidden_note(total - res.files.len()) {
        let _ = writeln!(stdout, "{note}");
    }
    let _ = stdout.flush();
    warn_unreadable(&res.errors, false);
    Ok(())
}

/// A list cut by `--limit` says so instead of passing for the whole library.
fn hidden_note(hidden: usize) -> Option<String> {
    (hidden > 0).then(|| {
        tr!(
            "… y {hidden} archivo(s) más (--limit)",
            "… and {hidden} more file(s) (--limit)"
        )
    })
}

fn run_check(args: CheckArgs, json: bool) -> Result<(), String> {
    let check = ops::check(&args.path, &args.profile, !args.no_recursive)?;
    let counts = check.counts;
    let mut rows = if args.summary {
        Vec::new()
    } else {
        check.matching(&args.only)
    };
    let matching = rows.len();
    rows.truncate(args.limit.unwrap_or(usize::MAX));

    if json && args.summary {
        print_json(&check.summary_json())?;
    } else if json {
        warn_unreadable(&check.scan.errors, true);
        print_json(&rows.iter().map(ops::report_json).collect())?;
    } else {
        println!(
            "{}",
            tr!(
                "DirectPlay X-Ray — Perfil: {} ({} archivos, {} ms)",
                "DirectPlay X-Ray — Profile: {} ({} files, {} ms)",
                check.profile.name,
                counts.total,
                check.scan.elapsed_ms
            )
        );
        for (f, report) in &rows {
            println!(
                "{} {:<14} | {} ({})",
                report.status.emoji(),
                report.status.label(),
                f.file_name,
                f.primary_video_summary()
            );
            for reason in &report.reasons {
                println!("    {} {}", reason.severity.emoji(), reason.message);
            }
        }
        if let Some(note) = hidden_note(matching - rows.len()) {
            println!("{note}");
        }
        println!(
            "{}",
            tr!(
                "\nResumen: 🟢 DirectPlay={}  🟡 Remux/Audio={}  ⚪ Sin verificar={}  🔴 Transcode={}",
                "\nSummary: 🟢 DirectPlay={}  🟡 Remux/Audio={}  ⚪ Unverified={}  🔴 Transcode={}",
                counts.direct_play,
                counts.direct_stream,
                counts.unknown,
                counts.transcode
            )
        );
        warn_unreadable(&check.scan.errors, false);
    }

    if args.fail_on_transcode && counts.transcode > 0 {
        return Err(tr!(
            "{} archivo(s) necesitan recodificarse",
            "{} file(s) need transcoding",
            counts.transcode
        ));
    }
    Ok(())
}

/// Read the key from stdin, without showing it when somebody types it.
fn read_api_key() -> Result<String, String> {
    let _hidden = std::io::stdin().is_terminal().then(|| {
        let hidden = HiddenInput::start();
        eprint!("API key: ");
        hidden
    });
    let mut key = String::new();
    std::io::stdin()
        .read_line(&mut key)
        .map_err(|e| e.to_string())?;
    Ok(key.trim().to_string())
}

/// Turns the terminal echo off until dropped. Without `stty`, typing stays visible.
struct HiddenInput {
    active: bool,
}

impl HiddenInput {
    fn start() -> Self {
        Self {
            active: stty("-echo"),
        }
    }
}

impl Drop for HiddenInput {
    fn drop(&mut self) {
        if self.active {
            stty("echo");
            // The Enter that ended the key was not shown either.
            let _ = writeln!(std::io::stderr());
        }
    }
}

/// Change a setting of the terminal on stdin and tell whether it worked.
#[cfg(unix)]
fn stty(setting: &str) -> bool {
    use std::process::{Command, Stdio};
    Command::new("stty")
        .arg(setting)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(not(unix))]
fn stty(_setting: &str) -> bool {
    false
}

/// The saved connection with what the command line changes. The saved key goes only to
/// the saved server; another one needs its own.
fn with_overrides(
    mut cfg: JellyfinConfig,
    url: Option<String>,
    key: Option<String>,
    library: Option<String>,
) -> JellyfinConfig {
    if let Some(url) = url {
        ops::use_server(&mut cfg, url);
    }
    if let Some(key) = key {
        cfg.api_key = key;
    }
    if library.is_some() {
        cfg.library_id = library;
    }
    cfg.enabled = true;
    cfg
}

fn run_apply(args: ApplyArgs, json: bool) -> Result<(), String> {
    ops::ensure_path_exists(&args.path)?;
    let mut rule = args.edits.into_rule(args.rule.as_deref())?;
    if let Some(target) = args.add_audio {
        rule.add_compatible_audio = Some(target);
    }
    if args.no_backup {
        rule.keep_backup = false;
    }
    let batch = ops::plan_batch(&args.path, !args.no_recursive, rule)?;
    let changed = batch.changed();
    if !json {
        print_plans(&batch, changed.len(), args.dry_run);
    }

    if args.dry_run {
        if json {
            return print_json(&json!({
                "dry_run": true,
                "rule": batch.rule,
                "total_files": batch.plans.len(),
                "changed_files": changed.len(),
                "errors": ops::errors_json(&batch.errors),
                "plans": ops::printable(batch.plans),
            }));
        }
        println!(
            "{}",
            tr!(
                "\nDRY-RUN completado. Ejecuta sin --dry-run para aplicar cambios lossless.",
                "\nDRY-RUN finished. Run without --dry-run to apply the lossless changes."
            )
        );
        return Ok(());
    }

    if changed.is_empty() && !json {
        println!(
            "{}",
            tr!("\nNo hay cambios que aplicar.", "\nNo changes to apply.")
        );
        return Ok(());
    }
    if !confirm_changes(&changed, args.yes, args.jobs, json)? {
        return Ok(());
    }

    let outcomes = batch.run(&changed, args.jobs);
    let jellyfin = batch_jellyfin(
        args.jellyfin,
        args.jellyfin_url,
        args.jellyfin_key,
        args.jellyfin_library,
    );
    let (succeeded, failed, refresh) = report_batch(&changed, &outcomes, json, jellyfin);
    if json {
        print_json(&json!({
            "dry_run": false,
            "rule": batch.rule,
            "total_files": batch.plans.len(),
            "changed_files": changed.len(),
            "succeeded": succeeded,
            "failed": failed,
            "errors": ops::errors_json(&batch.errors),
            "outcomes": ops::printable(outcomes),
            "jellyfin": refresh.json(),
        }))?;
    } else {
        print_refresh(&refresh);
    }

    if failed > 0 {
        return Err(tr!(
            "{failed} archivo(s) fallaron durante el remux",
            "{failed} file(s) failed during the remux"
        ));
    }
    Ok(())
}

fn run_fix(args: FixArgs, json: bool) -> Result<(), String> {
    ops::ensure_path_exists(&args.path)?;
    let options = FixOptions {
        audio_target: args.audio,
        drop_image_subtitles: args.drop_image_subs,
    };
    let batch = ops::plan_fix_batch(
        &args.path,
        !args.no_recursive,
        &args.profile,
        &options,
        !args.no_backup,
    )?;
    let changed = batch.changed();
    if !json {
        print_fix_proposals(&batch, args.dry_run);
    }

    if args.dry_run {
        if json {
            let files = ops::fix_items_json(&batch.items);
            return print_json(&json!({
                "dry_run": true,
                "profile": {"id": batch.profile.id, "name": batch.profile.name},
                "total_files": batch.items.len(),
                "changed_files": changed.len(),
                "errors": ops::errors_json(&batch.errors),
                "files": files,
            }));
        }
        println!(
            "{}",
            tr!(
                "\nDRY-RUN completado. Ejecuta sin --dry-run para aplicar los cambios lossless.",
                "\nDRY-RUN finished. Run without --dry-run to apply the lossless changes."
            )
        );
        return Ok(());
    }

    if changed.is_empty() && !json {
        println!(
            "{}",
            tr!("\nNo hay cambios que aplicar.", "\nNo changes to apply.")
        );
        return Ok(());
    }
    if !confirm_changes(&changed, args.yes, args.jobs, json)? {
        return Ok(());
    }

    let outcomes = batch.run(&changed, args.jobs);
    let jellyfin = batch_jellyfin(
        args.jellyfin,
        args.jellyfin_url,
        args.jellyfin_key,
        args.jellyfin_library,
    );
    let (succeeded, failed, refresh) = report_batch(&changed, &outcomes, json, jellyfin);
    if json {
        let files = ops::fix_items_json(&batch.items);
        print_json(&json!({
            "dry_run": false,
            "profile": {"id": batch.profile.id, "name": batch.profile.name},
            "total_files": batch.items.len(),
            "changed_files": changed.len(),
            "succeeded": succeeded,
            "failed": failed,
            "errors": ops::errors_json(&batch.errors),
            "files": files,
            "outcomes": ops::printable(outcomes),
            "jellyfin": refresh.json(),
        }))?;
    } else {
        print_refresh(&refresh);
    }

    if failed > 0 {
        return Err(tr!(
            "{failed} archivo(s) fallaron durante el remux",
            "{failed} file(s) failed during the remux"
        ));
    }
    Ok(())
}

fn confirm_changes(
    changed: &[FilePlan],
    yes: bool,
    jobs: usize,
    json: bool,
) -> Result<bool, String> {
    if changed.is_empty() {
        return Ok(true);
    }
    let question = tr!(
        "¿Aplicar cambios a {} archivo(s)?",
        "Apply changes to {} file(s)?",
        changed.len()
    );
    if !yes && !confirm(&question, json)? {
        return Ok(false);
    }
    if !json {
        println!(
            "{}",
            tr!(
                "Ejecutando {} archivo(s) con {} job(s)...",
                "Processing {} file(s) with {} job(s)...",
                changed.len(),
                jobs.clamp(1, 4)
            )
        );
    }
    Ok(true)
}

fn batch_jellyfin(
    use_saved: bool,
    url: Option<String>,
    key: Option<String>,
    library: Option<String>,
) -> Option<JellyfinConfig> {
    let requested = use_saved || url.is_some() || key.is_some() || library.is_some();
    requested.then(|| {
        let saved = if use_saved {
            load_jellyfin_config()
        } else {
            JellyfinConfig::default()
        };
        with_overrides(saved, url, key, library)
    })
}

fn report_batch(
    changed: &[FilePlan],
    outcomes: &[RemuxOutcome],
    json: bool,
    jellyfin: Option<JellyfinConfig>,
) -> (usize, usize, Refresh) {
    let succeeded = outcomes.iter().filter(|o| o.succeeded).count();
    let failed = outcomes.len() - succeeded;
    if !json {
        print_outcomes(changed, outcomes);
        println!(
            "{}",
            tr!(
                "\nResultado: {succeeded} aplicados correctamente, {failed} con error.",
                "\nResult: {succeeded} applied, {failed} failed."
            )
        );
    }
    let refresh = Refresh::after_batch(jellyfin, succeeded);
    (succeeded, failed, refresh)
}

fn print_refresh(refresh: &Refresh) {
    match refresh {
        Refresh::NotRequested => {}
        Refresh::Skipped => println!("Jellyfin: {}", Refresh::skipped_text()),
        Refresh::Sent(Ok(msg)) => println!("Jellyfin: {msg}"),
        Refresh::Sent(Err(e)) => eprintln!(
            "{}",
            tr!(
                "[aviso] No se pudo refrescar la biblioteca de Jellyfin: {e}",
                "[warning] Could not refresh the Jellyfin library: {e}"
            )
        ),
    }
}

fn print_fix_proposals(batch: &ops::FixBatch, dry_run: bool) {
    let planned = batch
        .items
        .iter()
        .filter(|item| item.proposal.plan.is_some())
        .count();
    println!(
        "{}",
        tr!(
            "Perfil: {} — {} archivo(s), {} con plan{}",
            "Profile: {} — {} file(s), {} with a plan{}",
            batch.profile.name,
            batch.items.len(),
            planned,
            if dry_run { " [DRY-RUN]" } else { "" }
        )
    );
    for item in &batch.items {
        let proposal = &item.proposal;
        println!("\n• {}", item.file_name);
        println!(
            "  {}: {} {}",
            ts!("Antes", "Before"),
            proposal.before.status.emoji(),
            proposal.before.status.label()
        );
        for reason in &proposal.before.reasons {
            println!("      {} {}", reason.severity.emoji(), reason.message);
        }
        if proposal.steps.is_empty() {
            println!("  {}", ts!("Sin cambios posibles.", "No possible changes."));
        } else {
            println!("  {}:", ts!("Cambios", "Changes"));
            for step in &proposal.steps {
                println!("    + {}", step.text);
            }
        }
        println!(
            "  {}: {} {}",
            ts!("Después (previsto)", "After (predicted)"),
            proposal.after.status.emoji(),
            proposal.after.status.label()
        );
        for reason in &proposal.after.reasons {
            println!("      {} {}", reason.severity.emoji(), reason.message);
        }
        if !proposal.limits.is_empty() {
            println!("  {}:", ts!("Límites", "Limits"));
            for limit in &proposal.limits {
                let option = limit
                    .needs_option
                    .as_deref()
                    .map(|name| format!(" ({}{})", ts!("opción: ", "option: "), option_flag(name)))
                    .unwrap_or_default();
                println!("    ! {}{option}", limit.text);
            }
        }
        if let Some(plan) = &proposal.plan
            && plan.target_container.is_some()
        {
            println!(
                "  {}: {}",
                ts!("Salida", "Output"),
                plan.output_path().display()
            );
        }
    }
    warn_unreadable(&batch.errors, false);
    let with_plan = batch
        .items
        .iter()
        .filter(|item| item.proposal.plan.is_some())
        .count();
    let before = CompatCounts::tally(batch.items.iter().map(|item| &item.proposal.before));
    let after = CompatCounts::tally(batch.items.iter().map(|item| &item.proposal.after));
    println!(
        "{}",
        tr!(
            "\nResumen: {} archivo(s), {with_plan} con plan. Antes: 🟢 {} 🟡 {} ⚪ {} 🔴 {}. Después (previsto): 🟢 {} 🟡 {} ⚪ {} 🔴 {}.",
            "\nSummary: {} file(s), {with_plan} with a plan. Before: 🟢 {} 🟡 {} ⚪ {} 🔴 {}. After (predicted): 🟢 {} 🟡 {} ⚪ {} 🔴 {}.",
            batch.items.len(),
            before.direct_play,
            before.direct_stream,
            before.unknown,
            before.transcode,
            after.direct_play,
            after.direct_stream,
            after.unknown,
            after.transcode
        )
    );
}

fn option_flag(name: &str) -> String {
    match name {
        "drop_image_subtitles" => "--drop-image-subs".to_string(),
        other => format!("--{}", other.replace('_', "-")),
    }
}

fn print_plans(batch: &ops::Batch, changed: usize, dry_run: bool) {
    println!(
        "{}",
        tr!(
            "Regla: {} — {} de {} archivos con cambios{}",
            "Rule: {} — {} of {} files with changes{}",
            batch.rule.name,
            changed,
            batch.plans.len(),
            if dry_run { " [DRY-RUN]" } else { "" }
        )
    );
    for plan in &batch.plans {
        println!("\n• {}", plan.file_name);
        for diff in &plan.diff_lines {
            let prefix = match diff.kind {
                DiffKind::Add => "  +",
                DiffKind::Remove => "  -",
                DiffKind::Modify => "  ~",
                DiffKind::Reorder => "  ⇄",
                DiffKind::Warning => "  !",
                DiffKind::Keep => "  =",
            };
            println!("{prefix} {}", diff.text);
        }
    }
    warn_unreadable(&batch.errors, false);
}

fn print_outcomes(changed: &[FilePlan], outcomes: &[muxdesk_core::RemuxOutcome]) {
    for (plan, outcome) in changed.iter().zip(outcomes) {
        if outcome.succeeded {
            let bak_note = outcome
                .backup_path
                .as_ref()
                .map(|b| format!(" (backup: {})", b.display()))
                .unwrap_or_default();
            println!(
                "✓ {} [{}]{bak_note}",
                plan.file_name,
                outcome.engine.as_str()
            );
        } else {
            eprintln!(
                "✗ {}: {}",
                plan.file_name,
                outcome
                    .error
                    .as_deref()
                    .unwrap_or(ts!("error desconocido", "unknown error"))
            );
        }
    }
}

fn print_sessions(report: &ops::SessionsReport) {
    println!(
        "{}",
        tr!(
            "Sesiones activas en Jellyfin: {}",
            "Active Jellyfin sessions: {}",
            report.sessions.len()
        )
    );
    for item in &report.sessions {
        let session = &item.session;
        println!(
            "\n• {} — {} ({})",
            session.item_name, session.client, session.device_name
        );
        if let Some(series) = &session.series_name {
            println!("  {}: {series}", ts!("Serie", "Series"));
        }
        println!(
            "  {}: {}",
            ts!("Método de reproducción", "Play method"),
            session.play_method
        );
        if let Some(path) = &session.server_path {
            println!("  {}: {path}", ts!("Ruta en servidor", "Server path"));
        }
        let mut target = Vec::new();
        if let Some(container) = &session.target_container {
            target.push(tr!("contenedor={container}", "container={container}"));
        }
        if let Some(video) = &session.target_video_codec {
            target.push(tr!("vídeo={video}", "video={video}"));
        }
        if let Some(audio) = &session.target_audio_codec {
            target.push(tr!("audio={audio}", "audio={audio}"));
        }
        if let Some(bitrate) = session.target_bitrate {
            target.push(format!("{bitrate} bps"));
        }
        if !target.is_empty() {
            println!("  {}: {}", ts!("Destino", "Target"), target.join(", "));
        }
        if !session.transcode_reasons.is_empty() {
            println!(
                "  {}:",
                ts!("Motivos de Jellyfin", "Jellyfin transcode reasons")
            );
            for reason in &session.transcode_reasons {
                let explanation = reason.explanation();
                if explanation == reason.name {
                    println!("    - {}", reason.name);
                } else {
                    println!("    - {}: {explanation}", reason.name);
                }
            }
        }
        match &item.local {
            LocalCheck::Inspected { path, report } => {
                println!(
                    "  muxdesk [{}]: {} {}",
                    report.profile_name,
                    report.status.emoji(),
                    report.status.label()
                );
                println!("    {}", path.display());
                for reason in &report.reasons {
                    println!("    {} {}", reason.severity.emoji(), reason.message);
                }
            }
            LocalCheck::Missing { path } => {
                println!(
                    "  muxdesk: {}",
                    tr!(
                        "no se encontró el archivo local {}; usa --map RUTA_SERVIDOR=RUTA_LOCAL si Jellyfin está en Docker.",
                        "local file not found: {}; use --map SERVER_PATH=LOCAL_PATH if Jellyfin runs in Docker.",
                        path.display()
                    )
                );
            }
            LocalCheck::NoPath => {
                println!(
                    "  muxdesk: {}",
                    ts!(
                        "la sesión no indica la ruta del archivo en el servidor.",
                        "the session does not report a server file path."
                    )
                );
            }
            LocalCheck::Error { path, error } => {
                println!(
                    "  muxdesk: {}",
                    tr!(
                        "no se pudo inspeccionar {}: {error}",
                        "could not inspect {}: {error}",
                        path.display()
                    )
                );
            }
        }
    }
}

fn print_backups(backups: &[BackupEntry]) {
    for b in backups {
        println!("  {} ({})", b.backup.display(), format_bytes(b.size_bytes));
    }
    let total = format_bytes(ops::total_bytes(backups));
    println!(
        "{}",
        tr!(
            "{} copia(s), {total}",
            "{} backup(s), {total}",
            backups.len()
        )
    );
}

fn run_undo(args: UndoArgs, json: bool) -> Result<(), String> {
    let backups = find_backups(&args.path, !args.no_recursive);
    // An old name may be gone after a move to MP4; its backup still identifies it.
    if backups.is_empty() && !args.path.exists() {
        ops::ensure_path_exists(&args.path)?;
    }
    if !json {
        if backups.is_empty() {
            println!(
                "{}",
                ts!(
                    "No hay copias de muxdesk que restaurar.",
                    "No muxdesk backups to restore."
                )
            );
            return Ok(());
        }
        print_backups(&backups);
    }
    if args.dry_run {
        return if json {
            print_json(&ops::undo_json(&backups, None))
        } else {
            Ok(())
        };
    }
    let question = ts!(
        "¿Restaurar los originales? La versión limpia se pierde.",
        "Restore the originals? The cleaned versions are discarded."
    );
    if !backups.is_empty() && !args.yes && !confirm(question, json)? {
        return Ok(());
    }
    let results = ops::restore_all(&backups);
    let failed = results.iter().filter(|r| r.is_err()).count();
    if json {
        print_json(&ops::undo_json(&backups, Some(&results)))?;
    } else {
        for (b, result) in backups.iter().zip(&results) {
            match result {
                Ok(()) => println!("✓ {}", b.original.display()),
                Err(e) => eprintln!("✗ {}: {e}", b.original.display()),
            }
        }
    }
    if failed > 0 {
        return Err(tr!(
            "{failed} archivo(s) sin restaurar",
            "{failed} file(s) not restored"
        ));
    }
    Ok(())
}

fn run_backups(args: BackupsArgs, json: bool) -> Result<(), String> {
    let backups = find_all_backups(&args.path, !args.no_recursive);
    // An old name may be gone after a move to MP4; its backup still identifies it.
    if backups.is_empty() && !args.path.exists() {
        ops::ensure_path_exists(&args.path)?;
    }
    if !json {
        if backups.is_empty() {
            println!(
                "{}",
                ts!("No hay copias de muxdesk.", "No muxdesk backups.")
            );
            return Ok(());
        }
        print_backups(&backups);
    }
    if !args.prune || args.dry_run {
        return if json {
            print_json(&ops::backups_json(&backups, args.prune, None))
        } else {
            Ok(())
        };
    }
    let question = ts!(
        "¿Borrar estas copias para siempre? Ya no se podrá deshacer.",
        "Delete these backups for good? Undo will no longer be possible."
    );
    if !backups.is_empty() && !args.yes && !confirm(question, json)? {
        return Ok(());
    }
    let results = ops::prune_all(&backups);
    let failed = results.iter().filter(|r| r.is_err()).count();
    if json {
        print_json(&ops::backups_json(&backups, true, Some(&results)))?;
    } else {
        for result in &results {
            if let Err(e) = result {
                eprintln!("✗ {e}");
            }
        }
        let freed = format_bytes(results.iter().flatten().sum());
        println!(
            "{}",
            tr!(
                "✓ {} copia(s) borradas, {freed} liberados",
                "✓ {} backup(s) deleted, {freed} freed",
                results.len() - failed
            )
        );
    }
    if failed > 0 {
        return Err(tr!(
            "{failed} copia(s) sin borrar",
            "{failed} backup(s) not deleted"
        ));
    }
    Ok(())
}

fn run_sync(args: SyncArgs, json: bool) -> Result<(), String> {
    let target = match (args.internal_sub, args.subtitle) {
        (Some(_), Some(_)) => {
            return Err(ts!(
                "indica un subtítulo externo o --internal-sub, no los dos",
                "give an external subtitle or --internal-sub, not both"
            )
            .to_string());
        }
        (Some(_), None) if args.out.is_some() => {
            return Err(ts!(
                "--out solo sirve con un subtítulo externo; el interno se desplaza dentro del vídeo, que conserva una copia .bak",
                "--out only works with an external subtitle; an internal one is shifted inside the video, which keeps a .bak copy"
            )
            .to_string());
        }
        (Some(index), None) => SyncTarget::Internal(index),
        (None, Some(subtitle)) => SyncTarget::External {
            subtitle,
            out: args.out,
            overwrite: args.overwrite,
        },
        (None, None) => {
            return Err(ts!(
                "Debes indicar un subtítulo externo o usar --internal-sub <idx>.",
                "Give an external subtitle or use --internal-sub <idx>."
            )
            .to_string());
        }
    };
    let request = SyncRequest {
        video: args.video,
        target,
        offset_ms: args.offset_ms.filter(|_| !args.auto),
        audio_stream: args.audio_stream,
        max_search_ms: args.max_search_ms,
        dry_run: args.dry_run,
    };
    let report = ops::sync(&request)?;
    if json {
        return print_json(&report.json());
    }

    if let Some(proposal) = &report.proposal {
        println!(
            "{}",
            tr!(
                "Offset detectado: {:+.1} ms | confianza: {:.1}% | método: {}",
                "Detected offset: {:+.1} ms | confidence: {:.1}% | method: {}",
                proposal.offset_ms,
                proposal.confidence * 100.0,
                proposal.method
            )
        );
        println!("  {}", proposal.notes);
    }
    match (&report.result, &request.target) {
        (None, _) => print_sync_preview(&report),
        (Some(result), SyncTarget::Internal(index)) => println!(
            "{}",
            tr!(
                "✓ Subtítulo interno {} → {}\n  {}",
                "✓ Internal subtitle {} → {}\n  {}",
                index,
                result.output_path.display(),
                result.log
            )
        ),
        (Some(result), SyncTarget::External { .. }) => println!(
            "✓ {} → {}\n  {}",
            result.method,
            result.output_path.display(),
            result.log
        ),
    }
    Ok(())
}

fn print_sync_preview(report: &SyncReport) {
    println!(
        "{}",
        tr!(
            "[DRY-RUN] Offset: {:+} ms ({}) — no se modificó ningún archivo.",
            "[DRY-RUN] Offset: {:+} ms ({}) — no file was modified.",
            report.offset_ms,
            report.method
        )
    );
    if report.nearby_cues.is_empty() {
        println!(
            "{}",
            tr!(
                "  (sin líneas de subtítulo cercanas para previsualizar)",
                "  (no nearby subtitle lines to preview)"
            )
        );
        return;
    }
    println!(
        "{}",
        tr!(
            "  Líneas cercanas tras aplicar el offset:",
            "  Nearby lines after applying the offset:"
        )
    );
    for cue in &report.nearby_cues {
        let text = cue.text.replace('\n', " / ");
        println!(
            "    {} --> {}  {}",
            format_timecode(cue.start_ms.max(0) as u64),
            format_timecode(cue.end_ms.max(0) as u64),
            text
        );
    }
}

/// Ask on the terminal. Scripts have to pass `--yes` instead.
fn confirm(question: &str, json: bool) -> Result<bool, String> {
    if !std::io::stdin().is_terminal() {
        return Err(ts!(
            "se requiere confirmación (terminal no interactiva); vuelve a ejecutar con --yes para no preguntar.",
            "confirmation is required (non-interactive terminal); run again with --yes to skip the question."
        )
        .to_string());
    }
    if json {
        // stdout carries the JSON, most likely into another program.
        eprint!("\n{question} [y/N] ");
    } else {
        print!("\n{question} [y/N] ");
        let _ = std::io::stdout().flush();
    }
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer).map_err(|e| {
        tr!(
            "no se pudo leer la confirmación: {e}",
            "could not read the confirmation: {e}"
        )
    })?;
    let accepted = matches!(
        answer.trim().to_lowercase().as_str(),
        "y" | "yes" | "s" | "si" | "sí"
    );
    if !accepted {
        let cancelled = ts!(
            "Cancelado; no se modificó ningún archivo.",
            "Cancelled; no file was modified."
        );
        if json {
            return Err(cancelled.to_string());
        }
        println!("{cancelled}");
    }
    Ok(accepted)
}

fn ensure_directory(dir: &Path) -> Result<(), String> {
    if !dir.exists() {
        return Err(tr!(
            "el directorio no existe: {}",
            "directory does not exist: {}",
            dir.display()
        ));
    }
    if !dir.is_dir() {
        return Err(tr!(
            "la ruta no es un directorio: {}",
            "path is not a directory: {}",
            dir.display()
        ));
    }
    Ok(())
}

fn truncate(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}
