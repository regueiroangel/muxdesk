use crate::directplay::{
    CompatReason, DirectPlayProfile, DirectPlayReport, ReasonCode, evaluate_directplay,
    is_styled_subtitle_codec,
};
use crate::model::{
    AudioTrack, ContainerKind, ExternalSubtitle, MediaFile, SubtitleTrack, TrackFlags,
    format_channels, language_name, normalize_language,
};
use crate::rules::{
    AudioTarget, BatchRule, DiffKind, DiffLine, FilePlan, PlannedExternalSub, PlannedTrack,
    TrackAction, add_audio_conversion, change_container_to_mp4, plan_file,
};
use crate::{tr, ts};
use serde::{Deserialize, Serialize};

/// Choices the person makes before muxdesk builds a fix plan.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixOptions {
    /// `None` lets the profile decide the audio target.
    #[serde(default)]
    pub audio_target: Option<AudioTarget>,
    /// Removing tracks is always an explicit choice.
    #[serde(default)]
    pub drop_image_subtitles: bool,
}

/// One edit muxdesk will make, and the reason it fixes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixStep {
    pub code: ReasonCode,
    pub text: String,
}

/// Something muxdesk cannot fix, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixLimit {
    pub code: ReasonCode,
    pub text: String,
    pub needs_option: Option<String>,
}

/// The verdict before, the predicted verdict after, and the plan between them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixProposal {
    pub before: DirectPlayReport,
    pub after: DirectPlayReport,
    pub plan: Option<FilePlan>,
    pub steps: Vec<FixStep>,
    pub limits: Vec<FixLimit>,
}

/// Build a plan that fixes what the verdict allows without re-encoding video.
pub fn propose_fix(
    media: &MediaFile,
    profile: &DirectPlayProfile,
    options: &FixOptions,
) -> FixProposal {
    let before = evaluate_directplay(media, profile);
    let mut plan = plan_file(media, &BatchRule::default());
    let mut steps = Vec::new();
    let mut limits = Vec::new();

    let mut container_reason = false;
    let mut subtitle_codec_reasons: Vec<CompatReason> = Vec::new();

    for reason in &before.reasons {
        match reason.code {
            ReasonCode::ContainerNotSupported => container_reason = true,
            ReasonCode::AudioCodecNotSupported | ReasonCode::AudioChannelsNotSupported => {
                fix_audio(
                    media,
                    profile,
                    options,
                    reason,
                    &mut plan,
                    &mut steps,
                    &mut limits,
                );
            }
            ReasonCode::BitmapSubtitleActive | ReasonCode::StyledSubtitleActive => {
                fix_subtitle_active(
                    media,
                    profile,
                    options,
                    reason,
                    &mut plan,
                    &mut steps,
                    &mut limits,
                )
            }
            ReasonCode::BitmapSubtitleOptional => {
                if options.drop_image_subtitles
                    && let Some(index) = reason.stream_index
                {
                    drop_bitmap_subtitle(media, &mut plan, index, reason.code, &mut steps);
                }
            }
            ReasonCode::SubtitleCodecNotSupported => subtitle_codec_reasons.push(reason.clone()),
            reason_code if is_video_limit(reason_code) => {
                limits.push(FixLimit {
                    code: reason_code,
                    text: video_limit_text(reason_code),
                    needs_option: None,
                });
            }
            _ => {}
        }
    }

    if container_reason {
        fix_container(media, profile, &mut plan, &mut steps, &mut limits);
    }

    let simulated = media_after_plan(media, &plan);
    let after = evaluate_directplay(&simulated, profile);

    for reason in &subtitle_codec_reasons {
        let still_there = after.reasons.iter().any(|later| {
            later.code == ReasonCode::SubtitleCodecNotSupported
                && later.stream_index == reason.stream_index
        });
        if still_there {
            limits.push(FixLimit {
                code: ReasonCode::SubtitleCodecNotSupported,
                text: ts!(
                    "El servidor convierte este subtítulo a un formato de texto compatible; apenas cuesta.",
                    "The server converts this subtitle to a compatible text format at little cost."
                )
                .to_string(),
                needs_option: None,
            });
        } else if plan.has_changes {
            steps.push(FixStep {
                code: ReasonCode::SubtitleCodecNotSupported,
                text: ts!(
                    "El paso a MP4 convierte el subtítulo a mov_text, compatible con este perfil.",
                    "The move to MP4 converts the subtitle to mov_text, which this profile supports."
                )
                .to_string(),
            });
        }
    }

    if plan.has_changes {
        let unchanged = ts!("Sin cambios.", "No changes.");
        plan.diff_lines.retain(|line| line.text != unchanged);
    }

    let improves = improves(&before, &after);
    let (plan, after) = if plan.has_changes && improves {
        (Some(plan), after)
    } else {
        // Without a plan the file stays as it is, and so does its verdict.
        steps.clear();
        (None, before.clone())
    };

    FixProposal {
        before,
        after,
        plan,
        steps,
        limits,
    }
}

