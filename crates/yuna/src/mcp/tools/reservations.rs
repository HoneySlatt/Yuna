//! What a call that may wait reserves, at its start, for its answer's line, and the bound on what
//! Yuna holds for its client
//! ([ADR-0179](../../../../../docs/adr/0179-replies-bounded-in-bytes-reserved-at-a-calls-start.md)).
//!
//! A call that waits is answered in a later round, and its answer may then be held while the
//! client does not read (`Server::answer_waited`). At its start it reserves its answer's worst
//! line: the reply's envelope at its widest ([`reply_envelope`]), the request's id as the reply
//! echoes it, and the most its content may cost in the line, which each function here computes
//! from what the call asks and the bounds its tool keeps. The calls waiting
//! and the answers held, kept as the bytes of their lines, take [`MAX_PROMISED`] at most: a call
//! whose reservation would pass it is refused at once (`Server::reserve`). A seat's closing is
//! never refused, and counts in the sum beside them.
//!
//! An answer is checked against its reservation when it is made ([`reserved_line`]): one past it,
//! a `windows` wait with `colour` whose one window passes 1 MiB (`docs/debt.md`), is replaced by a
//! failure that fits and says how to ask less. The tests build each kind's worst answer and check
//! that its line fits its reservation.
//!
//! What a reservation holds but the request's id, and a `clipboard get`'s types and size, is the
//! same for every call, yet computed at each: a static would be a global, which the crate map
//! refuses (ADR-0151), and the costliest, a closing's and a waiting `spawn`'s, about 60 KB of
//! JSON written into a counter, come with calls that are rare beside the work they start.

use serde_json::{Value, json};
use yuna_types::{OutputId, SeatId, WindowId};

use super::bounds::{HOW_TO_ASK_LESS, MAX_TEXT_REPLY, json_length, string_cost, text_block_cost};
use super::results::{
    ClipboardData, CopiedCapture, MAX_CLOSING_PIDS, MAX_COMMAND_BYTES, ToolResult, capture_json,
    clipboard_json, command_given, reply_envelope, seat_closed_json,
};
use crate::CaptureMapping;
use crate::mcp::image::MAX_IMAGE_BYTES;
use crate::mcp::protocol::Revision;

/// The most bytes Yuna holds for its client's calls that wait: the reservations of the calls
/// waiting and the answers held, 32 MiB, six captures or 31 waits of 1 MiB at once. With the
/// output queue's [`MAX_QUEUED_OUTPUT`](crate::mcp::MAX_QUEUED_OUTPUT), 16 MiB, passed by 7 MiB
/// at most, and the seats' closings, which count in the sum but are never refused, it bounds the
/// replies Yuna holds for a client that does not read: 16 + 7 + 32 MiB and the closings. The
/// queue is passed by one reply or one answer, [`MAX_REPLY`](super::MAX_REPLY) at most; or, when
/// a request closes a seat, by one of its calls' failures and its own reply, a sentence and a
/// closing's 65,876 bytes, with ids under [`MAX_LINE`](crate::mcp::MAX_LINE) (`../mod.rs`). A
/// closing is answered within [`END_GRACE`](crate::mcp::END_GRACE) and
/// [`KILL_WAIT`](crate::mcp::KILL_WAIT), 3 s, once its seat's init answers. While it waits for a
/// program's tree, that tree is one of the 64 that run at once for every seat together
/// ([`MAX_RUNNING`](crate::mcp::MAX_RUNNING)): 64 closings, 4,216,448 bytes with ids of 7
/// digits, wait for trees at most. One that waits for processes no program holds, or for its
/// seat's accessibility daemon alone, holds no tree: those are bounded by the seats an agent
/// closes within those 3 s.
pub const MAX_PROMISED: usize = 32 << 20;

/// The widest number serde_json writes for an `f64`: 24 bytes, a sign, 17 significant digits, a
/// point and an exponent of three digits.
const WIDEST_F64: f64 = -2.225_073_858_507_201_4e-308;

/// A pid as wide as Linux's widest: its largest `pid_max`, `PID_MAX_LIMIT` on 64 bits, 2²², 7
/// digits, which every pid is below.
const WIDEST_PID: i32 = 1 << 22;

/// The longest path Linux opens, `PATH_MAX`: 4,096 bytes with its NUL, which a log's path is
/// shorter than.
const PATH_MAX: usize = 4_096;

