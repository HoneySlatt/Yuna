//! A tool's result, [`ToolResult`], and how each thing a tool tells is given as JSON: a window's
//! surfaces' colours, a pointer, a capture, a program and its log, a program's exit, the events
//! read, what the rest audit counted, a selection's data. A window, an output, a workspace and the
//! compositor's events are given in the IPC socket's shapes (`crate::ipc`), which MCP shares
//! ([ADR-0180](../../../../../docs/adr/0180-the-ipcs-wire-json-lines-its-shapes-written-once-in-yuna-shared-with-mcp.md)):
//! an event is written to JSON once, in the seat's log, and read back from there.
//!
//! Its neighbours: the server's modules make the results (`../mod.rs` names them);
//! `protocol.rs` shapes each for its revision; `bounds.rs` holds the bounds in bytes a reply
//! keeps, which the results that list records, a program's command, a log's text and a seat's
//! closing keep by construction.

use std::time::Duration;

use serde_json::{Map, Value, json};
use yuna_layout::WorkspaceInfo;
use yuna_process::Containment;
use yuna_types::{OutputId, SeatId, WindowId};

use super::arguments::Button;
use super::bounds::{MAX_REPLY, MAX_TEXT_REPLY, TextBudget, text_block_cost, too_long};
use crate::colour::SurfaceColourDescription;
use crate::colour::description::Chromaticities;
use crate::compositor::WindowDescription;
use crate::input::PointerDescription;
use crate::ipc::protocol_error_json;
use crate::mcp::events::Reading;
use crate::mcp::image::base64;
use crate::mcp::programs::{End, LogRead, Program, ProgramWakes};
use crate::mcp::protocol::{self, Revision};
use crate::rest::{Cause, RestCounts, Source};
use crate::{CaptureMapping, CapturedFrame, FramePage, InputDevice, RefreshAt};

/// A tool's result, given once, in `content`
/// ([ADR-0178](../../../../../docs/adr/0178-a-tools-result-given-once-in-content.md)).
#[derive(Debug, Clone, PartialEq)]
pub struct ToolResult {
    /// What the model reads: the result as JSON, or the failure.
    text: String,
    /// A PNG image in base64, given after the text.
    image: Option<String>,
    /// Whether it tells a failure.
    failed: bool,
}

impl ToolResult {
    /// A result.
    pub fn done(json: Value) -> ToolResult {
        ToolResult {
            text: json.to_string(),
            image: None,
            failed: false,
        }
    }

    /// A result with a PNG image, in base64.
    pub fn done_with_image(json: Value, png_base64: String) -> ToolResult {
        ToolResult {
            image: Some(png_base64),
            ..ToolResult::done(json)
        }
    }

    /// A failure, with what went wrong.
    pub fn failed(reason: impl Into<String>) -> ToolResult {
        ToolResult {
            text: reason.into(),
            image: None,
            failed: true,
        }
    }

    /// The JSON-RPC reply line to request `id` that gives it, shaped for `revision`, its newline
    /// apart: how every tool's result is queued, written once. One whose line would pass
    /// [`MAX_REPLY`] is replaced by a failure that gives its size, the bound and how to ask less:
    /// the backstop, which Yuna's own tools, their replies bounded by construction, reach only in
    /// the cases `docs/debt.md` names
    /// ([ADR-0179](../../../../../docs/adr/0179-replies-bounded-in-bytes-reserved-at-a-calls-start.md)).
    pub fn into_line(self, id: Value, revision: Revision) -> String {
        let reply = protocol::response(id, self.into_result(revision));
        let line = reply.to_string();
        let length = line.len() + 1;
        if length <= MAX_REPLY {
            return line;
        }
        tracing::error!(
            bytes = length,
            bound = MAX_REPLY,
            "a tool's reply passes the bound: replaced by a failure"
        );
        let failure = ToolResult::failed(too_long(length));
        protocol::response(reply["id"].clone(), failure.into_result(revision)).to_string()
    }

