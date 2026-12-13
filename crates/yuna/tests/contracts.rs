//! Yuna's contracts held as text
//! ([ADR-0079](../../../docs/adr/0079-yunas-contracts-in-0-x-changes-announced-never-silent.md)):
//! `yuna --help` and the MCP server's `tools/list` are compared with files kept beside this test,
//! in `tests/contracts/`, so that a change to either is an edit of its file, seen in the diff.
//!
//! A change made on purpose rewrites the files with `YUNA_WRITE_CONTRACTS=1 cargo test --test
//! contracts`, and adds its changelog fragment (`changelog.d/README.md`).
//!
//! The IPC socket's contract, `tests/contracts/socket.json`, is written by hand, never rewritten
//! by the tests
//! ([ADR-0181](../../../docs/adr/0181-the-ipcs-contract-in-0-x-examples-checked-both-ways-a-protocol-revision.md)).
//! It is checked both ways: here, each request it holds is read by the current code, so that an
//! older client is never broken by accident; its kinds are the code's, `yuna::ipc::KINDS`, with a
//! minimal example of each kind that has optional fields; its refusals and errors are the code's;
//! and its stream holds a subscription's messages, each event the socket tells shaped as the code
//! writes it. In the socket's stories (`headless/socket.rs` and `headless/socket/`), each reply
//! and message they read has the keys and the types of its example. Its revision is the code's
//! `yuna::ipc::PROTOCOL`, raised with any `changed-` or `removed-` fragment of the socket.

#[path = "common/folders.rs"]
mod folders;
#[path = "common/socket_contract.rs"]
mod socket_contract;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use folders::fresh_folder;
use serde_json::{Value, json};
use yuna::ipc::{Asked, ErrorReason, EventLog, Kind};
use yuna::{OutputDescription, OutputMode};
use yuna_ipc::{Event, ProtocolError, Refusal};
use yuna_types::{OutputId, Rect, SeatId, WindowId, WindowShell, WorkspaceId};

/// The folder of the files the contracts are compared with.
fn contracts_folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/contracts")
}

/// Compares `actual` with the file `name` of [`contracts_folder`], or writes it there when
/// `YUNA_WRITE_CONTRACTS` is set.
fn assert_held(name: &str, actual: &str) {
    let path = contracts_folder().join(name);
    if std::env::var_os("YUNA_WRITE_CONTRACTS").is_some() {
        fs::write(&path, actual).expect("the contract's file is written");
        return;
    }
    let held = fs::read_to_string(&path).unwrap_or_default();
    assert!(
        held == actual,
        "{name} differs from the contract held in {}.\n\
         If the change is meant, rewrite it with `YUNA_WRITE_CONTRACTS=1 cargo test --test \
         contracts` and add its changelog fragment (changelog.d/README.md).\n\
         --- held\n{held}\n--- now\n{actual}",
        path.display()
    );
}

#[test]
fn the_help_is_the_one_held() {
    let output = Command::new(env!("CARGO_BIN_EXE_yuna"))
        .arg("--help")
        .output()
        .expect("the yuna binary runs");
    assert!(output.status.success());
    let help = String::from_utf8(output.stdout).expect("the help is UTF-8");
    assert_held("help.txt", &help);
}

#[test]
fn the_mcp_tools_are_the_ones_held() {
    let runtime = fresh_folder("contracts");
    let mut child = Command::new(env!("CARGO_BIN_EXE_yuna"))
        .arg("mcp")
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("YUNA_LOG", "warn")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("the yuna binary runs");
    let request = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/list",
        "params": {
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": yuna::mcp::MODERN_REVISION,
                "io.modelcontextprotocol/clientCapabilities": {},
            }
        }
    });
    let mut input = child.stdin.take().expect("its input");
    writeln!(input, "{request}").expect("the request is sent");
    let mut line = String::new();
    BufReader::new(child.stdout.take().expect("its output"))
        .read_line(&mut line)
        .expect("a reply");
    drop(input);
    let status = child.wait().expect("yuna stops when its input closes");
    let _ = fs::remove_dir_all(&runtime);
    assert!(status.success(), "yuna mcp failed: {status}");
    let reply: Value = serde_json::from_str(&line).expect("the reply is JSON");
    let tools = &reply["result"]["tools"];
    assert!(tools.is_array(), "no tools in {reply}");
    let text = serde_json::to_string_pretty(tools).expect("the tools as JSON") + "\n";
    assert_held("tools-list.json", &text);
}

