# 0170. A command interface for programs: an IPC socket and `yuna msg`

- Status: Accepted
- Date: 2026-12-13

## Context

Yuna takes commands from MCP and its tests, through one command type, `yuna-ipc`'s
([ADR-0146](0146-the-compositors-interface-yuna-types-and-yuna-ipcs-commands.md),
[ADR-0082](0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md) item 14),
and tells one event stream ([ADR-0153](0153-one-event-stream-marks-at-the-change-mcps-log-per-seat-the-bound.md)).
A program outside has no way in: "`swaymsg` and sway's IPC have no equivalent"
([ADR-0126](0126-yuna-and-the-owners-other-projects.md)). uwui and Pluto read sway's window tree
and events and set its outputs through `swaymsg` ([client needs](../client-needs.md)); SlimeEngine
needs, on a seat without a display, to resize a floating window, change an output's scale or rate,
add and remove outputs, move a window to another output or workspace, and hide and show it. The
interface `Compositor` already does each of these but resizing a floating window, for MCP.

## Decision

- **Yuna offers an IPC socket**, in its runtime folder, and a command-line tool, `yuna msg`, as
  `swaymsg` and `niri msg`. It carries `yuna-ipc`'s commands and events, and the window tree.
- **On an agent's seat it reaches that seat alone**, as every caller does (ADR-0138, ADR-0146).
- **What it exposes at first**: the window tree and the events; the commands of `yuna-ipc`; the
  outputs added, removed and given another mode (scale, rate); and two commands new to Yuna: a
  floating window given a size, and a window minimised or restored
  ([ADR-0168](0168-yuna-minimises-a-window-out-of-the-layout-silent-back-in-its-place.md)).
  Adding a seat waits for M2.12, whose design makes each seat a Yuna of its own (ADR-0138).
- **Its design comes first**, at M2.6c, put to the owner: its format and version (a public
  contract, [ADR-0079](0079-yunas-contracts-in-0-x-changes-announced-never-silent.md)), who may
  connect, the events bounded per subscriber with a resync at the bound (ADR-0082 item 14).

## Alternatives considered

- **`yuna mcp` alone**: it exists and is tested, but SlimeEngine would change its harness from
  `--headless` and `wlrctl`, and uwui and Pluto would still have no `swaymsg`.
- **Commands on `yuna --headless`'s standard input**: small and private, but a second way beside
  MCP, not what Hollow and uwui need, and replaced by the socket later: built twice.

## Consequences

- M2.6c builds it after its design, before M2.7; Hollow's interface (Stage 2) builds on it.
- MCP and the socket dispatch through the same command type and the same `Compositor` interface.

## Validation and reconsideration

At M2.6c, as its design decides; at least SlimeEngine's `resized` driven through `yuna msg`.
