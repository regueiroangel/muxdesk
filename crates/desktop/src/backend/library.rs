//! Reading folders and judging what is in them: `muxdesk_core::{scanner, directplay}`.

use std::io;
use std::path::{Path, PathBuf};

use muxdesk_core::{DirectPlayProfile, ScanOptions, builtin_profiles, scan_directory};
use muxdesk_ui::model::*;
use muxdesk_ui::{Error, ErrorKind, Result};

use super::{Control, Open, Read, Service, adapt, lock};

/// The one `muxdesk-core` treats as "a normal TV". It goes first, which makes it the default.
const DEFAULT_PROFILE: &str = "generic_tv";

pub fn default_profiles() -> Vec<DirectPlayProfile> {
    let mut profiles = builtin_profiles();
    profiles.sort_by_key(|p| p.id != DEFAULT_PROFILE);
    profiles
}

pub fn profiles(s: &Service, lang: Lang) -> Vec<Profile> {
    s.speaking(lang, || {
        // The names of the built-in ones are written in the current language when they are made.
        let fresh = default_profiles();
        let mut profiles = lock(&s.profiles);
        for profile in profiles.iter_mut() {
            if let Some(named) = fresh.iter().find(|f| f.id == profile.id) {
                profile.clone_from(named);
            }
        }
        profiles
            .iter()
            .map(|p| Profile {
                id: p.id.clone(),
                name: p.name.clone(),
                description: p.description.clone(),
                custom: !fresh.iter().any(|f| f.id == p.id),
            })
            .collect()
    })
}

fn chosen(s: &Service, ask: &Ask) -> DirectPlayProfile {
    let profiles = lock(&s.profiles);
    let wanted = ask.profile.as_deref().unwrap_or(DEFAULT_PROFILE);
    profiles
        .iter()
        .find(|p| p.id == wanted)
        .unwrap_or(&profiles[0])
        .clone()
}

pub fn scan(s: &Service, path: &str, ask: &Ask, control: &Control) -> Result<Library> {
    let path = PathBuf::from(path);
    let info = path.metadata().map_err(|e| failure(&path, &e))?;
    // A video opens its folder, with it selected.
    let (root, wanted) = if info.is_dir() {
        (path, None)
    } else {
        let folder = path.parent().unwrap_or(Path::new("/")).to_path_buf();
        (folder, Some(path))
    };
    // A folder without permission would otherwise look like an empty one.
    root.read_dir().map_err(|e| failure(&root, &e))?;
    let result = scan_directory(
        &root,
        &ScanOptions::default(),
        s.cache.as_ref(),
        Some(control.flag()),
        Some(&|p| {
            control.progress(|| Progress {
                done: p.processed,
                total: (p.discovered > 0).then_some(p.discovered),
                fraction: None,
                item: Path::new(&p.current_file)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            });
        }),
    );
    if result.cancelled || control.cancelled() {
        return Err(ErrorKind::Cancelled.into());
    }
    let read = result
        .files
        .into_iter()
        .map(|m| (id_of(&m.path), Read::Media(Box::new(m))))
        .chain(
            result
                .errors
                .into_iter()
                .map(|(path, why)| (id_of(&path), Read::Broken(why))),
        )
        .collect();
    let opened = wanted.as_deref().map(id_of);
    let open = Open { files: read };
    let profile = chosen(s, ask);
    let files = s.speaking(ask.lang, || {
        open.files
            .iter()
            .map(|(id, read)| match read {
                Read::Media(media) => {
                    let verdict = adapt::verdict(media, &profile);
                    adapt::file(id, media, &root, verdict)
                }
                Read::Broken(why) => adapt::broken(id, &root, why),
            })
            .collect()
    });
    *lock(&s.open) = open;
    Ok(Library {
        folder: root.to_string_lossy().into_owned(),
        files,
        opened,
    })
}

pub fn evaluate(s: &Service, ask: &Ask) -> Vec<(FileId, Verdict)> {
    let profile = chosen(s, ask);
    s.speaking(ask.lang, || {
        lock(&s.open)
            .files
            .iter()
            .map(|(id, read)| {
                let verdict = match read {
                    Read::Media(media) => adapt::verdict(media, &profile),
                    Read::Broken(why) => adapt::unreadable(why),
                };
                (id.clone(), verdict)
            })
            .collect()
    })
}

/// Files are looked up by id, so a path that is not valid text still finds its file.
fn id_of(path: &Path) -> FileId {
    FileId(path.to_string_lossy().into_owned())
}

pub fn list_dir(path: Option<String>) -> Result<DirListing> {
    let path = path
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/"));
    let mut folders = Vec::new();
    let mut videos = 0;
    for entry in path.read_dir().map_err(|e| failure(&path, &e))? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let inside = entry.path();
        if inside.is_dir() {
            folders.push((name, inside.to_string_lossy().into_owned()));
        } else if inside
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(muxdesk_core::model::is_supported_video_ext)
        {
            videos += 1;
        }
    }
    folders.sort_by_key(|(name, _)| name.to_lowercase());
    Ok(DirListing {
        parent: path.parent().map(|p| p.to_string_lossy().into_owned()),
        path: path.to_string_lossy().into_owned(),
        folders,
        videos,
    })
}

fn failure(path: &Path, error: &io::Error) -> Error {
    let kind = match error.kind() {
        io::ErrorKind::NotFound => ErrorKind::NotFound,
        io::ErrorKind::PermissionDenied => ErrorKind::NotAllowed,
        _ => ErrorKind::Other,
    };
    Error::new(kind, format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn the_browser_shows_folders_and_counts_videos_never_the_other_way() {
        let dir = crate::real_library::TempDir::new("list_dir");
        fs::create_dir_all(dir.0.join("Films")).unwrap();
        fs::create_dir_all(dir.0.join(".hidden")).unwrap();
        fs::write(dir.0.join("movie.mkv"), b"x").unwrap();
        fs::write(dir.0.join("notes.txt"), b"x").unwrap();
        fs::write(dir.0.join(".cover.jpg"), b"x").unwrap();
        fs::write(dir.0.join("subtitle.spa.srt"), b"x").unwrap();

        let listing = list_dir(Some(dir.0.to_string_lossy().into_owned())).unwrap();
        let parent = dir.0.parent().map(|p| p.to_string_lossy().into_owned());
        assert_eq!(listing.parent, parent);
        assert_eq!(listing.folders.len(), 1);
        assert_eq!(listing.folders[0].0, "Films");
        assert_eq!(listing.videos, 1);
        // A video is never listed as a folder, and a folder is never counted as a video.
        assert!(
            !listing
                .folders
                .iter()
                .any(|(name, _)| name.contains("movie"))
        );
    }

    #[test]
    fn a_folder_that_is_not_there_says_so() {
        let error = list_dir(Some("/no/such/folder".to_owned())).unwrap_err();
        assert_eq!(error.kind, ErrorKind::NotFound);
    }
}
