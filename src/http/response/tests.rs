use super::*;
use std::time::{Duration, UNIX_EPOCH};

#[test]
fn dates() {
    assert_eq!(http_date(UNIX_EPOCH), "Thu, 01 Jan 1970 00:00:00 GMT");
    let t = UNIX_EPOCH + Duration::from_secs(784_111_777);
    assert_eq!(http_date(t), "Sun, 06 Nov 1994 08:49:37 GMT");
    let t = UNIX_EPOCH + Duration::from_secs(951_782_400); // 29 février 2000
    assert_eq!(http_date(t), "Tue, 29 Feb 2000 00:00:00 GMT");
}

#[test]
fn serialize_bytes() {
    let (out, file) = Response::new(Status::NOT_FOUND)
        .body(b"abc".to_vec(), "text/plain")
        .serialize(false);
    let text = String::from_utf8(out).unwrap();
    assert!(text.starts_with("HTTP/1.1 404 Not Found\r\n"));
    assert!(text.contains("\r\nContent-Length: 3\r\n"));
    assert!(text.contains("\r\nConnection: close\r\n"));
    assert!(text.contains("\r\nContent-Type: text/plain\r\n"));
    assert!(text.ends_with("\r\n\r\nabc"));
    assert!(file.is_none());
}

#[test]
fn head_keeps_length_without_body() {
    let (out, file) = Response::new(Status::OK)
        .body(b"abc".to_vec(), "text/plain")
        .omit_body()
        .serialize(true);
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("\r\nContent-Length: 3\r\n"));
    assert!(text.ends_with("\r\n\r\n"));
    assert!(file.is_none());
}

#[test]
fn no_content_has_no_length() {
    let (out, _) = Response::new(Status::NO_CONTENT).serialize(true);
    let text = String::from_utf8(out).unwrap();
    assert!(!text.contains("Content-Length"));
    assert!(text.ends_with("\r\n\r\n"));
}
