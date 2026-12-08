//! Listing HTML d'un dossier (`autoindex on`).

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::Path;

use crate::http::response::Response;
use crate::http::status::Status;

/// `url_path` se termine par `/` ; `dir` est le dossier correspondant sur le disque.
pub fn listing(url_path: &str, dir: &Path) -> io::Result<Response> {
    let mut entries: Vec<(String, bool)> = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        // Un nom non UTF-8 ne pourrait pas être demandé (le parseur exige l'UTF-8).
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        entries.push((name, is_dir));
    }
    // Dossiers d'abord, puis ordre alphabétique.
    entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let title = html_escape(url_path);
    let mut html = format!(
        "<!DOCTYPE html>\n<html lang=\"fr\">\n<head><meta charset=\"utf-8\">\
         <title>Index de {title}</title></head>\n<body>\n<h1>Index de {title}</h1>\n<hr>\n<ul>\n"
    );
    if url_path != "/" {
        html.push_str("<li><a href=\"../\">../</a></li>\n");
    }
    for (name, is_dir) in &entries {
        let slash = if *is_dir { "/" } else { "" };
        let _ = writeln!(
            html,
            "<li><a href=\"{}{slash}\">{}{slash}</a></li>",
            percent_encode(name),
            html_escape(name)
        );
    }
    html.push_str("</ul>\n<hr>\n</body>\n</html>\n");

    Ok(Response::new(Status::OK).body(html.into_bytes(), "text/html; charset=utf-8"))
}

fn html_escape(s: &str) -> String {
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

/// Encode un nom de fichier pour un lien relatif (tout sauf les caractères non réservés).
fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaping() {
        assert_eq!(html_escape("<a & \"b\">"), "&lt;a &amp; &quot;b&quot;&gt;");
        assert_eq!(percent_encode("a b?é.txt"), "a%20b%3F%C3%A9.txt");
    }
}
