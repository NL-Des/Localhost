//! Wrappers sûrs autour de libc : socket/bind/listen/accept/recv/send, O_NONBLOCK.
//!
//! Chaque appel système `unsafe` est isolé dans une petite fonction qui renvoie
//! `io::Result`. Les descripteurs sont rendus sous forme d'`OwnedFd` : ils sont
//! fermés automatiquement (`close`) quand ils sortent de portée, ce qui évite
//! les fuites de descripteurs.

use std::io;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::os::fd::{AsRawFd, OwnedFd};

use super::{cvt, cvt_size, owned};

/// Crée un socket TCP d'écoute non bloquant sur `addr`
/// (socket + SO_REUSEADDR + bind + listen).
pub fn listen_tcp(addr: SocketAddrV4) -> io::Result<OwnedFd> {
    // SOCK_NONBLOCK : `accept` renverra EAGAIN au lieu de bloquer la boucle.
    // SAFETY : appel système sans pointeur.
    let fd = owned(cvt(unsafe {
        libc::socket(
            libc::AF_INET,
            libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            0,
        )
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
    let sockaddr = libc::sockaddr_in {
        sin_family: libc::AF_INET as libc::sa_family_t,
        sin_port: addr.port().to_be(),
        sin_addr: libc::in_addr {
            s_addr: u32::from(*addr.ip()).to_be(),
        },
        sin_zero: [0; 8],
    };
    // SAFETY : `sockaddr` est un sockaddr_in valide, sa taille est passée exactement.
    cvt(unsafe {
        libc::bind(
            fd.as_raw_fd(),
            (&raw const sockaddr).cast(),
            size_of::<libc::sockaddr_in>() as libc::socklen_t,
        )
    })?;

    // SAFETY : appel système sans pointeur.
    cvt(unsafe { libc::listen(fd.as_raw_fd(), libc::SOMAXCONN) })?;
    Ok(fd)
}

/// Accepte **un** client sur un socket d'écoute. Le socket client est créé
/// directement non bloquant (`accept4` + `SOCK_NONBLOCK`).
/// Renvoie aussi l'adresse du client (utile pour les logs et `REMOTE_ADDR` en CGI).
pub fn accept(listener: &OwnedFd) -> io::Result<(OwnedFd, SocketAddrV4)> {
    // SAFETY : sockaddr_in est une struct C pour laquelle « tout à zéro » est valide.
    let mut sockaddr: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    let mut len = size_of::<libc::sockaddr_in>() as libc::socklen_t;
    // SAFETY : `sockaddr` et `len` sont valides en écriture, `len` contient la taille du tampon.
    let fd = owned(cvt(unsafe {
        libc::accept4(
            listener.as_raw_fd(),
            (&raw mut sockaddr).cast(),
            &raw mut len,
            libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
        )
    })?);
    // TCP_NODELAY : une réponse fichier part en plusieurs `send` (en-têtes, puis
    // blocs). Avec l'algorithme de Nagle, le dernier petit segment attendrait
    // l'ACK retardé du client (~40 ms) et chaque requête keep-alive en pâtirait.
    // Échec sans conséquence grave : on garde la connexion.
    let one: libc::c_int = 1;
    // SAFETY : on passe un pointeur vers un c_int valide et sa taille exacte.
    let _ = cvt(unsafe {
        libc::setsockopt(
            fd.as_raw_fd(),
            libc::IPPROTO_TCP,
            libc::TCP_NODELAY,
            (&raw const one).cast(),
            size_of::<libc::c_int>() as libc::socklen_t,
        )
    });
    let peer = SocketAddrV4::new(
        Ipv4Addr::from(u32::from_be(sockaddr.sin_addr.s_addr)),
        u16::from_be(sockaddr.sin_port),
    );
    Ok((fd, peer))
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
