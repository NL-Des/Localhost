//! Réponses d'erreur et limites, selon le serveur choisi par `Host`.

use std::rc::Rc;

use super::{select_route, select_server};
use crate::config::ServerConfig;
use crate::handlers::error_page;
use crate::http::request::Request;
use crate::http::response::Response;
use crate::http::status::Status;

/// Applique les pages d'erreur du serveur choisi par `Host` (réponse d'un CGI).
pub fn finish(servers: &[Rc<ServerConfig>], request: &Request, response: Response) -> Response {
    match select_server(servers, request.header("host")) {
        Some(server) => error_page::customize(response, &server.error_pages),
        None => response,
    }
}

/// Taille max du corps pour cette requête (`client_body_size` de la route,
/// sinon du serveur). Sert au décodage chunked, dont la taille n'est pas annoncée.
pub fn body_limit(servers: &[Rc<ServerConfig>], request: &Request) -> usize {
    let Some(server) = select_server(servers, request.header("host")) else {
        return 0;
    };
    select_route(server, &request.path)
        .and_then(|r| r.client_body_size)
        .unwrap_or(server.client_body_size)
}

/// Erreur détectée pendant la lecture du corps : pages du serveur choisi par `Host`.
pub fn error_for(servers: &[Rc<ServerConfig>], request: &Request, status: Status) -> Response {
    let response = error_page::response(status);
    match select_server(servers, request.header("host")) {
        Some(server) => error_page::customize(response, &server.error_pages),
        None => response,
    }
}

/// Erreur détectée avant de connaître la requête (parsing) : pages du serveur par défaut.
pub fn error(servers: &[Rc<ServerConfig>], status: Status) -> Response {
    let response = error_page::response(status);
    match servers.first() {
        Some(server) => error_page::customize(response, &server.error_pages),
        None => response,
    }
}
