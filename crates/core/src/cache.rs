use crate::model::{MediaFile, ParserSource};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

const CACHE_MAGIC: &[u8; 4] = b"MXDC";
const CACHE_SCHEMA_VERSION: u32 = 5;
const HEADER_LEN: usize = 12;
const CHECKSUM_LEN: usize = 8;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

enum PayloadRef {
    /// Byte range inside `CacheInner::backing` (loaded with zero per-entry payload allocations).
    Backing(Range<usize>),
    /// Serialized JSON bytes for an entry added or updated in memory.
    Owned(Vec<u8>),
}

struct CacheEntry {
    size_bytes: u64,
    mtime_secs: i64,
    payload: PayloadRef,
}

#[derive(Default)]
struct CacheInner {
    backing: Vec<u8>,
    entries: HashMap<String, CacheEntry>,
}

impl CacheInner {
    fn payload_slice<'a>(&'a self, entry: &'a CacheEntry) -> &'a [u8] {
        match &entry.payload {
            PayloadRef::Backing(range) => &self.backing[range.clone()],
            PayloadRef::Owned(bytes) => bytes.as_slice(),
        }
    }
}

pub struct MetadataCache {
    path: Option<PathBuf>,
    inner: Mutex<CacheInner>,
}

impl MetadataCache {
    pub fn open_default() -> Result<Self, String> {
        let path = Self::default_cache_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("failed creating cache dir: {e}"))?;
        }
        Self::open(&path)
    }

    pub fn open(path: &Path) -> Result<Self, String> {
        if path.is_dir() {
            return Err(format!("cache path is a directory: {}", path.display()));
        }
        let inner = match fs::read(path) {
            Ok(bytes) => decode_cache_file(bytes).unwrap_or_default(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => CacheInner::default(),
            Err(e) => return Err(format!("cache open failed: {e}")),
        };
        Ok(Self {
            path: Some(path.to_path_buf()),
            inner: Mutex::new(inner),
        })
    }

    pub fn open_in_memory() -> Result<Self, String> {
        Ok(Self {
            path: None,
            inner: Mutex::new(CacheInner::default()),
        })
    }

    pub fn get(&self, path: &Path, size_bytes: u64, mtime_secs: i64) -> Option<MediaFile> {
        let key = path.to_string_lossy();
        let guard = self.inner.lock().ok()?;
        let entry = guard.entries.get(key.as_ref())?;
        if entry.size_bytes != size_bytes || entry.mtime_secs != mtime_secs {
            return None;
        }
        let slice = guard.payload_slice(entry);
        let mut media: MediaFile = serde_json::from_slice(slice).ok()?;
        media.parser_source = ParserSource::Cached;
        media.external_subtitles.clear();
        Some(media)
    }

    pub fn put(&self, media: &MediaFile) -> Result<(), String> {
        self.write_batch(std::iter::once(media))
    }

    /// Persist a batch of borrowed media files in a single atomic file replacement.
    pub fn put_batch(&mut self, items: &[&MediaFile]) -> Result<(), String> {
        if items.is_empty() {
            return Ok(());
        }
        self.write_batch(items.iter().copied())
    }

    /// Persist a batch of owned media files in a single atomic file replacement.
    pub fn put_batch_owned(&self, items: &[MediaFile]) -> Result<(), String> {
        if items.is_empty() {
            return Ok(());
        }
        self.write_batch(items.iter())
    }

    fn write_batch<'a, I>(&self, items: I) -> Result<(), String>
    where
        I: IntoIterator<Item = &'a MediaFile>,
    {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| "metadata cache lock poisoned".to_string())?;
        for media in items {
            let key = media.path.to_string_lossy().into_owned();
            let json = serialize_media_without_external_subs(media)?;
            guard.entries.insert(
                key,
                CacheEntry {
                    size_bytes: media.size_bytes,
                    mtime_secs: media.mtime_secs,
                    payload: PayloadRef::Owned(json),
                },
            );
        }
        if let Some(path) = &self.path {
            flush_atomic(path, &guard)?;
        }
        Ok(())
    }

    pub fn invalidate(&self, path: &Path) -> Result<(), String> {
        let key = path.to_string_lossy();
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| "metadata cache lock poisoned".to_string())?;
        if guard.entries.remove(key.as_ref()).is_some()
            && let Some(cache_path) = &self.path
        {
            flush_atomic(cache_path, &guard)?;
        }
        Ok(())
    }

    pub fn default_cache_path() -> PathBuf {
        dirs::cache_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("muxdesk")
            .join("metadata_v2.cache")
    }
}

