//! Traitement des requêtes une fois routées.

pub mod autoindex;
pub mod delete;
pub mod error_page;
pub mod session;
pub mod static_file;
pub mod upload;

use std::fs;
use std::path::{Path, PathBuf};

use crate::config::Route;
use crate::http::request::{Method, Request};
use crate::http::response::Response;
use crate::http::status::Status;

/// Construit la réponse d'une requête complète (aucune E/S réseau).
/// Le routeur a déjà vérifié redirection, méthode et taille du corps.
/// `rel_path` : chemin de la requête sans le préfixe de la route.
pub fn handle(request: &Request, route: &Route, rel_path: &str) -> Response {
    let Some(root) = &route.root else {
        // Impossible après validation : une route sans root est une redirection.
        return error_page::response(Status::INTERNAL_SERVER_ERROR);
    };
    match request.method {
        Method::Get => static_file::serve(request, route, root, rel_path),
        Method::Post => upload::handle(request, root, rel_path),
        Method::Delete => delete::handle(root, rel_path),
        _ => error_page::response(Status::NOT_IMPLEMENTED),
    }
}

/// `root` + chemin relatif à la route (normalisé, donc sans `..`).
fn resolve(root: &Path, url_path: &str) -> PathBuf {
    root.join(url_path.trim_start_matches('/'))
}

/// Vrai si `path`, liens symboliques résolus, reste sous `root`.
fn inside_root(root: &Path, path: &Path) -> bool {
    match (fs::canonicalize(root), fs::canonicalize(path)) {
        (Ok(root), Ok(path)) => path.starts_with(root),
        _ => false,
    }
}