    /// `tools/call`'s result, shaped for `revision`.
    pub fn into_result(self, revision: Revision) -> Value {
        let mut body = Map::new();
        let mut content = vec![json!({ "type": "text", "text": self.text })];
        if let Some(data) = self.image {
            content.push(json!({ "type": "image", "data": data, "mimeType": "image/png" }));
        }
        body.insert("content".to_owned(), Value::Array(content));
        body.insert("isError".to_owned(), json!(self.failed));
        protocol::result(revision, body)
    }
}

/// The bytes a tool's reply line takes beside its request's id and its blocks' contents, its
/// newline included, at its widest: of either revision, 2026-07-28 adding `resultType` and the
/// server's identity; a result or a failure, `false` one byte longer than `true`; with an image
/// block when `image`. Measured on the line itself, so that it follows the reply's shape.
pub fn reply_envelope(image: bool) -> usize {
    let mut widest = 0;
    for revision in [Revision::Modern, Revision::Legacy] {
        for failed in [false, true] {
            let empty = ToolResult {
                text: String::new(),
                image: image.then(String::new),
                failed,
            };
            // Its id, 0, takes one byte, and its newline one more.
            let line = empty.into_line(json!(0), revision);
            widest = widest.max(line.len());
        }
    }
    widest
}

/// A window, as the tools give it, the IPC socket's shape (ADR-0180); with `colours`, those its
/// surfaces declared, which `windows` gives only when asked, so that its reply does not grow for
/// agents that do not ask.
pub fn window_json(
    window: &WindowDescription,
    colours: Option<&[SurfaceColourDescription]>,
) -> Value {
    let mut described = crate::ipc::window_json(window);
    if let Some(colours) = colours {
        described["colours"] = colours.iter().map(surface_colour_json).collect();
    }
    described
}

/// A surface's declared colours, in the protocol's names, its luminances in cd/m² and its
/// chromaticities as numbers (ADR-0049).
fn surface_colour_json(surface: &SurfaceColourDescription) -> Value {
    let description = &surface.description;
    let (target_min, target_max) = description.target_luminance;
    json!({
        "role": surface.role.name(),
        "transfer_function": description.transfer_function.name(),
        "primaries": description.named_primaries.map_or_else(
            || chromaticities_json(&description.primaries),
            |named| json!(named.name()),
        ),
        "luminances": {
            "min": candelas_of_min(description.luminances.min),
            "max": description.luminances.max,
            "reference": description.luminances.reference,
        },
        "target_primaries": chromaticities_json(&description.target_primaries),
        "target_luminance": { "min": candelas_of_min(target_min), "max": target_max },
        "max_cll": description.max_cll,
        "max_fall": description.max_fall,
        // The one intent Yuna lists (ADR-0047): every description is set with it.
        "intent": "perceptual",
    })
}

/// A minimum luminance in cd/m², from the protocol's ten-thousandths.
fn candelas_of_min(ten_thousandths: u32) -> f64 {
    f64::from(ten_thousandths) / 10_000.0
}

/// Chromaticities as `{"red": [x, y], …}`, from the protocol's millionths.
fn chromaticities_json(chromaticities: &Chromaticities) -> Value {
    let xy = |(x, y): (i32, i32)| json!([f64::from(x) / 1e6, f64::from(y) / 1e6]);
    json!({
        "red": xy(chromaticities.red),
        "green": xy(chromaticities.green),
        "blue": xy(chromaticities.blue),
        "white": xy(chromaticities.white),
    })
}

/// A pointer, as the tools give it.
pub fn pointer_json(pointer: &PointerDescription) -> Value {
    json!({
        "output": pointer.output.map(|output| output.0),
        "x": pointer.x,
        "y": pointer.y,
        "window": pointer.window.map(|window| window.0),
        "surface_position": pointer.surface_position.map(|(x, y)| json!({ "x": x, "y": y })),
        "cursor": pointer.cursor,
        "buttons": pointer
            .buttons
            .iter()
            .map(|&code| Button::name_of(code).map_or_else(|| json!(code), |name| json!(name)))
            .collect::<Vec<Value>>(),
    })
}

