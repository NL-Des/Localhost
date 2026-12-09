use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::http::mime;

/// Longueur max d'un nom de fichier (octets), sous la limite de 255 de Linux.
pub const MAX_NAME: usize = 200;
/// Essais `nom-N.ext` avant d'abandonner.
const MAX_SUFFIX: u32 = 1000;

/// Écrit `data` dans `dir` sous `name`, ou `nom-N.ext` si le nom est pris.
/// Renvoie le nom réellement utilisé. `create_new` refuse aussi d'écrire à
/// travers un lien symbolique existant.
pub fn save(dir: &Path, name: &str, data: &[u8]) -> io::Result<String> {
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
pub fn sanitize(filename: &str) -> Option<String> {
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
pub fn generated_name(content_type: &str) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("upload-{secs}-{n}.{}", mime::extension_for(content_type))
}
