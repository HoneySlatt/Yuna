//! The front's decisions, driven without a process: a [`World`] plays the client and the seats'
//! Yunas around a [`Model`], and holds it to its promise, one reply for each request, or none once
//! cancelled, whatever the Yunas do.

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use proptest::prelude::*;
use serde_json::{Value, json};
use yuna_types::SeatId;

use super::super::{
    ANSWER_BOUND, CLOSE_BOUND, KILL_BOUND, LIST_BOUND, MAX_CALLS_PER_SEAT, MAX_QUEUED_PER_SEAT,
    MAX_SEATS,
};
use super::{Action, Model, reply_number};
use crate::ipc::MAX_LINE;
use crate::mcp::MAX_REPLY;
use crate::mcp::protocol::{LEGACY_REVISION, Revision};
use crate::mcp::tools::ToolResult;

/// The captures a test's front lets be in flight at once.
const MAX_CAPTURES: usize = 2;

/// A seat's Yuna, as a test plays it.
#[derive(Debug, Default)]
struct FakeYuna {
    /// The requests it read and has not answered, by the order they came.
    owed: Vec<Value>,
    /// Whether its input was closed, or it was killed: it reads no more.
    leaving: bool,
}

/// The client and the Yunas around a front, in a time of their own.
struct World {
    model: Model,
    now: Instant,
    yunas: BTreeMap<u64, FakeYuna>,
    /// The replies the client got, in order.
    replies: Vec<Value>,
}

impl World {
    fn new() -> World {
        let mut world = World {
            model: Model::new(MAX_CAPTURES),
            now: Instant::now(),
            yunas: BTreeMap::new(),
            replies: Vec::new(),
        };
        world.request(
            json!("hello"),
            "initialize",
            json!({"protocolVersion": LEGACY_REVISION}),
        );
        assert_eq!(world.replies.len(), 1);
        world.replies.clear();
        world
    }

    fn request(&mut self, id: Value, method: &str, params: Value) {
        let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.model
            .client_line(line.to_string().as_bytes(), self.now);
        self.settle();
    }

    fn call(&mut self, id: impl Into<Value>, tool: &str, arguments: Value) {
        let params = json!({"name": tool, "arguments": arguments});
        self.request(id.into(), "tools/call", params);
    }

    /// Calls a tool with a `mark` that the reply of its seat's Yuna gives back, and no other.
    fn marked_call(&mut self, id: impl Into<Value>, tool: &str, arguments: Value, mark: usize) {
        let params = json!({"name": tool, "arguments": arguments, "_meta": {"mark": mark}});
        self.request(id.into(), "tools/call", params);
    }

    fn cancel(&mut self, id: impl Into<Value>) {
        let line = json!({
            "jsonrpc": "2.0",
            "method": "notifications/cancelled",
            "params": {"requestId": id.into()},
        });
        self.model
            .client_line(line.to_string().as_bytes(), self.now);
        self.settle();
    }

    /// Does what the front asked: starts Yunas, closes inputs, passes the lines each side has.
    fn settle(&mut self) {
        while let Some(action) = self.model.next_action() {
            match action {
                Action::Start(seat) => {
                    let started = self.yunas.insert(seat.0, FakeYuna::default());
                    assert!(started.is_none(), "a handle is never reused");
                    self.model.yuna_started(seat, 1_000 + seat.0 as i32);
                }
                Action::Finish(seat) | Action::Kill(seat) => {
                    let yuna = self.yunas.get_mut(&seat.0).expect("a Yuna that runs");
                    yuna.leaving = true;
                }
            }
        }
        for (&seat, yuna) in &mut self.yunas {
            let Some(lines) = self.model.lines_for_yuna(SeatId(seat)) else {
                continue;
            };
            for line in lines.take_lines() {
                assert!(line.len() <= MAX_LINE, "a line no Yuna reads");
                let message: Value = serde_json::from_slice(&line).expect("a JSON line");
                if message["method"] == json!("notifications/cancelled") {
                    let id = &message["params"]["requestId"];
                    yuna.owed.retain(|request| request["id"] != *id);
                } else {
                    assert!(
                        !yuna.leaving,
                        "seat {seat} takes calls while its Yuna leaves"
                    );
                    yuna.owed.push(message);
                }
            }
        }
        for line in self.model.lines_for_client().take_lines() {
            self.replies
                .push(serde_json::from_slice(&line).expect("a whole JSON line"));
        }
    }

