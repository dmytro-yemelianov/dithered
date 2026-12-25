//! Minimal blocking HTTP/1.1 over `std::net::TcpStream`, plus the wire helpers the API server
//! shares with it (head, header, Content-Length and chunked parsing).
//!
//! One request per connection (`Connection: close`). No TLS, redirects, proxies or cookies:
//! it only has to reach the control API on a loopback address.

use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

/// Longest request/status line plus headers either side accepts.
pub(crate) const MAX_HEAD: usize = 32 << 10;
/// Largest response body the client accepts (a screenshot is a base64 PNG).
pub const MAX_RESPONSE_BODY: usize = 256 << 20;

/// A complete response. Header names keep the server's spelling; look them up with [`HttpResponse::header`].
#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// First header with this name, compared case-insensitively.
    pub fn header(&self, name: &str) -> Option<&str> {
        header(&self.headers, name)
    }

    pub fn json(&self) -> serde_json::Result<serde_json::Value> {
        serde_json::from_slice(&self.body)
    }
}

/// The parts of an `http://host[:port]/path` URL a request needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// As written in the URL; an IPv6 literal keeps its brackets.
    pub host: String,
    pub port: u16,
    /// Path and query, always starting with `/`.
    pub path: String,
}

impl Target {
    /// Value for the `Host` header.
    pub fn authority(&self) -> String {
        if self.port == 80 {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    fn connect_host(&self) -> &str {
        self.host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(&self.host)
    }
}

pub fn parse_url(url: &str) -> Result<Target, String> {
    let rest = url.trim().strip_prefix("http://").ok_or_else(|| format!("Only http:// URLs are supported: {url}"))?;
    let rest = rest.split('#').next().unwrap_or("");
    let (authority, path) = match rest.find(['/', '?']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let path = if path.starts_with('?') { format!("/{path}") } else { path.to_string() };
    if authority.contains('@') {
        return Err(format!("Credentials in the URL are not supported: {url}"));
    }
    let (host, port) = if authority.starts_with('[') {
        let end = authority.find(']').ok_or_else(|| format!("Bad IPv6 address in URL: {url}"))?;
        (&authority[..=end], &authority[end + 1..])
    } else {
        match authority.rfind(':') {
            Some(i) => (&authority[..i], &authority[i..]),
            None => (authority, ""),
        }
    };
    if host.is_empty() || host == "[]" {
        return Err(format!("No host in URL: {url}"));
    }
    let port = match port {
        "" => 80,
        p => p.strip_prefix(':').and_then(|p| p.parse().ok()).ok_or_else(|| format!("Bad port in URL: {url}"))?,
    };
    Ok(Target { host: host.to_string(), port, path })
}

/// Sends one request and reads the whole response.
///
/// `Host`, `Content-Length` (for a body or a POST/PUT) and `Connection: close` are added unless
/// `headers` already has them, so tests can send odd values. `timeout` bounds the connect and
/// each read and write. If the server answers before the body is fully sent (403, 413...), its
/// reply is still returned.
pub fn request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    timeout: Duration,
) -> io::Result<HttpResponse> {
    let target = parse_url(url).map_err(|e| io::Error::new(ErrorKind::InvalidInput, e))?;
    let has_crlf = |s: &str| s.contains('\r') || s.contains('\n');
    if has_crlf(method) || method.contains(' ') || has_crlf(&target.path) || target.path.contains(' ') {
        return Err(io::Error::new(ErrorKind::InvalidInput, "method and path must not contain spaces or line breaks"));
    }
    let given = |name: &str| headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name));
    let mut head = format!("{method} {} HTTP/1.1\r\n", target.path);
    if !given("host") {
        head.push_str(&format!("Host: {}\r\n", target.authority()));
    }
    if !given("content-length")
        && !given("transfer-encoding")
        && (!body.is_empty() || method == "POST" || method == "PUT")
    {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    if !given("connection") {
        head.push_str("Connection: close\r\n");
    }
    for (name, value) in headers {
        if name.is_empty() || name.contains(':') || has_crlf(name) || has_crlf(value) {
            return Err(io::Error::new(ErrorKind::InvalidInput, format!("bad header: {name}")));
        }
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");

    let stream = connect(&target, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let _ = stream.set_nodelay(true);
    let mut writer = &stream;
    let sent = writer.write_all(head.as_bytes()).and_then(|()| writer.write_all(body)).and_then(|()| writer.flush());
    match read_response(&mut BufReader::new(&stream), method) {
        Ok(response) => Ok(response),
        Err(read_err) => Err(sent.err().unwrap_or(read_err)),
    }
}

fn connect(target: &Target, timeout: Duration) -> io::Result<TcpStream> {
    let mut last = io::Error::new(ErrorKind::NotFound, format!("cannot resolve {}", target.host));
    for addr in (target.connect_host(), target.port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => return Ok(stream),
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn read_response<R: BufRead>(reader: &mut R, method: &str) -> io::Result<HttpResponse> {
    loop {
        let lines = read_head(reader, MAX_HEAD)?
            .ok_or_else(|| io::Error::new(ErrorKind::UnexpectedEof, "connection closed before a response"))?;
        let mut parts = lines[0].splitn(3, ' ');
        if !parts.next().is_some_and(|v| v.starts_with("HTTP/")) {
            return Err(invalid_data("not an HTTP response"));
        }
        let status: u16 = parts.next().and_then(|s| s.parse().ok()).ok_or_else(|| invalid_data("bad status line"))?;
        let headers = parse_headers(&lines[1..])?;
        if (100..200).contains(&status) {
            continue; // interim response (100 Continue)
        }
        let body = if method == "HEAD" || status == 204 || status == 304 {
            Vec::new()
        } else if header(&headers, "transfer-encoding").is_some_and(is_chunked) {
            read_chunked(reader, MAX_RESPONSE_BODY)?
        } else if let Some(len) = content_length(&headers)? {
            if len > MAX_RESPONSE_BODY {
                return Err(too_large("response body"));
            }
            let mut body = vec![0; len];
            reader.read_exact(&mut body)?;
            body
        } else {
            let mut body = Vec::new();
            reader.take(MAX_RESPONSE_BODY as u64 + 1).read_to_end(&mut body)?;
            if body.len() > MAX_RESPONSE_BODY {
                return Err(too_large("response body"));
            }
            body
        };
        return Ok(HttpResponse { status, headers, body });
    }
}

// ---- wire helpers shared with the server ----------------------------------------------

pub(crate) fn invalid_data(message: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message.to_string())
}

/// `ErrorKind::FileTooLarge` marks "over a size limit", so the server can answer 413/431.
pub(crate) fn too_large(what: &str) -> io::Error {
    io::Error::new(ErrorKind::FileTooLarge, format!("{what} too large"))
}

/// Reads a request or status line and its headers, up to the blank line. Returns the lines
/// without their line endings, or `None` if the peer closed before sending anything.
/// Errors: `FileTooLarge` over `limit` bytes, `UnexpectedEof` if cut short.
pub(crate) fn read_head<R: BufRead>(reader: &mut R, limit: usize) -> io::Result<Option<Vec<String>>> {
    let mut lines = Vec::new();
    let mut used = 0usize;
    loop {
        let mut line = Vec::new();
        let n = Read::take(&mut *reader, (limit - used.min(limit)) as u64 + 1).read_until(b'\n', &mut line)?;
        if n == 0 {
            if used == 0 {
                return Ok(None);
            }
            return Err(io::Error::new(ErrorKind::UnexpectedEof, "connection closed inside the headers"));
        }
        used += n;
        if used > limit {
            return Err(too_large("request head"));
        }
        if !line.ends_with(b"\n") {
            return Err(io::Error::new(ErrorKind::UnexpectedEof, "connection closed inside the headers"));
        }
        line.pop();
        if line.ends_with(b"\r") {
            line.pop();
        }
        if line.is_empty() {
            if lines.is_empty() {
                continue; // a stray CRLF before the request line (RFC 9112 2.2)
            }
            return Ok(Some(lines));
        }
        lines.push(String::from_utf8_lossy(&line).into_owned());
    }
}

/// `Name: value` lines; values are trimmed. Folded (continuation) lines are rejected.
pub(crate) fn parse_headers(lines: &[String]) -> io::Result<Vec<(String, String)>> {
    lines
        .iter()
        .map(|line| {
            let (name, value) = line.split_once(':').ok_or_else(|| invalid_data("malformed header"))?;
            if name.is_empty() || name.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_control()) {
                return Err(invalid_data("malformed header name"));
            }
            Ok((name.to_string(), value.trim_matches(|c| c == ' ' || c == '\t').to_string()))
        })
        .collect()
}

/// First header with this name, compared case-insensitively.
pub(crate) fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

/// The Content-Length, if any. A value too big for `usize` reads as `usize::MAX`, so callers
/// answer "too large" rather than "malformed". Repeated headers must agree.
pub(crate) fn content_length(headers: &[(String, String)]) -> io::Result<Option<usize>> {
    let mut found = None;
    for (_, value) in headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("content-length")) {
        if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid_data("invalid Content-Length"));
        }
        let n = value.parse::<usize>().unwrap_or(usize::MAX);
        if found.is_some_and(|f| f != n) {
            return Err(invalid_data("conflicting Content-Length headers"));
        }
        found = Some(n);
    }
    Ok(found)
}

