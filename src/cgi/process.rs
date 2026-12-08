//! État d'un CGI en cours : pid, pipes, tampons, chronomètre.
//!
//! `CgiProcess` ne connaît pas epoll : il fait **une** lecture ou écriture
//! quand la boucle le lui demande et dit quand un pipe est terminé. C'est la
//! boucle qui retire le pipe d'epoll puis appelle `close_stdin`/`close_stdout`.

use std::io;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::time::{Duration, Instant};

use crate::net::{cvt, cvt_size};

/// Taille lue par un `read` sur le stdout du script.
const READ_CHUNK: usize = 16 * 1024;
/// Au-delà, la sortie du script est refusée (protège la mémoire du serveur).
const MAX_OUTPUT: usize = 64 * 1024 * 1024;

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

pub struct CgiProcess {
    pid: libc::pid_t,
    /// Côté serveur du stdin du script ; `None` une fois le corps écrit (EOF pour le script).
    stdin: Option<OwnedFd>,
    /// Côté serveur du stdout du script ; `None` après EOF.
    stdout: Option<OwnedFd>,
    input: Vec<u8>,
    input_pos: usize,
    output: Vec<u8>,
    started: Instant,
    exit: Option<Exit>,
    /// URL du script, pour le journal.
    pub name: String,
}

impl CgiProcess {
    pub fn new(
        pid: libc::pid_t,
        stdin: OwnedFd,
        stdout: OwnedFd,
        input: Vec<u8>,
        name: String,
    ) -> Self {
        // Pas de corps : on ferme tout de suite, le script lit EOF.
        let stdin = (!input.is_empty()).then_some(stdin);
        Self {
            pid,
            stdin,
            stdout: Some(stdout),
            input,
            input_pos: 0,
            output: Vec::new(),
            started: Instant::now(),
            exit: None,
            name,
        }
    }

    pub fn stdin_fd(&self) -> Option<RawFd> {
        self.stdin.as_ref().map(AsRawFd::as_raw_fd)
    }

    pub fn stdout_fd(&self) -> Option<RawFd> {
        self.stdout.as_ref().map(AsRawFd::as_raw_fd)
    }

    pub fn elapsed(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.started)
    }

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

    pub fn take_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.output)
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
            eprintln!("cgi : kill {} : {e}", self.pid);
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
