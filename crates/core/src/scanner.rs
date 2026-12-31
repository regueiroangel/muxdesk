use crate::cache::MetadataCache;
use crate::matcher::ExternalSubtitleIndex;
use crate::model::{MediaFile, is_supported_subtitle_ext, is_supported_video_ext};
use crate::parser::inspect_media_file_with_meta;
use crate::tr;
use rayon::prelude::*;
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Instant, UNIX_EPOCH};
use walkdir::WalkDir;

const MAX_DEFAULT_SCAN_THREADS: usize = 6;

#[derive(Debug, Clone)]
pub struct ScanOptions {
    pub recursive: bool,
    pub use_cache: bool,
    pub allow_ffprobe_fallback: bool,
    /// Optional cap for parallel parsing workers. `None` uses
    /// `available_parallelism().min(6)` to avoid thrashing 5400 RPM HDDs.
    pub max_threads: Option<usize>,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            recursive: true,
            use_cache: true,
            allow_ffprobe_fallback: false,
            max_threads: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ScanProgress {
    pub discovered: usize,
    pub processed: usize,
    pub cache_hits: usize,
    pub current_file: String,
}

#[derive(Debug, Clone)]
pub struct ScanResult {
    pub root: PathBuf,
    pub files: Vec<MediaFile>,
    pub errors: Vec<(PathBuf, String)>,
    pub cache_hits: usize,
    pub elapsed_ms: u128,
    pub cancelled: bool,
}

struct DiscoveredVideo {
    path: PathBuf,
    size_bytes: u64,
    mtime_secs: i64,
}

fn scan_thread_count(options: &ScanOptions) -> usize {
    match options.max_threads {
        Some(n) => n.clamp(1, 64),
        None => std::thread::available_parallelism()
            .map(|n| n.get().min(MAX_DEFAULT_SCAN_THREADS))
            .unwrap_or(1)
            .max(1),
    }
}

fn discovered(path: &Path, meta: &Metadata) -> DiscoveredVideo {
    DiscoveredVideo {
        path: path.to_path_buf(),
        size_bytes: meta.len(),
        mtime_secs: meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0),
    }
}

/// Scan a folder or a single video file.
///
/// A single file gets the same treatment as inside a folder scan: the cache is
/// reused and the subtitles next to it (or in a `Subs/` subfolder) are paired.
/// Anything that cannot be read as a video ends up in `ScanResult::errors`.
pub fn scan_path(
    path: &Path,
    options: &ScanOptions,
    cache: Option<&MetadataCache>,
    cancel: Option<&AtomicBool>,
    on_progress: Option<&(dyn Fn(ScanProgress) + Sync + Send)>,
) -> ScanResult {
    if path.is_dir() {
        return scan_directory(path, options, cache, cancel, on_progress);
    }
    let started = Instant::now();
    let is_video = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(is_supported_video_ext);
    let video = match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() && is_video => Ok(discovered(path, &meta)),
        Ok(_) => Err(tr!(
            "no es un archivo de vídeo compatible",
            "not a supported video file"
        )),
        Err(e) => Err(tr!(
            "no se pudo leer el archivo: {e}",
            "could not read the file: {e}"
        )),
    };
    match video {
        Ok(video) => {
            let external_subs = subtitles_beside(path);
            inspect_videos(
                path,
                vec![video],
                &external_subs,
                options,
                cache,
                cancel,
                on_progress,
                started,
            )
        }
        Err(err) => ScanResult {
            root: path.to_path_buf(),
            files: Vec::new(),
            errors: vec![(path.to_path_buf(), err)],
            cache_hits: 0,
            elapsed_ms: started.elapsed().as_millis(),
            cancelled: false,
        },
    }
}

/// Subtitles that could belong to `video`: its folder plus the subfolders the
/// matcher looks at, so a movie among thousands of folders stays cheap to check.
fn subtitles_beside(video: &Path) -> Vec<PathBuf> {
    let parent = video.parent().unwrap_or(Path::new(""));
    // A bare file name has an empty parent, which cannot be opened as a folder.
    let bare = parent.as_os_str().is_empty();
    let folder = if bare { Path::new(".") } else { parent };
    WalkDir::new(folder)
        .max_depth(2)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            entry.depth() == 0
                || !entry.file_type().is_dir()
                || entry
                    .file_name()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .contains("sub")
        })
        .flatten()
        .filter(|entry| entry.file_type().is_file())
        .filter(|entry| {
            entry
                .path()
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(is_supported_subtitle_ext)
        })
        .map(|entry| match entry.path().strip_prefix(".") {
            Ok(relative) if bare => relative.to_path_buf(),
            _ => entry.into_path(),
        })
        .collect()
}