/// True if the last transfer coding is `chunked`.
pub(crate) fn is_chunked(transfer_encoding: &str) -> bool {
    transfer_encoding.rsplit(',').next().is_some_and(|c| c.trim().eq_ignore_ascii_case("chunked"))
}

/// Decodes a chunked body of at most `limit` bytes (trailers are read and dropped).
pub(crate) fn read_chunked<R: BufRead>(reader: &mut R, limit: usize) -> io::Result<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        let line = read_line(reader, 1024)?;
        let size = line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size, 16).map_err(|_| {
            if !size.is_empty() && size.bytes().all(|b| b.is_ascii_hexdigit()) {
                too_large("chunk")
            } else {
                invalid_data("bad chunk size")
            }
        })?;
        if size == 0 {
            let mut trailers = 0;
            while !read_line(reader, MAX_HEAD)?.is_empty() {
                trailers += 1;
                if trailers > 64 {
                    return Err(too_large("trailers"));
                }
            }
            return Ok(body);
        }
        let start = body.len();
        if start.checked_add(size).is_none_or(|end| end > limit) {
            return Err(too_large("body"));
        }
        body.resize(start + size, 0);
        reader.read_exact(&mut body[start..])?;
        if !read_line(reader, 2)?.is_empty() {
            return Err(invalid_data("missing CRLF after chunk"));
        }
    }
}

