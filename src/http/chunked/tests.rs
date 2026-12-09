use super::*;
use crate::http::status::Status;

fn decode_all(input: &[u8], limit: usize) -> Result<(Vec<u8>, usize, bool), Status> {
    let mut dec = ChunkedDecoder::new(limit);
    let mut out = Vec::new();
    let used = dec.feed(input, &mut out)?;
    Ok((out, used, dec.is_done()))
}

#[test]
fn whole_body() {
    let input = b"5\r\nhello\r\n7;ext=1\r\n, world\r\n0\r\nX-Fin: 1\r\n\r\nGET /suivante";
    let (out, used, done) = decode_all(input, 100).unwrap();
    assert_eq!(out, b"hello, world");
    assert!(done);
    assert_eq!(&input[used..], b"GET /suivante");
}

#[test]
fn byte_by_byte() {
    let input = b"A\r\n0123456789\r\n1\r\n\x00\r\n0\r\n\r\n";
    let mut dec = ChunkedDecoder::new(100);
    let mut out = Vec::new();
    let mut buf = Vec::new();
    for &b in input {
        buf.push(b);
        let used = dec.feed(&buf, &mut out).unwrap();
        buf.drain(..used);
    }
    assert!(dec.is_done());
    assert!(buf.is_empty());
    assert_eq!(out, b"0123456789\x00");
}

#[test]
fn errors() {
    assert_eq!(decode_all(b"zz\r\n", 100).unwrap_err(), Status::BAD_REQUEST);
    assert_eq!(decode_all(b"\r\n", 100).unwrap_err(), Status::BAD_REQUEST);
    assert_eq!(
        decode_all(b"3\r\nabcX\r\n", 100).unwrap_err(),
        Status::BAD_REQUEST
    );
    assert_eq!(
        decode_all(b"ffffffffffffffffffff\r\n", 100).unwrap_err(),
        Status::PAYLOAD_TOO_LARGE
    );
    assert_eq!(
        decode_all(&[b'1'; 2000], 100).unwrap_err(),
        Status::BAD_REQUEST
    );
}

#[test]
fn limit() {
    assert!(decode_all(b"5\r\nhello\r\n0\r\n\r\n", 5).is_ok());
    assert_eq!(
        decode_all(b"3\r\nabc\r\n3\r\ndef\r\n", 5).unwrap_err(),
        Status::PAYLOAD_TOO_LARGE
    );
}
