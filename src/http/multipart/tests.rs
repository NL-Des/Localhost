use super::headers::param;
use super::*;

#[test]
fn boundary_extraction() {
    assert_eq!(
        boundary("multipart/form-data; boundary=----abc").as_deref(),
        Some("----abc")
    );
    assert_eq!(
        boundary("Multipart/Form-Data;boundary=\"a b\"").as_deref(),
        Some("a b")
    );
    assert_eq!(boundary("text/plain; boundary=x"), None);
    assert_eq!(boundary("multipart/form-data"), None);
}

#[test]
fn two_parts_binary() {
    let body = b"preambule\r\n--XYZ\r\n\
        Content-Disposition: form-data; name=\"titre\"\r\n\r\n\
        bonjour\r\n--XYZ\r\n\
        Content-Disposition: form-data; name=\"file\"; filename=\"a\\\"b.bin\"\r\n\
        Content-Type: application/octet-stream\r\n\r\n\
        \x00\xff\r\n--XY\r\n\r\n--XYZ--\r\n";
    let parts = parse(body, "XYZ").unwrap();
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].name.as_deref(), Some("titre"));
    assert_eq!(parts[0].filename, None);
    assert_eq!(parts[0].data, b"bonjour");
    assert_eq!(parts[1].filename.as_deref(), Some("a\"b.bin"));
    assert_eq!(parts[1].data, b"\x00\xff\r\n--XY\r\n");
}

#[test]
fn malformed() {
    assert!(parse(b"rien", "XYZ").is_none());
    assert!(
        parse(
            b"--XYZ\r\nContent-Disposition: form-data\r\n\r\nsans fin",
            "XYZ"
        )
        .is_none()
    );
    assert!(parse(b"--XYZ--\r\n", "XYZ").unwrap().is_empty());
}

#[test]
fn params() {
    let h = " form-data; name=\"f\"; filename=\"x;y.txt\"";
    assert_eq!(param(h, "name").as_deref(), Some("f"));
    assert_eq!(param(h, "filename").as_deref(), Some("x;y.txt"));
    assert_eq!(param(" form-data; name=a", "name").as_deref(), Some("a"));
    assert_eq!(param(" form-data; filename=\"z\"", "name"), None);
}