    /// `seat`'s Yuna answers the request at `index` of those it owes, well or not; nothing when
    /// it owes none.
    fn answer(&mut self, seat: u64, index: usize, failed: bool) {
        let Some(yuna) = self.yunas.get_mut(&seat) else {
            return;
        };
        if yuna.owed.is_empty() {
            return;
        }
        let request = yuna.owed.remove(index % yuna.owed.len());
        let mark = &request["params"]["_meta"]["mark"];
        let result = if failed {
            ToolResult::failed("no")
        } else if !mark.is_null() {
            ToolResult::done(json!({"by": seat, "mark": mark}))
        } else if request["params"]["arguments"]["action"] == json!("list") {
            ToolResult::done(json!({"seats": [{"seat": seat}]}))
        } else {
            ToolResult::done(json!({"by": seat}))
        };
        let line = result.into_line(request["id"].clone(), Revision::Legacy);
        self.model
            .yuna_line(SeatId(seat), line.as_bytes(), self.now);
        self.settle();
    }

    /// `seat`'s Yuna ends, with what it had written cut in the middle of a line or not.
    fn end(&mut self, seat: u64) {
        if self.yunas.remove(&seat).is_some() {
            self.model.yuna_ended(SeatId(seat), "was killed by SIGKILL");
            self.settle();
        }
    }

    fn pass(&mut self, time: Duration) {
        self.now += time;
        self.model.time_is(self.now);
        self.settle();
    }

    /// Creates a seat that its Yuna makes; gives its handle.
    fn seat(&mut self) -> u64 {
        self.call("create", "seat", json!({"action": "create"}));
        let (&seat, _) = self.yunas.last_key_value().expect("a Yuna started");
        self.answer(seat, 0, false);
        assert_eq!(self.last()["result"]["isError"], json!(false));
        seat
    }

    fn last(&self) -> &Value {
        self.replies.last().expect("a reply")
    }

    /// The last reply's text, a failure's; and its id.
    fn failure(&self) -> (&Value, &str) {
        let reply = self.last();
        assert_eq!(reply["result"]["isError"], json!(true), "{reply}");
        let text = reply["result"]["content"][0]["text"].as_str();
        (&reply["id"], text.expect("a text"))
    }

    fn json(&self) -> Value {
        let text = self.last()["result"]["content"][0]["text"].as_str();
        serde_json::from_str(text.expect("a text")).expect("a result's JSON")
    }
}

#[test]
fn nothing_starts_before_a_seat_is_created() {
    let mut world = World::new();
    world.request(json!(1), "tools/list", json!({}));
    world.request(json!(2), "ping", json!({}));
    world.call(3, "seat", json!({"action": "list"}));
    assert_eq!(world.json(), json!({"seats": []}));
    world.call(4, "windows", json!({"seat": 2}));
    assert!(
        world.failure().1.starts_with("no seat 2"),
        "{:?}",
        world.failure()
    );
    world.call(5, "clock", json!({"action": "now"}));
    assert!(
        world.failure().1.starts_with("no seat:"),
        "{:?}",
        world.failure()
    );
    world.call(6, "nothing", json!({}));
    assert_eq!(
        world.last()["error"]["message"],
        json!("Unknown tool: nothing")
    );
    assert!(world.yunas.is_empty());
    assert_eq!(world.replies.len(), 6);
}

/// A dead seat fails its own calls with the cause, and stays dead; the others go on.
#[test]
fn a_dead_yuna_fails_its_calls_alone_and_its_handle_stays_dead() {
    let mut world = World::new();
    let (first, second) = (world.seat(), world.seat());
    world.call(1, "windows", json!({"seat": first}));
    world.call(2, "windows", json!({"seat": second}));
    let before = world.replies.len();
    world.end(first);
    assert_eq!(world.replies.len(), before + 1);
    let (id, text) = world.failure();
    assert_eq!(*id, json!(1));
    assert!(text.contains("it was killed by SIGKILL"), "{text}");
    world.call(3, "outputs", json!({"action": "list", "seat": first}));
    assert!(
        world.failure().1.contains("seat 2 is dead"),
        "{:?}",
        world.failure()
    );
    world.answer(second, 0, false);
    assert_eq!(world.last()["id"], json!(2));
    assert_eq!(world.json(), json!({"by": second}));
    // Never given again.
    assert_eq!(world.seat(), 4);
}

