//! Fin du script : `waitpid`, `kill`.

use std::io;

use super::CgiProcess;
use crate::log;
use crate::net::cvt;

/// Fin d'un script, d'après `waitpid`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Code(i32),
    Signal(i32),
}

impl Exit {
    pub fn success(self) -> bool {
        self == Exit::Code(0)
    }
}

impl std::fmt::Display for Exit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Exit::Code(c) => write!(f, "code de sortie {c}"),
            Exit::Signal(s) => write!(f, "tué par le signal {s}"),
        }
    }
}

impl CgiProcess {
    /// `waitpid(WNOHANG)` : récupère le statut si le script est terminé (pas de zombie).
    pub fn try_wait(&mut self) -> Option<Exit> {
        if self.exit.is_none() {
            self.exit = wait_nohang(self.pid);
        }
        self.exit
    }

    /// Sortie complète : stdout fermé (EOF) et processus récupéré.
    pub fn finished(&mut self) -> Option<Exit> {
        if self.stdout.is_some() {
            return None;
        }
        self.try_wait()
    }

    /// Tue le script (SIGKILL) et ferme ses pipes. Renvoie le pid s'il reste
    /// à récupérer avec `waitpid` (la boucle le fera aux tours suivants).
    pub fn kill(mut self) -> Option<libc::pid_t> {
        self.stdin = None;
        self.stdout = None;
        if self.try_wait().is_some() {
            return None;
        }
        // SAFETY : appel sans pointeur ; `pid` est notre enfant, pas encore récupéré.
        if let Err(e) = cvt(unsafe { libc::kill(self.pid, libc::SIGKILL) }) {
            log::error!("cgi : kill {} : {e}", self.pid);
        }
        match wait_nohang(self.pid) {
            Some(_) => None,
            None => Some(self.pid),
        }
    }
}

/// `waitpid` bloquant, pour l'arrêt du serveur : le script vient de recevoir
/// SIGKILL, l'attente est donc très courte.
pub fn wait_blocking(pid: libc::pid_t) {
    let mut status: libc::c_int = 0;
    loop {
        // SAFETY : `status` est un c_int valide en écriture.
        let ret = unsafe { libc::waitpid(pid, &raw mut status, 0) };
        if ret != -1 || io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return;
        }
    }
}

/// `waitpid(pid, WNOHANG)` : `Some` si l'enfant est terminé (ou n'existe plus).
pub fn wait_nohang(pid: libc::pid_t) -> Option<Exit> {
    let mut status: libc::c_int = 0;
    // SAFETY : `status` est un c_int valide en écriture.
    let ret = unsafe { libc::waitpid(pid, &raw mut status, libc::WNOHANG) };
    match ret {
        0 => None,
        // ECHILD : déjà récupéré ; on ne doit plus l'attendre.
        -1 => match io::Error::last_os_error().raw_os_error() {
            Some(libc::EINTR) => None,
            _ => Some(Exit::Code(-1)),
        },
        _ if libc::WIFEXITED(status) => Some(Exit::Code(libc::WEXITSTATUS(status))),
        _ if libc::WIFSIGNALED(status) => Some(Exit::Signal(libc::WTERMSIG(status))),
        _ => None,
    }
}
