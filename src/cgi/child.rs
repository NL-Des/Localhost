//! Code exécuté par l'enfant entre `fork` et `execve`.

use std::ffi::c_char;
use std::os::fd::RawFd;

/// Code de l'enfant entre `fork` et `execve`. Ne revient jamais.
///
/// # Safety
/// À n'appeler que dans l'enfant juste après `fork`, avec des pointeurs valides
/// et des tableaux terminés par NULL.
pub(super) unsafe fn exec_child(
    stdin: RawFd,
    stdout: RawFd,
    dir: *const c_char,
    argv: &[*const c_char],
    envp: &[*const c_char],
) -> ! {
    // SAFETY : appels async-signal-safe ; `dup2` crée 0 et 1 sans FD_CLOEXEC,
    // tous les autres descripteurs (pipes, sockets, epoll) sont CLOEXEC et
    // seront fermés par `execve`.
    unsafe {
        if libc::dup2(stdin, 0) == -1 || libc::dup2(stdout, 1) == -1 || libc::chdir(dir) == -1 {
            libc::_exit(127);
        }
        // Le serveur ignore SIGPIPE, et ce réglage survivrait à `execve`.
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
        if let Some(&path) = argv.first() {
            libc::execve(path, argv.as_ptr(), envp.as_ptr());
        }
        libc::_exit(127)
    }
}
