//! CGI : choix du script, variables d'environnement, lancement fork/execve.
//!
//! Tout ce qui alloue (chemins, `CString`, tableaux `argv`/`envp`) est préparé
//! **avant** le `fork` : l'enfant ne fait ensuite que des appels
//! async-signal-safe (`dup2`, `chdir`, `signal`, `execve`, `_exit`).

pub mod output;
pub mod process;

use std::ffi::{CString, c_char};
use std::fs;
use std::io;
use std::net::SocketAddrV4;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

pub use process::CgiProcess;

use crate::config::{Route, ServerConfig};
use crate::http::request::{Request, Version};
use crate::http::response::SERVER_NAME;
use crate::http::status::Status;
use crate::net::{cvt, owned};

/// Adresses de la connexion, pour `SERVER_PORT`, `REMOTE_ADDR`…
#[derive(Debug, Clone, Copy)]
pub struct Client {
    /// Adresse du listener qui a accepté le client.
    pub local: SocketAddrV4,
    pub peer: SocketAddrV4,
}

/// Tout ce qu'il faut pour lancer un script, prêt pour `execve`.
#[derive(Debug)]
pub struct Job {
    interpreter: CString,
    script: CString,
    /// Dossier du script : l'enfant y fait `chdir`.
    dir: CString,
    env: Vec<CString>,
    /// Corps de la requête (déjà décodé s'il était chunked), écrit sur le stdin du script.
    pub input: Vec<u8>,
    /// Pour le journal.
    pub name: String,
}

/// Script trouvé dans l'URL.
struct Script {
    /// Chemin canonique du fichier.
    path: PathBuf,
    interpreter: PathBuf,
    /// Partie de l'URL qui désigne le script (`/cgi-bin/env.py`).
    script_name: String,
    /// Ce qui suit le script dans l'URL (`/a/b` pour `/cgi-bin/env.py/a/b`).
    path_info: String,
}

/// `None` : la requête ne vise pas un script CGI de la route (servie normalement).
/// `Some(Err)` : c'est un script, mais il ne peut pas être lancé.
pub fn prepare(
    request: &Request,
    route: &Route,
    rel_path: &str,
    server: &ServerConfig,
    client: Client,
) -> Option<Result<Job, Status>> {
    let root = route.root.as_ref()?;
    if route.cgi.is_empty() {
        return None;
    }
    let script = find_script(route, root, rel_path)?;
    Some(build(request, root, script, server, client))
}

/// Parcourt les segments de `rel_path` : le premier qui est un fichier dont
/// l'extension est déclarée par `cgi` est le script, la suite est `PATH_INFO`.
fn find_script(route: &Route, root: &Path, rel_path: &str) -> Option<Script> {
    let mut fs_path = root.to_path_buf();
    let mut consumed = 0;
    for segment in rel_path.split('/') {
        // `rel_path` est normalisé : pas de `.`, `..` ni `//` ; seul le premier segment est vide.
        consumed += segment.len() + 1;
        if segment.is_empty() {
            continue;
        }
        fs_path.push(segment);
        let meta = fs::metadata(&fs_path).ok()?;
        if meta.is_dir() {
            continue;
        }
        let interpreter = segment
            .rfind('.')
            .and_then(|dot| segment.get(dot..))
            .and_then(|ext| route.cgi.get(ext))?;
        // `consumed` compte un `/` de trop pour le premier segment vide.
        let end = (consumed - 1).min(rel_path.len());
        let (script_part, path_info) = rel_path.split_at_checked(end)?;
        let prefix = if route.prefix == "/" {
            ""
        } else {
            &route.prefix
        };
        return Some(Script {
            path: fs_path,
            interpreter: interpreter.clone(),
            script_name: format!("{prefix}{script_part}"),
            path_info: path_info.to_string(),
        });
    }
    None
}

fn build(
    request: &Request,
    root: &Path,
    script: Script,
    server: &ServerConfig,
    client: Client,
) -> Result<Job, Status> {
    // Un lien symbolique ne doit pas faire exécuter un fichier hors de la racine.
    let (Ok(root), Ok(path)) = (fs::canonicalize(root), fs::canonicalize(&script.path)) else {
        return Err(Status::NOT_FOUND);
    };
    if !path.starts_with(&root) {
        return Err(Status::FORBIDDEN);
    }
    let interpreter = fs::canonicalize(&script.interpreter).map_err(|e| {
        eprintln!("cgi : interpréteur {} : {e}", script.interpreter.display());
        Status::INTERNAL_SERVER_ERROR
    })?;
    let dir = path.parent().unwrap_or(&root).to_path_buf();

    let env = environment(request, &root, &path, &script, server, client);
    let env = env
        .into_iter()
        .map(|(k, v)| CString::new(format!("{k}={v}")))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| Status::BAD_REQUEST)?;

    let c_path = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(|_| Status::NOT_FOUND);
    Ok(Job {
        interpreter: c_path(&interpreter)?,
        script: c_path(&path)?,
        dir: c_path(&dir)?,
        env,
        input: Vec::new(),
        name: script.script_name,
    })
}

