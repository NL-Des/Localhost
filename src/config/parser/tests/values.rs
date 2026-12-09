use super::*;
use crate::config::parser::values::{parse_prefix, parse_size};

#[test]
fn port_conflicts() {
    // Deux serveurs sans server_name sur le même host:port.
    let msg = skipped(&format!("{VALID}{VALID}"));
    assert!(msg.contains("server #2 ignoré"), "{msg}");
    assert!(msg.contains("127.0.0.1:9000"), "{msg}");

    // Même server_name.
    let a = "server { ports 9000 9001; server_name a.local; route / { root . } }\n";
    let b = "server { ports 9001; server_name A.LOCAL b.local; route / { root . } }\n";
    assert!(skipped(&format!("{a}{b}")).contains("même server_name"));

    // server_name différents : virtual hosts, autorisé.
    let c = "server { ports 9000; server_name c.local; route / { root . } }\n";
    let parsed = ok(&format!("{a}{c}{VALID}"));
    assert_eq!(parsed.servers.len(), 3);

    // Hôtes différents : pas de conflit.
    let d = "server { host 0.0.0.0; ports 9000; route / { root . } }\n";
    assert_eq!(ok(&format!("{VALID}{d}")).servers.len(), 2);
}

#[test]
fn sizes() {
    assert_eq!(parse_size(1, "512").unwrap(), 512);
    assert_eq!(parse_size(1, "2k").unwrap(), 2048);
    assert_eq!(parse_size(1, "1G").unwrap(), 1 << 30);
    assert!(parse_size(1, "M").is_err());
    assert!(parse_size(1, "-1").is_err());
}

#[test]
fn prefixes() {
    assert_eq!(parse_prefix(1, "/").unwrap(), "/");
    assert_eq!(parse_prefix(1, "//a//b/").unwrap(), "/a/b");
    assert!(parse_prefix(1, "/..").is_err());
}
