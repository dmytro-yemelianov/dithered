//! JSON-RPC 2.0 over HTTP for the control API (native only).
//!
//! `POST /rpc` (or `/`) takes one request or a batch; `GET /health` answers
//! `{"ok": true, "commands": N}`. The server owns no application state: it checks the HTTP layer
//! and the JSON-RPC envelope, answers `commands.list` and unknown names from the catalog snapshot,
//! and forwards every other call to the frame loop as an [`ApiRequest`]. It then calls the waker
//! and waits, bounded by a timeout, for the one reply.
//!
//! Security, the same rules as the Python server: it binds to loopback by default and refuses a
//! non-loopback address without a token. Requests must be `application/json`, carry no `Origin`
//! header and, on a loopback bind, name a loopback `Host`, so a web page can't drive the app by
//! a cross-site POST or DNS rebinding. With a token, every request needs
//! `Authorization: Bearer <token>` (compared in constant time). A body over [`MAX_BODY`] gets 413
//! before it is read.
//!
//! Built on `std::net` rather than `tiny_http`: tiny_http 0.12 drains an unread request body on
//! drop with a buffer the size of the declared Content-Length, so refusing a request that declares
//! a huge body (413, 403) could exhaust memory. Here each connection carries one request
//! (`Connection: close`) on its own thread, with at most [`MAX_CONNECTIONS`] at a time.

use std::collections::HashSet;
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use dither_kernel::{json, Error, Value};

use super::http_client::{content_length, header, is_chunked, parse_headers, read_chunked, read_head, MAX_HEAD};
use super::{ApiConfig, ApiRequest};

pub const PARSE_ERROR: i32 = -32700;
pub const INVALID_REQUEST: i32 = -32600;
/// Largest request body accepted (413 above it).
pub const MAX_BODY: usize = 1 << 20;
/// How long a call waits for the frame loop's reply.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
/// Open connections served at once; more get 503.
pub const MAX_CONNECTIONS: usize = 64;
/// Read/write timeout on a client socket (slow or stalled clients).
const IO_TIMEOUT: Duration = Duration::from_secs(10);
const TIMEOUT_MESSAGE: &str = "Timed out waiting for the render thread (is the window frozen or minimized?)";

/// A running server. Dropping it stops it too.
pub struct ApiServer {
    addr: SocketAddr,
    shared: Arc<Shared>,
    accept: Option<JoinHandle<()>>,
}

impl ApiServer {
    /// Binds `cfg.host:cfg.port` (port 0 picks a free one) and starts serving on background
    /// threads. Calls wait up to [`DEFAULT_TIMEOUT`] for the frame loop. `cfg.enabled` is the
    /// caller's business and is not checked here.
    pub fn start(
        cfg: &ApiConfig,
        catalog: Arc<Vec<Value>>,
        tx: Sender<ApiRequest>,
        waker: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<ApiServer, String> {
        Self::start_with_timeout(cfg, catalog, tx, waker, DEFAULT_TIMEOUT)
    }

    /// [`ApiServer::start`] with a different reply timeout.
    pub fn start_with_timeout(
        cfg: &ApiConfig,
        catalog: Arc<Vec<Value>>,
        tx: Sender<ApiRequest>,
        waker: Arc<dyn Fn() + Send + Sync>,
        timeout: Duration,
    ) -> Result<ApiServer, String> {
        let host = cfg.host.trim();
        let host = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
        let token = cfg.token.trim();
        let loopback_only = is_loopback_name(host);
        if !loopback_only && token.is_empty() {
            return Err("Refusing to serve the API on a non-loopback address without a token".into());
        }
        // Like Python's HTTPServer (AF_INET): "localhost" means 127.0.0.1, not whichever
        // address the resolver lists first.
        let bind_host = if host.eq_ignore_ascii_case("localhost") { "127.0.0.1" } else { host };
        let listener = TcpListener::bind((bind_host, cfg.port))
            .map_err(|e| format!("Cannot listen on {host}:{}: {e}", cfg.port))?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let names = catalog.iter().filter_map(|c| c.get("name")?.as_str().map(str::to_owned)).collect();
        let shared = Arc::new(Shared {
            catalog,
            names,
            tx,
            waker,
            expected_auth: (!token.is_empty()).then(|| format!("Bearer {token}")),
            loopback_only,
            timeout,
            stop: AtomicBool::new(false),
            active: AtomicUsize::new(0),
        });
        let accept = thread::Builder::new()
            .name("dithergl-api".into())
            .spawn({
                let shared = shared.clone();
                move || accept_loop(listener, shared)
            })
            .map_err(|e| format!("Cannot start the API thread: {e}"))?;
        Ok(ApiServer { addr, shared, accept: Some(accept) })
    }

    /// The bound address (with the real port when started on port 0).
    pub fn address(&self) -> SocketAddr {
        self.addr
    }

    /// `http://<address>/rpc`.
    pub fn url(&self) -> String {
        format!("http://{}/rpc", self.addr)
    }

    /// Stops accepting and releases the port. Calls already in flight finish on their own
    /// threads (bounded by the reply timeout).
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        let Some(accept) = self.accept.take() else { return };
        self.shared.stop.store(true, Ordering::SeqCst);
        // Wake the blocking accept() with a throwaway connection.
        let wake = match self.addr.ip() {
            IpAddr::V4(ip) if ip.is_unspecified() => SocketAddr::new(Ipv4Addr::LOCALHOST.into(), self.addr.port()),
            IpAddr::V6(ip) if ip.is_unspecified() => SocketAddr::new(Ipv6Addr::LOCALHOST.into(), self.addr.port()),
            _ => self.addr,
        };
        match TcpStream::connect_timeout(&wake, Duration::from_secs(1)) {
            Ok(_) => {
                let _ = accept.join();
            }
            // Leave the thread: it exits on the next connection.
            Err(e) => log::warn!("Control API: could not wake the accept thread: {e}"),
        }
    }
}

