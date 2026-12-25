//! Control API transports (native): JSON-RPC 2.0 over HTTP and the MCP stdio bridge.
//!
//! The server never touches application state. It validates the HTTP layer, then hands each
//! call to the frame loop as an [`ApiRequest`]; the host runs it through the kernel (or itself,
//! for `screenshot`) and sends exactly one reply.

use dither_kernel::{Error, Value};

/// One call from a transport, answered on `reply` by the frame loop.
pub struct ApiRequest {
    pub method: String,
    pub params: Value,
    pub reply: std::sync::mpsc::Sender<Result<Value, Error>>,
}

/// Server settings (`api` section of the config; env `DITHERGL_API_*`).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ApiConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub token: String,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self { enabled: false, host: "127.0.0.1".into(), port: 47265, token: String::new() }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub mod http_client;
#[cfg(not(target_arch = "wasm32"))]
pub mod mcp;
#[cfg(not(target_arch = "wasm32"))]
pub mod server;

#[cfg(not(target_arch = "wasm32"))]
pub use mcp::mcp_main;
#[cfg(not(target_arch = "wasm32"))]
pub use server::ApiServer;
