use crate::model::{MediaFile, ParserSource};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::{Path, PathBuf};

const CACHE_SCHEMA_VERSION: i64 = 1;

const UPSERT_SQL: &str =
    "INSERT INTO media_cache (path, size_bytes, mtime_secs, schema_version, payload_json)
     VALUES (?1, ?2, ?3, ?4, ?5)
     ON CONFLICT(path) DO UPDATE SET
       size_bytes = excluded.size_bytes,
       mtime_secs = excluded.mtime_secs,
       schema_version = excluded.schema_version,
       payload_json = excluded.payload_json";

pub struct MetadataCache {
    conn: Connection,
}

impl MetadataCache {
    pub fn open_default() -> Result<Self, String> {
        let base = dirs::cache_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("muxdesk");
        std::fs::create_dir_all(&base).map_err(|e| format!("failed creating cache dir: {e}"))?;
        Self::open(&base.join("metadata_v1.sqlite"))
    }

    pub fn open(path: &Path) -> Result<Self, String> {
        let conn = Connection::open(path).map_err(|e| format!("sqlite open failed: {e}"))?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self, String> {
        let conn =
            Connection::open_in_memory().map_err(|e| format!("sqlite memory open failed: {e}"))?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self, String> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -8000;
             PRAGMA busy_timeout = 3000;
             CREATE TABLE IF NOT EXISTS media_cache (
                 path TEXT PRIMARY KEY,
                 size_bytes INTEGER NOT NULL,
                 mtime_secs INTEGER NOT NULL,
                 schema_version INTEGER NOT NULL,
                 payload_json TEXT NOT NULL
             );",
        )
        .map_err(|e| format!("sqlite schema init failed: {e}"))?;
        Ok(Self { conn })
    }

    pub fn get(&self, path: &Path, size_bytes: u64, mtime_secs: i64) -> Option<MediaFile> {
        let key = path.to_string_lossy();
        let json: Option<String> = self
            .conn
            .query_row(
                "SELECT payload_json FROM media_cache
                 WHERE path = ?1 AND size_bytes = ?2 AND mtime_secs = ?3 AND schema_version = ?4",
                params![
                    key.as_ref(),
                    size_bytes as i64,
                    mtime_secs,
                    CACHE_SCHEMA_VERSION
                ],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten();

        let mut media: MediaFile = serde_json::from_str(&json?).ok()?;
        media.parser_source = ParserSource::Cached;
        media.external_subtitles.clear();
        Some(media)
    }

    pub fn put(&self, media: &MediaFile) -> Result<(), String> {
        let key = media.path.to_string_lossy();
        let mut to_store = media.clone();
        to_store.external_subtitles.clear();
        let json = serde_json::to_string(&to_store).map_err(|e| e.to_string())?;
        self.conn
            .execute(
                UPSERT_SQL,
                params![
                    key.as_ref(),
                    media.size_bytes as i64,
                    media.mtime_secs,
                    CACHE_SCHEMA_VERSION,
                    json
                ],
            )
            .map_err(|e| format!("sqlite insert failed: {e}"))?;
        Ok(())
    }

    /// Persist a batch of borrowed media files inside a single SQLite transaction.
    /// This avoids one commit/fsync per file (a huge win on slow HDDs and network filesystems).
    pub fn put_batch(&mut self, items: &[&MediaFile]) -> Result<(), String> {
        if items.is_empty() {
            return Ok(());
        }
        self.write_batch(items.iter().copied())
    }

    /// Persist a batch of owned media files inside a single `BEGIN IMMEDIATE` transaction.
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
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| format!("sqlite transaction begin failed: {e}"))?;
        match self.write_batch_rows(items) {
            Ok(()) => self
                .conn
                .execute_batch("COMMIT")
                .map_err(|e| format!("sqlite transaction commit failed: {e}")),
            Err(err) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(err)
            }
        }
    }

    fn write_batch_rows<'a, I>(&self, items: I) -> Result<(), String>
    where
        I: IntoIterator<Item = &'a MediaFile>,
    {
        let mut stmt = self
            .conn
            .prepare_cached(UPSERT_SQL)
            .map_err(|e| format!("sqlite prepare failed: {e}"))?;
        for media in items {
            let key = media.path.to_string_lossy();
            let mut to_store = media.clone();
            to_store.external_subtitles.clear();
            let json = serde_json::to_string(&to_store).map_err(|e| e.to_string())?;
            stmt.execute(params![
                key.as_ref(),
                media.size_bytes as i64,
                media.mtime_secs,
                CACHE_SCHEMA_VERSION,
                json
            ])
            .map_err(|e| format!("sqlite batch insert failed: {e}"))?;
        }
        Ok(())
    }

    pub fn invalidate(&self, path: &Path) -> Result<(), String> {
        let key = path.to_string_lossy();
        self.conn
            .execute(
                "DELETE FROM media_cache WHERE path = ?1",
                params![key.as_ref()],
            )
            .map_err(|e| format!("sqlite delete failed: {e}"))?;
        Ok(())
    }

    pub fn default_cache_path() -> PathBuf {
        dirs::cache_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("muxdesk")
            .join("metadata_v1.sqlite")
    }
}