impl Drop for ApiServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct Shared {
    catalog: Arc<Vec<Value>>,
    names: HashSet<String>,
    tx: Sender<ApiRequest>,
    waker: Arc<dyn Fn() + Send + Sync>,
    /// `Bearer <token>` when a token is set.
    expected_auth: Option<String>,
    loopback_only: bool,
    timeout: Duration,
    stop: AtomicBool,
    active: AtomicUsize,
}

/// Decrements the open-connection count when a connection thread ends (even by panic).
struct ActiveGuard(Arc<Shared>);

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
    }
}

fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    for conn in listener.incoming() {
        if shared.stop.load(Ordering::SeqCst) {
            break;
        }
        let stream = match conn {
            Ok(stream) => stream,
            Err(e) => {
                log::warn!("Control API: accept failed: {e}");
                thread::sleep(Duration::from_millis(50)); // e.g. out of file descriptors
                continue;
            }
        };
        if shared.active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            shared.active.fetch_sub(1, Ordering::SeqCst);
            let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
            let _ = write_response(&stream, &Reply::error(503, "Too many connections"));
            continue;
        }
        let guard = ActiveGuard(shared.clone());
        let spawned = thread::Builder::new().name("dithergl-api-conn".into()).spawn(move || {
            let shared = guard.0.clone();
            serve_connection(stream, &shared);
            drop(guard);
        });
        if let Err(e) = spawned {
            log::warn!("Control API: cannot start a connection thread: {e}");
        }
    }
}

/// What to send back. `unread_body`: the client declared a body we did not read, so drain a
/// little after replying, or closing the socket would reset the connection and lose the reply.
struct Reply {
    status: u16,
    body: Option<Value>,
    allow: bool,
    unread_body: bool,
}

impl Reply {
    fn json(status: u16, body: Value) -> Self {
        Self { status, body: Some(body), allow: false, unread_body: false }
    }
    fn error(status: u16, message: &str) -> Self {
        Self::json(status, json!({"error": message}))
    }
    fn no_content() -> Self {
        Self { status: 204, body: None, allow: false, unread_body: false }
    }
}

fn serve_connection(stream: TcpStream, shared: &Shared) {
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_nodelay(true);
    let mut reader = BufReader::new(&stream);
    let Some(reply) = shared.handle_http(&mut reader, &stream) else { return };
    if let Err(e) = write_response(&stream, &reply) {
        log::debug!("Control API: cannot send the reply: {e}");
        return;
    }
    if reply.unread_body {
        linger(&stream, &mut reader);
    }
}

/// Half-closes, then discards what the client is still sending (bounded), so it reads our reply.
fn linger(stream: &TcpStream, reader: &mut impl Read) {
    let _ = stream.shutdown(Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut budget = 4 * MAX_BODY;
    let mut buf = [0u8; 16 << 10];
    while budget > 0 && Instant::now() < deadline {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => budget = budget.saturating_sub(n),
        }
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        _ => "",
    }
}

fn write_response(stream: &TcpStream, reply: &Reply) -> io::Result<()> {
    let data = match &reply.body {
        Some(body) => serde_json::to_vec(body).map_err(io::Error::from)?,
        None => Vec::new(),
    };
    let mut out = format!(
        "HTTP/1.1 {} {}\r\nServer: ditherGL-API/1\r\nConnection: close\r\n",
        reply.status,
        reason(reply.status)
    );
    if reply.body.is_some() {
        out.push_str("Content-Type: application/json\r\n");
    }
    if reply.status != 204 {
        out.push_str(&format!("Content-Length: {}\r\n", data.len()));
    }
    if reply.allow {
        out.push_str("Allow: GET, POST\r\n");
    }
    out.push_str("\r\n");
    let mut bytes = out.into_bytes();
    bytes.extend_from_slice(&data);
    let mut writer = stream;
    writer.write_all(&bytes)?;
    writer.flush()
}

