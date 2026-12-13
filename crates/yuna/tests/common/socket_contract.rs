//! The IPC socket's contract file, `tests/contracts/socket.json`
//! ([ADR-0181](../../../../docs/adr/0181-the-ipcs-contract-in-0-x-examples-checked-both-ways-a-protocol-revision.md)),
//! and the check every reply a test reads goes through: it has the keys and the JSON types of its
//! example. Shared by `contracts.rs`, which checks the file against the code, and the socket's
//! stories (`headless/socket.rs`), whose replies it checks.
//!
//! The file is written by hand: its diff is the contract's change. It holds the protocol
//! revision; `requests`, one example of each request, every field given; `minimal_requests`, one
//! of each kind that has optional fields, none of them given; and of each reply: `replies`, the
//! `ok` of each read and of the commands, by kind; `stream`, each message a subscription sends,
//! by its `kind`: `state`, a further page of `windows`, `synced`, `missed` and each event the
//! socket tells; `refusals`, a refused reply for each reason; `errors`, an error reply for each
//! reason.

use std::path::Path;

use serde_json::Value;

/// The contract file, read.
pub fn contract() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/contracts/socket.json");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{} cannot be read: {error}", path.display()));
    serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("{} is not JSON: {error}", path.display()))
}

/// Requires that `reply` has the shape the contract holds for it: an `ok` reply that of
/// `replies[kind]`; a refused or an error reply that of the example of its reason, whatever
/// `kind`.
pub fn assert_reply_held(kind: &str, reply: &Value) {
    let contract = contract();
    let reason = |told: &Value| told.get("reason").cloned().unwrap_or(Value::Null);
    let example = if reply.get("ok").is_some() {
        contract["replies"].get(kind).cloned()
    } else if let Some(refused) = reply.get("refused") {
        example_of_reason(&contract["refusals"], "refused", &reason(refused))
    } else if let Some(error) = reply.get("error") {
        example_of_reason(&contract["errors"], "error", &reason(error))
    } else {
        None
    };
    let Some(example) = example else {
        panic!("the contract holds no example of {kind}'s reply {reply}");
    };
    if let Err(problems) = same_shape(&example, reply) {
        panic!(
            "{kind}'s reply differs from the contract (tests/contracts/socket.json):\n{}\n\
             reply: {reply}\nexample: {example}",
            problems.join("\n")
        );
    }
}

/// Requires that `message`, one a subscription sent, has the shape the contract's `stream`
/// holds for its `kind`.
pub fn assert_message_held(message: &Value) {
    let contract = contract();
    let kind = message.get("kind").cloned().unwrap_or(Value::Null);
    let Some(example) = example_of_kind(&contract, &kind) else {
        panic!("the contract's stream holds no message of kind {kind}: {message}");
    };
    if let Err(problems) = same_shape(&example, message) {
        panic!(
            "a subscription's {kind} differs from the contract (tests/contracts/socket.json):\n\
             {}\nmessage: {message}\nexample: {example}",
            problems.join("\n")
        );
    }
}

/// The example of the contract's `stream` whose `kind` is `kind`.
fn example_of_kind(contract: &Value, kind: &Value) -> Option<Value> {
    contract["stream"]
        .as_array()?
        .iter()
        .find(|example| example["kind"] == *kind)
        .cloned()
}

/// The example of `examples`, a list of replies under `key`, whose reason is `reason`.
pub fn example_of_reason(examples: &Value, key: &str, reason: &Value) -> Option<Value> {
    examples
        .as_array()?
        .iter()
        .find(|example| example[key]["reason"] == *reason)
        .cloned()
}

/// Whether `actual` has `example`'s shape, and where it differs: an object has the same keys,
/// none missing, none more; an array's elements each have its first element's shape; a number is
/// an integer, or a float, as the example's is; a string and a boolean are such. A null on
/// either side matches any value: a field that may be null is given its type by an example of
/// its value, and is unchecked when the example is null.
pub fn same_shape(example: &Value, actual: &Value) -> Result<(), Vec<String>> {
    let mut problems = Vec::new();
    compare(example, actual, "", &mut problems);
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems)
    }
}

fn compare(example: &Value, actual: &Value, at: &str, problems: &mut Vec<String>) {
    match (example, actual) {
        (Value::Null, _) | (_, Value::Null) => {}
        (Value::Object(example), Value::Object(actual)) => {
            for key in example.keys().filter(|key| !actual.contains_key(*key)) {
                problems.push(format!("{at}.{key} is missing"));
            }
            for key in actual.keys().filter(|key| !example.contains_key(*key)) {
                problems.push(format!("{at}.{key} is not in the contract"));
            }
            for (key, value) in example {
                if let Some(given) = actual.get(key) {
                    compare(value, given, &format!("{at}.{key}"), problems);
                }
            }
        }
        (Value::Array(example), Value::Array(actual)) => {
            if let Some(first) = example.first() {
                for (index, given) in actual.iter().enumerate() {
                    compare(first, given, &format!("{at}[{index}]"), problems);
                }
            }
        }
        (Value::Number(example), Value::Number(actual)) => {
            if example.is_f64() != actual.is_f64() {
                problems.push(format!(
                    "{at} is {actual}, where the contract has {example}"
                ));
            }
        }
        (Value::String(_), Value::String(_)) | (Value::Bool(_), Value::Bool(_)) => {}
        (example, actual) => {
            problems.push(format!(
                "{at} is {actual}, of another type than the contract's {example}"
            ));
        }
    }
}