/// What a capture's result tells of its frame, kept while its image is encoded.
#[derive(Debug, Clone, Copy)]
pub struct CopiedCapture {
    pub mapping: CaptureMapping,
    pub window: Option<WindowId>,
    pub boundary: u64,
    pub presented_at: Duration,
}

impl CopiedCapture {
    pub fn of(frame: &CapturedFrame) -> CopiedCapture {
        CopiedCapture {
            mapping: frame.mapping,
            window: frame.window,
            boundary: frame.boundary,
            presented_at: frame.presented_at,
        }
    }
}

/// A capture, as `capture` gives it: its id, and how its image maps to its output.
pub fn capture_json(id: u64, frame: &CopiedCapture, png_bytes: usize) -> Value {
    let mapping = &frame.mapping;
    json!({
        "capture": id,
        "output": mapping.output.0,
        "window": frame.window.map(|window| window.0),
        "width": mapping.width,
        "height": mapping.height,
        "x": mapping.x,
        "y": mapping.y,
        "units_per_pixel": mapping.units_per_pixel,
        "presented_ns": frame.presented_at.as_nanos() as u64,
        "boundary": frame.boundary,
        "png_bytes": png_bytes,
    })
}

/// How a program ended, as `exit_code` and `signal`, one of them null; both null when its end is
/// unknown, its guardian or its seat's init killed before it could say.
fn end_json(end: End) -> (Option<i32>, Option<i32>) {
    match end {
        End::Exited(code) => (Some(code), None),
        End::Killed(signal) => (None, Some(signal)),
        End::Unknown => (None, None),
    }
}

/// How a seat's programs are contained, as the tools name it: a program's, and a seat's.
pub fn containment_name(containment: Containment) -> &'static str {
    match containment {
        Containment::Namespace => "namespace",
        Containment::Tree => "tree",
    }
}

/// The most of a program's command its description gives: 4 KiB of its arguments' UTF-8, each
/// argument counted with one byte more, the NUL that ends it among the program's arguments, so
/// that empty arguments count too. A command is bounded only by the 128 KiB of a request to its
/// seat's init, and `spawn list` describes up to [`MAX_KEPT`](crate::mcp::MAX_KEPT) programs:
/// given whole, their commands made a reply of up to 110 MB. Cut, a command costs 28,671 bytes at
/// most in the line, one argument of control characters (`a_programs_command_is_cut_to_4_kib`),
/// and `spawn list` of 128 programs whose commands hold 120 KiB of them took 3,714,557 bytes, under
/// [`MAX_REPLY`] (`tests/mcp.rs`, `a_program_list_of_long_commands_stays_under_the_bound`).
pub const MAX_COMMAND_BYTES: usize = 4 << 10;

/// The arguments of `command` a program's description gives: whole while they take
/// [`MAX_COMMAND_BYTES`], each with its NUL; the one at the edge cut at a character's edge, and
/// left out when nothing of it fits; the rest left out.
pub(super) fn command_given(command: &[String]) -> Vec<&str> {
    let mut room = MAX_COMMAND_BYTES;
    let mut given = Vec::new();
    for argument in command {
        if argument.len() < room {
            given.push(argument.as_str());
            room -= argument.len() + 1;
            continue;
        }
        let cut = &argument[..argument.floor_char_boundary(room.saturating_sub(1))];
        if !cut.is_empty() {
            given.push(cut);
        }
        break;
    }
    given
}

