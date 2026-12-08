//! DELETE d'un fichier.
//!
//! Fichier existant sous la racine → 204 ; absent → 404 ; dossier ou hors de
//! la racine → 403. (La méthode non permise, 405, est traitée par le routeur.)

use std::fs;
use std::path::Path;

use super::{error_page, inside_root, resolve};
use crate::http::response::Response;
use crate::http::status::Status;

pub fn handle(root: &Path, rel_path: &str) -> Response {
    // URL de dossier (y compris la racine de la route) : jamais supprimée.
    if rel_path.is_empty() || rel_path.ends_with('/') {
        return error_page::response(Status::FORBIDDEN);
    }
    let target = resolve(root, rel_path);

    // `symlink_metadata` : un lien symbolique est supprimé lui-même, sans le suivre.
    let meta = match fs::symlink_metadata(&target) {
        Ok(meta) => meta,
        Err(e) => return error_page::response(error_page::status_for_io(&e)),
    };
    if meta.is_dir() {
        return error_page::response(Status::FORBIDDEN);
    }
    // Le dossier qui contient le fichier doit être sous la racine (pas de lien
    // symbolique de dossier qui en sorte).
    let Some(parent) = target.parent() else {
        return error_page::response(Status::FORBIDDEN);
    };
    if !inside_root(root, parent) {
        return error_page::response(Status::FORBIDDEN);
    }

    match fs::remove_file(&target) {
        Ok(()) => Response::new(Status::NO_CONTENT),
        Err(e) => error_page::response(error_page::status_for_io(&e)),
    }
}