/// What a Yuna says before it ends its programs fails its calls at once.
#[test]
fn a_panics_message_fails_the_calls_before_the_process_ends() {
    let mut world = World::new();
    let seat = world.seat();
    world.call(1, "windows", json!({"seat": seat}));
    world
        .model
        .yuna_failed(SeatId(seat), "it panicked at here: why", world.now);
    world.settle();
    assert!(world.failure().1.contains("it panicked at here: why"));
    world.end(seat);
    world.call(2, "windows", json!({"seat": seat}));
    assert!(world.failure().1.contains("it panicked at here: why"));
}

/// A Yuna that never answers: its calls are answered in its place, as actions that may still
/// happen; `seat list` says that it does not answer; `seat close` closes it all the same.
#[test]
fn a_stuck_yuna_is_answered_for_listed_as_such_and_closed() {
    let mut world = World::new();
    let (stuck, well) = (world.seat(), world.seat());
    world.call(1, "pointer", json!({"seat": stuck}));
    world.call(2, "seat", json!({"action": "list"}));
    world.answer(well, 0, false);
    let before = world.replies.len();
    world.pass(LIST_BOUND);
    assert_eq!(world.replies.len(), before + 1);
    assert_eq!(
        world.json(),
        json!({"seats": [
            {"seat": stuck, "pid": 1_002, "answering": false},
            {"seat": well},
        ]})
    );
    world.pass(ANSWER_BOUND);
    let (id, text) = world.failure();
    assert_eq!(*id, json!(1));
    assert!(text.contains("may still happen"), "{text}");
    // Its late answer has no request left.
    let before = world.replies.len();
    world.answer(stuck, 0, false);
    assert_eq!(world.replies.len(), before);
    world.call(3, "seat", json!({"action": "close", "seat": stuck}));
    assert_eq!(world.replies.len(), before);
    world.call(4, "pointer", json!({"seat": stuck}));
    assert_eq!(world.failure().1, "seat 2 is closing");
    // Killed at the bound, and answered for once it has ended.
    world.pass(CLOSE_BOUND);
    assert!(world.yunas[&stuck].leaving);
    assert_eq!(world.failure().1, "seat 2 is closing");
    world.end(stuck);
    assert_eq!(world.last()["id"], json!(3));
    assert_eq!(world.json()["closed"], json!(stuck));
    assert_eq!(world.json()["ended"], json!([1_002]));
    world.call(5, "pointer", json!({"seat": stuck}));
    assert_eq!(world.failure().1, "seat 2 is closed");
}

/// A Yuna that even SIGKILL does not end is said to be left running, and holds `seat close` for a
/// bound alone.
#[test]
fn a_yuna_that_no_signal_ends_is_left_and_told() {
    let mut world = World::new();
    let seat = world.seat();
    world.call(1, "seat", json!({"action": "close", "seat": seat}));
    world.pass(CLOSE_BOUND);
    assert!(world.yunas[&seat].leaving);
    let before = world.replies.len();
    world.pass(KILL_BOUND);
    assert_eq!(world.replies.len(), before + 1);
    assert_eq!(world.json()["ended"], json!([]));
    assert_eq!(world.json()["left_running"], json!([1_002]));
    // It still takes its place among those that end.
    assert_eq!(world.model.leaving, 1);
    world.end(seat);
    assert_eq!(world.model.leaving, 0);
}

/// `seat close` right behind `seat create` waits for the start, however long: its own bound runs
/// from there.
#[test]
fn a_seat_closed_as_it_starts_has_its_start_bounded_apart() {
    let mut world = World::new();
    world.call(1, "seat", json!({"action": "create"}));
    world.call(2, "seat", json!({"action": "close", "seat": 2}));
    world.pass(ANSWER_BOUND - Duration::from_millis(1));
    assert!(world.replies.is_empty(), "{:?}", world.replies);
    world.answer(2, 0, false);
    assert_eq!(world.last()["id"], json!(1));
    assert_eq!(world.last()["result"]["isError"], json!(false));
    world.pass(CLOSE_BOUND - Duration::from_millis(1));
    assert!(!world.yunas[&2].leaving);
    world.pass(Duration::from_millis(1));
    assert!(world.yunas[&2].leaving);
    world.end(2);
    assert_eq!(world.json()["closed"], json!(2));
}

