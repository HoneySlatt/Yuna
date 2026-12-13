# 0168. Yuna minimises: a window out of the layout, silent, back in its place

- Status: Accepted; supersedes in part [0064](0064-what-the-best-desktops-taught-yuna.md)
  (minimising)
- Date: 2026-12-13

## Context

[ADR-0064](0064-what-the-best-desktops-taught-yuna.md) records minimising as declined by the
owner, special workspaces serving instead; Yuna ignores `xdg_toplevel.set_minimized`, and X11's
`WM_CHANGE_STATE` and `_NET_WM_STATE_HIDDEN` do nothing ([debt](../debt.md)).

SlimeEngine moves its windowed checks from Weston to `yuna --headless --agent-seat`. Its `drive`
test minimises the game with `set_minimized` and checks that none of its threads wakes for 10 s:
a hidden window gets no frame callback, nor anything else that wakes it. Weston does it. In Yuna
the game stays shown and draws every frame. A window Yuna hides today gets one frame callback a
second and xdg-shell's `suspended`, and a hidden game is paced at 30 frames a second
([ADR-0118](0118-frames-presentation-times-and-the-clock.md)). The owner chose on 2026-12-13 that
Yuna learn to minimise.

The field, remembered and not read again: KWin, Mutter and Weston minimise; niri, sway and Hyprland
ignore a client's request.

## Decision

- **Minimised is a window's state in the layout model.** A window minimised leaves the layout:
  its column closes, the focus goes to its neighbour as when a window closes, and it is not drawn.
  The model keeps it, by workspace, with its place: its column's index and its tiled or floating
  layer. MCP's `windows` lists it as minimised.
- **What it gets: nothing.** No frame callback, xdg-shell's `suspended`, a game included: the
  client asked to disappear, which is stronger than a workspace left
  ([ADR-0058](0058-what-yuna-takes-from-the-owners-other-projects.md)'s hidden game keeps its
  pace on a hidden workspace, not when minimised). Nothing of Yuna runs for it.
- **Who minimises it**: its client, by `xdg_toplevel.set_minimized`; an X11 client, by
  `WM_CHANGE_STATE` with `IconicState` or by asking `_NET_WM_STATE_HIDDEN`, Yuna then setting
  `WM_STATE` to `IconicState` and `_NET_WM_STATE_HIDDEN`, as ICCCM and EWMH ask; and a command of
  `yuna-ipc`.
- **How it comes back**: by activation (`xdg-activation`, a valid token), by the command
  `FocusWindow` (MCP, and the IPC of [ADR-0170](0170-a-command-interface-for-programs-an-ipc-socket-and-yuna-msg.md)),
  by X11's `_NET_ACTIVE_WINDOW` or a new map. Nothing by the mouse: Yuna has no task bar; the
  shell shows the list it reads through the IPC.
- **Where it comes back: its place.** Its workspace, at its column's index, clamped to the
  workspace's columns now, in the layer it left; the workspace is shown and the window focused.
  X11's state is `NormalState` again.

## Alternatives considered

- **Minimising as a move to a hidden special workspace**, ADR-0064's idea: little new, but the
  window would get a hidden window's callbacks, a game's 30 frames a second, and come back in the
  special workspace, not its place.
- **Keep declining**: SlimeEngine's test has no other way to hide a window on a seat without a
  display.
- **A minimised window called once a second, as a hidden one**: SlimeEngine wakes each second; a
  game at 30 frames a second, as ADR-0058 paces a hidden game.
- **Coming back where the user is**, as a window that opens: its place is lost, which is not what
  a restore means to clients or users.

## Consequences

- A client that blocks a thread on a frame callback waits until its window comes back: the
  behaviour of a suspended window.
- The layout model gains a state, tested alone; the hooks on xdg-shell and X11 are thin, rewritten
  with them at M2.13 and M2.17.
- Built at M2.6b.

## Validation and reconsideration

At M2.6b: the layout's scenarios (minimise, the focus after, come back to its place with its
column gone, a floating one, the property tests' invariants); a headless story where a window that
minimises gets nothing for 10 s on the manual clock, then comes back by activation and by
`FocusWindow`; the X11 stories in both directions. Proposed again if the shell's task bar needs
more than the list.
