//! `backstep mcp`: a Model Context Protocol server, so that AI agents can
//! debug a recording: ask for the interrupt and fault timeline, who wrote
//! a variable, the machine state anywhere, and step or run forwards and
//! backwards (see `docs/MCP.md` and `docs/adr/0018-mcp-server.md`).
//!
//! The transport is stdio: one JSON-RPC 2.0 message per line. The server
//! speaks both eras of the protocol:
//!
//! - **2026-07-28** (modern): every request carries its protocol version
//!   and the client's capabilities in `_meta`; `server/discover` describes
//!   the server; there is no handshake.
//! - **2025-11-25, 2025-06-18, 2025-03-26 and 2024-11-05** (legacy): an
//!   `initialize` request picks the version for the rest of the process.
//!
//! The tools are in [`tools`]; they keep no state the client has to track
//! (every call names its recording and position), which is what the
//! modern protocol asks of servers.

pub mod session;
pub mod tools;

use std::io::{BufRead, Write};
use std::path::PathBuf;

use serde_json::{json, Map, Value};

/// The protocol versions with per-request metadata, newest first.
pub const MODERN_VERSIONS: &[&str] = &["2026-07-28"];
/// The protocol versions with an `initialize` handshake, newest first.
pub const LEGACY_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const META_SERVER: &str = "io.modelcontextprotocol/serverInfo";

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const UNSUPPORTED_VERSION: i64 = -32022;

const INSTRUCTIONS: &str = "Backstep replays a recording of microcontroller firmware (Cortex-M) \
    instruction for instruction, so you can debug what really ran, forwards and backwards. A \
    position is the number of instructions executed since the recording's start; the state at a \
    position never changes. Start with recording_summary, then list_events (kind: faults) for \
    crashes, why_variable for a variable with a wrong value, and get_state, step and run to move \
    through the recording. Variables are C expressions on globals (g_rx.limit, buf[3]); locations \
    are functions, file.c:line or addresses.";

/// Where a request came from: which era, and for the legacy one which
/// version was agreed.
#[derive(Clone, Copy)]
enum Era {
    Modern,
    Legacy(&'static str),
}

impl Era {
    /// Tool titles and structured results came with 2025-06-18; tool
    /// annotations with 2025-03-26.
    fn has_structured(self) -> bool {
        match self {
            Era::Modern => true,
            Era::Legacy(v) => v >= "2025-06-18",
        }
    }

    fn has_annotations(self) -> bool {
        match self {
            Era::Modern => true,
            Era::Legacy(v) => v >= "2025-03-26",
        }
    }
}

/// A protocol error: a JSON-RPC error response.
struct Failure {
    code: i64,
    message: String,
    data: Option<Value>,
}

fn failure(code: i64, message: impl Into<String>) -> Failure {
    Failure {
        code,
        message: message.into(),
        data: None,
    }
}

/// The MCP server.
pub struct Server {
    tools: tools::Tools,
    /// The version an `initialize` agreed, if one came.
    legacy: Option<&'static str>,
}

impl Server {
    /// A server whose tools default to `elf` and `recording` when a call
    /// names none, and replay at most `max_instructions`.
    #[must_use]
    pub fn new(elf: Option<PathBuf>, recording: Option<PathBuf>, max_instructions: u64) -> Self {
        Server {
            tools: tools::Tools::new(elf, recording, max_instructions),
            legacy: None,
        }
    }

    /// Serve until the input ends.
    ///
    /// # Errors
    /// Reading the input or writing the output.
    pub fn serve(&mut self, input: impl BufRead, mut output: impl Write) -> std::io::Result<()> {
        for line in input.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            if let Some(reply) = self.handle_line(&line) {
                writeln!(output, "{reply}")?;
                output.flush()?;
            }
        }
        Ok(())
    }

    /// The reply to one line of input, if it needs one.
    pub fn handle_line(&mut self, line: &str) -> Option<String> {
        let reply = match serde_json::from_str::<Value>(line) {
            Err(e) => Some(error_response(
                Value::Null,
                &failure(PARSE_ERROR, format!("not JSON: {e}")),
            )),
            Ok(Value::Array(batch)) if batch.is_empty() => Some(error_response(
                Value::Null,
                &failure(INVALID_REQUEST, "an empty batch"),
            )),
            Ok(Value::Array(batch)) => {
                let replies: Vec<Value> =
                    batch.into_iter().filter_map(|m| self.handle(m)).collect();
                (!replies.is_empty()).then_some(Value::Array(replies))
            }
            Ok(message) => self.handle(message),
        };
        reply.map(|r| r.to_string())
    }

    /// The reply to one message, if it needs one.
    fn handle(&mut self, message: Value) -> Option<Value> {
        let Value::Object(m) = message else {
            return Some(error_response(
                Value::Null,
                &failure(INVALID_REQUEST, "a message is a JSON object"),
            ));
        };
        let id = m.get("id").cloned();
        let method = m.get("method").and_then(Value::as_str);
        let Some(method) =
            method.filter(|_| m.get("jsonrpc").and_then(Value::as_str) == Some("2.0"))
        else {
            // A response (the server sends no requests) needs no reply.
            if m.contains_key("result") || m.contains_key("error") {
                return None;
            }
            return Some(error_response(
                id.unwrap_or(Value::Null),
                &failure(
                    INVALID_REQUEST,
                    "not a JSON-RPC 2.0 request: jsonrpc \"2.0\" and a method",
                ),
            ));
        };
        let empty = Map::new();
        let params = match m.get("params") {
            None => &empty,
            Some(Value::Object(p)) => p,
            Some(_) => {
                return id.map(|id| {
                    error_response(id, &failure(INVALID_PARAMS, "params must be an object"))
                });
            }
        };
        // A notification gets no reply. notifications/initialized needs
        // nothing; a request finishes before the next message is read, so
        // notifications/cancelled has nothing left to cancel.
        let id = id?;
        if !(id.is_string() || id.is_number()) {
            return Some(error_response(
                Value::Null,
                &failure(INVALID_REQUEST, "an id is a string or an integer"),
            ));
        }
        Some(match self.request(method, params) {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(f) => error_response(id, &f),
        })
    }

