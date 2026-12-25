//! MCP (Model Context Protocol) stdio bridge: ditherGL's commands as tools.
//!
//! It forwards each tool call to a running app's JSON-RPC API, so start the app with the API
//! enabled first (`dithergl --api`). Register it with an MCP client, for example:
//!
//! ```text
//! claude mcp add dithergl -- dithergl mcp
//! ```
//!
//! Options: `--url` (default `http://127.0.0.1:47265/rpc`) and `--token`, or the environment
//! variables `DITHERGL_API_URL` and `DITHERGL_API_TOKEN` (the Python names `MODERN_DITHER_API_*`
//! work too; without a URL, `DITHERGL_API_PORT` picks the port). Implements the stdio transport
//! (newline-delimited JSON-RPC) with `initialize`, `ping`, `tools/list` and `tools/call`.
//! Logs must go to stderr: stdout carries the protocol.

use std::io::{self, BufRead, ErrorKind, Write};
use std::time::Duration;

use dither_kernel::{json, Error, Value};

use super::http_client;

/// Protocol versions this bridge speaks, newest first.
pub const SUPPORTED_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
pub const DEFAULT_URL: &str = "http://127.0.0.1:47265/rpc";
/// How long one forwarded call may take (the server's own reply timeout is 10 s).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const INSTRUCTIONS: &str = "Controls a running ditherGL window (retro dithering and CRT/VHS effects). \
                            Call get_state first; use screenshot to see results.";
const USAGE: &str = "Usage: dithergl mcp [--url URL] [--token TOKEN]

