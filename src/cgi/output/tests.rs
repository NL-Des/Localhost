use super::*;

fn text(r: Response) -> String {
    String::from_utf8(r.serialize(true).0).unwrap()
}

#[test]
fn simple() {
    let r = to_response(b"Content-Type: text/plain\n\nbonjour").unwrap();
    let t = text(r);
    assert!(t.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(t.contains("Content-Length: 7\r\n"));
    assert!(t.contains("Content-Type: text/plain\r\n"));
    assert!(t.ends_with("\r\n\r\nbonjour"));
}

#[test]
fn status_and_extra_headers() {
    let out = b"Status: 404 Not Found\r\nContent-Type: text/html\r\nSet-Cookie: a=b\r\nContent-Length: 999\r\n\r\nx";
    let t = text(to_response(out).unwrap());
    assert!(t.starts_with("HTTP/1.1 404 Not Found\r\n"));
    assert!(t.contains("Set-Cookie: a=b\r\n"));
    assert!(t.contains("Content-Length: 1\r\n"));
    assert!(!t.contains("999"));
}

#[test]
fn location_only_redirects() {
    let t = text(to_response(b"Location: /ailleurs\n\n").unwrap());
    assert!(t.starts_with("HTTP/1.1 302 Found\r\n"));
    assert!(t.contains("Location: /ailleurs\r\n"));
}

#[test]
fn invalid() {
    assert!(to_response(b"").is_err());
    assert!(to_response(b"bonjour").is_err());
    assert!(to_response(b"X-A: b\n\ncorps").is_err());
    assert!(to_response(b"Status: abc\nContent-Type: text/plain\n\n").is_err());
    assert!(to_response(b"pas un en-tete\n\n").is_err());
}