/// `seat close` in flight as its Yuna panics is answered once that Yuna has ended, and the call
/// that made it panic gets the cause.
#[test]
fn a_close_waits_for_the_end_of_a_yuna_that_panicked() {
    let mut world = World::new();
    let seat = world.seat();
    world.call(1, "clock", json!({"action": "now", "seat": seat}));
    world.call(2, "seat", json!({"action": "close", "seat": seat}));
    let before = world.replies.len();
    world
        .model
        .yuna_failed(SeatId(seat), "it panicked at here: why", world.now);
    world.settle();
    assert_eq!(world.replies.len(), before + 1);
    let (id, text) = world.failure();
    assert_eq!(*id, json!(1));
    assert!(text.contains("it panicked at here: why"), "{text}");
    world.end(seat);
    assert_eq!(world.last()["id"], json!(2));
    assert_eq!(world.json()["ended"], json!([1_002]));
    assert_eq!(world.replies.len(), before + 2);
}

/// So does one behind a `seat create` that is refused, whatever that Yuna, without a seat, says of
/// it; and past its bounds, that Yuna is killed, then told as left.
#[test]
fn a_close_behind_a_refused_create_waits_for_the_end() {
    let mut world = World::new();
    world.call(1, "seat", json!({"action": "create"}));
    world.call(2, "seat", json!({"action": "close", "seat": 2}));
    world.answer(2, 0, true);
    world.answer(2, 0, true);
    assert_eq!(world.replies.len(), 1);
    assert_eq!(world.failure().0, &json!(1));
    world.pass(CLOSE_BOUND);
    assert_eq!(world.replies.len(), 1);
    world.pass(KILL_BOUND);
    assert_eq!(world.last()["id"], json!(2));
    assert_eq!(world.json()["left_running"], json!([1_002]));
}

/// The calls sent behind `seat create` have their whole time from the seat's creation.
#[test]
fn a_call_behind_a_slow_start_has_its_time_from_there() {
    let mut world = World::new();
    world.call(1, "seat", json!({"action": "create"}));
    world.call(2, "windows", json!({"seat": 2}));
    world.pass(ANSWER_BOUND / 2);
    world.answer(2, 0, false);
    world.pass(ANSWER_BOUND - Duration::from_millis(1));
    assert_eq!(world.replies.len(), 1);
    world.pass(Duration::from_millis(1));
    assert_eq!(world.failure().0, &json!(2));
}

/// The front stops while the kernel does not end a Yuna: its calls are answered all the same.
#[test]
fn the_calls_of_a_yuna_left_at_the_stop_are_answered() {
    let mut world = World::new();
    let (first, second) = (world.seat(), world.seat());
    world.call(1, "windows", json!({"seat": first}));
    world.call(2, "seat", json!({"action": "close", "seat": second}));
    let before = world.replies.len();
    world.model.stop();
    world.model.leave_yunas();
    world.settle();
    assert_eq!(world.replies.len(), before + 2);
    assert!(
        world.replies[before]["result"]["content"][0]["text"]
            .to_string()
            .contains("stopped before")
    );
    assert_eq!(world.json()["left_running"], json!([1_003]));
}

