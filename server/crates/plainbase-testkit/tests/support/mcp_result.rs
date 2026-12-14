//! Tool result readers for MCP tests.

use serde_json::Value;

/// Read the first content block of a tool result as text.
#[track_caller]
pub fn text(result: &Value) -> &str {
    let first = &result["content"][0];
    assert_eq!(first["type"], "text", "tool result: {result}");
    first["text"]
        .as_str()
        .unwrap_or_else(|| panic!("tool result text is missing: {result}"))
}

/// A tool result reports failure only when its error flag is true.
#[must_use]
pub fn is_err(result: &Value) -> bool {
    result["isError"].as_bool() == Some(true)
}
