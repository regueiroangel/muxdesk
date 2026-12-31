//! What is remembered between runs, and what is installed.
//!
//! The language goes where `muxdesk-core` keeps it, so every muxdesk program shares it. The rest is
//! this app's own: `desktop.toml`, next to it.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use muxdesk_core::{DirectPlayProfile, ToolAvailability, builtin_profiles, i18n};
use muxdesk_ui::model::*;
use muxdesk_ui::{Error, ErrorKind, Result};
use serde::{Deserialize, Serialize};

use super::{Service, lock};

/// `desktop.toml`. Anything missing or misspelt falls back to its default.
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    /// "system", "light" or "dark".
    theme: String,
    /// "series", "folder" or "none".
    group_by: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_folder: Option<String>,
}

pub fn core_lang(lang: Lang) -> i18n::Lang {
    match lang {
        Lang::En => i18n::Lang::En,
        Lang::Es => i18n::Lang::Es,
    }
}

/// Where settings are kept. Without a file (no home folder, tests) nothing is remembered.
pub struct Store {
    file: Option<PathBuf>,
    /// The language already on disk, or given for this run only.
    lang: Mutex<Lang>,
}

impl Store {
    pub fn new(file: Option<PathBuf>) -> Self {
        let lang = match i18n::lang() {
            i18n::Lang::En => Lang::En,
            i18n::Lang::Es => Lang::Es,
        };
        Self {
            file,
            lang: Mutex::new(lang),
        }
    }

    pub fn default_file() -> Option<PathBuf> {
        dirs::config_dir().map(|dir| dir.join("muxdesk").join("desktop.toml"))
    }

    pub fn load(&self) -> Settings {
        let text = self.file.as_ref().and_then(|p| fs::read_to_string(p).ok());
        let stored = text
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default();
        from_stored(stored, *lock(&self.lang))
    }

    pub fn save(&self, settings: &Settings) -> Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        let fail = |e: String| Error::new(ErrorKind::NotAllowed, e);
        // Also keeps two saves from writing at once.
        let mut lang = lock(&self.lang);
        if *lang != settings.lang {
            i18n::save_lang(core_lang(settings.lang)).map_err(fail)?;
            *lang = settings.lang;
        }
        write(file, &to_stored(settings)).map_err(fail)
    }
}

fn write(path: &Path, stored: &Stored) -> std::result::Result<(), String> {
    let text = toml::to_string_pretty(stored).map_err(|e| e.to_string())?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    // A crash half way must not leave half a file.
    let draft = path.with_extension("toml.new");
    fs::write(&draft, text).map_err(|e| e.to_string())?;
    fs::rename(&draft, path).map_err(|e| e.to_string())
}

fn from_stored(stored: Stored, lang: Lang) -> Settings {
    Settings {
        lang,
        theme: match stored.theme.as_str() {
            "light" => Theme::Light,
            "dark" => Theme::Dark,
            _ => Theme::System,
        },
        group_by: match stored.group_by.as_str() {
            "folder" => GroupBy::Folder,
            "none" => GroupBy::Nothing,
            _ => GroupBy::Series,
        },
        profile: stored.profile,
        last_folder: stored.last_folder,
    }
}

fn to_stored(settings: &Settings) -> Stored {
    Stored {
        theme: match settings.theme {
            Theme::System => "system",
            Theme::Light => "light",
            Theme::Dark => "dark",
        }
        .to_owned(),
        group_by: match settings.group_by {
            GroupBy::Series => "series",
            GroupBy::Folder => "folder",
            GroupBy::Nothing => "none",
        }
        .to_owned(),
        profile: settings.profile.clone(),
        last_folder: settings.last_folder.clone(),
    }
}

pub fn tools() -> Tools {
    let found = ToolAvailability::detect_fast();
    Tools {
        ffmpeg: found.ffmpeg.available,
        ffprobe: found.ffprobe.available,
        mkvmerge: found.mkvmerge.available,
        alass: found.alass.available,
    }
}

/// Reads a device profile out of the text of a TOML or JSON file. It answers with why it cannot,
/// because a custom profile that cannot be read is the person's own file.
pub fn add_profile(s: &Service, text: &str) -> Result<Profile> {
    let text = text.trim();
    if text.is_empty() {
        return Err(Error::new(
            ErrorKind::Unreadable,
            "the profile file is empty",
        ));
    }
    let profile = serde_json::from_str::<DirectPlayProfile>(text).or_else(|json| {
        toml::from_str::<DirectPlayProfile>(text).map_err(|toml| {
            Error::new(
                ErrorKind::Unreadable,
                format!("invalid profile JSON: {json}; invalid profile TOML: {toml}"),
            )
        })
    })?;
    if profile.name.trim().is_empty() {
        return Err(Error::new(
            ErrorKind::Unreadable,
            format!("profile {}: it has no name", profile.id),
        ));
    }
    if is_builtin(&profile.id) {
        return Err(Error::new(
            ErrorKind::Other,
            format!(
                "the id {} belongs to a built-in device: give the file another id",
                profile.id
            ),
        ));
    }
    {
        let mut profiles = lock(&s.profiles);
        // The same id again replaces the old one, so a fixed file can be read twice.
        match profiles.iter_mut().find(|p| p.id == profile.id) {
            Some(old) => *old = profile.clone(),
            None => profiles.push(profile.clone()),
        }
    }
    Ok(Profile {
        id: profile.id.clone(),
        name: profile.name.clone(),
        description: profile.description.clone(),
        custom: true,
    })
}