/// A call whose line would pass what a Yuna reads is refused, and costs no seat: a client's line
/// may grow as it is written again, by the front's number or by how a float is written.
#[test]
fn a_call_too_long_for_its_yuna_is_refused_alone() {
    let mut world = World::new();
    let seat = world.seat();
    let empty = json!({"name": "clipboard", "arguments": {"seat": seat, "text": ""}});
    let fits = "x".repeat(super::MAX_PARAMS - empty.to_string().len());
    world.call(1, "clipboard", json!({"seat": seat, "text": fits}));
    assert_eq!(world.yunas[&seat].owed.len(), 1);
    world.call(2, "clipboard", json!({"seat": seat, "text": fits + "x"}));
    assert_eq!(world.failure().0, &json!(2));
    assert!(world.failure().1.contains("past the"));
    let floats = vec!["1e15"; 80_000].join(",");
    let line = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{{\"name\":\"pointer\",\
         \"arguments\":{{\"seat\":{seat},\"x\":[{floats}]}}}}}}"
    );
    assert!(line.len() < MAX_LINE);
    world.model.client_line(line.as_bytes(), world.now);
    world.settle();
    assert_eq!(world.failure().0, &json!(3));
    // Neither `seat create` nor `seat close` leaves anything half done.
    let long = "x".repeat(MAX_LINE);
    for action in ["create", "close"] {
        let params = json!({"name": "seat", "arguments": {"action": action, "seat": seat},
            "_meta": {"long": long}});
        world.request(json!(action), "tools/call", params);
        assert_eq!(world.failure().0, &json!(action));
    }
    assert_eq!(world.yunas.len(), 1);
    world.answer(seat, 0, false);
    assert_eq!(world.json(), json!({"by": seat}));
}

/// While the client reads nothing, the front reads no Yuna: none is late for that time.
#[test]
fn time_that_the_front_held_the_yunas_back_counts_for_no_call() {
    let mut world = World::new();
    let seat = world.seat();
    world.call(1, "windows", json!({"seat": seat}));
    let before = world.replies.len();
    world.model.postpone(ANSWER_BOUND);
    world.pass(ANSWER_BOUND + ANSWER_BOUND / 2);
    assert_eq!(world.replies.len(), before);
    world.pass(ANSWER_BOUND / 2);
    assert_eq!(world.failure().0, &json!(1));
}

#[test]
fn clock_and_rest_act_on_the_only_seat_and_ask_which_among_several() {
    let mut world = World::new();
    let first = world.seat();
    world.call(1, "clock", json!({"action": "now"}));
    world.answer(first, 0, false);
    assert_eq!(world.json(), json!({"by": first}));
    let second = world.seat();
    for tool in ["clock", "rest"] {
        let arguments = |seat: Option<u64>| match (tool, seat) {
            ("clock", None) => json!({"action": "now"}),
            ("clock", Some(seat)) => json!({"action": "now", "seat": seat}),
            (_, None) => json!({}),
            (_, Some(seat)) => json!({"seat": seat}),
        };
        world.call(2, tool, arguments(None));
        assert!(
            world.failure().1.starts_with("seats 2, 3 are live"),
            "{tool}"
        );
        world.call(3, tool, arguments(Some(second)));
        world.answer(second, 0, false);
        assert_eq!(world.json(), json!({"by": second}), "{tool}");
    }
    world.call(4, "clock", json!({"action": "now", "seet": 2}));
    assert!(world.failure().1.starts_with("invalid arguments"));
}

#[test]
fn a_seventeenth_seat_is_refused_with_the_live_ones_named() {
    let mut world = World::new();
    for _ in 0..MAX_SEATS {
        world.seat();
    }
    world.pass(Duration::from_secs(7));
    world.call(1, "seat", json!({"action": "create"}));
    let (_, text) = world.failure();
    assert!(text.contains("2, last called 7 s ago; 3,"), "{text}");
    assert_eq!(world.yunas.len(), MAX_SEATS);
    // A closed one leaves its place, though its Yuna still ends.
    world.call(2, "seat", json!({"action": "close", "seat": 2}));
    world.answer(2, 0, false);
    assert_eq!(world.seat(), 18);
}

/// Seats closed and created without end never pile up Yunas that do not end.
#[test]
fn yunas_still_ending_bound_the_seats_created() {
    let mut world = World::new();
    for _ in 0..MAX_SEATS {
        let seat = world.seat();
        world.call(1, "seat", json!({"action": "close", "seat": seat}));
        world.answer(seat, 0, false);
    }
    world.call(2, "seat", json!({"action": "create"}));
    assert!(
        world.failure().1.contains("still ending"),
        "{:?}",
        world.failure()
    );
    world.end(2);
    world.seat();
}

#[test]
fn a_seat_that_cannot_be_made_is_told_why_and_leaves_nothing() {
    let mut world = World::new();
    // Refused by its Yuna: a mode it does not take.
    world.call(1, "seat", json!({"action": "create", "width": 9}));
    world.answer(2, 0, true);
    assert_eq!(world.failure(), (&json!(1), "no"));
    assert!(world.yunas[&2].leaving);
    // Its Yuna cannot start.
    world.call(2, "seat", json!({"action": "create"}));
    world.model.yuna_failed(SeatId(3), "no GPU", world.now);
    world.settle();
    let (id, text) = world.failure();
    assert_eq!(*id, json!(2));
    assert!(text.contains("could not start: no GPU"), "{text}");
    // Cancelled: no one would ever know its handle.
    let before = world.replies.len();
    world.call(3, "seat", json!({"action": "create"}));
    world.cancel(3);
    assert!(world.yunas[&4].leaving);
    assert_eq!(world.replies.len(), before);
    world.call(4, "seat", json!({"action": "list"}));
    assert_eq!(world.json(), json!({"seats": []}));
}

/// The captures in flight are bounded for all seats together, and a Yuna's unread and unanswered
/// calls for it alone, `seat close` apart.
#[test]
fn bounds_refuse_the_call_that_passes_them_alone() {
    let mut world = World::new();
    let (first, second) = (world.seat(), world.seat());
    world.call(1, "capture", json!({"seat": first}));
    world.call(2, "capture", json!({"seat": second}));
    world.call(3, "capture", json!({"seat": second}));
    assert!(world.failure().1.starts_with("2 captures are in flight"));
    world.answer(first, 0, false);
    world.call(4, "capture", json!({"seat": second}));
    let before = world.replies.len();
    for id in 0..MAX_CALLS_PER_SEAT {
        world.call(format!("a{id}"), "windows", json!({"seat": first}));
    }
    assert_eq!(world.replies.len(), before);
    world.call(5, "windows", json!({"seat": first}));
    assert!(
        world.failure().1.contains("is behind"),
        "{:?}",
        world.failure()
    );
    world.call(6, "windows", json!({"seat": second}));
    world.call(7, "seat", json!({"action": "close", "seat": first}));
    assert_eq!(world.replies.len(), before + 1);
    // Lines that no Yuna reads: `settle` is not run, which would take them.
    let text = "x".repeat(MAX_QUEUED_PER_SEAT / 2 - 1_000);
    for (id, refused) in [(8, false), (9, false), (10, true)] {
        let line = json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params":
            {"name": "keyboard", "arguments": {"seat": second, "text": text}}});
        world
            .model
            .client_line(line.to_string().as_bytes(), world.now);
        assert_eq!(!world.model.lines_for_client().is_empty(), refused, "{id}");
    }
}