fn is_video_limit(code: ReasonCode) -> bool {
    matches!(
        code,
        ReasonCode::VideoCodecNotSupported
            | ReasonCode::VideoBitDepthNotSupported
            | ReasonCode::VideoChromaNotSupported
            | ReasonCode::VideoRangeNotSupported
            | ReasonCode::VideoResolutionNotSupported
            | ReasonCode::VideoFramerateNotSupported
            | ReasonCode::BitrateExceedsLimit
            | ReasonCode::VideoDetailsUnknown
            | ReasonCode::NoVideoTrack
    )
}

fn video_limit_text(code: ReasonCode) -> String {
    match code {
        ReasonCode::NoVideoTrack => ts!(
            "No hay una pista de vídeo legible; muxdesk no recodifica vídeo.",
            "There is no readable video track; muxdesk does not re-encode video."
        )
        .to_string(),
        ReasonCode::VideoDetailsUnknown => ts!(
            "No se conocen los detalles del vídeo y no se puede confirmar sin recodificarlo; muxdesk no recodifica vídeo.",
            "The video details are unknown and cannot be confirmed without re-encoding; muxdesk does not re-encode video."
        )
        .to_string(),
        _ => ts!(
            "El vídeo tendrá que recodificarse igualmente; muxdesk no recodifica vídeo.",
            "The video will still have to be transcoded; muxdesk does not re-encode video."
        )
        .to_string(),
    }
}

fn improves(before: &DirectPlayReport, after: &DirectPlayReport) -> bool {
    if after.status < before.status {
        return true;
    }
    after.status == before.status && after.reasons.len() < before.reasons.len()
}

