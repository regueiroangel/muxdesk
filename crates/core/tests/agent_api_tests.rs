//! Single-file scans and the backup API used by the command line and the MCP server.

use muxdesk_core::{
    MetadataCache, ScanOptions, find_all_backups, find_backups, prune_backup, scan_directory,
    scan_path,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("muxdesk_agent_{label}_{}_{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn write(&self, name: &str, content: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).expect("create parent");
        fs::write(&path, content).expect("write");
        path
    }

    fn video(&self, name: &str) -> PathBuf {
        let path = self.write(name, "");
        let status = Command::new("ffmpeg")
            .args("-y -loglevel error -f lavfi -i color=s=64x64:d=0.2:r=10".split(' '))
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
            .arg(&path)
            .status()
            .expect("spawn ffmpeg");
        assert!(status.success());
        path
    }

    /// A backup whose replacement was installed at `installed` seconds.
    fn backup(&self, name: &str, installed: u64) -> PathBuf {
        self.write(
            &format!("{name}.rollback-meta"),
            &format!("1 {installed} 0\n"),
        );
        self.write(name, "backup")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn options(recursive: bool) -> ScanOptions {
    ScanOptions {
        recursive,
        use_cache: false,
        ..Default::default()
    }
}

fn names(paths: impl IntoIterator<Item = PathBuf>) -> Vec<String> {
    paths
        .into_iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn non_recursive_scan_ignores_videos_in_subfolders_but_sees_their_subtitles() {
    let tmp = TempDir::new("depth");
    tmp.video("Movie.mkv");
    tmp.video("Extras/Making of.mkv");
    tmp.write("Subs/Movie.en.srt", "");

    let flat = scan_directory(&tmp.0, &options(false), None, None, None);
    assert_eq!(
        names(flat.files.iter().map(|f| f.path.clone())),
        ["Movie.mkv"]
    );
    assert_eq!(flat.files[0].external_subtitles.len(), 1);

    let deep = scan_directory(&tmp.0, &options(true), None, None, None);
    assert_eq!(deep.files.len(), 2);
}

#[test]
fn single_file_scan_matches_the_folder_scan() {
    let tmp = TempDir::new("single");
    let video = tmp.video("Movie.mkv");
    tmp.video("Other.mkv");
    tmp.write("Movie.es.srt", "");
    tmp.write("Subs/Movie.en.srt", "");
    tmp.write("Other.en.srt", "");

    let one = scan_path(&video, &options(true), None, None, None);
    assert!(one.errors.is_empty(), "{:?}", one.errors);
    assert_eq!(one.root, video);
    assert_eq!(one.files.len(), 1);
    let subs: Vec<_> = one.files[0]
        .external_subtitles
        .iter()
        .map(|s| s.path.clone())
        .collect();
    assert_eq!(names(subs), ["Movie.en.srt", "Movie.es.srt"]);

    let folder = scan_path(&tmp.0, &options(true), None, None, None);
    assert_eq!(folder.files.len(), 2);
    assert_eq!(folder.files[0], one.files[0]);
}

#[test]
fn single_file_scan_reuses_the_cache() {
    let tmp = TempDir::new("cache");
    let video = tmp.video("Movie.mkv");
    let cache = MetadataCache::open_in_memory().unwrap();
    let options = ScanOptions::default();
    let cold = scan_path(&video, &options, Some(&cache), None, None);
    assert_eq!(cold.cache_hits, 0);
    let warm = scan_path(&video, &options, Some(&cache), None, None);
    assert_eq!((warm.cache_hits, warm.files.len()), (1, 1));
}

#[test]
fn single_file_scan_reports_what_it_cannot_read() {
    let tmp = TempDir::new("invalid");
    let text = tmp.write("notes.txt", "hello");
    for path in [text, tmp.0.join("missing.mkv")] {
        let res = scan_path(&path, &options(true), None, None, None);
        assert!(res.files.is_empty());
        assert_eq!(res.errors.len(), 1, "{}", path.display());
        assert_eq!(res.errors[0].0, path);
    }
}

#[test]
fn backups_are_found_by_folder_by_video_and_by_backup() {
    let tmp = TempDir::new("find");
    let movie = tmp.write("Movie.mkv", "clean");
    let first = tmp.backup("Movie.mkv.bak", 100);
    let second = tmp.backup("Movie.mkv.bak.1", 200);
    let nested = tmp.backup("Season 1/Show.mkv.bak", 100);
    // Not ours: no fingerprint, or a fingerprint without its backup.
    tmp.write("Foreign.mkv.bak", "x");
    tmp.write("Gone.mkv.bak.rollback-meta", "1 1 1\n");

    let backups = |list: Vec<muxdesk_core::BackupEntry>| -> Vec<PathBuf> {
        list.into_iter().map(|b| b.backup).collect()
    };
    let newest = backups(find_backups(&tmp.0, true));
    assert_eq!(newest, [second.clone(), nested.clone()]);
    assert_eq!(backups(find_backups(&tmp.0, false)), newest[..1]);
    let all = backups(find_all_backups(&tmp.0, true));
    assert_eq!(all, [first.clone(), second.clone(), nested]);

    let entry = &find_backups(&movie, true)[0];
    assert_eq!((&entry.original, &entry.backup), (&movie, &second));
    assert_eq!(entry.size_bytes, 6);
    assert_eq!(find_all_backups(&movie, true).len(), 2);
    assert_eq!(backups(find_backups(&first, true)), [first]);
    assert!(find_backups(&tmp.0.join("Foreign.mkv.bak"), true).is_empty());
}

#[test]
fn a_reused_backup_number_does_not_hide_the_newest_copy() {
    // `.bak` was pruned while `.bak.1` stayed, and the next remux took `.bak` again.
    let tmp = TempDir::new("reused");
    let movie = tmp.write("Movie.mkv", "clean");
    tmp.backup("Movie.mkv.bak.1", 200);
    let newest = tmp.backup("Movie.mkv.bak", 300);
    assert_eq!(find_backups(&movie, true)[0].backup, newest);
}

#[test]
fn prune_deletes_only_managed_backups_and_never_the_last_copy() {
    let tmp = TempDir::new("prune");
    let movie = tmp.write("Movie.mkv", "clean");
    let backup = tmp.backup("Movie.mkv.bak", 100);
    let entry = find_backups(&movie, true).remove(0);

    let mut foreign = entry.clone();
    foreign.meta_path = tmp.0.join("elsewhere.rollback-meta");
    assert!(prune_backup(&foreign).is_err());
    assert!(backup.exists());

    fs::rename(&movie, tmp.0.join("away")).unwrap();
    assert!(prune_backup(&entry).is_err());
    assert!(backup.exists(), "the only copy left must survive");
    fs::rename(tmp.0.join("away"), &movie).unwrap();

    assert_eq!(prune_backup(&entry), Ok(6));
    assert!(!backup.exists() && !entry.meta_path.exists() && movie.exists());
    assert!(prune_backup(&entry).is_err());
    assert!(find_all_backups(&tmp.0, true).is_empty());
}

#[cfg(unix)]
#[test]
fn backups_of_files_with_odd_names_are_found() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let tmp = TempDir::new("odd");
    let name = |suffix: &[u8]| {
        tmp.0
            .join(OsStr::from_bytes(&[b"v\xFF.mkv", suffix].concat()))
    };
    fs::write(name(b""), "clean").unwrap();
    fs::write(name(b".bak"), "backup").unwrap();
    fs::write(name(b".bak.rollback-meta"), "5 1 0\n").unwrap();
    let found = find_backups(Path::new(&tmp.0), true);
    assert_eq!(found[0].original, name(b""));
}
