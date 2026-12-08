mod cgi;
mod config;
mod error;
mod handlers;
mod http;
mod net;
mod server;
mod session;

use std::io;
use std::net::{Ipv4Addr, SocketAddrV4};

use config::Route;
use http::request::Method;
use server::event_loop::EventLoop;

const DEFAULT_CONFIG: &str = "config/default.conf";

// Étapes 2-3 : adresses et route fixes, la configuration sera lue à l'étape 4.
const HOST: Ipv4Addr = Ipv4Addr::LOCALHOST;
const PORTS: [u16; 2] = [8080, 8081];

fn main() {
    let config_path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| DEFAULT_CONFIG.to_string());
    println!("localhost : configuration {config_path} (pas encore lue)");

    if let Err(e) = run() {
        eprintln!("localhost : {e}");
        std::process::exit(1);
    }
}

fn run() -> io::Result<()> {
    net::ignore_sigpipe()?;
    let addrs = PORTS.map(|port| SocketAddrV4::new(HOST, port));
    let mut server = EventLoop::new(&addrs, provisional_route())?;
    server.run()
}

/// Route servie en attendant le fichier de configuration (étape 4).
fn provisional_route() -> Route {
    Route {
        root: "./www".into(),
        methods: vec![Method::Get],
        index: Some("index.html".to_string()),
        autoindex: true,
    }
}
