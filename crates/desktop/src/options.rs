//! The command line: `muxdesk-desktop [--lang en|es] [FOLDER|VIDEO]`, the same as `muxdesk-gui`.

use std::ffi::OsString;
use std::path::PathBuf;

use muxdesk_core::i18n::Lang;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub lang: Option<Lang>,
    pub path: Option<PathBuf>,
}

/// Unknown flags are left alone: some belong to the window system, and a typo should not keep the
/// app from opening. After `--` everything is a path.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Options {
    let mut options = Options::default();
    let mut args = args.into_iter().peekable();
    let mut only_paths = false;
    while let Some(arg) = args.next() {
        // Paths may not be valid UTF-8; flags always are.
        match arg.to_str().filter(|a| !only_paths && a.starts_with('-')) {
            Some("--") => only_paths = true,
            Some("--lang") => {
                let value = args.next_if(|v| !v.to_string_lossy().starts_with('-'));
                if let Some(lang) = value.and_then(|v| Lang::from_locale(v.to_str()?)) {
                    options.lang = Some(lang);
                }
            }
            Some(flag) => {
                if let Some(lang) = flag.strip_prefix("--lang=").and_then(Lang::from_locale) {
                    options.lang = Some(lang);
                }
            }
            None if options.path.is_none() => options.path = Some(arg.into()),
            None => {}
        }
    }
    options
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &[&str]) -> Options {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn language_and_path_in_any_order() {
        let expected = Options {
            lang: Some(Lang::Es),
            path: Some("/srv/Series".into()),
        };
        assert_eq!(read(&["--lang", "es", "/srv/Series"]), expected);
        assert_eq!(read(&["/srv/Series", "--lang=es"]), expected);
    }

    #[test]
    fn a_folder_that_looks_like_a_flag_needs_two_dashes() {
        assert_eq!(read(&["--Series"]).path, None);
        assert_eq!(read(&["--", "--Series"]).path, Some("--Series".into()));
    }
}