enum BodyError {
    TooLarge,
    Malformed(&'static str),
    Io,
}

/// One JSON-RPC call on its way: answered here, or waiting for the frame loop.
struct Call {
    id: Value,
    notification: bool,
    state: CallState,
}

enum CallState {
    Done(Result<Value, Error>),
    Waiting(Receiver<Result<Value, Error>>),
}

impl Call {
    fn invalid(id: Value) -> Self {
        let err = Error::new(INVALID_REQUEST, "Expected a JSON-RPC 2.0 request object");
        Call { id, notification: false, state: CallState::Done(Err(err)) }
    }
}

impl Shared {
    /// Reads and answers one HTTP request. `None`: nothing to answer (the client sent nothing,
    /// timed out or went away).
    fn handle_http<R: BufRead>(&self, reader: &mut R, stream: &TcpStream) -> Option<Reply> {
        let lines = match read_head(reader, MAX_HEAD) {
            Ok(Some(lines)) => lines,
            Ok(None) => return None,
            Err(e) if e.kind() == ErrorKind::FileTooLarge => {
                return Some(Reply { unread_body: true, ..Reply::error(431, "Request headers too large") })
            }
            Err(_) => return None,
        };
        let malformed = |message: &str| Some(Reply { unread_body: true, ..Reply::error(400, message) });
        let mut parts = lines[0].split(' ');
        let (Some(method), Some(target), Some(version), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return malformed("Malformed request line");
        };
        if method.is_empty() || !version.starts_with("HTTP/1.") {
            return malformed("Malformed request line");
        }
        let Ok(headers) = parse_headers(&lines[1..]) else { return malformed("Malformed header") };
        let declares_body = header(&headers, "transfer-encoding").is_some()
            || content_length(&headers).map_or(true, |len| len.unwrap_or(0) > 0);
        let path = target.split(['?', '#']).next().unwrap_or("").trim_end_matches('/');

        let reply = self.route(method, path, &headers, declares_body, reader, stream);
        if let Some(reply) = &reply {
            log::debug!("Control API: {method} {target} -> {}", reply.status);
        }
        reply
    }

    fn route<R: BufRead>(
        &self,
        method: &str,
        path: &str,
        headers: &[(String, String)],
        declares_body: bool,
        reader: &mut R,
        stream: &TcpStream,
    ) -> Option<Reply> {
        // Answers sent before the body is read; any declared body is drained afterwards.
        let early = |status: u16, message: &str| Reply { unread_body: declares_body, ..Reply::error(status, message) };
        if let Some(reason) = self.authorize(headers) {
            return Some(early(403, reason));
        }
        match method {
            "GET" if path == "/health" => {
                let health = json!({"ok": true, "commands": self.catalog.len()});
                return Some(Reply { unread_body: declares_body, ..Reply::json(200, health) });
            }
            "GET" => return Some(early(404, "Not found")),
            "POST" => {}
            _ => return Some(Reply { allow: true, ..early(405, "Method not allowed") }),
        }
        if path != "/rpc" && !path.is_empty() {
            return Some(early(404, "Not found"));
        }
        if !is_json(header(headers, "content-type")) {
            return Some(early(415, "Content-Type must be application/json"));
        }
        let body = match read_body(reader, stream, headers) {
            Ok(body) => body,
            Err(BodyError::TooLarge) => return Some(early(413, "Request too large")),
            Err(BodyError::Malformed(message)) => return Some(early(400, message)),
            Err(BodyError::Io) => return None,
        };
        let payload = match serde_json::from_slice::<Value>(if body.is_empty() { b"null" } else { &body }) {
            Ok(payload) => payload,
            Err(e) => {
                let err = Error::new(PARSE_ERROR, "Invalid JSON").with_data(json!(e.to_string()));
                return Some(Reply::json(200, rpc_error(Value::Null, &err)));
            }
        };
        Some(match self.handle_rpc(payload) {
            Some(reply) => Reply::json(200, reply),
            None => Reply::no_content(),
        })
    }

    /// A rejection reason, or `None` if the request may proceed.
    fn authorize(&self, headers: &[(String, String)]) -> Option<&'static str> {
        if header(headers, "origin").is_some() {
            return Some("Browser requests are not accepted");
        }
        if self.loopback_only && !is_loopback_name(&host_name(header(headers, "host").unwrap_or(""))) {
            return Some("Host must be a loopback address");
        }
        if let Some(expected) = &self.expected_auth {
            let given = header(headers, "authorization").unwrap_or("");
            if !constant_time_eq(given.as_bytes(), expected.as_bytes()) {
                return Some("Missing or wrong token");
            }
        }
        None
    }

    /// JSON-RPC for one parsed body: the reply, or `None` when there is nothing to send
    /// (notifications only). Calls in a batch are queued together, so they run in one frame.
    fn handle_rpc(&self, payload: Value) -> Option<Value> {
        let batch = match payload {
            Value::Array(items) if items.is_empty() => {
                return Some(rpc_error(Value::Null, &Error::new(INVALID_REQUEST, "Empty batch")));
            }
            Value::Array(items) => items,
            single => {
                let call = self.submit(single);
                self.wake_for(std::slice::from_ref(&call));
                return self.finish(call, &mut false);
            }
        };
        let calls: Vec<Call> = batch.into_iter().map(|item| self.submit(item)).collect();
        self.wake_for(&calls);
        let mut frozen = false;
        let replies: Vec<Value> = calls.into_iter().filter_map(|call| self.finish(call, &mut frozen)).collect();
        (!replies.is_empty()).then_some(Value::Array(replies))
    }

    fn submit(&self, item: Value) -> Call {
        let Value::Object(mut req) = item else { return Call::invalid(Value::Null) };
        let id = req.remove("id");
        let method = match (req.remove("jsonrpc"), req.remove("method")) {
            (Some(Value::String(v)), Some(Value::String(method))) if v == "2.0" => method,
            _ => return Call::invalid(id.unwrap_or(Value::Null)),
        };
        let notification = id.is_none();
        let state = self.dispatch(method, req.remove("params"));
        Call { id: id.unwrap_or(Value::Null), notification, state }
    }

