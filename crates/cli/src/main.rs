use clap::{Parser, Subcommand, ValueEnum};
use muxdesk_core::{
    AutoAlignProposal, BatchRule, ClipPreset, ClipRequest, CompatStatus, DiffKind, JellyfinConfig,
    MetadataCache, RemuxOptions, ScanOptions, SubtitleCue, SubtitleDocument, ToolAvailability,
    WaveformData, builtin_profiles, cues_near, evaluate_directplay, execute_batch_plans,
    export_clip, extract_internal_subtitle, extract_waveform, find_profile, format_bytes,
    format_duration, format_timecode, load_cached_waveform, load_jellyfin_config,
    load_profile_from_file, parse_subtitle_file, parse_timecode, plan_file, propose_auto_align,
    save_cached_waveform, scan_directory, shift_internal_subtitle_lossless, shift_subtitle_file,
    test_connection, trigger_library_refresh,
};
use std::io::{BufWriter, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Parser)]
#[command(
    name = "muxdesk",
    version,
    about = "Taller rápido file-first para inspeccionar vídeos, DirectPlay X-Ray y remux lossless por lote"
)]
struct Cli {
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

#[derive(Subcommand)]
enum JellyfinAction {
    /// Comprueba conectividad y credenciales contra el servidor Jellyfin
    Test {
        /// URL base de Jellyfin (si se omite, usa la configuración guardada)
        #[arg(long)]
        url: Option<String>,
        /// API key de Jellyfin (si se omite, usa la configuración guardada)
        #[arg(long)]
        key: Option<String>,
    },
    /// Dispara una actualización de biblioteca o de un elemento concreto
    Refresh {
        #[arg(long)]
        url: Option<String>,
        #[arg(long)]
        key: Option<String>,
        /// ID de biblioteca/elemento a refrescar (si se omite, refresca toda la biblioteca)
        #[arg(long)]
        library: Option<String>,
    },
}

#[derive(Subcommand)]
enum Commands {
    /// Escanea una carpeta en paralelo leyendo cabeceras sin lanzar tormentas de ffprobe
    Scan {
        dir: PathBuf,
        #[arg(long)]
        no_recursive: bool,
        #[arg(long)]
        no_cache: bool,
        #[arg(long)]
        json: bool,
        /// Número máximo de hilos de parseo en paralelo
        #[arg(long)]
        threads: Option<usize>,
    },
    /// Evalúa compatibilidad DirectPlay X-Ray contra un perfil integrado o archivo TOML/JSON
    Check {
        dir: PathBuf,
        /// Nombre/ID de perfil integrado (chrome_web, iphone_safari, generic_tv, vaapi_modest) o ruta a archivo .toml/.json
        #[arg(long, default_value = "vaapi_modest")]
        profile: String,
        #[arg(long)]
        no_recursive: bool,
        #[arg(long)]
        json: bool,
    },
    /// Planifica (dry-run) o aplica una regla de edición de pistas y subtítulos por lote sin recodificar
    Apply {
        dir: PathBuf,
        #[arg(long)]
        rule: PathBuf,
        /// Muestra únicamente el plan/diff exacto sin modificar ningún archivo
        #[arg(long)]
        dry_run: bool,
        /// Elimina permanentemente los archivos originales tras un remux correcto (sin copia .bak)
        #[arg(long)]
        no_backup: bool,
        /// Aplica los cambios sin pedir confirmación interactiva
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        no_recursive: bool,
        /// Número de remux lossless en paralelo (1..=4, por defecto 2)
        #[arg(long, default_value_t = 2)]
        jobs: usize,
        /// URL base de Jellyfin para refrescar la biblioteca tras el lote
        #[arg(long)]
        jellyfin_url: Option<String>,
        /// API key de Jellyfin para el refresh posterior al lote
        #[arg(long)]
        jellyfin_key: Option<String>,
        /// ID de biblioteca/elemento de Jellyfin a refrescar
        #[arg(long)]
        jellyfin_library: Option<String>,
        /// Carga la configuración guardada de Jellyfin y refresca tras el lote
        #[arg(long)]
        jellyfin: bool,
    },
    /// Sincroniza un subtítulo externo (.srt/.ass/.ssa) o interno con offset manual o auto-alineación
    Sync {
        video: PathBuf,
        /// Subtítulo externo a sincronizar (opcional si se usa --internal-sub)
        subtitle: Option<PathBuf>,
        /// Desplazamiento manual en milisegundos (ej. +250 o -500)
        #[arg(long, allow_hyphen_values = true)]
        offset_ms: Option<i64>,
        /// Ruta de salida (por defecto sobrescribe de forma segura el subtítulo de entrada)
        #[arg(long)]
        out: Option<PathBuf>,
        /// Stream de audio 0-based a usar para la correlación automática
        #[arg(long, default_value_t = 0)]
        audio_stream: u32,
        /// Detecta automáticamente el offset mediante alass o correlación de energía de audio
        #[arg(long)]
        auto: bool,
        /// Muestra el offset y líneas cercanas sin modificar ningún archivo
        #[arg(long)]
        dry_run: bool,
        /// Ventana máxima de búsqueda en ms para la correlación automática
        #[arg(long, default_value_t = 15000)]
        max_search_ms: i64,
        /// Índice de subtítulo interno 0-based a desplazar lossless dentro del vídeo
        #[arg(long)]
        internal_sub: Option<u32>,
    },
    /// Exporta un clip del vídeo con un preset (lossless, discord10mb, shorts, vaapi-safe)
    Clip {
        video: PathBuf,
        /// Timecode de inicio (HH:MM:SS.mmm, MM:SS, segundos o 1500ms)
        #[arg(long)]
        start: String,
        /// Timecode de fin
        #[arg(long)]
        end: String,
        /// Preset de exportación
        #[arg(long, value_enum)]
        preset: ClipPresetArg,
        /// Ruta del archivo de salida
        #[arg(long)]
        out: PathBuf,
        /// Pista de audio 0-based a incluir
        #[arg(long)]
        audio_stream: Option<u32>,
        /// Desactiva la aceleración hardware (VAAPI) aunque esté disponible
        #[arg(long)]
        no_hw: bool,
    },
    /// Integración con Jellyfin (test de conexión y refresh de biblioteca)
    Jellyfin {
        #[command(subcommand)]
        action: JellyfinAction,
    },
    /// Mide el rendimiento de escaneo frío (sin caché) frente a caliente (con caché)
    Bench { dir: PathBuf },
    /// Muestra el estado de herramientas externas opcionales (ffmpeg, ffprobe, mkvmerge, alass)
    Tools,
    /// Lista los perfiles DirectPlay X-Ray integrados
    Profiles,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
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
                    .unwrap_or_else(|| "no instalado".to_string());
                let ver = info.version.as_deref().unwrap_or("-");
                println!("{badge} {:<10} | {path}\n    {ver}", info.name);
            }
            Ok(())
        }
        Commands::Profiles => {
            for p in builtin_profiles() {
                println!(
                    "{:<15} | {}\n    {}\n    Contenedores: {} | Vídeo: {} (<= {}b, HDR={}) | Audio: {} (<= {}ch)",
                    p.id,
                    p.name,
                    p.description,
                    p.containers.join(","),
                    p.video_codecs.join(","),
                    p.max_video_bit_depth,
                    p.allow_hdr,
                    p.audio_codecs.join(","),
                    p.max_audio_channels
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
                "Escaneados {} archivos en {} ms ({} desde caché, {:.1} archivos/s):",
                res.files.len(),
                res.elapsed_ms,
                res.cache_hits,
                files_per_sec
            );
            let _ = writeln!(
                stdout,
                "{:<38} {:>8} {:>9}  {:<18} {:<16} Subtítulos",
                "Archivo", "Duración", "Tamaño", "Vídeo", "Audios"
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
                eprintln!("  [aviso] {}: {err}", path.display());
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
                "DirectPlay X-Ray — Perfil: {} ({} archivos, {} ms)",
                prof.name,
                res.files.len(),
                res.elapsed_ms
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
                "\nResumen: 🟢 DirectPlay={ok_n}  🟡 Remux/Audio={warn_n}  ⚪ Sin verificar={unknown_n}  🔴 Transcode={bad_n}"
            );
            Ok(())
        }
        Commands::Apply {
            dir,
            rule,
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
            let mut batch_rule = BatchRule::load_from_file(&rule)?;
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
                "Regla: {} — {} de {} archivos con cambios{}",
                batch_rule.name,
                changed_count,
                plans.len(),
                if dry_run { " [DRY-RUN]" } else { "" }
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
                    "\nDRY-RUN completado. Ejecuta sin --dry-run para aplicar cambios lossless."
                );
                return Ok(());
            }

            let changed_plans: Vec<_> = plans.iter().filter(|p| p.has_changes).cloned().collect();
            if changed_plans.is_empty() {
                println!("\nNo hay cambios que aplicar.");
                return Ok(());
            }

            if !yes {
                if !std::io::stdin().is_terminal() {
                    return Err(
                        "se requiere confirmación para aplicar cambios (terminal no interactiva); vuelve a ejecutar con --yes para aplicar sin preguntar."
                            .to_string(),
                    );
                }
                print!(
                    "\n¿Aplicar cambios a {} archivo(s)? [y/N] ",
                    changed_plans.len()
                );
                let _ = std::io::stdout().flush();
                let mut answer = String::new();
                std::io::stdin()
                    .read_line(&mut answer)
                    .map_err(|e| format!("no se pudo leer la confirmación: {e}"))?;
                let answer = answer.trim().to_ascii_lowercase();
                if !matches!(answer.as_str(), "y" | "yes" | "s" | "si" | "sí") {
                    println!("Cancelado; no se modificó ningún archivo.");
                    return Ok(());
                }
            }

            let remux_opts = RemuxOptions {
                keep_backup: batch_rule.keep_backup,
                dry_run: false,
                force_engine: None,
            };

            let workers = jobs.clamp(1, 4);
            println!(
                "Ejecutando {} archivo(s) con {} job(s)...",
                changed_plans.len(),
                workers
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
                        outcome.error.as_deref().unwrap_or("error desconocido")
                    );
                }
            }

            println!("\nResultado: {succeeded} aplicados correctamente, {failed} con error.");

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
                                "[aviso] No se pudo refrescar la biblioteca de Jellyfin: {e}"
                            );
                        }
                    }
                } else {
                    println!(
                        "Jellyfin: no se disparó el refresh porque no se aplicó ningún archivo."
                    );
                }
            }

            if failed > 0 {
                return Err(format!("{failed} archivo(s) fallaron durante el remux"));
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
                return Err(format!(
                    "no existe el archivo de vídeo: {}",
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
                    "✓ Subtítulo interno {} → {}\n  {}",
                    sub_idx,
                    result.output_path.display(),
                    result.log
                );
                return Ok(());
            }

            let Some(subtitle) = subtitle else {
                return Err(
                    "Debes indicar un subtítulo externo o usar --internal-sub <idx>.".to_string(),
                );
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
                return Err(outcome
                    .error
                    .unwrap_or_else(|| "error desconocido al exportar el clip".to_string()));
            }
            let size_mb = outcome.size_bytes as f64 / (1024.0 * 1024.0);
            println!("✓ Clip exportado con preset {}", outcome.preset.label());
            println!("  Salida: {}", outcome.output_path.display());
            println!(
                "  Tamaño final: {:.2} MB ({})",
                size_mb,
                format_bytes(outcome.size_bytes)
            );
            println!("  Duración: {}", format_duration(Some(outcome.duration_ms)));
            println!("  Comando: {}", outcome.command_preview);
            Ok(())
        }
        Commands::Jellyfin { action } => {
            let mut cfg = load_jellyfin_config();
            match action {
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
            std::fs::create_dir_all(&bench_dir)
                .map_err(|e| format!("no se pudo crear directorio temporal: {e}"))?;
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
            println!("Benchmark de escaneo sobre {}", dir.display());
            println!(
                "  Frío  (sin caché): {} ms — {} archivos, {:.1} archivos/s",
                cold.elapsed_ms,
                cold.files.len(),
                cold_rate
            );
            println!(
                "  Caliente (caché): {} ms — {} archivos ({} hits), {:.1} archivos/s",
                warm.elapsed_ms,
                warm.files.len(),
                warm.cache_hits,
                warm_rate
            );
            Ok(())
        }
    }
}

fn ensure_directory(dir: &Path) -> Result<(), String> {
    if !dir.exists() {
        return Err(format!("el directorio no existe: {}", dir.display()));
    }
    if !dir.is_dir() {
        return Err(format!("la ruta no es un directorio: {}", dir.display()));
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
        "Offset detectado: {:+.1} ms | confianza: {:.1}% | método: {}",
        proposal.offset_ms,
        proposal.confidence * 100.0,
        proposal.method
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
        "[DRY-RUN] Offset: {:+} ms ({method}) — no se modificó ningún archivo.",
        offset_ms
    );
    let preview: Vec<SubtitleCue> = cues_near(doc, center_ms, offset_ms, 5);
    if preview.is_empty() {
        println!("  (sin líneas de subtítulo cercanas para previsualizar)");
        return;
    }
    println!("  Líneas cercanas tras aplicar el offset:");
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
        format!(
            "Perfil '{}' no encontrado. Disponibles: {} (o ruta a .toml/.json)",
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