/// What a reply without an image takes beside its request's id and its text block
/// ([`reply_envelope`]): 194 bytes at Yuna 0.1.0.
fn envelope_size() -> usize {
    reply_envelope(false)
}

/// What a listing reserves beside its request's id ([`listing_reservation`]).
fn listing_size() -> usize {
    envelope_size() + MAX_TEXT_REPLY
}

/// What a capture reserves beside its request's id ([`capture_reservation`]).
fn capture_size() -> usize {
    reply_envelope(true) + text_block_cost(&widest_capture()) + MAX_IMAGE_BYTES
}

/// What a `spawn` waiting for its seat's bus reserves beside its request's id
/// ([`spawn_reservation`]).
fn spawn_size() -> usize {
    envelope_size() + text_block_cost(&widest_program())
}

/// What a seat's closing reserves beside its request's id ([`closing_reservation`]).
fn closing_size() -> usize {
    envelope_size() + text_block_cost(&widest_closing())
}

/// The most the failure that replaces an answer past its reservation takes beside its request's
/// id ([`reserved_line`]): its sentence with both its numbers at their widest, 214 bytes, which
/// serde_json writes as it is, ASCII with no `"`, `\` or control character, and the envelope:
/// 408 bytes at Yuna 0.1.0. Every reservation is at least this, so that the failure fits it.
fn past_reservation_size() -> usize {
    envelope_size() + past_reservation(usize::MAX, usize::MAX).len()
}

/// What a `windows`, `events`, `rest` or `accessibility` call that waits reserves for request
/// `id`: the envelope, the id, and [`MAX_TEXT_REPLY`], 1,048,576 bytes, within which each of
/// those replies stops at a record's edge. Their failures, a seat closed or the bus gone, take a
/// sentence. With the envelope, 194 bytes at Yuna 0.1.0, and an id of one digit, 1,048,771
/// bytes. A record alone past it, a window whose surfaces declared very many colours, makes
/// [`reserved_line`]'s failure (`docs/debt.md`).
pub fn listing_reservation(id: &Value) -> usize {
    listing_size() + json_length(id)
}

/// What a `capture` reserves for request `id`: the envelope with its image block, 244 bytes at
/// Yuna 0.1.0, the id, its image's base64 at its bound, [`MAX_IMAGE_BYTES`], 5,000,000 bytes,
/// and its JSON with every number at its widest, 355 bytes ([`widest_capture`]): 5,000,600 bytes
/// with an id of one digit. Its failures take a sentence.
pub fn capture_reservation(id: &Value) -> usize {
    capture_size() + json_length(id)
}

/// A capture's JSON, as `capture` answers it, every number at its widest.
fn widest_capture() -> Value {
    let copied = CopiedCapture {
        mapping: CaptureMapping {
            output: OutputId(u64::MAX),
            x: WIDEST_F64,
            y: WIDEST_F64,
            units_per_pixel: WIDEST_F64,
            width: u32::MAX,
            height: u32::MAX,
        },
        window: Some(WindowId(u64::MAX)),
        boundary: u64::MAX,
        presented_at: std::time::Duration::from_nanos(u64::MAX),
    };
    capture_json(u64::MAX, &copied, usize::MAX)
}

/// What a `clipboard get` that reads at most `max_bytes` of a selection offering `mime_types`
/// reserves for request `id`: the envelope, the id, its data at 4 bytes a byte, `max_bytes` × 4,
/// and its other fields: the list of types as given, the type read at the widest of them, its
/// numbers at their widest. Its data is text, whose byte takes 4 at most in the line, a `"` or a
/// `\` escaped once then twice; or base64, 4 bytes for 3 (`clipboard_json`). With one type,
/// `text/plain;charset=utf-8`, its fields take 187 bytes: 1 MiB of data reserves 4,194,491
/// bytes, the envelope and the id; 64 types of 255 control characters add 115,902. A read whose
/// answer takes less than [`reserved_line`]'s failure, up to 6 bytes of that type, reserves the
/// failure's instead, [`past_reservation_size`] and the id.
pub fn clipboard_reservation(id: &Value, mime_types: &[String], max_bytes: usize) -> usize {
    let empty = ClipboardData {
        mime: String::new(),
        bytes: Vec::new(),
        truncated: false,
        timed_out: false,
    };
    let mut fields = clipboard_json(mime_types, Some(&empty));
    fields["bytes"] = json!(u64::MAX);
    let widest_type = mime_types
        .iter()
        .map(|mime| string_cost(mime))
        .max()
        .unwrap_or(0);
    let answer =
        envelope_size() + text_block_cost(&fields) + widest_type + max_bytes.saturating_mul(4);
    answer.max(past_reservation_size()) + json_length(id)
}

