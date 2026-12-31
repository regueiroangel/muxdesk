use clap::{Args, Parser, Subcommand, ValueEnum};
use muxdesk_core::i18n::{self, Lang};
use muxdesk_core::{
    AutoAlignProposal, BatchRule, ClipPreset, ClipRequest, CompatStatus, DiffKind, JellyfinConfig,
    MetadataCache, RemuxOptions, ScanOptions, SubtitleCue, SubtitleDocument, ToolAvailability,
    WaveformData, builtin_profiles, cues_near, evaluate_directplay, execute_batch_plans,
    export_clip, extract_internal_subtitle, extract_waveform, find_profile, format_bytes,
    format_duration, format_timecode, load_cached_waveform, load_jellyfin_config,
    load_profile_from_file, normalize_language, parse_subtitle_file, parse_timecode, plan_file,
    propose_auto_align, rollback_backup, save_cached_waveform, save_jellyfin_config,
    scan_directory, shift_internal_subtitle_lossless, shift_subtitle_file, test_connection,
    trigger_library_refresh,
};
use muxdesk_core::{tr, ts};
use std::collections::BTreeMap;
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
    #[command(subcommand)]
    command: Commands,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum ClipPresetArg {
    Lossless,
    Discord10mb,
    Shorts,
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
    /// Relabel a language before anything else, for example und=es
    #[arg(long, value_name = "FROM=TO", value_parser = parse_relabel)]
    relabel: Vec<(String, String)>,
}

impl TrackEdits {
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
        rule.remap_languages.extend(self.relabel);
    }
}

fn parse_relabel(value: &str) -> Result<(String, String), String> {
    let (from, to) = value.split_once('=').ok_or("FROM=TO")?;
    Ok((normalize_language(from), normalize_language(to)))
}

fn parse_lang(value: &str) -> Result<Lang, String> {
    Lang::from_locale(value).ok_or_else(|| "en, es".to_string())
}

#[derive(Subcommand)]
enum JellyfinAction {
    /// Check a server and save its URL and API key for later (the key is read from stdin)
    Login {
        /// Jellyfin base URL, for example http://192.168.1.10:8096
        url: String,
    },
    /// Check the connection and the credentials against a Jellyfin server
    Test {
        /// Jellyfin base URL (defaults to the saved settings)
        #[arg(long)]
        url: Option<String>,
        /// Jellyfin API key (defaults to the saved settings)
        #[arg(long)]
        key: Option<String>,
    },
    /// Trigger a refresh of the library or of a single item
    Refresh {
        #[arg(long)]
        url: Option<String>,
        #[arg(long)]
        key: Option<String>,
        /// Library or item ID to refresh (defaults to the whole library)
        #[arg(long)]
        library: Option<String>,
    },
}

