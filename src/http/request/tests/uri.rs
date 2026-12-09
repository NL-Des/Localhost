use super::*;

#[test]
fn body_rules() {
    let (_, body) = parse("POST / HTTP/1.1\r\nHost: a\r\ncontent-LENGTH: 12").unwrap();
    assert_eq!(body, BodyKind::Length(12));
    let (_, body) = parse("POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked").unwrap();
    assert_eq!(body, BodyKind::Chunked);
    assert_eq!(
        parse("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 3\r\nTransfer-Encoding: chunked")
            .unwrap_err(),
        Status::BAD_REQUEST
    );
    assert_eq!(
        parse("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: -1").unwrap_err(),
        Status::BAD_REQUEST
    );
    assert_eq!(
        parse("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: abc").unwrap_err(),
        Status::BAD_REQUEST
    );
    assert_eq!(
        parse("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 1\r\nContent-Length: 2").unwrap_err(),
        Status::BAD_REQUEST
    );
    assert_eq!(
        parse("POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: gzip").unwrap_err(),
        Status::NOT_IMPLEMENTED
    );
}

#[test]
fn decoding_and_normalization() {
    let (req, _) = parse("GET /a%20b/./c//d/../e HTTP/1.1\r\nHost: a").unwrap();
    assert_eq!(req.path, "/a b/c/e");
    assert_eq!(req.raw_path, "/a%20b/./c//d/../e");
    assert_eq!(
        parse("GET /../etc/passwd HTTP/1.1\r\nHost: a").unwrap_err(),
        Status::FORBIDDEN
    );
    assert_eq!(
        parse("GET /%2e%2e/etc/passwd HTTP/1.1\r\nHost: a").unwrap_err(),
        Status::FORBIDDEN
    );
    assert_eq!(
        parse("GET /a/%2E%2E/%2e%2e/x HTTP/1.1\r\nHost: a").unwrap_err(),
        Status::FORBIDDEN
    );
    assert_eq!(
        parse("GET /%zz HTTP/1.1\r\nHost: a").unwrap_err(),
        Status::BAD_REQUEST
    );
    assert_eq!(
        parse("GET /%00 HTTP/1.1\r\nHost: a").unwrap_err(),
        Status::BAD_REQUEST
    );
    let (req, _) = parse("GET http://ex.com/x?q HTTP/1.1\r\nHost: ex.com").unwrap();
    assert_eq!((req.path.as_str(), req.query.as_str()), ("/x", "q"));
}

#[test]
fn normalize_keeps_trailing_slash() {
    assert_eq!(normalize("/").unwrap(), "/");
    assert_eq!(normalize("").unwrap(), "/");
    assert_eq!(normalize("/a/").unwrap(), "/a/");
    assert_eq!(normalize("/a/b/..").unwrap(), "/a/");
    assert_eq!(normalize("/a/..").unwrap(), "/");
    assert_eq!(normalize("/a").unwrap(), "/a");
    assert_eq!(normalize("/..").unwrap_err(), Status::FORBIDDEN);
}
