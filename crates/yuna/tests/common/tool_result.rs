//! A tool's result as the tests read it. Yuna gives a result's JSON once, as the text block of
//! `content`, never as `structuredContent`
//! ([ADR-0178](../../../../docs/adr/0178-a-tools-result-given-once-in-content.md)): these parse
//! it, and fail a test whose result has `structuredContent` or a text that is not an object.

use serde_json::{Value, json};

/// `result`, a `tools/call`'s result, with its JSON parsed under `json` when it did not fail.
pub fn with_json(mut result: Value) -> Value {
    if result["isError"] != json!(true) {
        result["json"] = result_json(&result);
    } else {
        assert!(
            result.get("structuredContent").is_none(),
            "a result gives its JSON once, in content: {result}"
        );
    }
    result
}

/// The JSON object of `result`, a `tools/call`'s result that did not fail.
pub fn result_json(result: &Value) -> Value {
    assert!(
        result.get("structuredContent").is_none(),
        "a result gives its JSON once, in content: {result}"
    );
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("a result without a text block: {result}"));
    let parsed: Value = serde_json::from_str(text)
        .unwrap_or_else(|error| panic!("a result's text is not JSON ({error}): {result}"));
    assert!(parsed.is_object(), "a result's JSON is an object: {result}");
    parsed
}