#[test]
fn an_id_in_flight_is_refused_and_one_answered_may_come_again() {
    let mut world = World::new();
    let seat = world.seat();
    world.call(1, "windows", json!({"seat": seat}));
    world.call(1, "windows", json!({"seat": seat}));
    assert_eq!(world.last()["error"]["code"], json!(-32600));
    world.answer(seat, 0, false);
    assert_eq!(world.json(), json!({"by": seat}));
    world.call(1, "windows", json!({"seat": seat}));
    // The string "1" is another id than the number.
    world.call("1", "windows", json!({"seat": seat}));
    world.answer(seat, 1, false);
    assert_eq!(world.last()["id"], json!("1"));
    // A `seat list` that waits for its seats' Yunas holds its id too.
    world.call(2, "seat", json!({"action": "list"}));
    world.call(2, "windows", json!({"seat": seat}));
    assert_eq!(world.last()["error"]["code"], json!(-32600));
}

/// An id used again after the front answered for a stuck Yuna, or after a cancellation, never gets
/// the reply to the call before.
#[test]
fn an_id_used_again_never_gets_the_reply_to_the_call_before() {
    let mut world = World::new();
    let seat = world.seat();
    world.marked_call(7, "windows", json!({"seat": seat}), 1);
    world.pass(ANSWER_BOUND);
    assert!(world.failure().1.contains("no answer came"));
    world.marked_call(7, "windows", json!({"seat": seat}), 2);
    let before = world.replies.len();
    world.answer(seat, 0, false);
    assert_eq!(world.replies.len(), before, "the late reply to the first");
    world.answer(seat, 0, false);
    assert_eq!(world.json(), json!({"by": seat, "mark": 2}));
    // Cancelled as its reply was on its way.
    world.marked_call(7, "windows", json!({"seat": seat}), 3);
    let owed = world.yunas[&seat].owed[0].clone();
    world.cancel(7);
    world.marked_call(7, "windows", json!({"seat": seat}), 4);
    let before = world.replies.len();
    world
        .yunas
        .get_mut(&seat)
        .expect("it runs")
        .owed
        .insert(0, owed);
    world.answer(seat, 0, false);
    assert_eq!(world.replies.len(), before);
    world.answer(seat, 0, false);
    assert_eq!(world.json()["mark"], json!(4));
}