pub fn scan_directory(
    root: &Path,
    options: &ScanOptions,
    cache: Option<&MetadataCache>,
    cancel: Option<&AtomicBool>,
    on_progress: Option<&(dyn Fn(ScanProgress) + Sync + Send)>,
) -> ScanResult {
    let started = Instant::now();
    let mut videos = Vec::new();
    let mut external_subs = Vec::new();

    let walker = if options.recursive {
        WalkDir::new(root)
    } else {
        // One level deeper than the videos, so `Subs/` folders are still seen.
        WalkDir::new(root).max_depth(2)
    };

    for entry in walker.follow_links(false).into_iter().flatten() {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return ScanResult {
                root: root.to_path_buf(),
                files: Vec::new(),
                errors: Vec::new(),
                cache_hits: 0,
                elapsed_ms: started.elapsed().as_millis(),
                cancelled: true,
            };
        }
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };

        if is_supported_video_ext(ext) {
            if !options.recursive && entry.depth() > 1 {
                continue;
            }
            // Reuse walkdir's cached DirEntry metadata instead of an extra stat syscall per file.
            if let Ok(meta) = entry.metadata() {
                videos.push(discovered(path, &meta));
            }
        } else if is_supported_subtitle_ext(ext) {
            external_subs.push(path.to_path_buf());
        }
    }

    videos.sort_by(|a, b| a.path.cmp(&b.path));
    inspect_videos(
        root,
        videos,
        &external_subs,
        options,
        cache,
        cancel,
        on_progress,
        started,
    )
}

/// Read the headers of `videos` (cache first) and pair them with `external_subs`.
#[allow(clippy::too_many_arguments)]
fn inspect_videos(
    root: &Path,
    videos: Vec<DiscoveredVideo>,
    external_subs: &[PathBuf],
    options: &ScanOptions,
    cache: Option<&MetadataCache>,
    cancel: Option<&AtomicBool>,
    on_progress: Option<&(dyn Fn(ScanProgress) + Sync + Send)>,
    started: Instant,
) -> ScanResult {
    let total = videos.len();

    // First resolve cache hits sequentially
    let mut cached_files = Vec::new();
    let mut misses = Vec::new();
    let mut cache_hits = 0usize;

    for v in videos {
        if options.use_cache
            && let Some(db) = cache
            && let Some(hit) = db.get(&v.path, v.size_bytes, v.mtime_secs)
        {
            cached_files.push(hit);
            cache_hits += 1;
            continue;
        }
        misses.push(v);
    }

    let processed = AtomicUsize::new(cache_hits);
    if let Some(cb) = on_progress {
        cb(ScanProgress {
            discovered: total,
            processed: cache_hits,
            cache_hits,
            current_file: String::new(),
        });
    }

    // Throttle UI progress events on large folders while always reporting first/last.
    let emit_every = if total <= 50 { 1 } else { 4 };
    let parse_one = |v: &DiscoveredVideo| {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return None;
        }
        let res = inspect_media_file_with_meta(
            &v.path,
            v.size_bytes,
            v.mtime_secs,
            options.allow_ffprobe_fallback,
        )
        .map_err(|err| (v.path.clone(), err));
        let done = processed.fetch_add(1, Ordering::Relaxed) + 1;
        let should_emit = total <= 50
            || done == cache_hits + 1
            || done >= total
            || done.is_multiple_of(emit_every);
        if should_emit && let Some(cb) = on_progress {
            cb(ScanProgress {
                discovered: total,
                processed: done,
                cache_hits,
                current_file: v
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            });
        }
        Some(res)
    };

    // Parse cache misses in a bounded local rayon pool so HDDs / SMB shares aren't thrashed.
    let num_threads = scan_thread_count(options).min(misses.len().max(1));
    let parsed_results: Vec<Option<Result<MediaFile, (PathBuf, String)>>> =
        match rayon::ThreadPoolBuilder::new()
            .num_threads(num_threads)
            .start_handler(crate::i18n::speak_as_caller())
            .build()
        {
            Ok(pool) => pool.install(|| misses.par_iter().map(parse_one).collect()),
            Err(_) => misses.iter().map(parse_one).collect(),
        };

    let cancelled = cancel.is_some_and(|c| c.load(Ordering::Relaxed));
    let mut files = cached_files;
    let mut errors = Vec::new();
    let mut newly_parsed = Vec::new();

    for item in parsed_results.into_iter().flatten() {
        match item {
            Ok(media) => {
                if options.use_cache && cache.is_some() {
                    newly_parsed.push(media);
                } else {
                    files.push(media);
                }
            }
            Err(err) => errors.push(err),
        }
    }

    // Persist all fresh parses in one write.
    if !newly_parsed.is_empty() {
        if let Some(db) = cache {
            let _ = db.put_batch_owned(&newly_parsed);
        }
        files.extend(newly_parsed);
    }

    // Pair external subtitles to every discovered video file using a directory index.
    if !external_subs.is_empty() {
        let sub_index = ExternalSubtitleIndex::new(external_subs);
        for media in &mut files {
            media.external_subtitles = sub_index.match_for(&media.path);
        }
    }

    files.sort_by(|a, b| a.path.cmp(&b.path));

    ScanResult {
        root: root.to_path_buf(),
        files,
        errors,
        cache_hits,
        elapsed_ms: started.elapsed().as_millis(),
        cancelled,
    }
}
