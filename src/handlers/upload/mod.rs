//! POST : enregistrement d'un corps brut ou multipart.
//!
//! - `POST /upload/` (dossier) avec un corps `multipart/form-data` : chaque
//!   partie qui porte un `filename` est enregistrée dans le dossier.
//! - `POST /upload/` avec un autre corps : enregistré sous un nom généré.
//! - `POST /upload/nom.txt` : corps brut enregistré sous ce nom.
//!
//! Un fichier existant n'est jamais écrasé : `nom-1.txt`, `nom-2.txt`…
//! Réponse 201 + `Location` (URL du premier fichier enregistré).
//! Le corps est écrit tel quel, en octets : aucune conversion en `String`.

mod reply;
mod save;
#[cfg(test)]
mod tests;

use std::fs;
use std::path::Path;

use super::{error_page, inside_root, resolve};
use crate::http::multipart;
use crate::http::request::Request;
use crate::http::response::Response;
use crate::http::status::Status;
use reply::{created, io_status};
use save::{generated_name, sanitize, save};

pub fn handle(request: &Request, root: &Path, rel_path: &str) -> Response {
    let content_type = request.header("content-type").unwrap_or_default();

    // Dossier de destination, son URL, et le nom demandé dans l'URL s'il y en a un.
    let target = resolve(root, rel_path);
    let (dir, dir_url, url_name) =
        if rel_path.is_empty() || rel_path.ends_with('/') || target.is_dir() {
            let mut url = request.path.clone();
            if !url.ends_with('/') {
                url.push('/');
            }
            (target, url, None)
        } else {
            // Chemin normalisé : le dernier segment est un nom simple (ni `/` ni `..`).
            let (url_dir, name) = request.path.rsplit_once('/').unwrap_or(("", &request.path));
            let Some(parent) = target.parent() else {
                return error_page::response(Status::FORBIDDEN);
            };
            (
                parent.to_path_buf(),
                format!("{url_dir}/"),
                Some(name.to_string()),
            )
        };

    match fs::metadata(&dir) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return error_page::response(Status::NOT_FOUND),
        Err(e) => return error_page::response(error_page::status_for_io(&e)),
    }
    if !inside_root(root, &dir) {
        return error_page::response(Status::FORBIDDEN);
    }

    let saved = match multipart::boundary(content_type) {
        Some(boundary) => save_multipart(&dir, &request.body, &boundary),
        None => {
            let name = url_name
                .and_then(|n| sanitize(&n))
                .unwrap_or_else(|| generated_name(content_type));
            save(&dir, &name, &request.body)
                .map(|n| vec![n])
                .map_err(io_status)
        }
    };
    match saved {
        Ok(names) => created(&dir_url, &names),
        Err(status) => error_page::response(status),
    }
}

/// Enregistre chaque partie fichier. Aucun fichier dans le formulaire → 400.
fn save_multipart(dir: &Path, body: &[u8], boundary: &str) -> Result<Vec<String>, Status> {
    let parts = multipart::parse(body, boundary).ok_or(Status::BAD_REQUEST)?;
    let mut names = Vec::new();
    for part in parts {
        // Champ texte, ou champ fichier laissé vide dans le formulaire.
        let Some(filename) = part.filename.filter(|f| !f.is_empty()) else {
            continue;
        };
        let name = sanitize(&filename).unwrap_or_else(|| generated_name(""));
        names.push(save(dir, &name, part.data).map_err(io_status)?);
    }
    if names.is_empty() {
        return Err(Status::BAD_REQUEST);
    }
    Ok(names)
}
