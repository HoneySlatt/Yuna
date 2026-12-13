//! The bounds in bytes of `yuna mcp`'s replies, and what each part of a reply costs in its line
//! ([ADR-0179](../../../../../docs/adr/0179-replies-bounded-in-bytes-reserved-at-a-calls-start.md)).
//!
//! A tool's result is one text block of `content` holding its JSON
//! ([ADR-0178](../../../../../docs/adr/0178-a-tools-result-given-once-in-content.md)): serde_json
//! writes the JSON once, then writes it again as the text block's string in the reply's line.
//! serde_json escapes `"`, `\` and the control characters below U+0020, five of them in two
//! bytes (`\b`, `\t`, `\n`, `\f`, `\r`) and the others in six (`\u00XX`); it writes every other
//! character as it is, non-ASCII in UTF-8, U+2028 included. So the result's JSON holds no control
//! character, and its second writing adds one byte for each `"` and `\` in it
//! ([`text_block_cost`]); a string inside the result's JSON is escaped twice ([`string_cost`]).
//! The tests check both against serde_json's own output.
//!
//! Each tool bounds its reply by construction: the replies that list records stop at a record's
//! edge before their text block passes [`MAX_TEXT_REPLY`] ([`TextBudget`]), and what no argument
//! makes smaller is capped where it is made. [`bounded_line`] and
//! [`ToolResult::into_line`](super::ToolResult::into_line), which write each reply's line once,
//! are the backstop: a reply that would still pass [`MAX_REPLY`] is replaced by one that says so.
//! `docs/debt.md` names the replies that may reach it. What a call that waits reserves for its
//! answer is `reservations.rs`'s.

use std::io;

use serde_json::Value;

use crate::mcp::protocol::{self, RpcError};

/// The most bytes one JSON-RPC reply line may take, its newline included: 7 MiB, under the 8 MiB
/// past which Codex closes its connection, OpenCode's 16 MiB further
/// ([survey](../../../../../docs/survey.md#the-clients-on-the-wire)). A capture at its bound,
/// [`MAX_IMAGE_BYTES`](crate::mcp::MAX_IMAGE_BYTES) of base64, takes about 4.8 MiB. A reply that
/// would still pass it is replaced by one that says so (`bounded_line`,
/// `ToolResult::into_line`): the replies that `docs/debt.md` says may pass it, a `windows`
/// call with `colour` among them.
pub const MAX_REPLY: usize = 7 << 20;

/// The most bytes a result's text block may cost in its reply's line, for the replies that list
/// records and for `spawn log`'s text: 1 MiB, the most `spawn log` reads, some ten times what a
/// client gives its model of a result (about 100 KB,
/// [survey](../../../../../docs/survey.md#the-clients-on-the-wire)). Such a reply stops before
/// the record, or the character, that would pass it, and says where to read on.
pub const MAX_TEXT_REPLY: usize = 1 << 20;

/// What `json` costs, in bytes, as a result's text block in its reply's line, its quotes apart:
/// its JSON, plus one byte for each `"` and `\` in it, which the line escapes again. Exact, for
/// any value: the JSON holds no control character, which serde_json always escapes.
pub fn text_block_cost(json: &Value) -> usize {
    let mut cost = TextBlockCost(0);
    // serde_json fails only on its writer's error or a map's key that is not a string: a
    // `Value`'s keys are strings, and the counter never fails.
    let _ = serde_json::to_writer(&mut cost, json);
    cost.0
}

/// What `text` costs, in bytes, as a string inside a result's JSON, in its reply's line, its
/// quotes apart: escaped once in the JSON, then again in the text block, each character costs
/// 4 bytes for `"` and `\`, 3 for the five control characters JSON writes in two (`\b`, `\t`,
/// `\n`, `\f`, `\r`), 7 for every other below U+0020 (`\u00XX`, its `\` escaped), and its UTF-8
/// bytes for every other (`char_cost`).
pub fn string_cost(text: &str) -> usize {
    text.bytes().map(byte_cost).sum()
}

/// What `character` costs as part of a string inside a result's JSON, in its reply's line: what
/// [`string_cost`] adds for it.
pub fn char_cost(character: char) -> usize {
    if character.is_ascii() {
        byte_cost(character as u8)
    } else {
        character.len_utf8()
    }
}

/// What a byte of a string's UTF-8 costs in the line: a byte of a character past ASCII is
/// written as it is.
fn byte_cost(byte: u8) -> usize {
    match byte {
        b'"' | b'\\' => 4,
        0x08 | b'\t' | b'\n' | 0x0C | b'\r' => 3,
        0x00..=0x1F => 7,
        _ => 1,
    }
}

