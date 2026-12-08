//! Protocole HTTP/1.1.

pub mod chunked;
pub mod mime;
pub mod multipart;
pub mod request;
pub mod response;
pub mod router;
pub mod status;

use std::fmt::Write as _;

/// Encode un chemin d'URL : tout sauf les caractères non réservés et `/`
/// (un nom de fichier, qui n'a pas de `/`, est donc encodé en entier).
pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn percent_encode() {
        assert_eq!(super::percent_encode("/a b/?é.txt"), "/a%20b/%3F%C3%A9.txt");
    }
}