fn is_builtin(id: &str) -> bool {
    builtin_profiles().iter().any(|p| p.id == id)
}

/// Takes a device the person added away. The next [`super::library::profiles`] answer no longer
/// has it, and if it was the chosen one, the interface picks the first device again.
pub fn remove_profile(s: &Service, id: &str) -> Result<()> {
    let mut profiles = lock(&s.profiles);
    let at = profiles
        .iter()
        .position(|p| p.id == id)
        .ok_or(ErrorKind::NotFound)?;
    if is_builtin(id) {
        return Err(ErrorKind::NotAllowed.into());
    }
    profiles.remove(at);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_round_trip_and_a_broken_file() {
        let settings = Settings {
            lang: Lang::Es,
            theme: Theme::Dark,
            group_by: GroupBy::Folder,
            profile: Some("generic_tv".to_owned()),
            last_folder: Some("/srv/media".to_owned()),
        };
        let dir = crate::real_library::TempDir::new("settings");
        let store = Store {
            file: Some(dir.0.join("muxdesk/desktop.toml")),
            lang: Mutex::new(Lang::Es),
        };
        store.save(&settings).unwrap();
        assert_eq!(store.load(), settings);

        let odd = "theme = \"pink\"\nunknown = 3";
        fs::write(store.file.as_ref().unwrap(), odd).unwrap();
        assert_eq!(store.load().theme, Theme::System);
        assert_eq!(store.load().group_by, GroupBy::Series);
    }

    fn service() -> Service {
        Service {
            cache: None,
            open: Mutex::default(),
            profiles: Mutex::new(crate::backend::library::default_profiles()),
            jobs: Mutex::default(),
            settings: Store::new(None),
            plans: Mutex::default(),
            runs: Mutex::default(),
            root: Mutex::default(),
            writing: std::sync::atomic::AtomicBool::new(false),
        }
    }

    #[test]
    fn a_profile_file_is_read_and_can_be_taken_back() {
        let s = service();
        let toml_text = "id = \"my_projector\"\nname = \"My projector\"\n".to_owned()
            + "containers = [\"mp4\"]\nvideo_codecs = [\"h264\"]\nmax_video_bit_depth = 8\n"
            + "allow_hdr = false\naudio_codecs = [\"aac\"]\nmax_audio_channels = 2\n"
            + "subtitle_codecs = [\"subrip\"]\n";
        let added = add_profile(&s, &toml_text).unwrap();
        assert_eq!(added.id, "my_projector");
        assert!(added.custom);
        assert!(lock(&s.profiles).iter().any(|p| p.id == "my_projector"));

        // JSON is fine too, and the same id again replaces the old one.
        let json_text = r#"{"id": "my_projector", "name": "Projector v2", "containers": ["mp4"], "video_codecs": ["h264"], "max_video_bit_depth": 8, "allow_hdr": false, "audio_codecs": ["aac"], "max_audio_channels": 2, "subtitle_codecs": ["subrip"]}"#.to_owned();
        let again = add_profile(&s, &json_text).unwrap();
        assert_eq!(again.name, "Projector v2");
        assert_eq!(
            lock(&s.profiles)
                .iter()
                .filter(|p| p.id == "my_projector")
                .count(),
            1
        );

        remove_profile(&s, "my_projector").unwrap();
        assert!(!lock(&s.profiles).iter().any(|p| p.id == "my_projector"));
        assert_eq!(
            remove_profile(&s, "no_such_device").unwrap_err().kind,
            ErrorKind::NotFound
        );
        // A built-in device cannot be covered or taken away.
        let own = &builtin_profiles()[0].id;
        let covering = add_profile(&s, &json_text.replace("my_projector", own)).unwrap_err();
        assert_eq!(covering.kind, ErrorKind::Other);
        assert!(covering.detail.contains(own.as_str()));
        assert_eq!(
            remove_profile(&s, own).unwrap_err().kind,
            ErrorKind::NotAllowed
        );
        // The built-in ones are all still there.
        assert_eq!(lock(&s.profiles).len(), builtin_profiles().len());
    }

    #[test]
    fn a_profile_file_that_cannot_be_read_says_why() {
        let s = service();
        for text in [
            "",
            "name = [unclosed",
            "{\"id\": 3, \"name\": \"wrong type\"}",
        ] {
            let error = add_profile(&s, text).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Unreadable, "{text:?}");
            assert!(!error.detail.is_empty(), "{text:?}");
        }
        // A file whose name is blank is refused before it can be chosen.
        let error = add_profile(&s, r#"{"id": "x", "name": "  ", "containers": ["mp4"], "video_codecs": ["h264"], "max_video_bit_depth": 8, "allow_hdr": true, "audio_codecs": ["aac"], "max_audio_channels": 2, "subtitle_codecs": ["subrip"]}"#).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Unreadable);
        assert!(error.detail.contains("no name"), "{}", error.detail);
    }
}
