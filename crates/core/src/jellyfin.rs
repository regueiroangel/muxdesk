use crate::{tr, ts};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv6Addr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const CONFIG_FILE: &str = "jellyfin.toml";
const CONFIG_DIR: &str = "muxdesk";
/// Folder that holds `jellyfin.toml`, instead of the user configuration directory.
const CONFIG_DIR_ENV: &str = "MUXDESK_CONFIG_DIR";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JellyfinConfig {
    pub enabled: bool,
    /// Base server URL, e.g. `http://192.168.1.10:8096` or `https://jellyfin.example.com`.
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    /// When set, refreshes this specific item/library instead of the whole library.
    pub library_id: Option<String>,
}

impl JellyfinConfig {
    /// Base URL with surrounding whitespace and trailing slashes removed.
    pub fn normalized_base_url(&self) -> String {
        self.base_url.trim().trim_end_matches('/').to_string()
    }
}

/// What can be told about the saved connection without revealing the API key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JellyfinStatus {
    /// There is a server URL and an API key, so a refresh can be sent.
    pub configured: bool,
    pub enabled: bool,
    pub base_url: String,
    pub has_api_key: bool,
    pub library_id: Option<String>,
    pub config_path: Option<PathBuf>,
}

pub fn jellyfin_status(cfg: &JellyfinConfig) -> JellyfinStatus {
    let base_url = cfg.normalized_base_url();
    let has_api_key = !cfg.api_key.trim().is_empty();
    JellyfinStatus {
        configured: !base_url.is_empty() && has_api_key,
        enabled: cfg.enabled,
        base_url,
        has_api_key,
        library_id: cfg.library_id.clone().filter(|id| !id.trim().is_empty()),
        config_path: jellyfin_config_path(),
    }
}

/// Load `jellyfin.toml` from the user config directory, returning defaults if absent/invalid.
pub fn load_jellyfin_config() -> JellyfinConfig {
    let Some(path) = jellyfin_config_path() else {
        return JellyfinConfig::default();
    };
    let Ok(text) = fs::read_to_string(&path) else {
        return JellyfinConfig::default();
    };
    toml::from_str::<JellyfinConfig>(&text).unwrap_or_default()
}

/// Persist `jellyfin.toml` into the user config directory.
pub fn save_jellyfin_config(cfg: &JellyfinConfig) -> Result<(), String> {
    let path = jellyfin_config_path().ok_or_else(|| {
        ts!(
            "No se pudo determinar el directorio de configuración del usuario.",
            "Could not determine the user configuration directory."
        )
        .to_string()
    })?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            tr!(
                "No se pudo crear {}: {e}",
                "Could not create {}: {e}",
                parent.display()
            )
        })?;
    }
    let text = toml::to_string_pretty(cfg).map_err(|e| {
        tr!(
            "No se pudo serializar la configuración de Jellyfin: {e}",
            "Could not serialize the Jellyfin settings: {e}"
        )
    })?;
    write_private(&path, &text).map_err(|e| {
        tr!(
            "No se pudo escribir {}: {e}",
            "Could not write {}: {e}",
            path.display()
        )
    })
}

/// The file holds an administrator key, so only its owner may read it.
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    // A linked file (dotfiles, server setups) stays a link.
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    crate::fsutil::write_atomic(&target, text.as_bytes(), true)
}

/// `jellyfin.toml` in `MUXDESK_CONFIG_DIR` when set, else in the user configuration directory.
pub fn jellyfin_config_path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(CONFIG_DIR_ENV).filter(|dir| !dir.is_empty()) {
        return Some(PathBuf::from(dir).join(CONFIG_FILE));
    }
    dirs::config_dir().map(|dir| dir.join(CONFIG_DIR).join(CONFIG_FILE))
}

