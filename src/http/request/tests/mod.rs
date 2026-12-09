mod uri;

use super::*;

fn parse(raw: &str) -> Result<(Request, BodyKind), Status> {
    parse_head(raw.as_bytes())
}

#[test]
fn simple_get() {
    let (req, body) = parse("GET /a/b.html?x=1&y=2 HTTP/1.1\r\nHost: ex\r\nX-Test:  v \t").unwrap();
    assert_eq!(req.method, Method::Get);
    assert_eq!(req.path, "/a/b.html");
    assert_eq!(req.query, "x=1&y=2");
    assert_eq!(req.header("host"), Some("ex"));
    assert_eq!(req.header("x-test"), Some("v"));
    assert_eq!(body, BodyKind::Length(0));
    assert!(req.keep_alive());
}

#[test]
fn request_line_errors() {
    assert_eq!(
        parse("GET / HTTP/1.1 x\r\nHost: a").unwrap_err(),
        Status::BAD_REQUEST
    );
    assert_eq!(
        parse("GET  / HTTP/1.1\r\nHost: a").unwrap_err(),
        Status::BAD_REQUEST
    );
    assert_eq!(
        parse("GET / HTTP/2.0\r\nHost: a").unwrap_err(),
        Status::VERSION_NOT_SUPPORTED
    );
    assert_eq!(
        parse("GET / FOO/1.1\r\nHost: a").unwrap_err(),
        Status::BAD_REQUEST
    );
    assert_eq!(
        parse("BREW / HTTP/1.1\r\nHost: a").unwrap_err(),
        Status::NOT_IMPLEMENTED
    );
    assert_eq!(
        parse("GET relative HTTP/1.1\r\nHost: a").unwrap_err(),
        Status::BAD_REQUEST
    );
}

#[test]
fn host_rules() {
    assert_eq!(parse("GET / HTTP/1.1").unwrap_err(), Status::BAD_REQUEST);
    assert!(parse("GET / HTTP/1.0").is_ok());
    assert_eq!(
        parse("GET / HTTP/1.1\r\nHost: a\r\nHost: b").unwrap_err(),
        Status::BAD_REQUEST
    );
}

#[test]
fn header_errors() {
    assert_eq!(
        parse("GET / HTTP/1.1\r\nHost: a\r\nsans-deux-points").unwrap_err(),
        Status::BAD_REQUEST
    );
    assert_eq!(
        parse("GET / HTTP/1.1\r\nHost : a").unwrap_err(),
        Status::BAD_REQUEST
    );
    assert_eq!(
        parse("GET / HTTP/1.1\r\nHost: a\r\n replié").unwrap_err(),
        Status::BAD_REQUEST
    );
}

#[test]
fn keep_alive_rules() {
    let (req, _) = parse("GET / HTTP/1.1\r\nHost: a\r\nConnection: Close").unwrap();
    assert!(!req.keep_alive());
    let (req, _) = parse("GET / HTTP/1.0").unwrap();
    assert!(!req.keep_alive());
    let (req, _) = parse("GET / HTTP/1.0\r\nConnection: keep-alive").unwrap();
    assert!(req.keep_alive());
}
