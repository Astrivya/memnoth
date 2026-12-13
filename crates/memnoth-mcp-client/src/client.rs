//! The client: discovery, a cached tool list, and calls.
//!
//! Three decisions worth stating, because each one is a place clients usually go wrong:
//!
//! * **Discovery is fast-path first, standard second.** `connect` tries memnoth's stateless
//!   `server/discover`; a server that does not speak it falls back to the standard
//!   `initialize` → `notifications/initialized` → `tools/list` lifecycle. The version the server
//!   names during negotiation is carried on every later request.
//! * **`tools/list` is read to exhaustion.** A `nextCursor` that is not followed is silent data
//!   loss, and a model that cannot see the tool cannot call it.
//! * **Definitions are cached for the connection.** The list is stable per session by design; a
//!   server that changes it mid-session is asking the client to re-list on every call, which is
//!   bytes on every turn. `refresh_tools` exists for the case where someone knows better.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::protocol;
use crate::transport::Transport;

/// How many pages of `tools/list` this client will follow before deciding the server is looping.
pub const MAX_TOOL_PAGES: usize = 50;

/// What the server said about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerInfo {
    pub name: String,
    pub version: String,
    /// The revision the server actually speaks, which may differ from the one requested.
    pub protocol: String,
}

/// One tool, as the server described it.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolInfo {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    /// The server's `annotations.readOnlyHint`: `Some(true)` read-only,
    /// `Some(false)` may mutate, `None` the server did not say.
    pub read_only_hint: Option<bool>,
    /// The server's `annotations.destructiveHint`: `Some(true)` destructive,
    /// `Some(false)` not destructive, `None` the server did not say.
    pub destructive_hint: Option<bool>,
    /// The server's `annotations.idempotentHint`: `Some(true)` idempotent,
    /// `Some(false)` not idempotent, `None` the server did not say.
    pub idempotent_hint: Option<bool>,
    /// The server's `annotations.openWorldHint`: `Some(true)` reaches out to
    /// an open world, `Some(false)` does not, `None` the server did not say.
    pub open_world_hint: Option<bool>,
}

impl ToolInfo {
    fn from_wire(value: &Value) -> Option<Self> {
        Some(Self {
            name: value.get("name")?.as_str()?.to_string(),
            description: match value.get("description").and_then(Value::as_str) {
                Some(description) => description.to_string(),
                None => String::new(),
            },
            input_schema: match value.get("inputSchema") {
                Some(schema) => schema.clone(),
                // A tool with no schema takes no arguments; `{}` says that rather than failing
                // the whole list over one sloppy definition.
                None => Value::Object(serde_json::Map::new()),
            },
            read_only_hint: value
                .pointer("/annotations/readOnlyHint")
                .and_then(Value::as_bool),
            destructive_hint: value
                .pointer("/annotations/destructiveHint")
                .and_then(Value::as_bool),
            idempotent_hint: value
                .pointer("/annotations/idempotentHint")
                .and_then(Value::as_bool),
            open_world_hint: value
                .pointer("/annotations/openWorldHint")
                .and_then(Value::as_bool),
        })
    }
}

/// What a `tools/call` returned.
#[derive(Clone, Debug, PartialEq)]
pub struct CallOutcome {
    pub content: Vec<Value>,
    /// The server's own verdict. A tool that answers "that file does not exist" is not a transport
    /// failure, and a caller that treats it as one loses the server's explanation.
    pub is_error: bool,
}

