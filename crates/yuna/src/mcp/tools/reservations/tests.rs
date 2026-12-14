//! Each kind's reservation against its worst answer, built whole and written as its line, in
//! both revisions and for ids short and long; the figures the documentation gives; and the
//! failure that replaces an answer past its reservation.

use std::path::PathBuf;

use proptest::prelude::*;
use serde_json::{Value, json};
use yuna_types::SeatId;

use super::*;
use crate::mcp::programs::Program;
use crate::mcp::tools::program_json;

/// Ids a client may send: an integer, the widest integers, a short string, and a long string of
/// characters serde_json escapes.
fn ids() -> Vec<Value> {
    vec![
        json!(1),
        json!(u64::MAX),
        json!(i64::MIN),
        json!("call-7"),
        json!("\"\\\u{1}".repeat(1_000)),
    ]
}

/// The bytes the line of `result`, answering request `id` in `revision`, takes with its newline.
fn line_of(result: &ToolResult, id: &Value, revision: Revision) -> usize {
    result.clone().into_line(id.clone(), revision).len() + 1
}

/// Fails unless `result`'s line fits `reservation(id)` for every id and revision; returns the
/// room left in 2026-07-28 for the first id.
fn fits(what: &str, result: &ToolResult, reservation: impl Fn(&Value) -> usize) -> usize {
    let mut room = None;
    for id in ids() {
        for revision in [Revision::Modern, Revision::Legacy] {
            let line = line_of(result, &id, revision);
            let reserved = reservation(&id);
            assert!(
                line <= reserved,
                "{what}: {line} > {reserved}, {revision:?}, {id:.40}"
            );
            room.get_or_insert(reserved - line);
        }
    }
    room.unwrap_or_default()
}

/// A text block of `cost` bytes exactly in the line: `{"a": "x…"}`.
fn text_block_of(cost: usize) -> Value {
    let empty = text_block_cost(&json!({ "a": "" }));
    json!({ "a": "x".repeat(cost - empty) })
}

#[test]
fn a_listings_reservation_is_its_envelope_its_id_and_1_mib() {
    let worst = ToolResult::done(text_block_of(MAX_TEXT_REPLY));
    assert_eq!(
        text_block_cost(&text_block_of(MAX_TEXT_REPLY)),
        MAX_TEXT_REPLY
    );
    // Exact in 2026-07-28, the widest envelope: not a byte is reserved in vain.
    assert_eq!(fits("a listing", &worst, listing_reservation), 0);
    eprintln!(
        "a listing reserves {} bytes for id 1; the envelope takes {}, {} with an image",
        listing_reservation(&json!(1)),
        reply_envelope(false),
        reply_envelope(true)
    );
    for failure in [
        "seat 18446744073709551615 was closed".to_owned(),
        format!(
            "{} (dbus-daemon was killed by signal 9); its log is {}",
            "the accessibility bus was not ready in 10 s",
            "\u{1}".repeat(PATH_MAX)
        ),
    ] {
        fits(
            "a listing's failure",
            &ToolResult::failed(failure),
            listing_reservation,
        );
    }
}

#[test]
fn a_captures_reservation_holds_its_image_at_its_bound() {
    let widest = widest_capture();
    assert_eq!(text_block_cost(&widest), 355, "{widest}");
    let worst = ToolResult::done_with_image(widest, "A".repeat(MAX_IMAGE_BYTES));
    assert_eq!(fits("a capture", &worst, capture_reservation), 0);
    // A capture as an output gives it, smaller.
    let ordinary = capture_json(
        3,
        &CopiedCapture {
            mapping: CaptureMapping {
                output: OutputId(1),
                x: 0.0,
                y: 0.0,
                units_per_pixel: 0.5,
                width: 7_680,
                height: 4_320,
            },
            window: None,
            boundary: 12_345,
            presented_at: std::time::Duration::from_secs(3_600),
        },
        3_749_000,
    );
    let image = ToolResult::done_with_image(ordinary, "A".repeat(MAX_IMAGE_BYTES));
    fits("an ordinary capture", &image, capture_reservation);
    let failed = ToolResult::failed(format!(
        "the capture's PNG takes {} bytes of base64, over the {MAX_IMAGE_BYTES} an image may \
         take: capture a region or a window, or at the logical size",
        usize::MAX
    ));
    fits("a capture's failure", &failed, capture_reservation);
}

/// The line of an answer that waited, which may be held while the client does not read and is
/// counted by its length, takes no more memory than that: a capture's at its bound, and the
/// failure that replaces an answer past its reservation.
#[test]
fn an_answers_line_takes_its_length_alone() {
    let id = json!(1);
    let capture = ToolResult::done_with_image(widest_capture(), "A".repeat(MAX_IMAGE_BYTES));
    let line = reserved_line(
        capture,
        id.clone(),
        Revision::Modern,
        capture_reservation(&id),
    );
    assert!(line.len() > MAX_IMAGE_BYTES, "{}", line.len());
    assert_eq!(line.capacity(), line.len());
    let huge = ToolResult::done(json!({ "a": "x".repeat(2 << 20) }));
    let replaced = reserved_line(huge, id.clone(), Revision::Modern, listing_reservation(&id));
    assert!(replaced.contains("reserved"), "{replaced}");
    assert_eq!(replaced.capacity(), replaced.len());
}

