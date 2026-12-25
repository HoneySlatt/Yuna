//! The tools `yuna mcp` offers, their schemas, their arguments and how their results are told
//! ([ADR-0033](../../../../../docs/adr/0033-the-mcp-server.md)). What each does is in the
//! server's modules (`../mod.rs` names them).
//!
//! Each tool that does several things takes an `action`. A result is a JSON object, given once,
//! as a text block of `content`, a capture's image after it, never as `structuredContent`, so
//! that every client gives its model the same
//! ([ADR-0178](../../../../../docs/adr/0178-a-tools-result-given-once-in-content.md)); a failure
//! is a text with `isError`, which the model reads and may correct.
//!
//! The tools' contract with the client is in three layers, a module each:
//!
//! - `schemas.rs`: every tool's definition, as `tools/list` gives it;
//! - `arguments.rs`: each tool's arguments, read with serde;
//! - `results.rs`: a tool's result, and how each thing a tool tells is given as JSON.
//!
//! They are cut by layer rather than by tool: the definitions are one list in a fixed order,
//! and the results share their parts across tools, a rectangle or a program's end. `bounds.rs`
//! holds the bounds in bytes of a reply and what each part of one costs in its line, which the
//! results and the server's modules keep, and `reservations.rs` what a call that waits reserves
//! for its answer, and the bound on their sum
//! ([ADR-0179](../../../../../docs/adr/0179-replies-bounded-in-bytes-reserved-at-a-calls-start.md)).
//! This module holds the bounds the layers name, and the tests of the other three.

mod arguments;
mod bounds;
mod reservations;
mod results;
mod schemas;

use std::time::Duration;

pub use arguments::{
    AccessibilityCall, ButtonCall, CaptureCall, ClipboardCall, ClockCall, EventsCall, FramesCall,
    KeyboardCall, OutputsCall, PointerCall, RestCall, SeatCall, SpawnCall, WindowsCall,
    WorkspacesCall, advance_length, arguments, clipboard_bytes, first_text_type,
};
pub use bounds::{
    MAX_REPLY, MAX_TEXT_REPLY, TextBudget, bounded_line, char_cost, string_cost, text_block_cost,
};
pub use reservations::{
    MAX_PROMISED, capture_reservation, clipboard_reservation, closing_reservation,
    listing_reservation, reserved_line, spawn_reservation,
};
pub use results::{
    ClipboardData, CopiedCapture, MAX_CLOSING_PIDS, ToolResult, capture_json, clipboard_json,
    containment_name, events_json, frames_json, log_json, log_text_budget, pointer_json,
    program_exited_json, program_json, rest_json, seat_closed_json, window_json, workspaces_json,
};
// An output's shape is the IPC socket's (ADR-0180), as a window's and a workspace's are.
pub(crate) use crate::ipc::output_json;
pub use schemas::definitions;

/// The longest a call may wait: under the 60 s at which Codex gives up on a call by default
/// ([survey](../../../../../docs/survey.md#agents-and-mcp)).
pub const MAX_WAIT: Duration = Duration::from_secs(50);

/// How many calls may wait at once, `windows`', `events`', `clipboard get`'s, `rest`'s and
/// `accessibility`'s, and programs waiting for their seat's bus, together; past it, a call that
/// would wait is refused. What they reserve for their answers is bounded too, by
/// [`MAX_PROMISED`]: 31 calls that reserve 1 MiB each fill it, so that 64 wait only when most
/// reserve less, a `clipboard get` of a few bytes or a `spawn` waiting for its seat's bus.
pub const MAX_WAITING_CALLS: usize = 64;

/// How many windows a page of `windows` lists at most, and by default once it pages: a window
/// takes about 100 tokens of an agent's context, so that a page stays near 13,000, under the
/// 25,000 of tool output Claude Code takes by default
/// ([ADR-0153](../../../../../docs/adr/0153-one-event-stream-marks-at-the-change-mcps-log-per-seat-the-bound.md)).
pub const MAX_WINDOWS_PER_PAGE: usize = 128;

/// How many frames a reply of `frames` gives at most: a frame takes about 120 tokens of an
/// agent's context.
pub const MAX_FRAMES_PER_REPLY: usize = 32;

/// How many inputs, and commits, a reply of `frames` gives at most each: some 40 tokens each, so
/// that a reply stays under 25,000 tokens, Claude Code's default for tool output: about 24,000 at
/// the worst.
pub const MAX_RECORDS_PER_REPLY: usize = 256;

/// How many bytes of a log `spawn log` gives by default.
pub const DEFAULT_LOG_READ: u64 = 64 << 10;

/// How many bytes of a log `spawn log` reads at most. Its text stops earlier, at a character's
/// edge, where its reply's text block would pass [`MAX_TEXT_REPLY`]
/// (`log_text_budget`): a byte costs up to 7 in the line, a control character.
pub const MAX_LOG_READ: u64 = 1 << 20;

/// The most bytes of data `clipboard get` gives: 1 MiB. Its reply gives it once, in its text
/// block, the result's JSON escaped again as a string: data in base64 takes 4/3 of its bytes;
/// text holds no control character JSON writes in six bytes, `\u00XX`, which goes in base64
/// (`clipboard_json`), so that a byte takes 4 at most, a quote or a backslash escaped once then
/// twice: 4 MiB, under the [`MAX_REPLY`] a reply may take, 7 MiB, and the replies that may wait
/// ([`MAX_QUEUED_OUTPUT`](super::MAX_QUEUED_OUTPUT)), 16 MiB.
pub const MAX_CLIPBOARD_BYTES: usize = 1 << 20;

/// The most bytes of text `clipboard set` takes: 256 KiB, a quarter of a request's line
/// ([`MAX_LINE`](crate::ipc::MAX_LINE)), so that any text but control characters fits it once
/// escaped as JSON. A client that escapes all but ASCII writes a character of 2 or 3 bytes as
/// `\uXXXX`, 6 bytes, and one of 4 bytes as two of them, 12: three times its length at most.
pub const MAX_CLIPBOARD_TEXT_BYTES: usize = 256 << 10;

/// How many bytes of data `clipboard get` gives by default: 64 KiB, more than a text copied by
/// hand, small beside a model's context.
pub const DEFAULT_CLIPBOARD_BYTES: usize = 64 << 10;

