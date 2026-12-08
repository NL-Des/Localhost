//! Type d'erreur commun au serveur.

use std::fmt;
use std::io;

#[derive(Debug)]
pub enum Error {
    /// Erreur système (appel libc, fichier…).
    Io(io::Error),
    /// Erreur dans le fichier de configuration (`line` = 0 : le fichier entier).
    Config {
        file: String,
        line: usize,
        msg: String,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "erreur d'E/S : {e}"),
            Error::Config { file, line: 0, msg } => write!(f, "{file}: {msg}"),
            Error::Config { file, line, msg } => write!(f, "{file}:{line}: {msg}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}