#[test]
fn the_widest_f64_takes_24_bytes() {
    assert_eq!(json!(WIDEST_F64).to_string().len(), 24);
    for wide in [
        f64::MIN,
        f64::MAX,
        f64::MIN_POSITIVE,
        -f64::EPSILON,
        -1.0 / 3.0,
    ] {
        assert!(json!(wide).to_string().len() <= 24, "{wide}");
    }
}

proptest! {
    #[test]
    fn no_f64_takes_more_than_the_widest(value in any::<f64>()) {
        prop_assert!(json!(value).to_string().len() <= json!(WIDEST_F64).to_string().len());
    }
}

/// MIME types at their costliest, as X11 offers them: 64 of 255 control characters, the most
/// a selection lists (ADR-0091).
fn hostile_types() -> Vec<String> {
    (0..64)
        .map(|n| format!("{}{}", "\u{1}".repeat(254), char::from(b'A' + n % 26)))
        .collect()
}

#[test]
fn a_clipboard_reads_reservation_holds_four_bytes_a_byte_and_its_types() {
    let plain = vec!["text/plain;charset=utf-8".to_owned()];
    let mib = 1 << 20;
    let one_type = clipboard_reservation(&json!(1), &plain, mib) - 4 * mib;
    assert_eq!(one_type - reply_envelope(false) - 1, 187);
    let hostile = clipboard_reservation(&json!(1), &hostile_types(), mib)
        - clipboard_reservation(&json!(1), &plain, mib);
    assert_eq!(hostile, 115_902);
    // A read of a few bytes reserves what the failure that would replace its answer takes: up
    // to 6 bytes of this type, whose answer takes 405 bytes and the id at most.
    for max_bytes in 1..=6 {
        assert_eq!(
            clipboard_reservation(&json!(1), &plain, max_bytes),
            past_reservation_size() + 1
        );
    }
    for max_bytes in [7, 60] {
        assert_eq!(
            clipboard_reservation(&json!(1), &plain, max_bytes),
            one_type + 4 * max_bytes
        );
    }
    for types in [plain, hostile_types(), vec!["a".to_owned()]] {
        for max_bytes in [1, 2, 3, 4, 64 << 10, crate::mcp::MAX_CLIPBOARD_BYTES] {
            let reservation = |id: &Value| clipboard_reservation(id, &types, max_bytes);
            // Text of the costliest bytes, `"` and `\`, 4 each; a byte that is not text, in
            // base64; text cut inside its last character; each with the widest type read.
            let widest_type = types
                .iter()
                .max_by_key(|mime| string_cost(mime))
                .cloned()
                .unwrap_or_default();
            let mut cut = "é".repeat(max_bytes).into_bytes();
            cut.truncate(max_bytes);
            for (bytes, truncated, timed_out) in [
                (vec![b'"'; max_bytes], false, false),
                (vec![b'\\'; max_bytes], false, false),
                (vec![b'\n'; max_bytes], false, false),
                (vec![1; max_bytes], false, false),
                (vec![0xFF; max_bytes], true, false),
                (cut, true, true),
            ] {
                let data = ClipboardData {
                    mime: widest_type.clone(),
                    bytes,
                    truncated,
                    timed_out,
                };
                let answer = ToolResult::done(clipboard_json(&types, Some(&data)));
                let room = fits("a clipboard read", &answer, reservation);
                let floored = reservation(&json!(1)) == past_reservation_size() + 1;
                if data.bytes.first() == Some(&b'"') && types.len() == 1 && !floored {
                    // Quotes take all of it, its numbers apart, unless the reservation is the
                    // failure's, larger.
                    assert!(room < 40, "{room} bytes left for {max_bytes}");
                }
            }
            for failure in [
                "the selection could not be read: Input/output error".to_owned(),
                "seat 18446744073709551615 was closed".to_owned(),
            ] {
                fits(
                    "a clipboard read's failure",
                    &ToolResult::failed(failure),
                    reservation,
                );
            }
        }
    }
}

/// A program's description at its widest: a command of one argument of 128 KiB of control
/// characters, a log's path of `PATH_MAX` of them.
fn widest_real_program() -> Value {
    let command = vec!["\u{1}".repeat(128 << 10)];
    let log = PathBuf::from(format!("/{}", "\u{1}".repeat(PATH_MAX - 2)));
    json!({ "program": program_json(&Program::widest_for_test(command, log)) })
}

