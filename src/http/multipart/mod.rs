//! Découpage d'un corps `multipart/form-data` selon le boundary (RFC 7578).
//!
//! Tout est traité en octets (`&[u8]`) : le contenu des fichiers n'est jamais
//! converti en `String`, sinon les fichiers binaires seraient corrompus.
//!
//! ```text
//! --boundary\r\n
//! Content-Disposition: form-data; name="file"; filename="a.png"\r\n
//! Content-Type: image/png\r\n
//! \r\n
//! <octets>\r\n
//! --boundary--\r\n
//! ```

mod headers;
#[cfg(test)]
mod tests;

use super::find;
use headers::parse_headers;

/// Une partie du formulaire. `data` pointe dans le corps de la requête.
#[derive(Debug)]
pub struct Part<'a> {
    pub name: Option<String>,
    /// Nom de fichier tel qu'envoyé par le client (à nettoyer avant usage).
    pub filename: Option<String>,
    pub data: &'a [u8],
}

/// `multipart/form-data; boundary=xyz` → `xyz`. `None` si ce n'est pas du
/// multipart/form-data ou si le boundary manque.
pub fn boundary(content_type: &str) -> Option<String> {
    let mut params = content_type.split(';');
    let mime = params.next()?.trim();
    if !mime.eq_ignore_ascii_case("multipart/form-data") {
        return None;
    }
    params
        .filter_map(|p| p.split_once('='))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("boundary"))
        .map(|(_, v)| v.trim().trim_matches('"').to_string())
        .filter(|b| !b.is_empty() && b.len() <= 70)
}

/// Découpe `body` en parties. Corps mal formé → `None` (400).
pub fn parse<'a>(body: &'a [u8], boundary: &str) -> Option<Vec<Part<'a>>> {
    let delimiter = [b"--", boundary.as_bytes()].concat();
    // Délimiteur interne : précédé d'un CRLF.
    let inner = [b"\r\n", delimiter.as_slice()].concat();

    // Le premier délimiteur peut être précédé d'un préambule (ignoré).
    let first = find(body, &delimiter)?;
    let mut rest = body.get(first + delimiter.len()..)?;
    let mut parts = Vec::new();

    loop {
        // Après un délimiteur : `--` (fin) ou CRLF (une partie suit).
        if rest.starts_with(b"--") {
            return Some(parts);
        }
        rest = rest.strip_prefix(b"\r\n")?;

        let headers_end = find(rest, b"\r\n\r\n");
        // Partie sans en-têtes : la ligne vide suit directement le délimiteur.
        let (headers, content) = if rest.starts_with(b"\r\n") {
            (&b""[..], rest.get(2..)?)
        } else {
            let end = headers_end?;
            (rest.get(..end)?, rest.get(end + 4..)?)
        };

        let data_end = find(content, &inner)?;
        let mut part = Part {
            name: None,
            filename: None,
            data: content.get(..data_end)?,
        };
        parse_headers(headers, &mut part);
        parts.push(part);
        rest = content.get(data_end + inner.len()..)?;
    }
}
