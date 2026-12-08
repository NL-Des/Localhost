//! `Epoll` : add/modify/delete/wait autour d'une instance epoll unique.
//!
//! Le noyau garde la liste des descripteurs surveillés (« interest list »,
//! modifiée par `epoll_ctl`). `epoll_wait` ne renvoie que ceux qui sont prêts.
//! On utilise le mode par défaut, *level-triggered* : tant qu'un fd est prêt,
//! il est signalé à chaque `wait`. On peut donc ne faire qu'une lecture ou une
//! écriture par réveil sans rien perdre.
//!
//! Le descripteur epoll est un `OwnedFd` : il est fermé automatiquement (Drop).

use std::io;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};

use super::{cvt, owned};

/// Intérêt « lecture » : données disponibles, ou fermeture côté client.
pub const READ: u32 = (libc::EPOLLIN | libc::EPOLLRDHUP) as u32;
/// Intérêt « écriture » : on peut envoyer sans bloquer.
pub const WRITE: u32 = libc::EPOLLOUT as u32;
/// Aucun intérêt : seuls EPOLLERR et EPOLLHUP (toujours surveillés) seront signalés.
pub const NONE: u32 = 0;

/// Un événement renvoyé par `wait`, sans types libc.
#[derive(Debug, Clone, Copy)]
pub struct Event {
    pub fd: RawFd,
    /// EPOLLIN ou EPOLLRDHUP : un `recv` ne bloquera pas (il peut renvoyer 0 = fermeture).
    pub readable: bool,
    /// EPOLLOUT.
    pub writable: bool,
    /// EPOLLERR ou EPOLLHUP : le socket est inutilisable.
    pub failed: bool,
}

pub struct Epoll {
    fd: OwnedFd,
    /// Tampon réutilisé à chaque `wait` (pas d'allocation dans la boucle).
    buf: Vec<libc::epoll_event>,
}

impl Epoll {
    /// Crée l'instance epoll ; `max_events` = nombre max d'événements par `wait`.
    pub fn new(max_events: usize) -> io::Result<Self> {
        // SAFETY : appel système sans pointeur.
        let fd = owned(cvt(unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) })?);
        let empty = libc::epoll_event { events: 0, u64: 0 };
        Ok(Self {
            fd,
            buf: vec![empty; max_events.max(1)],
        })
    }

    pub fn add(&self, fd: RawFd, interest: u32) -> io::Result<()> {
        self.ctl(libc::EPOLL_CTL_ADD, fd, interest)
    }

    pub fn modify(&self, fd: RawFd, interest: u32) -> io::Result<()> {
        self.ctl(libc::EPOLL_CTL_MOD, fd, interest)
    }

    pub fn delete(&self, fd: RawFd) -> io::Result<()> {
        self.ctl(libc::EPOLL_CTL_DEL, fd, 0)
    }

    fn ctl(&self, op: libc::c_int, fd: RawFd, interest: u32) -> io::Result<()> {
        // Le fd est rangé dans `u64` : `wait` nous le rendra tel quel.
        let mut event = libc::epoll_event {
            events: interest,
            u64: fd as u64,
        };
        // SAFETY : `event` est valide pendant l'appel (ignoré par le noyau pour DEL).
        cvt(unsafe { libc::epoll_ctl(self.fd.as_raw_fd(), op, fd, &raw mut event) })?;
        Ok(())
    }

    /// Attend au plus `timeout_ms` ms et remplit `out` avec les fd prêts.
    /// Une interruption par un signal (EINTR) n'est pas une erreur : `out` reste vide.
    pub fn wait(&mut self, out: &mut Vec<Event>, timeout_ms: i32) -> io::Result<()> {
        out.clear();
        let max = libc::c_int::try_from(self.buf.len()).unwrap_or(libc::c_int::MAX);
        // SAFETY : `buf` est valide en écriture sur `max` <= buf.len() éléments.
        let ret = unsafe {
            libc::epoll_wait(self.fd.as_raw_fd(), self.buf.as_mut_ptr(), max, timeout_ms)
        };
        let n = match cvt(ret) {
            Ok(n) => usize::try_from(n).unwrap_or(0),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => return Ok(()),
            Err(e) => return Err(e),
        };

        let in_flags = (libc::EPOLLIN | libc::EPOLLRDHUP) as u32;
        let fail_flags = (libc::EPOLLERR | libc::EPOLLHUP) as u32;
        for raw in self.buf.iter().take(n) {
            // `epoll_event` est `packed` : on copie les champs, sans prendre de référence.
            let flags = raw.events;
            let data = raw.u64;
            out.push(Event {
                fd: data as RawFd,
                readable: flags & in_flags != 0,
                writable: flags & WRITE != 0,
                failed: flags & fail_flags != 0,
            });
        }
        Ok(())
    }
}
