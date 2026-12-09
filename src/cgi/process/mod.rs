//! État d'un CGI en cours : pid, pipes, tampons, chronomètre.
//!
//! `CgiProcess` ne connaît pas epoll : il fait **une** lecture ou écriture
//! quand la boucle le lui demande et dit quand un pipe est terminé. C'est la
//! boucle qui retire le pipe d'epoll puis appelle `close_stdin`/`close_stdout`.

mod io;
mod wait;

use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::time::{Duration, Instant};

pub use wait::{Exit, wait_blocking, wait_nohang};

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

    pub fn take_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.output)
    }
}
