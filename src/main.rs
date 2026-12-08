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

use server::event_loop::EventLoop;

const DEFAULT_CONFIG: &str = "config/default.conf";

// Étape 2 : adresses fixes, la configuration sera lue à l'étape 4.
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
    let mut server = EventLoop::new(&addrs)?;
    server.run()
}
