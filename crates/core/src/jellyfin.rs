use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const CONFIG_FILE: &str = "jellyfin.toml";
const CONFIG_DIR: &str = "muxdesk";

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
        "No se pudo determinar el directorio de configuración del usuario.".to_string()
    })?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("No se pudo crear {}: {e}", parent.display()))?;
    }
    let text = toml::to_string_pretty(cfg)
        .map_err(|e| format!("No se pudo serializar la configuración de Jellyfin: {e}"))?;
    fs::write(&path, text).map_err(|e| format!("No se pudo escribir {}: {e}", path.display()))
}

pub fn jellyfin_config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join(CONFIG_DIR).join(CONFIG_FILE))
}

/// Query the Jellyfin server info to verify connectivity and credentials.
///
/// Tries `GET /System/Info/Public` first, then `GET /System/Info` with the API token.
pub fn test_connection(cfg: &JellyfinConfig) -> Result<String, String> {
    let base = validate_base_url(cfg)?;
    let (mut status, mut body) = http_request(&base, "GET", "/System/Info/Public", &cfg.api_key)?;
    if !(200..300).contains(&status) && !cfg.api_key.trim().is_empty() {
        let (s2, b2) = http_request(&base, "GET", "/System/Info", &cfg.api_key)?;
        status = s2;
        body = b2;
    }
    if !(200..300).contains(&status) {
        return Err(format!(
            "Jellyfin respondió HTTP {status}{}",
            error_suffix(&body)
        ));
    }
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(&body) {
        let name = json.get("ServerName").and_then(|v| v.as_str());
        let version = json.get("Version").and_then(|v| v.as_str());
        match (name, version) {
            (Some(n), Some(v)) => return Ok(format!("Jellyfin '{n}' v{v}")),
            (Some(n), None) => return Ok(format!("Jellyfin '{n}'")),
            (None, Some(v)) => return Ok(format!("Jellyfin v{v}")),
            _ => {}
        }
    }
    Ok(format!("Jellyfin responde correctamente (HTTP {status})"))
}

/// Trigger a Jellyfin library refresh (or a single item refresh when `library_id` is set).
pub fn trigger_library_refresh(cfg: &JellyfinConfig) -> Result<String, String> {
    let base = validate_base_url(cfg)?;
    let (endpoint, is_item) = match cfg.library_id.as_deref().map(str::trim) {
        Some(id) if !id.is_empty() => (format!("/Items/{id}/Refresh?Recursive=true"), true),
        _ => ("/Library/Refresh".to_string(), false),
    };
    let (status, body) = http_request(&base, "POST", &endpoint, &cfg.api_key)?;
    if !(200..300).contains(&status) {
        return Err(format!(
            "Jellyfin rechazó la actualización (HTTP {status}){}",
            error_suffix(&body)
        ));
    }
    Ok(if is_item {
        "Actualización de elemento enviada a Jellyfin.".to_string()
    } else {
        "Actualización de biblioteca enviada a Jellyfin.".to_string()
    })
}

