//! Sortie d'un script CGI -> réponse HTTP (RFC 3875 §6).
//!
//! Le script écrit des en-têtes CGI (`Content-Type`, `Status`, `Location`,
//! autres en-têtes transmis tels quels), une ligne vide, puis le corps.
//! Le serveur ajoute lui-même `Content-Length`, `Date`, `Server`, `Connection`.

use crate::http::response::Response;
use crate::http::status::Status;

/// En-têtes gérés par le serveur : ceux du script sont ignorés.
const SERVER_HEADERS: [&str; 6] = [
    "content-length",
    "connection",
    "transfer-encoding",
    "keep-alive",
    "server",
    "date",
];

/// `Err` : sortie invalide (le message est pour le journal ; on répondra 500).
pub fn to_response(output: &[u8]) -> Result<Response, &'static str> {
    if output.is_empty() {
        return Err("aucune sortie");
    }
    let (head, body) = split_head(output).ok_or("pas de ligne vide après les en-têtes")?;
    let head = std::str::from_utf8(head).map_err(|_| "en-têtes non UTF-8")?;

    let mut status = None;
    let mut content_type = None;
    let mut location = None;
    let mut headers = Vec::new();
    for line in head.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            continue;
        }
        let (name, value) = line.split_once(':').ok_or("ligne d'en-tête sans ':'")?;
        if name.is_empty()
            || name
                .bytes()
                .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
        {
            return Err("nom d'en-tête invalide");
        }
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "status" => status = Some(parse_status(value).ok_or("en-tête Status invalide")?),
            "content-type" => content_type = Some(value.to_string()),
            "location" => location = Some(value.to_string()),
            lower if SERVER_HEADERS.contains(&lower) => {}
            _ => headers.push((name.to_string(), value.to_string())),
        }
    }

    if content_type.is_none() && location.is_none() {
        return Err("ni Content-Type ni Location");
    }
    // Location seule : redirection (RFC 3875 §6.2.3/§6.2.4).
    let status = status.unwrap_or(if location.is_some() && content_type.is_none() {
        Status::FOUND
    } else {
        Status::OK
    });

    let mut response = Response::new(status);
    if let Some(content_type) = &content_type {
        response = response.body(body.to_vec(), content_type);
    } else if !body.is_empty() {
        response = response.body(body.to_vec(), "application/octet-stream");
    }
    if let Some(location) = location {
        response = response.header("Location", location);
    }
    for (name, value) in headers {
        response = response.header(&name, value);
    }
    Ok(response)
}

/// Sépare en-têtes et corps sur la première ligne vide (`\r\n\r\n` ou `\n\n`).
fn split_head(output: &[u8]) -> Option<(&[u8], &[u8])> {
    let crlf = find(output, b"\r\n\r\n").map(|i| (i, 4));
    let lf = find(output, b"\n\n").map(|i| (i, 2));
    let (at, len) = match (crlf, lf) {
        (Some(a), Some(b)) => {
            if a.0 <= b.0 {
                a
            } else {
                b
            }
        }
        (a, b) => a.or(b)?,
    };
    Some((output.get(..at)?, output.get(at + len..)?))
}

/// `404 Not Found` ou `404` → 404 (code de 100 à 599).
fn parse_status(value: &str) -> Option<Status> {
    let code = value.split_whitespace().next()?;
    if code.len() != 3 {
        return None;
    }
    let code: u16 = code.parse().ok()?;
    (100..=599).contains(&code).then_some(Status(code))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(r: Response) -> String {
        String::from_utf8(r.serialize(true).0).unwrap()
    }

    #[test]
    fn simple() {
        let r = to_response(b"Content-Type: text/plain\n\nbonjour").unwrap();
        let t = text(r);
        assert!(t.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(t.contains("Content-Length: 7\r\n"));
        assert!(t.contains("Content-Type: text/plain\r\n"));
        assert!(t.ends_with("\r\n\r\nbonjour"));
    }

    #[test]
    fn status_and_extra_headers() {
        let out = b"Status: 404 Not Found\r\nContent-Type: text/html\r\nSet-Cookie: a=b\r\nContent-Length: 999\r\n\r\nx";
        let t = text(to_response(out).unwrap());
        assert!(t.starts_with("HTTP/1.1 404 Not Found\r\n"));
        assert!(t.contains("Set-Cookie: a=b\r\n"));
        assert!(t.contains("Content-Length: 1\r\n"));
        assert!(!t.contains("999"));
    }

    #[test]
    fn location_only_redirects() {
        let t = text(to_response(b"Location: /ailleurs\n\n").unwrap());
        assert!(t.starts_with("HTTP/1.1 302 Found\r\n"));
        assert!(t.contains("Location: /ailleurs\r\n"));
    }

    #[test]
    fn invalid() {
        assert!(to_response(b"").is_err());
        assert!(to_response(b"bonjour").is_err());
        assert!(to_response(b"X-A: b\n\ncorps").is_err());
        assert!(to_response(b"Status: abc\nContent-Type: text/plain\n\n").is_err());
        assert!(to_response(b"pas un en-tete\n\n").is_err());
    }
}