/// A program, as the tools give it: its command cut to [`MAX_COMMAND_BYTES`], and
/// `command_bytes`, its arguments' bytes together, whole.
pub fn program_json(program: &Program) -> Value {
    let state = match program.end {
        None => "running",
        Some(End::Exited(_)) => "exited",
        // Its guardian, or its seat's init, was killed under it: by SIGKILL, its number unknown.
        Some(End::Killed(_) | End::Unknown) => "killed",
    };
    let (exit_code, signal) = program.end.map_or((None, None), end_json);
    json!({
        "id": program.id,
        "seat": program.seat.0,
        "pid": program.pid.map(|pid| pid.as_raw_nonzero().get()),
        "command": command_given(&program.command),
        "command_bytes": program.command.iter().map(String::len).sum::<usize>(),
        "accessibility": program.accessible,
        "containment": containment_name(program.containment),
        "state": state,
        "group_running": program.tree_runs(),
        "exit_code": exit_code,
        "signal": signal,
        "run_percent": program.pace().run_percent(),
        "protocol_error": program.protocol_error.as_ref().map(protocol_error_json),
        "log": program.log,
        "log_bytes": program.log_kept(),
        "log_dropped": program.log_dropped(),
    })
}

/// What a `spawn log`'s text may cost in its reply's line
/// ([`string_cost`](super::string_cost)): what [`MAX_TEXT_REPLY`] leaves once the read's other
/// fields take their most, every number at its widest, so that its text block stays within it.
pub fn log_text_budget() -> usize {
    let widest = LogRead {
        text: String::new(),
        from: u64::MAX,
        to: u64::MAX,
        size: u64::MAX,
        dropped: u64::MAX,
        ended: false,
    };
    MAX_TEXT_REPLY - text_block_cost(&log_json(&widest))
}

/// A read of a program's log, as `spawn log` gives it.
pub fn log_json(read: &LogRead) -> Value {
    json!({
        "text": read.text,
        "from": read.from,
        "to": read.to,
        "size": read.size,
        "dropped": read.dropped,
        "ended": read.ended,
    })
}

/// The fields of a `program_exited` event: the program, and how it ended, as `exit_code` or
/// `signal`, the other null; both null when its end is unknown.
pub fn program_exited_json(program: u64, end: End) -> Value {
    let (exit_code, signal) = end_json(end);
    json!({ "program": program, "exit_code": exit_code, "signal": signal })
}

/// How many pids a seat's closing gives at most in each of `ended` and `left_running`: 4,096,
/// more than a seat's programs run in use. A pid takes 8 bytes at most in the line, 7 digits
/// under Linux's largest `pid_max` and a comma, so that a list costs 32,769 bytes at most, where
/// a seat may hold a million processes.
pub const MAX_CLOSING_PIDS: usize = 4_096;

/// What `seat close` answers: the seat closed, and the pids of its processes that `ended` and
/// that were `left_running`, as Yuna sees them, [`MAX_CLOSING_PIDS`] of each at most, with their
/// whole counts.
pub fn seat_closed_json(seat: SeatId, ended: &[i32], left_running: &[i32]) -> Value {
    let first = |pids: &[i32]| pids[..pids.len().min(MAX_CLOSING_PIDS)].to_vec();
    json!({
        "closed": seat.0,
        "ended": first(ended),
        "ended_count": ended.len(),
        "left_running": first(left_running),
        "left_running_count": left_running.len(),
    })
}