/// Query the Jellyfin server info to verify connectivity and credentials.
///
/// With an API key it asks `GET /System/Info`, which only answers when the key is valid.
/// Without one it can only check that the server is reachable (`GET /System/Info/Public`).
pub fn test_connection(cfg: &JellyfinConfig) -> Result<String, String> {
    let base = validate_base_url(cfg)?;
    let has_key = !cfg.api_key.trim().is_empty();
    let endpoint = if has_key {
        "/System/Info"
    } else {
        "/System/Info/Public"
    };
    let (status, body) = http_request(&base, "GET", endpoint, &cfg.api_key)?;
    check_status(status, &body)?;
    let server = describe_server(&body);
    Ok(if has_key {
        tr!("{server}: API key válida.", "{server}: API key is valid.")
    } else {
        tr!(
            "{server} responde. Falta la API key para poder actualizar la biblioteca.",
            "{server} responds. An API key is needed to refresh the library."
        )
    })
}

fn describe_server(body: &str) -> String {
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(body) {
        let name = json.get("ServerName").and_then(|v| v.as_str());
        let version = json.get("Version").and_then(|v| v.as_str());
        match (name, version) {
            (Some(n), Some(v)) => return format!("Jellyfin '{n}' v{v}"),
            (Some(n), None) => return format!("Jellyfin '{n}'"),
            (None, Some(v)) => return format!("Jellyfin v{v}"),
            _ => {}
        }
    }
    "Jellyfin".to_string()
}

pub(crate) fn check_status(status: u16, body: &str) -> Result<(), String> {
    match status {
        200..=299 => Ok(()),
        401 => Err(ts!(
            "Jellyfin no acepta la API key (HTTP 401). Crea una en Panel de control, Claves API.",
            "Jellyfin rejected the API key (HTTP 401). Create one in Dashboard, API Keys."
        )
        .to_string()),
        403 => Err(ts!(
            "La API key no tiene permiso de administrador (HTTP 403).",
            "The API key has no administrator permission (HTTP 403)."
        )
        .to_string()),
        _ => Err(tr!(
            "Jellyfin respondió HTTP {status}{}",
            "Jellyfin answered HTTP {status}{}",
            error_suffix(body)
        )),
    }
}

/// Jellyfin 12 rejects the old `X-Emby-Token` header; this form works on old and new servers.
fn auth_header(api_key: &str) -> Option<String> {
    let key: String = api_key
        .trim()
        .chars()
        .filter(|c| !c.is_control() && *c != '"')
        .collect();
    (!key.is_empty()).then(|| format!("Authorization: MediaBrowser Token=\"{key}\""))
}

/// Trigger a Jellyfin library refresh (or a single item refresh when `library_id` is set).
pub fn trigger_library_refresh(cfg: &JellyfinConfig) -> Result<String, String> {
    let base = validate_base_url(cfg)?;
    let (endpoint, is_item) = match cfg.library_id.as_deref().map(str::trim) {
        Some(id) if !id.is_empty() => {
            validate_library_id(id)?;
            (
                format!(
                    "/Items/{id}/Refresh?Recursive=true&MetadataRefreshMode=Default&ImageRefreshMode=Default"
                ),
                true,
            )
        }
        _ => ("/Library/Refresh".to_string(), false),
    };
    let (status, body) = http_request(&base, "POST", &endpoint, &cfg.api_key)?;
    check_status(status, &body)?;
    Ok(if is_item {
        ts!(
            "Actualización de elemento enviada a Jellyfin.",
            "Item refresh sent to Jellyfin."
        )
        .to_string()
    } else {
        ts!(
            "Actualización de biblioteca enviada a Jellyfin.",
            "Library refresh sent to Jellyfin."
        )
        .to_string()
    })
}

pub(crate) fn validate_base_url(cfg: &JellyfinConfig) -> Result<String, String> {
    let base = cfg.normalized_base_url();
    if base.is_empty() {
        return Err(ts!(
            "La URL base de Jellyfin está vacía.",
            "The Jellyfin base URL is empty."
        )
        .to_string());
    }
    if !base.starts_with("http://") && !base.starts_with("https://") {
        return Err(ts!(
            "La URL de Jellyfin debe empezar por http:// o https://.",
            "The Jellyfin URL must start with http:// or https://."
        )
        .to_string());
    }
    // The URL goes verbatim into the request line and the Host header.
    if base.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(ts!(
            "La URL de Jellyfin no puede contener espacios ni caracteres de control.",
            "The Jellyfin URL cannot contain spaces or control characters."
        )
        .to_string());
    }
    let (_, rest) = base.split_once("://").unwrap_or_default();
    let authority = rest.split('/').next().unwrap_or_default();
    if rest.contains(['?', '#']) || !is_valid_authority(authority) {
        return Err(ts!(
            "La URL de Jellyfin no tiene un host válido (ejemplo: http://192.168.1.10:8096).",
            "The Jellyfin URL has no valid host (example: http://192.168.1.10:8096)."
        )
        .to_string());
    }
    Ok(base)
}

