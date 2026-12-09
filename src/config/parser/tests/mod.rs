mod errors;
mod values;

use std::net::Ipv4Addr;
use std::path::PathBuf;

use super::*;
use crate::config::DEFAULT_BODY_SIZE;
use crate::http::request::Method;
use crate::http::status::Status;

fn ok(text: &str) -> Parsed {
    parse(text).unwrap()
}

fn fatal(text: &str) -> Diagnostic {
    parse(text).unwrap_err()
}

/// Message de l'unique bloc écarté.
fn skipped(text: &str) -> String {
    let parsed = ok(text);
    let skipped: Vec<_> = parsed
        .warnings
        .iter()
        .filter(|w| w.msg.contains("ignoré"))
        .collect();
    assert_eq!(skipped.len(), 1, "{:?}", parsed.warnings);
    skipped[0].msg.clone()
}

const VALID: &str = "server {\n ports 9000\n route / { root . }\n}\n";

#[test]
fn full_example() {
    let parsed = ok("server {
        host 127.0.0.1
        ports 8080 8081
        server_name monsite.local
        error_page 404 500 ./www/errors/404.html
        client_body_size 10M
        route / { root ./www; methods GET; index index.html; autoindex off }
        route /upload/ {
            root ./www/uploads
            methods GET POST DELETE
            client_body_size 1k
        }
        route /ancien { redirect 302 /nouveau }
        route /cgi-bin { root ./cgi-bin; cgi .py /usr/bin/python3 }
        route /session { session on }
    }");
    let [s] = parsed.servers.as_slice() else {
        panic!()
    };
    assert_eq!(s.ports, vec![8080, 8081]);
    assert_eq!(s.server_names, vec!["monsite.local"]);
    assert_eq!(s.client_body_size, 10 << 20);
    assert_eq!(s.error_pages.len(), 2);
    assert_eq!(s.routes.len(), 5);
    assert!(s.routes[4].session);
    let upload = &s.routes[1];
    assert_eq!(upload.prefix, "/upload");
    assert_eq!(
        upload.methods,
        vec![Method::Get, Method::Post, Method::Delete]
    );
    assert_eq!(upload.client_body_size, Some(1024));
    let redirect = s.routes[2].redirect.as_ref().unwrap();
    assert_eq!(
        (redirect.status, redirect.location.as_str()),
        (Status::FOUND, "/nouveau")
    );
    assert_eq!(
        s.routes[3].cgi.get(".py"),
        Some(&PathBuf::from("/usr/bin/python3"))
    );
}

#[test]
fn defaults() {
    let parsed = ok(VALID);
    let s = &parsed.servers[0];
    assert_eq!(s.host, Ipv4Addr::LOCALHOST);
    assert_eq!(s.client_body_size, DEFAULT_BODY_SIZE);
    assert!(s.server_names.is_empty());
    let r = &s.routes[0];
    assert_eq!(r.methods, vec![Method::Get]);
    assert!(!r.autoindex);
    assert!(!r.session);
    assert!(r.index.is_none());
}
