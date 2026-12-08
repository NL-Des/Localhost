//! GET d'un fichier ou d'un dossier (index, autoindex, redirection `/`).

use std::fs::{self, File};
use std::path::{Path, PathBuf};

use super::{autoindex, error_page};
use crate::config::Route;
use crate::http::mime;
use crate::http::request::Request;
use crate::http::response::Response;
use crate::http::status::Status;

/// `root` : racine de la route ; `rel_path` : chemin de l'URL sans le préfixe de la route.
pub fn serve(request: &Request, route: &Route, root: &Path, rel_path: &str) -> Response {
    let fs_path = resolve(root, rel_path);

    let meta = match fs::metadata(&fs_path) {
        Ok(meta) => meta,
        Err(e) => return error_page::response(error_page::status_for_io(&e)),
    };
    // Le chemin est déjà normalisé, mais un lien symbolique pourrait sortir de la racine.
    if !inside_root(root, &fs_path) {
        return error_page::response(Status::FORBIDDEN);
    }

    if meta.is_dir() {
        serve_dir(request, route, &fs_path)
    } else if meta.is_file() {
        send_file(&fs_path)
    } else {
        // Socket, FIFO, périphérique… : jamais servis.
        error_page::response(Status::FORBIDDEN)
    }
}

/// Dossier : redirection si le `/` final manque, sinon index, sinon autoindex, sinon 403.
fn serve_dir(request: &Request, route: &Route, dir: &Path) -> Response {
    if !request.path.ends_with('/') {
        let mut location = format!("{}/", request.raw_path);
        if !request.query.is_empty() {
            location.push('?');
            location.push_str(&request.query);
        }
        return error_page::response(Status::MOVED_PERMANENTLY).header("Location", location);
    }
    if let Some(index) = &route.index {
        let index_path = dir.join(index);
        if index_path.is_file() {
            return send_file(&index_path);
        }
    }
    if route.autoindex {
        return autoindex::listing(&request.path, dir)
            .unwrap_or_else(|e| error_page::response(error_page::status_for_io(&e)));
    }
    error_page::response(Status::FORBIDDEN)
}

fn send_file(path: &Path) -> Response {
    let opened = File::open(path).and_then(|file| {
        let len = file.metadata()?.len();
        Ok((file, len))
    });
    match opened {
        Ok((file, len)) => Response::new(Status::OK).file(file, len, mime::from_path(path)),
        Err(e) => error_page::response(error_page::status_for_io(&e)),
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
