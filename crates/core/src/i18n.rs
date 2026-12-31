//! Interface language. Every visible text carries its Spanish and English
//! versions side by side, so the compiler checks both against the same arguments.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Es,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::En, Lang::Es];

    pub fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Es => "es",
        }
    }

    /// Name of the language in that language.
    pub fn native_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Es => "Español",
        }
    }

    /// Accepts codes and locales such as `es`, `es_ES.UTF-8` or `en-GB`.
    pub fn from_locale(locale: &str) -> Option<Self> {
        let code = locale
            .split(['_', '-', '.', '@'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        match code.as_str() {
            "es" => Some(Self::Es),
            "en" => Some(Self::En),
            _ => None,
        }
    }
}

const UNSET: u8 = u8::MAX;
static CURRENT: AtomicU8 = AtomicU8::new(UNSET);

/// Current language. The first call resolves `MUXDESK_LANG`, the saved choice and
/// the system locale, in that order. Anything other than Spanish falls back to English.
pub fn lang() -> Lang {
    match CURRENT.load(Ordering::Relaxed) {
        0 => Lang::En,
        1 => Lang::Es,
        _ => {
            let detected = detect();
            match CURRENT.compare_exchange(
                UNSET,
                detected as u8,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => detected,
                Err(0) => Lang::En,
                Err(_) => Lang::Es,
            }
        }
    }
}

pub fn set_lang(lang: Lang) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

/// Remember the choice for the next start.
pub fn save_lang(lang: Lang) -> Result<(), String> {
    set_lang(lang);
    let path = config_path().ok_or_else(|| "no config directory".to_string())?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    fs::write(&path, lang.code()).map_err(|e| format!("{}: {e}", path.display()))
}

fn config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("muxdesk").join("language"))
}

fn detect() -> Lang {
    let from_env = std::env::var("MUXDESK_LANG").ok();
    let saved = || config_path().and_then(|path| fs::read_to_string(path).ok());
    from_env
        .and_then(|value| Lang::from_locale(value.trim()))
        .or_else(|| saved().and_then(|value| Lang::from_locale(value.trim())))
        .or_else(|| sys_locale::get_locale().and_then(|value| Lang::from_locale(&value)))
        .unwrap_or(Lang::En)
}

/// Text in the current language, as `&'static str`: `ts!("Archivo", "File")`.
#[macro_export]
macro_rules! ts {
    ($es:literal, $en:literal $(,)?) => {
        match $crate::i18n::lang() {
            $crate::i18n::Lang::Es => $es,
            $crate::i18n::Lang::En => $en,
        }
    };
}

/// `format!` in the current language: `tr!("{n} archivos", "{n} files")`.
#[macro_export]
macro_rules! tr {
    ($es:literal, $en:literal $(, $($args:tt)*)?) => {
        match $crate::i18n::lang() {
            $crate::i18n::Lang::Es => format!($es $(, $($args)*)?),
            $crate::i18n::Lang::En => format!($en $(, $($args)*)?),
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locales_map_to_a_language() {
        assert_eq!(Lang::from_locale("es_ES.UTF-8"), Some(Lang::Es));
        assert_eq!(Lang::from_locale("en-GB"), Some(Lang::En));
        assert_eq!(Lang::from_locale("C.UTF-8"), None);
        assert_eq!(Lang::from_locale("est"), None);
    }
}
