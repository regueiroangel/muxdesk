use crate::model::{ExternalSubtitle, normalize_language};
use crate::{tr, ts};
use std::collections::{BTreeSet, HashMap};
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
    find_episode_marker(stem).map(|(key, _)| key)
}

/// The episode identifier and the byte where its marker starts.
fn find_episode_marker(stem: &str) -> Option<(EpisodeKey, usize)> {
    match_sxe(stem)
        .or_else(|| match_x_format(stem))
        .or_else(|| match_ep_prefix(stem))
        .or_else(|| match_standalone_number(stem))
}

/// What a file name says about its episode: the number and the show it belongs to.
struct EpisodeName {
    key: EpisodeKey,
    /// Significant words of the show title; empty when the name has only the number.
    title: Vec<String>,
    /// Year or country that tells apart shows with the same name.
    qualifiers: Vec<String>,
}

impl EpisodeName {
    fn parse(stem: &str) -> Option<Self> {
        let (key, marker) = find_episode_marker(stem)?;
        let (title, qualifiers) = show_title(&stem[..marker]);
        Some(Self {
            key,
            title,
            qualifiers,
        })
    }

    /// Same episode number of what looks like the same show.
    fn matches(&self, other: &Self) -> bool {
        let same_season = match (self.key.season, other.key.season) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        };
        self.key.episode == other.key.episode && same_season && self.same_show(other)
    }

    /// A name without a title fits any show, such as `S01E05.es.srt` in a season folder.
    fn same_show(&self, other: &Self) -> bool {
        let nameless = |name: &Self| name.title.is_empty() && name.qualifiers.is_empty();
        if nameless(self) || nameless(other) {
            return true;
        }
        if !self.qualifiers.is_empty()
            && !other.qualifiers.is_empty()
            && self.qualifiers != other.qualifiers
        {
            return false;
        }
        // Joined, so `Grey's` equals `Greys` and `Spider-Man` equals `Spiderman`.
        if self.title.concat() == other.title.concat() {
            return true;
        }
        // A number usually is what separates a sequel from the first show.
        let numbers = |name: &Self| -> BTreeSet<String> {
            let is_number = |word: &&String| word.bytes().all(|b| b.is_ascii_digit());
            name.title.iter().filter(is_number).cloned().collect()
        };
        if numbers(self) != numbers(other) {
            return false;
        }
        // Tolerates one odd word in a long title, but not `CSI` against `CSI Miami`.
        let (a, b): (BTreeSet<_>, BTreeSet<_>) =
            (self.title.iter().collect(), other.title.iter().collect());
        a.intersection(&b).count() * 4 > a.len().max(b.len()) * 3
    }
}