fn fix_audio(
    media: &MediaFile,
    profile: &DirectPlayProfile,
    options: &FixOptions,
    reason: &CompatReason,
    plan: &mut FilePlan,
    steps: &mut Vec<FixStep>,
    limits: &mut Vec<FixLimit>,
) {
    let primary = reason
        .stream_index
        .and_then(|index| media.audio_tracks.iter().find(|a| a.stream_index == index))
        .or_else(|| {
            media
                .audio_tracks
                .iter()
                .find(|a| a.flags.default)
                .or_else(|| media.audio_tracks.first())
        });
    let Some(primary) = primary else {
        return;
    };
    let primary_lang = normalize_language(&primary.language);
    // Two tracks without a language may not hold the same one.
    let known_language = primary_lang != "und";

    let alternate = media.audio_tracks.iter().find(|candidate| {
        known_language
            && candidate.stream_index != primary.stream_index
            && !candidate.flags.commentary
            && candidate.flags.visual_impaired == primary.flags.visual_impaired
            && normalize_language(&candidate.language) == primary_lang
            && profile.supports_audio_codec(&candidate.codec)
            && candidate.channels.unwrap_or(2) <= profile.max_audio_channels
            && plan.audio_ops.iter().any(|track| {
                track.orig_stream_index == candidate.stream_index
                    && track.action != TrackAction::Drop
                    && !track.commentary
            })
    });

    if let Some(alternate) = alternate {
        let alt_index = alternate.stream_index;
        let mut diffs = Vec::new();
        for track in &mut plan.audio_ops {
            if track.action == TrackAction::Drop {
                continue;
            }
            let before_default = track.new_default;
            let want_default = track.orig_stream_index == alt_index;
            if track.new_default != want_default {
                track.new_default = want_default;
                if before_default != track.new_default {
                    track.action = TrackAction::Modify;
                    let number = track.orig_stream_index + 1;
                    let text = if track.new_default {
                        tr!(
                            "Audio {} ({}): pasa a ser la pista por defecto",
                            "Audio {} ({}): becomes the default track",
                            number,
                            language_name(&track.new_language)
                        )
                    } else {
                        tr!(
                            "Audio {} ({}): deja de ser la pista por defecto",
                            "Audio {} ({}): is no longer the default track",
                            number,
                            language_name(&track.new_language)
                        )
                    };
                    diffs.push(DiffLine {
                        kind: DiffKind::Modify,
                        text,
                    });
                }
            }
        }
        plan.has_changes = true;
        plan.diff_lines.extend(diffs);
        steps.push(FixStep {
            code: reason.code,
            text: tr!(
                "Usar el audio {} ({}) como pista por defecto: ya se reproduce en este perfil.",
                "Use the {} ({}) audio as the default track: it already plays on this profile.",
                language_name(&alternate.language),
                alternate.codec.to_ascii_uppercase()
            ),
        });
        return;
    }

    let max_channels = profile.max_audio_channels.max(1);
    let result_channels = primary.channels.unwrap_or(2).max(1).min(max_channels);
    let target = match choose_audio_target(profile, result_channels, options.audio_target) {
        Ok(target) => target,
        Err(text) => {
            limits.push(FixLimit {
                code: reason.code,
                text,
                needs_option: None,
            });
            return;
        }
    };

    match add_audio_conversion(
        plan,
        media,
        primary.stream_index,
        target,
        profile.max_audio_channels,
        true,
    ) {
        Ok(()) => {
            let mut diffs = Vec::new();
            for track in &mut plan.audio_ops {
                if track.action == TrackAction::Drop || track.orig_default == track.new_default {
                    continue;
                }
                track.action = TrackAction::Modify;
                diffs.push(DiffLine {
                    kind: DiffKind::Modify,
                    text: tr!(
                        "Audio {} ({}): deja de ser la pista por defecto",
                        "Audio {} ({}): is no longer the default track",
                        track.orig_stream_index + 1,
                        language_name(&track.new_language)
                    ),
                });
            }
            plan.diff_lines.extend(diffs);
            let channels = plan
                .audio_to_add
                .last()
                .map(|conv| conv.channels)
                .unwrap_or(result_channels);
            steps.push(FixStep {
                code: reason.code,
                text: tr!(
                    "Añadir audio {} {} ({}) como pista por defecto; la pista original se conserva.",
                    "Add {} {} ({}) audio as the default track; the original track is kept.",
                    target.display_name(),
                    format_channels(channels),
                    language_name(&primary.language)
                ),
            });
        }
        Err(err) => limits.push(FixLimit {
            code: reason.code,
            text: tr!(
                "No se puede añadir el audio compatible: {err}",
                "The compatible audio cannot be added: {err}"
            ),
            needs_option: None,
        }),
    }
}