#[derive(Subcommand)]
enum Commands {
    /// Scan a folder in parallel, reading headers only
    Scan {
        dir: PathBuf,
        /// Stay in this folder, without entering subfolders
        #[arg(long)]
        no_recursive: bool,
        #[arg(long)]
        no_cache: bool,
        #[arg(long)]
        json: bool,
        /// Maximum number of parser threads
        #[arg(long)]
        threads: Option<usize>,
    },
    /// Tell which files a device can play directly, and why the others cannot
    Check {
        dir: PathBuf,
        /// Built-in profile (chrome_web, iphone_safari, generic_tv, vaapi_modest) or path to a .toml/.json
        #[arg(long, default_value = "vaapi_modest")]
        profile: String,
        #[arg(long)]
        no_recursive: bool,
        #[arg(long)]
        json: bool,
    },
    /// Clean tracks and subtitles in batch without re-encoding, from options or a rule file
    Apply {
        dir: PathBuf,
        /// Rule file (.toml/.json). The options below are added on top of it
        #[arg(long)]
        rule: Option<PathBuf>,
        #[command(flatten)]
        edits: TrackEdits,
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
    },
    /// Put back the originals from the .bak copies of earlier batches
    Undo {
        dir: PathBuf,
        /// List what would be restored without touching any file
        #[arg(long)]
        dry_run: bool,
        /// Restore without asking for confirmation
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        no_recursive: bool,
    },
    /// Shift an external (.srt/.ass/.ssa) or internal subtitle by hand or automatically
    Sync {
        video: PathBuf,
        /// External subtitle (optional with --internal-sub)
        subtitle: Option<PathBuf>,
        /// Manual offset in milliseconds (for example +250 or -500)
        #[arg(long, allow_hyphen_values = true)]
        offset_ms: Option<i64>,
        /// Output path (defaults to safely replacing the input subtitle)
        #[arg(long)]
        out: Option<PathBuf>,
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
        /// Zero-based internal subtitle to shift inside the video, losslessly
        #[arg(long)]
        internal_sub: Option<u32>,
    },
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
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Some(lang) = cli.lang {
        i18n::set_lang(lang);
    }
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), String> {
    match cli.command {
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
        Commands::Scan {
            dir,
            no_recursive,
            no_cache,
            json,
            threads,
        } => {
            ensure_directory(&dir)?;
            let cache = if no_cache {
                None
            } else {
                MetadataCache::open_default().ok()
            };
            let opts = ScanOptions {
                recursive: !no_recursive,
                use_cache: !no_cache,
                allow_ffprobe_fallback: muxdesk_core::tools::find_in_path("ffprobe").is_some(),
                max_threads: threads,
            };
            let res = scan_directory(&dir, &opts, cache.as_ref(), None, None);
            if json {
                let out = serde_json::to_string_pretty(&res.files).map_err(|e| e.to_string())?;
                println!("{out}");
                return Ok(());
            }

            let files_per_sec = res.files.len() as f64 / (res.elapsed_ms.max(1) as f64 / 1000.0);
            let mut stdout = BufWriter::with_capacity(64 * 1024, std::io::stdout().lock());
            let _ = writeln!(
                stdout,
                "{}",
                tr!(
                    "Escaneados {} archivos en {} ms ({} desde caché, {:.1} archivos/s):",
                    "Scanned {} files in {} ms ({} from cache, {:.1} files/s):",
                    res.files.len(),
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
            let _ = stdout.flush();
            for (path, err) in &res.errors {
                eprintln!(
                    "{}",
                    tr!(
                        "  [aviso] {}: {err}",
                        "  [warning] {}: {err}",
                        path.display()
                    )
                );
            }
            Ok(())
        }
        Commands::Check {
            dir,
            profile,
            no_recursive,
            json,
        } => {
            ensure_directory(&dir)?;
            let prof = resolve_profile(&profile)?;
            let cache = MetadataCache::open_default().ok();
            let opts = ScanOptions {
                recursive: !no_recursive,
                use_cache: true,
                allow_ffprobe_fallback: muxdesk_core::tools::find_in_path("ffprobe").is_some(),
                ..Default::default()
            };
            let res = scan_directory(&dir, &opts, cache.as_ref(), None, None);
            let evaluated: Vec<_> = res
                .files
                .iter()
                .map(|f| (f, evaluate_directplay(f, &prof)))
                .collect();

            if json {
                let payload: Vec<_> = evaluated
                    .iter()
                    .map(|(f, r)| {
                        serde_json::json!({
                            "path": f.path,
                            "file_name": f.file_name,
                            "report": r,
                        })
                    })
                    .collect();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?
                );
                return Ok(());
            }

            let mut ok_n = 0;
            let mut warn_n = 0;
            let mut unknown_n = 0;
            let mut bad_n = 0;
            println!(
                "{}",
                tr!(
                    "DirectPlay X-Ray — Perfil: {} ({} archivos, {} ms)",
                    "DirectPlay X-Ray — Profile: {} ({} files, {} ms)",
                    prof.name,
                    res.files.len(),
                    res.elapsed_ms
                )
            );
            for (f, report) in &evaluated {
                match report.status {
                    CompatStatus::DirectPlay => ok_n += 1,
                    CompatStatus::DirectStream => warn_n += 1,
                    CompatStatus::Unknown => unknown_n += 1,
                    CompatStatus::Transcode => bad_n += 1,
                }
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
            println!(
                "{}",
                tr!(
                    "\nResumen: 🟢 DirectPlay={ok_n}  🟡 Remux/Audio={warn_n}  ⚪ Sin verificar={unknown_n}  🔴 Transcode={bad_n}",
                    "\nSummary: 🟢 DirectPlay={ok_n}  🟡 Remux/Audio={warn_n}  ⚪ Unverified={unknown_n}  🔴 Transcode={bad_n}"
                )
            );
            Ok(())
        }
        Commands::Apply {
            dir,
            rule,
            edits,
            dry_run,
            no_backup,
            yes,
            no_recursive,
            jobs,
            jellyfin_url,
            jellyfin_key,
            jellyfin_library,
            jellyfin,
        } => {
            ensure_directory(&dir)?;
            let mut batch_rule = match &rule {
                Some(path) => BatchRule::load_from_file(path)?,
                None => BatchRule::default(),
            };
            edits.add_to(&mut batch_rule);
            if no_backup {
                batch_rule.keep_backup = false;
            }
            let tools = ToolAvailability::detect_fast();
            let cache = MetadataCache::open_default().ok();
            let opts = ScanOptions {
                recursive: !no_recursive,
                use_cache: true,
                allow_ffprobe_fallback: tools.ffprobe.available,
                ..Default::default()
            };
            let res = scan_directory(&dir, &opts, cache.as_ref(), None, None);
            let plans: Vec<_> = res
                .files
                .iter()
                .map(|f| plan_file(f, &batch_rule))
                .collect();

            let changed_count = plans.iter().filter(|p| p.has_changes).count();
            println!(
                "{}",
                tr!(
                    "Regla: {} — {} de {} archivos con cambios{}",
                    "Rule: {} — {} of {} files with changes{}",
                    batch_rule.name,
                    changed_count,
                    plans.len(),
                    if dry_run { " [DRY-RUN]" } else { "" }
                )
            );

            for plan in &plans {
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

            if dry_run {
                println!(
                    "{}",
                    tr!(
                        "\nDRY-RUN completado. Ejecuta sin --dry-run para aplicar cambios lossless.",
                        "\nDRY-RUN finished. Run without --dry-run to apply the lossless changes."
                    )
                );
                return Ok(());
            }

            let changed_plans: Vec<_> = plans.iter().filter(|p| p.has_changes).cloned().collect();
            if changed_plans.is_empty() {
                println!(
                    "{}",
                    tr!("\nNo hay cambios que aplicar.", "\nNo changes to apply.")
                );
                return Ok(());
            }

            let question = tr!(
                "¿Aplicar cambios a {} archivo(s)?",
                "Apply changes to {} file(s)?",
                changed_plans.len()
            );
            if !yes && !confirm(&question)? {
                return Ok(());
            }

            let remux_opts = RemuxOptions {
                keep_backup: batch_rule.keep_backup,
                dry_run: false,
                force_engine: None,
            };

            let workers = jobs.clamp(1, 4);
            println!(
                "{}",
                tr!(
                    "Ejecutando {} archivo(s) con {} job(s)...",
                    "Processing {} file(s) with {} job(s)...",
                    changed_plans.len(),
                    workers
                )
            );
            let outcomes = execute_batch_plans(
                &changed_plans,
                &tools,
                &remux_opts,
                cache.as_ref(),
                None,
                None,
                workers,
            );

            let mut succeeded = 0usize;
            let mut failed = 0usize;
            for (plan, outcome) in changed_plans.iter().zip(outcomes.iter()) {
                if outcome.succeeded {
                    succeeded += 1;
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
                    failed += 1;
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

            println!(
                "{}",
                tr!(
                    "\nResultado: {succeeded} aplicados correctamente, {failed} con error.",
                    "\nResult: {succeeded} applied, {failed} failed."
                )
            );

            let jellyfin_requested = jellyfin
                || jellyfin_url.is_some()
                || jellyfin_key.is_some()
                || jellyfin_library.is_some();
            if jellyfin_requested {
                let mut cfg = if jellyfin {
                    load_jellyfin_config()
                } else {
                    JellyfinConfig::default()
                };
                if let Some(url) = jellyfin_url {
                    cfg.base_url = url;
                }
                if let Some(key) = jellyfin_key {
                    cfg.api_key = key;
                }
                if let Some(library) = jellyfin_library {
                    cfg.library_id = Some(library);
                }
                cfg.enabled = true;
                if succeeded > 0 {
                    match trigger_library_refresh(&cfg) {
                        Ok(msg) => println!("Jellyfin: {msg}"),
                        Err(e) => {
                            eprintln!(
                                "{}",
                                tr!(
                                    "[aviso] No se pudo refrescar la biblioteca de Jellyfin: {e}",
                                    "[warning] Could not refresh the Jellyfin library: {e}"
                                )
                            );
                        }
                    }
                } else {
                    println!(
                        "{}",
                        tr!(
                            "Jellyfin: no se disparó el refresh porque no se aplicó ningún archivo.",
                            "Jellyfin: no refresh sent because no file was applied."
                        )
                    );
                }
            }

            if failed > 0 {
                return Err(tr!(
                    "{failed} archivo(s) fallaron durante el remux",
                    "{failed} file(s) failed during the remux"
                ));
            }
            Ok(())
        }
        Commands::Undo {
            dir,
            dry_run,
            yes,
            no_recursive,
        } => {
            ensure_directory(&dir)?;
            let backups = find_backups(&dir, !no_recursive);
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
            for b in &backups {
                println!("  {} ({})", b.backup.display(), format_bytes(b.size));
            }
            let total = format_bytes(backups.iter().map(|b| b.size).sum());
            println!(
                "{}",
                tr!(
                    "{} copia(s), {total}",
                    "{} backup(s), {total}",
                    backups.len()
                )
            );
            let question = ts!(
                "¿Restaurar los originales? La versión limpia se pierde.",
                "Restore the originals? The cleaned versions are discarded."
            );
            if dry_run || (!yes && !confirm(question)?) {
                return Ok(());
            }
            let mut failed = 0usize;
            for b in &backups {
                match rollback_backup(&b.original, &b.backup) {
                    Ok(()) => println!("✓ {}", b.original.display()),
                    Err(e) => {
                        failed += 1;
                        eprintln!("✗ {}: {e}", b.original.display());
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
        Commands::Sync {
            video,
            subtitle,
            offset_ms,
            out,
            audio_stream,
            auto,
            dry_run,
            max_search_ms,
            internal_sub,
        } => {
            if !video.is_file() {
                return Err(tr!(
                    "no existe el archivo de vídeo: {}",
                    "video file does not exist: {}",
                    video.display()
                ));
            }
            let tools = ToolAvailability::detect_fast();
            let use_auto = auto || offset_ms.is_none();

            if let Some(sub_idx) = internal_sub {
                let resolved_offset = if use_auto || dry_run {
                    let doc = extract_internal_subtitle(&video, sub_idx, &tools)?;
                    let (offset_ms, method) = resolve_sync_offset(
                        &video,
                        &doc,
                        offset_ms,
                        use_auto,
                        audio_stream,
                        max_search_ms,
                        &tools,
                    )?;
                    if dry_run {
                        print_dry_run(&doc, offset_ms, &method);
                        return Ok(());
                    }
                    offset_ms
                } else {
                    offset_ms.unwrap_or(0)
                };
                let result = shift_internal_subtitle_lossless(
                    &video,
                    sub_idx,
                    resolved_offset,
                    true,
                    &tools,
                )?;
                println!(
                    "{}",
                    tr!(
                        "✓ Subtítulo interno {} → {}\n  {}",
                        "✓ Internal subtitle {} → {}\n  {}",
                        sub_idx,
                        result.output_path.display(),
                        result.log
                    )
                );
                return Ok(());
            }

            let Some(subtitle) = subtitle else {
                return Err(ts!(
                    "Debes indicar un subtítulo externo o usar --internal-sub <idx>.",
                    "Give an external subtitle or use --internal-sub <idx>."
                )
                .to_string());
            };
            let output_path = out.unwrap_or_else(|| subtitle.clone());

            if dry_run {
                let doc = parse_subtitle_file(&subtitle)?;
                let (offset_ms, method) = resolve_sync_offset(
                    &video,
                    &doc,
                    offset_ms,
                    use_auto,
                    audio_stream,
                    max_search_ms,
                    &tools,
                )?;
                print_dry_run(&doc, offset_ms, &method);
                return Ok(());
            }

            let result = if use_auto {
                let doc = parse_subtitle_file(&subtitle)?;
                let (offset_ms, _method) = resolve_sync_offset(
                    &video,
                    &doc,
                    None,
                    true,
                    audio_stream,
                    max_search_ms,
                    &tools,
                )?;
                shift_subtitle_file(&subtitle, &output_path, offset_ms)?
            } else {
                shift_subtitle_file(&subtitle, &output_path, offset_ms.unwrap_or(0))?
            };

            println!(
                "✓ {} → {}\n  {}",
                result.method,
                result.output_path.display(),
                result.log
            );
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
            let outcome = export_clip(&req, &tools, None, Some(&progress));
            eprintln!();
            if !outcome.succeeded {
                return Err(outcome.error.unwrap_or_else(|| {
                    ts!(
                        "error desconocido al exportar el clip",
                        "unknown error while exporting the clip"
                    )
                    .to_string()
                }));
            }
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
            match action {
                JellyfinAction::Login { url } => {
                    if std::io::stdin().is_terminal() {
                        eprint!("API key: ");
                    }
                    let mut key = String::new();
                    std::io::stdin()
                        .read_line(&mut key)
                        .map_err(|e| e.to_string())?;
                    cfg.base_url = url;
                    cfg.api_key = key.trim().to_string();
                    if cfg.api_key.is_empty() {
                        return Err(ts!("falta la API key", "the API key is missing").to_string());
                    }
                    let msg = test_connection(&cfg)?;
                    save_jellyfin_config(&cfg)?;
                    println!("✓ {msg}");
                }
                JellyfinAction::Test { url, key } => {
                    if let Some(url) = url {
                        cfg.base_url = url;
                    }
                    if let Some(key) = key {
                        cfg.api_key = key;
                    }
                    cfg.enabled = true;
                    let msg = test_connection(&cfg)?;
                    println!("✓ {msg}");
                }
                JellyfinAction::Refresh { url, key, library } => {
                    if let Some(url) = url {
                        cfg.base_url = url;
                    }
                    if let Some(key) = key {
                        cfg.api_key = key;
                    }
                    if let Some(library) = library {
                        cfg.library_id = Some(library);
                    }
                    cfg.enabled = true;
                    let msg = trigger_library_refresh(&cfg)?;
                    println!("✓ {msg}");
                }
            }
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

struct Backup {
    original: PathBuf,
    backup: PathBuf,
    size: u64,
}

/// Backups made by muxdesk: `name.ext.bak` with its fingerprint next to it.
/// When a file has several, only the newest can be put back safely.
fn find_backups(dir: &Path, recursive: bool) -> Vec<Backup> {
    const META: &str = ".rollback-meta";
    let mut found: BTreeMap<PathBuf, (u32, Backup)> = BTreeMap::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                if recursive {
                    pending.push(path);
                }
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(backup_name) = name.strip_suffix(META) else {
                continue;
            };
            let Some((original, rest)) = backup_name.rsplit_once(".bak") else {
                continue;
            };
            let number = rest.trim_start_matches('.').parse().unwrap_or(0);
            let backup = path.with_file_name(backup_name);
            let original = path.with_file_name(original);
            let Ok(meta) = std::fs::metadata(&backup) else {
                continue;
            };
            let newer = found.get(&original).is_none_or(|(n, _)| number > *n);
            if newer {
                let item = Backup {
                    original: original.clone(),
                    backup,
                    size: meta.len(),
                };
                found.insert(original, (number, item));
            }
        }
    }
    found.into_values().map(|(_, item)| item).collect()
}

/// Ask on the terminal. Scripts have to pass `--yes` instead.
fn confirm(question: &str) -> Result<bool, String> {
    if !std::io::stdin().is_terminal() {
        return Err(ts!(
            "se requiere confirmación (terminal no interactiva); vuelve a ejecutar con --yes para no preguntar.",
            "confirmation is required (non-interactive terminal); run again with --yes to skip the question."
        )
        .to_string());
    }
    print!("\n{question} [y/N] ");
    let _ = std::io::stdout().flush();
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
        println!(
            "{}",
            ts!(
                "Cancelado; no se modificó ningún archivo.",
                "Cancelled; no file was modified."
            )
        );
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

fn resolve_sync_offset(
    video: &Path,
    doc: &SubtitleDocument,
    offset_ms: Option<i64>,
    use_auto: bool,
    audio_stream: u32,
    max_search_ms: i64,
    tools: &ToolAvailability,
) -> Result<(i64, String), String> {
    if !use_auto {
        let ms = offset_ms.unwrap_or(0);
        return Ok((ms, format!("manual ({ms:+} ms)")));
    }
    let proposal = detect_auto_align(video, doc, audio_stream, max_search_ms, tools)?;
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
    Ok((proposal.offset_ms, format!("auto ({})", proposal.method)))
}

fn detect_auto_align(
    video: &Path,
    doc: &SubtitleDocument,
    audio_stream: u32,
    max_search_ms: i64,
    tools: &ToolAvailability,
) -> Result<AutoAlignProposal, String> {
    let waveform = load_or_extract_waveform(video, audio_stream, tools)?;
    propose_auto_align(video, doc, &waveform, max_search_ms, tools)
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

fn print_dry_run(doc: &SubtitleDocument, offset_ms: i64, method: &str) {
    let center_ms = doc
        .cues
        .get(doc.cues.len() / 2)
        .map(|c| c.start_ms)
        .unwrap_or(0);
    println!(
        "{}",
        tr!(
            "[DRY-RUN] Offset: {:+} ms ({method}) — no se modificó ningún archivo.",
            "[DRY-RUN] Offset: {:+} ms ({method}) — no file was modified.",
            offset_ms
        )
    );
    let preview: Vec<SubtitleCue> = cues_near(doc, center_ms, offset_ms, 5);
    if preview.is_empty() {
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
    for cue in preview {
        let text = cue.text.replace('\n', " / ");
        println!(
            "    {} --> {}  {}",
            format_timecode(cue.start_ms.max(0) as u64),
            format_timecode(cue.end_ms.max(0) as u64),
            text
        );
    }
}

fn resolve_profile(profile_arg: &str) -> Result<muxdesk_core::DirectPlayProfile, String> {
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