MCP stdio server that exposes a running ditherGL's control API as tools.
  --url URL      JSON-RPC endpoint (default http://127.0.0.1:47265/rpc; env DITHERGL_API_URL)
  --token TOKEN  bearer token, if the app has one (env DITHERGL_API_TOKEN)";

/// Something that runs a control API command: the HTTP client, or a fake in tests.
pub trait Rpc {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, Error>;
}

/// JSON-RPC over HTTP to a running app.
pub struct RpcClient {
    url: String,
    token: Option<String>,
    timeout: Duration,
    next_id: u64,
}

impl RpcClient {
    pub fn new(url: impl Into<String>, token: Option<String>) -> Self {
        Self { url: url.into(), token: token.filter(|t| !t.is_empty()), timeout: DEFAULT_TIMEOUT, next_id: 0 }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    fn transport_error(&self, e: io::Error) -> Error {
        match e.kind() {
            ErrorKind::InvalidInput => Error::failed(format!("Bad API URL {}: {e}", self.url)),
            ErrorKind::TimedOut | ErrorKind::WouldBlock => {
                Error::failed(format!("ditherGL at {} did not answer within {:?}", self.url, self.timeout))
            }
            ErrorKind::InvalidData | ErrorKind::FileTooLarge => {
                Error::failed(format!("Bad reply from {}: {e}", self.url))
            }
            _ => Error::failed(format!(
                "ditherGL is not reachable at {}. Start it with the API enabled: dithergl --api \
                 (or DITHERGL_API_ENABLED=1)",
                self.url
            )),
        }
    }
}

impl Rpc for RpcClient {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, Error> {
        self.next_id += 1;
        let body = json!({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params}).to_string();
        let auth = self.token.as_ref().map(|t| format!("Bearer {t}"));
        let mut headers = vec![("Content-Type", "application/json")];
        if let Some(auth) = &auth {
            headers.push(("Authorization", auth));
        }
        let resp = http_client::request("POST", &self.url, &headers, body.as_bytes(), self.timeout)
            .map_err(|e| self.transport_error(e))?;
        if !(200..300).contains(&resp.status) {
            return Err(Error::failed(format!("HTTP {}: {}", resp.status, String::from_utf8_lossy(&resp.body))));
        }
        if resp.body.is_empty() {
            return Ok(Value::Null);
        }
        let reply = resp.json().map_err(|e| Error::failed(format!("Bad reply from {}: {e}", self.url)))?;
        if let Some(err) = reply.get("error") {
            let code =
                err.get("code").and_then(Value::as_i64).and_then(|c| i32::try_from(c).ok()).unwrap_or(Error::FAILED);
            let mut e = Error::new(code, err.get("message").and_then(Value::as_str).unwrap_or("error"));
            if let Some(data) = err.get("data").filter(|d| !d.is_null()) {
                e = e.with_data(data.clone());
            }
            return Err(e);
        }
        Ok(reply.get("result").cloned().unwrap_or(Value::Null))
    }
}

/// MCP content blocks for a command result; screenshots (`{"mime": "image/...", "data": ...}`)
/// become an image block plus their metadata as text.
pub fn content_for(result: &Value) -> Vec<Value> {
    if let (Some(fields), Some(mime)) = (result.as_object(), result.get("mime").and_then(Value::as_str)) {
        if let (true, Some(data)) = (mime.starts_with("image/"), fields.get("data")) {
            let meta: serde_json::Map<String, Value> =
                fields.iter().filter(|(k, _)| *k != "data").map(|(k, v)| (k.clone(), v.clone())).collect();
            return vec![
                json!({"type": "image", "data": data, "mimeType": mime}),
                json!({"type": "text", "text": Value::Object(meta).to_string()}),
            ];
        }
    }
    let text = serde_json::to_string_pretty(result).unwrap_or_else(|_| result.to_string());
    vec![json!({"type": "text", "text": text})]
}

fn tool_for(command: &Value) -> Option<Value> {
    let name = command.get("name")?.as_str()?;
    Some(json!({
        "name": name,
        "description": command.get("description").and_then(Value::as_str).unwrap_or(""),
        "inputSchema": command.get("params").filter(|p| p.is_object()).cloned().unwrap_or_else(|| json!({"type": "object"})),
        "annotations": {"readOnlyHint": !command.get("mutates").and_then(Value::as_bool).unwrap_or(true)},
    }))
}

/// The MCP server side: turns MCP requests into control API calls.
pub struct McpBridge<C: Rpc = RpcClient> {
    client: C,
}

impl<C: Rpc> McpBridge<C> {
    pub fn new(client: C) -> Self {
        Self { client }
    }

    /// The reply to one message (or batch), or `None` for notifications, responses and junk.
    pub fn handle(&mut self, msg: &Value) -> Option<Value> {
        match msg {
            Value::Array(batch) => {
                let replies: Vec<Value> = batch.iter().filter_map(|m| self.handle_one(m)).collect();
                (!replies.is_empty()).then_some(Value::Array(replies))
            }
            msg => self.handle_one(msg),
        }
    }

    fn handle_one(&mut self, msg: &Value) -> Option<Value> {
        let msg = msg.as_object()?;
        let method = msg.get("method")?; // no method: a response; this server sends no requests
        let id = msg.get("id")?.clone(); // no id: a notification (e.g. notifications/initialized)
        let params = msg.get("params").filter(|p| !p.is_null()).cloned().unwrap_or_else(|| json!({}));
        Some(match self.dispatch(method.as_str().unwrap_or(""), &params) {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e.to_json()}),
        })
    }

    fn dispatch(&mut self, method: &str, params: &Value) -> Result<Value, Error> {
        match method {
            "initialize" => {
                let requested = params.get("protocolVersion").and_then(Value::as_str);
                let version = requested.filter(|v| SUPPORTED_VERSIONS.contains(v)).unwrap_or(SUPPORTED_VERSIONS[0]);
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {"name": "dithergl", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": INSTRUCTIONS,
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => {
                let commands = self.client.call("commands.list", json!({}))?;
                let tools: Vec<Value> =
                    commands.as_array().map(|c| c.iter().filter_map(tool_for).collect()).unwrap_or_default();
                Ok(json!({"tools": tools}))
            }
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let arguments = params.get("arguments").filter(|a| !a.is_null()).cloned().unwrap_or_else(|| json!({}));
                // A failed tool is reported to the model as a tool result, not as a protocol error.
                Ok(match self.client.call(name, arguments) {
                    Ok(result) => json!({"content": content_for(&result), "isError": false}),
                    Err(e) => {
                        let text = match &e.data {
                            None => e.message.clone(),
                            Some(data) => format!("{}\n{data}", e.message),
                        };
                        json!({"content": [{"type": "text", "text": text}], "isError": true})
                    }
                })
            }
            _ => Err(Error::not_found(format!("Method not found: {method}"))),
        }
    }
}

/// Runs the stdio transport until `input` ends: one JSON message per line in, one per line out.
pub fn serve<C: Rpc>(bridge: &mut McpBridge<C>, mut input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let reply = match serde_json::from_slice::<Value>(&line) {
            Ok(msg) => bridge.handle(&msg),
            Err(_) => Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "Parse error"}})),
        };
        if let Some(reply) = reply {
            let mut text = reply.to_string();
            text.push('\n');
            output.write_all(text.as_bytes())?;
            output.flush()?;
        }
    }
}

