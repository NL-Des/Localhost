//! En-têtes d'une partie multipart (`Content-Disposition`).

use super::Part;

/// Lit `Content-Disposition` (les autres en-têtes de partie sont ignorés).
pub(super) fn parse_headers(headers: &[u8], part: &mut Part<'_>) {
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
pub(super) fn param(header: &str, key: &str) -> Option<String> {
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
