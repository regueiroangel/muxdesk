//! Interface language. Every visible text carries its Spanish and English
//! versions side by side, so the compiler checks both against the same arguments.

use std::cell::Cell;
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

thread_local! {
    static THREAD: Cell<Option<Lang>> = const { Cell::new(None) };
}

/// Runs `work` in `lang` on this thread only, so two jobs can speak different
/// languages at the same time. Worker pools started inside take it along.
pub fn with_lang<T>(lang: Lang, work: impl FnOnce() -> T) -> T {
    struct Restore(Option<Lang>);
    impl Drop for Restore {
        fn drop(&mut self) {
            THREAD.set(self.0);
        }
    }
    let _restore = Restore(THREAD.replace(Some(lang)));
    work()
}

/// For the threads of a pool that belongs to one job: they speak as its caller.
pub(crate) fn speak_as_caller() -> impl Fn(usize) + Send + Sync + 'static {
    let caller = THREAD.get();
    move |_| THREAD.set(caller)
}

/// Current language. The first call resolves `MUXDESK_LANG`, the saved choice and
/// the system locale, in that order. Anything other than Spanish falls back to English.
/// Inside [`with_lang`] it is the one given there.
pub fn lang() -> Lang {
    if let Some(lang) = THREAD.get() {
        return lang;
    }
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
    fn two_threads_speak_their_own_language_at_once() {
        let meet = std::sync::Barrier::new(2);
        let say = |lang| {
            with_lang(lang, || {
                meet.wait();
                let pool = rayon::ThreadPoolBuilder::new()
                    .num_threads(2)
                    .start_handler(speak_as_caller())
                    .build()
                    .unwrap();
                let inside = pool.install(|| ts!("sí", "yes"));
                meet.wait();
                (ts!("sí", "yes"), inside)
            })
        };
        std::thread::scope(|scope| {
            let spanish = scope.spawn(|| say(Lang::Es));
            let english = scope.spawn(|| say(Lang::En));
            assert_eq!(spanish.join().unwrap(), ("sí", "sí"));
            assert_eq!(english.join().unwrap(), ("yes", "yes"));
        });
    }

    #[test]
    fn the_language_of_a_thread_comes_back_after_a_panic() {
        with_lang(Lang::Es, || {
            let _ = std::panic::catch_unwind(|| with_lang(Lang::En, || panic!("expected")));
            assert_eq!(lang(), Lang::Es);
        });
    }

    #[test]
    fn locales_map_to_a_language() {
        assert_eq!(Lang::from_locale("es_ES.UTF-8"), Some(Lang::Es));
        assert_eq!(Lang::from_locale("en-GB"), Some(Lang::En));
        assert_eq!(Lang::from_locale("C.UTF-8"), None);
        assert_eq!(Lang::from_locale("est"), None);
    }
}
