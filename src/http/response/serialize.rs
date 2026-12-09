//! Sérialisation d'une `Response` en octets.

use std::time::SystemTime;

use super::{Body, FileBody, Response, SERVER_NAME, http_date};

impl Response {
    /// Sérialise les en-têtes (et le corps s'il est en mémoire).
    /// Ajoute toujours `Server`, `Date`, `Content-Length` et `Connection`.
    pub fn serialize(self, keep_alive: bool) -> (Vec<u8>, Option<FileBody>) {
        let (len, bytes, file) = match self.body {
            Body::Bytes(bytes) => (bytes.len() as u64, bytes, None),
            Body::File { file, len } => (
                len,
                Vec::new(),
                Some(FileBody {
                    file,
                    remaining: len,
                }),
            ),
        };

        let mut head = format!(
            "HTTP/1.1 {} {}\r\nServer: {SERVER_NAME}\r\nDate: {}\r\n",
            self.status.code(),
            self.status.reason(),
            http_date(SystemTime::now()),
        );
        if !self.status.has_no_body() {
            head.push_str(&format!("Content-Length: {len}\r\n"));
        }
        let connection = if keep_alive { "keep-alive" } else { "close" };
        head.push_str(&format!("Connection: {connection}\r\n"));
        if let Some(content_type) = &self.content_type {
            head.push_str(&format!("Content-Type: {content_type}\r\n"));
        }
        for (name, value) in &self.headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");

        let mut out = head.into_bytes();
        if self.status.has_no_body() || self.omit_body {
            return (out, None);
        }
        out.extend_from_slice(&bytes);
        (out, file.filter(|f| !f.is_done()))
    }
}
