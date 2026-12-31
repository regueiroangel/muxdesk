use crate::model::{ExternalSubtitle, normalize_language};
use regex::Regex;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EpisodeKey {
    pub season: Option<u32>,
    pub episode: u32,
}

impl EpisodeKey {
    pub fn label(self) -> String {
        match self.season {
            Some(s) => format!("S{s:02}E{:02}", self.episode),
            None => format!("E{:02}", self.episode),
        }
    }
}

/// Extract season/episode identifiers (`S01E05`, `1x05`, `Ep 05`, `- 05`, `[05]`) from a file stem.
pub fn extract_episode_key(stem: &str) -> Option<EpisodeKey> {
    static RE_SXE: OnceLock<Regex> = OnceLock::new();
    static RE_X: OnceLock<Regex> = OnceLock::new();
    static RE_EP: OnceLock<Regex> = OnceLock::new();
    static RE_DASH: OnceLock<Regex> = OnceLock::new();

    let re_sxe = RE_SXE.get_or_init(|| {
        Regex::new(r"(?i)(?:^|[^a-z0-9])S(\d{1,2})\s*[._-]?\s*E(\d{1,3})(?:$|[^a-z0-9])")
            .expect("valid regex")
    });
    if let Some(cap) = re_sxe.captures(stem) {
        let season = cap[1].parse::<u32>().ok();
        let episode = cap[2].parse::<u32>().ok()?;
        return Some(EpisodeKey { season, episode });
    }

    let re_x = RE_X.get_or_init(|| {
        Regex::new(r"(?i)(?:^|[^a-z0-9])(\d{1,2})x(\d{1,3})(?:$|[^a-z0-9])").expect("valid regex")
    });
    if let Some(cap) = re_x.captures(stem) {
        let season = cap[1].parse::<u32>().ok();
        let episode = cap[2].parse::<u32>().ok()?;
        return Some(EpisodeKey { season, episode });
    }

    let re_ep = RE_EP.get_or_init(|| {
        Regex::new(
            r"(?i)(?:^|[^a-z0-9])(?:ep|episode|cap|capitulo|e)[._\s-]*(\d{1,3})(?:$|[^a-z0-9])",
        )
        .expect("valid regex")
    });
    if let Some(cap) = re_ep.captures(stem) {
        let episode = cap[1].parse::<u32>().ok()?;
        return Some(EpisodeKey {
            season: None,
            episode,
        });
    }

    let re_dash = RE_DASH.get_or_init(|| {
        Regex::new(r"(?:^|[\s._\-\[])(\d{2,3})(?:[\s._\-\]]|$)").expect("valid regex")
    });
    if let Some(cap) = re_dash.captures(stem) {
        let num = cap[1].parse::<u32>().ok()?;
        // Avoid misidentifying years (1990..2099) or resolutions (480, 720, 1080) as episode numbers
        if num > 0 && num < 400 {
            return Some(EpisodeKey {
                season: None,
                episode: num,
            });
        }
    }

    None
}

/// Detect ISO 639-2 language and forced flag from a subtitle filename (e.g. `Show.S01E01.gl.forced.srt`).
pub fn parse_subtitle_filename_meta(path: &Path) -> (String, bool) {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();

    let tokens: Vec<String> = stem
        .split(['.', '_', '-', ' ', '[', ']', '(', ')'])
        .filter(|t| !t.is_empty())
        .map(|t| t.to_ascii_lowercase())
        .collect();

    let forced = tokens
        .iter()
        .any(|t| matches!(t.as_str(), "forced" | "forzados" | "forzado" | "signs"));

    // Inspect trailing tokens (up to last 4) so language tags near the end win over title words.
    let mut detected_lang = "und".to_string();
    for token in tokens.iter().rev().take(4) {
        if matches!(
            token.as_str(),
            "forced"
                | "forzados"
                | "forzado"
                | "sdh"
                | "hi"
                | "cc"
                | "default"
                | "signs"
                | "songs"
                | "full"
                | "final"
                | "v2"
                | "1080p"
                | "720p"
                | "2160p"
                | "web"
                | "bluray"
                | "bdrip"
                | "h264"
                | "x264"
                | "x265"
                | "hevc"
        ) {
            continue;
        }
        // Only recognize known language tags (avoid turning arbitrary 3-letter words like "the" into a language)
        if let Some(known) = known_subtitle_lang_token(token) {
            detected_lang = known.to_string();
            break;
        }
    }

    (detected_lang, forced)
}