fn read_line<R: BufRead>(reader: &mut R, limit: usize) -> io::Result<String> {
    let mut line = Vec::new();
    Read::take(&mut *reader, limit as u64 + 2).read_until(b'\n', &mut line)?;
    if !line.ends_with(b"\n") {
        return Err(if line.len() > limit {
            too_large("line")
        } else {
            io::Error::new(ErrorKind::UnexpectedEof, "truncated body")
        });
    }
    line.pop();
    if line.ends_with(b"\r") {
        line.pop();
    }
    Ok(String::from_utf8_lossy(&line).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn parses_urls() {
        let t = parse_url("http://127.0.0.1:47265/rpc").unwrap();
        assert_eq!((t.host.as_str(), t.port, t.path.as_str()), ("127.0.0.1", 47265, "/rpc"));
        assert_eq!(t.authority(), "127.0.0.1:47265");
        let t = parse_url("http://[::1]:8080").unwrap();
        assert_eq!((t.host.as_str(), t.port, t.path.as_str(), t.connect_host()), ("[::1]", 8080, "/", "::1"));
        let t = parse_url("http://localhost?x=1").unwrap();
        assert_eq!((t.port, t.path.as_str(), t.authority().as_str()), (80, "/?x=1", "localhost"));
        for bad in ["https://x/rpc", "http://:80/", "http://h:abc/", "http://u:p@h/", "http://[::1/"] {
            assert!(parse_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn reads_heads_and_headers() {
        let mut r = Cursor::new(b"\r\nPOST /rpc HTTP/1.1\r\nHost: a\r\nX-Y:  z \r\n\r\nbody".to_vec());
        let lines = read_head(&mut r, MAX_HEAD).unwrap().unwrap();
        assert_eq!(lines[0], "POST /rpc HTTP/1.1");
        let h = parse_headers(&lines[1..]).unwrap();
        assert_eq!(header(&h, "x-y"), Some("z"));
        let mut rest = String::new();
        r.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "body");

        assert!(read_head(&mut Cursor::new(Vec::new()), MAX_HEAD).unwrap().is_none());
        let long = format!("GET / HTTP/1.1\r\nX: {}\r\n\r\n", "a".repeat(100));
        assert_eq!(read_head(&mut Cursor::new(long.into_bytes()), 64).unwrap_err().kind(), ErrorKind::FileTooLarge);
        assert_eq!(
            read_head(&mut Cursor::new(b"GET / HTTP/1.1\r\nHost".to_vec()), 64).unwrap_err().kind(),
            ErrorKind::UnexpectedEof
        );
        assert!(parse_headers(&[" folded".into()]).is_err());
        assert!(parse_headers(&["Bad Name: x".into()]).is_err());
    }

    #[test]
    fn content_length_rules() {
        let h = |v: &[&str]| v.iter().map(|v| ("Content-Length".to_string(), v.to_string())).collect::<Vec<_>>();
        assert_eq!(content_length(&h(&[])).unwrap(), None);
        assert_eq!(content_length(&h(&["12", "12"])).unwrap(), Some(12));
        assert_eq!(content_length(&h(&["99999999999999999999999"])).unwrap(), Some(usize::MAX));
        for bad in [&["-1"][..], &["1, 1"], &[""], &["1", "2"]] {
            assert!(content_length(&h(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn decodes_chunked_bodies() {
        let mut r = Cursor::new(b"4\r\nWiki\r\n5;ext=1\r\npedia\r\n0\r\nTrailer: x\r\n\r\n".to_vec());
        assert_eq!(read_chunked(&mut r, 100).unwrap(), b"Wikipedia");
        let mut r = Cursor::new(b"10\r\n0123456789abcdef\r\n0\r\n\r\n".to_vec());
        assert_eq!(read_chunked(&mut r, 8).unwrap_err().kind(), ErrorKind::FileTooLarge);
        let mut r = Cursor::new(b"ffffffffffffffffffff\r\n".to_vec());
        assert_eq!(read_chunked(&mut r, 8).unwrap_err().kind(), ErrorKind::FileTooLarge);
        let mut r = Cursor::new(b"zz\r\n".to_vec());
        assert_eq!(read_chunked(&mut r, 8).unwrap_err().kind(), ErrorKind::InvalidData);
        assert!(is_chunked("gzip, chunked") && !is_chunked("chunked, gzip"));
    }
}
