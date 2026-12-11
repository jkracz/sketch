//! MCP server: AI agents read and edit the canvas of the running app.
//!
//! Modeled on Paper's MCP server (behaviour notes in `analysis/paper-mcp.md`): the app serves
//! MCP over streamable HTTP on loopback, and `sketch-rs-mcp` bridges stdio clients to it. Tool
//! calls are handed to the thread that owns the editor, so every change goes through the
//! normal transaction / undo path and repaints the window.
//!
//! * [`server`]: the rmcp HTTP service (runs on its own Tokio thread).
//! * [`exec`]: runs one tool call against a [`exec::Host`] (the app, or a headless session).
//! * [`layers`]: layer commands (lock, group, flip, align...); [`layer_css`]: style keys for
//!   layer properties CSS has no name for.
//! * [`library`]: the personal library and Excalidraw import.
//! * [`vectors`]: booleans, path points, text ranges, arrow edits and pencil strokes.
//! * [`tools`]: tool names, descriptions and schemas; [`css`] and [`html`]: the style and
//!   markup mapping used by `write_html` / `update_styles`.
//! * [`svg_colors`]: binds the colors in inline `<svg>` markup to tokens.
//! * [`pages`] and [`projects`]: page, project, trash and unpublish tools, each module with
//!   its own definitions and handlers.

// A panic here takes down the app on a bad agent request. Return an error instead.
#![warn(clippy::unwrap_used)]

pub mod css;
pub mod exec;
pub mod html;
mod layer_css;
mod layers;
pub mod library;
pub mod pages;
pub mod projects;
pub mod server;
pub mod styles;
mod svg_colors;
pub mod tools;
pub mod vectors;

/// Paper uses 29979; Sketch listens next door so both apps can run side by side.
pub const DEFAULT_PORT: u16 = 29_980;
pub const ENDPOINT: &str = "/mcp";

/// The port to serve on / connect to: `$SKETCH_RS_MCP_PORT` (or `$PAPER_RS_MCP_PORT`), else
/// [`DEFAULT_PORT`].
pub fn port() -> u16 {
    crate::env_var("MCP_PORT")
        .and_then(|p| p.to_str()?.trim().parse().ok())
        .unwrap_or(DEFAULT_PORT)
}

pub fn url(port: u16) -> String {
    format!("http://127.0.0.1:{port}{ENDPOINT}")
}

/// One piece of tool output.
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    Text(String),
    Image { data: Vec<u8>, mime: String },
}

pub type ToolResult = Result<Vec<Out>, String>;

/// The MCP session a call came from: one agent per session, named by its client.
#[derive(Debug, Clone, PartialEq)]
pub struct Caller {
    pub agent: crate::agents::AgentId,
    /// `clientInfo.name` from the client's handshake.
    pub client: Option<String>,
}

/// Internal call name sent when a session ends, so its agent drops off the canvas.
pub const SESSION_ENDED: &str = "\0session_ended";

/// A tool call travelling from the HTTP thread to the editor thread.
pub struct Call {
    pub name: String,
    pub args: serde_json::Value,
    pub caller: Option<Caller>,
    pub reply: tokio::sync::oneshot::Sender<ToolResult>,
}

/// Run calls arriving on `rx` against a host until every sender is gone. For hosts that
/// own their editor on a plain thread (tests, headless use); the app drains its channel
/// from the event loop instead.
pub fn serve_host(host: &mut dyn exec::Host, rx: std::sync::mpsc::Receiver<Call>) {
    let start = std::time::Instant::now();
    while let Ok(call) = rx.recv() {
        let now = start.elapsed().as_secs_f64() * 1000.0;
        let r = exec::call_as(host, call.caller.as_ref(), now, &call.name, &call.args);
        let _ = call.reply.send(r);
    }
}
