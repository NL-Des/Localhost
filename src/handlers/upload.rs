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

use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::autoindex::html_escape;
use super::{error_page, inside_root, resolve};
use crate::http::request::Request;
use crate::http::response::Response;
use crate::http::status::Status;
use crate::http::{self, mime, multipart};

/// Longueur max d'un nom de fichier (octets), sous la limite de 255 de Linux.
const MAX_NAME: usize = 200;
/// Essais `nom-N.ext` avant d'abandonner.
const MAX_SUFFIX: u32 = 1000;

pub fn handle(request: &Request, root: &Path, rel_path: &str) -> Response {
    let content_type = request.header("content-type").unwrap_or_default();

    // Dossier de destination, son URL, et le nom demandé dans l'URL s'il y en a un.
    let target = resolve(root, rel_path);
    let (dir, dir_url, url_name) = if rel_path.is_empty() || rel_path.ends_with('/') || target.is_dir() {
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
        (parent.to_path_buf(), format!("{url_dir}/"), Some(name.to_string()))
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
            save(&dir, &name, &request.body).map(|n| vec![n]).map_err(io_status)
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

/// Écrit `data` dans `dir` sous `name`, ou `nom-N.ext` si le nom est pris.
/// Renvoie le nom réellement utilisé. `create_new` refuse aussi d'écrire à
/// travers un lien symbolique existant.
fn save(dir: &Path, name: &str, data: &[u8]) -> io::Result<String> {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, Some(ext)),
        _ => (name, None),
    };
    for n in 0..=MAX_SUFFIX {
        let candidate = match (n, ext) {
            (0, _) => name.to_string(),
            (n, Some(ext)) => format!("{stem}-{n}.{ext}"),
            (n, None) => format!("{stem}-{n}"),
        };
        let path = dir.join(&candidate);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                if let Err(e) = file.write_all(data) {
                    // Pas de fichier tronqué laissé sur le disque.
                    let _ = fs::remove_file(&path);
                    return Err(e);
                }
                return Ok(candidate);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Nom envoyé par le client → nom sûr : dernier segment seulement (pas de
/// `/` ni de `\`), pas de `..` ni de fichier caché, caractères spéciaux remplacés.
/// `None` s'il ne reste rien d'utilisable.
fn sanitize(filename: &str) -> Option<String> {
    let base = filename.rsplit(['/', '\\']).next().unwrap_or_default();
    let mut name: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = name.trim().trim_start_matches('.').to_string();
    name = trimmed;
    if name.len() > MAX_NAME {
        let mut end = MAX_NAME;
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        name.truncate(end);
    }
    (!name.is_empty()).then_some(name)
}

/// `upload-<secondes>-<compteur>.<ext>` (extension déduite du `Content-Type`).
fn generated_name(content_type: &str) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("upload-{secs}-{n}.{}", mime::extension_for(content_type))
}

fn io_status(e: io::Error) -> Status {
    eprintln!("upload : {e}");
    error_page::status_for_io(&e)
}

/// 201 Created + `Location` du premier fichier + petite page de liens.
fn created(dir_url: &str, names: &[String]) -> Response {
    let mut html = String::from(
        "<!DOCTYPE html>\n<html lang=\"fr\">\n<head><meta charset=\"utf-8\">\
         <title>201 Created</title></head>\n<body>\n<h1>Fichier(s) enregistré(s)</h1>\n<ul>\n",
    );
    let urls: Vec<String> = names
        .iter()
        .map(|n| format!("{}{}", http::percent_encode(dir_url), http::percent_encode(n)))
        .collect();
    for (name, url) in names.iter().zip(&urls) {
        let _ = writeln!(html, "<li><a href=\"{url}\">{}</a></li>", html_escape(name));
    }
    let _ = write!(
        html,
        "</ul>\n<p><a href=\"{}\">Retour au dossier</a></p>\n</body>\n</html>\n",
        http::percent_encode(dir_url)
    );

    let mut response =
        Response::new(Status::CREATED).body(html.into_bytes(), "text/html; charset=utf-8");
    if let Some(first) = urls.first() {
        response = response.header("Location", first.clone());
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizing() {
        assert_eq!(sanitize("photo.png").as_deref(), Some("photo.png"));
        assert_eq!(sanitize("../../etc/passwd").as_deref(), Some("passwd"));
        assert_eq!(sanitize("C:\\Users\\x\\a b.txt").as_deref(), Some("a b.txt"));
        assert_eq!(sanitize(".."), None);
        assert_eq!(sanitize("/"), None);
        assert_eq!(sanitize(".bashrc").as_deref(), Some("bashrc"));
        assert_eq!(sanitize("a\nb?.txt").as_deref(), Some("a_b_.txt"));
        assert!(sanitize(&"é".repeat(300)).unwrap().len() <= MAX_NAME);
    }

    #[test]
    fn save_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("localhost-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(save(&dir, "f.txt", b"1").unwrap(), "f.txt");
        assert_eq!(save(&dir, "f.txt", b"2").unwrap(), "f-1.txt");
        assert_eq!(save(&dir, "noext", b"3").unwrap(), "noext");
        assert_eq!(save(&dir, "noext", b"4").unwrap(), "noext-1");
        assert_eq!(fs::read(dir.join("f-1.txt")).unwrap(), b"2");
        fs::remove_dir_all(&dir).unwrap();
    }
}