fn choose_audio_target(
    profile: &DirectPlayProfile,
    result_channels: u8,
    requested: Option<AudioTarget>,
) -> Result<AudioTarget, String> {
    if let Some(target) = requested {
        if profile.supports_audio_codec(target.as_str()) {
            return Ok(target);
        }
        return Err(tr!(
            "Este perfil no admite audio {}; elige otro códec de audio o el perfil.",
            "This profile does not support {} audio; choose another audio codec or profile.",
            target.display_name()
        ));
    }
    let ac3 = profile.supports_audio_codec("ac3");
    let aac = profile.supports_audio_codec("aac");
    if result_channels > 2 && ac3 {
        Ok(AudioTarget::Ac3)
    } else if aac {
        Ok(AudioTarget::Aac)
    } else if ac3 {
        Ok(AudioTarget::Ac3)
    } else {
        Err(ts!(
            "Este perfil no admite AAC ni AC3; no se puede añadir un audio compatible.",
            "This profile supports neither AAC nor AC3, so no compatible audio can be added."
        )
        .to_string())
    }
}

enum TextSubChoice {
    Internal(u32),
    External(usize),
}

fn fix_subtitle_active(
    media: &MediaFile,
    profile: &DirectPlayProfile,
    options: &FixOptions,
    reason: &CompatReason,
    plan: &mut FilePlan,
    steps: &mut Vec<FixStep>,
    limits: &mut Vec<FixLimit>,
) {
    let Some(index) = reason.stream_index else {
        return;
    };
    let Some(source) = media
        .subtitle_tracks
        .iter()
        .find(|sub| sub.stream_index == index)
    else {
        return;
    };
    let is_bitmap = reason.code == ReasonCode::BitmapSubtitleActive;

    if is_bitmap && options.drop_image_subtitles {
        drop_bitmap_subtitle(media, plan, index, reason.code, steps);
        return;
    }

    let language = normalize_language(&source.language);
    let Some(choice) = find_text_sub(media, profile, plan, &language, source.flags.forced, index)
    else {
        let text = if is_bitmap {
            tr!(
                "No hay ningún subtítulo de texto en {} que sustituya al de imagen; hace falta quitar los subtítulos de imagen.",
                "There is no text subtitle in {} to replace the image one; the image subtitles have to be removed.",
                language_name(&language)
            )
        } else {
            tr!(
                "No hay ningún subtítulo de texto en {} que este reproductor admita para sustituir al que lleva estilos. Añade un subtítulo en un formato compatible (por ejemplo SRT) con el mismo idioma, o míralo en otro dispositivo; muxdesk no lo convierte ni lo quita porque se perderían los estilos.",
                "There is no text subtitle in {} that this player accepts to replace the styled one. Add a subtitle in a format the player accepts (for example SRT) in the same language, or watch it on another device; muxdesk does not convert or remove it because that would lose the styles.",
                language_name(&language)
            )
        };
        limits.push(FixLimit {
            code: reason.code,
            text,
            needs_option: is_bitmap.then_some("drop_image_subtitles".to_string()),
        });
        return;
    };

    let mut changed = false;
    let mut diffs = Vec::new();
    match choice {
        TextSubChoice::Internal(text_index) => {
            for track in &mut plan.subtitle_ops {
                if track.action == TrackAction::Drop {
                    continue;
                }
                let is_source = track.orig_stream_index == index;
                let is_text = track.orig_stream_index == text_index;
                let before_default = track.new_default;
                let before_forced = track.new_forced;
                track.new_default = is_text;
                if is_source {
                    track.new_forced = false;
                }
                if track.new_default != before_default || track.new_forced != before_forced {
                    track.action = TrackAction::Modify;
                    changed = true;
                    let number = track.orig_stream_index + 1;
                    diffs.push(DiffLine {
                        kind: DiffKind::Modify,
                        text: subtitle_flag_text(track, number, before_default, before_forced),
                    });
                }
            }
        }
        TextSubChoice::External(ext_index) => {
            let ext = &media.external_subtitles[ext_index];
            for track in &mut plan.subtitle_ops {
                if track.action == TrackAction::Drop {
                    continue;
                }
                let is_source = track.orig_stream_index == index;
                let before_default = track.new_default;
                let before_forced = track.new_forced;
                track.new_default = false;
                if is_source {
                    track.new_forced = false;
                }
                if track.new_default != before_default || track.new_forced != before_forced {
                    track.action = TrackAction::Modify;
                    changed = true;
                    let number = track.orig_stream_index + 1;
                    diffs.push(DiffLine {
                        kind: DiffKind::Modify,
                        text: subtitle_flag_text(track, number, before_default, before_forced),
                    });
                }
            }
            for added in &mut plan.external_subs_to_add {
                added.default = added.path == ext.path;
            }
            if let Some(added) = plan
                .external_subs_to_add
                .iter_mut()
                .find(|added| added.path == ext.path)
            {
                added.default = true;
            } else {
                let flags = external_flags(true, ext.forced);
                plan.external_subs_to_add.push(PlannedExternalSub {
                    path: ext.path.clone(),
                    file_name: ext.file_name.clone(),
                    format: ext.format.clone(),
                    language: ext.detected_language.clone(),
                    title: None,
                    default: true,
                    forced: ext.forced,
                    match_reason: ext.match_reason.clone(),
                });
                diffs.push(DiffLine {
                    kind: DiffKind::Add,
                    text: tr!(
                        "Añadir subtítulo {}{} desde «{}»",
                        "Add {}{} subtitle from “{}”",
                        language_name(&ext.detected_language),
                        flags,
                        ext.file_name
                    ),
                });
                changed = true;
            }
        }
    }
    if changed {
        plan.has_changes = true;
        plan.diff_lines.extend(diffs);
        let source_codec = source.codec.to_ascii_uppercase();
        let text = match choice {
            TextSubChoice::Internal(text_index) => {
                let codec = media
                    .subtitle_tracks
                    .iter()
                    .find(|sub| sub.stream_index == text_index)
                    .map(|sub| sub.codec.to_ascii_uppercase())
                    .unwrap_or_default();
                if is_bitmap {
                    tr!(
                        "Usar el subtítulo de texto {} ({}) como subtítulo por defecto en lugar del de imagen {}.",
                        "Use the {} ({}) text subtitle as the default subtitle instead of the image {} one.",
                        language_name(&language),
                        codec,
                        source_codec
                    )
                } else {
                    tr!(
                        "Usar el subtítulo de texto {} ({}) como subtítulo por defecto en lugar del que lleva estilos, {}.",
                        "Use the {} ({}) text subtitle as the default subtitle instead of the styled {} one.",
                        language_name(&language),
                        codec,
                        source_codec
                    )
                }
            }
            TextSubChoice::External(ext_index) => {
                let ext = &media.external_subtitles[ext_index];
                if is_bitmap {
                    tr!(
                        "Incrustar el subtítulo externo «{}» y usarlo como subtítulo por defecto en lugar del de imagen {}.",
                        "Embed the external subtitle “{}” and use it as the default subtitle instead of the image {} one.",
                        ext.file_name,
                        source_codec
                    )
                } else {
                    tr!(
                        "Incrustar el subtítulo externo «{}» y usarlo como subtítulo por defecto en lugar del que lleva estilos, {}.",
                        "Embed the external subtitle “{}” and use it as the default subtitle instead of the styled {} one.",
                        ext.file_name,
                        source_codec
                    )
                }
            }
        };
        steps.push(FixStep {
            code: reason.code,
            text,
        });
    }
}

