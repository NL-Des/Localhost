mod cgi;
mod config;
mod error;
mod handlers;
mod http;
mod log;
mod net;
mod server;
mod session;

use error::Error;
use server::event_loop::EventLoop;

// Fichier des configurations serveur par défaut.
const DEFAULT_CONFIG: &str = "config/default.conf";

fn main() {
    // Prise en compte des configurations depuis la ligne de commande.
    let config_path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| DEFAULT_CONFIG.to_string()); // Si la commande est vide, valeur par défaut.
    // Si il n'y a pas de lignes de commande, fermeture.
    if let Err(e) = run(&config_path) {
        eprintln!("localhost : {e}");
        std::process::exit(1);
    }
}

// Si commande de configuration valide, lancement du serveur.
fn run(config_path: &str) -> Result<(), Error> {
    let servers = config::load(config_path)?;
    println!(
        "localhost : {config_path} chargé, {} serveur(s) valide(s)",
        servers.len()
    );
    // ignore_sigpipe : avec cela, aulieu d'une erreur SIGPIPE, on reçoit une erreur EPIPE (Broken Pipe).
    // Car l'erreur SIGPIPE reçue lors d'une écriture sur un socket fermé, tue le processus par défaut.
    // EPIPE : Erreur lorsque l'on écrit dans un socket fermé. (Exemple : le client a quitté la page web avant la réponse du serveur).
    net::ignore_sigpipe()?;
    net::handle_shutdown_signals()?; // Gestion des signaux de fermeture. (Exemple : Ctrl+C)
    let mut server = EventLoop::new(servers)?;
    server.run()?;
    Ok(())
}
