//! Échanges avec le script : écriture du corps, lecture de la sortie.

use std::io;
use std::os::fd::AsRawFd;

use super::CgiProcess;
use crate::net::cvt_size;

/// Taille lue par un `read` sur le stdout du script.
const READ_CHUNK: usize = 16 * 1024;
/// Au-delà, la sortie du script est refusée (protège la mémoire du serveur).
const MAX_OUTPUT: usize = 64 * 1024 * 1024;

impl CgiProcess {
    /// **Un** `write` du corps restant. `Ok(true)` : tout est écrit, stdin peut être fermé.
    pub fn write_input(&mut self) -> io::Result<bool> {
        let Some(fd) = &self.stdin else {
            return Ok(true);
        };
        let pending = self.input.get(self.input_pos..).unwrap_or_default();
        // SAFETY : `pending` est valide en lecture sur `pending.len()` octets.
        let ret = unsafe { libc::write(fd.as_raw_fd(), pending.as_ptr().cast(), pending.len()) };
        match cvt_size(ret) {
            Ok(n) => self.input_pos += n,
            Err(e) if crate::net::is_transient(&e) => return Ok(false),
            // EPIPE : le script a fermé son stdin sans tout lire. Pas grave.
            Err(e) => return Err(e),
        }
        Ok(self.input_pos >= self.input.len())
    }

    /// **Un** `read` de la sortie du script. `Ok(true)` : EOF, stdout peut être fermé.
    pub fn read_output(&mut self) -> io::Result<bool> {
        let Some(fd) = &self.stdout else {
            return Ok(true);
        };
        let mut buf = [0u8; READ_CHUNK];
        // SAFETY : `buf` est valide en écriture sur `buf.len()` octets.
        let ret = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
        match cvt_size(ret) {
            Ok(0) => Ok(true),
            Ok(n) => {
                if self.output.len() + n > MAX_OUTPUT {
                    return Err(io::Error::other("sortie du script trop volumineuse"));
                }
                self.output
                    .extend_from_slice(buf.get(..n).unwrap_or_default());
                Ok(false)
            }
            Err(e) if crate::net::is_transient(&e) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Ferme le stdin du script (à faire **après** l'avoir retiré d'epoll).
    pub fn close_stdin(&mut self) {
        self.stdin = None;
    }

    /// Ferme le stdout du script (à faire **après** l'avoir retiré d'epoll).
    pub fn close_stdout(&mut self) {
        self.stdout = None;
    }
}