/// Variables CGI/1.1 (RFC 3875 §4.1) + un `HTTP_*` par en-tête reçu.
fn environment(
    request: &Request,
    root: &Path,
    path: &Path,
    script: &Script,
    server: &ServerConfig,
    client: Client,
) -> Vec<(String, String)> {
    let protocol = match request.version {
        Version::Http10 => "HTTP/1.0",
        Version::Http11 => "HTTP/1.1",
    };
    let server_name = request
        .header("host")
        .map(|h| h.split(':').next().unwrap_or_default().to_string())
        .filter(|h| !h.is_empty())
        .or_else(|| server.server_names.first().cloned())
        .unwrap_or_else(|| client.local.ip().to_string());

    let mut env: Vec<(String, String)> = vec![
        ("GATEWAY_INTERFACE".into(), "CGI/1.1".into()),
        ("SERVER_SOFTWARE".into(), SERVER_NAME.into()),
        ("SERVER_PROTOCOL".into(), protocol.into()),
        ("SERVER_NAME".into(), server_name),
        ("SERVER_PORT".into(), client.local.port().to_string()),
        ("REMOTE_ADDR".into(), client.peer.ip().to_string()),
        ("REMOTE_PORT".into(), client.peer.port().to_string()),
        ("REQUEST_METHOD".into(), request.method.as_str().into()),
        ("REQUEST_URI".into(), request.target.clone()),
        ("QUERY_STRING".into(), request.query.clone()),
        ("SCRIPT_NAME".into(), script.script_name.clone()),
        ("SCRIPT_FILENAME".into(), path.display().to_string()),
        ("PATH_INFO".into(), script.path_info.clone()),
        ("DOCUMENT_ROOT".into(), root.display().to_string()),
        // php-cgi refuse de s'exécuter sans cette variable.
        ("REDIRECT_STATUS".into(), "200".into()),
        ("PATH".into(), "/usr/local/bin:/usr/bin:/bin".into()),
    ];
    if !script.path_info.is_empty() {
        let translated = root.join(script.path_info.trim_start_matches('/'));
        env.push(("PATH_TRANSLATED".into(), translated.display().to_string()));
    }
    if !request.body.is_empty() {
        env.push(("CONTENT_LENGTH".into(), request.body.len().to_string()));
    }
    if let Some(content_type) = request.header("content-type") {
        env.push(("CONTENT_TYPE".into(), content_type.into()));
    }

    for (name, value) in &request.headers {
        if name == "content-type" || name == "content-length" {
            continue;
        }
        let key = format!("HTTP_{}", name.to_ascii_uppercase().replace('-', "_"));
        // En-tête répété : valeurs jointes (`; ` pour Cookie, `, ` sinon).
        if let Some((_, existing)) = env.iter_mut().find(|(k, _)| *k == key) {
            existing.push_str(if name == "cookie" { "; " } else { ", " });
            existing.push_str(value);
        } else {
            env.push((key, value.clone()));
        }
    }
    env
}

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

/// Code de l'enfant entre `fork` et `execve`. Ne revient jamais.
///
/// # Safety
/// À n'appeler que dans l'enfant juste après `fork`, avec des pointeurs valides
/// et des tableaux terminés par NULL.
unsafe fn exec_child(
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::parser;

    #[test]
    fn script_and_path_info() {
        let dir = std::env::temp_dir().join(format!("localhost-cgi-{}", std::process::id()));
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("sub/a.py"), "").unwrap();
        fs::write(dir.join("b.txt"), "").unwrap();
        let conf = format!(
            "server {{ ports 9000; route /cgi {{ root {}; cgi .py /usr/bin/python3 }} }}",
            dir.display()
        );
        let servers = parser::parse(&conf).unwrap().servers;
        let route = &servers[0].routes[0];
        let root = route.root.clone().unwrap();

        let s = find_script(route, &root, "/sub/a.py/x/y").unwrap();
        assert_eq!(s.script_name, "/cgi/sub/a.py");
        assert_eq!(s.path_info, "/x/y");
        let s = find_script(route, &root, "/sub/a.py").unwrap();
        assert_eq!(s.path_info, "");
        assert!(find_script(route, &root, "/b.txt").is_none());
        assert!(find_script(route, &root, "/absent.py").is_none());
        assert!(find_script(route, &root, "/sub/").is_none());
        fs::remove_dir_all(&dir).unwrap();
    }
}
