//! Choix du serveur (virtual host) et de la route.

use std::rc::Rc;

use crate::config::{Route, ServerConfig};

/// Serveur dont un `server_name` correspond à `Host` (sans le port), sinon le premier.
pub fn select_server<'a>(
    servers: &'a [Rc<ServerConfig>],
    host: Option<&str>,
) -> Option<&'a ServerConfig> {
    let by_name = host.map(host_name).and_then(|name| {
        servers
            .iter()
            .find(|s| s.server_names.iter().any(|n| n.eq_ignore_ascii_case(name)))
    });
    by_name.or_else(|| servers.first()).map(|s| &**s)
}

/// `exemple.com:8080` → `exemple.com` ; `[::1]:8080` → `::1`.
pub(super) fn host_name(host: &str) -> &str {
    match host.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    }
}

/// Route au plus long préfixe qui correspond sur une frontière de segment.
pub fn select_route<'a>(server: &'a ServerConfig, path: &str) -> Option<&'a Route> {
    server
        .routes
        .iter()
        .filter(|r| matches_prefix(&r.prefix, path))
        .max_by_key(|r| r.prefix.len())
}

/// `/up` correspond à `/up` et `/up/x`, mais pas à `/upload`.
pub(super) fn matches_prefix(prefix: &str, path: &str) -> bool {
    if prefix == "/" {
        return true;
    }
    path.strip_prefix(prefix)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Partie du chemin après le préfixe de route : `/test/page.html` avec la route
/// `/test` → `/page.html`, à joindre au `root` de la route.
pub(super) fn relative_path<'p>(prefix: &str, path: &'p str) -> &'p str {
    if prefix == "/" {
        path
    } else {
        path.get(prefix.len()..).unwrap_or_default()
    }
}
