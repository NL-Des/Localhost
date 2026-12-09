//! Recherche du script dans l'URL et préparation du `Job`.

use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use super::env::environment;
use super::{Client, Job, Script};
use crate::config::{Route, ServerConfig};
use crate::http::request::Request;
use crate::http::status::Status;
use crate::log;

/// Parcourt les segments de `rel_path` : le premier qui est un fichier dont
/// l'extension est déclarée par `cgi` est le script, la suite est `PATH_INFO`.
pub(super) fn find_script(route: &Route, root: &Path, rel_path: &str) -> Option<Script> {
    let mut fs_path = root.to_path_buf();
    let mut consumed = 0;
    for segment in rel_path.split('/') {
        // `rel_path` est normalisé : pas de `.`, `..` ni `//` ; seul le premier segment est vide.
        consumed += segment.len() + 1;
        if segment.is_empty() {
            continue;
        }
        fs_path.push(segment);
        let meta = fs::metadata(&fs_path).ok()?;
        if meta.is_dir() {
            continue;
        }
        let interpreter = segment
            .rfind('.')
            .and_then(|dot| segment.get(dot..))
            .and_then(|ext| route.cgi.get(ext))?;
        // `consumed` compte un `/` de trop pour le premier segment vide.
        let end = (consumed - 1).min(rel_path.len());
        let (script_part, path_info) = rel_path.split_at_checked(end)?;
        let prefix = if route.prefix == "/" {
            ""
        } else {
            &route.prefix
        };
        return Some(Script {
            path: fs_path,
            interpreter: interpreter.clone(),
            script_name: format!("{prefix}{script_part}"),
            path_info: path_info.to_string(),
        });
    }
    None
}

pub(super) fn build(
    request: &Request,
    root: &Path,
    script: Script,
    server: &ServerConfig,
    client: Client,
) -> Result<Job, Status> {
    // Un lien symbolique ne doit pas faire exécuter un fichier hors de la racine.
    let (Ok(root), Ok(path)) = (fs::canonicalize(root), fs::canonicalize(&script.path)) else {
        return Err(Status::NOT_FOUND);
    };
    if !path.starts_with(&root) {
        return Err(Status::FORBIDDEN);
    }
    let interpreter = fs::canonicalize(&script.interpreter).map_err(|e| {
        log::error!("cgi : interpréteur {} : {e}", script.interpreter.display());
        Status::INTERNAL_SERVER_ERROR
    })?;
    let dir = path.parent().unwrap_or(&root).to_path_buf();

    let env = environment(request, &root, &path, &script, server, client);
    let env = env
        .into_iter()
        .map(|(k, v)| CString::new(format!("{k}={v}")))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| Status::BAD_REQUEST)?;

    let c_path = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(|_| Status::NOT_FOUND);
    Ok(Job {
        interpreter: c_path(&interpreter)?,
        script: c_path(&path)?,
        dir: c_path(&dir)?,
        env,
        input: Vec::new(),
        name: script.script_name,
    })
}