/// Where the bridge sends calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpOptions {
    pub url: String,
    pub token: Option<String>,
}

/// Options from `args` (after the `mcp` subcommand), then the environment via `env`.
/// `Ok(None)`: help was asked for.
pub fn parse_args(args: &[String], env: impl Fn(&str) -> Option<String>) -> Result<Option<McpOptions>, String> {
    let var = |name: &str| {
        env(&format!("DITHERGL_{name}"))
            .or_else(|| env(&format!("MODERN_DITHER_{name}")))
            .filter(|v| !v.trim().is_empty())
    };
    let (mut url, mut token) = (None, None);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let (key, inline) = match arg.split_once('=') {
            Some((k, v)) if k.starts_with("--") => (k, Some(v.to_string())),
            _ => (arg.as_str(), None),
        };
        let slot = match key {
            "-h" | "--help" => return Ok(None),
            "--url" => &mut url,
            "--token" => &mut token,
            other => return Err(format!("unknown argument: {other}")),
        };
        *slot = Some(match inline {
            Some(v) => v,
            None => it.next().cloned().ok_or_else(|| format!("{key} needs a value"))?,
        });
    }
    let url = url.or_else(|| var("API_URL")).unwrap_or_else(|| {
        match var("API_PORT").and_then(|p| p.trim().parse::<u16>().ok()) {
            Some(port) => format!("http://127.0.0.1:{port}/rpc"),
            None => DEFAULT_URL.to_string(),
        }
    });
    http_client::parse_url(&url)?;
    let token = token.or_else(|| var("API_TOKEN")).filter(|t| !t.is_empty());
    Ok(Some(McpOptions { url, token }))
}