impl CallOutcome {
    /// The text blocks joined, which is what a model reads.
    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter_map(|block| block.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub struct Client {
    transport: Box<dyn Transport>,
    next_id: u64,
    info: ServerInfo,
    tools: Option<Vec<ToolInfo>>,
    timeout: Duration,
    /// The revision to declare on every request. Initially the stateless
    /// revision; replaced by the server's answer to `initialize` on a legacy
    /// connection.
    protocol_version: String,
}

impl Client {
    /// Connect to a server: memnoth's stateless `server/discover` first, then
    /// the standard MCP lifecycle when that RPC is not available.
    pub fn connect(transport: Box<dyn Transport>, timeout: Duration) -> Result<Self> {
        let mut client = Self {
            transport,
            next_id: 1,
            info: ServerInfo::default(),
            tools: None,
            timeout,
            protocol_version: protocol::PROTOCOL_VERSION.to_string(),
        };
        let id = client.next_id();
        // The fast path is deliberately permissive about *why* it failed: a
        // missing method, a transport error or a version mismatch all mean the
        // same thing — try the standard handshake before declaring defeat.
        if let Ok(reply) = client.request(protocol::discover(id), "server/discover")
            && let Ok(result) = protocol::result_of(&reply)
        {
            let speaks_named = result
                .get("protocolVersions")
                .and_then(Value::as_array)
                .is_some_and(|versions| {
                    versions
                        .iter()
                        .any(|version| version.as_str() == Some(protocol::PROTOCOL_VERSION))
                });
            if speaks_named {
                client.info.protocol = protocol::PROTOCOL_VERSION.to_string();
                if let Some(server) = result.get("serverInfo") {
                    client.info.name = text_field(server, "name");
                    client.info.version = text_field(server, "version");
                }
                if client.info.name.is_empty() {
                    // A name is cosmetic; a working server is never refused over it.
                    client.info.name = client.address();
                }
                return Ok(client);
            }
        }
        client.connect_standard()?;
        Ok(client)
    }

    /// The fallback for a server that speaks the standard MCP lifecycle rather
    /// than memnoth's stateless discovery. `initialize` names the revision the
    /// server will actually speak; `tools/list` proves the handshake finished
    /// before a client is handed back.
    fn connect_standard(&mut self) -> Result<()> {
        let id = self.next_id();
        let reply = self.request(protocol::initialize(id), "initialize")?;
        let result = protocol::result_of(&reply)?;
        let negotiated = result
            .get("protocolVersion")
            .and_then(Value::as_str)
            .filter(|version| !version.trim().is_empty())
            .unwrap_or(protocol::NEGOTIATION_VERSION)
            .to_string();
        self.protocol_version = negotiated.clone();
        self.info.protocol = negotiated.clone();
        self.transport.set_protocol_version(&negotiated);
        if let Some(server) = result.get("serverInfo") {
            self.info.name = text_field(server, "name");
            self.info.version = text_field(server, "version");
        }
        if self.info.name.is_empty() {
            self.info.name = self.address();
        }
        // Notifications are acknowledged by silence. `notify` is the only
        // correct path: `round_trip` would wait for a reply that never comes.
        let ready = protocol::initialized();
        self.transport.notify(&ready, self.timeout)?;
        // Verify the handshake with a real tools/list and keep its result: a
        // second identical call on the first `tools()` would be pure waste.
        let tools = self.fetch_tools()?;
        self.tools = Some(tools);
        Ok(())
    }

    /// The next request id. One counter per connection, so a reply can never be matched to the
    /// wrong request after an error.
    fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn request(&mut self, message: Value, what: &str) -> Result<Value> {
        let timeout = self.timeout;
        self.transport
            .round_trip(&message, timeout)
            .with_context(|| format!("{what} failed"))
    }

    pub fn server(&self) -> &ServerInfo {
        &self.info
    }

    pub fn address(&self) -> String {
        self.transport.describe()
    }

    pub fn stderr_tail(&self) -> Vec<String> {
        self.transport.stderr_tail()
    }

    /// The tool list, fetching it once per connection.
    pub fn tools(&mut self) -> Result<&[ToolInfo]> {
        if self.tools.is_none() {
            let tools = self.fetch_tools()?;
            self.tools = Some(tools);
        }
        match self.tools.as_deref() {
            Some(tools) => Ok(tools),
            None => bail!("the tool list vanished between assignment and read"),
        }
    }

    /// Re-read the list, discarding the cache.
    pub fn refresh_tools(&mut self) -> Result<&[ToolInfo]> {
        let tools = self.fetch_tools()?;
        self.tools = Some(tools);
        match self.tools.as_deref() {
            Some(tools) => Ok(tools),
            None => bail!("the tool list vanished between assignment and read"),
        }
    }

    fn fetch_tools(&mut self) -> Result<Vec<ToolInfo>> {
        let mut collected: Vec<ToolInfo> = Vec::new();
        let mut cursor: Option<String> = None;
        for _page in 0..MAX_TOOL_PAGES {
            let id = self.next_id();
            let reply = self.request(
                protocol::tools_list_version(id, cursor.as_deref(), &self.protocol_version),
                "tools/list",
            )?;
            let result = protocol::result_of(&reply)?;
            if let Some(tools) = result.get("tools").and_then(Value::as_array) {
                collected.extend(tools.iter().filter_map(ToolInfo::from_wire));
            }
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::to_string);
            if cursor.is_none() {
                return Ok(collected);
            }
        }
        bail!(
            "the server kept returning a nextCursor after {MAX_TOOL_PAGES} pages; refusing to loop"
        )
    }

    /// Call one tool. A JSON-RPC error is returned as an error here; a tool-level failure comes
    /// back as [`CallOutcome`] with `is_error` set, because those are different facts.
    pub fn call(&mut self, tool: &str, arguments: Value) -> Result<CallOutcome> {
        let id = self.next_id();
        let reply = self.request(
            protocol::tools_call_version(id, tool, arguments, &self.protocol_version),
            &format!("tools/call `{tool}`"),
        )?;
        let result = protocol::result_of(&reply)?;
        Ok(CallOutcome {
            content: match result.get("content").and_then(Value::as_array) {
                Some(blocks) => blocks.clone(),
                None => Vec::new(),
            },
            is_error: matches!(result.get("isError").and_then(Value::as_bool), Some(true)),
        })
    }
}

fn text_field(value: &Value, key: &str) -> String {
    match value.get(key).and_then(Value::as_str) {
        Some(text) => text.to_string(),
        None => String::new(),
    }
}
