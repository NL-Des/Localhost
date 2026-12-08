//! Construction et sérialisation des réponses.
//!
//! Un corps peut être en mémoire (`Vec<u8>`) ou un fichier : dans ce cas seuls
//! les en-têtes sont sérialisés, et la connexion lit le fichier par blocs de
//! `FILE_CHUNK` entre deux `EPOLLOUT` au lieu de tout charger en mémoire.

use std::fs::File;
use std::io::{self, Read};
use std::time::{SystemTime, UNIX_EPOCH};

use super::status::Status;

pub const SERVER_NAME: &str = "localhost/0.1";
/// Taille d'un bloc de fichier lu pour un `send`.
const FILE_CHUNK: u64 = 64 * 1024;

enum Body {
    Bytes(Vec<u8>),
    File { file: File, len: u64 },
}

pub struct Response {
    status: Status,
    headers: Vec<(String, String)>,
    content_type: Option<String>,
    body: Body,
    /// Page d'erreur générée par défaut : remplaçable par une page `error_page`.
    default_page: bool,
    /// Réponse à une requête HEAD : en-têtes seuls (RFC 9110 §9.3.2).
    omit_body: bool,
}

/// Reste d'un fichier à envoyer après les en-têtes.
pub struct FileBody {
    file: File,
    remaining: u64,
}

impl FileBody {
    pub fn is_done(&self) -> bool {
        self.remaining == 0
    }

    /// Remplace le contenu de `buf` par le bloc suivant du fichier.
    /// Lecture disque bloquante, tolérée : epoll ne gère pas les fichiers réguliers.
    pub fn fill(&mut self, buf: &mut Vec<u8>) -> io::Result<()> {
        let want = self.remaining.min(FILE_CHUNK);
        buf.clear();
        let n = (&mut self.file).take(want).read_to_end(buf)?;
        if n == 0 {
            // Le fichier a rétréci : impossible de tenir le Content-Length annoncé.
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.remaining = self.remaining.saturating_sub(n as u64);
        Ok(())
    }
}

impl Response {
    pub fn new(status: Status) -> Self {
        Self {
            status,
            headers: Vec::new(),
            content_type: None,
            body: Body::Bytes(Vec::new()),
            default_page: false,
            omit_body: false,
        }
    }

    pub fn status(&self) -> Status {
        self.status
    }

    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_string(), value.into()));
        self
    }

    /// Corps en mémoire (remplace le corps précédent).
    pub fn body(mut self, bytes: Vec<u8>, content_type: &str) -> Self {
        self.content_type = Some(content_type.to_string());
        self.body = Body::Bytes(bytes);
        self
    }

    /// Corps lu depuis un fichier de `len` octets.
    pub fn file(mut self, file: File, len: u64, content_type: &str) -> Self {
        self.content_type = Some(content_type.to_string());
        self.body = Body::File { file, len };
        self
    }

    /// Réponse à HEAD : `Content-Length` annoncé, mais aucun octet de corps.
    pub fn omit_body(mut self) -> Self {
        self.omit_body = true;
        self
    }

    /// Marque la réponse comme page d'erreur par défaut (voir `error_page::customize`).
    pub fn default_page(mut self) -> Self {
        self.default_page = true;
        self
    }

    pub fn is_default_page(&self) -> bool {
        self.default_page
    }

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

/// Date au format HTTP (RFC 9110 §5.6.7) : `Tue, 08 Dec 2026 12:00:00 GMT`.
pub fn http_date(time: SystemTime) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let secs = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let days = secs / 86_400;
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    // Le 1er janvier 1970 était un jeudi.
    let weekday = DAYS.get((days % 7) as usize).copied().unwrap_or("Thu");
    let month = MONTHS
        .get(month.saturating_sub(1) as usize)
        .copied()
        .unwrap_or("Jan");
    format!(
        "{weekday}, {day:02} {month} {year} {:02}:{:02}:{:02} GMT",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Jours depuis 1970-01-01 → (année, mois 1-12, jour 1-31).
/// Algorithme « civil_from_days » de Howard Hinnant.
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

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
}
