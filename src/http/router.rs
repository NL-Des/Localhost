//! Routage : choix du serveur (virtual host), choix de la route, contrôles
//! dans l'ordre redirect → méthode (405) → taille du corps (413), puis handler
//! (page de session si `session on`, script CGI si l'extension est déclarée
//! par `cgi`, sinon statique / upload / delete).
//! Les pages d'erreur personnalisées du serveur choisi sont appliquées ici.

use std::rc::Rc;

use super::request::Request;
use super::response::Response;
use super::status::Status;
use crate::cgi;
use crate::config::{Route, ServerConfig};
use crate::handlers::{self, error_page};
use crate::session::Sessions;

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

/// Serveur dont un `server_name` correspond à `Host` (sans le port), sinon le premier.
pub fn select_server<'a>(
    servers: &'a [Rc<ServerConfig>],
    host: Option<&str>,
) -> Option<&'a ServerConfig> {
    let by_name = host.map(host_name).and_then(|name| {
        servers
            .iter()
            .find(|s| s.server_names.iter().any(|n| n.eq_ignore_ascii_case(name)))
    });
    by_name.or_else(|| servers.first()).map(|s| &**s)
}

/// `exemple.com:8080` → `exemple.com` ; `[::1]:8080` → `::1`.
fn host_name(host: &str) -> &str {
    match host.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    }
}

/// Route au plus long préfixe qui correspond sur une frontière de segment.
pub fn select_route<'a>(server: &'a ServerConfig, path: &str) -> Option<&'a Route> {
    server
        .routes
        .iter()
        .filter(|r| matches_prefix(&r.prefix, path))
        .max_by_key(|r| r.prefix.len())
}

/// `/up` correspond à `/up` et `/up/x`, mais pas à `/upload`.
fn matches_prefix(prefix: &str, path: &str) -> bool {
    if prefix == "/" {
        return true;
    }
    path.strip_prefix(prefix)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Partie du chemin après le préfixe de route : `/test/page.html` avec la route
/// `/test` → `/page.html`, à joindre au `root` de la route.
fn relative_path<'p>(prefix: &str, path: &'p str) -> &'p str {
    if prefix == "/" {
        path
    } else {
        path.get(prefix.len()..).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::parser;

    fn servers(text: &str) -> Vec<Rc<ServerConfig>> {
        parser::parse(text)
            .unwrap()
            .servers
            .into_iter()
            .map(Rc::new)
            .collect()
    }

    #[test]
    fn prefixes() {
        assert!(matches_prefix("/", "/anything"));
        assert!(matches_prefix("/up", "/up"));
        assert!(matches_prefix("/up", "/up/"));
        assert!(matches_prefix("/up", "/up/x"));
        assert!(!matches_prefix("/up", "/upload"));
        assert_eq!(relative_path("/test", "/test/page.html"), "/page.html");
        assert_eq!(relative_path("/test", "/test"), "");
        assert_eq!(relative_path("/", "/a"), "/a");
    }

    #[test]
    fn longest_prefix_wins() {
        let s = servers(
            "server { ports 9000
                route / { root . }
                route /up { root . }
                route /upload { root . }
                route /upload/img { root . }
            }",
        );
        let route = |p| select_route(&s[0], p).map(|r| r.prefix.as_str());
        assert_eq!(route("/upload/img/a.png"), Some("/upload/img"));
        assert_eq!(route("/upload/imgs"), Some("/upload"));
        assert_eq!(route("/up/x"), Some("/up"));
        assert_eq!(route("/upx"), Some("/"));
    }

    #[test]
    fn virtual_hosts() {
        let s = servers(
            "server { ports 9000; server_name a.local; route / { root . } }
             server { ports 9000; server_name b.local; route / { root . } }",
        );
        let pick = |h| select_server(&s, h).map(|s| s.number);
        assert_eq!(pick(Some("b.local")), Some(2));
        assert_eq!(pick(Some("B.LOCAL:9000")), Some(2));
        assert_eq!(pick(Some("inconnu")), Some(1));
        assert_eq!(pick(None), Some(1));
        assert_eq!(host_name("[::1]:80"), "::1");
    }
}
