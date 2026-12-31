#[cfg(unix)]
#[test]
fn build_backup_path_preserves_non_utf8_names() {
    use std::ffi::OsString;
    use std::fs;
    use std::os::unix::ffi::OsStringExt;
    use std::path::PathBuf;

    let dir = std::env::temp_dir().join(format!(
        "muxdesk_backup_non_utf8_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    let mut raw_name = b"video-".to_vec();
    raw_name.push(0xFF);
    raw_name.extend_from_slice(b".mkv");
    let source: PathBuf = dir.join(OsString::from_vec(raw_name.clone()));
    fs::write(&source, b"data").unwrap();
    let backup = muxdesk_core::remux::build_backup_path(&source).expect("backup path");
    let mut expected = raw_name;
    expected.extend_from_slice(b".bak");
    assert_eq!(
        backup.file_name().unwrap().as_encoded_bytes(),
        expected.as_slice(),
        "non-UTF-8 file name must not go through display()"
    );
    let _ = fs::remove_dir_all(&dir);
}
