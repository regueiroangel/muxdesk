use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileFingerprint {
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
    Err(format!(
        "no se pudo crear una ruta de copia de seguridad libre para {} tras 1000 intentos",
        source.display()
    ))
}

fn replacement_marker_path(backup: &Path) -> PathBuf {
    let mut name: OsString = backup.as_os_str().to_os_string();
    name.push(".rollback-meta");
    PathBuf::from(name)
}

fn fingerprint(path: &Path) -> Result<FileFingerprint, String> {
    let meta = fs::metadata(path)
        .map_err(|e| format!("no se pudo leer metadatos de {}: {e}", path.display()))?;
    let modified = meta
        .modified()
        .map_err(|e| format!("no se pudo leer mtime de {}: {e}", path.display()))?;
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
    fs::write(&marker, content)
        .map_err(|e| format!("no se pudo guardar la huella del reemplazo: {e}"))
}

fn read_marker(backup: &Path) -> Result<Option<FileFingerprint>, String> {
    let marker = replacement_marker_path(backup);
    let raw = match fs::read_to_string(&marker) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(format!(
                "no se pudo leer la huella del reemplazo {}: {e}",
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
    parsed
        .map(Some)
        .ok_or_else(|| format!("huella de reemplazo corrupta en {}", marker.display()))
}

fn undo_install(original: &Path, backup: &Path, temp_output: &Path) {
    if original.exists() {
        let _ = fs::rename(original, temp_output);
    }
    let _ = fs::rename(backup, original);
}

pub(crate) fn safe_replace_file(
    original: &Path,
    temp_output: &Path,
    keep_backup: bool,
) -> Result<Option<PathBuf>, String> {
    let backup = build_backup_path(original)?;
    fs::rename(original, &backup).map_err(|e| {
        format!(
            "no se pudo mover el original a backup {}: {e}",
            backup.display()
        )
    })?;

    if let Err(e) = fs::rename(temp_output, original) {
        let _ = fs::rename(&backup, original);
        return Err(format!("no se pudo instalar el archivo nuevo: {e}"));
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
        return Err(format!(
            "no existe copia de seguridad en {}",
            backup.display()
        ));
    }
    if original.exists() {
        let expected = read_marker(backup)?.ok_or_else(|| {
            format!(
                "no se encontró la huella del remux para {}; no se puede verificar si el archivo actual cambió y se rechaza el rollback",
                backup.display()
            )
        })?;
        let actual = fingerprint(original)?;
        if actual != expected {
            return Err(
                "el archivo actual cambió después del remux; rollback rechazado para no borrar cambios"
                    .to_string(),
            );
        }
    }
    let discarded = crate::remux::build_temp_path(original);
    if original.exists() {
        fs::rename(original, &discarded)
            .map_err(|e| format!("no se pudo apartar el archivo actual: {e}"))?;
    }
    if let Err(e) = fs::rename(backup, original) {
        if discarded.exists() {
            let _ = fs::rename(&discarded, original);
        }
        return Err(format!("no se pudo restaurar el backup: {e}"));
    }
    if discarded.exists() {
        let _ = fs::remove_file(&discarded);
    }
    let marker = replacement_marker_path(backup);
    let _ = fs::remove_file(&marker);
    Ok(())
}
