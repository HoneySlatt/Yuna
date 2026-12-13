//! The costs checked against serde_json's own output, the reply written whole, for the worst
//! characters and for random texts and values; the budget of records; and the backstop at its
//! edge.

use proptest::prelude::*;
use serde_json::{Value, json};

use super::*;
use crate::mcp::protocol::{INVALID_PARAMS, Revision};
use crate::mcp::tools::ToolResult;

/// The bytes serde_json writes for `value`.
fn written(value: &Value) -> usize {
    serde_json::to_vec(value).expect("a value serialises").len()
}

/// A reply's line read back.
fn read_back(line: &str) -> Value {
    serde_json::from_str(line).expect("a reply is a JSON line")
}

/// What the text block of a result holding `json` takes in its reply's line, its quotes apart,
/// measured: the reply's line, less the same reply's whose text block is empty.
fn measured_text_block(json: &Value) -> usize {
    let line = ToolResult::done(json.clone()).into_line(json!(1), Revision::Modern);
    let mut empty = read_back(&line);
    empty["result"]["content"][0]["text"] = json!("");
    line.len() - written(&empty)
}

/// What `text` takes in the line as a string of a result's JSON, its quotes apart, measured:
/// the text block of `{"s": text}` less that of `{"s": ""}`.
fn measured_string(text: &str) -> usize {
    measured_text_block(&json!({ "s": text })) - measured_text_block(&json!({ "s": "" }))
}

/// Texts that cost the most, or that a cost might get wrong: every ASCII character, the
/// characters JSON escapes, U+2028 and U+2029 that JavaScript would, U+FFFD, characters of 2, 3
/// and 4 bytes, and invalid UTF-8 made lossy.
fn worst_texts() -> Vec<String> {
    let mut texts: Vec<String> = (0..=0x7F_u8)
        .map(|byte| char::from(byte).to_string())
        .collect();
    texts.push((0..=0x7F_u8).map(char::from).collect());
    for text in [
        "\"",
        "\\",
        "\u{2028}",
        "\u{2029}",
        "\u{FFFD}",
        "é",
        "€",
        "😀",
        "\u{10FFFF}",
        "\u{7F}",
        "\u{1b}[31mred\u{1b}[0m",
        "",
        "\"\\\"\\",
        "\u{0}\u{1f}\u{8}\u{c}",
    ] {
        texts.push(text.to_owned());
    }
    let invalid: &[&[u8]] = &[
        &[0xFF],
        &[0xC3],
        &[0xC3, 0x28],
        &[0xED, 0xA0, 0x80],
        &[0xF0, 0x9F, 0x98],
        &[0xF0, 0x9F, 0x98, 0x80, 0x80, 0xBF],
        &[b'a', 0x80, b'"', 0xFE, b'\\', 0x01],
    ];
    for bytes in invalid {
        texts.push(String::from_utf8_lossy(bytes).into_owned());
    }
    texts
}

#[test]
fn each_character_costs_what_the_line_takes() {
    for byte in 0..=0x7F_u8 {
        let character = char::from(byte);
        let expected = match character {
            '"' | '\\' => 4,
            '\u{8}' | '\t' | '\n' | '\u{c}' | '\r' => 3,
            '\0'..='\u{1f}' => 7,
            _ => 1,
        };
        assert_eq!(char_cost(character), expected, "{byte:#04x}");
        assert_eq!(
            measured_string(&character.to_string()),
            expected,
            "{byte:#04x}"
        );
    }
    for character in ['\u{2028}', '\u{FFFD}', 'é', '😀', '\u{10FFFF}', '\u{80}'] {
        assert_eq!(char_cost(character), character.len_utf8(), "{character:?}");
        assert_eq!(
            measured_string(&character.to_string()),
            character.len_utf8()
        );
    }
}

