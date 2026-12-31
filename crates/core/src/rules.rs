use crate::model::{ContainerKind, MediaFile, language_name, normalize_language};
use crate::{tr, ts};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchRule {
    #[serde(default = "default_rule_name")]
    pub name: String,
    #[serde(default)]
    pub description: String,

    /// Audio languages (ISO 639-2) to keep when `drop_unmatched_audio` is true.
    #[serde(default)]
    pub keep_audio_languages: Vec<String>,
    /// Subtitle languages (ISO 639-2) to keep when `drop_unmatched_subtitles` is true.
    #[serde(default)]
    pub keep_subtitle_languages: Vec<String>,
    /// Audio languages (ISO 639-2) to remove, whatever the keep list says.
    #[serde(default)]
    pub remove_audio_languages: Vec<String>,
    /// Subtitle languages (ISO 639-2) to remove, whatever the keep list says.
    #[serde(default)]
    pub remove_subtitle_languages: Vec<String>,

    #[serde(default)]
    pub drop_unmatched_audio: bool,
    #[serde(default)]
    pub drop_unmatched_subtitles: bool,
    /// Optionally remove bitmap subtitles (PGS/VobSub/DVBSub) that cause CPU burn-in.
    #[serde(default)]
    pub drop_bitmap_subtitles: bool,
    /// Safety guard: refuse to drop all audio tracks unless explicitly enabled.
    #[serde(default)]
    pub allow_drop_all_audio: bool,

    /// Language remapping applied BEFORE filtering and ordering (e.g. `und` -> `glg`).
    #[serde(default)]
    pub remap_languages: BTreeMap<String, String>,

    #[serde(default)]
    pub preferred_audio_order: Vec<String>,
    #[serde(default)]
    pub preferred_subtitle_order: Vec<String>,

    #[serde(default)]
    pub default_audio_language: Option<String>,
    #[serde(default)]
    pub default_subtitle_language: Option<String>,
    #[serde(default)]
    pub forced_subtitle_language: Option<String>,

    #[serde(default = "default_true")]
    pub clear_other_defaults: bool,

    /// Optional track title overrides keyed by normalized ISO 639-2 language.
    #[serde(default)]
    pub audio_titles: BTreeMap<String, String>,
    #[serde(default)]
    pub subtitle_titles: BTreeMap<String, String>,

    /// Pair and mux external `.srt`/`.ass`/`.vtt` subtitles matched to the video.
    #[serde(default)]
    pub attach_external_subtitles: bool,
    /// Fallback language when an external subtitle filename doesn't specify one.
    #[serde(default = "default_und")]
    pub external_subtitle_default_language: String,

    /// Keep a `.bak` backup alongside the original file before replacing.
    #[serde(default = "default_true")]
    pub keep_backup: bool,
}

fn default_rule_name() -> String {
    ts!("Regla personalizada", "Custom rule").to_string()
}

fn default_true() -> bool {
    true
}

fn default_und() -> String {
    "und".to_string()
}

/// The default rule changes nothing: every edit is an explicit choice.
impl Default for BatchRule {
    fn default() -> Self {
        Self {
            name: default_rule_name(),
            description: String::new(),
            keep_audio_languages: Vec::new(),
            keep_subtitle_languages: Vec::new(),
            remove_audio_languages: Vec::new(),
            remove_subtitle_languages: Vec::new(),
            drop_unmatched_audio: false,
            drop_unmatched_subtitles: false,
            drop_bitmap_subtitles: false,
            allow_drop_all_audio: false,
            remap_languages: BTreeMap::new(),
            preferred_audio_order: Vec::new(),
            preferred_subtitle_order: Vec::new(),
            default_audio_language: None,
            default_subtitle_language: None,
            forced_subtitle_language: None,
            clear_other_defaults: true,
            audio_titles: BTreeMap::new(),
            subtitle_titles: BTreeMap::new(),
            attach_external_subtitles: false,
            external_subtitle_default_language: default_und(),
            keep_backup: true,
        }
    }
}