/// `[user@]host[:port]`, where the host is a name, an IPv4 address or `[IPv6]`.
fn is_valid_authority(authority: &str) -> bool {
    let host_port = authority.rsplit('@').next().unwrap_or_default();
    let (host_ok, port) = if let Some(rest) = host_port.strip_prefix('[') {
        let Some((address, port)) = rest.split_once(']') else {
            return false;
        };
        (address.parse::<Ipv6Addr>().is_ok(), port)
    } else {
        let (host, port) = host_port.split_at(host_port.find(':').unwrap_or(host_port.len()));
        let valid = |c: char| c.is_alphanumeric() || matches!(c, '-' | '.' | '_');
        (!host.is_empty() && host.chars().all(valid), port)
    };
    let port_ok = port.is_empty()
        || port
            .strip_prefix(':')
            .is_some_and(|p| p.parse::<u16>().is_ok_and(|p| p > 0));
    host_ok && port_ok
}

/// Item ids are GUIDs; anything else could change the path of the request.
fn validate_library_id(id: &str) -> Result<(), String> {
    if id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Ok(());
    }
    Err(ts!(
        "El ID de biblioteca de Jellyfin solo puede tener letras, números, '-' y '_'.",
        "The Jellyfin library ID can only have letters, numbers, '-' and '_'."
    )
    .to_string())
}

fn error_suffix(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        let snippet: String = trimmed.chars().take(160).collect();
        format!(": {snippet}")
    }
}

pub(crate) fn http_request(
    base_url: &str,
    method: &str,
    endpoint: &str,
    api_key: &str,
) -> Result<(u16, String), String> {
    let (scheme, rest) = base_url.split_once("://").ok_or_else(|| {
        ts!(
            "URL de Jellyfin inválida (falta el esquema).",
            "Invalid Jellyfin URL (missing scheme)."
        )
        .to_string()
    })?;
    let (authority, path_prefix) = match rest.split_once('/') {
        Some((auth, path)) => (auth.to_string(), format!("/{path}")),
        None => (rest.to_string(), String::new()),
    };
    if authority.is_empty() {
        return Err(ts!(
            "URL de Jellyfin inválida (falta el host).",
            "Invalid Jellyfin URL (missing host)."
        )
        .to_string());
    }
    let target = format!("{path_prefix}{endpoint}");
    let url = format!("{base_url}{endpoint}");
    match scheme.to_ascii_lowercase().as_str() {
        "http" => http_over_tcp(&authority, &target, method, api_key),
        "https" => https_via_curl(&url, method, api_key),
        other => Err(tr!(
            "Esquema no soportado: {other}://",
            "Unsupported scheme: {other}://"
        )),
    }
}