#[test]
fn string_and_text_block_costs_are_the_lines_for_the_worst_texts() {
    for text in worst_texts() {
        assert_eq!(string_cost(&text), measured_string(&text), "{text:?}");
        let value = json!({ text.clone(): [text.clone(), { "k": text, "n": -1.5 }] });
        assert_eq!(
            text_block_cost(&value),
            measured_text_block(&value),
            "{value}"
        );
        // The result's JSON holds no control character: serde_json escapes them all.
        assert!(
            !value.to_string().bytes().any(|byte| byte < 0x20),
            "{value}"
        );
    }
    let numbers = json!([
        u64::MAX,
        i64::MIN,
        1.0e300,
        -0.0,
        0.1,
        null,
        true,
        false,
        {},
        []
    ]);
    assert_eq!(text_block_cost(&numbers), measured_text_block(&numbers));
}

/// A character that a cost might get wrong, more often than chance gives it.
fn hard_character() -> impl Strategy<Value = char> {
    prop_oneof![
        3 => proptest::char::range('\0', '\u{7f}'),
        1 => Just('"'),
        1 => Just('\\'),
        1 => Just('\u{2028}'),
        1 => Just('\u{FFFD}'),
        1 => Just('😀'),
        2 => any::<char>(),
    ]
}

fn hard_text() -> impl Strategy<Value = String> {
    proptest::collection::vec(hard_character(), 0..64).prop_map(|chars| chars.into_iter().collect())
}

/// A JSON value of hard texts, nested.
fn hard_value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        hard_text().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        any::<u64>().prop_map(Value::from),
        any::<f64>().prop_map(|number| json!(number)),
        any::<bool>().prop_map(Value::from),
        Just(Value::Null),
    ];
    leaf.prop_recursive(3, 32, 6, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..6).prop_map(Value::Array),
            proptest::collection::btree_map(hard_text(), inner, 0..6)
                .prop_map(|map| Value::Object(map.into_iter().collect())),
        ]
    })
}

proptest! {
    #[test]
    fn a_random_texts_cost_is_the_lines(text in hard_text()) {
        prop_assert_eq!(string_cost(&text), measured_string(&text));
        let summed: usize = text.chars().map(char_cost).sum();
        prop_assert_eq!(summed, string_cost(&text));
    }

    #[test]
    fn a_random_values_cost_is_the_lines(value in hard_value()) {
        prop_assert_eq!(text_block_cost(&value), measured_text_block(&value));
    }

    #[test]
    fn invalid_utf_8_made_lossy_costs_what_the_line_takes(
        bytes in proptest::collection::vec(any::<u8>(), 0..64)
    ) {
        let text = String::from_utf8_lossy(&bytes);
        prop_assert_eq!(string_cost(&text), measured_string(&text));
    }
}

#[test]
fn a_reply_at_the_bound_goes_and_one_byte_more_is_replaced_by_a_failure() {
    let id = json!("call-7");
    for (revision, extra) in [
        (Revision::Modern, 0),
        (Revision::Modern, 1),
        (Revision::Legacy, 0),
        (Revision::Legacy, 1),
    ] {
        let empty = ToolResult::done(json!({ "a": "" }))
            .into_line(id.clone(), revision)
            .len()
            + 1;
        let filler = "x".repeat(MAX_REPLY - empty + extra);
        let line = ToolResult::done(json!({ "a": filler })).into_line(id.clone(), revision);
        let reply = read_back(&line);
        if extra == 0 {
            assert_eq!(line.len() + 1, MAX_REPLY);
            assert_eq!(reply["result"]["isError"], json!(false));
            continue;
        }
        assert_eq!(reply["id"], id);
        assert_eq!(reply["result"]["isError"], json!(true), "{revision:?}");
        assert_eq!(
            reply["result"].get("resultType").is_some(),
            revision == Revision::Modern
        );
        let text = reply["result"]["content"][0]["text"]
            .as_str()
            .expect("a reason");
        assert!(text.contains(&(MAX_REPLY + 1).to_string()), "{text}");
        assert!(text.contains(&MAX_REPLY.to_string()), "{text}");
        assert!(
            text.contains("max_bytes") && text.contains("limit"),
            "{text}"
        );
        assert!(line.len() + 1 < 1_000, "{}", line.len() + 1);
    }
    // An image past it, too: the failure has none.
    let image = read_back(
        &ToolResult::done_with_image(json!({}), "A".repeat(MAX_REPLY))
            .into_line(json!(3), Revision::Modern),
    );
    assert_eq!(image["result"]["isError"], json!(true));
    assert_eq!(image["result"]["content"].as_array().map(Vec::len), Some(1));
}

