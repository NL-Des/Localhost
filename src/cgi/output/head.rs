//! Découpage en-têtes / corps et en-tête `Status` de la sortie CGI.

use crate::http::find;
use crate::http::status::Status;

/// Sépare en-têtes et corps sur la première ligne vide (`\r\n\r\n` ou `\n\n`).
pub(super) fn split_head(output: &[u8]) -> Option<(&[u8], &[u8])> {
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
pub(super) fn parse_status(value: &str) -> Option<Status> {
    let code = value.split_whitespace().next()?;
    if code.len() != 3 {
        return None;
    }
    let code: u16 = code.parse().ok()?;
    (100..=599).contains(&code).then_some(Status(code))
}
