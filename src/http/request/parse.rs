//! Ligne de requête et en-têtes.

use super::body::body_kind;
use super::uri::{normalize, percent_decode, split_target};
use super::{BodyKind, MAX_HEADERS, MAX_URI_LENGTH, Method, Request, Version};
use crate::http::status::Status;

/// Analyse la ligne de requête et les en-têtes (`raw` = tout ce qui précède `\r\n\r\n`).
pub fn parse_head(raw: &[u8]) -> Result<(Request, BodyKind), Status> {
    let text = std::str::from_utf8(raw).map_err(|_| Status::BAD_REQUEST)?;
    // RFC 9112 §2.2 : des lignes vides avant la ligne de requête sont ignorées.
    let text = text.trim_start_matches("\r\n");
    let mut lines = text.split("\r\n");

    let request_line = lines.next().unwrap_or_default();
    let (method, target, version) = parse_request_line(request_line)?;

    let mut headers = Vec::new();
    for line in lines {
        if headers.len() >= MAX_HEADERS {
            return Err(Status::HEADER_FIELDS_TOO_LARGE);
        }
        headers.push(parse_header_line(line)?);
    }

    let (raw_path, query) = split_target(target)?;
    let decoded = percent_decode(raw_path)?;
    let path = normalize(&decoded)?;

    let request = Request {
        method,
        target: target.to_string(),
        raw_path: raw_path.to_string(),
        path,
        query: query.to_string(),
        version,
        headers,
        body: Vec::new(),
    };

    // `Host` obligatoire en HTTP/1.1, et jamais en double.
    let hosts = request.headers_all("host").count();
    if hosts > 1 || (hosts == 0 && version == Version::Http11) {
        return Err(Status::BAD_REQUEST);
    }

    let body = body_kind(&request)?;
    Ok((request, body))
}

/// `MÉTHODE SP cible SP HTTP/x.y`
fn parse_request_line(line: &str) -> Result<(Method, &str, Version), Status> {
    let mut parts = line.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Status::BAD_REQUEST);
    };
    if method.is_empty() || !method.bytes().all(is_tchar) || target.is_empty() {
        return Err(Status::BAD_REQUEST);
    }
    if target.len() > MAX_URI_LENGTH {
        return Err(Status::URI_TOO_LONG);
    }

    let version = match version {
        "HTTP/1.1" => Version::Http11,
        "HTTP/1.0" => Version::Http10,
        v if looks_like_http_version(v) => return Err(Status::VERSION_NOT_SUPPORTED),
        _ => return Err(Status::BAD_REQUEST),
    };
    let method = Method::parse(method).ok_or(Status::NOT_IMPLEMENTED)?;
    Ok((method, target, version))
}

/// `HTTP/` suivi de chiffres et de points (`HTTP/2`, `HTTP/0.9`…).
fn looks_like_http_version(v: &str) -> bool {
    v.strip_prefix("HTTP/").is_some_and(|rest| {
        !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    })
}

/// `Nom: valeur`. Le nom ne peut contenir ni espace ni caractère de contrôle,
/// ce qui refuse aussi les lignes repliées (obs-fold, qui commencent par une espace).
fn parse_header_line(line: &str) -> Result<(String, String), Status> {
    let (name, value) = line.split_once(':').ok_or(Status::BAD_REQUEST)?;
    if name.is_empty() || !name.bytes().all(is_tchar) {
        return Err(Status::BAD_REQUEST);
    }
    let value = value.trim_matches([' ', '\t']);
    if value.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n') {
        return Err(Status::BAD_REQUEST);
    }
    Ok((name.to_ascii_lowercase(), value.to_string()))
}

/// Caractères autorisés dans un « token » (méthode, nom d'en-tête), RFC 9110 §5.6.2.
fn is_tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}
