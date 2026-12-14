//! Receipt tests for MC-29 JSON-RPC pre-dispatch validation.
//!
//! A valid call passes, an id-less `tools/call` is refused with `-32600`
//! before dispatch, and a call naming an unknown tool is refused with
//! `-32602`. Both `validate` and the `run` gate are exercised.

use memnoth::jsonrpc_validate::{INVALID_PARAMS, INVALID_REQUEST, Value, run, validate};

#[test]
fn valid_tool_call_passes_validation_and_run() {
    assert_eq!(validate("tools/call", true, true), Ok(()));

    let value = Value::tool_call("vault.store", true, true);
    assert_eq!(run(&value), Ok(value));
}

#[test]
fn id_less_tool_call_is_refused_with_invalid_request() {
    let error = validate("tools/call", false, true).expect_err("id-less call must be refused");
    assert_eq!(error.0, INVALID_REQUEST);
    assert_eq!(error.0, -32600);

    let value = Value::tool_call("vault.store", false, true);
    let error = run(&value).expect_err("id-less call must not reach dispatch");
    assert_eq!(error.0, -32600);
}

#[test]
fn unknown_tool_is_refused_with_invalid_params() {
    let error = validate("tools/call", true, false).expect_err("unknown tool must be refused");
    assert_eq!(error.0, INVALID_PARAMS);
    assert_eq!(error.0, -32602);
    assert!(error.1.contains("unknown tool"), "{error:?}");

    let value = Value::tool_call("vault.no_such_tool", true, false);
    let error = run(&value).expect_err("unknown tool must not reach dispatch");
    assert_eq!(error.0, -32602);
}
