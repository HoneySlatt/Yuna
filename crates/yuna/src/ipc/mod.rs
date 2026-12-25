//! Yuna's IPC socket: what programs ask a running Yuna, the reads of its outputs, workspaces and
//! windows and `yuna-ipc`'s commands, on a socket the user's alone, one per seat
//! ([ADR-0170](../../../../docs/adr/0170-a-command-interface-for-programs-an-ipc-socket-and-yuna-msg.md),
//! [ADR-0180](../../../../docs/adr/0180-the-ipcs-wire-json-lines-its-shapes-written-once-in-yuna-shared-with-mcp.md)
//! to [ADR-0184](../../../../docs/adr/0184-the-ipcs-socket-one-per-seat-the-users-alone-its-bounds-mcps.md)).
//! `yuna msg` is its client, in the program (`main.rs`, `msg.rs`).
//!
//! - `shapes.rs`: the requests, replies and a subscription's messages, JSON lines, written once;
//!   MCP's results use them for windows, outputs, workspaces and events. Their contract is
//!   `tests/contracts/socket.json`.
//! - `lines.rs`: the framing MCP and the socket share: lines of [`MAX_LINE`] at most, and the
//!   replies' queue.
//! - `log.rs`: a seat's log of events, the one MCP's `events` and the socket's subscribers read
//!   ([ADR-0153](../../../../docs/adr/0153-one-event-stream-marks-at-the-change-mcps-log-per-seat-the-bound.md),
//!   [ADR-0182](../../../../docs/adr/0182-the-ipcs-events-the-seats-log-read-by-a-cursor-the-state-first.md)).
//! - `server.rs`: the socket `yuna --headless` listens on, `yuna-N` beside its seat's `wayland-N`,
//!   and its connections, served between the loop's rounds through the `Compositor`'s interface,
//!   its subscribers among them.
//!
//! `yuna mcp`'s seats have none
//! ([ADR-0222](../../../../docs/adr/0222-yuna-mcp-a-small-front-that-starts-a-yuna-for-each-seat.md)).

pub(crate) mod lines;
mod log;
mod server;
mod shapes;

pub use lines::MAX_LINE;
pub use log::{EventLog, Kind, LoggedEvent, MAX_EVENTS, Reading, outputs_described_for};
#[cfg(debug_assertions)]
pub use server::PROTOCOL_VARIABLE;
pub use server::{MAX_CONNECTIONS, Server, accepts_peer, socket_name_beside};
pub use shapes::{
    Asked, ErrorReason, KINDS, MAX_WINDOWS_PER_PAGE, PROTOCOL, Read, Unreadable, WindowsAsk,
    command_kind, error_reply, ok_reply, read_request, refusal_json, refused_reply,
};
pub(crate) use shapes::{
    output_answer_json, output_json, output_settings, outputs_json, protocol_error_json,
    window_json, workspaces_json,
};
