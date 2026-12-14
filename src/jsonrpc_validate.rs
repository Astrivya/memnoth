//! Wave-6 MC-29 — JSON-RPC pre-dispatch validation.
//!
//! A request is validated before it is dispatched, and a failed validation is
//! never dispatched. The refusal is structured: a JSON-RPC error code plus a
//! message, returned to the caller to send back instead of a result.
//!
//! Format errors are `-32600` (Invalid Request). In particular, a mutating
//! `tools/call` without a request id is refused: an id-less call cannot be
//! answered, so dispatching it would run a mutation silently. Read methods
//! are held to the same rule — only `notifications/*`, which by definition
//! carry no id and expect no response, may omit one.
//!
//! An unknown tool named by a `tools/call` is `-32602` (Invalid Params).
//! The structural check runs first, so a request that is both id-less and
//! addressed to an unknown tool reports `-32600`, not `-32602`.

/// JSON-RPC Invalid Request: the request object itself is malformed.
pub const INVALID_REQUEST: i64 = -32600;

/// JSON-RPC Invalid Params: the named tool does not exist.
pub const INVALID_PARAMS: i64 = -32602;

/// The mutating method whose id-less form must never be dispatched.
pub const TOOLS_CALL: &str = "tools/call";

/// The request envelope [`run`] validates.
///
/// This is the extracted shape validation needs — method, id presence, and
/// for `tools/call` the tool name and whether that tool is known — with no
/// transport, I/O, clock or dispatch of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Value {
    /// The JSON-RPC method, for example `tools/call` or `tools/list`.
    pub method: String,
    /// Whether the request carries an id.
    pub has_id: bool,
    /// The tool named by a `tools/call`, when the method names one.
    pub tool: Option<String>,
    /// Whether [`Self::tool`] is a known tool. Only consulted for
    /// `tools/call`; ignored for every other method.
    pub known_tool: bool,
}

impl Value {
    /// Build an envelope for a method that names no tool.
    pub fn new(method: impl Into<String>, has_id: bool) -> Self {
        Self {
            method: method.into(),
            has_id,
            tool: None,
            known_tool: false,
        }
    }

    /// Build an envelope for a `tools/call` naming `tool`.
    pub fn tool_call(tool: impl Into<String>, has_id: bool, known_tool: bool) -> Self {
        Self {
            method: TOOLS_CALL.to_string(),
            has_id,
            tool: Some(tool.into()),
            known_tool,
        }
    }
}

/// Whether `method` mutates state and therefore must never run id-less.
///
/// `tools/call` is the mutating method validation guards: without an id its
/// outcome cannot be reported back, so it is refused before dispatch.
pub fn is_mutating(method: &str) -> bool {
    method == TOOLS_CALL
}

/// Whether `method` is a notification: defined to carry no id and to expect
/// no response, so it is the one kind of message allowed to omit an id.
pub fn is_notification(method: &str) -> bool {
    method.starts_with("notifications/")
}

/// Validate a request before dispatch.
///
/// Refuses, in order:
///
/// * a missing or blank method with `-32600`;
/// * a missing id on any non-notification method — mutating `tools/call`
///   included — with `-32600`;
/// * a `tools/call` naming an unknown tool with `-32602`.
///
/// On success the caller may dispatch; on failure it must return the
/// structured `(code, message)` error instead of dispatching anything.
pub fn validate(method: &str, has_id: bool, known_tool: bool) -> Result<(), (i64, String)> {
    if method.trim().is_empty() {
        return Err((
            INVALID_REQUEST,
            "invalid request: missing method".to_string(),
        ));
    }
    if !has_id && !is_notification(method) {
        return Err((
            INVALID_REQUEST,
            format!("invalid request: '{method}' requires a request id"),
        ));
    }
    if is_mutating(method) && !known_tool {
        return Err((INVALID_PARAMS, "invalid params: unknown tool".to_string()));
    }
    Ok(())
}

/// Pre-dispatch gate for a request envelope.
///
/// Runs [`validate`] before anything is dispatched. A valid envelope is
/// returned unchanged for the caller to dispatch; an invalid one returns its
/// structured `(code, message)` error and must not be dispatched.
pub fn run(value: &Value) -> Result<Value, (i64, String)> {
    validate(&value.method, value.has_id, value.known_tool)?;
    Ok(value.clone())
}
