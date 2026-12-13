//! What happens on agents' seats, as the `events` tool tells it: each seat's log of its last
//! [`MAX_EVENTS`] events, the log the IPC socket's subscribers read too (`crate::ipc`'s
//! [`EventLog`]), which holds the compositor's events (`yuna_ipc::Event`, from
//! `Compositor::take_events`) and the programs' exits, which are MCP's.
//!
//! The server keeps no state of a request: the cursor is the agent's, the `seq` of an event or a
//! reply's `next` ([ADR-0120](../../../../docs/adr/0120-the-mcp-server-a-private-yuna-on-stdio.md)).
//! Each seat's log numbers its own events from 1
//! ([ADR-0153](../../../../docs/adr/0153-one-event-stream-marks-at-the-change-mcps-log-per-seat-the-bound.md)):
//! an agent keeps one cursor for each seat, and a reply's `missed` is exact. A reader told it
//! missed events reads `windows` and `workspaces` again.
//!
//! The server records the compositor's events once a round, and before it answers an `events`
//! call (`Server::record_events`); the compositor builds them from what changed alone, so that a
//! round in which clients only drew builds nothing.

pub use crate::ipc::{EventLog, Kind, MAX_EVENTS, Reading};

/// How many events one reply of `events` gives at most: its `next` reads on from the last.
pub const MAX_EVENTS_PER_REPLY: usize = 256;
