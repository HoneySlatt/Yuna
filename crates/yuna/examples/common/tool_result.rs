//! A tool's result as the measures read it: Yuna gives its JSON once, as the text block of
//! `content` ([ADR-0178](../../../../docs/adr/0178-a-tools-result-given-once-in-content.md)).

use serde_json::Value;

/// The JSON object of `result`, a `tools/call`'s result that did not fail.
pub fn result_json(result: &Value) -> Result<Value, String> {
    let text = result["content"][0]["text"]
        .as_str()
        .ok_or_else(|| format!("a result without a text block: {result}"))?;
    serde_json::from_str(text)
        .map_err(|error| format!("a result's text is not JSON ({error}): {result}"))
}
