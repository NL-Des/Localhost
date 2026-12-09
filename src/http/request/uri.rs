//! Cible de la requête : chemin, query, décodage `%XX`, normalisation.

use crate::http::status::Status;

/// Sépare chemin et query. Accepte la forme absolue `http://hôte/chemin`.
pub(super) fn split_target(target: &str) -> Result<(&str, &str), Status> {
    let origin = if target.starts_with('/') {
        target
    } else if let Some(rest) = target
        .get(..7)
        .filter(|scheme| scheme.eq_ignore_ascii_case("http://"))
        .and_then(|_| target.get(7..))
    {
        rest.find('/').and_then(|i| rest.get(i..)).unwrap_or("/")
    } else {
        return Err(Status::BAD_REQUEST);
    };
    // Un fragment (`#…`) n'est jamais envoyé par un client correct : on l'ignore.
    let origin = origin.split('#').next().unwrap_or_default();
    Ok(origin.split_once('?').unwrap_or((origin, "")))
}

/// Décode les `%XX`. Séquence invalide, octet nul ou UTF-8 invalide → 400.
pub(super) fn percent_decode(s: &str) -> Result<String, Status> {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hi = bytes.next().and_then(hex_value);
            let lo = bytes.next().and_then(hex_value);
            let (Some(hi), Some(lo)) = (hi, lo) else {
                return Err(Status::BAD_REQUEST);
            };
            out.push(hi << 4 | lo);
        } else {
            out.push(b);
        }
    }
    if out.contains(&0) {
        return Err(Status::BAD_REQUEST);
    }
    String::from_utf8(out).map_err(|_| Status::BAD_REQUEST)
}

fn hex_value(b: u8) -> Option<u8> {
    char::from(b)
        .to_digit(16)
        .and_then(|d| u8::try_from(d).ok())
}

/// Résout `.`, `..` et les `/` multiples. Un `..` qui remonterait au-dessus de
/// la racine → 403. Le `/` final est conservé (il distingue un dossier).
pub fn normalize(path: &str) -> Result<String, Status> {
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if segments.pop().is_none() {
                    return Err(Status::FORBIDDEN);
                }
            }
            s => segments.push(s),
        }
    }
    let mut out = String::with_capacity(path.len());
    for segment in &segments {
        out.push('/');
        out.push_str(segment);
    }
    let trailing = path.ends_with('/') || path.ends_with("/.") || path.ends_with("/..");
    if out.is_empty() || trailing {
        out.push('/');
    }
    Ok(out)
}
