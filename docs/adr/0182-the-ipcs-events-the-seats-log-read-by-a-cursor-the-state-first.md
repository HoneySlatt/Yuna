# 0182. The IPC's events: the seat's log read by a cursor, the state first

- Status: Accepted
- Date: 2026-12-13

## Context

[ADR-0153](0153-one-event-stream-marks-at-the-change-mcps-log-per-seat-the-bound.md) builds
events once a round from marks made where state changes, only when a log reads them, and keeps
MCP's log per seat as the bound: 1,024 events, read with a cursor, a reader that fell off told
exactly how many it `missed`. It rejected a queue per subscriber emptied at its bound and followed
by a resync. It says Hollow will read a log of its own the same way.

The IPC socket ([ADR-0170](0170-a-command-interface-for-programs-an-ipc-socket-and-yuna-msg.md))
adds subscribers with a connection. At `ebcfd8f`:

- `yuna --headless` builds no events: only MCP's server drains them.
- No event tells a window's floating, fullscreen or minimised state; a minimised window is told
  `WindowPlaced` with no output and no place. `WindowUnresponsive` has no counterpart when the
  window answers again. A window names its workspace by name, none for an unnamed one, though
  `WorkspaceId` is stable. Output events carry ids only.
- So the stream folded does not give what the reads give.

The field, read on 2026-12-13: niri's event stream sends the whole state first and drops a reader
past 64 queued events; Hyprland drops one past 64; sway past 4 MB; mango sends the state first.
Pluto's bench reads `swaymsg -t subscribe -m '["window"]'` through `jq`, keeping the events whose
`change` is `new`.

## Decision

The owner chose, on 2026-12-13:

- **The socket reads the seat's log of ADR-0153**, the type MCP uses, 1,024 events. Each event is
  written to JSON once; each subscriber holds a cursor in the log.
- **Events are built while the seat has a reader**, MCP or a subscriber, and not otherwise
  (ADR-0153).
- **A subscription starts with the state, not with events.** `subscribe` answers a `state`
  message: the outputs, the workspaces, the focus, a first page of windows and the next page's
  cursor, and the log's position. Further pages of windows go as the socket drains, then a
  `synced` message, then the log's events after that position. A window of the state is never
  told as opened.
- **A reader that fell off the log** is sent `missed` with the exact count once its socket drains,
  then the state again, then the log. It is never disconnected for being slow; nothing is built
  for a reader that does not read.
- **The stream folds into the reads.** New events, and fields:
  - a window's state changed: floating, fullscreen, minimised;
  - a window answers again after `window_unresponsive`;
  - a window names its workspace by id, with its name beside;
  - `output_added` and `output_changed` carry the output's description, as `outputs` gives it;
  - texts are cut at 512 bytes in reads as in events.

  ADR-0153's oracle test extends to the wire: the state and the events, folded, equal the reads
  on every field.
- **A subscription may name the kinds it wants**, as MCP's `events` does.
- **Events carry the log's sequence number and time**, as MCP's events do: one shape
  ([ADR-0180](0180-the-ipcs-wire-json-lines-its-shapes-written-once-in-yuna-shared-with-mcp.md)).

## Alternatives considered

- **Dropping a reader that falls behind**, as niri, Hyprland and sway do: the simplest, but a
  `jq` pipe ends without a word, and every client must reconnect and fold again.
- **A queue per subscriber, emptied at its bound, then a resync**: ADR-0153 rejected it. With a
  reader that never reads, the resync repeats each round, a whole description each time, and the
  queues of 64 connections reach hundreds of MiB at worst on the draft's own figures.
- **The state sent as events** (`window_opened` for each window): a reader that subscribes after
  windows exist would count them as new; at 10,000 windows the burst passes the log's bound.

## Consequences

- `yuna --headless` gains the log and its build while a subscriber reads.
- `yuna_ipc::Event` gains kinds and fields, `#[non_exhaustive]` already; MCP's `events` tells them
  too, announced by `added-` fragments.
- The paging of the state relies on the compositor walking windows in id order and stopping at a
  limit ([ADR-0183](0183-the-ipcs-reads-and-commands-minimise-a-floating-size-outputs.md)).

## Validation and reconsideration

Checked by the oracle on the wire; a story where a reader that never reads leaves Yuna at rest and
is told its exact `missed` once it reads; a story where a subscriber joins after windows exist and
sees none as opened; the counted windows a subscription reads at 10,000 windows. Proposed again if
Hollow's interface needs another bound, or if a reader needs the events of a round in one message.
