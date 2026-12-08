//! Pages d'erreur par défaut, générées en mémoire.
//! Étape 4 : pages personnalisées (`error_page 404 ./www/errors/404.html`).

use std::io;

use crate::http::request::Method;
use crate::http::response::{Response, SERVER_NAME};
use crate::http::status::Status;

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
    Response::new(status).body(body.into_bytes(), "text/html; charset=utf-8")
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