/// The kind the current code reads `request` as; why it reads none, otherwise.
fn kind_read(request: &Value) -> Result<&'static str, String> {
    let line = request.to_string();
    match yuna::ipc::read_request(line.as_bytes()) {
        Ok(Asked::Read(read)) => Ok(read.kind()),
        Ok(Asked::Command(command)) => Ok(yuna::ipc::command_kind(&command)),
        Ok(Asked::Subscribe(_)) => Ok("subscribe"),
        Ok(Asked::Unknown) => Err(format!("{line}: its kind is not read")),
        Err(error) => Err(format!("{line} is not read: {}", error.message)),
    }
}

/// The fields of `request`, `kind` apart, without which it is still read: its optional fields.
fn optional_fields(request: &Value) -> BTreeSet<String> {
    let fields = request.as_object().expect("a request is an object");
    fields
        .keys()
        .filter(|key| *key != "kind")
        .filter(|key| {
            let mut without = fields.clone();
            without.remove(*key);
            kind_read(&Value::Object(without)).is_ok()
        })
        .cloned()
        .collect()
}

/// Every request the socket's contract holds is read by the current code as the kind it names,
/// and its kinds are those the code reads, `yuna::ipc::KINDS`, each once; its revision is the
/// code's. Each kind with optional fields has a minimal example too, its required fields alone,
/// read as well. An older client's request that stops being read fails here, and so does a kind
/// of `KINDS` without its example.
#[test]
fn the_socket_reads_every_request_held() {
    let contract = socket_contract::contract();
    assert_eq!(
        contract["protocol"],
        json!(yuna::ipc::PROTOCOL),
        "socket.json's revision is the code's: raise both together"
    );
    let mut kinds = BTreeSet::new();
    // The examples of the kinds with optional fields, and those fields.
    let mut with_optional = BTreeMap::new();
    for request in contract["requests"].as_array().expect("a list of requests") {
        let kind = kind_read(request).unwrap_or_else(|why| panic!("{why}"));
        assert_eq!(request["kind"], json!(kind), "{request}");
        assert!(kinds.insert(kind), "{kind} is held twice");
        let optional = optional_fields(request);
        if !optional.is_empty() {
            with_optional.insert(kind, (request, optional));
        }
    }
    let read: BTreeSet<&str> = yuna::ipc::KINDS.into_iter().collect();
    assert_eq!(
        kinds, read,
        "socket.json's requests are the kinds the code reads, yuna::ipc::KINDS"
    );

    let mut minimal = BTreeSet::new();
    let minimal_requests = contract["minimal_requests"]
        .as_array()
        .expect("a list of minimal requests");
    for request in minimal_requests {
        let kind = kind_read(request).unwrap_or_else(|why| panic!("{why}"));
        assert_eq!(request["kind"], json!(kind), "{request}");
        assert!(
            minimal.insert(kind),
            "{kind}'s minimal request is held twice"
        );
        let Some((full, optional)) = with_optional.get(kind) else {
            panic!("{kind} takes no optional field: its request is minimal already");
        };
        let required: BTreeSet<&String> = full
            .as_object()
            .expect("an object")
            .keys()
            .filter(|key| !optional.contains(*key))
            .collect();
        let given: BTreeSet<&String> = request.as_object().expect("an object").keys().collect();
        assert_eq!(
            given, required,
            "{kind}'s minimal request gives its required fields alone"
        );
    }
    let held: BTreeSet<&str> = with_optional.keys().copied().collect();
    assert_eq!(
        minimal, held,
        "each kind with optional fields has its minimal request in socket.json"
    );
}