#[test]
fn a_spawns_reservation_holds_a_program_at_its_widest() {
    let widest = widest_program();
    assert_eq!(text_block_cost(&widest), 57_766, "{widest:.200}");
    // The keys `program_json` gives, every one: a key it adds fails here, until the widest
    // description has it too.
    let real = widest_real_program();
    let keys = |value: &Value| -> Vec<String> {
        value["program"]
            .as_object()
            .map(|fields| fields.keys().cloned().collect())
            .unwrap_or_default()
    };
    assert_eq!(keys(&real), keys(&widest));
    fits("a program", &ToolResult::done(real), spawn_reservation);
    for failure in [
        format!("{:?}… holds a NUL character", "\u{1}".repeat(64)),
        format!(
            "the seat's accessibility bus ended: dbus-daemon was killed by signal 9; its log is \
             {}. The next program started with `accessibility: true` starts another",
            "\u{1}".repeat(PATH_MAX)
        ),
        "x".repeat(1_024),
    ] {
        fits(
            "a program's failure",
            &ToolResult::failed(failure),
            spawn_reservation,
        );
    }
}

#[test]
fn a_closings_reservation_holds_its_pids_at_their_widest() {
    let pids = vec![WIDEST_PID - 1; 1_000_000];
    let answer = seat_closed_json(SeatId(u64::MAX), &pids, &pids);
    let room = fits("a closing", &ToolResult::done(answer), closing_reservation);
    // Its counts at their widest: some 26 bytes more than a million's.
    assert!(room <= 30, "{room}");
    let reserved = closing_reservation(&json!(1)) - reply_envelope(false) - 1;
    assert_eq!(reserved, 65_681);
}

#[test]
fn an_answer_within_its_reservation_is_kept_and_one_past_it_replaced() {
    let id = json!("call-9");
    let answer = ToolResult::done(json!({ "windows": [1, 2, 3] }));
    let line = answer.clone().into_line(id.clone(), Revision::Modern);
    let exact = line.len() + 1;
    assert_eq!(
        reserved_line(answer.clone(), id.clone(), Revision::Modern, exact),
        line
    );
    let replaced = reserved_line(answer, id.clone(), Revision::Modern, exact - 1);
    let reply: Value = serde_json::from_str(&replaced).expect("a JSON line");
    assert_eq!(reply["id"], id);
    assert_eq!(reply["result"]["isError"], json!(true));
    let text = reply["result"]["content"][0]["text"]
        .as_str()
        .expect("a reason");
    assert!(text.contains(&exact.to_string()), "{text}");
    assert!(text.contains(&(exact - 1).to_string()), "{text}");
    assert!(text.contains("reserved"), "{text}");
    // How to ask less, as the backstop says it: `colour` among the ways, the known case.
    assert!(text.ends_with(HOW_TO_ASK_LESS), "{text}");
    assert!(text.contains("no colour"), "{text}");
    assert!(!text.contains("bug"), "{text}");
    // The failure fits the smallest reservation, a clipboard read of one byte of one type of
    // one character, whatever the sizes it names.
    for revision in [Revision::Modern, Revision::Legacy] {
        for id in ids() {
            let smallest = clipboard_reservation(&id, &["a".to_owned()], 1);
            let huge = ToolResult::done(json!({ "a": "x".repeat(100_000) }));
            let replaced = reserved_line(huge, id.clone(), revision, smallest);
            assert!(replaced.len() < smallest, "{} ≥ {smallest}", replaced.len());
            let failure = ToolResult::failed(past_reservation(usize::MAX, usize::MAX));
            assert!(line_of(&failure, &id, revision) <= smallest);
        }
    }
}

/// The failure that replaces an answer past its reservation takes 408 bytes beside its id at
/// Yuna 0.1.0, and fits every kind's reservation, the smallest a `clipboard get` of a few bytes.
#[test]
fn every_reservation_holds_the_failure_past_it() {
    assert_eq!(past_reservation_size() - reply_envelope(false), 214);
    eprintln!(
        "the failure past a reservation takes {} bytes and the id",
        past_reservation_size()
    );
    for id in ids() {
        let failure = past_reservation_size() + json_length(&id);
        for reservation in [
            listing_reservation(&id),
            capture_reservation(&id),
            spawn_reservation(&id),
            closing_reservation(&id),
            clipboard_reservation(&id, &["a".to_owned()], 1),
            clipboard_reservation(&id, &hostile_types(), 1),
        ] {
            assert!(reservation >= failure, "{reservation} < {failure}");
        }
    }
}

#[test]
fn the_most_promised_holds_six_captures_or_31_listings() {
    let id = json!(1_000_000);
    assert_eq!(MAX_PROMISED / capture_reservation(&id), 6);
    assert_eq!(MAX_PROMISED / listing_reservation(&id), 31);
    // The closings beside it, one for each tree that runs at most.
    let closings = crate::mcp::MAX_RUNNING * closing_reservation(&id);
    assert_eq!(closings, 4_216_448);
}
