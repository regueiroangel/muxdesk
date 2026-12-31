//! Text in both languages. A sentence is written once, in both, where it is used:
//! `lang.t("Open folder", "Abrir carpeta")`. Words used in several places live here.

use crate::backend::{Error, ErrorKind};
use crate::model::{Lang, Layer, Status, Tool};

impl Lang {
    pub fn t(self, en: &'static str, es: &'static str) -> &'static str {
        match self {
            Lang::En => en,
            Lang::Es => es,
        }
    }

    /// `n` with the right noun: `lang.n(3, ["video", "videos"], ["vídeo", "vídeos"])`.
    pub fn n(self, n: usize, en: [&str; 2], es: [&str; 2]) -> String {
        let forms = match self {
            Lang::En => en,
            Lang::Es => es,
        };
        format!("{n} {}", forms[usize::from(n != 1)])
    }

    pub fn videos(self, n: usize) -> String {
        self.n(n, ["video", "videos"], ["vídeo", "vídeos"])
    }
}

pub(crate) fn status(lang: Lang, status: Status) -> &'static str {
    match status {
        Status::Direct => lang.t("Direct", "Directo"),
        Status::Light => lang.t("Light conversion", "Conversión ligera"),
        Status::Transcode => lang.t("Transcode", "Transcodifica"),
        Status::Unverified => lang.t("Unverified", "Sin verificar"),
    }
}

/// What a status means, in one sentence.
pub(crate) fn status_meaning(lang: Lang, status: Status) -> &'static str {
    match status {
        Status::Direct => lang.t(
            "The device plays the file as it is.",
            "El dispositivo reproduce el archivo tal cual.",
        ),
        Status::Light => lang.t(
            "The server changes the container or the audio. It costs little.",
            "El servidor cambia el contenedor o el audio. Cuesta poco.",
        ),
        Status::Transcode => lang.t(
            "The server re-encodes the picture. It needs a lot of power.",
            "El servidor recodifica la imagen. Exige mucha potencia.",
        ),
        Status::Unverified => lang.t(
            "The file does not say enough to be sure.",
            "El archivo no da datos suficientes para saberlo.",
        ),
    }
}

pub(crate) fn layer(lang: Lang, layer: Layer) -> &'static str {
    match layer {
        Layer::Container => lang.t("Container", "Contenedor"),
        Layer::Video => lang.t("Video", "Vídeo"),
        Layer::Audio => "Audio",
        Layer::Subtitles => lang.t("Subtitles", "Subtítulos"),
    }
}

fn tool(tool: Tool) -> &'static str {
    match tool {
        Tool::Ffmpeg => "ffmpeg",
        Tool::Ffprobe => "ffprobe",
        Tool::Mkvmerge => "mkvmerge",
        Tool::Alass => "alass",
    }
}

/// What happened and what to do about it. The only place that turns an [`ErrorKind`] into words.
pub(crate) fn error(lang: Lang, error: &Error) -> String {
    let fixed = match error.kind {
        ErrorKind::MissingTool(missing) => {
            let name = tool(missing);
            return match lang {
                Lang::En => format!("{name} is missing. Install it and try again."),
                Lang::Es => format!("Falta {name}. Instálalo y prueba otra vez."),
            };
        }
        ErrorKind::NotAvailableYet => lang.t(
            "This version of muxdesk cannot do this yet.",
            "Esta versión de muxdesk aún no puede hacer esto.",
        ),
        ErrorKind::Cancelled => lang.t("Cancelled.", "Cancelado."),
        ErrorKind::NotFound => lang.t(
            "It is not there. It may have been moved or the disk may be off.",
            "No está. Puede que se haya movido o que el disco esté apagado.",
        ),
        ErrorKind::NotAllowed => lang.t(
            "muxdesk has no permission here. Check the folder permissions.",
            "muxdesk no tiene permiso aquí. Revisa los permisos de la carpeta.",
        ),
        ErrorKind::Unreadable => lang.t(
            "The file cannot be read. It may be damaged.",
            "No se puede leer el archivo. Puede estar dañado.",
        ),
        ErrorKind::Busy => lang.t(
            "Other files are being written. Wait until that ends.",
            "Se están escribiendo otros archivos. Espera a que termine.",
        ),
        ErrorKind::PlanOutdated => lang.t(
            "The files changed after this plan was made. Make it again.",
            "Los archivos han cambiado desde que se hizo el plan. Hazlo otra vez.",
        ),
        ErrorKind::NoSpace => lang.t(
            "There is not enough free space.",
            "No hay espacio libre suficiente.",
        ),
        ErrorKind::Unreachable => lang.t(
            "The server does not answer. Check the address and that it is on.",
            "El servidor no responde. Revisa la dirección y que esté encendido.",
        ),
        ErrorKind::WrongKey => lang.t(
            "The server does not accept the API key.",
            "El servidor no acepta la clave de API.",
        ),
        ErrorKind::Other => lang.t("Something went wrong.", "Algo ha fallado."),
    };
    fixed.to_owned()
}

/// Name of an ISO 639-2 language, or its code when it has no name here.
pub(crate) fn language(lang: Lang, code: &str) -> String {
    let name = match code {
        "" | "und" => lang.t("No language", "Sin idioma"),
        "ara" => lang.t("Arabic", "Árabe"),
        "bul" => lang.t("Bulgarian", "Búlgaro"),
        "cat" => lang.t("Catalan", "Catalán"),
        "ces" => lang.t("Czech", "Checo"),
        "dan" => lang.t("Danish", "Danés"),
        "deu" => lang.t("German", "Alemán"),
        "ell" => lang.t("Greek", "Griego"),
        "eng" => lang.t("English", "Inglés"),
        "eus" => lang.t("Basque", "Euskera"),
        "fin" => lang.t("Finnish", "Finés"),
        "fra" => lang.t("French", "Francés"),
        "glg" => lang.t("Galician", "Gallego"),
        "heb" => lang.t("Hebrew", "Hebreo"),
        "hin" => "Hindi",
        "hun" => lang.t("Hungarian", "Húngaro"),
        "ind" => lang.t("Indonesian", "Indonesio"),
        "ita" => lang.t("Italian", "Italiano"),
        "jpn" => lang.t("Japanese", "Japonés"),
        "kor" => lang.t("Korean", "Coreano"),
        "nld" => lang.t("Dutch", "Neerlandés"),
        "nor" => lang.t("Norwegian", "Noruego"),
        "pol" => lang.t("Polish", "Polaco"),
        "por" => lang.t("Portuguese", "Portugués"),
        "ron" => lang.t("Romanian", "Rumano"),
        "rus" => lang.t("Russian", "Ruso"),
        "spa" => lang.t("Spanish", "Español"),
        "swe" => lang.t("Swedish", "Sueco"),
        "tha" => lang.t("Thai", "Tailandés"),
        "tur" => lang.t("Turkish", "Turco"),
        "ukr" => lang.t("Ukrainian", "Ucraniano"),
        "vie" => lang.t("Vietnamese", "Vietnamita"),
        "zho" => lang.t("Chinese", "Chino"),
        other => return other.to_uppercase(),
    };
    name.to_owned()
}
