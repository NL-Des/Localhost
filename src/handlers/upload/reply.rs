use std::fmt::Write as _;
use std::io;

use crate::handlers::error_page;
use crate::http;
use crate::http::response::Response;
use crate::http::status::Status;
use crate::log;

pub fn io_status(e: io::Error) -> Status {
    log::error!("upload : {e}");
    error_page::status_for_io(&e)
}

/// 201 Created + `Location` du premier fichier + petite page de liens.
pub fn created(dir_url: &str, names: &[String]) -> Response {
    let mut html = String::from(
        "<!DOCTYPE html>\n<html lang=\"fr\">\n<head><meta charset=\"utf-8\">\
         <title>201 Created</title></head>\n<body>\n<h1>Fichier(s) enregistré(s)</h1>\n<ul>\n",
    );
    let urls: Vec<String> = names
        .iter()
        .map(|n| {
            format!(
                "{}{}",
                http::percent_encode(dir_url),
                http::percent_encode(n)
            )
        })
        .collect();
    for (name, url) in names.iter().zip(&urls) {
        let _ = writeln!(
            html,
            "<li><a href=\"{url}\">{}</a></li>",
            http::html_escape(name)
        );
    }
    let _ = write!(
        html,
        "</ul>\n<p><a href=\"{}\">Retour au dossier</a></p>\n</body>\n</html>\n",
        http::percent_encode(dir_url)
    );

    let mut response =
        Response::new(Status::CREATED).body(html.into_bytes(), "text/html; charset=utf-8");
    if let Some(first) = urls.first() {
        response = response.header("Location", first.clone());
    }
    response
}
