mod cgi;
mod config;
mod error;
mod handlers;
mod http;
mod net;
mod server;
mod session;

use error::Error;
use server::event_loop::EventLoop;

const DEFAULT_CONFIG: &str = "config/default.conf";

fn main() {
    let config_path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| DEFAULT_CONFIG.to_string());

    if let Err(e) = run(&config_path) {
        eprintln!("localhost : {e}");
        std::process::exit(1);
    }
}

fn run(config_path: &str) -> Result<(), Error> {
    let servers = config::load(config_path)?;
    println!(
        "localhost : {config_path} chargé, {} serveur(s) valide(s)",
        servers.len()
    );
    net::ignore_sigpipe()?;
    net::handle_shutdown_signals()?;
    let mut server = EventLoop::new(servers)?;
    server.run()?;
    Ok(())
}
