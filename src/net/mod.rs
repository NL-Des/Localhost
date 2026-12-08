//! Wrappers sûrs autour de libc (seul endroit avec `cgi/` contenant du `unsafe`).

pub mod epoll;
pub mod socket;

use std::io;
use std::os::fd::{FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};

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

/// Passe à vrai à la réception de SIGINT ou SIGTERM.
static SHUTDOWN: AtomicBool = AtomicBool::new(false);

/// Handler de signal : ne fait qu'une écriture atomique (async-signal-safe).
extern "C" fn request_shutdown(_signal: libc::c_int) {
    SHUTDOWN.store(true, Ordering::Relaxed);
}

/// Installe le handler d'arrêt propre sur SIGINT (Ctrl+C) et SIGTERM.
/// `epoll_wait` est alors interrompu (EINTR) et la boucle voit le drapeau.
pub fn handle_shutdown_signals() -> io::Result<()> {
    let handler = request_shutdown as extern "C" fn(libc::c_int) as libc::sighandler_t;
    for signal in [libc::SIGINT, libc::SIGTERM] {
        // SAFETY : le handler ne fait qu'un store atomique, autorisé dans un handler.
        if unsafe { libc::signal(signal, handler) } == libc::SIG_ERR {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Un arrêt a-t-il été demandé (SIGINT / SIGTERM) ?
pub fn shutdown_requested() -> bool {
    SHUTDOWN.load(Ordering::Relaxed)
}

/// Trop de descripteurs ouverts (processus ou système) ou mémoire noyau
/// épuisée : `accept` réessaiera plus tard.
pub fn is_resource_exhausted(e: &io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(libc::EMFILE | libc::ENFILE | libc::ENOBUFS | libc::ENOMEM)
    )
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