/// Each refusal is told on the socket as the contract holds it, its data and its sentence; and
/// the contract holds those reasons alone. The list holds one refusal of each variant of
/// `Refusal`, kept by hand: clippy's lint on `refusal_json` names a variant added there, not
/// here.
#[test]
fn every_refusal_is_told_as_held() {
    let contract = socket_contract::contract();
    let refusals = [
        Refusal::UnknownSeat(SeatId(3)),
        Refusal::UnknownOutput(OutputId(2)),
        Refusal::UnknownWindow(WindowId(12)),
        Refusal::UnknownWorkspace("code".to_owned()),
        Refusal::WindowNotOnSeat(WindowId(12), SeatId(2)),
        Refusal::OutputNotOnSeat(OutputId(2), SeatId(2)),
        Refusal::NoFocusedWindow,
        Refusal::AlreadyExists,
        Refusal::InvalidValue,
        Refusal::NotEmpty,
        Refusal::OutputOfAnotherSeat,
        Refusal::SeatWithoutOutput,
        Refusal::WorkspaceWithoutOutput,
        Refusal::WindowTiled,
        Refusal::PinnedNotFullscreen,
        Refusal::ScreenHeld,
        Refusal::PinnedOutsideShownWorkspace,
        Refusal::PinnedNotFloating,
        Refusal::WindowMinimised,
        Refusal::WindowWithoutOutput,
        Refusal::WindowNotShown,
        Refusal::InvalidOutputValue("a scale of 9 is outside 0.25–8".to_owned()),
        Refusal::OutputPastRendererLimit {
            width: 20_000,
            height: 10,
            limit: 16_384,
        },
        Refusal::OutputSidePastBound {
            width: 8_193,
            height: 1,
            most: 8_192,
        },
        Refusal::OutputPixelsPastBound {
            width: 3_840,
            height: 2_161,
            total: 132_714_240,
            most: 132_710_400,
            outputs: 16,
        },
        Refusal::TooManyOutputs(16),
        Refusal::LastOutputOfSeat(OutputId(2)),
        Refusal::OutputRefusedByLayout(Box::new(Refusal::InvalidValue)),
        Refusal::RendererFailed("cannot allocate an output's buffer: no memory".to_owned()),
        Refusal::WorkspaceNamePastBound {
            bytes: 257,
            most: 256,
        },
        Refusal::UnknownCommand,
    ];
    let mut told = BTreeSet::new();
    for refusal in &refusals {
        let reply = yuna::ipc::refused_reply(refusal);
        let reason = reply["refused"]["reason"].clone();
        let held = socket_contract::example_of_reason(&contract["refusals"], "refused", &reason)
            .unwrap_or_else(|| panic!("socket.json holds no refusal {reason}"));
        assert_eq!(reply, held, "{refusal:?}");
        assert!(told.insert(reason.to_string()), "{reason} is told twice");
    }
    let held: BTreeSet<String> = contract["refusals"]
        .as_array()
        .expect("a list of refusals")
        .iter()
        .map(|example| example["refused"]["reason"].to_string())
        .collect();
    assert_eq!(told, held, "socket.json holds a refusal no reason gives");
}