/// What `counts` holds, as `rest` answers: of `seat` and Yuna's own parts when given, else of
/// every seat; each program of `programs` that woke Yuna, and each client's program, as
/// `program_of` names it from the client's number. Only what woke Yuna or drew is listed.
///
/// Its lists of programs, clients and X11 clients, in that order, stop before the record that
/// would take its text block past [`MAX_TEXT_REPLY`], the lists after it giving none
/// ([`TextBudget`]), each list's count of records left out given as `left_out_programs`,
/// `left_out_clients` and `left_out_x11_clients` when it is not 0. Their
/// worst case passes it: 16 seats, one an output each, of 256 clients and their Xwayland each,
/// cost 810,064 bytes at 197 a client, every number at its widest; 256 X11 clients a seat,
/// Xwayland's own limit, 335,872 at 82 a client; 128 programs 17,793
/// (`a_rest_answer_stays_under_the_bound`).
pub fn rest_json(
    counts: &RestCounts,
    seat: Option<SeatId>,
    wait_ms: Option<u64>,
    programs: &[ProgramWakes],
    program_of: &dyn Fn(u64) -> Option<u64>,
) -> Value {
    let seats_tally = seat.map(|seat| counts.seats.get(&seat).cloned().unwrap_or_default());
    let scope = seats_tally.as_ref().unwrap_or(&counts.whole);
    let wakes_by = |source: Source| {
        if source.serves_a_seat() {
            scope.wakes_by(source)
        } else {
            counts.whole.wakes_by(source)
        }
    };
    let ours = |of: SeatId| seat.is_none_or(|seat| seat == of);
    let sources: Vec<Value> = Source::ALL
        .iter()
        .filter_map(|&source| {
            let wakes = wakes_by(source);
            (wakes > 0).then(|| json!({ "source": source.name(), "wakes": wakes }))
        })
        .collect();
    let clients: Vec<Value> = counts
        .clients
        .iter()
        .filter(|(_, client)| ours(client.seat) && !client.tally.is_empty())
        .map(|(&number, client)| {
            json!({
                "pid": client.process.pid,
                "program": program_of(number),
                "seat": client.seat.0,
                "xwayland": client.xwayland,
                "wakes": client.tally.wakes,
                "commits": client.tally.commits,
                "draws": client.tally.draws,
            })
        })
        .collect();
    let x11_clients: Vec<Value> = counts
        .x11_clients
        .values()
        .filter(|client| ours(client.seat) && client.wakes > 0)
        .map(|client| json!({ "pid": client.pid, "seat": client.seat.0, "wakes": client.wakes }))
        .collect();
    let programs: Vec<Value> = programs
        .iter()
        .filter(|program| ours(program.seat) && (program.output > 0 || program.pace > 0))
        .map(|program| {
            json!({
                "program": program.program,
                "seat": program.seat.0,
                "output_wakes": program.output,
                "pace_wakes": program.pace,
            })
        })
        .collect();
    let draw_causes: Vec<Value> = Cause::ALL
        .iter()
        .filter_map(|&cause| {
            let frames = scope.frames_by(cause);
            (frames > 0).then(|| json!({ "cause": cause.name(), "frames": frames }))
        })
        .collect();
    let mut answer = json!({
        "seat": seat.map(|seat| seat.0),
        "since_ns": counts.since.as_nanos() as u64,
        "now_ns": counts.at.as_nanos() as u64,
        "wait_ms": wait_ms,
        "wakes": counts.woke,
        "sources": sources,
        "clients": [],
        "clients_gone": {
            "clients": scope.gone_clients,
            "wakes": scope.gone.wakes,
            "commits": scope.gone.commits,
            "draws": scope.gone.draws,
        },
        "unnamed_client_wakes": counts.unnamed_client_wakes,
        "x11_clients": [],
        "programs": [],
        "frames": scope.frames,
        "draw_causes": draw_causes,
    });
    let lists = [
        ("programs", "left_out_programs", programs),
        ("clients", "left_out_clients", clients),
        ("x11_clients", "left_out_x11_clients", x11_clients),
    ];
    let mut widest = answer.clone();
    for (_, left_out, _) in &lists {
        widest[*left_out] = json!(u64::MAX);
    }
    let mut budget = TextBudget::new(text_block_cost(&widest));
    for (key, left_out_key, records) in lists {
        let (given, left_out) = budget.take_list(records.into_iter());
        answer[key] = Value::Array(given);
        if left_out > 0 {
            answer[left_out_key] = json!(left_out);
        }
    }
    answer
}