/// The bytes serde_json writes for `value`, in compact form, counted without being kept: a
/// request's id, which a reply echoes.
pub fn json_length(value: &Value) -> usize {
    let mut length = JsonLength(0);
    // As in `text_block_cost`: a `Value` always serialises, and the counter never fails.
    let _ = serde_json::to_writer(&mut length, value);
    length.0
}

/// The line of `reply`, a JSON-RPC reply that is not a tool's result, an error most often, its
/// newline apart, as it is queued, written once: `reply`'s within [`MAX_REPLY`], else an error's
/// of the same id and code, or -32603 for a result, whose short message gives its size and the
/// bound. No reply of Yuna's passes it: an error echoes a request's id and parts of its line,
/// escaped, which [`MAX_LINE`](crate::ipc::MAX_LINE) bounds to 1 MiB, and every other result is
/// Yuna's own and of a fixed size.
pub fn bounded_line(reply: Value) -> String {
    let line = reply.to_string();
    let length = line.len() + 1;
    if length <= MAX_REPLY {
        return line;
    }
    tracing::error!(
        bytes = length,
        bound = MAX_REPLY,
        "a reply passes the bound: replaced by an error"
    );
    let error = RpcError {
        code: reply["error"]["code"]
            .as_i64()
            .unwrap_or(protocol::INTERNAL_ERROR),
        message: too_long(length),
        data: None,
    };
    protocol::error_response(reply["id"].clone(), &error).to_string()
}

/// How an agent asks for a smaller reply, which each failure that replaces a reply too long
/// says: the arguments of Yuna's tools that make a reply smaller, `colour` among them, which a
/// `windows` call may need left out (`docs/debt.md`).
pub const HOW_TO_ASK_LESS: &str = "ask for less, a page with after and limit, fewer bytes with \
                                   max_bytes, a pid, window or app_id filter, or no colour";

/// What a reply that would take `length` bytes, past [`MAX_REPLY`], is replaced by: its size,
/// the bound, and how to ask less.
pub fn too_long(length: usize) -> String {
    format!(
        "the reply would take {length} bytes, more than the {MAX_REPLY} a reply may take: \
         {HOW_TO_ASK_LESS}"
    )
}

/// What a reply's text block may still cost, for the records it lists, cut at a record's edge:
/// records are taken in order while the text block stays within [`MAX_TEXT_REPLY`]. The first
/// that does not fit closes the budget: every later record is refused, of its list or of a later
/// one, even one that would fit, so that a reply's lists stop in their order and the records
/// left out are those after the cut. The reply's first record is always taken, so that a reply
/// cut by bytes always moves on; a record alone past [`MAX_REPLY`] then makes the backstop's
/// failure, which says how to ask less.
#[derive(Debug)]
pub struct TextBudget {
    /// What the text block costs so far.
    cost: usize,
    /// Whether a record was taken.
    taken: bool,
    /// Whether a record was refused: every later one is then.
    closed: bool,
}

impl TextBudget {
    /// The budget of a reply whose text block costs `base` without its records: the reply with
    /// its lists empty and its numbers at their widest.
    pub fn new(base: usize) -> TextBudget {
        TextBudget {
            cost: base,
            taken: false,
            closed: false,
        }
    }

    /// Takes a record that costs `cost` in the text block, the comma before it included, when it
    /// fits and no record was refused before it; says whether it did.
    pub fn take(&mut self, cost: usize) -> bool {
        let total = self.cost.saturating_add(cost);
        if self.closed || (total > MAX_TEXT_REPLY && self.taken) {
            self.closed = true;
            return false;
        }
        self.cost = total;
        self.taken = true;
        true
    }

    /// The records of one list of the reply, in order, as many as fit, and how many were left
    /// out: the list stops at the first that does not fit, and a list after it gives none. No
    /// record past the first left out is asked of `records`, which may make each when asked.
    pub fn take_list(
        &mut self,
        records: impl ExactSizeIterator<Item = Value>,
    ) -> (Vec<Value>, usize) {
        let total = records.len();
        let mut given = Vec::new();
        for record in records {
            let comma = usize::from(!given.is_empty());
            if !self.take(text_block_cost(&record) + comma) {
                break;
            }
            given.push(record);
        }
        let left_out = total - given.len();
        (given, left_out)
    }
}

/// Counts the bytes serde_json writes, plus one for each `"` and `\` among them.
struct TextBlockCost(usize);

impl io::Write for TextBlockCost {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let escaped = bytes
            .iter()
            .filter(|&&byte| byte == b'"' || byte == b'\\')
            .count();
        self.0 += bytes.len() + escaped;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Counts the bytes serde_json writes. Apart from [`TextBlockCost`], whose count of quotes it
/// needs not.
struct JsonLength(usize);

impl io::Write for JsonLength {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
