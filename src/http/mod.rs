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

pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Position de la première occurrence de `needle` dans `haystack`.
pub fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    #[test]
    fn percent_encode() {
        assert_eq!(super::percent_encode("/a b/?é.txt"), "/a%20b/%3F%C3%A9.txt");
    }

    #[test]
    fn html_escape() {
        assert_eq!(
            super::html_escape("<a & \"b\">"),
            "&lt;a &amp; &quot;b&quot;&gt;"
        );
    }
}