/// What a `spawn start` that waits for its seat's accessibility bus reserves for request `id`:
/// the envelope, the id, and a program's description at its widest ([`widest_program`]),
/// 57,766 bytes: its command cut at [`MAX_COMMAND_BYTES`], one argument of control characters at
/// 7 bytes each, 28,671; its log's path of [`PATH_MAX`] control characters, 28,676; its other
/// fields, 419. Its failures are sentences: Yuna's own show 64 characters of a request's text at
/// most and a path once (`programs/`); a program's guardian that cannot start it names the
/// program whole, its sentence cut to 1,024 bytes (`yuna-process`'s `REASON_MAX`), which the
/// reservation holds many times over.
pub fn spawn_reservation(id: &Value) -> usize {
    spawn_size() + json_length(id)
}

/// `spawn start`'s answer, `{"program": …}`, at its widest: the keys `program_json` gives, the
/// command cut at its costliest, a log's path of [`PATH_MAX`] control characters, every number
/// at its widest. A program just started has no protocol error: `protocol_error` is null.
fn widest_program() -> Value {
    let command = command_given(&["\u{1}".repeat(MAX_COMMAND_BYTES)])
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<String>>();
    json!({
        "program": {
            "id": u64::MAX,
            "seat": u64::MAX,
            "pid": i32::MIN,
            "command": command,
            "command_bytes": u64::MAX,
            "accessibility": false,
            "containment": "namespace",
            "state": "running",
            "group_running": false,
            "exit_code": i32::MIN,
            "signal": i32::MIN,
            "run_percent": u8::MAX,
            "protocol_error": null,
            "log": "\u{1}".repeat(PATH_MAX),
            "log_bytes": u64::MAX,
            "log_dropped": u64::MAX,
        }
    })
}

/// What a `seat close` that waits for its seat's processes reserves for request `id`: the
/// envelope, the id, and its answer at its widest ([`widest_closing`]), 65,681 bytes. A closing
/// is never refused ([`MAX_PROMISED`] says what bounds them).
pub fn closing_reservation(id: &Value) -> usize {
    closing_size() + json_length(id)
}

/// A seat's closing's answer at its widest: [`MAX_CLOSING_PIDS`] pids in each list at Linux's
/// widest, 8 bytes each with its comma, 32,769 a list, and its other fields at their widest.
fn widest_closing() -> Value {
    let pids = vec![WIDEST_PID; MAX_CLOSING_PIDS];
    let mut answer = seat_closed_json(SeatId(u64::MAX), &pids, &pids);
    answer["ended_count"] = json!(u64::MAX);
    answer["left_running_count"] = json!(u64::MAX);
    answer
}

/// The line, its newline apart, that answers request `id`, a call that reserved `reserved` bytes,
/// shaped for `revision`: `result`'s ([`ToolResult::into_line`]), or, when it would pass its
/// reservation, a failure that gives both sizes and how to ask less, as the backstop's does
/// ([`past_reservation`]). Yuna's answers fit their reservations, but for the case
/// `docs/debt.md` names, a `windows` wait with `colour` whose one window passes 1 MiB: one past
/// it is logged as a warning. The failure fits every reservation ([`past_reservation_size`]).
///
/// The line takes no more memory than its length: an answer held while the client does not read
/// is counted by its length (`Server::promised`), where the buffer serde_json grew as it wrote
/// may take up to twice that, 10 MB for a capture's 5 MB line.
pub fn reserved_line(result: ToolResult, id: Value, revision: Revision, reserved: usize) -> String {
    let mut line = result.into_line(id.clone(), revision);
    let length = line.len() + 1;
    if length > reserved {
        tracing::warn!(
            bytes = length,
            reserved,
            "an answer passes what its call reserved: replaced by a failure"
        );
        line = ToolResult::failed(past_reservation(length, reserved)).into_line(id, revision);
    }
    line.shrink_to_fit();
    line
}

/// What an answer that would take `length` bytes, past the `reserved` its call reserved, is
/// replaced by: both sizes, and how to ask less ([`HOW_TO_ASK_LESS`]).
fn past_reservation(length: usize, reserved: usize) -> String {
    format!(
        "the answer would take {length} bytes, past the {reserved} its call reserved: \
         {HOW_TO_ASK_LESS}"
    )
}

#[cfg(test)]
mod tests;
