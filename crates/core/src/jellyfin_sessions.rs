//! Active Jellyfin playback sessions and why Jellyfin is transcoding them.
//!
//! DTO field names come from Jellyfin's own source:
//! - `SessionInfoDto`: <https://github.com/jellyfin/jellyfin/blob/master/MediaBrowser.Model/Dto/SessionInfoDto.cs>
//! - `BaseItemDto`: <https://github.com/jellyfin/jellyfin/blob/master/MediaBrowser.Model/Dto/BaseItemDto.cs>
//! - `PlayerStateInfo` / `PlayMethod`: <https://github.com/jellyfin/jellyfin/blob/master/MediaBrowser.Model/Session/PlayerStateInfo.cs> and <https://github.com/jellyfin/jellyfin/blob/master/MediaBrowser.Model/Session/PlayMethod.cs>
//! - `TranscodingInfo`: <https://github.com/jellyfin/jellyfin/blob/master/MediaBrowser.Model/Session/TranscodingInfo.cs>
//! - `TranscodeReason`: <https://github.com/jellyfin/jellyfin/blob/master/MediaBrowser.Model/Session/TranscodeReason.cs>

use crate::jellyfin::{JellyfinConfig, check_status, http_request, validate_base_url};
use crate::{tr, ts};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayMethod {
    DirectPlay,
    DirectStream,
    Transcode,
    Unknown,
}

impl PlayMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DirectPlay => "direct_play",
            Self::DirectStream => "direct_stream",
            Self::Transcode => "transcode",
            Self::Unknown => "unknown",
        }
    }
}

impl std::fmt::Display for PlayMethod {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A Jellyfin transcode reason. The raw server name is kept, including names
/// unknown to this version of muxdesk.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TranscodeReason {
    pub name: String,
}

impl TranscodeReason {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }

    pub fn is_known(&self) -> bool {
        known_explanation(&self.name).is_some()
    }

    /// Plain explanation in the current interface language. Unknown names are
    /// shown exactly as the server sent them.
    pub fn explanation(&self) -> String {
        known_explanation(&self.name)
            .map(str::to_string)
            .unwrap_or_else(|| self.name.clone())
    }
}

fn known_explanation(name: &str) -> Option<&'static str> {
    Some(match name {
        "ContainerNotSupported" => ts!(
            "El contenedor no es compatible con este cliente.",
            "The container format is not supported by this client."
        ),
        "VideoCodecNotSupported" => ts!(
            "El códec de vídeo no es compatible con este cliente.",
            "The video codec is not supported by this client."
        ),
        "AudioCodecNotSupported" => ts!(
            "El códec de audio no es compatible con este cliente.",
            "The audio codec is not supported by this client."
        ),
        "SubtitleCodecNotSupported" => ts!(
            "El códec de subtítulos no es compatible con este cliente.",
            "The subtitle codec is not supported by this client."
        ),
        "AudioIsExternal" => ts!(
            "El audio está en un archivo externo y debe incrustarse.",
            "The audio is in an external file and has to be muxed in."
        ),
        "SecondaryAudioNotSupported" => ts!(
            "El cliente no admite una pista de audio secundaria.",
            "The client does not support a secondary audio track."
        ),
        "StreamCountExceedsLimit" => ts!(
            "El archivo tiene más pistas de las que admite el cliente.",
            "The file has more streams than the client allows."
        ),
        "VideoProfileNotSupported" => ts!(
            "El perfil del vídeo no es compatible con este cliente.",
            "The video profile is not supported by this client."
        ),
        "VideoRangeTypeNotSupported" => ts!(
            "El rango de vídeo (HDR/SDR) no es compatible con este cliente.",
            "The video range (HDR/SDR) is not supported by this client."
        ),
        "VideoCodecTagNotSupported" => ts!(
            "La etiqueta del códec de vídeo no es compatible con este cliente.",
            "The video codec tag is not supported by this client."
        ),
        "VideoLevelNotSupported" => ts!(
            "El nivel del códec de vídeo no es compatible con este cliente.",
            "The video level is not supported by this client."
        ),
        "VideoResolutionNotSupported" => ts!(
            "La resolución del vídeo no es compatible con este cliente.",
            "The video resolution is not supported by this client."
        ),
        "VideoBitDepthNotSupported" => ts!(
            "La profundidad de color del vídeo no es compatible con este cliente.",
            "The video bit depth is not supported by this client."
        ),
        "VideoFramerateNotSupported" => ts!(
            "La frecuencia de fotogramas no es compatible con este cliente.",
            "The video frame rate is not supported by this client."
        ),
        "VideoRotationNotSupported" => ts!(
            "La rotación del vídeo no es compatible con este cliente.",
            "The video rotation is not supported by this client."
        ),
        "RefFramesNotSupported" => ts!(
            "El número de fotogramas de referencia no es compatible con este cliente.",
            "The number of reference frames is not supported by this client."
        ),
        "AnamorphicVideoNotSupported" => ts!(
            "El vídeo anamórfico no es compatible con este cliente.",
            "Anamorphic video is not supported by this client."
        ),
        "InterlacedVideoNotSupported" => ts!(
            "El vídeo entrelazado no es compatible con este cliente.",
            "Interlaced video is not supported by this client."
        ),
        "AudioChannelsNotSupported" => ts!(
            "El número de canales de audio no es compatible con este cliente.",
            "The audio channel count is not supported by this client."
        ),
        "AudioProfileNotSupported" => ts!(
            "El perfil de audio no es compatible con este cliente.",
            "The audio profile is not supported by this client."
        ),
        "AudioSampleRateNotSupported" => ts!(
            "La frecuencia de muestreo del audio no es compatible con este cliente.",
            "The audio sample rate is not supported by this client."
        ),
        "AudioBitDepthNotSupported" => ts!(
            "La profundidad de bits del audio no es compatible con este cliente.",
            "The audio bit depth is not supported by this client."
        ),
        "ContainerBitrateExceedsLimit" => ts!(
            "El bitrate total supera el límite del cliente o de la red.",
            "The overall bitrate exceeds the client or network limit."
        ),
        "VideoBitrateNotSupported" => ts!(
            "El bitrate de vídeo no es compatible con este cliente.",
            "The video bitrate is not supported by this client."
        ),
        "AudioBitrateNotSupported" => ts!(
            "El bitrate de audio no es compatible con este cliente.",
            "The audio bitrate is not supported by this client."
        ),
        "UnknownVideoStreamInfo" => ts!(
            "No se pudo leer la información del vídeo.",
            "The video stream information could not be read."
        ),
        "UnknownAudioStreamInfo" => ts!(
            "No se pudo leer la información del audio.",
            "The audio stream information could not be read."
        ),
        "DirectPlayError" => ts!(
            "Jellyfin intentó reproducir directamente pero falló.",
            "Jellyfin tried direct play but it failed."
        ),
        _ => return None,
    })
}

