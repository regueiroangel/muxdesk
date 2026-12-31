//! `MUXDESK_CONFIG_DIR` is process-wide, so this file holds a single test.

use muxdesk_core::{
    JellyfinConfig, jellyfin_config_path, load_jellyfin_config, save_jellyfin_config,
};
use std::fs;

#[test]
fn config_dir_override_holds_an_atomically_saved_config() {
    let dir = std::env::temp_dir().join(format!("muxdesk_jf_dir_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    // SAFETY: this binary runs one test, so no other thread reads the environment.
    unsafe { std::env::set_var("MUXDESK_CONFIG_DIR", "") };
    assert_ne!(
        jellyfin_config_path(),
        Some("jellyfin.toml".into()),
        "an empty value must not point at the current folder"
    );
    unsafe { std::env::set_var("MUXDESK_CONFIG_DIR", &dir) };
    let path = dir.join("jellyfin.toml");
    assert_eq!(jellyfin_config_path().as_ref(), Some(&path));

    // The folder does not exist yet, and the second save replaces the first.
    for key in ["first-key", "second"] {
        let config = JellyfinConfig {
            enabled: true,
            base_url: "http://nas:8096".into(),
            api_key: key.into(),
            library_id: None,
        };
        save_jellyfin_config(&config).expect("save");
        assert_eq!(load_jellyfin_config(), config);
    }
    let names: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, ["jellyfin.toml"], "no temporary file may stay");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    fs::remove_dir_all(&dir).unwrap();
}
