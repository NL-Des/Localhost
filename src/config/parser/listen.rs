//! Adresses d'écoute et étape 3 : conflits entre serveurs.

use std::net::Ipv4Addr;

use super::args::{at_least_one, one};
use super::{Diagnostic, diag};
use crate::config::ServerConfig;

/// `127.0.0.1`, `0.0.0.0` ou `localhost`.
pub(super) fn parse_host(line: usize, args: &[String]) -> Result<Ipv4Addr, Diagnostic> {
    let host = one(line, "host", args)?;
    if host == "localhost" {
        return Ok(Ipv4Addr::LOCALHOST);
    }
    host.parse().map_err(|_| {
        diag(
            line,
            format!("host invalide '{host}' (adresse IPv4 attendue)"),
        )
    })
}

pub(super) fn parse_ports(line: usize, args: &[String]) -> Result<Vec<u16>, Diagnostic> {
    let mut ports = Vec::new();
    for arg in at_least_one(line, "ports", args)? {
        let port = arg
            .parse::<u16>()
            .ok()
            .filter(|&p| p != 0)
            .ok_or_else(|| diag(line, format!("port invalide '{arg}' (1 à 65535)")))?;
        if ports.contains(&port) {
            return Err(diag(
                line,
                format!("port {port} répété dans le même server"),
            ));
        }
        ports.push(port);
    }
    Ok(ports)
}

/// Garde les serveurs dans l'ordre, en écartant ceux qui entrent en conflit
/// avec un serveur déjà retenu sur le même `host:port`.
pub(super) fn remove_conflicts(
    servers: Vec<ServerConfig>,
    warnings: &mut Vec<Diagnostic>,
) -> Vec<ServerConfig> {
    let mut kept: Vec<ServerConfig> = Vec::new();
    for server in servers {
        match kept.iter().find_map(|k| conflict(k, &server)) {
            Some(reason) => warnings.push(diag(
                server.line,
                format!("server #{} ignoré : {reason}", server.number),
            )),
            None => kept.push(server),
        }
    }
    kept
}

/// Pourquoi `new` ne peut pas cohabiter avec `old` (déclaré avant), s'il y a conflit.
pub(super) fn conflict(old: &ServerConfig, new: &ServerConfig) -> Option<String> {
    if old.host != new.host {
        return None;
    }
    let port = new.ports.iter().find(|p| old.ports.contains(p))?;
    let names = if old.server_names.is_empty() && new.server_names.is_empty() {
        "tous deux sans server_name".to_string()
    } else {
        let shared = new
            .server_names
            .iter()
            .find(|n| old.server_names.iter().any(|o| o.eq_ignore_ascii_case(n)))?;
        format!("avec le même server_name '{shared}'")
    };
    Some(format!(
        "{}:{port} déjà utilisé par le server #{} (ligne {}), {names}",
        new.host, old.number, old.line
    ))
}