fn http_over_tcp(
    authority: &str,
    target: &str,
    method: &str,
    api_key: &str,
) -> Result<(u16, String), String> {
    let host_port = if authority.contains(':') && !authority.ends_with(']') {
        authority.to_string()
    } else {
        format!("{authority}:80")
    };
    let addrs: Vec<_> = host_port
        .to_socket_addrs()
        .map_err(|e| {
            tr!(
                "No se pudo resolver '{host_port}': {e}",
                "Could not resolve '{host_port}': {e}"
            )
        })?
        .collect();
    if addrs.is_empty() {
        return Err(tr!(
            "No se encontró dirección para '{host_port}'.",
            "No address found for '{host_port}'."
        ));
    }
    let mut stream = None;
    let mut last_err = String::new();
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, REQUEST_TIMEOUT) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(e) => last_err = e.to_string(),
        }
    }
    let mut stream = stream.ok_or_else(|| {
        tr!(
            "No se pudo conectar a Jellyfin ({authority}): {last_err}",
            "Could not connect to Jellyfin ({authority}): {last_err}"
        )
    })?;
    let _ = stream.set_read_timeout(Some(REQUEST_TIMEOUT));
    let _ = stream.set_write_timeout(Some(REQUEST_TIMEOUT));

    let mut request = format!(
        "{method} {target} HTTP/1.1\r\nHost: {authority}\r\nAccept: application/json\r\nConnection: close\r\n"
    );
    if let Some(header) = auth_header(api_key) {
        request.push_str(&header);
        request.push_str("\r\n");
    }
    if method.eq_ignore_ascii_case("POST") || method.eq_ignore_ascii_case("PUT") {
        request.push_str("Content-Length: 0\r\n");
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).map_err(|e| {
        tr!(
            "Error al enviar la petición HTTP a Jellyfin: {e}",
            "Error sending the HTTP request to Jellyfin: {e}"
        )
    })?;
    let _ = stream.flush();

    let mut response = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                response.extend_from_slice(&buf[..n]);
                if response.len() > 4 * 1024 * 1024 {
                    return Err(ts!(
                        "La respuesta de Jellyfin es demasiado grande.",
                        "The Jellyfin response is too large."
                    )
                    .to_string());
                }
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                if response.is_empty() {
                    return Err(ts!(
                        "Tiempo de espera agotado esperando respuesta de Jellyfin.",
                        "Timed out waiting for Jellyfin."
                    )
                    .to_string());
                }
                break;
            }
            Err(e) => {
                return Err(tr!(
                    "Error leyendo respuesta de Jellyfin: {e}",
                    "Error reading the Jellyfin response: {e}"
                ));
            }
        }
    }
    parse_http_response(&response)
}

fn https_via_curl(url: &str, method: &str, api_key: &str) -> Result<(u16, String), String> {
    let mut cmd = crate::tools::command("curl");
    cmd.args([
        "-sS",
        "--max-time",
        "5",
        "-X",
        method,
        "-w",
        "\n%{http_code}",
    ]);
    // The key goes through stdin so other users cannot read it in the process list.
    cmd.args(["-H", "Accept: application/json", "-H", "@-"]);
    cmd.arg(url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = match cmd.spawn().and_then(|mut child| {
        if let (Some(mut stdin), Some(header)) = (child.stdin.take(), auth_header(api_key)) {
            let _ = stdin.write_all(header.as_bytes());
        }
        child.wait_with_output()
    }) {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(
                ts!("Las URL HTTPS de Jellyfin requieren 'curl' instalado en el sistema (o usa http:// en la LAN).", "HTTPS Jellyfin URLs need 'curl' installed (or use http:// on your LAN).")
                    .to_string(),
            );
        }
        Err(e) => {
            return Err(tr!(
                "No se pudo ejecutar curl: {e}",
                "Could not run curl: {e}"
            ));
        }
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(tr!("curl falló: {}", "curl failed: {}", stderr.trim()));
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let (body, code_text) = text.rsplit_once('\n').ok_or_else(|| {
        ts!("Respuesta de curl inesperada.", "Unexpected curl response.").to_string()
    })?;
    let code: u16 = code_text.trim().parse().map_err(|_| {
        tr!(
            "Código HTTP inválido devuelto por curl: '{}'",
            "Invalid HTTP code returned by curl: '{}'",
            code_text.trim()
        )
    })?;
    Ok((code, body.to_string()))
}

fn parse_http_response(response: &[u8]) -> Result<(u16, String), String> {
    let header_end = find_subslice(response, b"\r\n\r\n").ok_or_else(|| {
        ts!(
            "Respuesta HTTP incompleta o inválida de Jellyfin.",
            "Incomplete or invalid HTTP response from Jellyfin."
        )
        .to_string()
    })?;
    let header_text = String::from_utf8_lossy(&response[..header_end]);
    let body_bytes = &response[header_end + 4..];
    let mut lines = header_text.lines();
    let status_line = lines.next().unwrap_or("");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| {
            tr!(
                "Línea de estado HTTP inválida: '{status_line}'",
                "Invalid HTTP status line: '{status_line}'"
            )
        })?;
    let mut chunked = false;
    let mut content_length = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim();
        if name == "transfer-encoding" && value.to_ascii_lowercase().contains("chunked") {
            chunked = true;
        } else if name == "content-length" {
            content_length = Some(value.parse::<usize>().map_err(|_| {
                tr!(
                    "Longitud HTTP inválida de Jellyfin: '{value}'",
                    "Invalid HTTP content length from Jellyfin: '{value}'"
                )
            })?);
        }
    }
    let body = if chunked {
        decode_chunked(body_bytes)?
    } else if let Some(expected) = content_length {
        if body_bytes.len() < expected {
            return Err(ts!(
                "Respuesta HTTP truncada de Jellyfin.",
                "Truncated HTTP response from Jellyfin."
            )
            .to_string());
        }
        body_bytes[..expected].to_vec()
    } else {
        body_bytes.to_vec()
    };
    Ok((status, String::from_utf8_lossy(&body).into_owned()))
}

