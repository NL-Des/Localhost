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

/// Lit `Content-Disposition` (les autres en-têtes de partie sont ignorés).
fn parse_headers(headers: &[u8], part: &mut Part<'_>) {
    let text = String::from_utf8_lossy(headers);
    for line in text.split("\r\n") {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case("content-disposition") {
            part.name = param(value, "name");
            part.filename = param(value, "filename");
        }
    }
}

/// Valeur d'un paramètre `clé="valeur"` ou `clé=valeur` d'un en-tête.
/// Gère les guillemets et `\"` à l'intérieur.
fn param(header: &str, key: &str) -> Option<String> {
    let mut rest = header;
    while let Some(eq) = rest.find('=') {
        let name = rest.get(..eq)?.rsplit([';', ' ', '\t']).next()?.trim();
        let after = rest.get(eq + 1..)?;
        let (value, next) = if let Some(quoted) = after.strip_prefix('"') {
            let mut value = String::new();
            let mut chars = quoted.char_indices();
            let mut end = quoted.len();
            while let Some((i, c)) = chars.next() {
                match c {
                    '\\' => {
                        if let Some((_, escaped)) = chars.next() {
                            value.push(escaped);
                        }
                    }
                    '"' => {
                        end = i + 1;
                        break;
                    }
                    c => value.push(c),
                }
            }
            (value, quoted.get(end..).unwrap_or_default())
        } else {
            let end = after.find(';').unwrap_or(after.len());
            (
                after.get(..end)?.trim().to_string(),
                after.get(end..).unwrap_or_default(),
            )
        };
        if name.eq_ignore_ascii_case(key) {
            return Some(value);
        }
        rest = next;
    }
    None
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boundary_extraction() {
        assert_eq!(
            boundary("multipart/form-data; boundary=----abc").as_deref(),
            Some("----abc")
        );
        assert_eq!(
            boundary("Multipart/Form-Data;boundary=\"a b\"").as_deref(),
            Some("a b")
        );
        assert_eq!(boundary("text/plain; boundary=x"), None);
        assert_eq!(boundary("multipart/form-data"), None);
    }

    #[test]
    fn two_parts_binary() {
        let body = b"preambule\r\n--XYZ\r\n\
            Content-Disposition: form-data; name=\"titre\"\r\n\r\n\
            bonjour\r\n--XYZ\r\n\
            Content-Disposition: form-data; name=\"file\"; filename=\"a\\\"b.bin\"\r\n\
            Content-Type: application/octet-stream\r\n\r\n\
            \x00\xff\r\n--XY\r\n\r\n--XYZ--\r\n";
        let parts = parse(body, "XYZ").unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].name.as_deref(), Some("titre"));
        assert_eq!(parts[0].filename, None);
        assert_eq!(parts[0].data, b"bonjour");
        assert_eq!(parts[1].filename.as_deref(), Some("a\"b.bin"));
        assert_eq!(parts[1].data, b"\x00\xff\r\n--XY\r\n");
    }

    #[test]
    fn malformed() {
        assert!(parse(b"rien", "XYZ").is_none());
        assert!(parse(b"--XYZ\r\nContent-Disposition: form-data\r\n\r\nsans fin", "XYZ").is_none());
        assert!(parse(b"--XYZ--\r\n", "XYZ").unwrap().is_empty());
    }

    #[test]
    fn params() {
        let h = " form-data; name=\"f\"; filename=\"x;y.txt\"";
        assert_eq!(param(h, "name").as_deref(), Some("f"));
        assert_eq!(param(h, "filename").as_deref(), Some("x;y.txt"));
        assert_eq!(param(" form-data; name=a", "name").as_deref(), Some("a"));
        assert_eq!(param(" form-data; filename=\"z\"", "name"), None);
    }
}