/// What `workspaces` answers, every action's: `outputs`, the IPC socket's answer
/// (`crate::ipc::workspaces_json`), each of the seat's outputs with its workspaces.
///
/// The workspaces stop, in the outputs' order, before the one that would take the text block
/// past [`MAX_TEXT_REPLY`], the outputs after it listing none ([`TextBudget`]), and
/// `left_out_workspaces` then counts those left out. Their number has no bound (`docs/debt.md`):
/// a workspace named with 256 control characters costs some 1,850 bytes in the line, so that
/// 4,000 of them would pass [`MAX_REPLY`], and an action applied would be answered by the
/// backstop's failure. Every output is listed, Yuna's 16 at most, its workspaces or none.
pub fn workspaces_json(outputs: &[(OutputId, Vec<WorkspaceInfo>)]) -> Value {
    let mut answer = crate::ipc::workspaces_json(outputs);
    // Each output's workspaces, taken out of the answer: what is left is what they add to.
    let lists: Vec<Value> = answer["outputs"]
        .as_array_mut()
        .into_iter()
        .flatten()
        .map(|output| std::mem::replace(&mut output["workspaces"], json!([])))
        .collect();
    let mut widest = answer.clone();
    widest["left_out_workspaces"] = json!(u64::MAX);
    let mut budget = TextBudget::new(text_block_cost(&widest));
    let mut left_out = 0;
    let described = answer["outputs"].as_array_mut().into_iter().flatten();
    for (output, list) in described.zip(lists) {
        let Value::Array(workspaces) = list else {
            continue;
        };
        let (given, left) = budget.take_list(workspaces.into_iter());
        output["workspaces"] = Value::Array(given);
        left_out += left;
    }
    if left_out > 0 {
        answer["left_out_workspaces"] = json!(left_out);
    }
    answer
}

/// What `events` answers: the events read, the cursor to give next, the events the log dropped
/// after the cursor, and, when its wait ran out, `timed_out`.
///
/// Its events stop before the one that would take its text block past [`MAX_TEXT_REPLY`], its
/// first always given ([`TextBudget`]), and `next` is then the last event given, as when the
/// read's own limit of events cuts it: reading on from `next` gives every event once. An event
/// whose texts are all control characters costs some 7.3 KB in the line, so that the 256 events
/// of a read may pass 1 MiB.
pub fn events_json(reading: &Reading<'_>, timed_out: bool) -> Value {
    let mut answer = json!({ "events": [], "next": reading.next, "missed": reading.missed });
    if timed_out {
        answer["timed_out"] = json!(true);
    }
    // The answer with no event, its numbers at their widest: what each event adds to.
    let mut widest = answer.clone();
    widest["next"] = json!(u64::MAX);
    widest["missed"] = json!(u64::MAX);
    let mut budget = TextBudget::new(text_block_cost(&widest));
    let (given, left_out) = budget.take_list(reading.events.iter().map(|event| event.value()));
    if left_out > 0
        && let Some(last) = reading.events[..given.len()].last()
    {
        answer["next"] = json!(last.seq);
    }
    answer["events"] = Value::Array(given);
    answer
}

