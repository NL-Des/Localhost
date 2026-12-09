//! Routage : choix du serveur (virtual host), choix de la route, contrôles
//! dans l'ordre redirect → méthode (405) → taille du corps (413), puis handler
//! (page de session si `session on`, script CGI si l'extension est déclarée
//! par `cgi`, sinon statique / upload / delete).
//! Les pages d'erreur personnalisées du serveur choisi sont appliquées ici.

mod reply;
mod select;
#[cfg(test)]
mod tests;

use std::rc::Rc;

use super::request::Request;
use super::response::Response;
use super::status::Status;
use crate::cgi;
use crate::config::{Route, ServerConfig};
use crate::handlers::{self, error_page};
use crate::session::Sessions;

pub use reply::{body_limit, error, error_for, finish};
use select::relative_path;
pub use select::{select_route, select_server};

/// Contrôles faisables dès la fin des en-têtes, avant de lire le corps.
/// `Some` = la réponse est déjà connue (route absente, redirect, 405, 413).
pub fn precheck(
    servers: &[Rc<ServerConfig>],
    request: &Request,
    body_len: usize,
) -> Option<Response> {
    let Some(server) = select_server(servers, request.header("host")) else {
        return Some(error_page::response(Status::INTERNAL_SERVER_ERROR));
    };
    let route = select_route(server, &request.path);
    let response = check(server, route, request, body_len)?;
    Some(error_page::customize(response, &server.error_pages))
}

/// Résultat du traitement d'une requête complète.
pub enum Handled {
    Response(Response),
    /// Script CGI à lancer ; la réponse viendra de sa sortie (`finish`).
    Cgi(cgi::Job),
}

/// Traite une requête dont le corps a été reçu.
pub fn handle(
    servers: &[Rc<ServerConfig>],
    request: &Request,
    sessions: &mut Sessions,
    client: cgi::Client,
) -> Handled {
    let Some(server) = select_server(servers, request.header("host")) else {
        return Handled::Response(error_page::response(Status::INTERNAL_SERVER_ERROR));
    };
    let route = select_route(server, &request.path);
    let response = match (check(server, route, request, request.body.len()), route) {
        (Some(response), _) => response,
        (None, Some(route)) if route.session => handlers::session::handle(request, sessions),
        (None, Some(route)) => {
            let rel_path = relative_path(&route.prefix, &request.path);
            match cgi::prepare(request, route, rel_path, server, client) {
                Some(Ok(job)) => return Handled::Cgi(job),
                Some(Err(status)) => error_page::response(status),
                None => handlers::handle(request, route, rel_path),
            }
        }
        // `check` renvoie toujours une réponse quand il n'y a pas de route.
        (None, None) => error_page::response(Status::NOT_FOUND),
    };
    Handled::Response(error_page::customize(response, &server.error_pages))
}

fn check(
    server: &ServerConfig,
    route: Option<&Route>,
    request: &Request,
    body_len: usize,
) -> Option<Response> {
    let Some(route) = route else {
        return Some(error_page::response(Status::NOT_FOUND));
    };
    if let Some(redirect) = &route.redirect {
        return Some(
            error_page::response(redirect.status).header("Location", redirect.location.clone()),
        );
    }
    if !route.methods.contains(&request.method) {
        return Some(error_page::method_not_allowed(&route.methods));
    }
    if body_len > route.client_body_size.unwrap_or(server.client_body_size) {
        return Some(error_page::response(Status::PAYLOAD_TOO_LARGE));
    }
    None
}