/// Split what comes before the episode marker into the words of the title and the
/// qualifiers, leaving out release groups, quality tags, seasons and languages.
fn show_title(prefix: &str) -> (Vec<String>, Vec<String>) {
    const ARTICLES: &[&str] = &[
        "the", "a", "an", "and", "of", "el", "la", "los", "las", "de", "y",
    ];
    let mut title: Vec<String> = Vec::new();
    let mut qualifiers = Vec::new();
    let mut depth = 0usize;
    let mut after_season = false;
    let is_break = |c: char| !c.is_alphanumeric();
    for piece in prefix.split_inclusive(is_break) {
        let word = piece.trim_end_matches(is_break);
        if !word.is_empty() {
            let word: String = word
                .chars()
                .flat_map(char::to_lowercase)
                .map(unaccent)
                .collect();
            let is_number = word.bytes().all(|b| b.is_ascii_digit());
            let is_year = is_number && word.len() == 4 && matches!(&word[..2], "19" | "20");
            let is_season_number = is_number && after_season;
            after_season = matches!(
                word.as_str(),
                "season" | "temporada" | "saison" | "staffel" | "stagione"
            );
            if is_year || matches!(word.as_str(), "us" | "uk" | "au" | "nz") {
                qualifiers.push(word);
            } else if depth == 0 && !after_season && !is_season_number && !is_noise(&word) {
                title.push(word);
            }
        }
        match piece.chars().next_back() {
            Some('[' | '(' | '{') => depth += 1,
            Some(']' | ')' | '}') => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    let is_label = |word: &String| {
        known_subtitle_lang_token(word).is_some()
            || matches!(
                word.as_str(),
                "sub" | "subs" | "subtitle" | "subtitles" | "subtitulo" | "subtitulos" | "forced"
            )
    };
    if title.iter().all(is_label) {
        title.clear();
    }
    while title.len() > 1 && title.last().is_some_and(is_label) {
        title.pop();
    }
    if !title.iter().all(|word| ARTICLES.contains(&word.as_str())) {
        title.retain(|word| !ARTICLES.contains(&word.as_str()));
    }
    (title, qualifiers)
}

fn unaccent(c: char) -> char {
    match c {
        'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ō' => 'o',
        'ú' | 'ù' | 'û' | 'ü' | 'ū' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        _ => c,
    }
}

/// Tags about the release, never part of a title.
fn is_noise(word: &str) -> bool {
    let digits = |rest: &str| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit());
    // `s2`, `1080p`, `720i`
    word.strip_prefix('s').is_some_and(digits)
        || word
            .strip_suffix(['p', 'i'])
            .is_some_and(|n| n.len() >= 3 && digits(n))
        || matches!(
            word,
            "4k" | "uhd"
                | "hd"
                | "fhd"
                | "hdr"
                | "hdr10"
                | "h264"
                | "h265"
                | "x264"
                | "x265"
                | "hevc"
                | "avc"
                | "av1"
                | "10bit"
                | "8bit"
                | "web"
                | "dl"
                | "webdl"
                | "webrip"
                | "bluray"
                | "bdrip"
                | "brrip"
                | "dvdrip"
                | "hdtv"
                | "remux"
                | "aac"
                | "ac3"
                | "eac3"
                | "dts"
                | "flac"
                | "opus"
        )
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
fn match_sxe(stem: &str) -> Option<(EpisodeKey, usize)> {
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
        return Some((EpisodeKey { season, episode }, i));
    }
    None
}

/// Equivalent to `(?i)(?:^|[^a-z0-9])(\d{1,2})x(\d{1,3})(?:$|[^a-z0-9])`.
fn match_x_format(stem: &str) -> Option<(EpisodeKey, usize)> {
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
        return Some((EpisodeKey { season, episode }, i));
    }
    None
}

/// Equivalent to `(?i)(?:^|[^a-z0-9])(?:ep|episode|cap|capitulo|e)[._\s-]*(\d{1,3})(?:$|[^a-z0-9])`.
fn match_ep_prefix(stem: &str) -> Option<(EpisodeKey, usize)> {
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
                return Some((
                    EpisodeKey {
                        season: None,
                        episode,
                    },
                    i,
                ));
            }
        }
    }
    None
}

