use crate::{tr, ts};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// `pid.nanos.counter`: distinct for every temporary file, even when several
/// workers ask for one within the same clock tick.
pub(crate) fn unique_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let count = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{}.{nanos}.{count}", std::process::id())
}

/// Write `path` through a new temporary file beside it and a rename, so readers and
/// crashes only ever see the old or the new content. `private` makes the file readable
/// by its owner only; otherwise a replaced file keeps its permissions and owner.
pub(crate) fn write_atomic(path: &Path, content: &[u8], private: bool) -> io::Result<()> {
    let temp = path.with_file_name(format!(".muxdesk.tmp.{}", unique_suffix()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    // Before writing, so the content is never more readable than the original was.
    if !private {
        copy_access(path, &temp);
    }
    let result = file
        .write_all(content)
        .and_then(|()| file.sync_all())
        .and_then(|()| {
            drop(file);
            // Also replaces an existing file on Windows.
            fs::rename(&temp, path)
        });
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileFingerprint {
    size: u64,
    mtime_secs: u64,
    mtime_nanos: u32,
}

pub(crate) fn build_backup_path(source: &Path) -> Result<PathBuf, String> {
    for attempt in 0..1000u32 {
        let mut name: OsString = source.as_os_str().to_os_string();
        if attempt == 0 {
            name.push(".bak");
        } else {
            name.push(format!(".bak.{attempt}"));
        }
        let candidate = PathBuf::from(name);
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(tr!(
        "no se pudo crear una ruta de copia de seguridad libre para {} tras 1000 intentos",
        "could not find a free backup path for {} after 1000 attempts",
        source.display()
    ))
}

pub(crate) fn replacement_marker_path(backup: &Path) -> PathBuf {
    let mut name: OsString = backup.as_os_str().to_os_string();
    name.push(".rollback-meta");
    PathBuf::from(name)
}

pub(crate) fn fingerprint(path: &Path) -> Result<FileFingerprint, String> {
    let meta = fs::metadata(path).map_err(|e| {
        tr!(
            "no se pudo leer metadatos de {}: {e}",
            "could not read metadata of {}: {e}",
            path.display()
        )
    })?;
    let modified = meta.modified().map_err(|e| {
        tr!(
            "no se pudo leer mtime de {}: {e}",
            "could not read mtime of {}: {e}",
            path.display()
        )
    })?;
    let since_epoch = modified.duration_since(UNIX_EPOCH).unwrap_or_default();
    Ok(FileFingerprint {
        size: meta.len(),
        mtime_secs: since_epoch.as_secs(),
        mtime_nanos: since_epoch.subsec_nanos(),
    })
}

fn write_marker(backup: &Path, fp: FileFingerprint) -> Result<(), String> {
    let marker = replacement_marker_path(backup);
    let content = format!("{} {} {}\n", fp.size, fp.mtime_secs, fp.mtime_nanos);
    fs::write(&marker, content).map_err(|e| {
        tr!(
            "no se pudo guardar la huella del reemplazo: {e}",
            "could not save the replacement fingerprint: {e}"
        )
    })
}

fn read_marker(backup: &Path) -> Result<Option<FileFingerprint>, String> {
    let marker = replacement_marker_path(backup);
    let raw = match fs::read_to_string(&marker) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(tr!(
                "no se pudo leer la huella del reemplazo {}: {e}",
                "could not read the replacement fingerprint {}: {e}",
                marker.display()
            ));
        }
    };
    let mut parts = raw.split_whitespace();
    let parsed = (|| {
        let size = parts.next()?.parse::<u64>().ok()?;
        let mtime_secs = parts.next()?.parse::<u64>().ok()?;
        let mtime_nanos = parts.next()?.parse::<u32>().ok()?;
        Some(FileFingerprint {
            size,
            mtime_secs,
            mtime_nanos,
        })
    })();
    parsed.map(Some).ok_or_else(|| {
        tr!(
            "huella de reemplazo corrupta en {}",
            "corrupt replacement fingerprint in {}",
            marker.display()
        )
    })
}

/// When the file that replaced this backup was written, as recorded at that moment.
/// Backup numbers get reused after a cleanup, so they do not tell which is newer.
pub(crate) fn replaced_at(backup: &Path) -> (u64, u32) {
    match read_marker(backup) {
        Ok(Some(fp)) => (fp.mtime_secs, fp.mtime_nanos),
        _ => (0, 0),
    }
}

fn undo_install(original: &Path, backup: &Path, temp_output: &Path) {
    if original.exists() {
        let _ = fs::rename(original, temp_output);
    }
    let _ = fs::rename(backup, original);
}

/// Give the new file the permissions and, when allowed, the owner of the original,
/// so a media server keeps reading it. Best effort: the content matters more.
fn copy_access(original: &Path, new_file: &Path) {
    let Ok(meta) = fs::metadata(original) else {
        return;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = std::os::unix::fs::chown(new_file, Some(meta.uid()), Some(meta.gid()));
    }
    let _ = fs::set_permissions(new_file, meta.permissions());
}

pub(crate) fn safe_replace_file(
    original: &Path,
    temp_output: &Path,
    keep_backup: bool,
) -> Result<Option<PathBuf>, String> {
    let backup = build_backup_path(original)?;
    copy_access(original, temp_output);
    fs::rename(original, &backup).map_err(|e| {
        tr!(
            "no se pudo mover el original a backup {}: {e}",
            "could not move the original to backup {}: {e}",
            backup.display()
        )
    })?;

    if let Err(e) = fs::rename(temp_output, original) {
        let _ = fs::rename(&backup, original);
        return Err(tr!(
            "no se pudo instalar el archivo nuevo: {e}",
            "could not install the new file: {e}"
        ));
    }

    if keep_backup {
        let fp = match fingerprint(original) {
            Ok(fp) => fp,
            Err(e) => {
                undo_install(original, &backup, temp_output);
                return Err(e);
            }
        };
        if let Err(e) = write_marker(&backup, fp) {
            undo_install(original, &backup, temp_output);
            return Err(e);
        }
        Ok(Some(backup))
    } else {
        let marker = replacement_marker_path(&backup);
        let _ = fs::remove_file(&marker);
        let _ = fs::remove_file(&backup);
        Ok(None)
    }
}

pub(crate) fn rollback_backup(original: &Path, backup: &Path) -> Result<(), String> {
    if !backup.exists() {
        return Err(tr!(
            "no existe copia de seguridad en {}",
            "no backup exists at {}",
            backup.display()
        ));
    }
    if original.exists() {
        let expected = read_marker(backup)?.ok_or_else(|| {
            tr!(
                "no se encontró la huella del remux para {}; no se puede verificar si el archivo actual cambió y se rechaza el rollback", "no remux fingerprint found for {}; cannot verify whether the current file changed, so the rollback is refused",
                backup.display()
            )
        })?;
        let actual = fingerprint(original)?;
        if actual != expected {
            return Err(
                ts!("el archivo actual cambió después del remux; rollback rechazado para no borrar cambios", "the current file changed after the remux; rollback refused so no changes are lost")
                    .to_string(),
            );
        }
    }
    let discarded = crate::remux::build_temp_path(original);
    if original.exists() {
        fs::rename(original, &discarded).map_err(|e| {
            tr!(
                "no se pudo apartar el archivo actual: {e}",
                "could not move the current file aside: {e}"
            )
        })?;
    }
    if let Err(e) = fs::rename(backup, original) {
        if discarded.exists() {
            let _ = fs::rename(&discarded, original);
        }
        return Err(tr!(
            "no se pudo restaurar el backup: {e}",
            "could not restore the backup: {e}"
        ));
    }
    if discarded.exists() {
        let _ = fs::remove_file(&discarded);
    }
    let marker = replacement_marker_path(backup);
    let _ = fs::remove_file(&marker);
    Ok(())
}
