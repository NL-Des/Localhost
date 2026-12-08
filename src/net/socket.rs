//! Wrappers sûrs autour de libc : socket/bind/listen/accept/recv/send/close, O_NONBLOCK.
//!
//! Chaque appel système `unsafe` est isolé dans une petite fonction qui renvoie
//! `io::Result`. Les descripteurs sont rendus sous forme d'`OwnedFd` : ils sont
//! fermés automatiquement (`close`) quand ils sortent de portée, ce qui évite
//! les fuites de descripteurs.

use std::io;
use std::net::Ipv4Addr;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

/// Convertit le retour d'un appel libc (`-1` = erreur) en `io::Result`.
/// L'erreur est lue dans `errno` via `last_os_error`.
fn cvt(ret: libc::c_int) -> io::Result<libc::c_int> {
    if ret == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(ret)
    }
}

/// Idem pour les appels qui renvoient un `ssize_t` (recv, send).
fn cvt_size(ret: libc::ssize_t) -> io::Result<usize> {
    if ret < 0 {
        Err(io::Error::last_os_error())
    } else {
        // ret >= 0 : la conversion ne peut pas échouer.
        Ok(ret.unsigned_abs())
    }
}

/// Prend possession d'un descripteur fraîchement renvoyé par le noyau.
fn owned(fd: libc::c_int) -> OwnedFd {
    // SAFETY : `fd` vient d'être créé par socket/accept et n'appartient à personne d'autre.
    unsafe { OwnedFd::from_raw_fd(fd) }
}

/// Crée un socket TCP d'écoute sur `ip:port` (socket + SO_REUSEADDR + bind + listen).
pub fn listen_tcp(ip: Ipv4Addr, port: u16) -> io::Result<OwnedFd> {
    // SAFETY : appel système sans pointeur.
    let fd = owned(cvt(unsafe {
        libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0)
    })?);

    // SO_REUSEADDR : permet de relancer le serveur sans attendre la fin du TIME_WAIT.
    let one: libc::c_int = 1;
    // SAFETY : on passe un pointeur vers un c_int valide et sa taille exacte.
    cvt(unsafe {
        libc::setsockopt(
            fd.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_REUSEADDR,
            (&raw const one).cast(),
            size_of::<libc::c_int>() as libc::socklen_t,
        )
    })?;

    // Adresse en ordre réseau (big-endian).
    let addr = libc::sockaddr_in {
        sin_family: libc::AF_INET as libc::sa_family_t,
        sin_port: port.to_be(),
        sin_addr: libc::in_addr {
            s_addr: u32::from(ip).to_be(),
        },
        sin_zero: [0; 8],
    };
    // SAFETY : `addr` est un sockaddr_in valide, sa taille est passée exactement.
    cvt(unsafe {
        libc::bind(
            fd.as_raw_fd(),
            (&raw const addr).cast(),
            size_of::<libc::sockaddr_in>() as libc::socklen_t,
        )
    })?;

    // SAFETY : appel système sans pointeur.
    cvt(unsafe { libc::listen(fd.as_raw_fd(), libc::SOMAXCONN) })?;
    Ok(fd)
}

/// Accepte un client sur un socket d'écoute.
pub fn accept(listener: &OwnedFd) -> io::Result<OwnedFd> {
    // SAFETY : on ne demande pas l'adresse du client (pointeurs nuls autorisés).
    let fd = cvt(unsafe {
        libc::accept4(
            listener.as_raw_fd(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            libc::SOCK_CLOEXEC,
        )
    })?;
    Ok(owned(fd))
}

/// Un seul `recv` dans `buf`. Renvoie le nombre d'octets lus ; 0 = le client a fermé.
pub fn recv(fd: &OwnedFd, buf: &mut [u8]) -> io::Result<usize> {
    // SAFETY : `buf` est valide en écriture sur `buf.len()` octets.
    cvt_size(unsafe { libc::recv(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0) })
}

/// Un seul `send` de `buf`. Renvoie le nombre d'octets réellement envoyés.
/// `MSG_NOSIGNAL` : un client déconnecté renvoie EPIPE au lieu de tuer le processus.
pub fn send(fd: &OwnedFd, buf: &[u8]) -> io::Result<usize> {
    // SAFETY : `buf` est valide en lecture sur `buf.len()` octets.
    cvt_size(unsafe {
        libc::send(
            fd.as_raw_fd(),
            buf.as_ptr().cast(),
            buf.len(),
            libc::MSG_NOSIGNAL,
        )
    })
}
