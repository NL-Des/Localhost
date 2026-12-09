//! Corps de réponse lu depuis un fichier, par blocs.

use std::fs::File;
use std::io::{self, Read};

/// Taille d'un bloc de fichier lu pour un `send`.
const FILE_CHUNK: u64 = 64 * 1024;

/// Reste d'un fichier à envoyer après les en-têtes.
pub struct FileBody {
    pub(super) file: File,
    pub(super) remaining: u64,
}

impl FileBody {
    pub fn is_done(&self) -> bool {
        self.remaining == 0
    }

    /// Remplace le contenu de `buf` par le bloc suivant du fichier.
    /// Lecture disque bloquante, tolérée : epoll ne gère pas les fichiers réguliers.
    pub fn fill(&mut self, buf: &mut Vec<u8>) -> io::Result<()> {
        let want = self.remaining.min(FILE_CHUNK);
        buf.clear();
        let n = (&mut self.file).take(want).read_to_end(buf)?;
        if n == 0 {
            // Le fichier a rétréci : impossible de tenir le Content-Length annoncé.
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.remaining = self.remaining.saturating_sub(n as u64);
        Ok(())
    }
}
