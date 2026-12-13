# 0169. `--floating`: an agent's seat whose windows float at their own size

- Status: Accepted
- Date: 2026-12-13

## Context

SlimeEngine's window life-cycle checks (`resized`, `resized-while-submitting`, `oversize`) ran in
Weston, where a window keeps the size it asks; `oversize` asks 8,692 × 64 logical pixels, wider
than any output. In `yuna --headless --agent-seat` every window tiles: it is put in a column and
asked that column's size, so these checks fail. Yuna has a test seam that makes a seat's new
windows float, `Compositor::set_seat_opens_floating`
([ADR-0149](0149-wlcs-nixpkgs-1-8-1-a-shim-on-the-interface-every-tests-outcome-expected.md)),
for WLCS; a floating window is asked 0 × 0, chooses its own size and follows its client's commits.

The owner chose on 2026-12-13 that a resize during such a check be Yuna's, by a command of the IPC
([ADR-0170](0170-a-command-interface-for-programs-an-ipc-socket-and-yuna-msg.md)), not the
client's own.

## Decision

- **`yuna --headless --agent-seat --floating`**: every new xdg-shell window of the agent's seat
  floats, at the size its client chooses, following its commits, larger than its output if it
  asks. The owner's seat, and every other mode, are unchanged. Refused without `--agent-seat`.
- **It is the seam's behaviour made an option**, through the same code: one way to do it.
- **Resizing such a window is a command** of the IPC, at M2.6c: a floating window given a size,
  told in a configure.

## Alternatives considered

- **The client resizing itself**: nothing more to build now, but the check would not test a resize
  the compositor asks; the owner chose the command.
- **A window rule in the configuration**: the general tool, which comes with the configuration's
  rules; a headless check needs one flag, not a configuration file.

## Consequences

- `oversize` can run in Yuna from M2.6b; `resized` and `resized-while-submitting` wait for M2.6c's
  command.
- A floating window wider than its output is drawn as far as the output reaches.

## Validation and reconsideration

At M2.6b: a headless story where a window of 8,692 × 64 opens at that size with `--floating`, and
tiles without it; the option refused without `--agent-seat`.