#[test]
fn an_error_past_the_bound_is_replaced_by_a_short_one_of_its_id_and_code() {
    let huge = RpcError {
        code: INVALID_PARAMS,
        message: "\u{1}".repeat(MAX_REPLY / 6),
        data: Some(json!(["x"])),
    };
    let id = json!(9);
    let line = bounded_line(protocol::error_response(id.clone(), &huge));
    let reply = read_back(&line);
    assert_eq!(reply["id"], id);
    assert_eq!(reply["error"]["code"], json!(INVALID_PARAMS));
    assert!(reply["error"].get("data").is_none(), "{reply}");
    let message = reply["error"]["message"].as_str().expect("a message");
    assert!(message.contains(&MAX_REPLY.to_string()), "{message}");
    assert!(line.len() + 1 < 1_000);
    // A result that is not a tool's, past it: -32603.
    let result = protocol::response(json!("r"), json!({ "tools": "y".repeat(MAX_REPLY) }));
    let replaced = read_back(&bounded_line(result));
    assert_eq!(
        (replaced["id"].clone(), replaced["error"]["code"].clone()),
        (json!("r"), json!(protocol::INTERNAL_ERROR))
    );
    // Within it, a reply goes as it is.
    let small = protocol::error_response(
        json!(1),
        &RpcError {
            code: INVALID_PARAMS,
            message: "no".to_owned(),
            data: None,
        },
    );
    assert_eq!(bounded_line(small.clone()), small.to_string());
    // The line is serde_json's own, which the count of a value follows.
    assert_eq!(json_length(&small), written(&small));
}

#[test]
fn a_budget_takes_records_while_they_fit_and_always_the_first() {
    let mut budget = TextBudget::new(100);
    assert!(budget.take(MAX_TEXT_REPLY - 200));
    assert!(budget.take(100));
    // At MAX_TEXT_REPLY exactly; one byte more does not fit, and nothing after it does, so
    // that a reply's records stop in their order.
    assert!(!budget.take(1));
    assert!(!budget.take(0));
    // A reply's first record is taken, whatever it costs: the backstop fails it past MAX_REPLY.
    let mut first = TextBudget::new(10);
    assert!(first.take(MAX_TEXT_REPLY * 3));
    assert!(!first.take(1));

    let records: Vec<Value> = (0..10)
        .map(|n| json!({ "n": n, "s": "x".repeat(300_000) }))
        .collect();
    let one = text_block_cost(&records[0]);
    let mut budget = TextBudget::new(2);
    let (given, left_out) = budget.take_list(records.clone().into_iter());
    assert_eq!((given.len(), left_out), (3, 7));
    assert_eq!(given[..], records[..3]);
    assert!(2 + 3 * one + 2 <= MAX_TEXT_REPLY);
    assert!(2 + 4 * one + 3 > MAX_TEXT_REPLY);
    // The text block of what was given is what the budget counted.
    assert_eq!(text_block_cost(&Value::Array(given)), 2 + 3 * one + 2);
    // A list after the one cut gives nothing, records that would fit included: all left out.
    let small: Vec<Value> = (0..5).map(|n| json!(n)).collect();
    assert_eq!(budget.take_list(small.clone().into_iter()), (Vec::new(), 5));
    // A list after one given whole goes on in the room left.
    let mut budget = TextBudget::new(2);
    assert_eq!(
        budget.take_list(small[..2].iter().cloned()),
        (small[..2].to_vec(), 0)
    );
    let (given, left_out) = budget.take_list(records.clone().into_iter());
    assert_eq!((given.len(), left_out), (3, 7));
}

/// `take_list` asks its records one by one and none past the first it leaves out: a reply's
/// records left out are never made.
#[test]
fn a_budget_makes_no_record_past_the_cut() {
    let made = std::cell::Cell::new(0);
    let records = (0..10).map(|n| {
        made.set(made.get() + 1);
        json!({ "n": n, "s": "x".repeat(400_000) })
    });
    let (given, left_out) = TextBudget::new(2).take_list(records);
    assert_eq!((given.len(), left_out), (2, 8));
    assert_eq!(made.get(), 3);
}