fn serialize_media_without_external_subs(media: &MediaFile) -> Result<Vec<u8>, String> {
    if media.external_subtitles.is_empty() {
        serde_json::to_vec(media).map_err(|e| e.to_string())
    } else {
        let mut cloned = media.clone();
        cloned.external_subtitles.clear();
        serde_json::to_vec(&cloned).map_err(|e| e.to_string())
    }
}

fn fnv1a_update(hash: &mut u64, bytes: &[u8]) {
    for &byte in bytes {
        *hash ^= u64::from(byte);
        *hash = hash.wrapping_mul(0x100000001b3);
    }
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    fnv1a_update(&mut hash, bytes);
    hash
}

fn decode_cache_file(bytes: Vec<u8>) -> Option<CacheInner> {
    if bytes.len() < HEADER_LEN + CHECKSUM_LEN {
        return None;
    }
    if &bytes[0..4] != CACHE_MAGIC {
        return None;
    }
    let version = u32::from_le_bytes(bytes[4..8].try_into().ok()?);
    if version != CACHE_SCHEMA_VERSION {
        return None;
    }
    let payload_end = bytes.len() - CHECKSUM_LEN;
    let stored_checksum = u64::from_le_bytes(bytes[payload_end..].try_into().ok()?);
    if fnv1a64(&bytes[..payload_end]) != stored_checksum {
        return None;
    }

    let entry_count = u32::from_le_bytes(bytes[8..12].try_into().ok()?) as usize;
    let mut entries = HashMap::with_capacity(entry_count.min(65_536));
    let mut pos = HEADER_LEN;

    for _ in 0..entry_count {
        if pos.checked_add(4)? > payload_end {
            return None;
        }
        let path_len = u32::from_le_bytes(bytes[pos..pos + 4].try_into().ok()?) as usize;
        pos += 4;

        let path_end = pos.checked_add(path_len)?;
        if path_end > payload_end {
            return None;
        }
        let key = std::str::from_utf8(&bytes[pos..path_end]).ok()?.to_string();
        pos = path_end;

        if pos.checked_add(20)? > payload_end {
            return None;
        }
        let size_bytes = u64::from_le_bytes(bytes[pos..pos + 8].try_into().ok()?);
        let mtime_secs = i64::from_le_bytes(bytes[pos + 8..pos + 16].try_into().ok()?);
        let json_len = u32::from_le_bytes(bytes[pos + 16..pos + 20].try_into().ok()?) as usize;
        pos += 20;

        let json_end = pos.checked_add(json_len)?;
        if json_end > payload_end {
            return None;
        }
        entries.insert(
            key,
            CacheEntry {
                size_bytes,
                mtime_secs,
                payload: PayloadRef::Backing(pos..json_end),
            },
        );
        pos = json_end;
    }

    if pos != payload_end {
        return None;
    }

    Some(CacheInner {
        backing: bytes,
        entries,
    })
}

