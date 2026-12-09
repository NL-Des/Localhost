//! CGI : choix du script, variables d'environnement, lancement fork/execve.
//!
//! Tout ce qui alloue (chemins, `CString`, tableaux `argv`/`envp`) est préparé
//! **avant** le `fork` : l'enfant ne fait ensuite que des appels
//! async-signal-safe (`dup2`, `chdir`, `signal`, `execve`, `_exit`).

mod child;
mod env;
pub mod output;
pub mod process;
mod script;
mod spawn;
#[cfg(test)]
mod tests;

use std::ffi::CString;
use std::net::SocketAddrV4;
use std::path::PathBuf;

pub use process::CgiProcess;
pub use spawn::spawn;

use crate::config::{Route, ServerConfig};
use crate::http::request::Request;
use crate::http::status::Status;
use script::{build, find_script};

/// Adresses de la connexion, pour `SERVER_PORT`, `REMOTE_ADDR`…
#[derive(Debug, Clone, Copy)]
pub struct Client {
    /// Adresse du listener qui a accepté le client.
    pub local: SocketAddrV4,
    pub peer: SocketAddrV4,
}

/// Tout ce qu'il faut pour lancer un script, prêt pour `execve`.
#[derive(Debug)]
pub struct Job {
    interpreter: CString,
    script: CString,
    /// Dossier du script : l'enfant y fait `chdir`.
    dir: CString,
    env: Vec<CString>,
    /// Corps de la requête (déjà décodé s'il était chunked), écrit sur le stdin du script.
    pub input: Vec<u8>,
    /// Pour le journal.
    pub name: String,
}

/// Script trouvé dans l'URL.
struct Script {
    /// Chemin canonique du fichier.
    path: PathBuf,
    interpreter: PathBuf,
    /// Partie de l'URL qui désigne le script (`/cgi-bin/env.py`).
    script_name: String,
    /// Ce qui suit le script dans l'URL (`/a/b` pour `/cgi-bin/env.py/a/b`).
    path_info: String,
}

/// `None` : la requête ne vise pas un script CGI de la route (servie normalement).
/// `Some(Err)` : c'est un script, mais il ne peut pas être lancé.
pub fn prepare(
    request: &Request,
    route: &Route,
    rel_path: &str,
    server: &ServerConfig,
    client: Client,
) -> Option<Result<Job, Status>> {
    let root = route.root.as_ref()?;
    if route.cgi.is_empty() {
        return None;
    }
    let script = find_script(route, root, rel_path)?;
    Some(build(request, root, script, server, client))
}