/// A request that cannot be read is told why, as the contract holds it. The two errors that are
/// the server's own, a line past the bound and a connection past the bound, are checked by the
/// socket's stories.
#[test]
fn each_request_that_cannot_be_read_is_told_as_held() {
    for (line, reason) in [
        ("[\"version\"]", "malformed"),
        ("{\"kind\":", "malformed"),
        (
            r#"{"kind":"focus_window","window":12,"x":1}"#,
            "unknown_field",
        ),
        (r#"{"kind":"focus_window"}"#, "missing_field"),
        (r#"{"window":12}"#, "missing_field"),
        (r#"{"kind":"focus_window","window":"3"}"#, "invalid_value"),
        (r#"{"kind":"windows","limit":0}"#, "invalid_value"),
    ] {
        let error = match yuna::ipc::read_request(line.as_bytes()) {
            Err(error) => error,
            Ok(Asked::Read(yuna::ipc::Read::Windows(ask))) => {
                ask.page_size().expect_err("a limit of 0 is refused")
            }
            Ok(asked) => panic!("{line} was read: {asked:?}"),
        };
        let reply = yuna::ipc::error_reply(&error);
        assert_eq!(reply["error"]["reason"], json!(reason), "{line}");
        socket_contract::assert_reply_held("error", &reply);
    }
    let held: BTreeSet<String> = socket_contract::contract()["errors"]
        .as_array()
        .expect("a list of errors")
        .iter()
        .map(|example| example["error"]["reason"].to_string())
        .collect();
    let reasons: BTreeSet<String> = ErrorReason::ALL
        .iter()
        .map(|reason| json!(reason.name()).to_string())
        .collect();
    assert_eq!(
        held, reasons,
        "socket.json's errors are the code's reasons, ErrorReason::ALL"
    );
}

/// A subscription's messages are those the contract's stream holds: `state`, a further page of
/// `windows`, `synced`, `missed`, and an example of each event the socket tells, every kind of
/// the log's but MCP's own `program_exited`. Each event, written by the code as the seat's log
/// writes it, has its example's keys and types; an `output_added`'s and an `output_changed`'s
/// description is the output's as `outputs` gives it. The other messages are checked as the
/// stories read them (`headless/socket/subscription.rs`).
#[test]
fn every_message_of_a_subscription_is_held() {
    let contract = socket_contract::contract();
    let seat = SeatId(2);
    let window = WindowId(12);
    let output = OutputId(2);
    let events = [
        Event::WindowOpened {
            seat,
            window,
            app_id: Some("org.example.app".to_owned()),
            title: Some("Example".to_owned()),
            pid: Some(4242),
            shell: WindowShell::Xdg,
        },
        Event::WindowClosed { seat, window },
        Event::WindowChanged {
            seat,
            window,
            title: Some("Example".to_owned()),
            app_id: Some("org.example.app".to_owned()),
        },
        Event::WindowPlaced {
            seat,
            window,
            output: Some(OutputId(1)),
            workspace_id: Some(WorkspaceId(3)),
            workspace: Some("code".to_owned()),
            place: Some(Rect {
                x: 352.0,
                y: 200.0,
                w: 320.0,
                h: 240.0,
            }),
        },
        Event::WindowStateChanged {
            seat,
            window,
            floating: true,
            fullscreen: false,
            minimised: false,
        },
        Event::WindowUnresponsive { seat, window },
        Event::WindowResponsive { seat, window },
        Event::Focus {
            seat,
            window: Some(window),
        },
        Event::ClientLeft {
            seat,
            client: 9,
            pid: Some(4242),
            error: Some(ProtocolError::new(
                "wl_subcompositor".to_owned(),
                5,
                0,
                "the surface has a role already".to_owned(),
            )),
        },
        Event::ClientRefused {
            seat,
            bound: 256,
            refused: 3,
        },
        Event::OutputAdded { seat, output },
        Event::OutputRemoved { seat, output },
        Event::OutputChanged { seat, output },
        Event::WorkspaceAdded {
            seat,
            workspace_id: WorkspaceId(3),
            name: Some("code".to_owned()),
            output: OutputId(1),
            shown: true,
        },
        Event::WorkspaceChanged {
            seat,
            workspace_id: WorkspaceId(3),
            name: None,
            output,
            shown: false,
        },
        Event::WorkspaceRemoved {
            seat,
            workspace_id: WorkspaceId(3),
        },
    ];
    let described = OutputDescription {
        id: output,
        seat,
        name: "HEADLESS-2".to_owned(),
        mode: OutputMode::new(1920, 1080, 144.0, 1.25)
            .and_then(|mode| mode.with_vrr(48.0))
            .expect("a mode"),
        rect: Rect {
            x: 2560.0,
            y: 0.0,
            w: 1536.0,
            h: 864.0,
        },
    };
    let mut log = EventLog::default();
    log.add_seat(seat);
    let mut told = BTreeSet::new();
    for event in &events {
        log.record_compositor_event(
            1_500_000_000,
            event.clone(),
            None,
            std::slice::from_ref(&described),
        );
        let logged = log.after(seat, 0).last().expect("the event logged");
        let kind = logged.kind.name();
        // The line a subscriber is sent.
        let message: Value = serde_json::from_str(logged.json()).expect("a JSON line");
        assert_eq!(message["kind"], json!(kind));
        socket_contract::assert_message_held(&message);
        assert!(told.insert(kind), "{kind} twice");
    }
    let socket_kinds: BTreeSet<&str> = Kind::ALL
        .into_iter()
        .filter(|kind| *kind != Kind::ProgramExited)
        .map(Kind::name)
        .collect();
    assert_eq!(
        told, socket_kinds,
        "an example of each event the socket tells"
    );
    let held: BTreeSet<String> = contract["stream"]
        .as_array()
        .expect("a list of messages")
        .iter()
        .map(|message| message["kind"].as_str().expect("a kind").to_owned())
        .collect();
    let messages: BTreeSet<String> = ["state", "windows", "synced", "missed"]
        .into_iter()
        .chain(socket_kinds)
        .map(str::to_owned)
        .collect();
    assert_eq!(
        held, messages,
        "socket.json's stream holds these messages alone"
    );
}