/// A reply that the client's id would take past the bound of a line is replaced by a failure.
#[test]
fn a_reply_that_its_id_makes_too_long_is_told() {
    let mut world = World::new();
    let seat = world.seat();
    let id = json!("x".repeat(1 << 19));
    world.request(
        id.clone(),
        "tools/call",
        json!({"name": "windows", "arguments": {"seat": seat}}),
    );
    let number = &world.yunas[&seat].owed[0]["id"];
    let long = "y".repeat(MAX_REPLY - (1 << 19));
    let line = format!("{{\"id\":{number},\"result\":\"{long}\"}}");
    world
        .model
        .yuna_line(SeatId(seat), line.as_bytes(), world.now);
    world.settle();
    assert_eq!(world.failure().0, &id);
    assert!(world.failure().1.contains("would pass"));
}

/// The front reads a reply's number from its line's start, on what serde_json writes: an object's
/// keys in their order. Should a feature of another crate's change that, this fails.
#[test]
fn a_reply_starts_with_its_number() {
    let result = ToolResult::done(json!({"id": 3}));
    for revision in [Revision::Modern, Revision::Legacy] {
        let line = result.clone().into_line(json!(70), revision);
        let (number, rest) = reply_number(line.as_bytes()).expect("a number");
        assert_eq!(number, 70);
        assert_eq!([b"{\"id\":70", rest].concat(), line.as_bytes());
    }
    for line in [
        "",
        "{",
        "{\"id\":",
        "{\"id\":7",
        "{\"id\":null,",
        "{\"id\":\"7\",",
        "{\"id\":99999999999999999999,",
        "{\"jsonrpc\":\"2.0\"}",
    ] {
        assert_eq!(reply_number(line.as_bytes()), None, "{line}");
    }
}

/// Something that happens around the front.
#[derive(Debug, Clone)]
enum Event {
    /// The client calls a tool of a seat, or `seat` itself, under one of a few ids, some of
    /// which are then in flight already.
    Call {
        id: u8,
        tool: u8,
        seat: u64,
    },
    Cancel {
        id: u8,
    },
    /// A Yuna answers a request it owes, in any order.
    Answer {
        seat: u64,
        index: usize,
        failed: bool,
    },
    /// A Yuna writes a reply to a request that another owes, or that none does.
    Stray {
        seat: u64,
        index: usize,
    },
    /// A Yuna says why it cannot go on.
    Fail {
        seat: u64,
    },
    /// A Yuna's process ends.
    End {
        seat: u64,
    },
    Pass {
        milliseconds: u64,
    },
}

fn event() -> impl Strategy<Value = Event> {
    let seat = 1..8u64;
    prop_oneof![
        6 => (0..12u8, 0..9u8, seat.clone()).prop_map(|(id, tool, seat)| Event::Call { id, tool, seat }),
        1 => (0..12u8).prop_map(|id| Event::Cancel { id }),
        6 => (seat.clone(), 0..4usize, prop::bool::weighted(0.2))
            .prop_map(|(seat, index, failed)| Event::Answer { seat, index, failed }),
        1 => (seat.clone(), 0..8usize).prop_map(|(seat, index)| Event::Stray { seat, index }),
        1 => seat.clone().prop_map(|seat| Event::Fail { seat }),
        1 => seat.prop_map(|seat| Event::End { seat }),
        2 => (0..70_000u64).prop_map(|milliseconds| Event::Pass { milliseconds }),
    ]
}

/// The replies each id is owed, less those it got.
#[derive(Debug, Default)]
struct Owed {
    replies: HashMap<String, usize>,
    /// The mark and the seat of the call each id was last taken for.
    calls: HashMap<String, (usize, u64)>,
}

impl Owed {
    fn of(&mut self, id: &Value) -> &mut usize {
        self.replies.entry(id.to_string()).or_default()
    }

