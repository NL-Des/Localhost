// Gestion des erreurs.

use std::fmt;
use std::io;

#[derive(Debug)]
pub enum Error {
    // Génère une erreur système (Fichier introuvable, socket,...). Format classique de rust.
    Io(io::Error),
    // Génère une erreur personnalisée pour les fichiers de configurations.
    Config {
        file: String,
        line: usize,
        msg: String,
    },
}

impl fmt::Display for Error {
    // Affichage des erreurs.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // Pour les erreurs systèmes.
            Error::Io(e) => write!(f, "erreur d'E/S : {e}"),
            // Pour les erreurs de fichiers de configurations sans lignes dans le fichier.
            Error::Config { file, line: 0, msg } => write!(f, "{file}: {msg}"),
            // Pour les erreurs de fichiers de configurations avec lignes dans le fichier.
            Error::Config { file, line, msg } => write!(f, "{file}:{line}: {msg}"),
        }
    }
}

// Laissé vide pour gérer l'implémentation de Debug et Display.
impl std::error::Error for Error {}

// Permet la conversion d'une erreur système en une erreur personnalisée.
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}