/// What `frames` answers: the frames of the page, the inputs and commits they cover, the cursor
/// to give next, and what the rings dropped or the limits left out. `program_of` names a
/// client's program from its number.
pub fn frames_json(page: &FramePage, program_of: &dyn Fn(u64) -> Option<u64>) -> Value {
    let refresh = |refresh: &RefreshAt| json!({ "seq": refresh.seq, "time_ns": refresh.at.as_nanos() as u64 });
    let numbers =
        |numbers: &std::ops::Range<u64>| json!({ "first": numbers.start, "end": numbers.end });
    let frames: Vec<Value> = page
        .frames
        .iter()
        .map(|frame| {
            json!({
                "seq": frame.number,
                "id": frame.id.0,
                "outcome": frame.outcome.name(),
                "causes": frame.causes.iter().map(Cause::name).collect::<Vec<&str>>(),
                "armed_ns": frame.armed.as_nanos() as u64,
                "ran_ns": frame.ran.as_nanos() as u64,
                "sampled_ns": frame.sampled.as_nanos() as u64,
                "drawn_ns": frame.drawn.map(|at| at.as_nanos() as u64),
                "boundary": refresh(&frame.aimed),
                "presented": frame.presented.as_ref().map(refresh),
                "late": frame.is_late(),
                "inputs": numbers(&frame.inputs),
                "commits": numbers(&frame.commits),
            })
        })
        .collect();
    let inputs: Vec<Value> = page
        .inputs
        .iter()
        .map(|input| {
            let device = match input.device {
                InputDevice::Seat => json!({ "kind": "seat" }),
                InputDevice::Virtual { client } => {
                    json!({ "kind": "virtual", "program": program_of(client) })
                }
            };
            json!({
                "seq": input.number,
                "time_ns": input.time.as_nanos() as u64,
                "kind": input.kind.name(),
                "device": device,
                "call": input.call,
            })
        })
        .collect();
    let commits: Vec<Value> = page
        .commits
        .iter()
        .map(|commit| {
            json!({
                "seq": commit.number,
                "time_ns": commit.time.as_nanos() as u64,
                "program": program_of(commit.client),
                "window": commit.window.map(|window| window.0),
                "surface": commit.surface,
                "content": commit.content,
            })
        })
        .collect();
    json!({
        "frames": frames,
        "inputs": inputs,
        "commits": commits,
        "next": page.next,
        "missed": page.missed,
        "missed_inputs": page.missed_inputs,
        "missed_commits": page.missed_commits,
        "left_out_inputs": page.left_out_inputs,
        "left_out_commits": page.left_out_commits,
    })
}

/// What `clipboard get` read of its selection, as one of its types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardData {
    pub mime: String,
    pub bytes: Vec<u8>,
    /// Whether the selection's source had more than was read.
    pub truncated: bool,
    /// Whether its source had not closed its pipe within
    /// [`CLIPBOARD_TIMEOUT`](crate::CLIPBOARD_TIMEOUT).
    pub timed_out: bool,
}

/// `clipboard get`'s result: the MIME types the selection offers and, when one was read, its
/// data, as text when it is UTF-8 with no control character but tab, newline and carriage
/// return, else in base64 with `base64` true, and its length in bytes. Data cut inside a
/// character, by `max_bytes` or the time limit, is text up to that character. JSON writes each
/// other control character in six bytes, `\u00XX`, and the reply's text block escapes the
/// result's JSON again: as text, a byte of them would take 7 in the reply, against 4/3 in base64
/// ([`MAX_CLIPBOARD_BYTES`](super::MAX_CLIPBOARD_BYTES)).
pub fn clipboard_json(mime_types: &[String], data: Option<&ClipboardData>) -> Value {
    let Some(data) = data else {
        return json!({
            "mime_types": mime_types,
            "mime": null,
            "data": null,
            "base64": false,
            "bytes": 0,
            "truncated": false,
            "timed_out": false,
        });
    };
    let cut = data.truncated || data.timed_out;
    let text = match std::str::from_utf8(&data.bytes) {
        Ok(text) => Some(text),
        // An incomplete character at the end alone: the rest is whole text.
        Err(error) if cut && error.error_len().is_none() => {
            std::str::from_utf8(&data.bytes[..error.valid_up_to()]).ok()
        }
        Err(_) => None,
    };
    let text = text.filter(|text| {
        !text
            .bytes()
            .any(|byte| byte < 0x20 && !matches!(byte, b'\t' | b'\n' | b'\r'))
    });
    let (given, bytes, in_base64) = match text {
        Some(text) => (text.to_owned(), text.len(), false),
        None => (base64(&data.bytes), data.bytes.len(), true),
    };
    json!({
        "mime_types": mime_types,
        "mime": data.mime,
        "data": given,
        "base64": in_base64,
        "bytes": bytes,
        "truncated": data.truncated,
        "timed_out": data.timed_out,
    })
}