/// One active playback session, without user names, user ids, addresses or tokens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackSession {
    pub client: String,
    pub device_name: String,
    pub item_name: String,
    pub series_name: Option<String>,
    pub server_path: Option<String>,
    pub play_method: PlayMethod,
    pub transcode_reasons: Vec<TranscodeReason>,
    pub video_direct: Option<bool>,
    pub audio_direct: Option<bool>,
    pub target_container: Option<String>,
    pub target_video_codec: Option<String>,
    pub target_audio_codec: Option<String>,
    pub target_bitrate: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct SessionDto {
    play_state: Option<PlayStateDto>,
    client: Option<String>,
    device_name: Option<String>,
    now_playing_item: Option<BaseItemDto>,
    transcoding_info: Option<TranscodingInfoDto>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct PlayStateDto {
    play_method: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct BaseItemDto {
    name: Option<String>,
    series_name: Option<String>,
    path: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct TranscodingInfoDto {
    audio_codec: Option<String>,
    video_codec: Option<String>,
    container: Option<String>,
    is_video_direct: Option<bool>,
    is_audio_direct: Option<bool>,
    bitrate: Option<i64>,
    transcode_reasons: Option<Value>,
}

/// Parse the JSON returned by `GET /Sessions`, keeping only sessions that have a
/// `NowPlayingItem`. Missing or null fields are treated as absent.
pub fn parse_sessions(json: &str) -> Result<Vec<PlaybackSession>, String> {
    let sessions: Vec<SessionDto> = serde_json::from_str(json).map_err(|e| {
        tr!(
            "JSON de sesiones de Jellyfin inválido: {e}",
            "Invalid Jellyfin sessions JSON: {e}"
        )
    })?;
    Ok(sessions.into_iter().filter_map(session_from_dto).collect())
}

fn session_from_dto(session: SessionDto) -> Option<PlaybackSession> {
    let item = session.now_playing_item?;
    let play_state = session.play_state.unwrap_or_default();
    let info = session.transcoding_info;
    Some(PlaybackSession {
        client: session.client.unwrap_or_default(),
        device_name: session.device_name.unwrap_or_default(),
        item_name: item.name.unwrap_or_default(),
        series_name: non_blank(item.series_name),
        server_path: non_blank(item.path),
        play_method: parse_play_method(play_state.play_method.as_ref()),
        transcode_reasons: parse_transcode_reasons(
            info.as_ref().and_then(|i| i.transcode_reasons.as_ref()),
        ),
        video_direct: info.as_ref().and_then(|i| i.is_video_direct),
        audio_direct: info.as_ref().and_then(|i| i.is_audio_direct),
        target_container: info.as_ref().and_then(|i| non_blank(i.container.clone())),
        target_video_codec: info.as_ref().and_then(|i| non_blank(i.video_codec.clone())),
        target_audio_codec: info.as_ref().and_then(|i| non_blank(i.audio_codec.clone())),
        target_bitrate: info.as_ref().and_then(|i| i.bitrate),
    })
}

fn non_blank(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.trim().is_empty())
}

fn parse_play_method(value: Option<&Value>) -> PlayMethod {
    match value {
        Some(Value::String(name)) => {
            let normalized: String = name
                .chars()
                .filter(|c| !matches!(c, '_' | '-' | ' ' | '\t'))
                .collect::<String>()
                .to_ascii_lowercase();
            match normalized.as_str() {
                "directplay" | "2" => PlayMethod::DirectPlay,
                "directstream" | "1" => PlayMethod::DirectStream,
                "transcode" | "0" => PlayMethod::Transcode,
                _ => PlayMethod::Unknown,
            }
        }
        Some(Value::Number(number)) => match number.as_i64() {
            Some(2) => PlayMethod::DirectPlay,
            Some(1) => PlayMethod::DirectStream,
            Some(0) => PlayMethod::Transcode,
            _ => PlayMethod::Unknown,
        },
        _ => PlayMethod::Unknown,
    }
}

fn parse_transcode_reasons(value: Option<&Value>) -> Vec<TranscodeReason> {
    let mut reasons = Vec::new();
    let mut push_tokens = |text: &str| {
        for token in text.split(',') {
            let token = token.trim();
            if !token.is_empty() {
                reasons.push(TranscodeReason::new(token));
            }
        }
    };
    match value {
        Some(Value::String(text)) => push_tokens(text),
        Some(Value::Array(items)) => {
            for item in items {
                if let Some(text) = item.as_str() {
                    push_tokens(text);
                }
            }
        }
        _ => {}
    }
    reasons
}

/// Fetch the active playback sessions (`NowPlayingItem != null`) from Jellyfin.
/// This is read-only: it only sends `GET /Sessions`.
pub fn active_sessions(cfg: &JellyfinConfig) -> Result<Vec<PlaybackSession>, String> {
    let base = validate_base_url(cfg).map_err(|e| redact_key(e, &cfg.api_key))?;
    let (status, body) = http_request(&base, "GET", "/Sessions", &cfg.api_key)
        .map_err(|e| redact_key(e, &cfg.api_key))?;
    check_status(status, &body).map_err(|e| redact_key(e, &cfg.api_key))?;
    parse_sessions(&body).map_err(|e| redact_key(e, &cfg.api_key))
}

fn redact_key(message: String, api_key: &str) -> String {
    let mut redacted = message;
    for secret in [api_key.trim(), api_key] {
        if !secret.is_empty() {
            redacted = redacted.replace(secret, "[redacted]");
        }
    }
    redacted
}

/// Maps a path as seen by the Jellyfin server to the same file on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathMapping {
    server_prefix: String,
    local_prefix: PathBuf,
}

impl PathMapping {
    /// Parse `SERVER_PATH=LOCAL_PATH`. Server paths may use `/` or `\`.
    pub fn parse(spec: &str) -> Result<Self, String> {
        let (server, local) = spec.split_once('=').ok_or_else(|| {
            ts!(
                "Cada --map debe tener la forma RUTA_SERVIDOR=RUTA_LOCAL.",
                "Each --map must have the form SERVER_PATH=LOCAL_PATH."
            )
            .to_string()
        })?;
        let server_prefix = normalize_server_path(server);
        let local = local.trim();
        if server_prefix.is_empty() || local.is_empty() {
            return Err(ts!(
                "Cada --map necesita una ruta de servidor y una ruta local no vacías.",
                "Each --map needs a non-empty server path and local path."
            )
            .to_string());
        }
        Ok(Self {
            server_prefix,
            local_prefix: PathBuf::from(local),
        })
    }

    pub fn server_prefix(&self) -> &str {
        &self.server_prefix
    }

    pub fn local_prefix(&self) -> &Path {
        &self.local_prefix
    }
}

pub fn parse_path_mapping(spec: &str) -> Result<PathMapping, String> {
    PathMapping::parse(spec)
}

/// Find the longest matching server prefix at a path-component boundary and
/// replace it with its local prefix.
pub fn map_server_path(server_path: &str, mappings: &[PathMapping]) -> Option<PathBuf> {
    let path = normalize_server_path(server_path);
    if path.is_empty() {
        return None;
    }
    let mut best: Option<(&PathMapping, &str)> = None;
    for mapping in mappings {
        if let Some(rest) = strip_server_prefix(&path, &mapping.server_prefix)
            && best.is_none_or(|(current, _)| {
                mapping.server_prefix.len() > current.server_prefix.len()
            })
        {
            best = Some((mapping, rest));
        }
    }
    let (mapping, rest) = best?;
    let mut local = mapping.local_prefix.clone();
    for component in rest.split('/') {
        match component {
            "" | "." => {}
            ".." => return None,
            other => local.push(other),
        }
    }
    Some(local)
}

fn normalize_server_path(raw: &str) -> String {
    let replaced = raw.trim().replace('\\', "/");
    let trimmed = replaced.trim_end_matches('/');
    if trimmed.is_empty() {
        if replaced.starts_with('/') {
            "/".to_string()
        } else {
            String::new()
        }
    } else {
        trimmed.to_string()
    }
}

fn strip_server_prefix<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    if prefix == "/" {
        return path.strip_prefix('/');
    }
    if path == prefix {
        return Some("");
    }
    path.strip_prefix(prefix)?.strip_prefix('/')
}
