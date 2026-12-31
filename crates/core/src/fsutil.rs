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

/// Fourth field of the marker when the replacement is an MP4 beside the source instead
/// of a file with its name. Versions without that feature ignore it.
const CONVERTED_TO_MP4: &str = "mp4";

struct Marker {
    replacement: FileFingerprint,
    converted: bool,
}

fn read_marker(backup: &Path) -> Result<Option<Marker>, String> {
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
        let converted = match parts.next() {
            None => false,
            Some(CONVERTED_TO_MP4) => true,
            Some(_) => return None,
        };
        Some(Marker {
            replacement: FileFingerprint {
                size,
                mtime_secs,
                mtime_nanos,
            },
            converted,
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
        Ok(Some(marker)) => (
            marker.replacement.mtime_secs,
            marker.replacement.mtime_nanos,
        ),
        _ => (0, 0),
    }
}

/// Splits `name.ext.bak[.N]` into the source path and `N`, which is 0 without a number.
pub(crate) fn split_backup_path(backup: &Path) -> Option<(PathBuf, u32)> {
    let suffix = backup.extension()?;
    let (number, unnumbered) = if suffix == "bak" {
        (0, backup.to_path_buf())
    } else {
        let number = suffix.to_str()?.parse().ok()?;
        (number, backup.with_extension(""))
    };
    (unnumbered.extension()? == "bak").then(|| (unnumbered.with_extension(""), number))
}

/// The MP4 that took the place of this backup, when the container changed.
pub(crate) fn converted_output(backup: &Path) -> Option<PathBuf> {
    let marker = read_marker(backup).ok()??;
    let (source, _) = split_backup_path(backup)?;
    marker
        .converted
        .then(|| source.with_extension(CONVERTED_TO_MP4))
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

/// Rename that fails with `AlreadyExists` instead of replacing `to`, decided by the
/// system in one step. Both paths are in the same folder.
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    match rename_new_atomic(from, to) {
        // NFS and others have no such rename, but they do have hard links, which never
        // replace a file either. For a moment the content has both names.
        #[cfg(unix)]
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => rename_by_link(from, to),
        result => result,
    }
}

#[cfg(unix)]
fn rename_by_link(from: &Path, to: &Path) -> io::Result<()> {
    fs::hard_link(from, to)?;
    fs::remove_file(from).inspect_err(|_| {
        let _ = fs::remove_file(to);
    })
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn rename_new_atomic(from: &Path, to: &Path) -> io::Result<()> {
    use std::ffi::{CString, c_long};
    use std::os::unix::ffi::OsStrExt;
    // `renameat2` by number: not every C library this is built with has the function.
    #[cfg(target_arch = "x86_64")]
    const RENAMEAT2: c_long = 316;
    #[cfg(target_arch = "aarch64")]
    const RENAMEAT2: c_long = 276;
    const AT_FDCWD: c_long = -100;
    const RENAME_NOREPLACE: c_long = 1;
    unsafe extern "C" {
        fn syscall(number: c_long, ...) -> c_long;
    }
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both paths are NUL-terminated and outlive the call.
    let result = unsafe {
        syscall(
            RENAMEAT2,
            AT_FDCWD,
            from.as_ptr(),
            AT_FDCWD,
            to.as_ptr(),
            RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(windows)]
fn rename_new_atomic(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    // `canonicalize` gives the form of the path without a length limit.
    let wide = |path: &Path| -> io::Result<Vec<u16>> {
        let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        let full = fs::canonicalize(folder_of(path))?.join(name);
        Ok(full.as_os_str().encode_wide().chain([0]).collect())
    };
    let (from, to) = (wide(from)?, wide(to)?);
    // `fs::rename` replaces the target; without flags this call does not.
    // SAFETY: both paths are NUL-terminated and outlive the call.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(any(
    windows,
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
)))]
fn rename_new_atomic(_from: &Path, _to: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

fn folder_of(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// Make the renames of a folder survive a power cut. Windows cannot open folders and
/// not every filesystem supports it.
fn sync_folder_of(path: &Path) {
    #[cfg(unix)]
    let _ = fs::File::open(folder_of(path)).and_then(|dir| dir.sync_all());
    #[cfg(not(unix))]
    let _ = path;
}

fn already_exists(path: &Path) -> String {
    tr!(
        "ya existe {}; no se sobrescribe",
        "{} already exists; it is not overwritten",
        path.display()
    )
}

/// Replace `source` (movie.mkv) with the validated `temp`, installed as `output`
/// (movie.mp4), and return the backup.
///
/// What is on disk after each step, and so after a crash or a power cut there. The
/// original content is always whole under one of its two names:
///
/// 1. The new file reaches the disk: movie.mkv + temporary file.
/// 2. The marker of the coming backup: the same. A marker without a backup is ignored.
/// 3. temporary file -> movie.mp4: movie.mkv + movie.mp4.
/// 4. movie.mkv -> movie.mkv.bak: movie.mp4 + movie.mkv.bak + marker. Finished; undo works.
/// 5. Only without backup: movie.mkv.bak is deleted, then its marker. The original goes
///    once movie.mp4 is validated, on the disk and in place.
///
/// Steps 3 and 4 never replace a file, even one that appeared a moment ago. When one
/// fails, the earlier ones are undone.
pub(crate) fn install_converted_file(
    source: &Path,
    temp: &Path,
    output: &Path,
    keep_backup: bool,
) -> Result<Option<PathBuf>, String> {
    let original = fingerprint(source)?;
    fs::OpenOptions::new()
        .write(true)
        .open(temp)
        .and_then(|file| file.sync_all())
        .map_err(|e| {
            tr!(
                "no se pudo guardar en el disco el archivo nuevo: {e}",
                "could not flush the new file to disk: {e}"
            )
        })?;
    copy_access(source, temp);
    let installed = fingerprint(temp)?;
    let backup = build_backup_path(source)?;
    let marker = replacement_marker_path(&backup);
    let content = format!(
        "{} {} {} {CONVERTED_TO_MP4}\n",
        installed.size, installed.mtime_secs, installed.mtime_nanos
    );
    write_atomic(&marker, content.as_bytes(), false).map_err(|e| {
        tr!(
            "no se pudo guardar la huella del reemplazo: {e}",
            "could not save the replacement fingerprint: {e}"
        )
    })?;

    if let Err(e) = rename_new(temp, output) {
        let _ = fs::remove_file(&marker);
        return Err(if e.kind() == io::ErrorKind::AlreadyExists {
            already_exists(output)
        } else {
            tr!(
                "no se pudo instalar el archivo nuevo: {e}",
                "could not install the new file: {e}"
            )
        });
    }
    sync_folder_of(output);

    let moved = fingerprint(output)
        .and_then(|now| {
            if now == installed {
                Ok(())
            } else {
                Err(tr!(
                    "{} cambió mientras se instalaba",
                    "{} changed while it was being installed",
                    output.display()
                ))
            }
        })
        .and_then(|()| {
            rename_new(source, &backup).map_err(|e| {
                tr!(
                    "no se pudo mover el original a backup {}: {e}",
                    "could not move the original to backup {}: {e}",
                    backup.display()
                )
            })
        })
        .and_then(|()| {
            if fingerprint(&backup).as_ref() == Ok(&original) {
                return Ok(());
            }
            let _ = rename_new(&backup, source);
            Err(ts!(
                "el original cambió durante el reemplazo",
                "the original changed during the replacement"
            )
            .to_string())
        });
    if let Err(e) = moved {
        // If the original could not go back to its name, it stays a backup with marker.
        if !backup.exists() {
            let _ = fs::remove_file(&marker);
        }
        if fs::symlink_metadata(source).is_ok() && fingerprint(output).as_ref() == Ok(&installed) {
            let _ = fs::remove_file(output);
        }
        return Err(e);
    }
    sync_folder_of(output);

    if keep_backup || fs::remove_file(&backup).is_err() {
        return Ok(Some(backup));
    }
    let _ = fs::remove_file(&marker);
    Ok(None)
}

/// Undo `install_converted_file`: movie.mkv.bak -> movie.mkv, then movie.mp4 is deleted,
/// then the marker. A crash in between leaves movie.mkv whole beside movie.mp4.
fn rollback_converted_file(
    source: &Path,
    output: &Path,
    backup: &Path,
    installed: FileFingerprint,
) -> Result<(), String> {
    let has_output = fs::symlink_metadata(output).is_ok();
    let check_output = || {
        if fingerprint(output)? == installed {
            return Ok(());
        }
        Err(tr!(
            "{} cambió después de crearlo; rollback rechazado para no borrar cambios. Muévelo o cámbiale el nombre para recuperar el original",
            "{} changed after it was made; rollback refused so no changes are lost. Move or rename it to get the original back",
            output.display()
        ))
    };
    if has_output {
        check_output()?;
    }
    rename_new(backup, source).map_err(|e| {
        if e.kind() == io::ErrorKind::AlreadyExists {
            already_exists(source)
        } else {
            tr!(
                "no se pudo restaurar el backup: {e}",
                "could not restore the backup: {e}"
            )
        }
    })?;
    sync_folder_of(source);
    if has_output {
        let removed = check_output().and_then(|()| {
            fs::remove_file(output).map_err(|e| {
                tr!(
                    "no se pudo borrar {}: {e}",
                    "could not delete {}: {e}",
                    output.display()
                )
            })
        });
        if let Err(e) = removed {
            let _ = rename_new(source, backup);
            return Err(e);
        }
    }
    let _ = fs::remove_file(replacement_marker_path(backup));
    Ok(())
}

pub(crate) fn rollback_backup(original: &Path, backup: &Path) -> Result<(), String> {
    if !backup.exists() {
        return Err(tr!(
            "no existe copia de seguridad en {}",
            "no backup exists at {}",
            backup.display()
        ));
    }
    // The name of the backup says where it goes, also when `original` is the MP4.
    if let Ok(Some(marker)) = read_marker(backup)
        && marker.converted
        && let Some((source, _)) = split_backup_path(backup)
    {
        let output = source.with_extension(CONVERTED_TO_MP4);
        return rollback_converted_file(&source, &output, backup, marker.replacement);
    }
    if original.exists() {
        let expected = read_marker(backup)?.ok_or_else(|| {
            tr!(
                "no se encontró la huella del remux para {}; no se puede verificar si el archivo actual cambió y se rechaza el rollback", "no remux fingerprint found for {}; cannot verify whether the current file changed, so the rollback is refused",
                backup.display()
            )
        })?;
        let actual = fingerprint(original)?;
        if actual != expected.replacement {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renaming_to_a_new_name_never_replaces_a_file() {
        let dir = std::env::temp_dir().join(format!("muxdesk_rename_{}", unique_suffix()));
        fs::create_dir_all(&dir).unwrap();
        let (from, to) = (dir.join("a"), dir.join("b"));
        let ways: &[fn(&Path, &Path) -> io::Result<()>] = &[
            rename_new,
            #[cfg(unix)]
            rename_by_link,
            #[cfg(any(windows, all(target_os = "linux", target_arch = "x86_64")))]
            rename_new_atomic,
        ];
        for rename in ways {
            fs::write(&from, "new").unwrap();
            fs::write(&to, "old").unwrap();
            let err = rename(&from, &to).expect_err("the target exists");
            assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(fs::read(&from).unwrap(), b"new");
            assert_eq!(fs::read(&to).unwrap(), b"old");
            fs::remove_file(&to).unwrap();
            rename(&from, &to).unwrap();
            assert!(!from.exists());
            assert_eq!(fs::read(&to).unwrap(), b"new");
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