    fn request(&mut self, method: &str, params: &Map<String, Value>) -> Result<Value, Failure> {
        let meta = params.get("_meta").and_then(Value::as_object);
        let modern_version = meta.and_then(|m| m.get(META_VERSION));
        let era = match modern_version {
            Some(v) => {
                let v = v.as_str().unwrap_or_default();
                if !MODERN_VERSIONS.contains(&v) {
                    return Err(Failure {
                        code: UNSUPPORTED_VERSION,
                        message: "Unsupported protocol version".into(),
                        data: Some(json!({"supported": MODERN_VERSIONS, "requested": v})),
                    });
                }
                if !meta
                    .and_then(|m| m.get(META_CAPABILITIES))
                    .is_some_and(Value::is_object)
                {
                    return Err(failure(
                        INVALID_PARAMS,
                        format!("_meta[{META_CAPABILITIES:?}] is required"),
                    ));
                }
                Era::Modern
            }
            None => match method {
                "initialize" => return Ok(self.initialize(params)),
                "ping" => return Ok(json!({})),
                "server/discover" => {
                    return Err(failure(
                        INVALID_PARAMS,
                        format!("_meta[{META_VERSION:?}] is required (this server speaks {MODERN_VERSIONS:?})"),
                    ));
                }
                _ => match self.legacy {
                    Some(v) => Era::Legacy(v),
                    None => {
                        return Err(failure(
                            INVALID_REQUEST,
                            format!(
                                "send initialize first (protocol {LEGACY_VERSIONS:?}), or give \
                                 _meta[{META_VERSION:?}] on every request (protocol {MODERN_VERSIONS:?})"
                            ),
                        ));
                    }
                },
            },
        };
        let mut result = match (method, era) {
            ("server/discover", Era::Modern) => json!({
                "supportedVersions": MODERN_VERSIONS,
                "capabilities": capabilities(),
                "instructions": INSTRUCTIONS,
            }),
            ("ping", _) => json!({}),
            ("tools/list", _) => json!({"tools": tool_list(era)}),
            ("tools/call", _) => self.call(params, era)?,
            _ => return Err(failure(METHOD_NOT_FOUND, format!("no method {method:?}"))),
        };
        if let (Era::Modern, Value::Object(r)) = (era, &mut result) {
            r.insert("resultType".into(), json!("complete"));
            r.insert("_meta".into(), json!({META_SERVER: server_info()}));
        }
        Ok(result)
    }

    fn initialize(&mut self, params: &Map<String, Value>) -> Value {
        let asked = params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let version = LEGACY_VERSIONS
            .iter()
            .find(|v| **v == asked)
            .copied()
            .unwrap_or(LEGACY_VERSIONS[0]);
        self.legacy = Some(version);
        json!({
            "protocolVersion": version,
            "capabilities": capabilities(),
            "serverInfo": server_info(),
            "instructions": INSTRUCTIONS,
        })
    }

    fn call(&mut self, params: &Map<String, Value>, era: Era) -> Result<Value, Failure> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| failure(INVALID_PARAMS, "tools/call: name is required"))?;
        let empty = Map::new();
        let args = match params.get("arguments") {
            None | Some(Value::Null) => &empty,
            Some(Value::Object(a)) => a,
            Some(_) => {
                return Err(failure(
                    INVALID_PARAMS,
                    "tools/call: arguments must be an object",
                ))
            }
        };
        let outcome = self
            .tools
            .call(name, args)
            .ok_or_else(|| failure(INVALID_PARAMS, format!("Unknown tool: {name}")))?;
        Ok(match outcome {
            tools::Outcome::Ok(v) => {
                let mut r =
                    json!({"content": [{"type": "text", "text": v.to_string()}], "isError": false});
                if era.has_structured() {
                    r["structuredContent"] = v;
                }
                r
            }
            tools::Outcome::Error(e) => {
                json!({"content": [{"type": "text", "text": e}], "isError": true})
            }
        })
    }
}

fn capabilities() -> Value {
    json!({"tools": {"listChanged": false}})
}

fn server_info() -> Value {
    json!({"name": "backstep", "title": "Backstep", "version": env!("CARGO_PKG_VERSION")})
}

fn tool_list(era: Era) -> Vec<Value> {
    tools::list()
        .into_iter()
        .map(|t| {
            let mut v =
                json!({"name": t.name, "description": t.description, "inputSchema": t.input});
            if era.has_structured() {
                v["title"] = json!(t.title);
                v["outputSchema"] = t.output;
            }
            if era.has_annotations() {
                v["annotations"] = json!({
                    "title": t.title,
                    "readOnlyHint": true,
                    "destructiveHint": false,
                    "idempotentHint": true,
                    "openWorldHint": false,
                });
            }
            v
        })
        .collect()
}

fn error_response(id: Value, f: &Failure) -> Value {
    #![allow(clippy::needless_pass_by_value)] // called with fresh values
    let mut error = json!({"code": f.code, "message": f.message});
    if let Some(d) = &f.data {
        error["data"] = d.clone();
    }
    json!({"jsonrpc": "2.0", "id": id, "error": error})
}
