# 0180. The IPC's wire: JSON lines, its shapes written once in `yuna`, shared with MCP

- Status: Accepted
- Date: 2026-12-13

## Context

[ADR-0170](0170-a-command-interface-for-programs-an-ipc-socket-and-yuna-msg.md) gives programs an
IPC socket and `yuna msg`, and leaves its design to M2.6c. Its consumers read it from shell and
Python scripts: uwui's `measure.py` and Pluto's bench call `swaymsg` and read its JSON with `json`
and `jq`; SlimeEngine's checks run shell commands ([client needs](../client-needs.md)). Hollow, in
Rust, will read Yuna's interface at Stage 2c, whose protocol is decided with Hollow's design
([ADR-0107](0107-what-yuna-does-itself-and-what-it-leaves-to-the-shell.md)).

What Yuna holds today, at `ebcfd8f`:

- `yuna-ipc`'s `Command`, `Refusal` and `Event`, and `yuna-types`' ids and geometry: data only,
  no dependency, no wire format
  ([ADR-0146](0146-the-compositors-interface-yuna-types-and-yuna-ipcs-commands.md),
  [ADR-0153](0153-one-event-stream-marks-at-the-change-mcps-log-per-seat-the-bound.md)).
- MCP's JSON, a contract ([ADR-0079](0079-yunas-contracts-in-0-x-changes-announced-never-silent.md)),
  written by hand in `crates/yuna/src/mcp/tools/results.rs`: flat objects, a snake-case `kind`
  for events, rectangles as `x`, `y`, `width`, `height`, an output's rate as `refresh_mhz`.
- The scene (M2.7) may rename or split the geometry
  ([ADR-0157](0157-yuna-types-takes-the-logical-geometry-and-a-windows-shell.md)); M2.13 to M2.17
  rewrite the core under the command type.

The field, read on 2026-12-13 (niri 26.04, sway 1.12, Hyprland 0.57.2, Wayfire 0.11.0):

- niri: JSON lines; serde types in a crate of their own, `niri-ipc`, which niri maps from and to
  its internal types; "not API-stable in terms of the Rust semver", its JSON "should remain
  stable", fields and variants added.
- sway: a 14-byte binary header (`i3-ipc`, a length, a type) before JSON. miracle-wm speaks it, so
  that `swaymsg` and Waybar work.
- Hyprland: text commands, JSON on request; 0.57 moved `dispatch` to Lua expressions, and every
  script that used the text form had to change.
- Wayfire: a 4-byte length before JSON.

## Decision

The owner chose, on 2026-12-13:

- **JSON lines.** One request per line, one reply per line, in order. A `subscribe` request turns
  the connection into a stream of events, one per line
  ([ADR-0182](0182-the-ipcs-events-the-seats-log-read-by-a-cursor-the-state-first.md)).
- **Each message is one object with a snake-case `kind` and flat fields**, in MCP's shapes:
  `window_opened`, `refresh_mhz`, `width` and `height`.
  - A reply is `{"ok": …}`.
  - A refused command is `{"refused": {"reason": "<kind>", …its data…, "message": "<sentence>"}}`:
    the reason for a program, `Refusal`'s sentence for a person.
  - An unreadable request (malformed, an unknown field, a line past the bound) is
    `{"error": {"reason": …, "message": …}}`.
  - A command Yuna does not know is refused with `unknown_command`.
- **Readers skip what they do not know**: replies and events gain fields and kinds. **Requests
  refuse unknown fields**, as MCP's arguments do (ADR-0079).
- **The shapes are written once, in a module of `yuna`** that MCP and the socket share. MCP's
  shapes are those shapes, so MCP's contract does not change.
- **Requests are small types of that module**, refusing unknown fields, turned into
  `yuna_ipc::Command` by one function whose match names every variant. A command added to
  `yuna-ipc` cannot compile without its wire form.
- **No serde in `yuna-ipc` or `yuna-types`.** Hollow's crate of wire types, for a Rust client,
  comes with Hollow's interface at Stage 2c, from the contract file of
  [ADR-0181](0181-the-ipcs-contract-in-0-x-examples-checked-both-ways-a-protocol-revision.md).

## Alternatives considered

- **sway's protocol and JSON, as miracle-wm**: `swaymsg`, Waybar and i3ipc would work unchanged.
  But Yuna would fake sway's container tree over its columns and special workspaces and parse
  sway's command grammar; minimising and Yuna's own states have no place in it; ADR-0107 refuses
  a stand-in protocol for a tool Yuna replaces. The consumers change three or four lines each as
  they move from `sway` to `yuna --headless` anyway.
- **A length before each JSON message** (sway, Wayfire): no framing question, but a shell or
  Python reader decodes a binary header. Compact JSON never holds a raw newline, so lines lose
  nothing.
- **Text commands** (Hyprland): easy to type, parsed by hand on both sides; 0.57 shows how a
  change breaks every script.
- **serde on `yuna-ipc`'s own types**: no mapping, and a crate ready for Rust clients. But each
  refactor of the domain becomes a break of the wire (M2.7's geometry, M2.13–M2.17's core),
  `yuna-types` gains a dependency against its promise, Hollow's protocol is decided at Stage 2a,
  and serde's default shapes differ from MCP's: two shapes of one fact.
- **A crate of wire types now** (`niri-ipc`'s shape): the separation chosen, plus a crate and a
  map entry with no Rust consumer yet; it comes at Stage 2c.

## Consequences

- One mapping per command, written once; the compiler asks for it.
- The domain's types change freely; the wire changes only by an edit of the shapes' module, seen
  in the contract file.
- A Rust program reads the socket with serde_json and its own types until Stage 2c's crate.

## Validation and reconsideration

Evidence: the code at `ebcfd8f` and the field's sources read on 2026-12-13
(`.delegation/m2.6c-survey-code/`, `.delegation/m2.6c-field-ipc/`, local), and a challenge of the
first draft, which moved the wire out of the domain's types. Checked by the contract file's test
(ADR-0181) and by stories that read the socket with `yuna msg --json`. Proposed again when
Hollow's interface is designed at Stage 2c.
