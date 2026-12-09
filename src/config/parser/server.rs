//! Étape 2 : validation d'un bloc `server`.

use std::collections::HashMap;
use std::net::Ipv4Addr;

use super::args::{at_least_one, one, set_once, split};
use super::error_pages::add_error_pages;
use super::listen::{parse_host, parse_ports};
use super::route::route;
use super::tree::Node;
use super::values::parse_size;
use super::{Diagnostic, diag};
use crate::config::{DEFAULT_BODY_SIZE, Route, ServerConfig};

pub(super) fn server(
    number: usize,
    line: usize,
    children: Vec<Node>,
    warnings: &mut Vec<Diagnostic>,
) -> Result<ServerConfig, Diagnostic> {
    let mut host = None;
    let mut ports = None;
    let mut server_names = None;
    let mut error_pages = HashMap::new();
    let mut client_body_size = None;
    let mut routes: Vec<Route> = Vec::new();

    for node in children {
        match node {
            Node::Directive { line, words } => {
                let (name, args) = split(&words);
                match name {
                    "host" => set_once(&mut host, line, name, parse_host(line, args)?)?,
                    "ports" | "port" => set_once(&mut ports, line, name, parse_ports(line, args)?)?,
                    "server_name" => {
                        let names = at_least_one(line, name, args)?;
                        set_once(&mut server_names, line, name, names.to_vec())?;
                    }
                    "error_page" => add_error_pages(&mut error_pages, line, args, warnings)?,
                    "client_body_size" => {
                        let size = parse_size(line, one(line, name, args)?)?;
                        set_once(&mut client_body_size, line, name, size)?;
                    }
                    "route" => {
                        return Err(diag(line, "'route' attend un bloc : route /chemin { ... }"));
                    }
                    _ => return Err(diag(line, format!("directive inconnue '{name}'"))),
                }
            }
            Node::Block {
                line,
                words,
                children,
            } => {
                let (name, args) = split(&words);
                if name != "route" {
                    return Err(diag(line, format!("bloc inconnu '{name}'")));
                }
                let prefix = one(line, "route", args)?;
                let route = route(line, prefix, children, warnings)?;
                if routes.iter().any(|r| r.prefix == route.prefix) {
                    return Err(diag(line, format!("route '{}' en double", route.prefix)));
                }
                routes.push(route);
            }
        }
    }

    let Some(ports) = ports else {
        return Err(diag(line, "directive 'ports' manquante"));
    };
    if routes.is_empty() {
        return Err(diag(line, "aucune route"));
    }
    Ok(ServerConfig {
        number,
        line,
        host: host.unwrap_or(Ipv4Addr::LOCALHOST),
        ports,
        server_names: server_names.unwrap_or_default(),
        error_pages,
        client_body_size: client_body_size.unwrap_or(DEFAULT_BODY_SIZE),
        routes,
    })
}
