//! Pages d'erreur par défaut, générées en mémoire, et pages personnalisées
//! (`error_page 404 ./www/errors/404.html`).

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::PathBuf;

use crate::http::mime;
use crate::http::request::Method;
use crate::http::response::{Response, SERVER_NAME};
use crate::http::status::Status;
use crate::log;

pub fn response(status: Status) -> Response {
    let (code, reason) = (status.code(), status.reason());
    let body = format!(
        "<!DOCTYPE html>\n\
         <html lang=\"fr\">\n\
         <head><meta charset=\"utf-8\"><title>{code} {reason}</title></head>\n\
         <body>\n\
         \x20 <h1>{code} {reason}</h1>\n\
         \x20 <hr><p>{SERVER_NAME}</p>\n\
         </body>\n\
         </html>\n"
    );
    Response::new(status)
        .body(body.into_bytes(), "text/html; charset=utf-8")
        .default_page()
}

/// Remplace une page d'erreur par défaut par la page configurée pour son code.
/// Si le fichier ne peut pas être lu, la page par défaut est gardée.
/// Lecture disque bloquante, tolérée (les fichiers réguliers ne passent pas par epoll).
pub fn customize(response: Response, pages: &HashMap<u16, PathBuf>) -> Response {
    if !response.is_default_page() {
        return response;
    }
    let Some(path) = pages.get(&response.status().code()) else {
        return response;
    };
    match fs::read(path) {
        Ok(bytes) => response.body(bytes, mime::from_path(path)),
        Err(e) => {
            log::error!(
                "page d'erreur {} : {e} (page par défaut servie)",
                path.display()
            );
            response
        }
    }
}

/// 405 avec l'en-tête `Allow` obligatoire.
pub fn method_not_allowed(allowed: &[Method]) -> Response {
    let allow: Vec<&str> = allowed.iter().map(|m| m.as_str()).collect();
    response(Status::METHOD_NOT_ALLOWED).header("Allow", allow.join(", "))
}

/// Erreur d'accès disque -> statut HTTP.
pub fn status_for_io(e: &io::Error) -> Status {
    match e.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory | io::ErrorKind::InvalidFilename => {
            Status::NOT_FOUND
        }
        io::ErrorKind::PermissionDenied => Status::FORBIDDEN,
        _ => Status::INTERNAL_SERVER_ERROR,
    }
}
