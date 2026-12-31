//! The Jellyfin server: `muxdesk_core::jellyfin` and its sessions.
//!
//! The API key never leaves this file in text form: it travels in `JellyfinSettings`, whose
//! `Debug` hides it, and every error text that could carry it is cleaned up here.

use muxdesk_core::jellyfin::{
    JellyfinConfig, load_jellyfin_config, save_jellyfin_config, test_connection,
    trigger_library_refresh,
};
use muxdesk_core::jellyfin_sessions::active_sessions;
use muxdesk_ui::model::*;
use muxdesk_ui::{Error, ErrorKind, Result};

use super::{Service, lock};

pub fn load() -> Result<JellyfinSettings> {
    Ok(from_core(load_jellyfin_config()))
}

pub fn save(settings: &JellyfinSettings) -> Result<()> {
    save_jellyfin_config(&to_core(settings))
        .map_err(|message| Error::new(ErrorKind::NotAllowed, message))
}

/// Says whether the server takes the key. The answer is its name, as [`Backend::test_jellyfin`]
/// promises; the rest is for the screen to write around it.
pub fn test(settings: &JellyfinSettings) -> Result<String> {
    let cfg = to_core(settings);
    let message = test_connection(&cfg).map_err(|message| classify(&message, &cfg.api_key))?;
    Ok(server_name(&message))
}

/// Refreshes the library of the saved server. `Backend::refresh_jellyfin` takes nothing: it works
/// on what was saved, and an address that is not there is refused before any request.
pub fn refresh() -> Result<()> {
    let cfg = load_jellyfin_config();
    trigger_library_refresh(&cfg).map_err(|message| {
        let kind = if cfg.normalized_base_url().is_empty() {
            ErrorKind::Other
        } else {
            classify_kind(&message)
        };
        Error::new(kind, redact(&message, &cfg.api_key))
    })?;
    Ok(())
}

/// What Jellyfin is playing now, for the screen to put next to our verdict.
pub fn live(s: &Service, lang: Lang) -> Result<Vec<LiveSession>> {
    let cfg = load_jellyfin_config();
    if cfg.normalized_base_url().is_empty() {
        // Not connected is not a failure: nothing on the screen, no notice.
        return Ok(Vec::new());
    }
    let sessions = active_sessions(&cfg).map_err(|message| classify(&message, &cfg.api_key))?;
    let paths: Vec<String> = lock(&s.open)
        .files
        .iter()
        .map(|(id, _)| id.0.clone())
        .collect();
    // The reasons are put into words here, so this is what has to speak the person's language.
    Ok(s.speaking(lang, || {
        sessions
            .iter()
            .map(|session| LiveSession {
                file: session
                    .server_path
                    .as_deref()
                    .and_then(|path| owned_file(&paths, path)),
                title: session_title(session),
                device: if session.device_name.trim().is_empty() {
                    session.client.clone()
                } else {
                    session.device_name.clone()
                },
                method: method(session.play_method),
                reasons: session
                    .transcode_reasons
                    .iter()
                    .map(|reason| reason.explanation())
                    .collect(),
            })
            .collect()
    }))
}

fn method(play: muxdesk_core::jellyfin_sessions::PlayMethod) -> PlayMethod {
    match play {
        muxdesk_core::jellyfin_sessions::PlayMethod::DirectPlay => PlayMethod::Direct,
        // Streaming the container again costs little, like our light conversion.
        muxdesk_core::jellyfin_sessions::PlayMethod::DirectStream => PlayMethod::Light,
        muxdesk_core::jellyfin_sessions::PlayMethod::Transcode => PlayMethod::Transcode,
        muxdesk_core::jellyfin_sessions::PlayMethod::Unknown => PlayMethod::Light,
    }
}

fn session_title(session: &muxdesk_core::jellyfin_sessions::PlaybackSession) -> String {
    match &session.series_name {
        Some(series) if !series.trim().is_empty() => format!("{series} — {}", session.item_name),
        _ => session.item_name.clone(),
    }
}

/// The video of the open library a server path belongs to, if it does.
fn owned_file(open: &[String], server_path: &str) -> Option<FileId> {
    let server = server_path
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_owned();
    if let Some(path) = open
        .iter()
        .find(|path| path.replace('\\', "/").trim_end_matches('/') == server)
    {
        return Some(FileId(path.clone()));
    }
    // Same machine, other mount point: the file name decides, when it is only in there once.
    let name = server.rsplit('/').next()?;
    let mut hits = open
        .iter()
        .filter(|path| path.rsplit(['/', '\\']).next() == Some(name));
    match (hits.next(), hits.next()) {
        (Some(only), None) => Some(FileId(only.clone())),
        _ => None,
    }
}

