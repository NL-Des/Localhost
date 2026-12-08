// Temporaire : le squelette n'utilise pas encore ses modules. À retirer à l'étape 2.
#![allow(dead_code)]

mod cgi;
mod config;
mod error;
mod handlers;
mod http;
mod net;
mod server;
mod session;

use std::io;
use std::net::Ipv4Addr;
use std::os::fd::OwnedFd;

use net::socket;

const DEFAULT_CONFIG: &str = "config/default.conf";

// Étape 1 : adresse fixe, la configuration sera lue à l'étape 4.
const HOST: Ipv4Addr = Ipv4Addr::LOCALHOST;
const PORT: u16 = 8080;

fn main() {
    let config_path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| DEFAULT_CONFIG.to_string());
    println!("localhost : configuration {config_path} (pas encore lue)");

    if let Err(e) = run_hello() {
        eprintln!("localhost : {e}");
        std::process::exit(1);
    }
}

/// Étape 1 : serveur bloquant, un client à la fois. Remplacé par la boucle epoll à l'étape 2.
fn run_hello() -> io::Result<()> {
    let listener = socket::listen_tcp(HOST, PORT)?;
    println!("En écoute sur http://{HOST}:{PORT}/");

    loop {
        let client = match socket::accept(&listener) {
            Ok(fd) => fd,
            Err(e) => {
                eprintln!("accept : {e}");
                continue;
            }
        };
        // Une erreur sur un client ne doit jamais arrêter le serveur.
        if let Err(e) = handle_client(&client) {
            eprintln!("client : {e}");
        }
        // `client` sort de portée ici : le descripteur est fermé (close).
    }
}

/// Lit la requête jusqu'à la fin des en-têtes, puis envoie « Hello ».
fn handle_client(client: &OwnedFd) -> io::Result<()> {
    let mut request = Vec::new();
    let mut buf = [0u8; 4096];

    // Bloquant et en boucle : toléré à l'étape 1 seulement.
    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = socket::recv(client, &mut buf)?;
        if n == 0 {
            return Ok(()); // le client a fermé avant la fin des en-têtes
        }
        request.extend_from_slice(buf.get(..n).unwrap_or_default());
        if request.len() > 8192 {
            return Ok(()); // en-têtes trop longs : on abandonne
        }
    }

    let request_line = request
        .split(|&b| b == b'\r')
        .next()
        .map(String::from_utf8_lossy)
        .unwrap_or_default();
    println!("{request_line}");

    let body = "Hello\n";
    let response = format!(
        "HTTP/1.1 200 OK\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\
         \r\n\
         {body}",
        body.len()
    );
    send_all(client, response.as_bytes())
}

/// `send` peut n'envoyer qu'une partie : on recommence avec le reste.
fn send_all(client: &OwnedFd, mut data: &[u8]) -> io::Result<()> {
    while !data.is_empty() {
        let n = socket::send(client, data)?;
        data = data.get(n..).unwrap_or_default();
    }
    Ok(())
}
