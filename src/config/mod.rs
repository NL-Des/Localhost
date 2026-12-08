//! Configuration : structs `ServerConfig`, `Route`, et chargement du fichier.
//!
//! Le chargement se fait en deux temps (audit Q31) :
//! - une **erreur de syntaxe** (fichier illisible, accolade manquante…) est fatale ;
//! - une **erreur de validation** dans un bloc `server` n'écarte que ce bloc,
//!   les autres serveurs démarrent normalement.

pub mod lexer;
pub mod parser;

use std::collections::HashMap;
use std::fs;
use std::net::Ipv4Addr;
use std::path::PathBuf;

use crate::error::Error;
use crate::http::request::Method;
use crate::http::status::Status;

/// `client_body_size` par défaut : 1 Mo.
pub const DEFAULT_BODY_SIZE: usize = 1024 * 1024;

/// Un bloc `server`.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// Numéro du bloc dans le fichier (à partir de 1), pour les messages.
    pub number: usize,
    /// Ligne où commence le bloc.
    pub line: usize,
    pub host: Ipv4Addr,
    /// Au moins un port, sans doublon.
    pub ports: Vec<u16>,
    /// Noms comparés à l'en-tête `Host` (virtual hosts). Vide = aucun nom.
    pub server_names: Vec<String>,
    /// Code d'erreur -> page personnalisée.
    pub error_pages: HashMap<u16, PathBuf>,
    /// Taille maximale du corps d'une requête (413 au-delà).
    pub client_body_size: usize,
    /// Au moins une route, préfixes distincts.
    pub routes: Vec<Route>,
}

/// Un bloc `route` d'un serveur.
#[derive(Debug, Clone)]
pub struct Route {
    /// Préfixe d'URL normalisé, sans `/` final (sauf la racine `/`).
    pub prefix: String,
    /// Dossier servi. Absent seulement si la route est une redirection.
    pub root: Option<PathBuf>,
    /// Méthodes autorisées (les autres → 405 + `Allow`).
    pub methods: Vec<Method>,
    /// Fichier servi pour une URL de dossier (`index index.html`).
    pub index: Option<String>,
    /// Listing HTML d'un dossier sans fichier index.
    pub autoindex: bool,
    /// `redirect [code] url` : prioritaire sur tout le reste.
    pub redirect: Option<Redirect>,
    /// Extension (avec le point) -> interpréteur.
    #[allow(dead_code)] // utilisé à l'étape 7 (CGI)
    pub cgi: HashMap<String, PathBuf>,
    /// Remplace la valeur du serveur pour cette route.
    pub client_body_size: Option<usize>,
    /// `session on` : la route sert la page de démonstration des sessions
    /// (compteur de visites lié au cookie `session_id`).
    pub session: bool,
}

#[derive(Debug, Clone)]
pub struct Redirect {
    pub status: Status,
    pub location: String,
}

/// Lit et valide le fichier de configuration. Les blocs `server` invalides
/// sont signalés sur stderr puis écartés ; seule une erreur de syntaxe, ou
/// l'absence de tout serveur valide, renvoie une erreur.
pub fn load(path: &str) -> Result<Vec<ServerConfig>, Error> {
    let error = |line, msg| Error::Config {
        file: path.to_string(),
        line,
        msg,
    };
    let text =
        fs::read_to_string(path).map_err(|e| error(0, format!("lecture impossible : {e}")))?;
    let parsed = parser::parse(&text).map_err(|d| error(d.line, d.msg))?;
    for warning in parsed.warnings {
        eprintln!("{}", error(warning.line, warning.msg));
    }
    if parsed.servers.is_empty() {
        let msg = if parsed.blocks == 0 {
            "aucun bloc 'server'"
        } else {
            "aucun bloc 'server' valide"
        };
        return Err(error(0, msg.to_string()));
    }
    Ok(parsed.servers)
}
