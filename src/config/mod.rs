//! Configuration : structs `Config`, `ServerConfig`, `Route`.

pub mod lexer;
pub mod parser;

use std::path::PathBuf;

use crate::http::request::Method;

/// Un bloc `route` de la configuration.
/// Étape 4 : préfixe, redirect, cgi, upload, rattachement à un `ServerConfig`.
#[derive(Debug, Clone)]
pub struct Route {
    /// Dossier servi pour cette route.
    pub root: PathBuf,
    /// Méthodes autorisées (les autres → 405 + `Allow`).
    pub methods: Vec<Method>,
    /// Fichier servi pour une URL de dossier (`index index.html`).
    pub index: Option<String>,
    /// Listing HTML d'un dossier sans fichier index.
    pub autoindex: bool,
}