/// The text types `clipboard get` reads by default, the first a selection offers: UTF-8 first,
/// in Wayland's name, then X11's, then the others.
const TEXT_TYPES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
    "TEXT",
];

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::{Map, Value, json};

    use super::arguments::Button;
    use super::*;
    use crate::OutputMode;
    use crate::colour::{SurfaceColourDescription, SurfaceRole};
    use crate::compositor::{ClientProcess, OutputDescription, WindowDescription};
    use crate::mcp::events::{EventLog, Kind};
    use crate::mcp::programs::{End, ProgramWakes};
    use crate::mcp::protocol::Revision;
    use crate::rest::{RestCounts, Source};
    use crate::xwayland::Selection;
    use yuna_colour::description::{
        Chromaticities, Description, Luminances, PG32UCDM, TransferFunction,
    };
    use yuna_types::{OutputId, Rect, SeatId, WindowId, WindowShell, WorkspaceId};

    fn args(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn tools_are_listed_in_a_fixed_order_each_with_an_object_schema() {
        let tools = definitions();
        let names: Vec<&str> = tools
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|tool| tool["name"].as_str())
            .collect();
        assert_eq!(
            names,
            [
                "seat",
                "outputs",
                "workspaces",
                "spawn",
                "windows",
                "events",
                "frames",
                "accessibility",
                "capture",
                "pointer",
                "keyboard",
                "clipboard",
                "clock",
                "rest"
            ]
        );
        for tool in tools.as_array().into_iter().flatten() {
            assert_eq!(tool["inputSchema"]["type"], json!("object"), "{tool}");
            assert_eq!(tool["inputSchema"]["additionalProperties"], json!(false));
        }
    }

    #[test]
    fn each_property_a_schema_names_is_read_by_its_arguments() {
        // Every property of each schema, given alone with a valid action, is accepted or
        // refused for its action, never as an unknown field.
        assert!(matches!(
            arguments(args(json!({
                "action": "create", "width": 1920, "height": 1080, "rate": 60, "scale": 1
            }))),
            Ok(SeatCall::Create {
                width: Some(1920),
                ..
            })
        ));
        assert!(matches!(
            arguments(args(json!({"action": "close", "seat": 2}))),
            Ok(SeatCall::Close { seat: 2 })
        ));
        let outputs: Result<OutputsCall, _> = arguments(args(json!({
            "action": "create", "seat": 2, "width": 1920, "height": 1080, "rate": 60, "scale": 1
        })));
        assert!(matches!(
            outputs,
            Ok(OutputsCall::Create {
                width: Some(1920),
                ..
            })
        ));
        assert!(matches!(
            arguments(args(json!({"action": "remove", "seat": 2, "output": 2}))),
            Ok(OutputsCall::Remove { output: 2, .. })
        ));
        assert!(matches!(
            arguments(args(
                json!({"action": "create", "seat": 2, "name": "web", "output": 3})
            )),
            Ok(WorkspacesCall::Create {
                output: Some(3),
                ..
            })
        ));
        assert!(matches!(
            arguments(args(json!({
                "action": "move_window", "seat": 2, "window": 1, "workspace": "b"
            }))),
            Ok(WorkspacesCall::MoveWindow { window: 1, .. })
        ));
        let spawn: Result<SpawnCall, _> = arguments(args(json!({
            "action": "start", "seat": 2, "command": ["vkcube"], "env": {"A": "b"}, "cwd": "/tmp"
        })));
        assert!(matches!(spawn, Ok(SpawnCall::Start { .. })));
        assert!(matches!(
            arguments(args(
                json!({"action": "stop", "seat": 2, "program": 1, "force": true})
            )),
            Ok(SpawnCall::Stop {
                program: 1,
                force: true,
                ..
            })
        ));
        let windows: Result<WindowsCall, _> = arguments(args(
            json!({"seat": 2, "app_id": "a", "pid": 3, "wait_ms": 10}),
        ));
        assert!(windows.is_ok());
        assert!(matches!(
            arguments(args(json!({
                "action": "click", "seat": 2, "button": "right", "x": 1, "y": 2, "output": 3
            }))),
            Ok(PointerCall::Click(ButtonCall {
                button: Button::Right,
                x: Some(_),
                ..
            }))
        ));
        assert!(matches!(
            arguments(args(
                json!({"action": "scroll", "seat": 2, "dx": 1, "dy": -2})
            )),
            Ok(PointerCall::Scroll { .. })
        ));
        assert!(matches!(
            arguments(args(json!({"action": "press", "seat": 2}))),
            Ok(PointerCall::Press(ButtonCall {
                button: Button::Left,
                ..
            }))
        ));
        assert!(matches!(
            arguments(args(json!({"action": "tap", "seat": 2, "keys": "ctrl+t"}))),
            Ok(KeyboardCall::Tap { .. })
        ));
        assert!(matches!(
            arguments(args(json!({"action": "type", "seat": 2, "text": "é"}))),
            Ok(KeyboardCall::Type { .. })
        ));
        assert!(matches!(
            arguments(args(
                json!({"action": "preedit", "seat": 2, "text": "にほ"})
            )),
            Ok(KeyboardCall::Preedit { .. })
        ));
        assert!(matches!(
            arguments(args(json!({
                "action": "layout", "seat": 2, "layout": "us,ru", "variant": ",phonetic",
                "options": "grp:alt_shift_toggle"
            }))),
            Ok(KeyboardCall::Layout {
                variant: Some(_),
                options: Some(_),
                ..
            })
        ));
        assert!(matches!(
            arguments(args(json!({"action": "advance", "by_ms": 4.5}))),
            Ok(ClockCall::Advance {
                seat: None,
                by_ms: Some(_),
                by_ns: None
            })
        ));
    }

    /// `clock` is read through one struct for its two actions: each still takes its own fields
    /// alone, and an unknown field, action or type is refused.
    #[test]
    fn clock_refuses_what_its_action_does_not_take() {
        let read = |value: Value| arguments::<ClockCall>(args(value));
        assert!(matches!(
            read(json!({"action": "now", "seat": 3})),
            Ok(ClockCall::Now { seat: Some(3) })
        ));
        for refused in [
            json!({"action": "now", "by_ns": 1}),
            json!({"action": "now", "by_ms": 1.0}),
            json!({"action": "stop"}),
            json!({"action": "advance", "by": 1}),
            json!({"action": "advance", "by_ns": -1}),
            json!({"action": "advance", "seat": "3"}),
            json!({"by_ns": 1}),
            json!({}),
        ] {
            assert!(read(refused.clone()).is_err(), "{refused} was read");
        }
    }

    #[test]
    fn configure_reads_every_value_of_a_mode_and_needs_its_output() {
        let call: Result<OutputsCall, _> = arguments(args(json!({
            "action": "configure", "seat": 2, "output": 3, "width": 1280, "height": 720,
            "rate": 120, "scale": 2, "vrr_min": 48, "hdr": true
        })));
        assert!(
            matches!(
                call,
                Ok(OutputsCall::Configure {
                    seat: 2,
                    output: 3,
                    width: Some(1280),
                    height: Some(720),
                    vrr_min: Some(_),
                    hdr: Some(true),
                    ..
                })
            ),
            "{call:?}"
        );
        assert!(matches!(
            arguments(args(json!({"action": "configure", "seat": 2, "output": 1}))),
            Ok(OutputsCall::Configure {
                width: None,
                rate: None,
                hdr: None,
                ..
            })
        ));
        assert!(
            arguments::<OutputsCall>(args(json!({"action": "configure", "seat": 2, "scale": 1})))
                .is_err()
        );
    }

    #[test]
    fn unknown_fields_actions_and_wrong_types_are_refused() {
        assert!(
            arguments::<OutputsCall>(args(json!({"action": "list", "seat": 2, "x": 1}))).is_err()
        );
        // Every tool but `clock` and `rest` must name its seat.
        assert!(arguments::<OutputsCall>(args(json!({"action": "list"}))).is_err());
        assert!(arguments::<WindowsCall>(args(json!({}))).is_err());
        assert!(
            arguments::<PointerCall>(args(json!({"action": "click", "seat": 2, "z": 1}))).is_err()
        );
        assert!(
            arguments::<PointerCall>(args(json!({"action": "click", "seat": 2, "button": "x"})))
                .is_err()
        );
        assert!(arguments::<KeyboardCall>(args(json!({"action": "tap", "seat": 2}))).is_err());
        assert!(arguments::<KeyboardCall>(args(json!({"action": "preedit", "seat": 2}))).is_err());
        assert!(arguments::<KeyboardCall>(args(json!({"action": "layout", "seat": 2}))).is_err());
        assert!(
            arguments::<KeyboardCall>(args(
                json!({"action": "layout", "seat": 2, "layout": "fr", "model": "pc104"})
            ))
            .is_err()
        );
        assert!(arguments::<OutputsCall>(args(json!({"action": "rotate"}))).is_err());
        assert!(arguments::<OutputsCall>(args(json!({}))).is_err());
        assert!(arguments::<OutputsCall>(args(json!({"action": "create", "width": -1}))).is_err());
        assert!(arguments::<WindowsCall>(args(json!({"seat": 2, "wait": 1}))).is_err());
        assert!(arguments::<SpawnCall>(args(json!({"action": "start", "seat": 2}))).is_err());
    }

    #[test]
    fn vrr_hdr_and_colour_are_named_read_and_their_wrong_types_refused() {
        let tools = definitions();
        let property = |tool: usize, name: &str| {
            tools[tool]["inputSchema"]["properties"][name]["type"].clone()
        };
        for tool in [0, 1] {
            assert_eq!(
                property(tool, "vrr_min"),
                json!("number"),
                "{}",
                tools[tool]["name"]
            );
            assert_eq!(
                property(tool, "hdr"),
                json!("boolean"),
                "{}",
                tools[tool]["name"]
            );
        }
        assert_eq!(tools[4]["name"], json!("windows"));
        assert_eq!(property(4, "colour"), json!("boolean"));

        let seat: Result<SeatCall, _> = arguments(args(
            json!({"action": "create", "vrr_min": 48, "hdr": true}),
        ));
        assert!(
            matches!(seat, Ok(SeatCall::Create { vrr_min: Some(min), hdr: Some(true), .. })
                if min == 48.0),
            "{seat:?}"
        );
        let outputs: Result<OutputsCall, _> = arguments(args(json!({
            "action": "create", "seat": 2, "vrr_min": 47.952, "hdr": false
        })));
        assert!(
            matches!(outputs, Ok(OutputsCall::Create { vrr_min: Some(min), hdr: Some(false), .. })
                if min == 47.952),
            "{outputs:?}"
        );
        // Absent, they leave the mode as it was.
        assert!(matches!(
            arguments(args(json!({"action": "create"}))),
            Ok(SeatCall::Create {
                vrr_min: None,
                hdr: None,
                ..
            })
        ));
        let windows: WindowsCall =
            arguments(args(json!({"seat": 2, "colour": true}))).expect("windows' arguments");
        assert!(windows.colour);
        let windows: WindowsCall = arguments(args(json!({"seat": 2}))).expect("windows' arguments");
        assert!(!windows.colour);

        for wrong in [json!("48"), json!(true), json!([48])] {
            let call = json!({"action": "create", "vrr_min": wrong});
            assert!(
                arguments::<SeatCall>(args(call)).is_err(),
                "vrr_min {wrong}"
            );
            let call = json!({"action": "create", "seat": 2, "vrr_min": wrong});
            assert!(
                arguments::<OutputsCall>(args(call)).is_err(),
                "vrr_min {wrong}"
            );
        }
        for wrong in [json!("true"), json!(1), json!({})] {
            let call = json!({"action": "create", "hdr": wrong});
            assert!(arguments::<SeatCall>(args(call)).is_err(), "hdr {wrong}");
            let call = json!({"action": "create", "seat": 2, "hdr": wrong});
            assert!(arguments::<OutputsCall>(args(call)).is_err(), "hdr {wrong}");
            let call = json!({"seat": 2, "colour": wrong});
            assert!(
                arguments::<WindowsCall>(args(call)).is_err(),
                "colour {wrong}"
            );
        }
        // Only `create` takes them.
        assert!(
            arguments::<OutputsCall>(args(json!({"action": "list", "seat": 2, "hdr": true})))
                .is_err()
        );
        assert!(arguments::<SeatCall>(args(json!({"action": "list", "vrr_min": 48}))).is_err());
    }

    #[test]
    fn an_outputs_vrr_range_and_hdr_monitor_are_listed_null_when_it_has_none() {
        let fixed = OutputMode::new(1920, 1080, 240.0, 1.0).expect("a mode");
        let description = |mode: OutputMode| OutputDescription {
            id: OutputId(3),
            seat: SeatId(2),
            name: "HEADLESS-3".to_owned(),
            mode,
            rect: Rect {
                x: 0.0,
                y: 0.0,
                w: 1920.0,
                h: 1080.0,
            },
        };
        let plain = output_json(&description(fixed));
        assert_eq!(plain["vrr"], Value::Null);
        assert_eq!(plain["hdr"], Value::Null);
        let vrr_hdr = fixed
            .with_vrr(47.952)
            .expect("a range twice as wide")
            .with_hdr(PG32UCDM);
        let listed = output_json(&description(vrr_hdr));
        assert_eq!(listed["vrr"], json!({"min": 47.952, "max": 240.0}));
        assert_eq!(listed["hdr"], json!("PG32UCDM"));
    }

    #[test]
    fn a_window_names_its_shell() {
        let mut window = WindowDescription {
            id: WindowId(4),
            shell: WindowShell::X11,
            app_id: Some("XTerm".to_owned()),
            title: Some("xterm".to_owned()),
            pid: Some(4242),
            seat: SeatId(2),
            output: None,
            workspace_id: Some(WorkspaceId(3)),
            workspace: None,
            rect: None,
            place: None,
            motion_ends: None,
            focused: true,
            floating: false,
            fullscreen: false,
            minimised: false,
            unresponsive: false,
        };
        let listed = window_json(&window, None);
        assert_eq!(listed["shell"], json!("x11"));
        assert_eq!(listed["minimised"], json!(false));
        assert_eq!(listed["app_id"], json!("XTerm"));
        assert_eq!(listed["pid"], json!(4242));
        assert_eq!(listed["workspace_id"], json!(3));
        assert_eq!(listed["workspace"], Value::Null);
        window.shell = WindowShell::Xdg;
        assert_eq!(window_json(&window, None)["shell"], json!("xdg"));
    }

    #[test]
    fn a_windows_colours_come_only_when_asked_with_unnamed_primaries_as_numbers() {
        let window = WindowDescription {
            id: WindowId(1),
            shell: WindowShell::Xdg,
            app_id: None,
            title: None,
            pid: None,
            seat: SeatId(2),
            output: None,
            workspace_id: None,
            workspace: None,
            rect: None,
            place: None,
            motion_ends: None,
            focused: false,
            floating: false,
            fullscreen: false,
            minimised: false,
            unresponsive: false,
        };
        assert_eq!(window_json(&window, None).get("colours"), None);
        assert_eq!(window_json(&window, Some(&[]))["colours"], json!([]));

        let primaries = Chromaticities {
            red: (680_000, 320_000),
            green: (265_000, 690_000),
            blue: (150_000, 60_000),
            white: (312_700, 329_000),
        };
        let declared = SurfaceColourDescription {
            role: SurfaceRole::Popup,
            description: Description {
                transfer_function: TransferFunction::Gamma22,
                primaries,
                named_primaries: None,
                luminances: Luminances {
                    min: 2_000,
                    max: 80,
                    reference: 80,
                },
                target_primaries: primaries,
                target_luminance: (5, 400),
                max_cll: Some(400),
                max_fall: None,
            },
        };
        let p3 = json!({
            "red": [0.68, 0.32], "green": [0.265, 0.69], "blue": [0.15, 0.06],
            "white": [0.3127, 0.329],
        });
        assert_eq!(
            window_json(&window, Some(&[declared]))["colours"],
            json!([{
                "role": "popup",
                "transfer_function": "gamma22",
                "primaries": p3,
                "luminances": {"min": 0.2, "max": 80, "reference": 80},
                "target_primaries": p3,
                "target_luminance": {"min": 0.0005, "max": 400},
                "max_cll": 400,
                "max_fall": null,
                "intent": "perceptual",
            }])
        );
    }

    #[test]
    fn frames_reads_its_seat_output_and_cursor() {
        let call: FramesCall = arguments(args(json!({"seat": 2, "output": 3, "after": 7})))
            .expect("frames' arguments");
        assert_eq!((call.seat, call.output, call.after), (2, 3, Some(7)));
        let call: FramesCall =
            arguments(args(json!({"seat": 2, "output": 3}))).expect("frames' arguments");
        assert_eq!(call.after, None);
        assert!(arguments::<FramesCall>(args(json!({"seat": 2}))).is_err());
        assert!(
            arguments::<FramesCall>(args(json!({"seat": 2, "output": 3, "wait_ms": 5}))).is_err()
        );
    }

    #[test]
    fn events_and_spawns_new_actions_read_their_arguments() {
        let call: EventsCall = arguments(args(json!({
            "seat": 2, "after": 7, "kinds": ["window_opened", "client_left"], "wait_ms": 10
        })))
        .expect("events' arguments");
        assert_eq!(call.after, Some(7));
        assert_eq!(call.kinds, Some(vec![Kind::WindowOpened, Kind::ClientLeft]));
        let call: EventsCall = arguments(args(json!({"seat": 2}))).expect("events' arguments");
        assert_eq!((call.after, call.kinds, call.wait_ms), (None, None, 0));
        assert!(arguments::<EventsCall>(args(json!({"seat": 2, "kinds": ["nope"]}))).is_err());
        assert!(arguments::<EventsCall>(args(json!({"seat": 2, "from": 1}))).is_err());
        // The schema names every kind serde reads, and nothing else.
        let tools = definitions();
        let events = tools
            .as_array()
            .into_iter()
            .flatten()
            .find(|tool| tool["name"] == json!("events"))
            .expect("the events tool");
        let names = &events["inputSchema"]["properties"]["kinds"]["items"]["enum"];
        for name in names.as_array().expect("the kinds") {
            let call = json!({"seat": 2, "kinds": [name]});
            assert!(arguments::<EventsCall>(args(call)).is_ok(), "{name}");
        }
        assert_eq!(names.as_array().map(Vec::len), Some(Kind::ALL.len()));

        assert!(matches!(
            arguments(args(
                json!({"action": "log", "seat": 2, "program": 1, "from": 5,
                                  "max_bytes": 9})
            )),
            Ok(SpawnCall::Log {
                from: Some(5),
                max_bytes: Some(9),
                ..
            })
        ));
        assert!(matches!(
            arguments(args(json!({"action": "slow", "seat": 2, "program": 1,
                                  "run_percent": 50}))),
            Ok(SpawnCall::Slow {
                run_percent: 50,
                ..
            })
        ));
        assert!(matches!(
            arguments(args(json!({"action": "freeze", "seat": 2, "program": 1}))),
            Ok(SpawnCall::Freeze { program: 1, .. })
        ));
        assert!(matches!(
            arguments(args(json!({"action": "thaw", "seat": 2, "program": 1}))),
            Ok(SpawnCall::Thaw { program: 1, .. })
        ));
        assert!(
            arguments::<SpawnCall>(args(json!({"action": "slow", "seat": 2, "program": 1})))
                .is_err()
        );
        assert!(
            arguments::<SpawnCall>(args(
                json!({"action": "slow", "seat": 2, "program": 1, "run_percent": 300})
            ))
            .is_err()
        );
        assert!(
            arguments::<SpawnCall>(args(
                json!({"action": "freeze", "seat": 2, "program": 1, "force": true})
            ))
            .is_err()
        );
    }

    /// A program's exit, recorded on its seat's log as the server records it, gives its number,
    /// time and kind, and how it ended. The compositor's events are the IPC socket's
    /// (`ipc/log.rs`'s tests).
    #[test]
    fn a_program_exited_gives_its_number_time_kind_and_end() {
        let seat = SeatId(2);
        let mut log = EventLog::default();
        log.add_seat(seat);
        log.record(
            seat,
            40,
            Kind::ProgramExited,
            None,
            program_exited_json(4, End::Killed(9)),
        );
        log.record(
            seat,
            41,
            Kind::ProgramExited,
            None,
            program_exited_json(5, End::Exited(0)),
        );
        let reading = log.read(seat, 0, None, 256);
        let events = events_json(&reading, false);
        assert_eq!(
            events,
            json!({"events": [
                {"seq": 1, "time_ns": 40, "kind": "program_exited", "program": 4,
                 "exit_code": null, "signal": 9},
                {"seq": 2, "time_ns": 41, "kind": "program_exited", "program": 5,
                 "exit_code": 0, "signal": null},
            ], "next": 2, "missed": 0})
        );
    }

    /// `events` stops before the event that would take its text block past 1 MiB, its first
    /// always given, and its `next` is then the last event given: reading on from it gives every
    /// event once. 256 events whose texts are all control characters would pass it (ADR-0179).
    #[test]
    fn events_stop_before_1_mib_and_read_on_from_next() {
        use crate::mcp::events::MAX_EVENTS_PER_REPLY;
        let seat = SeatId(2);
        let mut log = EventLog::default();
        log.add_seat(seat);
        let text = "\u{1}".repeat(512);
        let count = 300;
        for n in 1..=count {
            let fields = json!({ "window": n, "app_id": text, "title": text, "pid": i32::MAX });
            log.record(seat, n, Kind::WindowOpened, Some(WindowId(n)), fields);
        }
        let mut after = 0;
        let mut told = Vec::new();
        let mut sizes = Vec::new();
        loop {
            let reading = log.read(seat, after, None, MAX_EVENTS_PER_REPLY);
            let answer = events_json(&reading, false);
            let cost = text_block_cost(&answer);
            assert!(cost <= MAX_TEXT_REPLY, "{cost}");
            let seqs: Vec<u64> = answer["events"]
                .as_array()
                .expect("a list")
                .iter()
                .map(|event| event["seq"].as_u64().expect("a seq"))
                .collect();
            let Some(&last) = seqs.last() else {
                assert_eq!(answer["next"], json!(count));
                break;
            };
            if last < count {
                assert_eq!(answer["next"], json!(last), "{seqs:?}");
            }
            sizes.push(seqs.len());
            told.extend(seqs);
            after = answer["next"].as_u64().expect("a cursor");
        }
        assert_eq!(told, (1..=count).collect::<Vec<u64>>());
        // Cut by its bytes, not by its 256 events: one more would not have fitted.
        assert!(sizes[0] < MAX_EVENTS_PER_REPLY, "{sizes:?}");
        let one = text_block_cost(&log.read(seat, 0, None, 1).events[0].value());
        let first = log.read(seat, 0, None, sizes[0]);
        assert!(text_block_cost(&events_json(&first, false)) + one + 1 > MAX_TEXT_REPLY);
        eprintln!("events of {one} bytes each, read {sizes:?} a reply");
        // A read within it is given whole, its cursor the log's.
        let short = log.read(seat, count - 3, None, MAX_EVENTS_PER_REPLY);
        let answer = events_json(&short, true);
        assert_eq!(answer["events"].as_array().map(Vec::len), Some(3));
        assert_eq!(
            (&answer["next"], &answer["timed_out"]),
            (&json!(count), &json!(true))
        );
    }

    #[test]
    fn an_advance_takes_one_positive_length() {
        assert_eq!(advance_length(Some(5), None), Ok(Duration::from_nanos(5)));
        assert_eq!(
            advance_length(None, Some(4.5)),
            Ok(Duration::from_micros(4_500))
        );
        assert!(advance_length(None, None).is_err());
        assert!(advance_length(Some(1), Some(1.0)).is_err());
        assert!(advance_length(Some(0), None).is_err());
        assert!(advance_length(None, Some(-1.0)).is_err());
        assert!(advance_length(None, Some(f64::NAN)).is_err());
        assert!(advance_length(None, Some(1e300)).is_err());
    }

    #[test]
    fn rest_reads_its_arguments_and_lists_a_seats_own_beside_yunas_parts() {
        let call: RestCall = arguments(args(json!({"seat": 2, "wait_ms": 10}))).expect("read");
        assert_eq!((call.seat, call.wait_ms), (Some(2), Some(10)));
        let call: RestCall = arguments(args(json!({}))).expect("read");
        assert_eq!((call.seat, call.wait_ms), (None, None));
        assert!(arguments::<RestCall>(args(json!({"wait": 10}))).is_err());
        assert!(arguments::<RestCall>(args(json!({"seat": "2"}))).is_err());

        let (ours, theirs) = (SeatId(2), SeatId(3));
        let mut counts = RestCounts::default();
        let mut whole = crate::rest::Tally::default();
        let mut our_tally = crate::rest::Tally::default();
        let mut their_tally = crate::rest::Tally::default();
        let slot = |source: Source| Source::ALL.iter().position(|s| *s == source).unwrap();
        whole.wakes[slot(Source::McpInput)] = 4;
        whole.wakes[slot(Source::ClockRefresh)] = 7;
        whole.wakes[slot(Source::Clients)] = 9;
        our_tally.wakes[slot(Source::ClockRefresh)] = 2;
        our_tally.wakes[slot(Source::Clients)] = 3;
        their_tally.wakes[slot(Source::ClockRefresh)] = 5;
        their_tally.wakes[slot(Source::Clients)] = 6;
        our_tally.frames = 2;
        our_tally.causes[0] = 2;
        whole.frames = 7;
        whole.causes[0] = 7;
        counts.whole = whole;
        counts.seats.insert(ours, our_tally);
        counts.seats.insert(theirs, their_tally);
        let client = |seat: SeatId, wakes: u64| crate::rest::ClientCount {
            seat,
            process: ClientProcess::unread(Some(40 + seat.0 as i32)),
            xwayland: false,
            tally: crate::rest::ClientTally {
                wakes,
                commits: wakes,
                draws: wakes,
            },
        };
        counts.clients.insert(1, client(ours, 3));
        counts.clients.insert(2, client(theirs, 6));
        counts.clients.insert(
            3,
            crate::rest::ClientCount {
                tally: crate::rest::ClientTally::default(),
                ..client(ours, 0)
            },
        );
        let programs = [
            ProgramWakes {
                seat: ours,
                program: 1,
                output: 2,
                pace: 0,
            },
            ProgramWakes {
                seat: theirs,
                program: 2,
                output: 0,
                pace: 0,
            },
        ];
        let no_program = |_: u64| None;

        let every = rest_json(&counts, None, None, &programs, &no_program);
        assert_eq!(
            every["sources"],
            json!([{"source": "clients", "wakes": 9}, {"source": "clock_refresh", "wakes": 7},
                   {"source": "mcp_input", "wakes": 4}])
        );
        assert_eq!(
            every["clients"].as_array().map(Vec::len),
            Some(2),
            "{every}"
        );
        assert_eq!(
            every["programs"].as_array().map(Vec::len),
            Some(1),
            "{every}"
        );
        assert_eq!(every["frames"], json!(7));

        let our = rest_json(&counts, Some(ours), Some(10), &programs, &no_program);
        assert_eq!(our["seat"], json!(2));
        assert_eq!(our["wait_ms"], json!(10));
        assert_eq!(
            our["sources"],
            json!([{"source": "clients", "wakes": 3}, {"source": "clock_refresh", "wakes": 2},
                   {"source": "mcp_input", "wakes": 4}])
        );
        assert_eq!(
            our["clients"],
            json!([{"pid": 42, "program": null, "seat": 2, "xwayland": false,
                    "wakes": 3, "commits": 3, "draws": 3}])
        );
        assert_eq!(
            our["programs"],
            json!([{"program": 1, "seat": 2, "output_wakes": 2, "pace_wakes": 0}])
        );
        assert_eq!(our["frames"], json!(2));
        assert_eq!(
            our["draw_causes"],
            json!([{"cause": "commit", "frames": 2}])
        );
    }

    #[test]
    fn a_result_is_given_once_in_content() {
        let failed = ToolResult::failed("no").into_result(Revision::Legacy);
        assert_eq!(failed["isError"], json!(true));
        assert_eq!(failed["content"], json!([{"type": "text", "text": "no"}]));
        let done = ToolResult::done(json!({"a": 1})).into_result(Revision::Modern);
        assert_eq!(done["isError"], json!(false));
        assert_eq!(
            done["content"],
            json!([{"type": "text", "text": "{\"a\":1}"}])
        );
        assert_eq!(done["resultType"], json!("complete"));
        let image = ToolResult::done_with_image(json!({"a": 1}), "iVBO".to_owned())
            .into_result(Revision::Modern);
        assert_eq!(image["content"][1]["type"], json!("image"));
        assert_eq!(image["content"][1]["data"], json!("iVBO"));
        for result in [failed, done, image] {
            assert!(result.get("structuredContent").is_none(), "{result}");
        }
    }

    #[test]
    fn clipboard_reads_its_properties_and_refuses_the_others() {
        let get: Result<ClipboardCall, _> = arguments(args(json!({
            "action": "get", "seat": 2, "selection": "primary", "mime": "image/png",
            "max_bytes": 10
        })));
        let get = get.expect("a get");
        assert_eq!(get.seat(), 2);
        assert_eq!(get.selection(), Selection::Primary);
        assert!(matches!(
            get,
            ClipboardCall::Get {
                mime: Some(_),
                max_bytes: Some(10),
                ..
            }
        ));
        let set: ClipboardCall =
            arguments(args(json!({"action": "set", "seat": 3, "text": "ユナ"}))).expect("a set");
        assert_eq!(set.selection(), Selection::Clipboard, "by default");
        assert!(matches!(set, ClipboardCall::Set { seat: 3, .. }));
        assert!(matches!(
            arguments(args(json!({"action": "clear", "seat": 2}))),
            Ok(ClipboardCall::Clear { seat: 2, .. })
        ));
        for refused in [
            json!({"action": "set", "seat": 2}),
            json!({"action": "get"}),
            json!({"action": "get", "seat": 2, "selection": "secondary"}),
            json!({"action": "clear", "seat": 2, "text": "a"}),
            json!({"action": "get", "seat": 2, "max_bytes": -1}),
            json!({"action": "copy", "seat": 2}),
        ] {
            assert!(
                arguments::<ClipboardCall>(args(refused.clone())).is_err(),
                "{refused}"
            );
        }
        assert_eq!(clipboard_bytes(None), Ok(DEFAULT_CLIPBOARD_BYTES));
        assert_eq!(
            clipboard_bytes(Some(MAX_CLIPBOARD_BYTES as u64)),
            Ok(MAX_CLIPBOARD_BYTES)
        );
        assert!(clipboard_bytes(Some(0)).is_err());
        assert!(clipboard_bytes(Some(MAX_CLIPBOARD_BYTES as u64 + 1)).is_err());
    }

    #[test]
    fn a_text_type_is_read_by_default_utf_8_first() {
        let types = |names: &[&str]| -> Vec<String> {
            names.iter().map(|name| (*name).to_owned()).collect()
        };
        let first = |names: &[&str]| first_text_type(&types(names));
        assert_eq!(
            first(&["TEXT", "text/plain", "text/plain;charset=utf-8"]),
            Some("text/plain;charset=utf-8".to_owned())
        );
        assert_eq!(
            first(&["STRING", "UTF8_STRING", "text/plain"]),
            Some("UTF8_STRING".to_owned())
        );
        assert_eq!(first(&["text/html", "TEXT"]), Some("TEXT".to_owned()));
        assert_eq!(first(&["image/png", "text/html"]), None);
    }

    #[test]
    fn clipboard_data_is_text_when_utf_8_else_base64() {
        let read = |bytes: &[u8], truncated: bool, timed_out: bool| {
            let data = ClipboardData {
                mime: "text/plain".to_owned(),
                bytes: bytes.to_vec(),
                truncated,
                timed_out,
            };
            clipboard_json(&["text/plain".to_owned()], Some(&data))
        };
        let text = read("ユナ".as_bytes(), false, false);
        assert_eq!(
            (&text["data"], &text["base64"], &text["bytes"]),
            (&json!("ユナ"), &json!(false), &json!(6))
        );
        // Cut inside its last character by max_bytes or the time limit: text up to it.
        for (truncated, timed_out) in [(true, false), (false, true)] {
            let cut = read(&"ユナ".as_bytes()[..5], truncated, timed_out);
            assert_eq!((&cut["data"], &cut["bytes"]), (&json!("ユ"), &json!(3)));
            assert_eq!(cut["base64"], json!(false));
        }
        // Whole yet ending inside a character: not text.
        let whole = read(&"ユナ".as_bytes()[..5], false, false);
        assert_eq!(whole["base64"], json!(true));
        assert_eq!(whole["bytes"], json!(5));
        let binary = read(&[0xFF, 0x00, b'a'], true, false);
        assert_eq!(
            (&binary["data"], &binary["base64"]),
            (&json!("/wBh"), &json!(true))
        );
        assert_eq!(
            clipboard_json(&[], None),
            json!({"mime_types": [], "mime": null, "data": null, "base64": false, "bytes": 0,
                   "truncated": false, "timed_out": false})
        );
    }

    /// `MAX_CLIPBOARD_BYTES` says that 1 MiB of data, "its base64 or its escaped text", stays
    /// well under the replies that may wait, `MAX_QUEUED_OUTPUT`, 16 MiB. Measured here: the
    /// reply to a `clipboard get` of 1 MiB of control characters, which are UTF-8 (Stage 1's
    /// audit, m1.13-audit-mcp-6).
    #[test]
    fn a_clipboard_reply_stays_well_under_the_replies_that_may_wait() {
        let data = ClipboardData {
            mime: "text/plain;charset=utf-8".to_owned(),
            bytes: vec![1; MAX_CLIPBOARD_BYTES],
            truncated: false,
            timed_out: false,
        };
        let answer = clipboard_json(&["text/plain;charset=utf-8".to_owned()], Some(&data));
        let reply = crate::mcp::protocol::response(
            json!(1),
            ToolResult::done(answer).into_result(Revision::Modern),
        );
        let bytes = serde_json::to_vec(&reply)
            .expect("a reply serialises")
            .len();
        eprintln!(
            "a reply to 1 MiB of control characters takes {bytes} bytes, against {} that may wait",
            super::super::MAX_QUEUED_OUTPUT
        );
        assert!(
            bytes <= super::super::MAX_QUEUED_OUTPUT / 4,
            "{bytes} bytes for 1 MiB of data"
        );
    }

    /// Text holding a control character JSON writes in six bytes, `\u00XX`, is given in base64;
    /// tabs, newlines and carriage returns, which JSON writes in two, leave text as text.
    #[test]
    fn clipboard_text_with_control_characters_is_base64_but_for_tabs_and_line_ends() {
        use crate::mcp::image::base64;
        let read = |text: &str| {
            let data = ClipboardData {
                mime: "text/plain".to_owned(),
                bytes: text.as_bytes().to_vec(),
                truncated: false,
                timed_out: false,
            };
            clipboard_json(&["text/plain".to_owned()], Some(&data))
        };
        let lines = read("a\tb\r\nc\n");
        assert_eq!(
            (&lines["data"], &lines["base64"]),
            (&json!("a\tb\r\nc\n"), &json!(false))
        );
        for control in ["\u{0}", "\u{1}", "\u{8}", "\u{c}", "\u{1b}", "\u{1f}"] {
            let text = format!("a{control}b");
            let given = read(&text);
            assert_eq!(given["base64"], json!(true), "{text:?}");
            assert_eq!(given["data"], json!(base64(text.as_bytes())), "{text:?}");
            assert_eq!(given["bytes"], json!(3));
        }
    }

    /// A program's command is given whole while its arguments take 4 KiB with their NULs, the
    /// argument at the edge cut at a character's edge; empty arguments count, so that the
    /// command's cost in the line has a bound: a single argument of control characters, the
    /// worst.
    #[test]
    fn a_programs_command_is_cut_to_4_kib() {
        let strings = |arguments: &[&str]| -> Vec<String> {
            arguments
                .iter()
                .map(|argument| (*argument).to_owned())
                .collect()
        };
        let given = |arguments: &[String]| -> Vec<String> {
            results::command_given(arguments)
                .into_iter()
                .map(str::to_owned)
                .collect()
        };
        let short = strings(&["sh", "-c", "echo \"ok\""]);
        assert_eq!(given(&short), short);
        // "true" and its NUL take 5 bytes: 4,090 of the argument fit with its own.
        let long = vec!["true".to_owned(), "\u{1}".repeat(120 << 10)];
        assert_eq!(given(&long), ["true".to_owned(), "\u{1}".repeat(4_090)]);
        // A character of two bytes is not split: 4,095 bytes fit, 2,047 characters.
        let wide = vec!["é".repeat(3_000)];
        assert_eq!(given(&wide), ["é".repeat(2_047)]);
        // Arguments that fill it exactly are whole; the next is left out, not given empty.
        let exact = vec!["a".repeat(2_047), "b".repeat(2_047), "c".to_owned()];
        assert_eq!(given(&exact), exact[..2]);
        let empty = vec![String::new(); 10_000];
        assert_eq!(given(&empty).len(), results::MAX_COMMAND_BYTES);

        let cost =
            |arguments: &[String]| text_block_cost(&json!(results::command_given(arguments)));
        let worst = cost(&["\u{1}".repeat(results::MAX_COMMAND_BYTES)]);
        assert_eq!(worst, 28_671);
        for other in [&long, &wide, &exact, &empty] {
            assert!(cost(other) <= worst, "{}", cost(other));
        }
        assert_eq!(cost(&empty), 20_481);
    }

    /// A seat's closing gives 4,096 pids of each list at most, and their whole counts.
    #[test]
    fn a_seats_closing_caps_its_pid_lists_and_counts_them() {
        let ended: Vec<i32> = (1..=5_000).collect();
        let left: Vec<i32> = vec![7, 8, 9];
        let answer = seat_closed_json(SeatId(2), &ended, &left);
        assert_eq!(answer["closed"], json!(2));
        assert_eq!(answer["ended"], json!(ended[..MAX_CLOSING_PIDS]));
        assert_eq!(answer["ended_count"], json!(5_000));
        assert_eq!(answer["left_running"], json!([7, 8, 9]));
        assert_eq!(answer["left_running_count"], json!(3));
        let at_cap: Vec<i32> = (1..=4_096).collect();
        let answer = seat_closed_json(SeatId(2), &[], &at_cap);
        assert_eq!(answer["left_running"], json!(at_cap));
        assert_eq!(answer["left_running_count"], json!(4_096));
        assert_eq!(answer["ended"], json!([]));
        // Pids at Linux's largest pid_max, a million in each list: 32 KiB a list at most.
        let widest = vec![4_194_304; 1_000_000];
        let answer = seat_closed_json(SeatId(2), &widest, &widest);
        assert_eq!(text_block_cost(&answer["ended"]), 32_769);
        assert!(text_block_cost(&answer) <= 2 * 32_769 + 100);
    }

    /// `rest`'s lists, every seat's at their worst, pass 1 MiB: they stop before the record that
    /// would pass it, in their order, each with the count left out. The figures its
    /// documentation gives are these.
    #[test]
    fn a_rest_answer_stays_under_the_bound() {
        let seats: Vec<SeatId> = (0..16).map(|n| SeatId(u64::MAX - n)).collect();
        let widest_tally = || crate::rest::Tally {
            wakes: [u64::MAX; Source::COUNT],
            causes: [u64::MAX; crate::rest::Cause::COUNT],
            frames: u64::MAX,
            gone_clients: u64::MAX,
            gone: crate::rest::ClientTally {
                wakes: u64::MAX,
                commits: u64::MAX,
                draws: u64::MAX,
            },
        };
        let counts_of = |seats: &[SeatId]| {
            let mut counts = RestCounts {
                since: Duration::from_secs(u64::MAX / 1_000_000_000),
                at: Duration::from_secs(u64::MAX / 1_000_000_000),
                woke: u64::MAX,
                unnamed_client_wakes: u64::MAX,
                whole: widest_tally(),
                ..RestCounts::default()
            };
            let mut number = 0;
            for &seat in seats {
                counts.seats.insert(seat, widest_tally());
                // 256 clients and the seat's Xwayland.
                for client in 0..=256 {
                    number += 1;
                    counts.clients.insert(
                        number,
                        crate::rest::ClientCount {
                            seat,
                            process: ClientProcess::unread(Some(i32::MAX)),
                            xwayland: client == 256,
                            tally: crate::rest::ClientTally {
                                wakes: u64::MAX,
                                commits: u64::MAX,
                                draws: u64::MAX,
                            },
                        },
                    );
                }
                for client in 0..256 {
                    counts.x11_clients.insert(
                        (seat.0, client),
                        crate::rest::X11ClientCount {
                            number: u64::from(client),
                            seat,
                            pid: Some(i32::MAX),
                            wakes: u64::MAX,
                        },
                    );
                }
            }
            counts
        };
        let programs: Vec<ProgramWakes> = (0..128)
            .map(|n| ProgramWakes {
                seat: seats[n % seats.len()],
                program: u64::MAX - n as u64,
                output: u64::MAX,
                pace: u64::MAX,
            })
            .collect();
        let named = |_: u64| Some(u64::MAX);
        let list_cost = |answer: &Value, key: &str| text_block_cost(&answer[key]);

        // One seat's lists are whole: what a record costs.
        let one = rest_json(
            &counts_of(&seats[..1]),
            None,
            Some(u64::MAX),
            &programs,
            &named,
        );
        assert!(one.get("left_out_clients").is_none(), "{one}");
        let client = (list_cost(&one, "clients") - 1) / 257;
        let x11_client = (list_cost(&one, "x11_clients") - 1) / 256;
        assert_eq!((client, x11_client), (197, 82));
        assert_eq!(list_cost(&one, "programs"), 17_793);

        let every = rest_json(&counts_of(&seats), None, Some(u64::MAX), &programs, &named);
        let whole = 16 * 257 * client + 16 * 256 * x11_client;
        assert_eq!(whole, 1_145_936);
        eprintln!(
            "rest at its worst: {whole} bytes of clients and X11 clients, {} of programs; given: {}",
            list_cost(&one, "programs"),
            text_block_cost(&every)
        );
        assert!(text_block_cost(&every) <= MAX_TEXT_REPLY);
        let length = |key: &str| every[key].as_array().map_or(0, Vec::len);
        let left_out = |key: &str| every[key].as_u64().unwrap_or(0) as usize;
        assert_eq!(length("programs"), 128);
        assert!(every.get("left_out_programs").is_none());
        assert_eq!(length("clients") + left_out("left_out_clients"), 16 * 257);
        assert_eq!(
            length("x11_clients") + left_out("left_out_x11_clients"),
            16 * 256
        );
        assert!(
            left_out("left_out_x11_clients") > 0,
            "{}",
            length("x11_clients")
        );
        // Not one record more would have fitted beside the widest counts the budget keeps room
        // for.
        let counts_room = text_block_cost(&json!({
            "left_out_programs": u64::MAX,
            "left_out_clients": u64::MAX,
            "left_out_x11_clients": u64::MAX,
        }));
        assert!(text_block_cost(&every) + x11_client + counts_room > MAX_TEXT_REPLY);
    }

    /// `workspaces`' list stops before the workspace that would take its text past 1 MiB, in its
    /// outputs' order: an output after the cut is listed with none, and `left_out_workspaces`
    /// counts every workspace left out, of every output. A list within it is whole, without the
    /// count. The figure its documentation gives is this.
    #[test]
    fn a_workspaces_answer_stops_before_1_mib_across_its_outputs() {
        let named = |n: u64| yuna_layout::WorkspaceInfo {
            id: WorkspaceId(n),
            name: Some("\u{1}".repeat(crate::mcp::MAX_WORKSPACE_NAME)),
            shown: false,
            tiling: yuna_types::Tiling::Scrolling,
            windows: Vec::new(),
        };
        let first: Vec<_> = (1_000..1_600).map(named).collect();
        let second: Vec<_> = (2_000..2_010).map(named).collect();
        let small = workspaces_json(&[(OutputId(1), first[..10].to_vec())]);
        assert_eq!(small.get("left_out_workspaces"), None, "{small:.300}");
        assert_eq!(
            small["outputs"][0]["workspaces"].as_array().map(Vec::len),
            Some(10)
        );
        let workspace = text_block_cost(&small["outputs"][0]["workspaces"][1]);
        assert_eq!(workspace, 1_850);

        let cut = workspaces_json(&[(OutputId(1), first), (OutputId(2), second)]);
        assert!(text_block_cost(&cut) <= MAX_TEXT_REPLY);
        let given = |index: usize| cut["outputs"][index]["workspaces"].as_array().map(Vec::len);
        let first_given = given(0).expect("the first output's workspaces");
        assert!((1..600).contains(&first_given), "{first_given}");
        assert_eq!(cut["outputs"][1]["output"], json!(2));
        assert_eq!(given(1), Some(0));
        assert_eq!(cut["left_out_workspaces"], json!(600 + 10 - first_given));
        eprintln!("{first_given} workspaces of {workspace} bytes fit in 1 MiB");
    }
}
