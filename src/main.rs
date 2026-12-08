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

const DEFAULT_CONFIG: &str = "config/default.conf";

fn main() {
    let config_path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| DEFAULT_CONFIG.to_string());
    println!("localhost : configuration {config_path}");
}
