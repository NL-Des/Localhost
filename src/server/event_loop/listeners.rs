use std::net::SocketAddrV4;
use std::os::fd::OwnedFd;
use std::rc::Rc;

use crate::config::ServerConfig;

/// Un socket d'écoute par couple `host:port`, et les serveurs qui y sont
/// rattachés (virtual hosts, choisis ensuite par l'en-tête `Host`).
pub struct Listener {
    pub fd: OwnedFd,
    pub addr: SocketAddrV4,
    pub servers: Rc<Vec<Rc<ServerConfig>>>,
}

/// Regroupe les serveurs par `host:port`, dans l'ordre de déclaration : pour
/// chaque adresse, le premier serveur est celui par défaut.
pub fn group_by_address(servers: Vec<ServerConfig>) -> Vec<(SocketAddrV4, Vec<Rc<ServerConfig>>)> {
    let mut groups: Vec<(SocketAddrV4, Vec<Rc<ServerConfig>>)> = Vec::new();
    for server in servers.into_iter().map(Rc::new) {
        for &port in &server.ports {
            let addr = SocketAddrV4::new(server.host, port);
            match groups.iter_mut().find(|(a, _)| *a == addr) {
                Some((_, group)) => group.push(Rc::clone(&server)),
                None => groups.push((addr, vec![Rc::clone(&server)])),
            }
        }
    }
    groups
}

/// `server #1 [a.local], server #2` : pour le message de démarrage.
pub fn describe(servers: &[Rc<ServerConfig>]) -> String {
    let parts: Vec<String> = servers
        .iter()
        .map(|s| {
            if s.server_names.is_empty() {
                format!("server #{}", s.number)
            } else {
                format!("server #{} {}", s.number, s.server_names.join(" "))
            }
        })
        .collect();
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::{describe, group_by_address};
    use crate::config::parser::parse;

    #[test]
    fn groups_by_address_in_declaration_order() {
        let text = "server { ports 8080 8081\n server_name a.local\n route / { root ./www } }\n\
                    server { ports 8080\n route / { root ./www } }\n";
        let servers = parse(text).unwrap().servers;
        let groups = group_by_address(servers);
        let ports: Vec<u16> = groups.iter().map(|(addr, _)| addr.port()).collect();
        assert_eq!(ports, vec![8080, 8081]);
        assert_eq!(describe(&groups[0].1), "server #1 a.local, server #2");
        assert_eq!(describe(&groups[1].1), "server #1 a.local");
    }
}
