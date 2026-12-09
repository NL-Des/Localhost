//! Listing HTML d'un dossier (`autoindex on`).

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::Path;

use crate::http::status::Status;
use crate::http::{self, response::Response};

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

    let title = http::html_escape(url_path);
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
            http::percent_encode(name),
            http::html_escape(name)
        );
    }
    html.push_str("</ul>\n<hr>\n</body>\n</html>\n");

    Ok(Response::new(Status::OK).body(html.into_bytes(), "text/html; charset=utf-8"))
}