fn validate_base_url(cfg: &JellyfinConfig) -> Result<String, String> {
    let base = cfg.normalized_base_url();
    if base.is_empty() {
        return Err("La URL base de Jellyfin está vacía.".to_string());
    }
    if !base.starts_with("http://") && !base.starts_with("https://") {
        return Err("La URL de Jellyfin debe empezar por http:// o https://.".to_string());
    }
    Ok(base)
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

fn http_request(
    base_url: &str,
    method: &str,
    endpoint: &str,
    api_key: &str,
) -> Result<(u16, String), String> {
    let (scheme, rest) = base_url
        .split_once("://")
        .ok_or_else(|| "URL de Jellyfin inválida (falta el esquema).".to_string())?;
    let (authority, path_prefix) = match rest.split_once('/') {
        Some((auth, path)) => (auth.to_string(), format!("/{path}")),
        None => (rest.to_string(), String::new()),
    };
    if authority.is_empty() {
        return Err("URL de Jellyfin inválida (falta el host).".to_string());
    }
    let target = format!("{path_prefix}{endpoint}");
    let url = format!("{base_url}{endpoint}");
    match scheme.to_ascii_lowercase().as_str() {
        "http" => http_over_tcp(&authority, &target, method, api_key),
        "https" => https_via_curl(&url, method, api_key),
        other => Err(format!("Esquema no soportado: {other}://")),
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
        .map_err(|e| format!("No se pudo resolver '{host_port}': {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("No se encontró dirección para '{host_port}'."));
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
    let mut stream = stream
        .ok_or_else(|| format!("No se pudo conectar a Jellyfin ({authority}): {last_err}"))?;
    let _ = stream.set_read_timeout(Some(REQUEST_TIMEOUT));
    let _ = stream.set_write_timeout(Some(REQUEST_TIMEOUT));

    let mut request = format!(
        "{method} {target} HTTP/1.1\r\nHost: {authority}\r\nAccept: application/json\r\nConnection: close\r\n"
    );
    if !api_key.trim().is_empty() {
        request.push_str(&format!("X-Emby-Token: {}\r\n", api_key.trim()));
    }
    if method.eq_ignore_ascii_case("POST") || method.eq_ignore_ascii_case("PUT") {
        request.push_str("Content-Length: 0\r\n");
    }
    request.push_str("\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("Error al enviar la petición HTTP a Jellyfin: {e}"))?;
    let _ = stream.flush();

    let mut response = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                response.extend_from_slice(&buf[..n]);
                if response.len() > 4 * 1024 * 1024 {
                    break;
                }
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                if response.is_empty() {
                    return Err(
                        "Tiempo de espera agotado esperando respuesta de Jellyfin.".to_string()
                    );
                }
                break;
            }
            Err(e) => return Err(format!("Error leyendo respuesta de Jellyfin: {e}")),
        }
    }
    parse_http_response(&response)
}

fn https_via_curl(url: &str, method: &str, api_key: &str) -> Result<(u16, String), String> {
    let mut cmd = Command::new("curl");
    cmd.args([
        "-sS",
        "--max-time",
        "5",
        "-X",
        method,
        "-w",
        "\n%{http_code}",
    ]);
    if !api_key.trim().is_empty() {
        cmd.args(["-H", &format!("X-Emby-Token: {}", api_key.trim())]);
    }
    cmd.args(["-H", "Accept: application/json"]);
    cmd.arg(url);
    let output = match cmd.output() {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(
                "Las URL HTTPS de Jellyfin requieren 'curl' instalado en el sistema (o usa http:// en la LAN)."
                    .to_string(),
            );
        }
        Err(e) => return Err(format!("No se pudo ejecutar curl: {e}")),
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("curl falló: {}", stderr.trim()));
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let (body, code_text) = text
        .rsplit_once('\n')
        .ok_or_else(|| "Respuesta de curl inesperada.".to_string())?;
    let code: u16 = code_text.trim().parse().map_err(|_| {
        format!(
            "Código HTTP inválido devuelto por curl: '{}'",
            code_text.trim()
        )
    })?;
    Ok((code, body.to_string()))
}

fn parse_http_response(response: &[u8]) -> Result<(u16, String), String> {
    let header_end = find_subslice(response, b"\r\n\r\n")
        .ok_or_else(|| "Respuesta HTTP incompleta o inválida de Jellyfin.".to_string())?;
    let header_text = String::from_utf8_lossy(&response[..header_end]);
    let body_bytes = &response[header_end + 4..];
    let mut lines = header_text.lines();
    let status_line = lines.next().unwrap_or("");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("Línea de estado HTTP inválida: '{status_line}'"))?;
    let chunked = lines.any(|line| {
        let lower = line.to_ascii_lowercase();
        lower.starts_with("transfer-encoding:") && lower.contains("chunked")
    });
    let body = if chunked {
        decode_chunked(body_bytes).unwrap_or_else(|| body_bytes.to_vec())
    } else {
        body_bytes.to_vec()
    };
    Ok((status, String::from_utf8_lossy(&body).into_owned()))
}

fn decode_chunked(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    loop {
        let line_end = data[pos..].windows(2).position(|w| w == b"\r\n")? + pos;
        let size_line = std::str::from_utf8(&data[pos..line_end]).ok()?;
        let size_hex = size_line.split(';').next()?.trim();
        let size = usize::from_str_radix(size_hex, 16).ok()?;
        pos = line_end + 2;
        if size == 0 {
            break;
        }
        let chunk = data.get(pos..pos.checked_add(size)?)?;
        out.extend_from_slice(chunk);
        pos += size;
        if data.get(pos..pos + 2) == Some(b"\r\n") {
            pos += 2;
        } else {
            break;
        }
    }
    Some(out)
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
        assert!(req.starts_with("GET /System/Info/Public HTTP/1.1"));
        assert!(req.contains("X-Emby-Token: secret-token"));
    }

    #[test]
    fn item_refresh_uses_expected_endpoint() {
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
        assert!(req.starts_with("POST /Items/abc123/Refresh?Recursive=true HTTP/1.1"));
    }
}