fn from_core(cfg: JellyfinConfig) -> JellyfinSettings {
    JellyfinSettings {
        refresh_after_changes: cfg.enabled,
        url: cfg.base_url,
        api_key: cfg.api_key,
        library_id: cfg.library_id.unwrap_or_default(),
    }
}

fn to_core(settings: &JellyfinSettings) -> JellyfinConfig {
    let library = settings.library_id.trim();
    JellyfinConfig {
        enabled: settings.refresh_after_changes,
        base_url: settings.url.trim().to_owned(),
        api_key: settings.api_key.trim().to_owned(),
        library_id: (!library.is_empty()).then(|| library.to_owned()),
    }
}

/// `Jellyfin 'Attic' v10.9.0: API key is valid.` → `Attic`.
fn server_name(message: &str) -> String {
    message
        .split_once('\'')
        .and_then(|(_, rest)| rest.split_once('\''))
        .map(|(name, _)| name.to_owned())
        .unwrap_or_else(|| "Jellyfin".to_owned())
}

fn classify(message: &str, key: &str) -> Error {
    Error::new(classify_kind(message), redact(message, key))
}

/// What a person can do with a server answer, from the words `muxdesk-core` put in it.
fn classify_kind(message: &str) -> ErrorKind {
    if message.contains("401") || message.contains("403") {
        ErrorKind::WrongKey
    } else if message.contains("Tiempo de espera")
        || message.contains("Timed out")
        || message.contains("No se pudo conectar")
        || message.contains("Could not connect")
        || message.contains("No se pudo resolver")
        || message.contains("Could not resolve")
        || message.contains("No address found")
    {
        ErrorKind::Unreachable
    } else {
        ErrorKind::Other
    }
}

/// The key never appears in a text a person could read.
fn redact(message: &str, key: &str) -> String {
    let mut text = message.to_owned();
    for secret in [key.trim(), key] {
        if !secret.is_empty() {
            text = text.replace(secret, "[redacted]");
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_name_comes_out_of_the_answer() {
        assert_eq!(
            server_name("Jellyfin 'Attic' v10.9.0: API key is valid."),
            "Attic"
        );
        assert_eq!(
            server_name("Jellyfin responds. An API key is needed."),
            "Jellyfin"
        );
    }

    #[test]
    fn a_name_that_is_there_twice_is_nobodys() {
        let open = ["/a/One.mkv", "/b/Two.mkv", "/c/Two.mkv"].map(str::to_owned);
        let found = |path| owned_file(&open, path).map(|id| id.0);
        assert_eq!(found("/media/One.mkv").as_deref(), Some("/a/One.mkv"));
        assert_eq!(found("/c/Two.mkv").as_deref(), Some("/c/Two.mkv"));
        assert_eq!(found("/media/Two.mkv"), None);
    }

    #[test]
    fn settings_go_to_core_and_back_without_the_key_leaking() {
        let settings = JellyfinSettings {
            refresh_after_changes: true,
            url: " http://192.0.2.10:8096/ ".to_owned(),
            api_key: "sekret-key".to_owned(),
            library_id: " abc-123 ".to_owned(),
        };
        let cfg = to_core(&settings);
        assert_eq!(cfg.base_url, "http://192.0.2.10:8096/");
        assert_eq!(cfg.api_key, "sekret-key");
        assert_eq!(cfg.library_id.as_deref(), Some("abc-123"));
        assert!(cfg.enabled);
        // What comes back is the cleaned-up settings, and a normal one stays itself.
        let back = from_core(cfg);
        assert_eq!(back.url, "http://192.0.2.10:8096/");
        assert_eq!(back.api_key, "sekret-key");
        assert_eq!(back.library_id, "abc-123");
        assert_eq!(from_core(to_core(&back)), back);
        // The Debug of the type that carries the key hides it.
        let debug = format!("{back:?}");
        assert!(!debug.contains("sekret-key"), "{debug}");
        assert!(debug.contains("[redacted]"), "{debug}");
        // So does an error that could carry it.
        let error = classify("HTTP 401 for sekret-key", "sekret-key");
        assert_eq!(error.kind, ErrorKind::WrongKey);
        assert!(!format!("{error:?}").contains("sekret-key"));
    }
}