    fn dispatch(&self, method: String, params: Option<Value>) -> CallState {
        if method == "commands.list" {
            return CallState::Done(Ok(Value::Array(self.catalog.as_ref().clone())));
        }
        if !self.names.contains(&method) {
            return CallState::Done(Err(Error::not_found(format!("Unknown command: {method}"))));
        }
        let params = match params {
            None | Some(Value::Null) => json!({}),
            Some(params @ Value::Object(_)) => params,
            Some(_) => return CallState::Done(Err(Error::invalid("params must be an object"))),
        };
        let (reply, rx) = mpsc::channel();
        match self.tx.send(ApiRequest { method, params, reply }) {
            Ok(()) => CallState::Waiting(rx),
            Err(_) => CallState::Done(Err(Error::failed("The app is shutting down"))),
        }
    }

    fn wake_for(&self, calls: &[Call]) {
        if calls.iter().any(|c| matches!(c.state, CallState::Waiting(_))) {
            (self.waker)();
        }
    }

    /// Waits for a forwarded call. Once one call in a batch has timed out the frame loop is
    /// taken to be stuck, and the rest only take replies that are already there.
    fn finish(&self, call: Call, frozen: &mut bool) -> Option<Value> {
        let result = match call.state {
            CallState::Done(result) => result,
            CallState::Waiting(rx) => {
                let got = if *frozen {
                    rx.try_recv().map_err(|e| matches!(e, TryRecvError::Disconnected))
                } else {
                    rx.recv_timeout(self.timeout).map_err(|e| matches!(e, RecvTimeoutError::Disconnected))
                };
                match got {
                    Ok(result) => result,
                    Err(true) => Err(Error::failed("The app dropped the request without replying")),
                    Err(false) => {
                        *frozen = true;
                        Err(Error::failed(TIMEOUT_MESSAGE))
                    }
                }
            }
        };
        if call.notification {
            if let Err(e) = &result {
                log::debug!("Control API: notification failed: {e}");
            }
            return None;
        }
        Some(match result {
            Ok(value) => json!({"jsonrpc": "2.0", "id": call.id, "result": value}),
            Err(e) => rpc_error(call.id, &e),
        })
    }
}

fn read_body<R: BufRead>(
    reader: &mut R,
    stream: &TcpStream,
    headers: &[(String, String)],
) -> Result<Vec<u8>, BodyError> {
    let expects_continue = header(headers, "expect").is_some_and(|v| v.eq_ignore_ascii_case("100-continue"));
    let send_continue = || {
        let mut writer = stream;
        if expects_continue {
            writer.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").map_err(|_| BodyError::Io)?;
        }
        Ok(())
    };
    if let Some(te) = header(headers, "transfer-encoding") {
        if !is_chunked(te) {
            return Err(BodyError::Malformed("Unsupported Transfer-Encoding"));
        }
        send_continue()?;
        return read_chunked(reader, MAX_BODY).map_err(|e| match e.kind() {
            ErrorKind::FileTooLarge => BodyError::TooLarge,
            ErrorKind::InvalidData => BodyError::Malformed("Malformed chunked body"),
            _ => BodyError::Io,
        });
    }
    let len = content_length(headers).map_err(|_| BodyError::Malformed("Invalid Content-Length"))?.unwrap_or(0);
    if len > MAX_BODY {
        return Err(BodyError::TooLarge);
    }
    if len == 0 {
        return Ok(Vec::new());
    }
    send_continue()?;
    let mut body = vec![0; len];
    reader.read_exact(&mut body).map_err(|_| BodyError::Io)?;
    Ok(body)
}

fn rpc_error(id: Value, err: &Error) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": err.to_json()})
}

/// `application/json`, with or without parameters such as `charset`.
fn is_json(content_type: Option<&str>) -> bool {
    content_type.is_some_and(|v| v.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("application/json"))
}

/// The host part of a `Host` header: `[::1]:47265` -> `::1`, `localhost:80` -> `localhost`.
fn host_name(host_header: &str) -> String {
    let host = host_header.trim();
    let name = if let Some(rest) = host.strip_prefix('[') {
        rest.find(']').map_or("", |end| &rest[..end])
    } else if host.matches(':').count() == 1 {
        host.rsplit_once(':').map_or(host, |(name, _)| name)
    } else {
        host
    };
    name.to_ascii_lowercase()
}

/// `localhost` or a loopback IP literal (`127.0.0.0/8`, `::1`).
fn is_loopback_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("localhost") || name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Compares without an early exit, so timing doesn't reveal how much of a token matched.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = u8::from(a.len() != b.len());
    for i in 0..a.len().max(b.len()) {
        diff |= a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0);
    }
    std::hint::black_box(diff) == 0
}

