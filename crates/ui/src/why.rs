//! The "Why" of a verdict in few words. The backend sends a code and a subject ("DTS 5.1"); the
//! wording is ours, so it fits the column in both languages.

use crate::model::{Lang, NoFix, Reason, ReasonCode, Verdict};

/// "DTS 5.1 not supported".
pub(crate) fn short(lang: Lang, reason: &Reason) -> String {
    use ReasonCode::*;
    let what = reason.subject.as_str();
    let (en, es) = match reason.code {
        ContainerNotSupported
        | VideoCodecNotSupported
        | VideoBitDepthNotSupported
        | VideoChromaNotSupported
        | VideoRangeNotSupported
        | AudioCodecNotSupported => ("{} not supported", "{} no compatible"),
        VideoResolutionNotSupported => ("{} is too large", "{} es demasiado grande"),
        VideoFramerateNotSupported => ("{} is too fast", "{} es demasiado rápido"),
        BitrateExceedsLimit => ("{} is too much", "{} es demasiado"),
        VideoDetailsUnknown => ("Video details missing", "Faltan datos del vídeo"),
        NoVideoTrack => ("No video track", "Sin pista de vídeo"),
        AudioChannelsNotSupported => ("{}: too many channels", "{}: demasiados canales"),
        BitmapSubtitleActive => ("{} subtitles are images", "Subtítulos {} de imagen"),
        BitmapSubtitleOptional => (
            "{} subtitles, only if turned on",
            "Subtítulos {}, solo si se activan",
        ),
        SubtitleCodecNotSupported => ("{} subtitles not supported", "Subtítulos {} no compatibles"),
        StyledSubtitleActive => ("{} subtitles have styles", "Subtítulos {} con estilos"),
        Unreadable => ("Cannot be read", "No se puede leer"),
    };
    lang.t(en, es).replace("{}", what)
}

/// The main reason and how many more there are, for the table.
pub(crate) fn main_reason(lang: Lang, verdict: &Verdict) -> Option<(&Reason, String)> {
    let first = verdict.reasons.first()?;
    let more = verdict.reasons.len() - 1;
    let mut text = short(lang, first);
    if more > 0 {
        text.push_str(&format!(" +{more}"));
    }
    Some((first, text))
}

/// Why there is no Fix button, and what the person can do instead.
pub(crate) fn no_fix(lang: Lang, why: NoFix) -> &'static str {
    match why {
        NoFix::VideoItself => lang.t(
            "The picture itself would have to be re-encoded, and that loses quality. muxdesk does not do it. Watch it on another device or look for another copy.",
            "Habría que recodificar la propia imagen, y eso pierde calidad. muxdesk no lo hace. Míralo en otro dispositivo o busca otra copia.",
        ),
        NoFix::Unreadable => lang.t(
            "The file cannot be read, so it cannot be repaired here. Copy or download it again.",
            "El archivo no se puede leer, así que aquí no se puede reparar. Cópialo o descárgalo otra vez.",
        ),
        NoFix::Unknown => lang.t(
            "The file does not say enough about itself. Try it on the device: it may play.",
            "El archivo no da datos suficientes. Pruébalo en el dispositivo: puede que funcione.",
        ),
    }
}