fn subtitle_flag_text(
    track: &PlannedTrack,
    number: u32,
    before_default: bool,
    before_forced: bool,
) -> String {
    let mut changes = Vec::new();
    if track.new_default != before_default {
        changes.push(if track.new_default {
            ts!(
                "pasa a ser la pista por defecto",
                "becomes the default track"
            )
        } else {
            ts!(
                "deja de ser la pista por defecto",
                "is no longer the default track"
            )
        });
    }
    if track.new_forced != before_forced {
        changes.push(if track.new_forced {
            ts!("pasa a ser forzado", "becomes forced")
        } else {
            ts!("deja de ser forzado", "is no longer forced")
        });
    }
    tr!(
        "Subtítulo {} ({}, {}): {}",
        "Subtitle {} ({}, {}): {}",
        number,
        language_name(&track.new_language),
        track.codec.to_ascii_uppercase(),
        changes.join(", ")
    )
}

fn external_flags(default: bool, forced: bool) -> String {
    let mut flags = Vec::new();
    if default {
        flags.push(ts!("por defecto", "default"));
    }
    if forced {
        flags.push(ts!("forzado", "forced"));
    }
    if flags.is_empty() {
        String::new()
    } else {
        format!(" ({})", flags.join(", "))
    }
}

fn find_text_sub(
    media: &MediaFile,
    profile: &DirectPlayProfile,
    plan: &FilePlan,
    language: &str,
    forced: bool,
    source_index: u32,
) -> Option<TextSubChoice> {
    // A forced track only holds a few lines: it never stands in for a full one,
    // nor the other way round.
    // Two tracks without a language may not hold the same one.
    if language == "und" {
        return None;
    }
    // Swapping one burned-in track for another helps nobody. Any other text format is at worst
    // converted by the server, which costs little.
    let usable_codec = |codec: &str| {
        !(profile.styled_subtitle_forces_transcode && is_styled_subtitle_codec(codec))
    };
    let internal = |supported_only: bool| {
        media.subtitle_tracks.iter().find(|sub| {
            !sub.is_bitmap
                && sub.stream_index != source_index
                && !sub.flags.commentary
                && sub.flags.forced == forced
                && normalize_language(&sub.language) == language
                && usable_codec(&sub.codec)
                && plan.subtitle_ops.iter().any(|track| {
                    track.orig_stream_index == sub.stream_index && track.action != TrackAction::Drop
                })
                && (!supported_only || profile.supports_subtitle_codec(&sub.codec))
        })
    };
    if let Some(sub) = internal(true).or_else(|| internal(false)) {
        return Some(TextSubChoice::Internal(sub.stream_index));
    }
    let embeddable = |ext: &&ExternalSubtitle| {
        matches!(
            ext.format.to_ascii_lowercase().as_str(),
            "srt" | "subrip" | "ass" | "ssa" | "vtt" | "webvtt"
        ) && usable_codec(&external_subtitle_codec(&ext.format))
    };
    let matching = || {
        media
            .external_subtitles
            .iter()
            .enumerate()
            .filter(|(_, ext)| {
                embeddable(ext)
                    && ext.forced == forced
                    && normalize_language(&ext.detected_language) == language
            })
    };
    if let Some((index, _)) = matching().find(|(_, ext)| {
        profile.supports_subtitle_codec(external_subtitle_codec(&ext.format).as_str())
    }) {
        return Some(TextSubChoice::External(index));
    }
    matching()
        .next()
        .map(|(index, _)| TextSubChoice::External(index))
}