fn flush_atomic(path: &Path, inner: &CacheInner) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| format!("failed creating cache dir: {e}"))?;

    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "metadata.cache".to_string());
    let tmp_path = parent.join(format!(".{file_name}.{pid}.{seq}.tmp"));

    let write_res = (|| -> Result<(), String> {
        let file = File::create(&tmp_path).map_err(|e| format!("cache temp create failed: {e}"))?;
        let mut writer = BufWriter::with_capacity(64 * 1024, file);
        let mut checksum: u64 = 0xcbf29ce484222325;

        let mut write_hashed = |data: &[u8]| -> Result<(), String> {
            fnv1a_update(&mut checksum, data);
            writer
                .write_all(data)
                .map_err(|e| format!("cache write failed: {e}"))
        };

        let entry_count =
            u32::try_from(inner.entries.len()).map_err(|_| "cache entry count overflow")?;
        write_hashed(CACHE_MAGIC)?;
        write_hashed(&CACHE_SCHEMA_VERSION.to_le_bytes())?;
        write_hashed(&entry_count.to_le_bytes())?;

        for (key, entry) in &inner.entries {
            let key_bytes = key.as_bytes();
            let payload = inner.payload_slice(entry);
            let key_len = u32::try_from(key_bytes.len()).map_err(|_| "cache key too large")?;
            let payload_len =
                u32::try_from(payload.len()).map_err(|_| "cache payload too large")?;

            write_hashed(&key_len.to_le_bytes())?;
            write_hashed(key_bytes)?;
            write_hashed(&entry.size_bytes.to_le_bytes())?;
            write_hashed(&entry.mtime_secs.to_le_bytes())?;
            write_hashed(&payload_len.to_le_bytes())?;
            write_hashed(payload)?;
        }

        writer
            .write_all(&checksum.to_le_bytes())
            .map_err(|e| format!("cache checksum write failed: {e}"))?;
        writer
            .flush()
            .map_err(|e| format!("cache flush failed: {e}"))?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    fs::rename(&tmp_path, path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("cache atomic rename failed: {e}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ContainerKind, MediaFile, ParserSource, TrackFlags, VideoTrack};
    use std::path::PathBuf;

    fn sample_media(path: &Path) -> MediaFile {
        MediaFile {
            path: path.to_path_buf(),
            file_name: "sample.mp4".into(),
            size_bytes: 1234,
            mtime_secs: 56,
            container: ContainerKind::Mp4,
            duration_ms: Some(1000),
            title: None,
            video_tracks: vec![VideoTrack {
                track_index: 0,
                stream_index: 0,
                track_number: 1,
                codec: "h264".into(),
                codec_raw: "avc1".into(),
                width: Some(64),
                height: Some(64),
                bit_depth: Some(8),
                chroma: None,
                hdr: false,
                fps: None,
                language: "und".into(),
                title: None,
                flags: TrackFlags::default(),
            }],
            audio_tracks: vec![],
            subtitle_tracks: vec![],
            attachments: vec![],
            external_subtitles: vec![],
            chapter_count: None,
            attachment_count: None,
            parser_source: ParserSource::NativeMp4,
            parse_warning: None,
        }
    }

    #[test]
    fn entries_with_older_schema_version_are_ignored() {
        let dir =
            std::env::temp_dir().join(format!("muxdesk_cache_schema_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let cache_file = dir.join("old.cache");
        let path = PathBuf::from("/generated/old.mp4");
        let media = sample_media(&path);
        let json = serde_json::to_vec(&media).unwrap();

        // Craft a valid v1 cache file (older schema_version = 1).
        let mut raw = Vec::new();
        raw.extend_from_slice(CACHE_MAGIC);
        raw.extend_from_slice(&1u32.to_le_bytes());
        raw.extend_from_slice(&1u32.to_le_bytes());
        let key_bytes = path.to_string_lossy();
        raw.extend_from_slice(&(key_bytes.len() as u32).to_le_bytes());
        raw.extend_from_slice(key_bytes.as_bytes());
        raw.extend_from_slice(&1234u64.to_le_bytes());
        raw.extend_from_slice(&56i64.to_le_bytes());
        raw.extend_from_slice(&(json.len() as u32).to_le_bytes());
        raw.extend_from_slice(&json);
        let checksum = fnv1a64(&raw);
        raw.extend_from_slice(&checksum.to_le_bytes());
        fs::write(&cache_file, &raw).unwrap();

        let cache = MetadataCache::open(&cache_file).expect("cache");
        assert!(
            cache.get(&path, 1234, 56).is_none(),
            "old schema version entry must be ignored"
        );
        cache.put(&media).unwrap();
        let reopened = MetadataCache::open(&cache_file).expect("reopen cache");
        assert!(reopened.get(&path, 1234, 56).is_some());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_or_legacy_sqlite_file_is_ignored_safely() {
        let dir =
            std::env::temp_dir().join(format!("muxdesk_cache_corrupt_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let cache_file = dir.join("legacy.sqlite");
        fs::write(&cache_file, b"SQLite format 3\0not-our-format").unwrap();

        let cache = MetadataCache::open(&cache_file).expect("open legacy file");
        let path = PathBuf::from("/generated/a.mp4");
        assert!(cache.get(&path, 1234, 56).is_none());
        cache.put(&sample_media(&path)).unwrap();
        let reopened = MetadataCache::open(&cache_file).expect("reopen overwritten");
        assert!(reopened.get(&path, 1234, 56).is_some());

        let _ = fs::remove_dir_all(&dir);
    }
}