impl BatchRule {
    pub fn load_from_file(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("cannot read rule {}: {e}", path.display()))?;
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext == "json" {
            serde_json::from_str(&raw).map_err(|e| format!("invalid rule JSON: {e}"))
        } else {
            toml::from_str(&raw).map_err(|e| format!("invalid rule TOML: {e}"))
        }
    }

    pub fn to_toml_pretty(&self) -> Result<String, String> {
        toml::to_string_pretty(self).map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackKind {
    Video,
    Audio,
    Subtitle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackAction {
    Keep,
    Modify,
    Drop,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedTrack {
    pub kind: TrackKind,
    /// Original 0-based stream index within its type (matches ffmpeg `0:a:{stream_index}`).
    pub orig_stream_index: u32,
    /// Original 0-based container track index (matches mkvmerge track ID).
    pub orig_track_index: u32,
    pub codec: String,
    pub action: TrackAction,
    pub orig_language: String,
    pub new_language: String,
    pub orig_title: Option<String>,
    pub new_title: Option<String>,
    pub orig_default: bool,
    pub new_default: bool,
    pub orig_forced: bool,
    pub new_forced: bool,
    #[serde(default)]
    pub commentary: bool,
    #[serde(default)]
    pub hearing_impaired: bool,
    #[serde(default)]
    pub visual_impaired: bool,
    #[serde(default)]
    pub original: bool,
    #[serde(default)]
    pub dub: bool,
    pub output_order: Option<usize>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedExternalSub {
    pub path: PathBuf,
    pub file_name: String,
    pub format: String,
    pub language: String,
    pub title: Option<String>,
    pub default: bool,
    pub forced: bool,
    pub match_reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiffKind {
    Keep,
    Add,
    Remove,
    Modify,
    Reorder,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilePlan {
    pub source_path: PathBuf,
    pub file_name: String,
    pub container: ContainerKind,
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub source_size_bytes: u64,
    #[serde(default)]
    pub source_mtime_secs: i64,
    #[serde(default)]
    pub source_mtime_nanos: u64,
    #[serde(default)]
    pub chapter_count: Option<u32>,
    #[serde(default)]
    pub attachment_count: Option<u32>,
    pub has_changes: bool,
    pub video_ops: Vec<PlannedTrack>,
    pub audio_ops: Vec<PlannedTrack>,
    pub subtitle_ops: Vec<PlannedTrack>,
    pub external_subs_to_add: Vec<PlannedExternalSub>,
    pub diff_lines: Vec<DiffLine>,
    pub warnings: Vec<String>,
}

impl FilePlan {
    pub fn kept_audio_ordered(&self) -> Vec<&PlannedTrack> {
        let mut v: Vec<_> = self
            .audio_ops
            .iter()
            .filter(|t| t.action != TrackAction::Drop)
            .collect();
        v.sort_by_key(|t| t.output_order.unwrap_or(usize::MAX));
        v
    }

    pub fn kept_subtitles_ordered(&self) -> Vec<&PlannedTrack> {
        let mut v: Vec<_> = self
            .subtitle_ops
            .iter()
            .filter(|t| t.action != TrackAction::Drop)
            .collect();
        v.sort_by_key(|t| t.output_order.unwrap_or(usize::MAX));
        v
    }
}

/// "audio 2 (Inglés, AAC)", numbered from 1 the way players show tracks. A
/// language change is spelled out next to it, so the old one is not repeated.
fn track_text(kind: &str, t: &PlannedTrack) -> String {
    let number = t.orig_stream_index + 1;
    let codec = t.codec.to_ascii_uppercase();
    if t.action != TrackAction::Drop && t.orig_language != t.new_language {
        format!("{kind} {number} ({codec})")
    } else {
        format!(
            "{kind} {number} ({}, {codec})",
            language_name(&t.orig_language)
        )
    }
}

fn default_text(is_default: bool) -> &'static str {
    if is_default {
        ts!(
            "pasa a ser la pista por defecto",
            "becomes the default track"
        )
    } else {
        ts!(
            "deja de ser la pista por defecto",
            "is no longer the default track"
        )
    }
}

/// Generate a deterministic DRY-RUN plan for a single media file.
pub fn plan_file(media: &MediaFile, rule: &BatchRule) -> FilePlan {
    let keep_audio: Vec<String> = rule
        .keep_audio_languages
        .iter()
        .map(|l| normalize_language(l))
        .collect();
    let keep_subs: Vec<String> = rule
        .keep_subtitle_languages
        .iter()
        .map(|l| normalize_language(l))
        .collect();
    let remove_audio: Vec<String> = rule
        .remove_audio_languages
        .iter()
        .map(|l| normalize_language(l))
        .collect();
    let remove_subs: Vec<String> = rule
        .remove_subtitle_languages
        .iter()
        .map(|l| normalize_language(l))
        .collect();
    let remap: BTreeMap<String, String> = rule
        .remap_languages
        .iter()
        .map(|(k, v)| (normalize_language(k), normalize_language(v)))
        .collect();
    let audio_order: Vec<String> = rule
        .preferred_audio_order
        .iter()
        .map(|l| normalize_language(l))
        .collect();
    let sub_order: Vec<String> = rule
        .preferred_subtitle_order
        .iter()
        .map(|l| normalize_language(l))
        .collect();
    let default_audio_lang = rule
        .default_audio_language
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(normalize_language);
    let default_sub_lang = rule
        .default_subtitle_language
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(normalize_language);
    let forced_sub_lang = rule
        .forced_subtitle_language
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(normalize_language);

    let audio_titles: BTreeMap<String, String> = rule
        .audio_titles
        .iter()
        .map(|(k, v)| (normalize_language(k), v.clone()))
        .collect();
    let subtitle_titles: BTreeMap<String, String> = rule
        .subtitle_titles
        .iter()
        .map(|(k, v)| (normalize_language(k), v.clone()))
        .collect();

    let mut warnings = Vec::new();
    let mut diff_lines = Vec::new();
    let mut has_changes = false;

    // 1. Video tracks are always stream-copied verbatim.
    let video_ops: Vec<PlannedTrack> = media
        .video_tracks
        .iter()
        .enumerate()
        .map(|(idx, v)| PlannedTrack {
            kind: TrackKind::Video,
            orig_stream_index: v.stream_index,
            orig_track_index: v.track_index,
            codec: v.codec.clone(),
            action: TrackAction::Keep,
            orig_language: v.language.clone(),
            new_language: v.language.clone(),
            orig_title: v.title.clone(),
            new_title: v.title.clone(),
            orig_default: v.flags.default,
            new_default: v.flags.default,
            orig_forced: v.flags.forced,
            new_forced: v.flags.forced,
            commentary: v.flags.commentary,
            hearing_impaired: v.flags.hearing_impaired,
            visual_impaired: v.flags.visual_impaired,
            original: v.flags.original,
            dub: v.flags.dub,
            output_order: Some(idx),
            reason: None,
        })
        .collect();

    // 2. Plan Audio tracks
    let mut audio_ops: Vec<PlannedTrack> = media
        .audio_tracks
        .iter()
        .map(|a| {
            let remapped = remap
                .get(&a.language)
                .cloned()
                .unwrap_or_else(|| a.language.clone());
            let should_drop = remove_audio.contains(&remapped)
                || (rule.drop_unmatched_audio
                    && !keep_audio.is_empty()
                    && !keep_audio.contains(&remapped));
            let new_title = audio_titles
                .get(&remapped)
                .cloned()
                .or_else(|| a.title.clone());
            PlannedTrack {
                kind: TrackKind::Audio,
                orig_stream_index: a.stream_index,
                orig_track_index: a.track_index,
                codec: a.codec.clone(),
                action: if should_drop {
                    TrackAction::Drop
                } else {
                    TrackAction::Keep
                },
                orig_language: a.language.clone(),
                new_language: remapped,
                orig_title: a.title.clone(),
                new_title,
                orig_default: a.flags.default,
                new_default: a.flags.default,
                orig_forced: a.flags.forced,
                new_forced: a.flags.forced,
                commentary: a.flags.commentary,
                hearing_impaired: a.flags.hearing_impaired,
                visual_impaired: a.flags.visual_impaired,
                original: a.flags.original,
                dub: a.flags.dub,
                output_order: None,
                reason: if should_drop {
                    Some(ts!("idioma no marcado", "language not selected").to_string())
                } else {
                    None
                },
            }
        })
        .collect();

    // Safety guard: never drop ALL audio tracks unless allow_drop_all_audio is true
    if !audio_ops.is_empty()
        && !rule.allow_drop_all_audio
        && audio_ops.iter().all(|t| t.action == TrackAction::Drop)
    {
        for t in &mut audio_ops {
            t.action = TrackAction::Keep;
            t.reason = Some(
                ts!(
                    "protegido: se conservan pistas para no dejar el vídeo sin audio",
                    "protected: tracks kept so the video is not left without audio"
                )
                .to_string(),
            );
        }
        let msg = ts!(
            "Se conservan todos los audios: esta regla dejaría el vídeo sin sonido.",
            "All audio tracks are kept: this rule would leave the video without sound."
        )
        .to_string();
        warnings.push(msg.clone());
        diff_lines.push(DiffLine {
            kind: DiffKind::Warning,
            text: msg,
        });
    }

    // Order kept audio tracks
    let mut kept_audio_indices: Vec<usize> = audio_ops
        .iter()
        .enumerate()
        .filter(|(_, t)| t.action != TrackAction::Drop)
        .map(|(i, _)| i)
        .collect();

    let orig_audio_seq = kept_audio_indices.clone();
    if !audio_order.is_empty() {
        kept_audio_indices.sort_by_key(|&i| {
            let lang = &audio_ops[i].new_language;
            (
                audio_order
                    .iter()
                    .position(|p| p == lang)
                    .unwrap_or(usize::MAX),
                i,
            )
        });
    }
    let audio_reordered = kept_audio_indices != orig_audio_seq;
    for (ord, &idx) in kept_audio_indices.iter().enumerate() {
        audio_ops[idx].output_order = Some(ord);
    }

    // Apply default audio flag
    if let Some(def_lang) = &default_audio_lang
        && let Some(&winner) = kept_audio_indices
            .iter()
            .find(|&&i| &audio_ops[i].new_language == def_lang)
    {
        for &i in &kept_audio_indices {
            if i == winner {
                audio_ops[i].new_default = true;
            } else if rule.clear_other_defaults {
                audio_ops[i].new_default = false;
            }
        }
    }

    // Finalize audio TrackAction::Modify & diffs
    for t in &mut audio_ops {
        if t.action == TrackAction::Drop {
            has_changes = true;
            diff_lines.push(DiffLine {
                kind: DiffKind::Remove,
                text: tr!("Quitar {}", "Remove {}", track_text("audio", t)),
            });
        } else {
            let mut changes = Vec::new();
            if t.orig_language != t.new_language {
                changes.push(format!(
                    "{} → {}",
                    language_name(&t.orig_language),
                    language_name(&t.new_language)
                ));
            }
            if t.orig_title != t.new_title {
                changes.push(tr!(
                    "título «{}»",
                    "title “{}”",
                    t.new_title.as_deref().unwrap_or("")
                ));
            }
            if t.orig_default != t.new_default {
                changes.push(default_text(t.new_default).to_string());
            }
            if !changes.is_empty() {
                t.action = TrackAction::Modify;
                has_changes = true;
                diff_lines.push(DiffLine {
                    kind: DiffKind::Modify,
                    text: format!("{}: {}", track_text("Audio", t), changes.join(", ")),
                });
            }
        }
    }
    if audio_reordered {
        has_changes = true;
        let order_desc: Vec<String> = kept_audio_indices
            .iter()
            .map(|&i| language_name(&audio_ops[i].new_language))
            .collect();
        diff_lines.push(DiffLine {
            kind: DiffKind::Reorder,
            text: tr!(
                "Orden de audio: {}",
                "Audio order: {}",
                order_desc.join(", ")
            ),
        });
    }

    // 3. Plan Internal Subtitle tracks
    let mut subtitle_ops: Vec<PlannedTrack> = media
        .subtitle_tracks
        .iter()
        .map(|s| {
            let remapped = remap
                .get(&s.language)
                .cloned()
                .unwrap_or_else(|| s.language.clone());
            let mut drop_reason = None;
            if rule.drop_bitmap_subtitles && s.is_bitmap {
                drop_reason = Some(ts!("subtítulo de imagen", "image subtitle").to_string());
            } else if remove_subs.contains(&remapped)
                || (rule.drop_unmatched_subtitles
                    && !keep_subs.is_empty()
                    && !keep_subs.contains(&remapped))
            {
                drop_reason = Some(ts!("idioma no marcado", "language not selected").to_string());
            }
            let new_title = subtitle_titles
                .get(&remapped)
                .cloned()
                .or_else(|| s.title.clone());
            PlannedTrack {
                kind: TrackKind::Subtitle,
                orig_stream_index: s.stream_index,
                orig_track_index: s.track_index,
                codec: s.codec.clone(),
                action: if drop_reason.is_some() {
                    TrackAction::Drop
                } else {
                    TrackAction::Keep
                },
                orig_language: s.language.clone(),
                new_language: remapped,
                orig_title: s.title.clone(),
                new_title,
                orig_default: s.flags.default,
                new_default: s.flags.default,
                orig_forced: s.flags.forced,
                new_forced: s.flags.forced,
                commentary: s.flags.commentary,
                hearing_impaired: s.flags.hearing_impaired,
                visual_impaired: s.flags.visual_impaired,
                original: s.flags.original,
                dub: s.flags.dub,
                output_order: None,
                reason: drop_reason,
            }
        })
        .collect();

    let mut kept_sub_indices: Vec<usize> = subtitle_ops
        .iter()
        .enumerate()
        .filter(|(_, t)| t.action != TrackAction::Drop)
        .map(|(i, _)| i)
        .collect();

    let orig_sub_seq = kept_sub_indices.clone();
    if !sub_order.is_empty() {
        kept_sub_indices.sort_by_key(|&i| {
            let lang = &subtitle_ops[i].new_language;
            (
                sub_order
                    .iter()
                    .position(|p| p == lang)
                    .unwrap_or(usize::MAX),
                i,
            )
        });
    }
    let subs_reordered = kept_sub_indices != orig_sub_seq;
    for (ord, &idx) in kept_sub_indices.iter().enumerate() {
        subtitle_ops[idx].output_order = Some(ord);
    }

    // 4. Plan External Subtitles to attach
    let mut external_subs_to_add = Vec::new();
    let mut skipped_subs: Vec<String> = Vec::new();
    if rule.attach_external_subtitles {
        let fallback_lang = normalize_language(&rule.external_subtitle_default_language);
        for ext in &media.external_subtitles {
            let mut lang = if ext.detected_language == "und" && fallback_lang != "und" {
                fallback_lang.clone()
            } else {
                ext.detected_language.clone()
            };
            if let Some(mapped) = remap.get(&lang) {
                lang = mapped.clone();
            }
            if remove_subs.contains(&lang)
                || (rule.drop_unmatched_subtitles
                    && !keep_subs.is_empty()
                    && !keep_subs.contains(&lang))
            {
                continue;
            }
            // Already inside, most likely from an earlier run over the same folder.
            // Adding it again would grow the file and leave one more backup each time.
            let already_inside = kept_sub_indices.iter().any(|&i| {
                let track = &subtitle_ops[i];
                !media.subtitle_tracks[i].is_bitmap
                    && track.new_language == lang
                    && track.new_forced == ext.forced
            });
            if already_inside {
                skipped_subs.push(ext.file_name.clone());
                continue;
            }
            let title = subtitle_titles.get(&lang).cloned();
            external_subs_to_add.push(PlannedExternalSub {
                path: ext.path.clone(),
                file_name: ext.file_name.clone(),
                format: ext.format.clone(),
                language: lang,
                title,
                default: false,
                forced: ext.forced,
                match_reason: ext.match_reason.clone(),
            });
        }
    }

    // Apply default & forced subtitle flags across kept internal + newly attached external subtitles
    if let Some(def_lang) = &default_sub_lang {
        let internal_winner = kept_sub_indices
            .iter()
            .copied()
            .find(|&i| &subtitle_ops[i].new_language == def_lang);
        let external_winner = if internal_winner.is_none() {
            external_subs_to_add
                .iter()
                .position(|e| &e.language == def_lang)
        } else {
            None
        };

        if internal_winner.is_some() || external_winner.is_some() {
            for &i in &kept_sub_indices {
                if Some(i) == internal_winner {
                    subtitle_ops[i].new_default = true;
                } else if rule.clear_other_defaults {
                    subtitle_ops[i].new_default = false;
                }
            }
            for (idx, ext) in external_subs_to_add.iter_mut().enumerate() {
                if Some(idx) == external_winner {
                    ext.default = true;
                } else if rule.clear_other_defaults {
                    ext.default = false;
                }
            }
        }
    }

    if let Some(frc_lang) = &forced_sub_lang {
        for &i in &kept_sub_indices {
            if &subtitle_ops[i].new_language == frc_lang {
                subtitle_ops[i].new_forced = true;
            }
        }
        for ext in &mut external_subs_to_add {
            if &ext.language == frc_lang {
                ext.forced = true;
            }
        }
    }

    // Finalize subtitle diffs
    for t in &mut subtitle_ops {
        if t.action == TrackAction::Drop {
            has_changes = true;
            diff_lines.push(DiffLine {
                kind: DiffKind::Remove,
                text: tr!(
                    "Quitar {}",
                    "Remove {}",
                    track_text(ts!("subtítulo", "subtitle"), t)
                ),
            });
        } else {
            let mut changes = Vec::new();
            if t.orig_language != t.new_language {
                changes.push(format!(
                    "{} → {}",
                    language_name(&t.orig_language),
                    language_name(&t.new_language)
                ));
            }
            if t.orig_title != t.new_title {
                changes.push(tr!(
                    "título «{}»",
                    "title “{}”",
                    t.new_title.as_deref().unwrap_or("")
                ));
            }
            if t.orig_default != t.new_default {
                changes.push(default_text(t.new_default).to_string());
            }
            if t.orig_forced != t.new_forced {
                changes.push(
                    if t.new_forced {
                        ts!("pasa a forzado", "becomes forced")
                    } else {
                        ts!("deja de ser forzado", "is no longer forced")
                    }
                    .to_string(),
                );
            }
            if !changes.is_empty() {
                t.action = TrackAction::Modify;
                has_changes = true;
                diff_lines.push(DiffLine {
                    kind: DiffKind::Modify,
                    text: format!(
                        "{}: {}",
                        track_text(ts!("Subtítulo", "Subtitle"), t),
                        changes.join(", ")
                    ),
                });
            }
        }
    }

    if subs_reordered {
        has_changes = true;
        let order_desc: Vec<String> = kept_sub_indices
            .iter()
            .map(|&i| language_name(&subtitle_ops[i].new_language))
            .collect();
        diff_lines.push(DiffLine {
            kind: DiffKind::Reorder,
            text: tr!(
                "Orden de subtítulos: {}",
                "Subtitle order: {}",
                order_desc.join(", ")
            ),
        });
    }

    for name in &skipped_subs {
        diff_lines.push(DiffLine {
            kind: DiffKind::Keep,
            text: tr!(
                "«{name}» no se añade: el vídeo ya tiene un subtítulo de texto en ese idioma.",
                "“{name}” is not added: the video already has a text subtitle in that language."
            ),
        });
    }

    for ext in &external_subs_to_add {
        has_changes = true;
        let mut flags = Vec::new();
        if ext.default {
            flags.push(ts!("por defecto", "default"));
        }
        if ext.forced {
            flags.push(ts!("forzado", "forced"));
        }
        let flag_str = if flags.is_empty() {
            String::new()
        } else {
            format!(" ({})", flags.join(", "))
        };
        diff_lines.push(DiffLine {
            kind: DiffKind::Add,
            text: tr!(
                "Añadir subtítulo {}{} desde «{}»",
                "Add {}{} subtitle from “{}”",
                language_name(&ext.language),
                flag_str,
                ext.file_name
            ),
        });
    }

    if !has_changes && diff_lines.is_empty() {
        diff_lines.push(DiffLine {
            kind: DiffKind::Keep,
            text: ts!("Sin cambios.", "No changes.").to_string(),
        });
    }

    let source_mtime_nanos = fs::metadata(&media.path)
        .ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|mtime| mtime.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or_else(|| {
            u64::try_from(media.mtime_secs)
                .unwrap_or(0)
                .saturating_mul(1_000_000_000)
        });

    FilePlan {
        source_path: media.path.clone(),
        file_name: media.file_name.clone(),
        container: media.container.clone(),
        duration_ms: media.duration_ms,
        source_size_bytes: media.size_bytes,
        source_mtime_secs: media.mtime_secs,
        source_mtime_nanos,
        chapter_count: media.chapter_count,
        attachment_count: media.attachment_count,
        has_changes,
        video_ops,
        audio_ops,
        subtitle_ops,
        external_subs_to_add,
        diff_lines,
        warnings,
    }
}