fn drop_bitmap_subtitle(
    media: &MediaFile,
    plan: &mut FilePlan,
    stream_index: u32,
    code: ReasonCode,
    steps: &mut Vec<FixStep>,
) {
    let Some(track) = plan
        .subtitle_ops
        .iter_mut()
        .find(|track| track.orig_stream_index == stream_index && track.action != TrackAction::Drop)
    else {
        return;
    };
    track.action = TrackAction::Drop;
    track.reason = Some(ts!("subtítulo de imagen", "image subtitle").to_string());
    let language = track.new_language.clone();
    let codec = track.codec.clone();
    plan.has_changes = true;
    plan.diff_lines.push(DiffLine {
        kind: DiffKind::Remove,
        text: tr!(
            "Quitar subtítulo {} ({}, {})",
            "Remove {} ({}, {}) subtitle",
            language_name(&language),
            codec.to_ascii_uppercase(),
            stream_index + 1
        ),
    });
    steps.push(FixStep {
        code,
        text: tr!(
            "Quitar el subtítulo de imagen {} ({}).",
            "Remove the {} ({}) image subtitle.",
            language_name(&language),
            codec.to_ascii_uppercase()
        ),
    });
    let _ = media;
}

fn fix_container(
    media: &MediaFile,
    profile: &DirectPlayProfile,
    plan: &mut FilePlan,
    steps: &mut Vec<FixStep>,
    limits: &mut Vec<FixLimit>,
) {
    if !profile.supports_container("mp4") {
        limits.push(FixLimit {
            code: ReasonCode::ContainerNotSupported,
            text: ts!(
                "Este perfil no admite MP4; no se puede cambiar el contenedor.",
                "This profile does not support MP4, so the container cannot be changed."
            )
            .to_string(),
            needs_option: None,
        });
        return;
    }
    if !matches!(media.container, ContainerKind::Mkv | ContainerKind::WebM) {
        limits.push(FixLimit {
            code: ReasonCode::ContainerNotSupported,
            text: tr!(
                "Solo se puede pasar a MP4 desde MKV o WebM; este archivo es {}.",
                "Only MKV or WebM files can be moved to MP4; this file is {}.",
                media.container.as_str().to_ascii_uppercase()
            ),
            needs_option: None,
        });
        return;
    }
    match change_container_to_mp4(plan, media) {
        Ok(()) => {
            let output = plan.output_path();
            steps.push(FixStep {
                code: ReasonCode::ContainerNotSupported,
                text: tr!(
                    "Pasar a MP4 sin recodificar el vídeo; el resultado será {}.",
                    "Move to MP4 without re-encoding the video; the result will be {}.",
                    output.display()
                ),
            });
        }
        Err(err) => limits.push(FixLimit {
            code: ReasonCode::ContainerNotSupported,
            text: err,
            needs_option: None,
        }),
    }
}

