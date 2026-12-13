# 0183. The IPC's reads and commands: minimise, a floating window's size, outputs, `yuna msg`

- Status: Accepted; supersedes in part [0131](0131-bounds-on-what-a-client-or-an-agent-may-ask.md)
  (the bounds on what an agent asks)
- Date: 2026-12-13

## Context

[ADR-0170](0170-a-command-interface-for-programs-an-ipc-socket-and-yuna-msg.md) lists what the
socket exposes at first: the window tree and the events, `yuna-ipc`'s commands, outputs added,
removed and given another mode, a floating window given a size, a window minimised or restored.

What the consumers use ([client needs](../client-needs.md), their repositories read on
2026-12-13):

- uwui: an output's refresh, waiting for 240,000 mHz; the windows' ids and pids.
- Pluto: a window opening, with its app id; the count of windows with a pid.
- SlimeEngine: an output's refresh; and, as its session stated: resize a floating window, change an
  output's scale or rate, add and remove outputs, move a window to another output or workspace,
  hide and show it. Its `resized` check relies today on a scale-2 output doubling the window.

What the code holds at `ebcfd8f`:

- No command minimises ([ADR-0168](0168-yuna-minimises-a-window-out-of-the-layout-silent-back-in-its-place.md)
  says a command of `yuna-ipc` does), and none gives a floating window a size.
- `Layout::set_floating_rect` asks a client a new size and keeps it "rather than following its
  commits"; a `--floating` window follows its client's commits
  ([ADR-0169](0169-floating-an-agents-seat-whose-windows-float-at-their-own-size.md)).
- Adding, removing and configuring outputs are `Compositor` methods that take no caller; MCP checks
  the seat itself, and ADR-0131's bounds on an agent's outputs and workspace names are checked in
  MCP alone.
- MCP's `windows` describes every window, then cuts a page: each page costs a whole description.

## Decision

The owner chose, on 2026-12-13:

- **Reads**: `version`; `outputs`; `workspaces`; `focused`; `windows`, paged by a window id and a
  limit, in id order. The compositor walks the windows in id order and stops at the limit, so a
  page costs its windows alone; MCP's `windows` moves onto it. A window gives its id, app id, title,
  pid, shell, output, workspace (id and name), place, and whether it floats, is fullscreen,
  minimised, focused or unresponsive.
- **Commands**: every `yuna_ipc::Command`, through `Compositor::command` and its one check of the
  caller's seat, and these new ones:
  - **`Minimise(Option<WindowId>)`**: ADR-0168's minimise. The window comes back by `FocusWindow`,
    the one way to restore.
  - **`SetFloatingSize { window, width, height }`**, in logical pixels: asked of the client in a
    configure, its top-left kept, larger than its output allowed, up to the layout's bound. The
    window keeps following its client's commits after, as ADR-0169 promises. Refused for a tiled
    window and a minimised one.
  - **`MoveWindowToOutput { window, output }`**: to the workspace that output shows, as
    `MoveWindowToWorkspace` moves a window: focused first, so a minimised one comes back first.
  - **`AddOutput`, `RemoveOutput`, `ConfigureOutput`**, with plain values (size, rate, scale, VRR,
    HDR). `ConfigureOutput` changes what it is given and keeps the rest, as MCP's `outputs`
    does. On a display, adding and removing are refused: only virtual outputs come and go. MCP's
    `outputs` moves onto these commands.
- **`yuna msg`**, a subcommand of the `yuna` binary, hand-read as the rest of its command line:
  - a verb for each read, and `subscribe`, optionally with kinds;
  - `request`, which sends one JSON request as written and prints its reply;
  - waiting for a window by its app id or pid, done by `yuna msg` over a subscription, not by a
    wait in the server;
  - text for a person by default, `--json` for the reply as it came.
- **The bounds on what an agent asks**, restating ADR-0131's paragraph whole: on an agent's seat,
  through MCP or the socket, an output's side is 8,192 pixels at most, and all of Yuna's outputs
  together hold at most the pixels of 16 outputs at 3840 × 2160; a workspace's name is 256 bytes
  at most. They are checked in the one dispatch, for every caller of that seat. Through MCP, an
  accessibility walk keeps at most 1,000 characters of each text, an application's failure among
  them, 4 KiB of each object path and two words of states as each reply arrives. The bounds of the
  transfers between X11 and Wayland are
  [ADR-0091](0091-the-clipboard-between-x11-and-wayland-who-reads-and-its-bounds.md)'s, the drags'
  [ADR-0102](0102-drag-and-drop-between-x11-and-wayland-a-drag-session-beside-smithays-grabs.md)'s,
  the MCP server's own [ADR-0120](0120-the-mcp-server-a-private-yuna-on-stdio.md)'s, the socket's
  [ADR-0184](0184-the-ipcs-socket-one-per-seat-the-users-alone-its-bounds-mcps.md)'s.
- **Adding a seat waits for M2.12** (ADR-0170).

## Alternatives considered

- **`SetMinimised { window, on }`**, symmetric with `SetFullscreen`: a second way to restore beside
  `FocusWindow`; and `on: false` on the focused window could never act, since a minimised window is
  never focused.
- **A floating window keeping Yuna's size**, as `set_floating_rect` does: what a user's resize
  means, but a `--floating` window would stop following its client after one command, against
  ADR-0169.
- **Moving a window to another output by two requests** (a named workspace, then a move): a named
  workspace made for each move; SlimeEngine stated the need.
- **A verb of `yuna msg` for each command**: easier to type, but each grammar enters the `--help`
  contract; verbs come when a use asks.
- **A wait in the server**, as MCP's `windows` has: a second way beside the subscription.

## Consequences

- `yuna-ipc` gains five commands and a refusal for adding or removing an output on a display.
- The layout gains a floating size asked that keeps following commits, tested alone.
- MCP's `windows` and `outputs` share the commands and the paged walk; their contracts do not
  change.
- An agent's bounds hold for every way into its seat.

## Validation and reconsideration

Checked by a story of SlimeEngine's `resized` shape through `yuna msg`, a client at 320 × 240
under `--floating` given 640 × 480 and following it; by stories of uwui's and Pluto's queries
through `yuna msg --json`; by each command's refusals; by the count of windows a page reads at
10,000 windows. SlimeEngine's `resized`, once its own session rewrites it for the command, is held
at a pinned revision by Yuna's CI (ADR-0079). Proposed again when Hollow's interface or key
bindings need commands the set lacks.
