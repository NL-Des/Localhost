use super::select::{host_name, matches_prefix};
use super::*;
use crate::config::parser;

fn servers(text: &str) -> Vec<Rc<ServerConfig>> {
    parser::parse(text)
        .unwrap()
        .servers
        .into_iter()
        .map(Rc::new)
        .collect()
}

#[test]
fn prefixes() {
    assert!(matches_prefix("/", "/anything"));
    assert!(matches_prefix("/up", "/up"));
    assert!(matches_prefix("/up", "/up/"));
    assert!(matches_prefix("/up", "/up/x"));
    assert!(!matches_prefix("/up", "/upload"));
    assert_eq!(relative_path("/test", "/test/page.html"), "/page.html");
    assert_eq!(relative_path("/test", "/test"), "");
    assert_eq!(relative_path("/", "/a"), "/a");
}

#[test]
fn longest_prefix_wins() {
    let s = servers(
        "server { ports 9000
            route / { root . }
            route /up { root . }
            route /upload { root . }
            route /upload/img { root . }
        }",
    );
    let route = |p| select_route(&s[0], p).map(|r| r.prefix.as_str());
    assert_eq!(route("/upload/img/a.png"), Some("/upload/img"));
    assert_eq!(route("/upload/imgs"), Some("/upload"));
    assert_eq!(route("/up/x"), Some("/up"));
    assert_eq!(route("/upx"), Some("/"));
}

#[test]
fn virtual_hosts() {
    let s = servers(
        "server { ports 9000; server_name a.local; route / { root . } }
         server { ports 9000; server_name b.local; route / { root . } }",
    );
    let pick = |h| select_server(&s, h).map(|s| s.number);
    assert_eq!(pick(Some("b.local")), Some(2));
    assert_eq!(pick(Some("B.LOCAL:9000")), Some(2));
    assert_eq!(pick(Some("inconnu")), Some(1));
    assert_eq!(pick(None), Some(1));
    assert_eq!(host_name("[::1]:80"), "::1");
}