fn external_subtitle_codec(format: &str) -> String {
    match format.to_ascii_lowercase().as_str() {
        "srt" | "subrip" => "subrip".to_string(),
        "vtt" | "webvtt" => "webvtt".to_string(),
        "ass" => "ass".to_string(),
        "ssa" => "ssa".to_string(),
        other => other.to_string(),
    }
}

/// The media as it would be after applying `plan`, without touching the disk.
pub fn media_after_plan(media: &MediaFile, plan: &FilePlan) -> MediaFile {
    if !plan.has_changes
        && plan.audio_to_add.is_empty()
        && plan.external_subs_to_add.is_empty()
        && plan.target_container.is_none()
    {
        return media.clone();
    }

    let output_container = plan
        .target_container
        .clone()
        .unwrap_or_else(|| media.container.clone());
    let output_path = plan.output_path();
    let file_name = output_path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| plan.file_name.clone());

    let mut video_tracks = Vec::new();
    for planned in &plan.video_ops {
        if planned.action == TrackAction::Drop {
            continue;
        }
        let Some(original) = media
            .video_tracks
            .iter()
            .find(|video| video.stream_index == planned.orig_stream_index)
        else {
            continue;
        };
        let mut video = original.clone();
        let index = video_tracks.len() as u32;
        video.track_index = index;
        video.stream_index = index;
        video.track_number = index + 1;
        video.language = planned.new_language.clone();
        video.title = planned.new_title.clone();
        video.flags.default = planned.new_default;
        video.flags.forced = planned.new_forced;
        video.flags.commentary = planned.commentary;
        video.flags.hearing_impaired = planned.hearing_impaired;
        video.flags.visual_impaired = planned.visual_impaired;
        video.flags.original = planned.original;
        video.flags.dub = planned.dub;
        video_tracks.push(video);
    }

    let mut audio_tracks = Vec::new();
    for planned in plan.kept_audio_ordered() {
        let Some(original) = media
            .audio_tracks
            .iter()
            .find(|audio| audio.stream_index == planned.orig_stream_index)
        else {
            continue;
        };
        let mut audio = original.clone();
        let index = audio_tracks.len() as u32;
        audio.track_index = index;
        audio.stream_index = index;
        audio.track_number = index + 1;
        audio.language = planned.new_language.clone();
        audio.title = planned.new_title.clone();
        audio.flags.default = planned.new_default;
        audio.flags.forced = planned.new_forced;
        audio.flags.commentary = planned.commentary;
        audio.flags.hearing_impaired = planned.hearing_impaired;
        audio.flags.visual_impaired = planned.visual_impaired;
        audio.flags.original = planned.original;
        audio.flags.dub = planned.dub;
        audio_tracks.push(audio);
    }
    for conv in &plan.audio_to_add {
        let sample_rate = media
            .audio_tracks
            .iter()
            .find(|audio| audio.stream_index == conv.source_stream_index)
            .and_then(|audio| audio.sample_rate);
        let index = audio_tracks.len() as u32;
        audio_tracks.push(AudioTrack {
            track_index: index,
            stream_index: index,
            track_number: index + 1,
            codec: conv.target.as_str().to_string(),
            codec_raw: conv.target.as_str().to_string(),
            channels: Some(conv.channels),
            sample_rate,
            bit_depth: None,
            language: conv.language.clone(),
            title: conv.title.clone(),
            flags: TrackFlags {
                default: conv.default,
                ..Default::default()
            },
        });
    }

    let is_mp4_family = matches!(
        output_container,
        ContainerKind::Mp4 | ContainerKind::M4v | ContainerKind::Mov
    );
    let convert_subtitles = plan.target_container.as_ref() == Some(&ContainerKind::Mp4)
        || (is_mp4_family && !plan.external_subs_to_add.is_empty());

    let mut subtitle_tracks = Vec::new();
    for planned in plan.kept_subtitles_ordered() {
        let Some(original) = media
            .subtitle_tracks
            .iter()
            .find(|sub| sub.stream_index == planned.orig_stream_index)
        else {
            continue;
        };
        let mut sub = original.clone();
        let index = subtitle_tracks.len() as u32;
        sub.track_index = index;
        sub.stream_index = index;
        sub.track_number = index + 1;
        sub.language = planned.new_language.clone();
        sub.title = planned.new_title.clone();
        sub.flags.default = planned.new_default;
        sub.flags.forced = planned.new_forced;
        sub.flags.commentary = planned.commentary;
        sub.flags.hearing_impaired = planned.hearing_impaired;
        sub.flags.visual_impaired = planned.visual_impaired;
        sub.flags.original = planned.original;
        sub.flags.dub = planned.dub;
        if convert_subtitles && !sub.is_bitmap {
            sub.codec = "mov_text".to_string();
            sub.codec_raw = "mov_text".to_string();
            sub.is_bitmap = false;
        }
        subtitle_tracks.push(sub);
    }
    let mut external_subtitles = media.external_subtitles.clone();
    for ext in &plan.external_subs_to_add {
        let index = subtitle_tracks.len() as u32;
        let codec = if convert_subtitles {
            "mov_text".to_string()
        } else {
            external_subtitle_codec(&ext.format)
        };
        subtitle_tracks.push(SubtitleTrack {
            track_index: index,
            stream_index: index,
            track_number: index + 1,
            codec: codec.clone(),
            codec_raw: codec,
            is_bitmap: false,
            language: ext.language.clone(),
            title: ext.title.clone(),
            flags: TrackFlags {
                default: ext.default,
                forced: ext.forced,
                ..Default::default()
            },
        });
        external_subtitles.retain(|existing| existing.path != ext.path);
    }

    MediaFile {
        path: output_path,
        file_name,
        size_bytes: media.size_bytes,
        mtime_secs: media.mtime_secs,
        container: output_container,
        duration_ms: media.duration_ms,
        title: media.title.clone(),
        video_tracks,
        audio_tracks,
        subtitle_tracks,
        attachments: media.attachments.clone(),
        external_subtitles,
        chapter_count: media.chapter_count,
        attachment_count: media.attachment_count,
        parser_source: media.parser_source,
        parse_warning: media.parse_warning.clone(),
    }
}