fn known_subtitle_lang_token(token: &str) -> Option<&'static str> {
    match token {
        "es" | "esp" | "spa" | "spanish" | "espanol" | "castellano" | "lat" | "latino" => {
            Some("spa")
        }
        "gl" | "glg" | "gal" | "galician" | "galego" | "gallego" => Some("glg"),
        "ja" | "jp" | "jpn" | "japanese" => Some("jpn"),
        "en" | "eng" | "english" => Some("eng"),
        "fr" | "fre" | "fra" | "french" => Some("fra"),
        "de" | "ger" | "deu" | "german" => Some("deu"),
        "it" | "ita" | "italian" => Some("ita"),
        "pt" | "por" | "portuguese" | "ptbr" => Some("por"),
        "ca" | "cat" | "catalan" => Some("cat"),
        "eu" | "baq" | "eus" | "basque" => Some("eus"),
        "ru" | "rus" => Some("rus"),
        "ko" | "kor" => Some("kor"),
        "zh" | "chi" | "zho" => Some("zho"),
        "nl" | "nld" | "dut" => Some("nld"),
        "pl" | "pol" => Some("pol"),
        "sv" | "swe" => Some("swe"),
        "tr" | "tur" => Some("tur"),
        "ar" | "ara" => Some("ara"),
        _ => None,
    }
}

/// Pair external subtitle files to a given video path using exact stem prefix or episode key matching.
pub fn match_external_subtitles(
    video_path: &Path,
    candidate_subs: &[PathBuf],
) -> Vec<ExternalSubtitle> {
    let video_dir = video_path.parent();
    let video_stem = video_path
        .file_stem()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let video_ep = extract_episode_key(&video_stem);

    let mut matched = Vec::new();
    for sub_path in candidate_subs {
        let sub_dir = sub_path.parent();
        let in_same_dir = sub_dir == video_dir;
        let in_subs_subdir = match (video_dir, sub_dir) {
            (Some(vdir), Some(sdir)) => {
                sdir.parent() == Some(vdir)
                    && sdir
                        .file_name()
                        .map(|n| {
                            let lower = n.to_string_lossy().to_ascii_lowercase();
                            lower.contains("sub")
                        })
                        .unwrap_or(false)
            }
            _ => false,
        };

        if !in_same_dir && !in_subs_subdir {
            continue;
        }

        let sub_stem = sub_path
            .file_stem()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();

        let match_reason = if sub_stem == video_stem
            || (sub_stem.starts_with(&video_stem)
                && sub_stem[video_stem.len()..]
                    .chars()
                    .next()
                    .is_some_and(|c| matches!(c, '.' | '_' | '-' | ' ')))
        {
            Some("nombre exacto".to_string())
        } else if let (Some(vep), Some(sep)) = (video_ep, extract_episode_key(&sub_stem)) {
            let season_compatible = match (vep.season, sep.season) {
                (Some(vs), Some(ss)) => vs == ss,
                _ => true,
            };
            if vep.episode == sep.episode && season_compatible {
                Some(format!("episodio {}", vep.label()))
            } else {
                None
            }
        } else {
            None
        };

        if let Some(reason) = match_reason {
            let (lang, forced) = parse_subtitle_filename_meta(sub_path);
            let format = sub_path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("srt")
                .to_ascii_lowercase();
            let file_name = sub_path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            matched.push(ExternalSubtitle {
                path: sub_path.clone(),
                file_name,
                format,
                detected_language: normalize_language(&lang),
                forced,
                match_reason: reason,
            });
        }
    }

    matched.sort_by(|a, b| a.file_name.cmp(&b.file_name));
    matched
}