/// Equivalent to `(?:^|[\s._\-\[])(\d{2,3})(?:[\s._\-\]]|$)` with `0 < num < 400`.
fn match_standalone_number(stem: &str) -> Option<(EpisodeKey, usize)> {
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
            return Some((
                EpisodeKey {
                    season: None,
                    episode: num,
                },
                i,
            ));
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
    episode: Option<EpisodeName>,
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
        let episode = EpisodeName::parse(&stem_lower);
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
                if let Some(ep) = &subs[idx].episode {
                    by_episode.entry(ep.key.episode).or_default().push(idx);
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
        if let Some(vep) = EpisodeName::parse(&video_stem)
            && let Some(candidates) = bucket.by_episode.get(&vep.key.episode)
        {
            for &idx in candidates {
                if matched_indices.iter().any(|(seen, _)| *seen == idx) {
                    continue;
                }
                if let Some(sep) = &self.subs[idx].episode
                    && vep.matches(sep)
                {
                    let label = vep.key.label();
                    matched_indices.push((idx, tr!("episodio {}", "episode {}", label)));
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
/// An episode number alone is not enough when both names carry a show title: they must agree.
pub fn match_external_subtitles(
    video_path: &Path,
    candidate_subs: &[PathBuf],
) -> Vec<ExternalSubtitle> {
    let video_dir = video_path.parent();
    let video_stem = video_path
        .file_stem()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let video_ep = EpisodeName::parse(&video_stem);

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
        } else if let (Some(vep), Some(sep)) = (&video_ep, EpisodeName::parse(&sub_stem))
            && vep.matches(&sep)
        {
            Some(tr!("episodio {}", "episode {}", vep.key.label()))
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

    /// Names of the subtitles that both matchers pair with `video`.
    fn matched(video: &str, subs: &[&str]) -> Vec<String> {
        let dir = Path::new("/media/flat");
        let candidates: Vec<PathBuf> = subs.iter().map(|name| dir.join(name)).collect();
        let video = dir.join(video);
        let direct = match_external_subtitles(&video, &candidates);
        assert_eq!(
            direct,
            ExternalSubtitleIndex::new(&candidates).match_for(&video)
        );
        direct.into_iter().map(|sub| sub.file_name).collect()
    }

    #[test]
    fn flat_folders_do_not_mix_subtitles_of_different_shows() {
        let subs = [
            "ShowA.S01E05.spa.srt",
            "ShowA.S01E06.spa.srt",
            "showb - 1x05.en.srt",
            "S01E05.gl.srt",
        ];
        assert_eq!(
            matched("ShowA.S01E05.mkv", &subs),
            ["S01E05.gl.srt", "ShowA.S01E05.spa.srt"]
        );
        assert_eq!(
            matched("ShowB.S01E05.1080p.mkv", &subs),
            ["S01E05.gl.srt", "showb - 1x05.en.srt"]
        );
        assert_eq!(matched("ShowC.S01E05.mkv", &subs), ["S01E05.gl.srt"]);
    }

    #[test]
    fn episode_match_needs_the_same_show_title() {
        let same = [
            ("[Group] Frieren - 05 [1080p].mkv", "Frieren_1x05_spa.srt"),
            ("The.Office.US.S01E05.mkv", "The Office - 1x05.srt"),
            ("Office (2005) S01E05.mkv", "The.Office.S01E05.srt"),
            ("Grey's Anatomy S01E05.mkv", "Greys.Anatomy.1x05.srt"),
            ("Pokémon S01E05.mkv", "pokemon.s01e05.srt"),
            ("Show.1080p.x265.S01E05.mkv", "Show.es.1x05.srt"),
            ("Show Season 1 Episode 05.mkv", "Show S01E05.srt"),
            ("Show S2 - 05.mkv", "Show - 05.srt"),
            (
                "How I Met Your Mother S01E05.mkv",
                "How.Met.Your.Mother.S01E05.srt",
            ),
            ("Show S01E05.mkv", "05.srt"),
            ("Show S01E05.mkv", "[Subs] Ep 05.srt"),
            ("Show S01E05.mkv", "Spanish 1x05.srt"),
            ("05.mkv", "Show S01E05.srt"),
        ];
        for (video, sub) in same {
            assert_eq!(matched(video, &[sub]), [sub], "{video}");
        }
        let different = [
            ("CSI S01E05.mkv", "CSI.Miami.S01E05.srt"),
            (
                "Star Trek Picard S01E05.mkv",
                "Star Trek Discovery S01E05.srt",
            ),
            ("Law and Order SVU S01E05.mkv", "Law and Order S01E05.srt"),
            ("Dragon Ball Z Kai 05.mkv", "Dragon Ball Z 05.srt"),
            ("Galactica (1978) S01E05.mkv", "Galactica (2003) S01E05.srt"),
            ("The Office US S01E05.mkv", "The Office UK S01E05.srt"),
            ("1883 S01E05.mkv", "1923 S01E05.srt"),
            ("1883 S01E05.mkv", "Yellowstone S01E05.srt"),
            ("Show 2 S01E05.mkv", "Show S01E05.srt"),
        ];
        for (video, sub) in different {
            assert!(matched(video, &[sub]).is_empty(), "{video} took {sub}");
        }
    }
}
