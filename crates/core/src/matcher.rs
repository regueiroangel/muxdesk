use crate::model::{ExternalSubtitle, normalize_language};
use crate::{tr, ts};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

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
    if let Some(key) = match_sxe(stem) {
        return Some(key);
    }
    if let Some(key) = match_x_format(stem) {
        return Some(key);
    }
    if let Some(key) = match_ep_prefix(stem) {
        return Some(key);
    }
    match_standalone_number(stem)
}

#[inline]
fn is_ascii_alnum_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}

#[inline]
fn has_non_alnum_left_boundary(bytes: &[u8], pos: usize) -> bool {
    pos == 0 || !is_ascii_alnum_byte(bytes[pos - 1])
}

#[inline]
fn has_non_alnum_right_boundary(bytes: &[u8], pos: usize) -> bool {
    pos >= bytes.len() || !is_ascii_alnum_byte(bytes[pos])
}

fn parse_ascii_u32(bytes: &[u8]) -> Option<u32> {
    let mut val = 0u32;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        val = val.checked_mul(10)?.checked_add(u32::from(b - b'0'))?;
    }
    Some(val)
}

fn skip_whitespace(s: &str, mut pos: usize) -> usize {
    while let Some(ch) = s[pos..].chars().next() {
        if ch.is_whitespace() {
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    pos
}

/// Equivalent to `(?i)(?:^|[^a-z0-9])S(\d{1,2})\s*[._-]?\s*E(\d{1,3})(?:$|[^a-z0-9])`.
fn match_sxe(stem: &str) -> Option<EpisodeKey> {
    let bytes = stem.as_bytes();
    let len = bytes.len();
    for i in 0..len {
        if !matches!(bytes[i], b's' | b'S') || !has_non_alnum_left_boundary(bytes, i) {
            continue;
        }
        let s_start = i + 1;
        let mut s_end = s_start;
        while s_end < len && s_end - s_start < 2 && bytes[s_end].is_ascii_digit() {
            s_end += 1;
        }
        if s_end == s_start {
            continue;
        }
        let mut p = skip_whitespace(stem, s_end);
        if p < len && matches!(bytes[p], b'.' | b'_' | b'-') {
            p += 1;
            p = skip_whitespace(stem, p);
        }
        if p >= len || !matches!(bytes[p], b'e' | b'E') {
            continue;
        }
        let e_start = p + 1;
        let mut e_end = e_start;
        while e_end < len && e_end - e_start < 3 && bytes[e_end].is_ascii_digit() {
            e_end += 1;
        }
        if e_end == e_start || !has_non_alnum_right_boundary(bytes, e_end) {
            continue;
        }
        let season = parse_ascii_u32(&bytes[s_start..s_end]);
        let episode = parse_ascii_u32(&bytes[e_start..e_end])?;
        return Some(EpisodeKey { season, episode });
    }
    None
}

/// Equivalent to `(?i)(?:^|[^a-z0-9])(\d{1,2})x(\d{1,3})(?:$|[^a-z0-9])`.
fn match_x_format(stem: &str) -> Option<EpisodeKey> {
    let bytes = stem.as_bytes();
    let len = bytes.len();
    for i in 0..len {
        if !bytes[i].is_ascii_digit() || !has_non_alnum_left_boundary(bytes, i) {
            continue;
        }
        let mut s_end = i;
        while s_end < len && s_end - i < 2 && bytes[s_end].is_ascii_digit() {
            s_end += 1;
        }
        if s_end >= len || !matches!(bytes[s_end], b'x' | b'X') {
            continue;
        }
        let e_start = s_end + 1;
        let mut e_end = e_start;
        while e_end < len && e_end - e_start < 3 && bytes[e_end].is_ascii_digit() {
            e_end += 1;
        }
        if e_end == e_start || !has_non_alnum_right_boundary(bytes, e_end) {
            continue;
        }
        let season = parse_ascii_u32(&bytes[i..s_end]);
        let episode = parse_ascii_u32(&bytes[e_start..e_end])?;
        return Some(EpisodeKey { season, episode });
    }
    None
}

/// Equivalent to `(?i)(?:^|[^a-z0-9])(?:ep|episode|cap|capitulo|e)[._\s-]*(\d{1,3})(?:$|[^a-z0-9])`.
fn match_ep_prefix(stem: &str) -> Option<EpisodeKey> {
    const PREFIXES: &[&[u8]] = &[b"episode", b"capitulo", b"cap", b"ep", b"e"];
    let bytes = stem.as_bytes();
    let len = bytes.len();
    for i in 0..len {
        if !has_non_alnum_left_boundary(bytes, i) {
            continue;
        }
        for &prefix in PREFIXES {
            let after = i + prefix.len();
            if after > len || !bytes[i..after].eq_ignore_ascii_case(prefix) {
                continue;
            }
            let mut p = after;
            while p < len {
                if matches!(bytes[p], b'.' | b'_' | b'-') {
                    p += 1;
                } else if let Some(ch) = stem[p..].chars().next()
                    && ch.is_whitespace()
                {
                    p += ch.len_utf8();
                } else {
                    break;
                }
            }
            let d_start = p;
            let mut d_end = d_start;
            while d_end < len && d_end - d_start < 3 && bytes[d_end].is_ascii_digit() {
                d_end += 1;
            }
            if d_end > d_start && has_non_alnum_right_boundary(bytes, d_end) {
                let episode = parse_ascii_u32(&bytes[d_start..d_end])?;
                return Some(EpisodeKey {
                    season: None,
                    episode,
                });
            }
        }
    }
    None
}

/// Equivalent to `(?:^|[\s._\-\[])(\d{2,3})(?:[\s._\-\]]|$)` with `0 < num < 400`.
fn match_standalone_number(stem: &str) -> Option<EpisodeKey> {
    let bytes = stem.as_bytes();
    let len = bytes.len();
    for i in 0..len {
        if !bytes[i].is_ascii_digit() {
            continue;
        }
        let left_ok = i == 0
            || matches!(bytes[i - 1], b'.' | b'_' | b'-' | b'[')
            || stem[..i]
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace);
        if !left_ok {
            continue;
        }
        let mut d_end = i;
        while d_end < len && d_end - i < 3 && bytes[d_end].is_ascii_digit() {
            d_end += 1;
        }
        let d_len = d_end - i;
        if !(2..=3).contains(&d_len) {
            continue;
        }
        let right_ok = d_end == len
            || matches!(bytes[d_end], b'.' | b'_' | b'-' | b']')
            || stem[d_end..]
                .chars()
                .next()
                .is_some_and(char::is_whitespace);
        if !right_ok {
            continue;
        }
        let num = parse_ascii_u32(&bytes[i..d_end])?;
        // Avoid misidentifying years (1990..2099) or resolutions (480, 720, 1080) as episode numbers
        if num > 0 && num < 400 {
            return Some(EpisodeKey {
                season: None,
                episode: num,
            });
        }
        return None;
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

struct PrecomputedSub {
    path: PathBuf,
    file_name: String,
    stem_lower: String,
    episode: Option<EpisodeKey>,
    format: String,
    detected_language: String,
    forced: bool,
}

impl PrecomputedSub {
    fn from_path(sub_path: &Path) -> Self {
        let stem_lower = sub_path
            .file_stem()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let episode = extract_episode_key(&stem_lower);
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
        Self {
            path: sub_path.to_path_buf(),
            file_name,
            stem_lower,
            episode,
            format,
            detected_language: normalize_language(&lang),
            forced,
        }
    }

    fn to_external(&self, match_reason: String) -> ExternalSubtitle {
        ExternalSubtitle {
            path: self.path.clone(),
            file_name: self.file_name.clone(),
            format: self.format.clone(),
            detected_language: self.detected_language.clone(),
            forced: self.forced,
            match_reason,
        }
    }
}

struct DirBucket {
    /// Indices into `ExternalSubtitleIndex::subs`, sorted by `stem_lower`.
    by_stem: Vec<usize>,
    /// Indices into `ExternalSubtitleIndex::subs`, grouped by episode number.
    by_episode: HashMap<u32, Vec<usize>>,
}

/// Directory-indexed subtitle lookup that pairs subtitles to videos in O((N + M) log M)
/// instead of O(N * M), avoiding repeated filename parsing on large folders.
pub(crate) struct ExternalSubtitleIndex {
    subs: Vec<PrecomputedSub>,
    buckets: HashMap<PathBuf, DirBucket>,
}

impl ExternalSubtitleIndex {
    pub(crate) fn new(candidate_subs: &[PathBuf]) -> Self {
        let mut subs = Vec::with_capacity(candidate_subs.len());
        let mut raw_dirs: HashMap<PathBuf, Vec<usize>> = HashMap::new();

        for sub_path in candidate_subs {
            let idx = subs.len();
            subs.push(PrecomputedSub::from_path(sub_path));

            if let Some(sub_dir) = sub_path.parent() {
                raw_dirs.entry(sub_dir.to_path_buf()).or_default().push(idx);
                if let (Some(parent_dir), Some(dir_name)) = (sub_dir.parent(), sub_dir.file_name())
                    && dir_name
                        .to_string_lossy()
                        .to_ascii_lowercase()
                        .contains("sub")
                {
                    raw_dirs
                        .entry(parent_dir.to_path_buf())
                        .or_default()
                        .push(idx);
                }
            }
        }

        let mut buckets = HashMap::with_capacity(raw_dirs.len());
        for (dir, mut indices) in raw_dirs {
            indices.sort_by(|&a, &b| subs[a].stem_lower.cmp(&subs[b].stem_lower));
            let mut by_episode: HashMap<u32, Vec<usize>> = HashMap::new();
            for &idx in &indices {
                if let Some(ep) = subs[idx].episode {
                    by_episode.entry(ep.episode).or_default().push(idx);
                }
            }
            buckets.insert(
                dir,
                DirBucket {
                    by_stem: indices,
                    by_episode,
                },
            );
        }

        Self { subs, buckets }
    }

    pub(crate) fn match_for(&self, video_path: &Path) -> Vec<ExternalSubtitle> {
        let Some(video_dir) = video_path.parent() else {
            return Vec::new();
        };
        let Some(bucket) = self.buckets.get(video_dir) else {
            return Vec::new();
        };

        let video_stem = video_path
            .file_stem()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();

        let mut matched_indices: Vec<(usize, String)> = Vec::new();

        // 1. Exact stem or stem + separator prefix via binary search on sorted `by_stem`.
        let start = bucket
            .by_stem
            .partition_point(|&idx| self.subs[idx].stem_lower.as_str() < video_stem.as_str());
        for &idx in &bucket.by_stem[start..] {
            let sub_stem = &self.subs[idx].stem_lower;
            if !sub_stem.starts_with(&video_stem) {
                break;
            }
            if sub_stem.len() == video_stem.len()
                || sub_stem[video_stem.len()..]
                    .chars()
                    .next()
                    .is_some_and(|c| matches!(c, '.' | '_' | '-' | ' '))
            {
                matched_indices.push((idx, ts!("nombre exacto", "exact name").to_string()));
            }
        }

        // 2. Episode key matching via bucket's episode map.
        if let Some(vep) = extract_episode_key(&video_stem)
            && let Some(candidates) = bucket.by_episode.get(&vep.episode)
        {
            for &idx in candidates {
                if matched_indices.iter().any(|(seen, _)| *seen == idx) {
                    continue;
                }
                if let Some(sep) = self.subs[idx].episode {
                    let season_compatible = match (vep.season, sep.season) {
                        (Some(vs), Some(ss)) => vs == ss,
                        _ => true,
                    };
                    if vep.episode == sep.episode && season_compatible {
                        matched_indices.push((idx, tr!("episodio {}", "episode {}", vep.label())));
                    }
                }
            }
        }

        let mut matched: Vec<ExternalSubtitle> = matched_indices
            .into_iter()
            .map(|(idx, reason)| self.subs[idx].to_external(reason))
            .collect();
        matched.sort_by(|a, b| a.file_name.cmp(&b.file_name));
        matched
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
            Some(ts!("nombre exacto", "exact name").to_string())
        } else if let (Some(vep), Some(sep)) = (video_ep, extract_episode_key(&sub_stem)) {
            let season_compatible = match (vep.season, sep.season) {
                (Some(vs), Some(ss)) => vs == ss,
                _ => true,
            };
            if vep.episode == sep.episode && season_compatible {
                Some(tr!("episodio {}", "episode {}", vep.label()))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_episode_key_handles_all_formats_and_filters_resolutions() {
        assert_eq!(
            extract_episode_key("Frieren - S01E03 [1080p]"),
            Some(EpisodeKey {
                season: Some(1),
                episode: 3
            })
        );
        assert_eq!(
            extract_episode_key("show.s2_e125.hevc"),
            Some(EpisodeKey {
                season: Some(2),
                episode: 125
            })
        );
        assert_eq!(
            extract_episode_key("Frieren_1x03_spa.forced"),
            Some(EpisodeKey {
                season: Some(1),
                episode: 3
            })
        );
        assert_eq!(
            extract_episode_key("Anime Ep. 07 (720p)"),
            Some(EpisodeKey {
                season: None,
                episode: 7
            })
        );
        assert_eq!(
            extract_episode_key("Serie Capitulo-12"),
            Some(EpisodeKey {
                season: None,
                episode: 12
            })
        );
        assert_eq!(
            extract_episode_key("Show - 05 [1080p]"),
            Some(EpisodeKey {
                season: None,
                episode: 5
            })
        );
        assert_eq!(
            extract_episode_key("Show [12]"),
            Some(EpisodeKey {
                season: None,
                episode: 12
            })
        );
        assert_eq!(extract_episode_key("Movie 2024 1080p"), None);
        assert_eq!(extract_episode_key("Clip 720"), None);
        assert_eq!(extract_episode_key("Episode"), None);
    }

    #[test]
    fn external_subtitle_index_matches_direct_matcher() {
        let dir = PathBuf::from("/media/show");
        let subs_dir = dir.join("Subs");
        let video = dir.join("Frieren - S01E03 [1080p].mkv");
        let candidates = vec![
            dir.join("Frieren - S01E03 [1080p].gl.srt"),
            subs_dir.join("Frieren_1x03_spa.forced.ass"),
            dir.join("Frieren - S01E04.spa.srt"),
        ];
        let direct = match_external_subtitles(&video, &candidates);
        let indexed = ExternalSubtitleIndex::new(&candidates).match_for(&video);
        assert_eq!(direct, indexed);
    }
}
