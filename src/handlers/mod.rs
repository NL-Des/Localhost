//! Traitement des requêtes une fois routées.

pub mod autoindex;
pub mod delete;
pub mod error_page;
pub mod static_file;
pub mod upload;

use crate::config::Route;
use crate::http::request::{Method, Request};
use crate::http::response::Response;
use crate::http::status::Status;

/// Construit la réponse d'une requête complète (aucune E/S réseau).
pub fn handle(request: &Request, route: &Route) -> Response {
    if !route.methods.contains(&request.method) {
        return error_page::method_not_allowed(&route.methods);
    }
    match request.method {
        Method::Get => static_file::serve(request, route),
        // Étape 5 : POST (upload) et DELETE.
        _ => error_page::response(Status::NOT_IMPLEMENTED),
    }
}
