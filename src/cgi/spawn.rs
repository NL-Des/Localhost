//! Lancement du script : pipes, `fork`, `execve`.

use std::ffi::c_char;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};

use super::child::exec_child;
use super::{CgiProcess, Job};
use crate::net::{cvt, owned};

/// `fork` + `execve(interpréteur, [interpréteur, script], env)`, stdin et
/// stdout du script reliés à deux pipes dont le côté serveur est non bloquant.
pub fn spawn(job: Job) -> io::Result<CgiProcess> {
    // Côté script : bloquant (un script lit/écrit normalement).
    // Côté serveur : non bloquant, surveillé par epoll.
    let (stdin_child, stdin_parent) = pipe()?;
    let (stdout_parent, stdout_child) = pipe()?;
    set_nonblocking(&stdin_parent)?;
    set_nonblocking(&stdout_parent)?;

    // Tableaux C terminés par NULL, construits avant le fork.
    let argv: [*const c_char; 3] = [
        job.interpreter.as_ptr(),
        job.script.as_ptr(),
        std::ptr::null(),
    ];
    let envp: Vec<*const c_char> = job
        .env
        .iter()
        .map(|v| v.as_ptr())
        .chain(std::iter::once(std::ptr::null()))
        .collect();

    // SAFETY : le serveur n'a qu'un thread ; l'enfant n'appelle que des
    // fonctions async-signal-safe sur des données déjà préparées.
    let pid = cvt(unsafe { libc::fork() })?;
    if pid == 0 {
        // SAFETY : tous les pointeurs restent valides (copie mémoire du parent).
        unsafe {
            exec_child(
                stdin_child.as_raw_fd(),
                stdout_child.as_raw_fd(),
                job.dir.as_ptr(),
                &argv,
                &envp,
            )
        }
    }

    // Parent : les extrémités du script sont fermées ici (Drop), sinon le
    // script ne verrait jamais EOF sur stdin, ni nous sur stdout.
    drop(stdin_child);
    drop(stdout_child);
    Ok(CgiProcess::new(
        pid,
        stdin_parent,
        stdout_parent,
        job.input,
        job.name,
    ))
}

/// `(lecture, écriture)`, tous deux CLOEXEC.
fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds: [libc::c_int; 2] = [-1, -1];
    // SAFETY : `fds` est un tableau de deux c_int valide en écriture.
    cvt(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) })?;
    let [read, write] = fds;
    Ok((owned(read), owned(write)))
}

fn set_nonblocking(fd: &OwnedFd) -> io::Result<()> {
    // SAFETY : appels sans pointeur sur un descripteur valide.
    let flags = cvt(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) })?;
    cvt(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) })?;
    Ok(())
}