/// Entry point for `dithergl mcp ...`; `args` are the options after `mcp`. Returns the exit code.
pub fn mcp_main(args: &[String]) -> i32 {
    let opts = match parse_args(args, |name| std::env::var(name).ok()) {
        Ok(Some(opts)) => opts,
        Ok(None) => {
            println!("{USAGE}");
            return 0;
        }
        Err(msg) => {
            eprintln!("dithergl mcp: {msg}\n\n{USAGE}");
            return 2;
        }
    };
    let mut bridge = McpBridge::new(RpcClient::new(opts.url, opts.token));
    let stdin = io::stdin();
    let stdout = io::stdout();
    match serve(&mut bridge, stdin.lock(), stdout.lock()) {
        Ok(()) => 0,
        Err(e) if e.kind() == ErrorKind::BrokenPipe => 0, // the client went away
        Err(e) => {
            eprintln!("dithergl mcp: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::server::testing::{spawn, FrameLoop, TestServer};
    use super::*;
    use std::collections::HashMap;
    use std::net::TcpListener;

    fn bridge_for(ts: &TestServer, token: Option<&str>) -> McpBridge {
        McpBridge::new(RpcClient::new(ts.url(), token.map(str::to_owned)).with_timeout(Duration::from_secs(5)))
    }

    fn req(id: i64, method: &str, params: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
    }

    fn result(bridge: &mut McpBridge, msg: Value) -> Value {
        let reply = bridge.handle(&msg).expect("a reply");
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"].clone()
    }

    #[test]
    fn initialize_negotiates_the_version() {
        let mut bridge = McpBridge::new(RpcClient::new("http://127.0.0.1:9/rpc", None));
        let r = result(&mut bridge, req(1, "initialize", json!({"protocolVersion": "2025-03-26"})));
        assert_eq!(r["protocolVersion"], "2025-03-26");
        assert_eq!(r["capabilities"], json!({"tools": {"listChanged": false}}));
        assert_eq!(r["serverInfo"]["name"], "dithergl");
        let r = result(&mut bridge, req(2, "initialize", json!({"protocolVersion": "1999-01-01"})));
        assert_eq!(r["protocolVersion"], "2025-06-18");
        let r = result(&mut bridge, json!({"jsonrpc": "2.0", "id": 3, "method": "initialize"}));
        assert_eq!(r["protocolVersion"], "2025-06-18");
        assert!(bridge.handle(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).is_none());
        assert!(bridge.handle(&json!({"jsonrpc": "2.0", "id": 9, "result": {}})).is_none(), "responses are ignored");
        assert_eq!(result(&mut bridge, req(4, "ping", Value::Null)), json!({}));
        let r = bridge.handle(&req(5, "resources/list", json!({}))).unwrap();
        assert_eq!(r["error"]["code"], -32601);
    }

    #[test]
    fn tools_list_and_call_round_trip_through_the_server() {
        let ts = spawn("", Duration::from_secs(5), FrameLoop::Answer);
        let mut bridge = bridge_for(&ts, None);
        let tools = result(&mut bridge, req(1, "tools/list", json!({})))["tools"].clone();
        let tools: HashMap<&str, &Value> =
            tools.as_array().unwrap().iter().map(|t| (t["name"].as_str().unwrap(), t)).collect();
        assert_eq!(tools.len(), 4);
        let add = tools["add"];
        assert_eq!(add["description"], "Add two numbers");
        assert_eq!(add["inputSchema"]["properties"]["a"], json!({"type": "integer"}));
        assert_eq!(add["inputSchema"]["required"], json!(["a"]));
        assert_eq!(add["annotations"]["readOnlyHint"], true);
        assert_eq!(tools["mode"]["annotations"]["readOnlyHint"], false);

        let r = result(&mut bridge, req(2, "tools/call", json!({"name": "add", "arguments": {"a": 40, "b": 2}})));
        assert_eq!(r["isError"], false);
        assert_eq!(serde_json::from_str::<Value>(r["content"][0]["text"].as_str().unwrap()).unwrap(), 42);

        let r = result(&mut bridge, req(3, "tools/call", json!({"name": "mode", "arguments": {"m": "bad"}})));
        assert_eq!(r["isError"], true);
        let text = r["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("must be one of") && text.contains(r#"{"available":["x","y"]}"#), "{text}");

        let r = result(&mut bridge, req(4, "tools/call", json!({"name": "shot"})));
        assert_eq!(r["content"][0], json!({"type": "image", "data": "iVBORw0KGgo=", "mimeType": "image/png"}));
        let meta: Value = serde_json::from_str(r["content"][1]["text"].as_str().unwrap()).unwrap();
        assert_eq!(meta, json!({"mime": "image/png", "width": 2, "height": 1}));

        let r = result(&mut bridge, req(5, "tools/call", json!({"name": "warp_drive", "arguments": null})));
        assert_eq!(r["isError"], true);
        assert_eq!(r["content"][0]["text"], "Unknown command: warp_drive");

        let r = result(&mut bridge, req(6, "tools/call", json!({"name": "mode", "arguments": {"m": "y"}})));
        let state: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(state, json!({"mode": "y", "thread": "frame-loop"}));
        assert_eq!(ts.seen(), ["add", "mode", "shot", "mode"]);
    }

    #[test]
    fn token_is_sent_when_configured() {
        let ts = spawn("s3cret", Duration::from_secs(5), FrameLoop::Answer);
        let r = result(
            &mut bridge_for(&ts, Some("s3cret")),
            req(1, "tools/call", json!({"name": "add", "arguments": {"a": 1}})),
        );
        assert_eq!((r["isError"].clone(), r["content"][0]["text"].clone()), (json!(false), json!("2")));
        let r = bridge_for(&ts, None).handle(&req(2, "tools/list", json!({}))).unwrap();
        assert_eq!(r["error"]["code"], -32000);
        assert!(r["error"]["message"].as_str().unwrap().starts_with("HTTP 403"), "{r}");
    }

    #[test]
    fn an_unreachable_app_is_reported() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut bridge = McpBridge::new(RpcClient::new(format!("http://127.0.0.1:{port}/rpc"), None));
        let r = bridge.handle(&req(1, "tools/list", json!({}))).unwrap();
        assert_eq!(r["error"]["code"], -32000);
        assert!(r["error"]["message"].as_str().unwrap().contains("not reachable"), "{r}");
        let r = result(&mut bridge, req(2, "tools/call", json!({"name": "get_state"})));
        assert_eq!(r["isError"], true);
    }

    #[test]
    fn stdio_loop() {
        let ts = spawn("", Duration::from_secs(5), FrameLoop::Answer);
        let input = [
            json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}).to_string(),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
            "garbage".into(),
            "   ".into(),
            json!({"jsonrpc": "2.0", "id": 2, "method": "nope"}).to_string(),
            json!([req(3, "tools/call", json!({"name": "add", "arguments": {"a": 1}})), {"jsonrpc": "2.0", "method": "x"}])
                .to_string(),
            format!("{}\r", req(4, "ping", json!({}))),
        ]
        .join("\n");
        let mut out = Vec::new();
        serve(&mut bridge_for(&ts, None), input.as_bytes(), &mut out).unwrap();
        let replies: Vec<Value> =
            String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(replies.len(), 5);
        assert_eq!(replies[0], json!({"jsonrpc": "2.0", "id": 1, "result": {}}));
        assert_eq!(replies[1]["error"]["code"], -32700);
        assert_eq!(replies[2]["error"]["code"], -32601);
        assert_eq!(replies[3][0]["result"]["content"][0]["text"], "2");
        assert_eq!(replies[4]["id"], 4);
    }

    #[test]
    fn args_and_environment() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let no_env = |_: &str| None;
        let parsed = parse_args(&args(&[]), no_env).unwrap().unwrap();
        assert_eq!(parsed, McpOptions { url: DEFAULT_URL.into(), token: None });
        let parsed = parse_args(&args(&["--url", "http://localhost:1/rpc", "--token=t"]), no_env).unwrap().unwrap();
        assert_eq!(parsed, McpOptions { url: "http://localhost:1/rpc".into(), token: Some("t".into()) });

        let env = |name: &str| match name {
            "MODERN_DITHER_API_URL" => Some("http://127.0.0.1:2/rpc".to_string()),
            "DITHERGL_API_TOKEN" => Some("env-token".to_string()),
            _ => None,
        };
        let parsed = parse_args(&args(&[]), env).unwrap().unwrap();
        assert_eq!(parsed, McpOptions { url: "http://127.0.0.1:2/rpc".into(), token: Some("env-token".into()) });
        let parsed = parse_args(&args(&["--token", "cli"]), env).unwrap().unwrap();
        assert_eq!(parsed.token.as_deref(), Some("cli"));
        let port_env = |name: &str| (name == "DITHERGL_API_PORT").then(|| "5000".to_string());
        assert_eq!(parse_args(&args(&[]), port_env).unwrap().unwrap().url, "http://127.0.0.1:5000/rpc");

        assert_eq!(parse_args(&args(&["--help"]), no_env).unwrap(), None);
        assert!(parse_args(&args(&["--url"]), no_env).is_err());
        assert!(parse_args(&args(&["--bogus"]), no_env).is_err());
        assert!(parse_args(&args(&["--url", "https://x/rpc"]), no_env).is_err());
    }
}