    /// Checks off the replies that came: never one more than an id is owed, and a Yuna's own only
    /// when it is the reply of the call's seat to that call.
    fn take(&mut self, replies: &mut Vec<Value>) {
        for reply in replies.drain(..) {
            let owed = self.of(&reply["id"]);
            assert!(*owed > 0, "a reply too many: {reply}");
            *owed -= 1;
            let Some(text) = reply["result"]["content"][0]["text"].as_str() else {
                continue;
            };
            assert_ne!(text, "stray", "a reply of no call's");
            let by_a_yuna: Value = serde_json::from_str(text).unwrap_or_default();
            if !by_a_yuna["mark"].is_null() {
                let (mark, seat) = self.calls[&reply["id"].to_string()];
                assert_eq!(by_a_yuna["mark"], json!(mark), "another call's: {reply}");
                if seat != 0 {
                    assert_eq!(by_a_yuna["by"], json!(seat), "another seat's: {reply}");
                }
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 2_000,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    /// One reply for each request, or none once cancelled, whatever comes in whatever order; and
    /// once every Yuna has ended, none is left waiting.
    #[test]
    fn each_request_gets_one_reply_or_none_once_cancelled(
        events in prop::collection::vec(event(), 1..120),
        by_time in any::<bool>(),
    ) {
        let mut world = World::new();
        let mut owed = Owed::default();
        for (mark, event) in events.into_iter().enumerate() {
            match event {
                Event::Call { id, tool, seat } => {
                    let in_flight = *owed.of(&json!(id));
                    *owed.of(&json!(id)) += 1;
                    let (tool, arguments) = match tool {
                        0 | 1 => ("seat", json!({"action": "create"})),
                        2 => ("seat", json!({"action": "list"})),
                        3 => ("seat", json!({"action": "close", "seat": seat})),
                        4 => ("capture", json!({"seat": seat})),
                        5 => ("clock", json!({"action": "now"})),
                        6 => ("unknown", json!({})),
                        _ => ("windows", json!({"seat": seat})),
                    };
                    if in_flight == 0 {
                        // The seat that must answer; 0 for one the front chooses.
                        let seat = arguments["seat"].as_u64().unwrap_or(0);
                        owed.calls.insert(json!(id).to_string(), (mark, seat));
                    }
                    world.marked_call(id, tool, arguments, mark);
                }
                Event::Cancel { id } => {
                    // Those answered are checked off already: one owed is in flight.
                    let in_flight = owed.of(&json!(id));
                    prop_assert!(*in_flight <= 1);
                    *in_flight = 0;
                    world.cancel(id);
                }
                Event::Answer { seat, index, failed } => world.answer(seat, index, failed),
                Event::Stray { seat, index } => {
                    let others: Vec<Value> = world
                        .yunas
                        .iter()
                        .filter(|&(&other, _)| other != seat)
                        .flat_map(|(_, yuna)| &yuna.owed)
                        .map(|request| request["id"].clone())
                        .collect();
                    let number = others.get(index).cloned().unwrap_or(json!(u64::MAX));
                    let line = ToolResult::failed("stray").into_line(number, Revision::Legacy);
                    for line in [line.as_bytes(), b"{\"id\":", b"not JSON"] {
                        world.model.yuna_line(SeatId(seat), line, world.now);
                    }
                    world.settle();
                }
                Event::Fail { seat } => {
                    if world.yunas.contains_key(&seat) {
                        world.model.yuna_failed(SeatId(seat), "why", world.now);
                        world.settle();
                    }
                }
                Event::End { seat } => world.end(seat),
                Event::Pass { milliseconds } => world.pass(Duration::from_millis(milliseconds)),
            }
            owed.take(&mut world.replies);
            prop_assert_eq!(world.model.waiting(), owed.replies.values().sum::<usize>());
            prop_assert_eq!(world.model.next_deadline().is_some(), !world.model.calls.is_empty());
            prop_assert!(world.model.seats.len() <= MAX_SEATS);
        }
        // Either way, what is still owed comes: by the bounds, or by the Yunas' ends.
        if by_time {
            world.pass(ANSWER_BOUND + CLOSE_BOUND);
            world.pass(KILL_BOUND);
        } else {
            world.model.stop();
            for seat in world.yunas.keys().copied().collect::<Vec<_>>() {
                world.end(seat);
            }
            prop_assert_eq!(world.model.leaving, 0);
        }
        owed.take(&mut world.replies);
        prop_assert!(owed.replies.values().all(|&owed| owed == 0), "never answered: {:?}", owed);
        prop_assert_eq!(world.model.waiting(), 0);
    }
}