/// A server with a fake frame loop, shared by these tests and the MCP bridge's.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use std::sync::Mutex;

    pub(crate) enum FrameLoop {
        /// Answers every request (on a thread named `frame-loop`).
        Answer,
        /// Keeps requests without answering (a frozen window).
        Frozen,
        /// Drops requests without answering (a handler that panicked).
        Drop,
    }

    pub(crate) struct TestServer {
        pub server: ApiServer,
        pub wakes: Arc<AtomicUsize>,
        /// Methods the frame loop received, in order.
        pub seen: Arc<Mutex<Vec<String>>>,
    }

    impl TestServer {
        pub fn url(&self) -> String {
            self.server.url()
        }
        pub fn base(&self) -> String {
            format!("http://{}", self.server.address())
        }
        pub fn seen(&self) -> Vec<String> {
            self.seen.lock().unwrap().clone()
        }
    }

    pub(crate) fn catalog() -> Arc<Vec<Value>> {
        let schema = |props: Value, required: &[&str]| json!({"type": "object", "properties": props, "required": required, "additionalProperties": false});
        Arc::new(vec![
            json!({"name": "add", "description": "Add two numbers", "mutates": false,
                   "params": schema(json!({"a": {"type": "integer"}, "b": {"type": "integer", "default": 1}}), &["a"])}),
            json!({"name": "boom", "description": "Always fails", "mutates": true, "params": schema(json!({}), &[])}),
            json!({"name": "mode", "description": "Pick a mode", "mutates": true,
                   "params": schema(json!({"m": {"type": "string", "enum": ["x", "y"]}}), &["m"])}),
            json!({"name": "shot", "description": "A screenshot", "mutates": false, "params": schema(json!({}), &[])}),
        ])
    }

    /// What the host would do with each test command.
    pub(crate) fn answer(method: &str, params: &Value) -> Result<Value, Error> {
        match method {
            "add" => {
                let int = |key: &str, default: Option<i64>| match params.get(key) {
                    None => default.ok_or_else(|| Error::invalid(format!("Missing parameter(s) for add: {key}"))),
                    Some(v) => v.as_i64().ok_or_else(|| Error::invalid(format!("{key} must be an integer"))),
                };
                Ok(json!(int("a", None)? + int("b", Some(1))?))
            }
            "mode" => {
                let m =
                    params.get("m").and_then(Value::as_str).filter(|m| ["x", "y"].contains(m)).ok_or_else(|| {
                        Error::invalid("m must be one of: x, y").with_data(json!({"available": ["x", "y"]}))
                    })?;
                Ok(json!({"mode": m, "thread": thread::current().name()}))
            }
            "boom" => Err(Error::failed("ZeroDivisionError: division by zero")),
            "shot" => Ok(json!({"mime": "image/png", "width": 2, "height": 1, "data": "iVBORw0KGgo="})),
            other => Err(Error::not_found(format!("Unknown command: {other}"))),
        }
    }

    pub(crate) fn spawn(token: &str, timeout: Duration, frame_loop: FrameLoop) -> TestServer {
        let (tx, rx) = mpsc::channel::<ApiRequest>();
        let wakes = Arc::new(AtomicUsize::new(0));
        let waker = {
            let wakes = wakes.clone();
            Arc::new(move || {
                wakes.fetch_add(1, Ordering::SeqCst);
            })
        };
        let cfg = ApiConfig { enabled: true, host: "127.0.0.1".into(), port: 0, token: token.into() };
        let server = ApiServer::start_with_timeout(&cfg, catalog(), tx, waker, timeout).expect("server starts");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        thread::Builder::new()
            .name("frame-loop".into())
            .spawn(move || {
                let mut held = Vec::new();
                for req in rx {
                    log.lock().unwrap().push(req.method.clone());
                    match frame_loop {
                        FrameLoop::Answer => {
                            let _ = req.reply.send(answer(&req.method, &req.params));
                        }
                        FrameLoop::Frozen => held.push(req),
                        FrameLoop::Drop => drop(req),
                    }
                }
            })
            .unwrap();
        TestServer { server, wakes, seen }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{spawn, FrameLoop, TestServer};
    use super::*;
    use crate::api::http_client::{request, HttpResponse};

    const T: Duration = Duration::from_secs(5);

    fn answering() -> TestServer {
        spawn("", T, FrameLoop::Answer)
    }

    /// POST with `Content-Type: application/json` unless `extra` overrides it.
    fn post_raw(ts: &TestServer, raw: &[u8], extra: &[(&str, &str)]) -> HttpResponse {
        let mut headers: Vec<(&str, &str)> = Vec::new();
        if !extra.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) {
            headers.push(("Content-Type", "application/json"));
        }
        headers.extend_from_slice(extra);
        request("POST", &ts.url(), &headers, raw, T).expect("HTTP request")
    }

    fn post(ts: &TestServer, payload: Value) -> (u16, Value) {
        let r = post_raw(ts, payload.to_string().as_bytes(), &[]);
        (r.status, if r.body.is_empty() { Value::Null } else { r.json().unwrap() })
    }

    fn call(id: i64, method: &str, params: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
    }

    #[test]
    fn single_call_runs_on_the_frame_loop() {
        let ts = answering();
        let (status, reply) = post(&ts, call(1, "mode", json!({"m": "x"})));
        assert_eq!(status, 200);
        assert_eq!(reply, json!({"jsonrpc": "2.0", "id": 1, "result": {"mode": "x", "thread": "frame-loop"}}));
        assert_eq!(ts.wakes.load(Ordering::SeqCst), 1);
        let (_, reply) = post(&ts, json!({"jsonrpc": "2.0", "id": "s", "method": "add", "params": {"a": 40, "b": 2}}));
        assert_eq!(reply["result"], 42);
        assert_eq!(reply["id"], "s");
    }

    #[test]
    fn errors_use_json_rpc_codes() {
        let ts = answering();
        let (_, r) = post(&ts, call(2, "missing", json!({})));
        assert_eq!(r["error"]["code"], -32601);
        assert_eq!(r["error"]["message"], "Unknown command: missing");
        let (_, r) = post(&ts, call(3, "add", json!({"a": "x"})));
        assert_eq!(r["error"]["code"], -32602);
        let (_, r) = post(&ts, call(4, "boom", json!({})));
        assert_eq!(r["error"]["code"], -32000);
        assert!(r["error"]["message"].as_str().unwrap().contains("ZeroDivisionError"));
        let (_, r) = post(&ts, call(5, "mode", json!({"m": "z"})));
        assert_eq!(r["error"]["data"], json!({"available": ["x", "y"]}));
        let (_, r) = post(&ts, call(6, "add", json!([1, 2])));
        assert_eq!((r["error"]["code"].clone(), r["id"].clone()), (json!(-32602), json!(6)));
        let (_, r) = post(&ts, json!({"id": 7, "method": "add"}));
        assert_eq!((r["error"]["code"].clone(), r["id"].clone()), (json!(-32600), json!(7)));
        let (_, r) = post(&ts, json!({"jsonrpc": "2.0", "id": 8, "method": 5}));
        assert_eq!(r["error"]["code"], -32600);
        let (_, r) = post(&ts, json!("hello"));
        assert_eq!((r["error"]["code"].clone(), r["id"].clone()), (json!(-32600), Value::Null));
        // Unknown names and bad params never reach the frame loop.
        assert_eq!(ts.seen(), ["add", "boom", "mode"]);
    }

    #[test]
    fn notifications_run_but_get_no_body() {
        let ts = answering();
        let r = post_raw(&ts, br#"{"jsonrpc": "2.0", "method": "add", "params": {"a": 1}}"#, &[]);
        assert_eq!(r.status, 204);
        assert!(r.body.is_empty() && r.header("content-length").is_none());
        assert_eq!(ts.seen(), ["add"]);
        // A failing notification is silent too; "id": null is a request, not a notification.
        assert_eq!(post_raw(&ts, br#"{"jsonrpc": "2.0", "method": "boom"}"#, &[]).status, 204);
        let (status, r) = post(&ts, json!({"jsonrpc": "2.0", "id": null, "method": "add", "params": {"a": 1}}));
        assert_eq!((status, r["id"].clone(), r["result"].clone()), (200, Value::Null, json!(2)));
    }

    #[test]
    fn parse_errors_and_empty_bodies() {
        let ts = answering();
        let r = post_raw(&ts, b"{not json", &[]);
        assert_eq!(r.status, 200);
        let reply = r.json().unwrap();
        assert_eq!((reply["error"]["code"].clone(), reply["id"].clone()), (json!(-32700), Value::Null));
        let r = post_raw(&ts, b"", &[]);
        assert_eq!(r.json().unwrap()["error"]["code"], -32600);
    }

    #[test]
    fn batches_keep_order_and_drop_notifications() {
        let ts = answering();
        let (status, replies) = post(
            &ts,
            json!([
                call(1, "add", json!({"a": 1})),
                call(2, "commands.list", json!({})),
                {"jsonrpc": "2.0", "method": "add", "params": {"a": 5}},
                {"jsonrpc": "1.0", "id": 4, "method": "add"},
                call(5, "mode", json!({"m": "y"})),
            ]),
        );
        assert_eq!(status, 200);
        let replies = replies.as_array().unwrap();
        assert_eq!(replies.len(), 4);
        assert_eq!(replies[0]["result"], 2);
        let names: Vec<&str> =
            replies[1]["result"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["add", "boom", "mode", "shot"]);
        assert_eq!((replies[2]["id"].clone(), replies[2]["error"]["code"].clone()), (json!(4), json!(-32600)));
        assert_eq!(replies[3]["result"]["mode"], "y");
        assert_eq!(ts.seen(), ["add", "add", "mode"]);
        assert_eq!(ts.wakes.load(Ordering::SeqCst), 1, "one wake per batch");

        let r = post_raw(&ts, br#"[{"jsonrpc": "2.0", "method": "add", "params": {"a": 1}}]"#, &[]);
        assert_eq!(r.status, 204);
        let (_, r) = post(&ts, json!([]));
        assert_eq!((r["error"]["code"].clone(), r["error"]["message"].clone()), (json!(-32600), json!("Empty batch")));
    }

    #[test]
    fn commands_list_and_health_come_from_the_catalog() {
        let ts = answering();
        let (_, r) = post(&ts, call(1, "commands.list", Value::Null));
        assert_eq!(r["result"][0]["params"]["required"], json!(["a"]));
        let r = request("GET", &format!("{}/health", ts.base()), &[], b"", T).unwrap();
        assert_eq!((r.status, r.json().unwrap()), (200, json!({"ok": true, "commands": 4})));
        assert_eq!(r.header("content-type"), Some("application/json"));
        assert_eq!(request("GET", &format!("{}/health/", ts.base()), &[], b"", T).unwrap().status, 200);
        assert_eq!(ts.wakes.load(Ordering::SeqCst), 0, "answered without the frame loop");
        assert!(ts.seen().is_empty());

        assert_eq!(request("GET", &format!("{}/nope", ts.base()), &[], b"", T).unwrap().status, 404);
        let r =
            request("POST", &format!("{}/nope", ts.base()), &[("Content-Type", "application/json")], b"{}", T).unwrap();
        assert_eq!(r.status, 404);
        let r = request("POST", &format!("{}/", ts.base()), &[("Content-Type", "application/json")], b"[]", T).unwrap();
        assert_eq!(r.status, 200, "POST / works like /rpc");
        let r = request("PUT", &ts.url(), &[("Content-Type", "application/json")], b"{}", T).unwrap();
        assert_eq!((r.status, r.header("allow")), (405, Some("GET, POST")));
    }

    #[test]
    fn rejects_browser_style_requests() {
        let ts = answering();
        let body = call(1, "add", json!({"a": 1})).to_string();
        let port = ts.server.address().port();
        let localhost = format!("localhost:{port}");
        let v6 = format!("[::1]:{port}");
        let cases: &[(&[(&str, &str)], u16)] = &[
            (&[("Origin", "https://evil.example")], 403), // cross-site browser request
            (&[("Origin", "null")], 403),
            (&[("Host", "attacker.example:8765")], 403), // DNS rebinding
            (&[("Host", "")], 403),
            (&[("Content-Type", "text/plain")], 415), // a "simple" CORS request
            (&[("Content-Type", "application/x-www-form-urlencoded")], 415),
            (&[("Content-Type", "application/json; charset=utf-8")], 200),
            (&[("Host", localhost.as_str())], 200),
            (&[("Host", v6.as_str())], 200),
        ];
        for (headers, expected) in cases {
            let r = post_raw(&ts, body.as_bytes(), headers);
            assert_eq!(r.status, *expected, "{headers:?}");
            if *expected != 200 {
                assert!(r.json().unwrap()["error"].is_string());
            }
        }
        let r = request("POST", &ts.url(), &[], body.as_bytes(), T).unwrap();
        assert_eq!(r.status, 415, "no Content-Type");
        let r =
            request("GET", &format!("{}/health", ts.base()), &[("Origin", "https://evil.example")], b"", T).unwrap();
        assert_eq!(r.status, 403, "GET is checked too");
        assert_eq!(ts.seen(), ["add", "add", "add"]);
    }

    #[test]
    fn oversized_bodies_get_413() {
        let ts = answering();
        let big = vec![b' '; MAX_BODY + 1];
        let r = post_raw(&ts, &big, &[]);
        assert_eq!(r.status, 413);
        // A huge declared length is refused from the headers alone, without reading or allocating it.
        let started = Instant::now();
        let r = post_raw(&ts, b"", &[("Content-Length", "1099511627776")]);
        assert_eq!(r.status, 413);
        assert!(started.elapsed() < Duration::from_secs(2));
        let r = post_raw(&ts, b"", &[("Content-Length", "99999999999999999999999999")]);
        assert_eq!(r.status, 413);
        // Exactly the limit is fine (whitespace-padded JSON).
        let mut ok = call(1, "add", json!({"a": 1})).to_string().into_bytes();
        ok.resize(MAX_BODY, b' ');
        assert_eq!(post_raw(&ts, &ok, &[]).json().unwrap()["result"], 2);
    }

    #[test]
    fn chunked_bodies_and_expect_continue() {
        let ts = answering();
        let addr = ts.server.address();
        let raw = |bytes: &[u8]| -> String {
            let mut s = TcpStream::connect(addr).unwrap();
            s.set_read_timeout(Some(T)).unwrap();
            s.write_all(bytes).unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            out
        };
        let head = "POST /rpc HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n";
        let body = call(9, "add", json!({"a": 2})).to_string();
        let out =
            raw(format!("{head}Transfer-Encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n", body.len()).as_bytes());
        assert!(out.starts_with("HTTP/1.1 200 OK\r\n") && out.ends_with(r#""result":3}"#), "{out}");
        let chunk = "x".repeat(MAX_BODY / 2 + 1);
        let out = raw(format!(
            "{head}Transfer-Encoding: chunked\r\n\r\n{0:x}\r\n{chunk}\r\n{0:x}\r\n{chunk}\r\n0\r\n\r\n",
            chunk.len()
        )
        .as_bytes());
        assert!(out.starts_with("HTTP/1.1 413 "), "{}", &out[..40.min(out.len())]);
        let out = raw(format!("{head}Transfer-Encoding: gzip\r\n\r\n").as_bytes());
        assert!(out.starts_with("HTTP/1.1 400 "), "{out}");

        // Expect: 100-continue gets the interim response before the body is sent.
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(T)).unwrap();
        s.write_all(format!("{head}Expect: 100-continue\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes())
            .unwrap();
        let mut interim = [0u8; 25];
        s.read_exact(&mut interim).unwrap();
        assert_eq!(&interim, b"HTTP/1.1 100 Continue\r\n\r\n");
        s.write_all(body.as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 200 OK\r\n") && out.ends_with(r#""result":3}"#), "{out}");

        let out = raw(b"garbage\r\n\r\n");
        assert!(out.starts_with("HTTP/1.1 400 "), "{out}");
        let out = raw(format!("GET /health HTTP/1.1\r\nX: {}\r\n\r\n", "a".repeat(MAX_HEAD)).as_bytes());
        assert!(out.starts_with("HTTP/1.1 431 "), "{}", &out[..40.min(out.len())]);
    }

    #[test]
    fn token_is_required_when_configured() {
        let ts = spawn("s3cret", T, FrameLoop::Answer);
        let body = call(1, "commands.list", json!({})).to_string();
        assert_eq!(post_raw(&ts, body.as_bytes(), &[]).status, 403);
        assert_eq!(post_raw(&ts, body.as_bytes(), &[("Authorization", "Bearer wrong!")]).status, 403);
        assert_eq!(post_raw(&ts, body.as_bytes(), &[("Authorization", "Bearer s3cre")]).status, 403);
        assert_eq!(post_raw(&ts, body.as_bytes(), &[("Authorization", "s3cret")]).status, 403);
        let r = post_raw(&ts, body.as_bytes(), &[("Authorization", "Bearer s3cret")]);
        assert_eq!((r.status, r.json().unwrap()["result"].as_array().unwrap().len()), (200, 4));
        let health = format!("{}/health", ts.base());
        assert_eq!(request("GET", &health, &[], b"", T).unwrap().status, 403);
        assert_eq!(request("GET", &health, &[("Authorization", "Bearer s3cret")], b"", T).unwrap().status, 200);
    }

    #[test]
    fn non_loopback_bind_requires_a_token() {
        let (tx, _rx) = mpsc::channel();
        for host in ["0.0.0.0", "::", "192.168.1.10", "example.com"] {
            let cfg = ApiConfig { enabled: true, host: host.into(), port: 0, token: "  ".into() };
            let err = ApiServer::start(&cfg, testing::catalog(), tx.clone(), Arc::new(|| {})).err().expect(host);
            assert!(err.contains("non-loopback"), "{err}");
        }
        for host in ["127.0.0.1", "localhost", "[::1]", "::1"] {
            let cfg = ApiConfig { enabled: true, host: host.into(), port: 0, token: String::new() };
            match ApiServer::start(&cfg, testing::catalog(), tx.clone(), Arc::new(|| {})) {
                Ok(server) => server.stop(),
                // A host without IPv6 can't bind ::1; that is not a policy refusal.
                Err(e) => assert!(!e.contains("non-loopback") && host.contains(':'), "{host}: {e}"),
            }
        }
    }

    #[test]
    fn a_frozen_frame_loop_times_out() {
        let ts = spawn("", Duration::from_millis(200), FrameLoop::Frozen);
        let started = Instant::now();
        let (status, r) = post(&ts, call(1, "add", json!({"a": 1})));
        assert!(started.elapsed() >= Duration::from_millis(200));
        assert_eq!((status, r["error"]["code"].clone()), (200, json!(-32000)));
        assert!(r["error"]["message"].as_str().unwrap().starts_with("Timed out"));
        // In a batch, the first timeout fails the rest at once instead of waiting again for each.
        let started = Instant::now();
        let (_, r) = post(
            &ts,
            json!([call(1, "add", json!({"a": 1})), call(2, "add", json!({"a": 2})), call(3, "add", json!({"a": 3}))]),
        );
        let elapsed = started.elapsed();
        assert!(elapsed >= Duration::from_millis(200) && elapsed < Duration::from_millis(550), "{elapsed:?}");
        assert!(r.as_array().unwrap().iter().all(|r| r["error"]["code"] == -32000));
        // Locally answered methods still work.
        let (_, r) = post(&ts, call(4, "commands.list", json!({})));
        assert!(r["result"].is_array());
    }

    #[test]
    fn a_dropped_request_or_a_closed_loop_is_an_error() {
        let ts = spawn("", T, FrameLoop::Drop);
        let (_, r) = post(&ts, call(1, "add", json!({"a": 1})));
        assert_eq!(r["error"]["code"], -32000);
        assert!(r["error"]["message"].as_str().unwrap().contains("without replying"));

        let (tx, rx) = mpsc::channel();
        drop(rx);
        let cfg = ApiConfig { enabled: true, port: 0, ..ApiConfig::default() };
        let server = ApiServer::start(&cfg, testing::catalog(), tx, Arc::new(|| {})).unwrap();
        let body = call(1, "add", json!({"a": 1})).to_string();
        let r = request("POST", &server.url(), &[("Content-Type", "application/json")], body.as_bytes(), T).unwrap();
        assert_eq!(r.json().unwrap()["error"]["message"], "The app is shutting down");
    }

    #[test]
    fn stop_releases_the_port() {
        let ts = answering();
        let addr = ts.server.address();
        assert_eq!(post(&ts, call(1, "add", json!({"a": 1}))).1["result"], 2);
        ts.server.stop();
        assert!(TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_err());
        TcpListener::bind(addr).expect("port is free again");
    }

    #[test]
    fn host_names_and_tokens() {
        assert_eq!(host_name("[::1]:47265"), "::1");
        assert_eq!(host_name("LocalHost:80"), "localhost");
        assert_eq!(host_name("127.0.0.1"), "127.0.0.1");
        assert_eq!(host_name("::1"), "::1");
        assert_eq!(host_name("[::1"), "");
        for name in ["localhost", "127.0.0.1", "127.3.4.5", "::1"] {
            assert!(is_loopback_name(name), "{name}");
        }
        for name in ["", "0.0.0.0", "::", "localhost.evil.com", "10.0.0.1", "::ffff:8.8.8.8"] {
            assert!(!is_loopback_name(name), "{name}");
        }
        assert!(constant_time_eq(b"Bearer x", b"Bearer x"));
        assert!(!constant_time_eq(b"Bearer x", b"Bearer y"));
        assert!(!constant_time_eq(b"Bearer x", b"Bearer xx"));
        assert!(!constant_time_eq(b"", b"Bearer x"));
        assert!(
            is_json(Some("Application/JSON ; charset=utf-8")) && !is_json(Some("application/jsonp")) && !is_json(None)
        );
    }
}
