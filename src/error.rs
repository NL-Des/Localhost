//! Type d'erreur commun au serveur.

use std::fmt;
use std::io;

#[derive(Debug)]
#[allow(dead_code)] // utilisé à partir de l'étape 4 (config)
pub enum Error {
    /// Erreur système (appel libc, fichier…).
    Io(io::Error),
    /// Erreur dans le fichier de configuration.
    Config { line: usize, msg: String },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "erreur d'E/S : {e}"),
            Error::Config { line, msg } => write!(f, "config:{line}: {msg}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}
