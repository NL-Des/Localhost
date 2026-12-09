//! Sortie d'un script CGI -> réponse HTTP (RFC 3875 §6).
//!
//! Le script écrit des en-têtes CGI (`Content-Type`, `Status`, `Location`,
//! autres en-têtes transmis tels quels), une ligne vide, puis le corps.
//! Le serveur ajoute lui-même `Content-Length`, `Date`, `Server`, `Connection`.

mod head;
#[cfg(test)]
mod tests;

use crate::http::response::Response;
use crate::http::status::Status;
use head::{parse_status, split_head};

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