fn decode_chunked(data: &[u8]) -> Result<Vec<u8>, String> {
    let truncated = || {
        ts!(
            "Respuesta HTTP truncada o inválida de Jellyfin.",
            "Truncated or invalid HTTP response from Jellyfin."
        )
        .to_string()
    };
    let mut out = Vec::new();
    let mut pos = 0usize;
    loop {
        let rest = data.get(pos..).ok_or_else(truncated)?;
        let rel = find_subslice(rest, b"\r\n").ok_or_else(truncated)?;
        let line_end = pos + rel;
        let size_line = std::str::from_utf8(&data[pos..line_end]).map_err(|_| truncated())?;
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        if size_hex.is_empty() {
            return Err(truncated());
        }
        let size = usize::from_str_radix(size_hex, 16).map_err(|_| truncated())?;
        pos = line_end + 2;
        if size == 0 {
            let rest = data.get(pos..).ok_or_else(truncated)?;
            if rest.starts_with(b"\r\n") || find_subslice(rest, b"\r\n\r\n").is_some() {
                return Ok(out);
            }
            return Err(truncated());
        }
        let end = pos.checked_add(size).ok_or_else(truncated)?;
        let chunk = data.get(pos..end).ok_or_else(truncated)?;
        out.extend_from_slice(chunk);
        pos = end;
        if data.get(pos..pos + 2) != Some(b"\r\n") {
            return Err(truncated());
        }
        pos += 2;
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn parses_chunked_response() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n";
        let (status, body) = parse_http_response(raw).unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, "hello");
    }

    #[test]
    fn truncated_content_length_is_an_error() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 20\r\n\r\n[{\"Client\":\"x\"}";
        assert!(parse_http_response(raw).is_err());
    }

    #[test]
    fn truncated_chunked_response_is_an_error() {
        for raw in [
            &b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhel"[..],
            &b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n"[..],
            &b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n"[..],
        ] {
            assert!(
                parse_http_response(raw).is_err(),
                "truncated chunked body must fail: {:?}",
                String::from_utf8_lossy(raw)
            );
        }
    }

    #[test]
    fn http_refresh_hits_local_listener() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let body = r#"{"ServerName":"TestJelly","Version":"10.9.0"}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(resp.as_bytes()).unwrap();
            req
        });
        let cfg = JellyfinConfig {
            enabled: true,
            base_url: format!("http://{addr}"),
            api_key: "secret-token".to_string(),
            library_id: None,
        };
        let msg = test_connection(&cfg).unwrap();
        assert!(msg.contains("TestJelly"));
        assert!(msg.contains("10.9.0"));
        let req = handle.join().unwrap();
        assert!(req.starts_with("GET /System/Info HTTP/1.1"));
        assert!(req.contains("Authorization: MediaBrowser Token=\"secret-token\"\r\n"));
        assert!(!req.contains("X-Emby-Token"));
    }

    #[test]
    fn item_refresh_uses_expected_endpoint() {
        crate::i18n::set_lang(crate::i18n::Lang::Es);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            stream
                .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                .unwrap();
            req
        });
        let cfg = JellyfinConfig {
            enabled: true,
            base_url: format!("http://{addr}/"),
            api_key: "token".to_string(),
            library_id: Some("abc123".to_string()),
        };
        let msg = trigger_library_refresh(&cfg).unwrap();
        assert!(msg.contains("elemento"));
        let req = handle.join().unwrap();
        assert!(req.starts_with("POST /Items/abc123/Refresh?Recursive=true&MetadataRefreshMode=Default&ImageRefreshMode=Default HTTP/1.1"));
    }

    #[test]
    fn wrong_key_is_reported_and_not_accepted() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).unwrap();
            stream
                .write_all(b"HTTP/1.1 401 Unauthorized\r\nConnection: close\r\n\r\n")
                .unwrap();
        });
        let cfg = JellyfinConfig {
            enabled: true,
            base_url: format!("http://{addr}"),
            api_key: "wrong".to_string(),
            library_id: None,
        };
        assert!(test_connection(&cfg).unwrap_err().contains("401"));
        handle.join().unwrap();
    }

    #[test]
    fn status_never_contains_the_key() {
        let cfg = JellyfinConfig {
            enabled: true,
            base_url: " http://nas:8096/ ".to_string(),
            api_key: "very-secret".to_string(),
            library_id: Some(" ".to_string()),
        };
        let status = jellyfin_status(&cfg);
        assert!(status.configured && status.enabled && status.has_api_key);
        assert_eq!(status.base_url, "http://nas:8096");
        assert_eq!(status.library_id, None);
        let json = serde_json::to_string(&status).unwrap();
        assert!(!json.contains("very-secret"), "{json}");
        assert!(!format!("{status:?}").contains("very-secret"));

        let empty = jellyfin_status(&JellyfinConfig::default());
        assert!(!empty.configured && !empty.has_api_key);
    }

    #[test]
    fn base_urls_that_could_alter_the_request_are_rejected() {
        let check = |url: &str| {
            validate_base_url(&JellyfinConfig {
                base_url: url.to_string(),
                ..Default::default()
            })
        };
        for url in [
            "http://nas:8096\r\nX-Injected: 1",
            "http://nas\n:8096",
            "http://nas\0:8096",
            "http://nas:8096/a b",
            "http://na\ts:8096",
            "http://",
            "http:///path",
            "http://:8096",
            "http://nas:port",
            "http://nas:99999",
            "http://nas:80:80",
            "http://[::1",
            "http://[nas]:8096",
            "http://nas?x=1",
            "http://nas/#a",
            "ftp://nas",
        ] {
            assert!(check(url).is_err(), "{url:?} must be rejected");
        }
        for url in [
            "http://192.168.1.10:8096",
            "http://nas_1.local",
            "http://[::1]:8096",
            "https://user:pass@jellyfin.example.com/jellyfin",
        ] {
            assert_eq!(check(url).as_deref(), Ok(url));
        }
        assert_eq!(check(" http://nas:8096/ ").unwrap(), "http://nas:8096");
    }

    #[test]
    fn library_ids_that_could_alter_the_request_are_rejected() {
        // Nothing listens here: a request would fail with a different error.
        let refresh = |id: &str| {
            trigger_library_refresh(&JellyfinConfig {
                enabled: true,
                base_url: "http://127.0.0.1:1".to_string(),
                api_key: "token".to_string(),
                library_id: Some(id.to_string()),
            })
            .unwrap_err()
        };
        for id in [
            "a/b",
            "../System",
            "a?b=1",
            "a b",
            "a\r\nX: 1",
            "a\0",
            "ñ",
            "a%2f",
        ] {
            assert!(refresh(id).contains("'_'"), "{id:?}: {}", refresh(id));
        }
        assert!(validate_library_id("f137a2dd-21bb_C1b99").is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn config_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!("muxdesk_jf_{}.toml", std::process::id()));
        fs::write(&path, "old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        write_private(&path, "new").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::remove_file(&path).unwrap();
    }
}
