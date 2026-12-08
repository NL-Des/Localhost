//! Wrappers sûrs autour de libc (seul endroit avec `cgi/` contenant du `unsafe`).

pub mod epoll;
pub mod socket;

use std::io;
use std::os::fd::{FromRawFd, OwnedFd};

/// Convertit le retour d'un appel libc (`-1` = erreur) en `io::Result`.
/// L'erreur est lue dans `errno` via `last_os_error`.
pub(crate) fn cvt(ret: libc::c_int) -> io::Result<libc::c_int> {
    if ret == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(ret)
    }
}

/// Idem pour les appels qui renvoient un `ssize_t` (recv, send).
pub(crate) fn cvt_size(ret: libc::ssize_t) -> io::Result<usize> {
    if ret < 0 {
        Err(io::Error::last_os_error())
    } else {
        // ret >= 0 : la conversion ne peut pas échouer.
        Ok(ret.unsigned_abs())
    }
}

/// Prend possession d'un descripteur fraîchement renvoyé par le noyau.
pub(crate) fn owned(fd: libc::c_int) -> OwnedFd {
    // SAFETY : `fd` vient d'être créé par le noyau et n'appartient à personne d'autre.
    unsafe { OwnedFd::from_raw_fd(fd) }
}

/// Ignore SIGPIPE : écrire sur un socket fermé par le client renvoie alors EPIPE
/// au lieu de tuer le processus (en plus de `MSG_NOSIGNAL` sur chaque `send`).
pub fn ignore_sigpipe() -> io::Result<()> {
    // SAFETY : on installe la disposition prédéfinie SIG_IGN, aucun handler Rust.
    let previous = unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
    if previous == libc::SIG_ERR {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Remplit `buf` d'octets aléatoires du noyau (`getrandom`, même source que
/// `/dev/urandom`). Pas de descripteur, donc rien à faire passer par epoll.
pub fn random_bytes(buf: &mut [u8]) -> io::Result<()> {
    let mut filled = 0;
    while let Some(rest) = buf.get_mut(filled..).filter(|r| !r.is_empty()) {
        // SAFETY : `rest` est une tranche valide de `rest.len()` octets inscriptibles.
        let ret = unsafe { libc::getrandom(rest.as_mut_ptr().cast(), rest.len(), 0) };
        match cvt_size(ret) {
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// EAGAIN / EWOULDBLOCK / EINTR : « rien à faire pour l'instant », pas une vraie erreur.
pub fn is_transient(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}
