# Architecture

How Yuna's code fits together, for a developer who has never seen it. This page gives the parts,
the flows across them, who owns what, and what fails how. Each part's contracts, figures and
limits are in its code's documentation, linked from here; why each decision was taken is in the
[ADRs](adr/README.md); what comes next is in the [PLAN](PLAN.md); what falls short is in the
[debt](debt.md). Terms in italics are defined in the [glossary](glossary.md).

## In one page

**The parts, bottom up:**

- **The pure models.** [`yuna-layout`](#the-layout-model) decides where every window goes.
  [`yuna-motion`](#motion) turns the layout's jumps into what each frame draws.
  [`yuna-surfaces`](#the-queue-of-commits) holds the queue of commits and the surfaces' store,
  built alone and wired at M2.16. None knows Wayland, Smithay, a renderer or a clock. They name
  their ids and geometry from `yuna-types`, the shared vocabulary that depends on nothing.
- **The headless compositor**, the `yuna` crate's library, on Smithay. In front: the Wayland
  protocols, and for each seat [XWayland](#xwayland) with Yuna's own X11 window manager. Behind:
  the layout and the motion. Underneath: virtual [outputs](#outputs), refreshed by one
  [clock](#time-and-deadlines) and drawn by Smithay's GLES renderer, on Mesa's llvmpipe or, with
  `--gpu`, on a GPU's render node: the one `--gpu=NODE` names, else the primary GPU
  ([ADR-0201](adr/0201-the-gpu-that-gpu-draws-on-the-one-named-else-the-primary.md)). With
  `--renderer=vulkan`, Yuna's own renderer draws, on Mesa's lavapipe or on the same GPU
  ([Drawn through Vulkan](#drawn-through-vulkan)).
- **[The MCP server](#the-mcp-server)** around the compositor, for agents: seats, programs,
  input, captures, events, the clipboard and each seat's [accessibility buses](#accessibility);
  in front of it, a small process with no compositor, *the front*, which starts one for each seat.
  **[The program](#the-program)**, `yuna`, runs `yuna --headless` or `yuna mcp`.
- **[The rivals' bench](#the-rivals-bench)**, `yuna-bench`, apart: it measures every compositor,
  Yuna included, from outside; beside it, **[the parity script](#the-parity-script)** compares
  two builds of Yuna on figures the machine's load does not move, and **[WLCS](#wlcs)**, the
  Wayland conformance suite, runs its tests against Yuna through `yuna-wlcs`.

**The main flows:**

- **[A round of the event loop](#a-round-of-the-event-loop)** wakes on a client, a timer or a
  pipe, handles what came, runs the deadlines due, frees what went away, and sends the events
  written.
- **A client's commit** [waits](#a-commit-whose-buffer-is-not-drawn) until a GPU has drawn its
  buffer, then arms its output's next refresh. The [frame](#a-frame) is drawn ahead of
  the boundary it is shown at, only if something is damaged; frame callbacks and presentation
  feedback follow.
- **A change of the layout** becomes motion, sampled at the time each frame is shown. What is
  drawn follows the motion; what a client is told follows its place.
- **An agent's call** over MCP creates a seat, starts programs, types, clicks, captures and reads
  events, on the agent's own seat only.
- **An X11 program** connects to its seat's display, which starts Xwayland on demand. Yuna's X11
  window manager, on a thread of its own, makes windows of the layout of its windows
  ([An X11 window's life](#an-x11-windows-life)).

**Who owns which state:**

- [`Compositor`](../crates/yuna/src/compositor.rs) owns the event loop, the Wayland display,
  `State`, the seats' sockets and the Xwaylands, which it ends first when it drops. `State` holds
  the rest: the layout, the motion, the clock, the outputs, the seats, the record of windows, the
  renderer, the selections and the rest auditor.
- The layout alone decides where each window goes and which window has each seat's focus. The
  shell's record, `Toplevel`, ties each `WindowId` to its surface.
- The clock owns every deadline of the frame loop.
- Each seat owns its branch of the layout, its focus, its selections, its outputs, its socket and
  its X display. Nothing one seat does reaches another's focus or input.
- The MCP `Server` owns the `Compositor`, the agents' programs, their logs, folder and homes, each
  seat's log of events and each seat's accessibility buses.
- In `yuna --headless`, the IPC socket's `Server` ([`ipc/server.rs`](../crates/yuna/src/ipc/server.rs))
  owns its socket, its connections and its seat's log of events; the program holds it beside the
  `Compositor`, which it reaches between rounds through the `Compositor`'s interface
  ([The IPC socket](#the-ipc-socket)).
- Each X11 window manager owns its X11 connection and its view of X11's windows. It shares
  nothing with `State`: it talks to Yuna's loop through its channel of events and what Yuna owes
  it.

**What runs on which thread** (the table of tasks, [`tasks.rs`](../crates/yuna/src/tasks.rs), gives
each its owner, inbox, stop and failure): the *state thread* runs the event loop and everything
`State` holds, and in a seat's Yuna of `yuna mcp` the server, and never waits on a client, a pipe or
an X server; each running Xwayland's X11 window manager waits on X11 on a thread of its own; in a
seat's Yuna, encoder threads make the captures' PNGs, four at most, or the cores less one if fewer;
with Vulkan, one thread waits for the frames the GPU draws. `yuna mcp`'s front is one thread, and one
more while it sweeps old folders. Every thread
starts through `tasks::spawn`, which names it `yuna-…`
([ADR-0152](adr/0152-the-table-of-tasks-one-spawner-the-x11-manager-inline-at-m2-17.md)).

**What survives which failure** ([ADR-0080](adr/0080-what-survives-a-failure-and-yunas-own-panics.md)):

- A client's protocol error, or a request past a bound, ends or refuses that client alone
  ([ADR-0131](adr/0131-bounds-on-what-a-client-or-an-agent-may-ask.md)).
- A panic of the state thread is fatal: Yuna stops at once ([The program](#the-program)).
- A panic of an encoder fails its capture alone. A panic, failure or stall of an X11 window
  manager ends its Xwayland. An Xwayland that ends takes its seat's X11 programs with it; the
  next X11 connection starts another.
- A seat's socket that cannot accept a connection pauses, and a seat whose X display cannot be
  made goes without X11: neither stops Yuna.

## Crates and dependencies

One Cargo workspace; its crates live in `crates/`.

| Crate | What it is | Depends on |
|---|---|---|
| `yuna-types` | the shared vocabulary: the ids, `Direction`, `Tiling`, `PixelRect`, the logical geometry (`Point`, `Size`, `Rect`, `EPSILON`) and `WindowShell` ([ADR-0157](adr/0157-yuna-types-takes-the-logical-geometry-and-a-windows-shell.md)); an output's `Scale` in 120ths and its snapping to the pixel grid, the rectangles of a buffer's and a view's pixels, `Transform`, `FrameId` and `BufferId` ([ADR-0187](adr/0187-coordinate-spaces-a-windows-corner-snapped-once-the-scale-in-120ths.md)); level 0 of the map in [ADR-0159](adr/0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md) | nothing |
| `yuna-ipc` | the commands a caller asks of the compositor, why one is refused ([ADR-0146](adr/0146-the-compositors-interface-yuna-types-and-yuna-ipcs-commands.md)), and the events it tells ([ADR-0153](adr/0153-one-event-stream-marks-at-the-change-mcps-log-per-seat-the-bound.md)) | `yuna-types` |
| `yuna-layout` | the layout model; its maps of ids hashed by rustc-hash ([ADR-0160](adr/0160-the-layouts-maps-hashed-by-rustc-hash.md)) | `yuna-types`, rustc-hash |
| `yuna-motion` | the motion of the layout's arrangements; its maps of ids hashed by rustc-hash ([ADR-0228](adr/0228-yunas-maps-keyed-by-its-own-ids-hashed-by-rustc-hash.md)) | `yuna-layout`, `yuna-types`, rustc-hash |
| `yuna-colour` | the colour vocabulary: image descriptions as `color-management-v1` carries them, with no Wayland object; a view's final steps and its blend target, as data ([ADR-0186](adr/0186-yuna-colour-made-at-m2-7a-descriptions-and-the-final-steps-shape.md)) | nothing |
| `yuna-scene` | the retained scene, fed when Vulkan draws and in the tests ([ADR-0205](adr/0205-the-scene-fed-from-each-frame-and-checked-against-smithays.md)): nodes changed by batches, refused whole; views that latch recycled render lists and find their damage per entry and per buffer age; occlusion, ordered groups and the release of buffers in two steps; the lock, captures' filters, a capture's copy of its output and views rooted at a window; groups faded or rounded as one picture ([ADR-0217](adr/0217-a-group-faded-or-rounded-one-picture-an-image-only-where-its-layers-overlap.md)); snapshots of windows, within bounds, and live previews ([ADR-0133](adr/0133-yunas-scene-retained-its-damage-found-at-each-latch.md), [ADR-0188](adr/0188-the-scenes-contract-recycled-lists-two-releases-refusal-and-its-bounds.md), [ADR-0193](adr/0193-the-scene-as-built-a-groups-box-clips-ordered-groups-draw-by-place-lists-name-their-scene.md), [ADR-0199](adr/0199-captures-and-the-lock-in-the-scene-marks-a-filter-a-copy-and-the-roots-own-space.md), [ADR-0202](adr/0202-snapshots-and-previews-as-built-a-frozen-copy-walked-as-its-window-yunas-own-bounds.md)) | `yuna-types`, `yuna-colour`, rustc-hash |
| `yuna-render` | the Vulkan renderer, which Yuna draws with when asked ([ADR-0208](adr/0208-vulkan-in-yuna-behind-a-switch-one-copy-a-surface-the-loop-waiting-for-each-frame.md)): draws the scene's render lists into images, a group whose layers show through one another apart and then joined once, copies the clients' pixels it is handed, and reads frames back ([ADR-0206](adr/0206-the-vulkan-renderer-as-built-opaque-pieces-an-area-filter-and-a-closed-set-of-pipelines.md)); level 2 of the map, with `unsafe` code | `ash`, `yuna-colour`, `yuna-scene`, `yuna-types`, drm-fourcc, rustc-hash; `glslangValidator` to build |
| `yuna-surfaces` | the queue of commits and the surfaces' store, not yet wired ([ADR-0161](adr/0161-the-queue-of-commits-wayland-1-26s-content-update-graph.md) to [ADR-0167](adr/0167-the-content-update-graph-where-the-text-is-silent-drops-and-merges.md)) | `yuna-types`, rustc-hash |
| `yuna-process` | what every program Yuna starts shares, a seat's programs under their init, `yuna-init`, its second executable ([ADR-0174](adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md)), what Yuna reads of a process in `/proc`, its limit of open files, the bounded reap of a process it killed, the signal handlers' pipes, the variables everything Yuna starts keeps, and random bytes ([ADR-0175](adr/0175-yuna-process-and-its-second-executable-yuna-init.md)); level 2 of the map, with `unsafe` code | rustix, tracing |
| `yuna` | the headless compositor as a library, its MCP server, and the `yuna` program (`src/main.rs`) | Smithay, `yuna-colour`, `yuna-ipc`, `yuna-layout`, `yuna-motion`, `yuna-process`, `yuna-render`, `yuna-scene`, `yuna-types`, and the crates below |
| `yuna-wlcs` | [WLCS](#wlcs)'s integration module, a shared library WLCS loads, on the `yuna` library's interface | `yuna`, `yuna-types` |
| `yuna-bench` | the rivals' bench, the parity script and WLCS's runner | nothing of Yuna's |

- Each dependency's reason is a comment beside it, in the root [`Cargo.toml`](../Cargo.toml)'s
  `[workspace.dependencies]` and in each crate's manifest. `deny.toml` holds the policy on
  licences and advisories; [CONTRIBUTING](../CONTRIBUTING.md#dependencies) says how a new
  dependency is accepted.
- `yuna` uses Yuna's fork of Smithay at a pinned revision
  ([ADR-0112](adr/0112-smithay-pinned-patched-in-a-public-fork-left-at-stage-2.md), its
  [patches](smithay-patches.md)), with only its `wayland_frontend`, `desktop` and `renderer_gl`
  features. Beside it, named directly though Smithay depends on them too: wayland-server, calloop,
  the server side of wayland-protocols and wayland-protocols-wlr, xkbcommon, drm-fourcc, and rustix
  for the system calls; rustc-hash for its maps of ids; x11rb for the X11 window manager; zbus's
  wire format for D-Bus; `serde` and `serde_json` for MCP; `png` for captures; `tracing` for the
  logs. Its tests and measuring examples add proptest,
  the Wayland client crates, and `yuna-bench`'s readers of `/proc` and the DRM statistics.
- At run time Yuna needs libxkbcommon, linked; libglvnd's EGL and Mesa, loaded, or with
  `--renderer=vulkan` Vulkan's loader, `libvulkan.so.1`, and Mesa's lavapipe, or with `--gpu` the
  GPU's Vulkan driver; Xwayland, found on `PATH`; and `dbus-daemon` for the seats' accessibility
  and session buses, named by `YUNA_DBUS_DAEMON`, else found on `PATH`. The development shell and
  Yuna's package give them all (`flake.nix`).
- The rules: `yuna-types`, `yuna-colour`, `yuna-ipc`, `yuna-layout`, `yuna-motion`, `yuna-scene` and `yuna-surfaces` hold no
  Wayland or Smithay object;
  `yuna-types` depends on nothing; no crate re-exports another's types: each names the crate
  that defines them (ADR-0146); `yuna-bench` depends on nothing of `yuna`, so that it measures Yuna as it measures the
  others; `yuna` uses `yuna-bench` only in its tests and examples.
- The crate map is checked
  ([ADR-0151](adr/0151-the-crate-map-checked-by-rustc-and-a-script-yuna-transitional.md)): the map
  file, [`crates/map.toml`](../crates/map.toml), holds each crate's level, the outside libraries
  and who may use them, the modules allowed `unsafe` code with their counts, every `static` by
  name, and the files of `yuna` that name Smithay; `scripts/check.sh`'s `map` step compares it with
  `cargo metadata` and with rustc's `unsafe_code` lint. The workspace denies `unsafe` code; a
  module allowed it expects the lint, and the pure crates forbid it. Clippy refuses
  `thread_local!`, but in `yuna`'s program, whose root expects the lint for `fatal.rs`'s mark
  ([debt](debt.md)); there the map's list of statics refuses a second one. Clippy refuses
  `std::thread`'s spawns outside `tasks::spawn`; the tests, the examples and `yuna-bench` allow
  them at their roots, and WLCS's module's one thread expects the lint. `yuna` is the
  transitional crate until M2.19: the check keeps its lists exact, and review keeps them
  shrinking. The map also lists crates not made yet, each made with its milestone
  ([ADR-0159](adr/0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md)).

## The layout model

`yuna-layout` decides where every window is: on which seat, output and workspace, at which
rectangle, and which window each seat focuses
([ADR-0110](adr/0110-the-layouts-and-their-behaviours.md),
[ADR-0111](adr/0111-the-layout-models-shape-plain-ids-a-branch-per-seat-asked-and-committed-sizes.md)).
Its crate documentation, [`lib.rs`](../crates/yuna-layout/src/lib.rs), explains the tree and the
operations; `sizing.rs`, `scrolling.rs`, `dwindle.rs`, `floating.rs` and `geometry.rs` hold their
own rules.

- **Its boundary.** Plain ids in, rectangles out. The caller names seats, outputs and windows;
  the model names the workspaces and columns it creates, never giving an id twice. It holds no
  Wayland or Smithay object and reads no clock, so that every behaviour is a test without a
  compositor.
- **Who owns what.** A `Layout` holds seats; a seat holds its outputs, its workspaces left
  without an output, and its hidden special workspaces; an output holds its workspaces, shows one,
  and may show a special workspace over it. An operation reaches only its seat's branch, so an
  agent's seat never touches the owner's
  ([ADR-0138](adr/0138-agents-seats-one-seat-per-yuna-from-stage-2s-core.md)).
- **An operation** names a seat, for a key binding, which acts on what that seat focuses; or a
  window, for its client's request. The model finds them, applies the change to the workspace's
  tiling, scrolling columns or dwindle, or to its floating windows, then tidies the tree.
  Each window's record names the workspace that holds it, so that finding a window costs a
  search of its seat's workspaces by id, never of their windows.
- **Minimised windows** ([ADR-0168](adr/0168-yuna-minimises-a-window-out-of-the-layout-silent-back-in-its-place.md)) leave
  their workspace's layout as they would close, but the workspace keeps them, each with its
  place: its column, its index there, the column's width, fullscreen, or its floating rectangle
  and pin. `Layout::focus_window`, which activation and `FocusWindow` reach, puts one back there;
  an operation that would move or reshape one is refused (`WindowMinimised`).
- **Reading it.** The compositor reads `Layout::arrange`: each window an output shows, bottom to
  top, with the size it is asked, its rectangle on the output's pixel grid, its states, and its
  workspace, layer and column, which motion follows. Where one window is, `Layout::window_place`,
  costs a search of its seat's workspaces; its state too, `Layout::window`, a search of its
  workspace's windows; every window's state at once, `Layout::window_states`, one walk. Nothing in
  the model runs between operations.
- **Clients' sizes.** A window has the size it is *asked*, for its configure, and the size its
  client *committed*, which it is drawn at. The compositor passes on each client's limits and
  committed geometry. A dialog opens floating, centred on its parent.
- **Its invariants.** `Layout::check_invariants` checks every rule the model keeps; the tests
  call it after every operation.
- **How it fails.** Every operation takes ids that may be stale and answers with an error, never
  a panic; a refused operation changes nothing.

## Motion

`yuna-motion` turns the layout's jumps into what each frame draws
([ADR-0052](adr/0052-motion-in-a-pure-crate.md),
[ADR-0118](adr/0118-frames-presentation-times-and-the-clock.md)). Its crate documentation,
[`lib.rs`](../crates/yuna-motion/src/lib.rs), explains its springs, its curves and the motion of
an arrangement.

- **Its boundary.** It reads the layout and a time it is given. It holds no Wayland or Smithay
  object and reads no clock.
- **The flow.** After a change of the layout, the compositor calls `Motion::update` at the
  refresh's time. At each refresh, `Motion::frame` gives each window's rectangle and alpha at the
  time the frame is shown; `Motion::end` says when the output's motion ends; `told_visible`,
  which windows are told they are shown.
- **Its invariants.** Springs and curves are computed in closed form from their start alone,
  exact at their end ([ADR-0053](adr/0053-springs-in-closed-form-keeping-their-velocity.md)): a
  motion rests exactly at its arrangement, and then nothing runs. A spring retargeted keeps its
  velocity.
- **Its settings.** Both headless modes run with animations off, each change instant;
  `--animations` and `--reduced-motion` turn them on
  ([ADR-0109](adr/0109-animations-and-effects-what-moves-reduced-motion-and-games.md)).

## The queue of commits

`yuna-surfaces` decides what a client's commit becomes, what it waits for and when it applies
([ADR-0161](adr/0161-the-queue-of-commits-wayland-1-26s-content-update-graph.md) to
[ADR-0167](adr/0167-the-content-update-graph-where-the-text-is-silent-drops-and-merges.md)). Its
crate documentation, [`lib.rs`](../crates/yuna-surfaces/src/lib.rs), states its contract, its
bounds and how it fails. It is built alone: Yuna still applies commits through Smithay, and M2.16
wires the crate behind a switch.

- **Its boundary.** It knows surfaces and clients by `yuna-types`' ids, and stores a record whose
  type the core defines. It holds no Wayland or Smithay object, reads no clock and no descriptor:
  the core gives the time and a token for each constraint, a fence or a barrier it waits on
  itself.
- **The flow, once wired.** The core tells it each input: a surface made, a commit, a
  subsurface's parent or mode, a surface destroyed, a client gone, a token cleared, a transaction
  opened, the time passed. Each input writes what it caused into one `Effects`, which the core
  reuses: batches of applies, transactions done, tokens and records given back, objects made
  inert. The core then tells each protocol module the surface applied through its number, and
  the scene takes the batches between two latches.
- **Its model.** Wayland 1.26's content-update graph, as written, with the rules of ADR-0167
  where the text is silent; a transaction across windows is one more constraint; a surface holds
  at most 32 waiting updates, merged past it.
- **Its checks.** Scenarios name the column of three and the late fence; property tests compare it
  with a plain model of the text, and check that every queue empties once every token is cleared.

## The headless compositor

### Modules

`crates/yuna/src`, one job per module. Each module's documentation gives its contracts.

| Module | Its job |
|---|---|
| [`compositor.rs`](../crates/yuna/src/compositor.rs) | `Compositor`, the public face: the event loop, the display and `State`; a round; seats and outputs added and removed |
| [`command.rs`](../crates/yuna/src/command.rs) | `yuna-ipc`'s commands turned into the layout's operations for their caller's seat, or, to close a window, a request to its client |
| [`state.rs`](../crates/yuna/src/state.rs) | `State`, and the handlers that are not the shell's: surfaces, shared memory, outputs, presentation time, cursors |
| [`clock.rs`](../crates/yuna/src/clock.rs) | the clock and its deadlines |
| [`output.rs`](../crates/yuna/src/output.rs) | virtual outputs: their mode, buffer, damage, refresh boundaries and removal |
| [`vrr.rs`](../crates/yuna/src/vrr.rs) | the VRR panel an output may emulate |
| [`frames.rs`](../crates/yuna/src/frames.rs) | the frame loop |
| [`frame_record.rs`](../crates/yuna/src/frame_record.rs) | each seat's record of its frames, inputs and commits: three rings, written in place |
| [`waits.rs`](../crates/yuna/src/waits.rs) | the commits that wait for their buffer to be drawn; the number of a surface's commits, for [the boundary](#the-boundary) |
| [`fences.rs`](../crates/yuna/src/fences.rs) | the fences those commits wait for: a dma-buf's, taken from the kernel, all watched as one source |
| [`render.rs`](../crates/yuna/src/render.rs), `render/` | the session's renderer and what each output is drawn into: Smithay's GLES (`render/gles.rs`), with Yuna's element for X11 surfaces (`render/x11_surface.rs`), or `yuna-render` (`render/vulkan.rs`) |
| [`scene/`](../crates/yuna/src/scene/mod.rs) | feeds `yuna-scene` what each frame shows, then draws its render list through Vulkan ([Drawn through Vulkan](#drawn-through-vulkan)) or, in the tests, checks it against GLES's frame ([The scene, fed and checked](#the-scene-fed-and-checked)) |
| [`scale.rs`](../crates/yuna/src/scale.rs) | the scale each surface is told |
| [`dmabuf.rs`](../crates/yuna/src/dmabuf.rs) | `linux-dmabuf`: clients' dmabufs, checked and imported |
| [`shell.rs`](../crates/yuna/src/shell.rs) | `xdg-shell` and `xdg-decoration` in front of the layout; `Toplevel`, the record both shells' windows share |
| [`popups.rs`](../crates/yuna/src/popups.rs) | `xdg_popup`: placement, grabs, dismissal |
| [`activation.rs`](../crates/yuna/src/activation.rs) | `xdg-activation-v1`: tokens, activation, urgent windows |
| [`dialog.rs`](../crates/yuna/src/dialog.rs) | `xdg-dialog-v1`: the modal hint, read and not used yet |
| [`seats.rs`](../crates/yuna/src/seats.rs) | the seats, the owner's and each agent's |
| [`input.rs`](../crates/yuna/src/input.rs) | pointer and keyboard input on an agent's seat, and drag and drop |
| [`keymap.rs`](../crates/yuna/src/keymap.rs) | an agent's seat's keymap, and which keys type each keysym |
| [`text_input.rs`](../crates/yuna/src/text_input.rs) | `text-input-v3`, Yuna as the input method of agents' seats |
| [`virtual_input.rs`](../crates/yuna/src/virtual_input.rs) | the virtual keyboard and pointer of agents' seats' clients |
| [`locks.rs`](../crates/yuna/src/locks.rs) | the lock of what Yuna's thread alone holds |
| [`security_context.rs`](../crates/yuna/src/security_context.rs) | `wp-security-context-v1`: sandboxes' sockets, and which clients see the sensitive protocols |
| [`sent_actions.rs`](../crates/yuna/src/sent_actions.rs) | the last keys and buttons each seat's clients were sent |
| [`selection/`](../crates/yuna/src/selection/mod.rs) | the clipboard, the primary selection, data control and a drag's data; the selections Yuna holds itself |
| [`flights.rs`](../crates/yuna/src/flights.rs), [`render/watch.rs`](../crates/yuna/src/render/watch.rs) | a frame from its drawing to its end, with Vulkan while the GPU draws it; the task that waits for the GPU |
| [`capture.rs`](../crates/yuna/src/capture.rs) | captures: which frame, which pixels, the image's mapping |
| [`screencopy.rs`](../crates/yuna/src/screencopy.rs) | `ext-image-copy-capture-v1`, on captures |
| [`wlr_screencopy.rs`](../crates/yuna/src/wlr_screencopy.rs) | `wlr-screencopy-unstable-v1`, on captures |
| [`colour/`](../crates/yuna/src/colour/mod.rs) | `color-management-v1`: what outputs announce and surfaces declare |
| [`rest.rs`](../crates/yuna/src/rest.rs) | the rest auditor, through which every event source is inserted |
| [`events.rs`](../crates/yuna/src/events.rs) | the compositor's events: the marks at each change point, and their build into `yuna_ipc::Event`s |
| [`canary.rs`](../crates/yuna/src/canary.rs) | the parity script's canaries, costs injected only with the `parity-canary` feature, which no shipped build has |
| [`tasks.rs`](../crates/yuna/src/tasks.rs) | the table of tasks and the one spawner of Yuna's threads, with their bounded joins |
| [`xwayland/`](../crates/yuna/src/xwayland/mod.rs) | each seat's X display, its Xwayland and its X11 window manager |
| [`dbus/`](../crates/yuna/src/dbus/mod.rs) | Yuna's own D-Bus client, for the seats' accessibility and session buses |
| [`mcp/`](../crates/yuna/src/mcp/mod.rs) | the MCP server of a seat's Yuna, and `yuna mcp`'s front (`front/`) |
| [`ipc/`](../crates/yuna/src/ipc/mod.rs) | the IPC socket: its JSON shapes, which MCP shares, the JSON lines' framing, which MCP shares too, and its server |
| [`main.rs`](../crates/yuna/src/main.rs), `fatal.rs`, `msg.rs` | the program alone: its command line, its signals, its fatal path, and `yuna msg`, the IPC socket's client; its logs start through the library's `start_logging`, which WLCS's module shares |

### A round of the event loop

`Compositor::dispatch` runs one round. `yuna --headless` repeats rounds through
`Compositor::run_until`, which serves the IPC socket between them
([The IPC socket](#the-ipc-socket)); in a seat's Yuna of `yuna mcp`, `Server::dispatch` runs each round, then
serves what came; tests call `dispatch` themselves, and `Compositor::advance` on the manual clock.

1. On the real clock, one calloop timer is armed at the clock's earliest deadline. The loop then
   waits for a source: a client, a new connection, that timer, an X11 window manager's events,
   in `yuna --headless` the IPC socket's connections, or in a seat's Yuna the MCP server's pipes
   and timers. Every source is inserted through the
   [rest auditor](#the-rest-auditor), which counts what woke Yuna.
2. The seats' sockets that paused on a failed `accept` listen again once their pause ends. The
   X11 window managers' events are handled, in a slice of the round (`MANAGER_SLICE`).
3. The clients' requests are read: Smithay dispatches them to Yuna's handlers.
4. The clock's deadlines due by now run.
5. The round ends (`Compositor::flush`): the clients the display ended are freed, Yuna's writes
   of agents' clipboards go on, the X11 window managers get their commands (on the manual
   clock, with Yuna's time before them), what closed windows and destroyed surfaces left is
   freed, and the events written are sent.

### Time and deadlines

The clock ([`clock.rs`](../crates/yuna/src/clock.rs),
[ADR-0118](adr/0118-frames-presentation-times-and-the-clock.md)) owns every deadline of the frame
loop. Its `Deadline` names each kind, each armed once at most:

- two per output: its next refresh, and the boundary its held presentation feedback waits for;
- the hidden windows' frame callbacks, at the earliest time among the windows no output shows
  that wait for them, kept in a set ordered by that time (`frames.rs`);
- the X11 windows' sync requests and pings (`xwayland/answers.rs`);
- the drags between X11 and Wayland (`xwayland/drags.rs`);
- on the manual clock, each X11 window manager's earliest transfer or drag time limit, which the
  manager tells Yuna. The manager runs on Yuna's time, which Yuna sends it at each round's end:
  an advance that passes the limit sends the time it reached, and the limit takes effect once
  the manager's thread has run (`xwayland/manager/time.rs`,
  [ADR-0152](adr/0152-the-table-of-tasks-one-spawner-the-x11-manager-inline-at-m2-17.md)).

In real mode, time is `CLOCK_MONOTONIC`; with no deadline armed, no timer is. In manual mode,
for tests and for `yuna mcp --manual-clock`, time starts at the real monotonic time and moves only
through `Compositor::advance`, a test's call or MCP's `clock` tool, which never moves it past real
time; each deadline it passes runs at its own time, in order. A *draw hook*
(`Compositor::set_draw_hook`) may move manual time while a frame draws, to make a drawing late.

Every other timer is an event source of its own, inserted through the rest auditor, which names
each kind in `rest::Source`: MCP's waiting calls and captures, the programs' pace and throttle, a
seat's closing, Xwayland's start, end and pauses and its manager's watchdog, a seat socket's
pause, the accessibility buses' start and walks, an agent's clipboard reads and writes, and the
rest log's own second, among others.

An output's *refresh boundaries* come at its rate from its creation, each computed from the rate,
so that errors never add up (`Boundaries`, in `output.rs`). An output under VRR asks its panel
instead (`vrr.rs`). Both answer the frame loop through `Timing`.

### A frame

The frame loop ([`frames.rs`](../crates/yuna/src/frames.rs),
[ADR-0118](adr/0118-frames-presentation-times-and-the-clock.md)) draws an output only at a refresh
something armed, and only if something on it is damaged. Its module documentation gives each
step; in short:

- **What arms a refresh**: a commit of a surface shown on the output; a change of the layout; a
  capture; the output's creation or change of mode; a popup or an X11 menu that came, went or
  moved; and, while the output's motion runs, each refresh. At rest, nothing is armed.
- **When it is due**: at once when the output is idle; otherwise the output's *lead* before the
  boundary it can reach. The lead is the longest drawing of the last half second, with a floor
  and a margin, at most one period (`DRAWING_WINDOW`, `DRAWING_FLOOR`, `LEAD_MARGIN`). An output
  whose last frame the GPU still draws waits for its end ([below](#drawn-through-vulkan)).
- **At the refresh**:
  1. If the layout changed, the motion takes it and every output is arranged again. Windows are
     told their sizes and states. Each seat's keyboard focus changes window only here.
  2. The motion gives the frame at the time it is shown. The output is drawn if anything on it is
     damaged, and keeps what it drew, which captures cut.
  3. Frame callbacks go out: once the frame is drawn with GLES, once it is given to the GPU with
     Vulkan. Presentation feedback is held until the boundary the frame is shown
     at, through the output's presentation deadline.
  4. While the motion runs, the next refresh is armed.
- **A frame's identity**
  ([ADR-0155](adr/0155-a-frames-identity-an-opaque-id-numbered-rings-and-a-frames-tool.md)). A
  refresh armed when none was takes a `FrameId`; aimed again sooner under VRR, it keeps it. What
  the refresh was armed with is read when it fires, before an arrangement may arm the next. When
  it runs, its record goes into its seat's ring of frames
  ([`frame_record.rs`](../crates/yuna/src/frame_record.rs)): what it did, its causes, when it
  was armed, ran, sampled, drawn and shown, the refresh it aimed at, and the numbers of the seat's
  inputs and commits it covers, those since the output's frame before. Each input is recorded
  where it is sent to clients, with its device and the MCP call that sent it; each commit once
  per request, with its window and whether it brought a buffer. Each record costs a constant
  amount, written in place: the record adds no allocation to a frame. The `frame drawn` log line
  carries the id and the causes. MCP's `frames` reads the rings.
- **Causes.** A commit is a cause only when it brought a buffer; one of a frame callback or
  damage alone arms the refresh that calls its client back, but is no cause. A window's first
  buffer is its client's commit, noted by the arrangement on the output that first shows it
  alone, not a change of the layout.
- **Drawn, and told.** What is drawn follows the motion; what a client is told, its configure,
  its visibility and its outputs, follows its place. So a window gets at most one such change per
  operation, never one a frame. Hit tests, the pointer's focus and MCP's `windows` read the
  motion now, or at the time the output's last frame sampled if that is later: never past what
  was drawn.
- **Hidden windows**, on a workspace not shown or scrolled out of view, are told `suspended` and
  called back once a second (`HIDDEN_FRAME_INTERVAL`). A window the layout refused is treated the
  same way, so that no client waits for ever. Those waiting for callbacks are kept in a set
  ordered by when each is due (`HiddenFrames`): the deadline takes the windows due, never walks
  every window.
- **Minimised windows** are hidden, told `suspended`, and called back never: their client, or a
  command, asked them to disappear ([ADR-0168](adr/0168-yuna-minimises-a-window-out-of-the-layout-silent-back-in-its-place.md)). They count among no
  hidden windows waiting, so nothing of Yuna runs for them until activation or `FocusWindow`
  brings them back; the frame callbacks they asked meanwhile come at the first refresh that
  shows them.
- **How it fails.** A drawing the renderer fails is logged, once every
  `FAILED_DRAWINGS_LOG_PERIOD` at most; its presentation feedback is discarded and the captures
  waiting on it fail. A client's buffer that fails to draw is left out of the frame by Smithay's
  renderer, which logs it.

### The scene, fed and checked

The scene is fed at each refresh of an output
([`scene/`](../crates/yuna/src/scene/mod.rs),
[ADR-0205](adr/0205-the-scene-fed-from-each-frame-and-checked-against-smithays.md)) when Vulkan
draws, from its lists, and when GLES draws with `Config::check_scene`, which the tests turn on to
compare the two:

1. `read.rs` writes the frame as a *picture*, plain values (`picture.rs`): a group for each window,
   popup and X11 menu, back to front, and their surfaces, each with its place, its buffer and what
   changed in it. A dmabuf keeps its name while it lives; a surface that shows shared memory has
   one name of its own, whichever buffer it holds, while their size and format stay.
2. `tree.rs` compares the picture with the output's last one and gives the scene one batch of what
   changed. A batch refused costs this output its nodes, and the picture is fed again whole.
3. The output's view latches a render list. Vulkan draws it. With GLES, `check.rs` compares it
   with Smithay's elements, one by one, their buffers included, and its damage with the pixels that
   changed since the output's last frame. A difference panics: the test fails.

Only `read.rs`, `copies.rs` and `check.rs` name Smithay. The program drawing with GLES leaves
`check_scene` off: it makes no scene and pays nothing.

### Drawn through Vulkan

`--renderer=vulkan` ([ADR-0208](adr/0208-vulkan-in-yuna-behind-a-switch-one-copy-a-surface-the-loop-waiting-for-each-frame.md))
has `yuna-render` draw, on Mesa's lavapipe, or on a GPU with `--gpu`. GLES is the default until
M2.9. At a refresh,
`SceneFeed::draw_frame`:

1. feeds the scene and latches the output's view. Nothing changed, nothing is drawn;
2. forgets the textures of what nothing shows any more, before the frame is given to the GPU: a
   dmabuf still imported could have it wait for its client. One given back to its client by a commit
   is forgotten at the end of that round, `State::release_textures`
   ([ADR-0210](adr/0210-clients-dmabufs-with-vulkan-imported-while-shown-and-let-go-before-the-frame-that-no-longer-shows-them.md));
3. has the renderer draw the list into the output's one image: only the damaged parts. `copies.rs`
   copies out of the clients' pools what changed of what shows, into one texture a surface; it gives
   a dmabuf as it is, which the renderer imports and reads where it lies;
4. hands back the frame, *in flight* until the GPU is done with it.

The loop then goes on ([`flights.rs`](../crates/yuna/src/flights.rs),
[ADR-0226](adr/0226-a-frame-is-given-to-the-gpu-and-ended-when-it-is-done.md)). The output holds its
frame in flight, one at most: its list, the dmabufs it reads, which their clients do not get back, and
what its refresh found. The task `yuna-gpu` ([`render/watch.rs`](../crates/yuna/src/render/watch.rs))
waits for it and wakes the loop, which ends it: it reads from the GPU when the drawing ended, takes the
list back, records the frame, copies its captures, holds its feedback until its boundary, and arms the
refresh asked meanwhile. On the manual clock, the loop waits for the frame in the call that drew it.

A frame that lacked a client's pixels has the next one drawn whole. One not done after 5 seconds
(`FRAME_BOUND`) is *overdue*: its refresh has failed, the next ones arrange and call back but draw nothing,
and the output is drawn again once it is done. After one that failed, the image holds none until
the next change or an agent's capture. Captures
read the image back, as with GLES (`SessionRenderer::read_pixels`).

No test draws on a GPU: `scripts/compare-devices.py`, which an agent runs when the renderer changes,
draws the renderer's tests and real programs on one, and compares them with lavapipe's.

### A window's life

An `xdg_toplevel` ([`shell.rs`](../crates/yuna/src/shell.rs),
[ADR-0111](adr/0111-the-layout-models-shape-plain-ids-a-branch-per-seat-asked-and-committed-sizes.md)):

1. Its initial commit gets a first configure: the size `Layout::size_on_open` foretells, tiled on
   all four edges, decorations on the server's side ([ADR-0024](adr/0024-no-title-bars.md)).
2. Its first buffer opens it in the layout, with its parent, its limits and its window geometry.
   A window past a cap (`MAX_WINDOWS_PER_CLIENT`, `MAX_WINDOWS`), or that the layout refuses, is
   not shown, and gets frame callbacks at the hidden windows' rate
   ([ADR-0131](adr/0131-bounds-on-what-a-client-or-an-agent-may-ask.md)).
   `xdg_toplevel.set_minimized` on a mapped window minimises it; before it is mapped, it is
   ignored.
3. Each later commit passes on its limits and geometry when they change, and arms its output's
   refresh when the window is shown.
4. Its configures follow the layout's arrangements, at refreshes. Fullscreen and maximise
   requests always get one, as xdg-shell asks.
5. A commit without a buffer, or the destruction of the toplevel or of its surface, closes it. A
   client that leaves, or that the display ends, has its toplevels destroyed by the round's end.

The command `CloseWindow` asks a window's client to close it: `xdg_toplevel.close`, or for an
X11 window `WM_DELETE_WINDOW`, else its X11 client is ended.

### A command

A caller (a test, MCP's `outputs` and `workspaces` tools, the IPC socket; later key bindings and
Hollow) asks `Compositor::command(Caller, Command)` with `yuna-ipc`'s types
([ADR-0146](adr/0146-the-compositors-interface-yuna-types-and-yuna-ipcs-commands.md),
[ADR-0183](adr/0183-the-ipcs-reads-and-commands-minimise-a-floating-size-outputs.md));
[`command.rs`](../crates/yuna/src/command.rs) answers it with `Done`, or with a `Refusal` that
changed nothing:

1. The caller's seat must be one Yuna holds: `UnknownSeat` otherwise, before any other check.
2. On an agent's seat, every seat but the owner's, the name of a workspace the command names
   (`Command::workspace`), a special one included, is `MAX_WORKSPACE_NAME` bytes at most:
   `WorkspaceNamePastBound` otherwise, whatever else the command names.
3. A window or an output the command names (`Command::window`, `Command::output`) must be the
   caller's seat's: any other, another seat's or none, is refused with `WindowNotOnSeat` or
   `OutputNotOnSeat`, alike, so that an agent neither reaches nor learns of another seat's.
4. A window given as none is the one the caller's seat focuses: `NoFocusedWindow` when none is.
5. `CloseWindow` asks the window's client to close it
   ([A window's life](#a-windows-life)); `Minimise` takes the path of a client's own minimising,
   `State::minimise_window`, so that a window minimises one way whoever asks; `SetFloatingSize`
   is the layout's ask and a configure owed to the window, `State::set_floating_size`, so that a
   window asked that size already still has a configure to answer. `AddOutput`,
   `ConfigureOutput` and `RemoveOutput` read the output's values from the command's
   `OutputSettings`, each left out the default output's for an output added and the output's own
   for one configured; on an agent's seat they meet the bounds on its outputs
   ([Outputs](#outputs)); then the output is made, changed or removed. Every other command
   becomes the layout's operations for the caller's seat, and the layout's refusal becomes a
   `Refusal` in its own words.
6. `AddOutput` answers `Done::OutputAdded` with the new output's id, every other command applied
   `Done::Applied`. A command that changed the layout arms every output's next refresh,
   animated; a refused one arms nothing.

A command added is a variant in `yuna-ipc`, its window, output and workspace in
`Command::window`, `Command::output` and `Command::workspace`, whose matches list every variant so
that the compiler asks for them, and its dispatch here, with its story in
`tests/headless/commands.rs`, or `output_commands.rs` for the outputs and the agents' bounds. Its
wire form follows ([ADR-0180](adr/0180-the-ipcs-wire-json-lines-its-shapes-written-once-in-yuna-shared-with-mcp.md)):
its request in `ipc/shapes.rs` (`Request`, `asked`, `command_kind`, `KINDS`), its example in
`tests/contracts/socket.json`, full and minimal, and an `added-` changelog fragment; the lint on
`command_kind` and the contract's test say what is missing.

### The compositor's events

What changes is told as `yuna_ipc::Event`s, one stream for every reader: MCP's agents and the IPC
socket's subscribers today, Hollow later ([ADR-0153](adr/0153-one-event-stream-marks-at-the-change-mcps-log-per-seat-the-bound.md)).
[`events.rs`](../crates/yuna/src/events.rs) is the one module that makes them.

1. **Nothing is kept until someone watches** (`Compositor::watch_events`); then every window,
   output and workspace there is, is marked, so that the first build tells them. Each watch is
   counted: `yuna mcp`'s server watches from its start, the IPC socket's server in `yuna
   --headless` while a connection subscribes. When the last watch ends
   (`Compositor::unwatch_events`), the marks and what was told are dropped, and nothing is marked
   again until the next watch.
2. **Marks at the change points.** Each place where a fact an event tells changes calls in with
   what changed, never a description: a window mapped or closed, its title or application id, its
   answers to pings; the arrangement, which compares each output's places before and after; a
   window shown on another output; a command that moves a window; a window floated, tiled, made
   fullscreen or minimised, by a command or its client; an output added, configured, moved or
   removed; that a workspace may have changed, at a command that may add, rename or empty one, a
   window closed on an unnamed workspace its output was not last told to show, an output added
   or removed; at each change of the layout, the focus; a client that left, a connection refused.
3. **The build** (`Compositor::take_events`), at each round's end in `yuna mcp`, and in `yuna
   --headless` while the IPC socket watches, turns the marks into events, comparing each marked fact with what it last told: a title changed a thousand
   times in a round is one event, and a window opened and closed in one round is told both. It
   reads the marked windows alone; a window's place waits until no arrangement is pending. After
   a change of the layout it also reads the state of each window told fullscreen, which another
   window's operation may end, and of each told minimised that the layout no longer holds so,
   brought back by whoever focused it. It reads the workspaces only when one may have changed:
   when one was marked, or when, after a change of the layout, an output shows another workspace
   than told, as an activation makes it, which also sees an unnamed workspace dropped once its
   output shows another; it then reads every output's workspaces, as the reads list them, their
   windows' ids copied.
4. **Each event names its seat.** The core keeps no queue per reader: the seat's log is the bound,
   one type for MCP's `events` and the socket's subscribers
   ([`ipc/log.rs`](../crates/yuna/src/ipc/log.rs)): its last 1,024 events, numbered per seat, each
   kept as the compositor told it and written to JSON once, when a reader first reads it, an
   output added or changed carrying its description as it was then. Each reader holds a cursor in it. MCP's server holds a log for each agent's seat
   ([The MCP server](#the-mcp-server)); the IPC socket's server one for its seat, emptied when its
   last subscriber leaves, its numbering kept ([The IPC socket](#the-ipc-socket)).

The stream folds into the reads
([ADR-0182](adr/0182-the-ipcs-events-the-seats-log-read-by-a-cursor-the-state-first.md)): a window
told opened is tiled, not fullscreen, not minimised and answering until an event says otherwise;
its workspace is told by id beside its name; each workspace an output lists is told added,
changed and removed, with its name, its output and whether that output shows it, though not
where it stands in the list; and `Compositor::windows` cuts a window's texts at the bound events
cut them at, 512 bytes. A property test, `tests/headless/event_stream.rs`, folds the stream into
a state after random operations and compares it, field by field, with what the compositor and
the layout describe: a change point left unmarked fails it when its random cases reach it, which
for some takes thousands of cases; the sequences they seldom reach are written out beside them,
every command of theirs applied. Its windows are Wayland ones, which Yuna never pings: an X11
window told unresponsive, then responsive, is a story of `x11_windows.rs`.

### Popups

Popups ([`popups.rs`](../crates/yuna/src/popups.rs)) are not windows of the layout: Smithay's
`PopupManager` keeps each window's popups in a tree on its toplevel's surface. A popup is placed
by its positioner within the output its window is shown on, drawn just above its window, called
back with it, and dismissed with it. An explicit grab is granted only on the popup's client's own
seat, with a serial that seat sent to the window; each seat has its own grab. Between refreshes,
the keyboard moves only within the window it is on. A popup past a bound (`MAX_POPUPS_PER_WINDOW`,
`MAX_POPUP_DEPTH`), or with a nonsense positioner, is dismissed at once.

### Activation and dialogs

[`activation.rs`](../crates/yuna/src/activation.rs) serves `xdg-activation-v1`. A token is valid
only when asked with its client's own seat and a serial that seat sent there; it lasts
`TOKEN_LIFETIME` and is used once, by a window of that seat: another seat's window that names it
leaves it unused. With a valid token, the layout decides (`Layout::request_activation`): the
window takes the focus at the next refresh, unless a fullscreen window holds the screen. Otherwise
the window is only marked urgent, so that no program takes a game's screen. An X11 window's
`_NET_STARTUP_ID` may name a token, and its client's `_NET_ACTIVE_WINDOW` is an activation without
one ([An X11 window's life](#an-x11-windows-life)).

[`dialog.rs`](../crates/yuna/src/dialog.rs) offers `xdg-dialog-v1`. Dialogs open on their
parent through `xdg_toplevel.set_parent`; the modal hint is read, and nothing uses it yet.

### Outputs

Virtual outputs ([`output.rs`](../crates/yuna/src/output.rs),
[ADR-0123](adr/0123-the-headless-backend-virtual-outputs-llvmpipe-and-dmabufs.md)) have any size,
rate and scale, and no monitor. Each belongs to one seat. A compositor keeps `MAX_OUTPUTS` at
most, every seat's together. A caller adds, changes and removes them by commands
([A command](#a-command)); `Compositor::add_output`, `configure_output` and `remove_output` do
the same for any seat and a whole mode, for `--output`'s outputs, MCP's `seat create`, the
examples and the tests.

On an agent's seat, through MCP or any other caller, the dispatch bounds what its commands ask
([ADR-0183](adr/0183-the-ipcs-reads-and-commands-minimise-a-floating-size-outputs.md)): an
output's side to `MAX_OUTPUT_SIDE`, and all of Yuna's outputs, every seat's, to
`MAX_OUTPUT_PIXELS` together, the pixels of 16 outputs at 3840 × 2160. The owner's outputs are
bounded by the count and the renderer's limit alone, and may pass the pixels' bound: past it, an
agent's output configured is refused only when it gains pixels, so that a change of rate or a
smaller size is still taken. MCP's `seat create` bounds its seat's first output with the same
check.

- **Added** (`Command::AddOutput`): to the right of every output. Its first frame is armed,
  and its global announced at the round's end. An output refused, by the renderer or the
  layout, spends no id.
- **Changed** (`Command::ConfigureOutput`, MCP's `outputs configure`): applied whole, or
  refused with nothing changed, as a monitor set to another mode
  ([ADR-0090](adr/0090-an-outputs-mode-and-scale-changed-whole-through-mcp.md),
  [ADR-0082](adr/0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md)
  item 7). `State::configure_output` lists what follows: the layout's places, the buffer, the
  refresh timing, the colours, what clients and surfaces are told, the captures.
- **Removed** (`Command::RemoveOutput`), unless it is its seat's last: its workspaces go to
  another output of its seat. Its surfaces leave it, its held feedback is discarded, its deadlines
  are disarmed, and its captures fail (`State::drop_output`). Its global is disabled at once and
  destroyed `RETIRED_GLOBAL_LIFETIME` later, so that a client that bound it late is not ended for
  it. A closed seat's `wl_seat` goes the same way.
- **Under VRR**, an output emulates amdgpu driving the owner's DisplayPort Adaptive-Sync monitor
  ([ADR-0119](adr/0119-emulated-vrr-as-amdgpu-and-the-owners-monitor-do.md)). Its panel
  ([`vrr.rs`](../crates/yuna/src/vrr.rs)) computes when a frame ready at a given time would show,
  when asked, never on a timer. A test in `vrr.rs` replays the monitor's traces
  (`crates/yuna/tests/fixtures/`); what the emulation does not reproduce is in the
  [debt](debt.md#vrr).
- **HDR**: an HDR output announces the owner's monitor's colours ([Colours](#colours)).

### Scale

An output's scale is a whole number of 120ths, from 30 (0.25) to 960 (8): `yuna_types::Scale`,
which the layout, the motion and the outputs share
([ADR-0187](adr/0187-coordinate-spaces-a-windows-corner-snapped-once-the-scale-in-120ths.md)).
A scale asked by a command is taken at its nearest 120th and reported as taken, so that a client
hears the scale Yuna draws at and sizes its buffer to Yuna's pixels.

Each surface is told the scale of the output its window is shown on: `wp_fractional_scale_v1`'s
preferred scale, and `wl_surface.preferred_buffer_scale`
([`scale.rs`](../crates/yuna/src/scale.rs), which says when). A client that follows the
fractional scale draws its buffer at its window's physical size and sets its viewport to its
logical size. Drawn at a rectangle the layout put on the physical grid, its window is then exact:
one buffer pixel to one physical pixel. A client that draws at an integer buffer scale is scaled
when drawn ([debt](debt.md)).

X11 windows are drawn by an element of Yuna's own
([`render/x11_surface.rs`](../crates/yuna/src/render/x11_surface.rs),
[ADR-0124](adr/0124-x11-windows-across-outputs-of-different-scales.md)). Xwayland draws every
window of its seat at one scale, *XWayland's scale* S: the largest of the seat's outputs when it
started, fixed for its life. On an output of scale s, an X11 pixel covers s / S physical pixels:
copied texel for texel at s = S, averaged by the *area filter* below S, scaled up bilinearly
above S. The pointer on an X11 window is measured from where this element draws it.

### Buffers

Clients' buffers come through `wl_shm` or `linux-dmabuf`
([`dmabuf.rs`](../crates/yuna/src/dmabuf.rs),
[ADR-0123](adr/0123-the-headless-backend-virtual-outputs-llvmpipe-and-dmabufs.md)).
`linux-dmabuf` is offered only when the renderer imports a format, with feedback that names one main
device: the render node with `--gpu`; on the processor, no device (`dev_t` 0), since llvmpipe and
lavapipe read a buffer through a mapping of its file. Mesa's clients on the processor
then draw through `wl_shm`, and a GPU client shares buffers the processor can map, or has its buffer
refused. lavapipe imports only where Yuna may open `/dev/udmabuf`; elsewhere, and on a device without
Vulkan's extensions for it, clients share memory.

Each dmabuf is checked and imported when its client creates its buffer, so that the client
learns at once whether it can be used. Yuna takes only buffers that cannot make it fault when it
draws: each plane in a file that can never shrink, and on the processor, laid out row by row within
its file and mapping as llvmpipe maps it; with Vulkan, neither turned nor interlaced, and as large
as the driver lays it out. Anything else is refused: `failed`, or for `create_immed` the protocol's
error, which ends that client alone. The module says why each check exists.

### A commit whose buffer is not drawn

A client commits a dmabuf before its GPU has drawn it. Yuna holds that commit until it is
([`waits.rs`](../crates/yuna/src/waits.rs),
[ADR-0211](adr/0211-a-commit-waits-in-its-queue-until-its-buffer-is-drawn.md)):

1. When the client asks for the commit, before Smithay takes it, Yuna takes the *fence* of the
   drawing left in its buffer, a file readable once it is done; none if it is done.
2. Smithay keeps the commit in its client's queue. The surface shows what it showed, its frame
   callbacks wait, and no frame of Yuna's does.
3. The fence done, the loop wakes, and the commit applies as any other: from there on, what the
   commit does is the same whether it waited or not.

What follows a commit is done once a transaction of Smithay's, the surfaces whose state applies
together: a window's surface and its synchronised subsurfaces (`State::transaction_applied`). It may apply
outside any commit request, or within another surface's.

Some requests need a waiting commit applied at once, and too many waiting are let go: the module
says when. A client that draws again in the image it shows is not held, only counted
([debt](debt.md#the-vulkan-renderer)).

### Seats and input

A seat ([`seats.rs`](../crates/yuna/src/seats.rs),
[ADR-0138](adr/0138-agents-seats-one-seat-per-yuna-from-stage-2s-core.md),
[ADR-0117](adr/0117-an-agents-seat-through-mcp-tools-input-keyboard-text-and-closing.md))
is a Smithay seat with a keyboard and, for an agent's, a pointer. Each has its own focus, popup
grab, selections, cursor, clients, outputs, socket, X display and branch of the layout. Seats
isolate focus and input, not processes: any program of the user may reach any seat's socket or
bus.

- **The owner's seat**, `OWNER_SEAT`, exists from the start and takes no input headless; in
  `yuna mcp` it has no `wl_seat` global, output or socket. **An agent's seat** gets the next id,
  never reused, a `wl_seat` named `agent-<id>`, and a `us` keyboard whatever the machine's
  settings.
- **A client belongs** to the seat whose socket it came through, recorded in its `ClientState`
  with its process (`ClientProcess`), read once when Yuna accepts it. Its windows open on that
  seat's workspaces, and every focus of a seat is on its own clients' surfaces. Yuna's fork of
  Smithay shows each client only its own seat's `wl_seat` and outputs.
- **A sandboxed client** came through a socket that a sandbox engine gave Yuna for the programs it
  isolates ([`security_context.rs`](../crates/yuna/src/security_context.rs)). It belongs to the
  engine's seat, and never sees the sensitive protocols: data control, captures, virtual input
  ([ADR-0220](adr/0220-sensitive-protocols-hidden-from-sandboxed-programs-data-control-on-every-seat.md)).
- **Who a client is.** For an agent's seat, Yuna takes the peer's pidfd at the accept
  (`SO_PEERPIDFD`, `yuna-process`), reads the processes above it in `/proc`, then polls the
  pidfd: a peer still running had its pid all along, so the record is its own (`Identity`); one
  that had exited has no lineage. The pidfd is closed at once
  ([ADR-0156](adr/0156-a-clients-pidfd-at-accept-its-life-read-by-poll.md)). The compositor tells
  each client it accepted (`Compositor::take_client_arrivals`), and MCP resolves its program
  once, in the round that accepted it, and keeps it by the client's number: the program whose
  tree the process is in, as its seat's init tells; for a process in no seat, from that record.
- **Input** reaches an agent's seat through the compositor's calls, which MCP makes
  ([`input.rs`](../crates/yuna/src/input.rs)), and through its clients' virtual keyboards and
  pointers ([`virtual_input.rs`](../crates/yuna/src/virtual_input.rs)). A pointer finds what is
  under it where the frame drew it. A press focuses the window under it, whose keyboard follows
  at the next refresh. Keys are named by keysym and typed through the seat's keymap
  ([`keymap.rs`](../crates/yuna/src/keymap.rs)), which its agent may change. Text that no key
  types goes to the focused text field through `text-input-v3`, Yuna being the input method
  ([`text_input.rs`](../crates/yuna/src/text_input.rs)), or else through a keymap Smithay injects
  for it. A seat holds `MAX_HELD_KEYS` keys and `MAX_HELD_BUTTONS` buttons at once, whoever
  presses them.
- **Removing a seat** (`Compositor::remove_seat`): its keys and buttons are released and its
  focus leaves first; then its socket and X display go, its clients are ended and freed, and last
  its outputs, its place in the layout and its `wl_seat` global. A seat's outputs coming and going,
  or its removal, never end another seat's motion.
- **Bounds.** A seat serves `MAX_CLIENTS_PER_SEAT` clients at once, its Xwayland neither counted
  nor refused ([ADR-0147](adr/0147-a-seat-connects-256-clients-at-most.md)). Past it, a
  connection on the seat's socket is accepted and closed at once while the socket listens on; Yuna
  logs a warning and tells MCP's agents `client_refused`, both at most once a second of real time
  per seat, with the refusals since the last told. An in-process connection
  (`Compositor::connect_client_to`) gets an error. A place is free once the display has ended
  the client that left. Yuna keeps up to `CLIENT_BUFFER_BYTES`, 1 MiB, of events for a client that
  does not read them; the display ends one whose next event passes it
  ([ADR-0136](adr/0136-a-client-that-stops-reading-1-mib-and-its-motion-merged.md)).
- **How it fails.** A seat's socket that fails to `accept`, most often out of descriptors, pauses
  `SOCKET_PAUSE` rather than stop Yuna, the owner's in `yuna --headless` too. The program raises
  its limit of open files at start ([The program](#the-program)).

### Selections

Each seat has its own clipboard and primary selection, which follow its keyboard focus, so a
selection never crosses seats. [`selection/`](../crates/yuna/src/selection/mod.rs) keeps who owns
each, and gives its protocols one part each: the requests and offers of `wl_data_device`,
`primary-selection` and `ext-data-control` (`protocol.rs`), a drag's data (`drag.rs`), and Yuna's
own writes (`writes.rs`). Between Wayland clients, Yuna passes the reader's pipe to the source and
never touches the data. The client with the keyboard may set a selection, and another only in
answer to a key or click it was sent, no older than the last copy's
([ADR-0219](adr/0219-who-sets-a-selection-the-keyboard-or-a-later-action.md),
[`sent_actions.rs`](../crates/yuna/src/sent_actions.rs)); one refused is told. Yuna
holds a seat's selection itself for two kinds of owner: an X11 program of the seat, and an agent
through MCP. A client's devices, and a source's MIME types, are bounded (`MAX_DEVICES_PER_CLIENT`,
`MAX_MIME_TYPES_PER_SOURCE`), and a selection replaced many times in a round is told twice, so that
no program's copies fill another's buffer.

- **Between X11 and Wayland**, both ways
  ([ADR-0091](adr/0091-the-clipboard-between-x11-and-wayland-who-reads-and-its-bounds.md)). The
  seat's X11 window manager speaks X11's side on its thread
  ([`xwayland/bridge.rs`](../crates/yuna/src/xwayland/bridge.rs), which tells the flow step by
  step). Yuna's loop decides what the seat's Wayland selections are
  ([`xwayland/selections.rs`](../crates/yuna/src/xwayland/selections.rs)) and never touches X11's
  data. X11 reads the seat's Wayland selections only while one of the seat's X11 windows has the
  keyboard. Transfers are bounded in time, size and number (`X11_TRANSFER_TIMEOUT`,
  `MAX_X11_TRANSFER_BYTES`, `MAX_X11_TRANSFERS`); each failure ends its own transfer alone. X11's
  `STRING` is Latin-1, converted both ways; a selection cleared on Wayland's side is lost in X11
  too; and the MIME types made known to X11 are bounded (`MAX_X11_MIME_ATOMS`;
  [ADR-0221](adr/0221-between-x11-and-wayland-text-in-its-encoding-a-clear-for-both-a-refusal-told-atoms-bounded.md)).
- **An agent's clipboard**, MCP's `clipboard` tool
  ([ADR-0101](adr/0101-an-agents-clipboard-through-mcp.md),
  [ADR-0132](adr/0132-an-agents-clipboard-data-with-control-characters-in-base64.md)). `get`
  reads the selection as a client's paste would; the server watches the pipe on the loop and never
  waits. `set` makes text the seat's selection, held by Yuna, which writes it into each reader's
  pipe at the reader's pace (`MAX_CLIPBOARD_WRITES`, `CLIPBOARD_TIMEOUT`). `clear` empties the
  selection, whoever holds it. A read that the X11 bridge refuses fails the call.

#### Drag and drop

A drag starts from a button an agent's pointer holds: it is accepted only with the serial of the
pointer's grab, from the client that was sent the press. The grab is Smithay's, behind a thin
adapter in `input.rs`; what the drag offers, and what its target answers, is Yuna's
(`selection/drag.rs`). It offers its source to the surfaces of its seat that the pointer crosses,
and drops where the button is released. A drag from another seat's client is refused. The
owner's seat has no pointer headless, so its clients start no drag. The drag's icon is not drawn
([debt](debt.md)). `input.rs` gives the rules.

Between X11 and Wayland, drags go both ways in XDND
([ADR-0102](adr/0102-drag-and-drop-between-x11-and-wayland-a-drag-session-beside-smithays-grabs.md)).
Three parts share the work, so that each rule is tested alone:

- [`xwayland/drag_session.rs`](../crates/yuna/src/xwayland/drag_session.rs), each seat's *drag
  session*, decides. It is plain Rust, with no Smithay, Wayland or X11 type, and tells each
  drag's flow.
- [`xwayland/drags.rs`](../crates/yuna/src/xwayland/drags.rs) carries out its decisions, with
  the drag's data (`selection/drag.rs`) and the manager's commands.
- [`xwayland/xdnd.rs`](../crates/yuna/src/xwayland/xdnd.rs), on the manager's thread, speaks
  XDND. It answers each X11 peer at once from what Yuna last told it. An X11 source finds a
  Wayland target through a proxy window over the root, shown while the drag is over a Wayland
  window or over nothing. After the release, the proxy stays until the source drops or leaves,
  the drag ends, or the pointer comes over an X11 window. Yuna never waits for the manager, so
  two races are left ([debt](debt.md#xwayland)).

A drag's data moves through the clipboard's transfers, in their count and bounds. A seat holds
two drags at most, the one in the hand and one ending. The clock's drags deadline is armed only
while an X11 program's drag, released, waits for its source's drop or leave.

### XWayland

X11 programs run on Xwayland, an X server that is a Wayland client of Yuna's: one for each seat,
started by the seat's first X11 connection, ended when idle, behind a cookie of its own
([ADR-0066](adr/0066-yunas-own-x11-window-manager-on-x11rb.md),
[ADR-0067](adr/0067-one-xwayland-per-seat-on-demand-behind-a-cookie.md)). It is on in
`yuna --headless` and `yuna mcp`, and off in tests unless one asks (`Config::xwayland`).
[`xwayland/mod.rs`](../crates/yuna/src/xwayland/mod.rs) gives the whole; `display.rs` the
display's files; `server.rs` the process, started as each of Yuna's own processes is
(`yuna_process::spawn_own_process`), whose environment holds only the variables Yuna keeps for
it; `manager/` the X11 window manager.

- **A seat's display** comes with its Wayland socket: a number, an abstract and a file socket, a
  lock in `/tmp`, and a cookie in an Xauthority file in a folder of the seat's own. At rest it
  holds the two sockets and nothing else: no process, no timer.
- **Watching, serving, paused**, all on Yuna's loop, none waiting. The first connection starts
  Xwayland, rootless; its Wayland connection is a client of the seat, at XWayland's scale. Once
  Xwayland is ready, the manager's thread connects and takes charge, and Xwayland accepts the
  waiting program. Xwayland ends itself `IDLE_SECONDS` after its last X11 client leaves. Starts
  that fail in a row pause the display, longer each time.
- **The manager's thread** waits on X11, so that Yuna's loop never does. It posts what X11 windows
  do through a bounded channel; Yuna handles those events in a slice of each round, so that a
  burst of thousands of windows never holds another window's frames long
  ([measured](measurements.md#m18--a-flood-of-x11-windows-and-menus-2026-11-15)). Yuna's commands
  go back at the round's end, through what Yuna owes the manager, bounded
  (`manager/owed.rs`). A watchdog is armed only while a manager owes commands from an earlier
  round.
- **On llvmpipe**, Xwayland draws in shared memory and has no GLX, so that it touches no GPU.
- **How it fails.** Xwayland may crash or be killed. Yuna ends it, with SIGKILL through its
  pidfd, when its start fails, when its manager fails, panics or stalls, when what Yuna owes the
  manager passes its bound, and when it outlives its manager's connection by `MANAGER_GRACE`. Its
  seat's X11 programs end with it, and the display is watched again. Its pidfd reaps it; in
  `yuna mcp`, whose reaping of every child may take it first, `Compositor::child_reaped` hands its
  status over. When the compositor drops, it lets its X11 managers go, ends its Xwaylands,
  reaps each within `REAP_BOUND` (1 s), joins the managers within their bound, and removes the
  displays' files; past a bound it leaves a process or a thread with a warning
  ([`tasks.rs`](../crates/yuna/src/tasks.rs)).

### An X11 window's life

An X11 window joins the same record, `Toplevel`, and the same layout as an `xdg_toplevel`
([`xwayland/windows.rs`](../crates/yuna/src/xwayland/windows.rs), which gives its life step by
step). The manager posts what it learns (`ManagerEvent`, in `manager/messages.rs`), and does
itself what ICCCM and EWMH settle alone; Yuna decides, and its `Command`s go back at the round's
end.

- The manager never reparents: Yuna draws no title bars ([ADR-0024](adr/0024-no-title-bars.md)).
  Java's AWT then needs `_JAVA_AWT_WM_NONREPARENTING=1` ([debt](debt.md#xwayland)).
- What one X11 client may ask is bounded per client, never per Xwayland alone: the windows it
  opens, the properties it is read for, the menus it shows
  ([ADR-0131](adr/0131-bounds-on-what-a-client-or-an-agent-may-ask.md)). A malformed property is
  taken as unset (`properties.rs`).
- It takes no event another X11 client sent with `SendEvent` but client messages and selection
  answers, so that a made-up event of another program's window changes nothing; its connection's
  stream keeps a made-up `KeymapNotify` from making x11rb lose its place (`manager/stream.rs`).
  Only Xwayland's own `WL_SURFACE_SERIAL` pairs a window with its surface.
- Its sync requests and pings share one clock deadline, armed only while one waits.
- A client minimises its window with `WM_CHANGE_STATE` and `IconicState`, or by adding
  `_NET_WM_STATE_HIDDEN`; Yuna sets `WM_STATE` to `IconicState` and `_NET_WM_STATE_HIDDEN` then,
  and back to `NormalState` when activation or `FocusWindow` brings it back
  ([ADR-0168](adr/0168-yuna-minimises-a-window-out-of-the-layout-silent-back-in-its-place.md)).
  The window stays mapped in X11, so ICCCM's way back, its client mapping it again, does not
  reach Yuna ([debt](debt.md#xwayland)).

**Menus.** An override-redirect window, a menu, a tooltip or a drag's icon, is placed and mapped
by its client alone. It is shown once mapped and paired with a buffer, drawn just above the window
of the layout its rules give it, sliding with it as a popup does, or alone at its X11 position;
it is never in the layout and never focused by Yuna, since X11 menus grab the input within
Xwayland ([`xwayland/menus.rs`](../crates/yuna/src/xwayland/menus.rs) gives the rules and the
bounds).

### The boundary

Yuna's own protocol modules keep their state of each surface in records of their own, never in
Smithay's surface data ([`waits.rs`](../crates/yuna/src/waits.rs),
[ADR-0159](adr/0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md),
[ADR-0211](adr/0211-a-commit-waits-in-its-queue-until-its-buffer-is-drawn.md)).

- A module writes a surface's state pending at its requests, as `yuna-surfaces`' `Buffered`, with
  the number of the surface's next commit. Smithay counts the commits as it takes its own state: at
  the surface's, or at its parent's for a synchronised subsurface.
- When Smithay applies a commit, at once or once its buffer is drawn, `state.rs` tells each module
  its number, and the module's state of that commit becomes current.
- What an apply changed comes back to the core as a notice: the X11 shell returns a serial
  applied for the first time, and the core pairs the surface with its window there, before the
  commit is handled as the window's.
- A module's handlers still receive the whole shared `State`, as wayland-server gives it: that a
  module changes the core only by what it returns is kept by review until M2.19.
- When the surface is destroyed, each module drops its record.
- On it: colour management and the X11 shell. Xdg-shell, viewporter and fractional scale are
  still Smithay's, until M2.13 and M2.15.

### Colours

[`colour/`](../crates/yuna/src/colour/mod.rs) serves `color-management-v1` on wayland-server,
Yuna's own handler rather than Smithay's
([ADR-0112](adr/0112-smithay-pinned-patched-in-a-public-fork-left-at-stage-2.md),
[ADR-0047](adr/0047-color-management-v1-kwins-list.md),
[ADR-0128](adr/0128-hdr-virtual-outputs-and-when-colour-is-chosen.md)); the descriptions
themselves, with no Wayland object, are `yuna-colour`'s
([`description.rs`](../crates/yuna-colour/src/description.rs)). Each output announces
one description: the owner's monitor's PQ volume when it is HDR, gamma 2.2 and sRGB otherwise. A
surface's preferred description is its window's workspace's output's. Each surface's own
description is double-buffered in the module's own record of the surface, current once Smithay
applies the surface's state ([The boundary](#the-boundary)), for tests and agents to read
(`Compositor::window_colours`, MCP's `windows` with `colour`). Nothing is drawn differently: the
colour pipeline's shape comes with Stage 2a's renderer, HDR's conversion at Stage 5. The answers about a description are sent after the clients'
dispatch, never inside it, since wayland-backend panics when a request's new object is destroyed
before the request returns.

### Captures

A capture copies an output's *newest frame*
([ADR-0121](adr/0121-captures-what-is-seen-at-the-logical-size.md)): the frame its armed refresh
draws, if one is armed, else the frame its buffer holds. Nothing is drawn for a capture.
[`capture.rs`](../crates/yuna/src/capture.rs) holds the rules; `SessionRenderer::read_pixels` is the only
place pixels are read back, on the state thread ([debt](debt.md#captures)).

- **An agent's capture**, MCP's `capture`: the pixels of the whole output, a region in logical
  units, or the rectangle a window was drawn at, are read on the state thread when their frame is
  drawn. Its *capture mapping* says where the image lies in the output's logical units. The server
  encodes the PNG on its encoder threads, `MAX_ENCODERS` (4) or the cores less one at most
  ([`mcp/captures.rs`](../crates/yuna/src/mcp/captures.rs)), and answers once the clock has
  reached the frame's boundary.
- **A client's capture**, through `ext-image-copy-capture-v1`
  ([`screencopy.rs`](../crates/yuna/src/screencopy.rs)) or `wlr-screencopy-unstable-v1`
  ([`wlr_screencopy.rs`](../crates/yuna/src/wlr_screencopy.rs)). Every client outside a
  sandbox sees the globals, and captures only its own seat's outputs. A frame is copied at a refresh, once for all the
  frames waiting, so that a client asking again and again costs one copy a refresh at most. A
  later frame waits for a refresh that draws something, so that a recorder costs nothing at rest.
  Each client, and all of them together, keep a bounded number of captures waiting
  (`MAX_CAPTURE_SESSIONS_PER_CLIENT`, `MAX_CAPTURE_SESSIONS`).
- **How it fails.** A frame that could not be drawn or read fails its captures, which the client
  may ask again; a removed output stops them.

### The rest auditor

At rest, nothing runs, polls or draws. The rest auditor ([`rest.rs`](../crates/yuna/src/rest.rs),
[ADR-0096](adr/0096-a-rest-auditor-naming-what-wakes-yuna-or-makes-it-draw.md)) names what broke
that rest: each wake of the loop, by source, seat and client, and each frame drawn, by cause.

- Every event source is inserted through `rest::insert_source`, with what it is. Clippy refuses
  calloop's own insertion anywhere else (`clippy.toml`).
- It counts, and makes no text unless asked: by MCP's `rest` (`Compositor::rest_counts`), or by
  `--rest-audit`'s line for each second that woke Yuna, whose own timer it never counts.
- A [`Waker`](../crates/yuna/src/compositor.rs)'s wakes are named by the task that holds it,
  each task's handles sharing a source of their own. The X11 manager's wakes are named, beside
  their seat, by the X11 client whose window an event is of, its process as XRes told it, while
  it has a window.
- Its memory is bounded by the clients connected, the X11 clients with a window and the seats
  that exist.

## The MCP server

`yuna mcp` speaks JSON-RPC with one MCP client on its standard input and output, one message per
line, nothing else there ([ADR-0120](adr/0120-the-mcp-server-a-private-yuna-on-stdio.md)). It is
several processes
([ADR-0222](adr/0222-yuna-mcp-a-small-front-that-starts-a-yuna-for-each-seat.md),
[ADR-0227](adr/0227-the-front-as-built-its-bounds-its-children-and-the-programs-logs.md)):

```text
the agent's client ── lines ── the front ──┬── lines ── seat 2's Yuna ── its programs
                                           └── lines ── seat 3's Yuna ── its programs
```

- **The front** ([`mcp/front/`](../crates/yuna/src/mcp/front/mod.rs)) is what the client starts: one
  thread and one `poll`, no compositor, no Mesa. It answers `initialize`, `ping` and `tools/list`
  itself, starts a Yuna at each `seat create`, 16 at most, and passes each other call to its seat's
  Yuna, under a number of its own, with its parameters. `model.rs` decides all of it without a
  process, and a property test holds it to one reply for each request, or none once cancelled;
  `yuna.rs` is a Yuna's process and its socket.
- **A seat's Yuna** is the same program, run as `yuna mcp --seat-server=HANDLE`, an option of
  Yuna's own that `--help` leaves out: the compositor and the server the rest of this section
  tells. Its input is a socket the front holds. Its ids start a million after the seat's before,
  so that an id given with the wrong seat is refused.
- **What a failure costs.** A Yuna killed, crashed or panicked fails its own calls, with the cause
  (a panic's message comes on a pipe of its own); its handle stays dead, and the others go on. A
  Yuna stopped or stuck has its calls answered for it after `ANSWER_BOUND`, and `seat close` kills
  it after `CLOSE_BOUND`. A front that stops closes each Yuna's input and waits for its end, then
  kills those left after 10 s; one that is killed takes every Yuna with it, by their parent-death
  signal.
- **The bounds** of the front, and what they come to for 16 seats, are in its module's
  documentation; those below are each Yuna's.

[`mcp/mod.rs`](../crates/yuna/src/mcp/mod.rs) gives the server's parts, one module for each group
of tools; `protocol.rs` the two revisions `yuna mcp` serves; `tools/` the tools' schemas, which
`tests/contracts/tools-list.json` holds as a contract
([ADR-0079](adr/0079-yunas-contracts-in-0-x-changes-announced-never-silent.md)). In a seat's Yuna:

- **On the loop.** Everything runs on the state thread. The front's socket, the programs' output
  and exits, SIGCHLD, the waiting calls' timers, the clipboard reads, the accessibility buses and
  the encoders' results are sources that only note what came. After each round,
  `Server::dispatch` reaps the children that ended, reads and answers the requests, records the
  seats' events and writes the replies.
- **Seats.** Everything an agent does is on a seat of its own, which `seat create` makes with its
  outputs, its Wayland socket and its X display
  ([ADR-0117](adr/0117-an-agents-seat-through-mcp-tools-input-keyboard-text-and-closing.md)).
  Every tool names it, `clock` and `rest` unless one seat alone is live; another seat's output,
  window or program is unknown there. Each seat's Yuna has its own clock, which moves alone when
  manual. The owner's seat, in each, has no output, socket or `wl_seat`.
- **The tools**: `seat`, `outputs`, `workspaces`, `spawn`, `windows`, `events`, `frames`,
  `accessibility`, `capture`, `pointer`, `keyboard`, `clipboard`, `clock` and `rest`. Each one's
  arguments are its schema and its results are told in its description (`mcp/tools/schemas.rs`); the
  arguments are read in `mcp/tools/arguments.rs`, and the results made in `mcp/tools/results.rs` and
  the tool's own module.
- **Calls that wait**, `windows`, `events`, `rest`, `clipboard get`, `accessibility` and a
  `spawn` waiting for its seat's buses, are answered from a later round or when their time is up,
  on real time, `MAX_WAIT` at most. `MAX_WAITING_CALLS` wait at once. Each reserves, at its
  start, its answer's worst size in bytes, kept in its own record; a call whose reservation would
  take what the calls waiting and the answers held reserve past `MAX_PROMISED` (32 MiB) is
  refused, a seat's closing never
  ([`mcp/tools/reservations.rs`](../crates/yuna/src/mcp/tools/reservations.rs),
  [ADR-0179](adr/0179-replies-bounded-in-bytes-reserved-at-a-calls-start.md)).
  `notifications/cancelled` drops one, and a seat's closing fails those on it
  ([`mcp/waits.rs`](../crates/yuna/src/mcp/waits.rs)). A capture waits for its frame, its encoder
  and its frame's boundary, its 5 MB image reserved; the encoders and one more capture are busy
  at once at most.
- **Programs** ([`mcp/programs/`](../crates/yuna/src/mcp/programs/mod.rs)). Each program `spawn`
  starts gets an environment of its own (`environment.rs`), its seat's *throwaway home*
  (`homes.rs`, [ADR-0105](adr/0105-an-agents-programs-on-a-throwaway-home.md)) and a log of its
  output (`log.rs`). Their folder, `yuna-mcp-<pid>` in `XDG_RUNTIME_DIR`, holds the seats'
  sockets, the logs and the programs' runtime folders; the homes' folder is in `TMPDIR`. Each is
  locked from its `mkdir` until Yuna ends, the folder itself and a lock file in it (`folder.rs`);
  the front sweeps every folder of theirs that no living Yuna holds, at its start and after one of
  its Yunas was killed. The logs keep less each once they fill `LOGS_SHARE`: 45 MiB a seat at worst.
  `MAX_RUNNING` programs' trees run at once, and `MAX_KEPT` programs are remembered.
- **A seat's init** (`inits.rs`,
  [ADR-0174](adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md),
  [ADR-0175](adr/0175-yuna-process-and-its-second-executable-yuna-init.md)). A seat's first
  `spawn` starts its init, `yuna-init`, found beside Yuna's executable, through
  `yuna_process::Seat`, from the state thread: in new user, PID and mount namespaces, or as a
  tree of the machine's processes where the kernel refuses them, the program's `containment`.
  The init starts each program under a *guardian* of its own, a subreaper: the program's
  processes are exactly the guardian's tree, a double fork with `setsid` included. The init dies
  with Yuna however Yuna ends, its parent-death signal following the state thread, and the seat
  with it. Its report socket and its first process's pidfd are sources of the loop (`seat_init`);
  the round's end reads them without waiting (`Programs::service`): a program's own end, which
  `program_exited` tells, and its tree's, which frees its place among the `MAX_RUNNING`. `stop`,
  `freeze`, `thaw` and `slow` signal the whole tree through the guardian (`pace.rs`): the first
  three wait for its answer; a slowed program's stops and continues are sent at the round's end
  without one, so that each wakes Yuna once, by its timer. An init that ends by itself is
  forgotten, its programs told ended; the seat's next `spawn` starts another. A client's program
  is the one whose tree its process is in, a namespace nested in the seat's included, as the
  init tells it in the round that accepted the client. Yuna, subreaper, adopts what Xwayland and
  the buses' daemons leave (`processes.rs`).
- **Yuna's own processes**, Xwayland and the seats' dbus-daemons, start outside the seats' inits
  through `yuna_process::spawn_own_process`, from the state thread, as the inits do: in a session
  of their own, with SIGKILL as their parent-death signal, so that they end with Yuna however
  Yuna ends, and with none of Yuna's ambient capabilities
  ([ADR-0174](adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md)).
- **Events** ([`mcp/events.rs`](../crates/yuna/src/mcp/events.rs),
  [ADR-0153](adr/0153-one-event-stream-marks-at-the-change-mcps-log-per-seat-the-bound.md)). Each
  agent seat keeps a log of its last `MAX_EVENTS` events, numbered per seat, so that `missed` is
  exact: the log type the IPC socket's subscribers read too
  ([`ipc/log.rs`](../crates/yuna/src/ipc/log.rs)), each event written to JSON once, when first
  read, which `events` gives as it is. At each round's end, and at each `events` call, the server records the
  events the compositor built from its marks ([The compositor's events](#the-compositors-events)),
  an output added or changed with its description, a client that left with the program kept for
  it, and the programs reaped. The cursor is the agent's: the server keeps no state of a call.
- **Frames** ([`mcp/frames.rs`](../crates/yuna/src/mcp/frames.rs)). `frames` reads an output's
  frames after the agent's cursor from its seat's record ([A frame](#a-frame)), with the inputs
  and commits they cover, `MAX_FRAMES_PER_REPLY` frames and `MAX_RECORDS_PER_REPLY` records each
  at most. `pointer` and `keyboard` number each call, and the inputs it sends name it. It never
  waits.
- **Closing a seat** (`seat close`, [`mcp/seats.rs`](../crates/yuna/src/mcp/seats.rs)). The
  compositor removes the seat at once ([Seats and input](#seats-and-input)) and the calls waiting
  on it fail. Then every process of the seat's init gets SIGTERM and SIGCONT through it (in
  namespace mode `kill(-1)` from the namespace's pid 1), and the seat's two bus daemons
  through their pidfds; `END_GRACE` later, the init is killed, which in namespace mode ends the
  whole namespace, and the daemons too. The call is answered once the programs' trees, the
  processes left under no program, and the daemons have ended, `KILL_WAIT` after SIGKILL at most,
  with the processes it found, as Yuna sees them; the seat's home goes. A process belongs to a seat by its init alone: `YUNA_SEAT`
  is given to each program and never read back.
- **Bounds.** A line over `MAX_LINE` ends the connection, in the framing the IPC socket shares
  (`ipc/lines.rs`). A reply's line takes `MAX_REPLY` (7 MiB) at most, and a reply that lists
  records stops at 1 MiB of text and says where to read on
  ([`mcp/tools/bounds.rs`](../crates/yuna/src/mcp/tools/bounds.rs)). While `MAX_QUEUED_OUTPUT` of
  replies wait, no further request is read, and a waiting call's answer is held, as its line,
  until the client reads. `windows` gives pages of
  `mcp::MAX_WINDOWS_PER_PAGE` (128) windows when asked, by window id; the socket's pages hold
  `ipc::MAX_WINDOWS_PER_PAGE` (1,024). What an agent may ask is bounded
  ([ADR-0131](adr/0131-bounds-on-what-a-client-or-an-agent-may-ask.md),
  [ADR-0183](adr/0183-the-ipcs-reads-and-commands-minimise-a-floating-size-outputs.md)).
- **Stopping.** When its input closes, or at SIGTERM or SIGINT, a seat's Yuna ends every process under it
  while it still serves their clients: each seat's programs through their init, SIGTERM then the
  init's end `END_GRACE` later; Xwayland, the buses' daemons and what they started through
  pidfds checked against `/proc`, read again from the whole of `/proc` before it decides that
  none is left. It then removes its folder and the seats' homes. A Yuna killed by SIGKILL, or by
  its process group, takes its seats' inits with it, and their programs, its Xwayland and its
  buses' daemons; the folders it left are removed by the front, or the next one that finds them, once
  their locks are free.
- **How it fails.** A panic of the server's thread, the state thread, is fatal
  ([The program](#the-program)).

### Accessibility

Each agent's seat may have two buses of its own, each a `dbus-daemon`: the accessibility bus, on
which Yuna is the AT-SPI registry and the one reader, and a session bus given only to the programs
started with accessibility, on which Yuna owns `org.a11y.Bus` and says that accessibility is on
([ADR-0190](adr/0190-accessibility-a-session-bus-beside-each-seats-chromium-woken-nothing-awake-at-rest.md)).
An agent reads the trees of the programs it started with `accessibility: true` through the
`accessibility` tool. [`mcp/accessibility/mod.rs`](../crates/yuna/src/mcp/accessibility/mod.rs)
gives the call and its bounds; `bus.rs` the buses' start; `registry.rs` the registry's answers;
`session.rs` the session bus's; `reader.rs` a walk, bounded in what it keeps of each reply;
`placement.rs` where a node is in its window; `flights.rs` the walks' calls waiting, and what a
program that does not answer owes;
[`dbus/`](../crates/yuna/src/dbus/mod.rs) Yuna's own D-Bus client.

- The seat's first `spawn` with `accessibility: true` starts both daemons, never before, once both
  sockets' paths are checked; a bus a failed start began is ended. Yuna owns
  `org.a11y.atspi.Registry` on one and `org.a11y.Bus` on the other; then the program starts with
  both addresses, `AT_SPI_BUS_ADDRESS` and `DBUS_SESSION_BUS_ADDRESS`.
- A call walks the trees of the applications on its seat's accessibility bus, its calls
  pipelined. Each application has a deadline (`APP_DEADLINE`), so that one that does not answer
  never holds the others. Each application's root is asked its attributes once, when it embeds,
  which turns Chromium's web content on
  ([ADR-0196](adr/0196-accessibility-chromium-woken-once-at-its-embedding.md)). A call that waits
  ends on a node placed, or one no later walk places
  ([ADR-0197](adr/0197-accessibilitys-waits-a-node-placed-or-never-placeable.md)).
- A node's rectangle is in the units `pointer` takes: where the compositor draws its window, plus
  where its toolkit puts it, in units and from an origin `placement.rs` finds by comparing its
  window node's extents with the window's frame the compositor gives (`Compositor::window_frames`:
  its geometry in its surface, its surface's size, its client's scale), and a web document's with
  its parent's. A node it cannot place right has none, and the reason
  ([ADR-0195](adr/0195-accessibilitys-rectangles-units-found-from-the-window-node-none-without-its-extents.md)).
- Neither bus has a reply timeout. A walk's calls still waiting when it ends become stuck calls
  of their application; one application has 32 calls waiting at most, every walk's and its stuck
  ones together. An application with a stuck call past its deadline, and nothing heard from it
  since, is not answering: a walk asks it nothing and says so. A reply is taken only from the
  connection its call went to, or from the bus.
- Yuna's D-Bus client refuses bad input from the bus with an error, never a panic, and refuses to
  send a message the bus would disconnect it for, such as a name a program gave that breaks the
  specification's rules.
- Each bus is watched on its own. An accessibility bus whose daemon ends is forgotten, its socket
  removed, and started again on demand while the session bus stays, so that GLib's programs,
  which end with their session bus, run on. A session bus that ends takes them with it. Both
  daemons are their seat's processes, ended with the seat.
- At rest, nothing runs in Yuna or either daemon
  ([measured](measurements.md#m218c--the-buses-at-rest-2026-12-14)).

## The IPC socket

`yuna --headless` serves programs on a socket of its seat, `yuna-N` beside its `wayland-N` in
`XDG_RUNTIME_DIR` ([ADR-0184](adr/0184-the-ipcs-socket-one-per-seat-the-users-alone-its-bounds-mcps.md));
`yuna msg` is its client. [`ipc/mod.rs`](../crates/yuna/src/ipc/mod.rs) gives its parts.

- **The wire** (`ipc/shapes.rs`,
  [ADR-0180](adr/0180-the-ipcs-wire-json-lines-its-shapes-written-once-in-yuna-shared-with-mcp.md)).
  JSON lines: a request is one object with a snake-case `kind`, its unknown fields refused; a
  reply is `ok`, `refused` with the refusal's reason, its data and `Refusal`'s sentence, or
  `error` for a request that cannot be read. One function maps each kind to a read or to a
  `yuna_ipc::Command`; MCP gives windows, outputs and workspaces with the same functions. The
  contract, `tests/contracts/socket.json`, is checked both ways, its revision with it
  ([ADR-0181](adr/0181-the-ipcs-contract-in-0-x-examples-checked-both-ways-a-protocol-revision.md)).
- **On the loop** (`ipc/server.rs`). The socket and each connection are sources, inserted
  through the rest auditor as `ipc_socket`, that only note what came. After each round,
  `Compositor::run_until` calls `Server::serve`, which accepts, reads, answers through the
  `Compositor`'s interface, `command` and its reads, as MCP's server does, and writes. A request
  is answered in the round that reads it, and a command's changes reach the clients at that
  round's end. A connection's read source is in the loop while its requests are read, its write
  source while a reply waits: at rest, nothing wakes.
- **Who may connect.** The file is the user's alone, mode 0600; a peer of another user, by its
  credentials (`SO_PEERCRED`, `yuna_process::peer_credentials`), is closed at once; its pid is
  logged at debug, none for a program outside Yuna's PID namespace, which is served all the same.
  Each connection is a caller of the socket's seat: on an agent's seat it reaches that seat alone.
- **Bounds**, MCP's framing (`ipc/lines.rs`): a line is `MAX_LINE`, 1 MiB, at most, past which
  it is told why and closed; a line the input ends inside is told `malformed` after the lines
  before it, then closed; a connection holds one reply beyond what its socket takes, and no
  request of it is read meanwhile; `MAX_CONNECTIONS`, 64, are served at once, one more told why
  and closed; a page of `windows` lists `MAX_WINDOWS_PER_PAGE`, 1,024, at most.
- **Its file** is made once the Wayland socket is bound: the Yuna that holds `wayland-N.lock`
  removes a socket a killed Yuna left at `yuna-N`, and leaves any other file there, refusing to
  start. It is removed when Yuna stops, and left by a panic, for the next Yuna.
- **Subscriptions**
  ([ADR-0182](adr/0182-the-ipcs-events-the-seats-log-read-by-a-cursor-the-state-first.md)). A
  connection that sends `subscribe`, with the kinds it wants or none, becomes one-way: nothing more
  of it is read or answered. The first subscriber has the compositor watch its events; the build
  that then tells every window, output and workspace is dropped, no subscriber having a cursor
  before it. Each round's end, `Server::serve` logs the round's events in its seat's log
  ([`ipc/log.rs`](../crates/yuna/src/ipc/log.rs), the log type MCP's `events` reads too, 1,024
  events numbered per seat), each written to JSON once, when first read, an output added or
  changed described as it is then, and sends each subscriber, one message at a time as its socket drains:
  1. `state`, once no arrangement is pending, right after a round's events were logged: the
     outputs, the workspaces, the focus, the first page of windows and its `next`, and `seq`, the
     log's position;
  2. the further pages of windows, one a round at most, each read as it is sent, once no
     arrangement is pending;
  3. `synced`;
  4. the events after `seq` of the kinds it asked, each the JSON the log wrote, serialised as a
     line when it is queued, but those of a window a later page listed that were logged before
     that page was read: a window of the state is never told opened.

  The state and its pages wait for the arrangement pending because a window's description then
  mixes its workspace as the layout holds it already with its output and place as last arranged,
  and no event tells a place meanwhile: a window moved and moved back before the arrangement,
  all else as it was, is told nothing, and a page read in between would keep where it went
  (`a_page_waits_for_the_arrangement_pending`).

  A subscriber whose cursor the log dropped is sent `missed` with the exact count once its socket
  drains, then the state again. It is never closed for being slow: while it does not read,
  nothing is built for it, and it holds one message beyond its socket's buffer at most. Its read
  source stays to see its peer hang up, until the peer sends more or ends its input; a peer gone
  then is found when a write fails. When the last subscriber leaves, the server ends its watch,
  and nothing is marked or built, and empties its log, its numbering kept: no cursor reads it any
  more, a new subscriber's starting at its state. The stream folds into the reads, the whole of
  `workspaces` included but for the order of its lists, which no event tells: the oracle on the
  wire, `tests/headless/socket/subscription.rs`, checks every read after each step, written and
  random.
- **`yuna msg`** ([`msg.rs`](../crates/yuna/src/msg.rs)) finds the socket by `YUNA_SOCKET`,
  else beside `WAYLAND_DISPLAY`'s `wayland-N`, and guesses none. It asks on one connection, pages
  `windows` by each page's `next`, and when Yuna does not know a request, or its reply cannot be
  read, asks `version` and says whose protocol is the older. `subscribe` prints a subscription's
  messages, a line each; `wait-window` subscribes to the windows' events and answers once a
  window of an application id or a process is in the state, its pages or opens, within its
  timeout when given, which bounds the whole wait, each read given what is left of it.
- **Not offered**: a socket for `yuna mcp`'s seats
  ([ADR-0222](adr/0222-yuna-mcp-a-small-front-that-starts-a-yuna-for-each-seat.md)).

## The program

[`main.rs`](../crates/yuna/src/main.rs) reads the command line, whose contract is `yuna --help`
(`tests/contracts/help.txt`), and runs one of two modes, or `yuna msg`, the
[IPC socket](#the-ipc-socket)'s client:

- `yuna --headless` starts the compositor on real time, with its outputs, a socket in
  `XDG_RUNTIME_DIR` and its IPC socket beside it. It prints `WAYLAND_DISPLAY`, then `DISPLAY` and
  `XAUTHORITY` when Xwayland is found, then `YUNA_SOCKET`, in one write, and runs until SIGTERM or
  SIGINT. With `--agent-seat`, an agent's seat takes the
  outputs and the socket: what the owner's other projects drive
  ([ADR-0138](adr/0138-agents-seats-one-seat-per-yuna-from-stage-2s-core.md)); with
  `--floating` too, that seat opens its xdg-shell windows floating, at their clients' sizes
  ([ADR-0169](adr/0169-floating-an-agents-seat-whose-windows-float-at-their-own-size.md)).
- `yuna mcp` serves MCP until its input closes, or SIGTERM or SIGINT comes, and starts the same
  compositor, without an output or a socket at first, for each seat, in a process of its own
  ([The MCP server](#the-mcp-server)).

Both turn XWayland on, and animations off unless asked. Both raise their limit of open files at
start, and give the programs they start the limit they started with. A usage error prints why
and the help, and exits with 2. The signal handlers write to a pipe the loop watches
(`yuna_process::wake_on`), so that the loop returns and the sockets are removed. In a seat's Yuna,
SIGCHLD wakes the loop only when a child ends, never when one is stopped or continued.

**The fatal path** ([`fatal.rs`](../crates/yuna/src/fatal.rs),
[ADR-0080](adr/0080-what-survives-a-failure-and-yunas-own-panics.md)). The panic hook, installed
first, keeps the standard library's message. On the state thread, a seat's Yuna of `yuna mcp` first
tells the front why; it removes the X displays' files in `/tmp`; a seat's Yuna ends every process
under it, and removes its home and its folder; and Yuna exits with status 101 through `_exit`, so
that no destructor runs on a state left half changed. `yuna --headless` leaves its Wayland socket
and its lock, which the next server takes as stale, its IPC socket, which the next one removes, and
its Xauthority folder beside them ([debt](debt.md#the-headless-compositor)). A panic on another
thread unwinds that thread alone. Nothing starts Yuna again yet.

**The log** goes to standard error, at `YUNA_LOG`'s level; `main.rs` lists the `debug` lines
tests and measures read.

## Tests

`cargo test --workspace` runs every test but the ignored ones, as `scripts/check.sh` does;
[CONTRIBUTING](../CONTRIBUTING.md) says how to run a part. Each test's name says what it checks,
and each test file's documentation says what the file covers.

- **Unit tests** sit beside their code, in a `tests` module or a `tests.rs` beside the module.
- **The layout model**: `crates/yuna-layout/tests/scenarios/`, one test per behaviour, through a
  harness that checks every invariant after each operation (`harness.rs`); a test that rewrites
  a behaviour of niri or Hyprland names its source
  ([ADR-0110](adr/0110-the-layouts-and-their-behaviours.md)). `tests/properties.rs` runs random
  sequences of operations.
- **Motion**: `crates/yuna-motion/tests/`, against numerical integration and known values,
  scenarios, and random sequences.
- **The queue of commits**: `crates/yuna-surfaces/tests/`: `scenarios.rs`, one test per
  behaviour, the column of three and the late fence among them; `properties.rs`, random
  sequences compared with a plain model of the protocol's text, and checked for safety and for
  liveness, every queue empty once every token is cleared.
- **The scene**: `crates/yuna-scene/tests/`: `scenes/`, one test per requirement of ADR-0133,
  ADR-0188 and ADR-0198 and each bound, and property tests of random batches against a model of
  the tree, of an ordered strip against a plain group, of each frame redrawn inside its damage
  against the frame drawn whole by a reference rasteriser, of a snapshot and a preview against
  the group they draw, and of each buffer's release against a count; `allocations.rs`, its own
  binary, a warm latch and steady batches allocating nothing under a counting allocator.
- **The Vulkan renderer**: `crates/yuna-render/tests/drawing/`, on lavapipe with Vulkan's validation
  layer, any message of which fails the test: `damage.rs`, random changes of random scenes, each
  frame drawn from its damage against the frame drawn whole and against a model in 64-bit floats
  (`common.rs`); `blending.rs`, the ramp of ADR-0213 and what is opaque; `groups.rs`, windows faded
  or rounded as one picture, and the images that takes; `sampling.rs`, each way a
  buffer is read; `steps.rs`; `canvas.rs`, images drawn in turn; `frames.rs`, what is copied,
  refused, counted and given back; `in_place.rs`, dmabufs.
- **The headless compositor**: `crates/yuna/tests/headless/`, one test binary. The compositor
  runs in the test's own thread on the manual clock, beside test clients written with
  `wayland-client`: `client.rs` and `client/`, and the `*_client.rs` files for selections, input,
  captures, colours, X11 and XDND. `main.rs` holds the windows' stories and the helpers
  (`manual_compositor`, `advance_to`, `run_armed_deadlines`, `assert_rests`); one file per subject
  holds the others. Each test is a short story with exact figures, most on the default output,
  3840 × 2160 at 240 Hz and scale 1.5. Each starts from `checked()`, the default configuration with
  the scene fed and checked at every frame
  ([above](#the-scene-fed-and-checked)); WLCS's compositor does too. With
  `YUNA_TEST_RENDERER=vulkan`, Vulkan draws these stories and those of the program instead of GLES,
  the scene then drawn, not checked: `scripts/check.sh` runs both.
- **Robustness**: `misbehaving.rs` and `x11_misbehaving.rs` run hostile clients beside a
  well-behaved *sentinel*. Each story checks that Yuna's state stays sound
  (`Compositor::check_windows`, `Compositor::check_popups_and_keyboard`), that the sentinel is
  still served, and that Yuna rests. `input_bounds.rs` and `x11_bounds.rs` push clients past
  their bounds; `core_costs.rs` counts the work of paths whose cost must follow the work asked.
  `random_requests.rs` runs random
  sequences of requests from up to three clients, in six tests of 80 cases each, with
  animations off and on, and with images drawn late: a count that fitted about 10 s of the check in a debug build at M1.4
  ([measurements](measurements.md#m14-phase-b2--the-protocols-and-the-robustness-tests-2026-11-12)).
  `PROPTEST_CASES=<n>` runs more. A sequence found failing goes into `sequences_found_before`,
  since a seed replays its case only while the generator stays the same.
- **The events' oracle**: `event_stream.rs` folds the events after random steps into a state and
  compares it with what the compositor describes, in two tests of 128 cases, animations off and
  on; `sequences_written_out` holds what its random cases seldom reach
  ([The compositor's events](#the-compositors-events)).
- **The program**, run as a process, in `crates/yuna/tests/`: `command_line.rs`; `contracts.rs`,
  which compares `--help` and `tools/list` with `tests/contracts/` and checks `socket.json` both
  ways; `mcp.rs`, one MCP server with its programs, as each seat's Yuna runs it; `mcp_front.rs`,
  `yuna mcp` whole, its seats' Yunas killed, stopped and stuck; `applications.rs`, real
  applications, with Yuna's rest read from its log and `/proc`
  ([ADR-0122](adr/0122-real-applications-in-ci-and-rest-checked-on-the-program.md)); `consumers.rs`,
  the owner's other projects' drivers ([ADR-0126](adr/0126-yuna-and-the-owners-other-projects.md));
  `opium.rs`, Opium's window, which an agent opens, clicks and checks by capture through `yuna mcp`
  alone. They share `tests/common/`. SlimeEngine's examples and Opium run in ignored tests, which
  weekly jobs run.
- **Documents as tests**: `headless/protocols.rs` checks that the rows `Offered` of
  [`protocols.md`](protocols.md) are the globals each seat's clients are shown.
- **Protocol traces held for parity**
  ([ADR-0139](adr/0139-stage-2-in-three-gated-parts-2as-path-revised.md)):
  `headless/traces.rs` runs eight scripted scenarios, each in a process of its own (the headless
  binary run again on `traces::traced_process`, with `WAYLAND_DEBUG=client`), and records what the
  test clients send and receive. `traces/normalise.rs` reads `wayland-backend`'s printout into
  typed messages by the generated descriptions, then writes, for each client, its objects by
  interface and rank, each with its own messages in order, and only the orders between objects
  the protocol requires. What the server chooses where the protocol gives no order is not held:
  the interleaving of objects, the order of globals, its numbers for serials and globals. Serials
  are named by the event that carried them, registry names by the object bound from them;
  descriptors, keymap sizes and error texts are masked, the renderer's dmabuf formats collapsed,
  sets sorted, the harness's own round trips left out. Times are kept from the first frame
  callback on the manual clock and masked on the real one. Each result is compared with
  `crates/yuna/tests/traces/<scenario>.<manual|real>.trace`; all eight run on the manual clock,
  the window, input and outputs scenarios also against `yuna --headless`, and
  `every_trace_is_the_same_five_times_in_a_row` keeps them deterministic.
- **Captures held for parity**
  ([ADR-0139](adr/0139-stage-2-in-three-gated-parts-2as-path-revised.md)):
  `headless/captures_held.rs` builds fourteen scenes (`captures_held/scenes.rs`) and captures each
  output through `ext-image-copy-capture-v1` into the test client's own `wl_shm` buffer, which Yuna
  fills from its readback; each capture is compared with a PNG in `crates/yuna/tests/captures/`.
  Six pin today's placement at scales 1.25 and 1.5 before the scene draws
  ([ADR-0187](adr/0187-coordinate-spaces-a-windows-corner-snapped-once-the-scale-in-120ths.md)):
  subsurfaces side by side at odd offsets, a Wayland window and an X11 window each with a geometry
  offset.
  Each pixel has a class from its scene's geometry (`captures_held/compare.rs`): *opaque*, one
  buffer pixel to one output pixel, compared exactly; *blended* and *filtered*, within 2 on each
  channel. A failure says how far each class moved, so that a change made on purpose, such as a
  new blending, can be told from a regression. Yuna draws no cursor and no border. An X11 window
  is captured below XWayland's scale (the area filter) and at it (copied); not above it, and not
  its menus. Vulkan is held to the same images but for two, in `tests/captures/vulkan/`: it
  averages every window drawn smaller, GLES X11's alone.

To add a test:

- a layout behaviour: a scenario in `crates/yuna-layout/tests/scenarios/`, always;
- a compositor behaviour: a story in its subject's file in `crates/yuna/tests/headless/`, driving
  the manual clock, its figures exact; a new request goes into its test client;
- a protocol behaviour Stage 2a must keep: a step in a scenario of `headless/traces/manual.rs`
  (and `traces/real.rs`), its trace rewritten and its diff read;
- a change to what Yuna draws: a scene in `headless/captures_held/scenes.rs` and its test in
  `captures_held.rs`;
- a bug: the story that fails first, then the fix;
- what needs Yuna as a process, a real application or another project's driver: a test in the
  program-level files.

## The tools around the code

- `flake.nix`: the development shell, and Yuna's package. The package wraps `bin/yuna` so that Yuna
  draws with the package's own Mesa and finds Xwayland and `dbus-daemon`, for Yuna alone: the
  caller's own `PATH`, `LD_LIBRARY_PATH`, `__EGL_VENDOR_LIBRARY_FILENAMES`, `VK_DRIVER_FILES` and
  `VK_LOADER_LAYERS_DISABLE` are kept in `YUNA_CALLER_*`, which `yuna mcp`'s programs get back
  (`mcp/programs/environment.rs`). Its `bench` shell holds what the rivals' bench runs.
  `rust-toolchain.toml` pins the toolchain
  ([ADR-0125](adr/0125-the-rust-toolchain-an-exact-stable-version-a-nightly-for-fuzzing.md)).
- `scripts/check.sh`: every automated check, which CI runs (`.github/workflows/ci.yml`);
  `docs.yml` runs its document checks alone. `slimeengine.yml` runs SlimeEngine's examples, and
  `opium.yml` Opium's window, each weekly and on a push that changes what its test builds or
  reads (`scripts/test_workflows.py` checks their filters), Opium built from its Nix package at a
  pinned revision, uncached ([ADR-0122](adr/0122-real-applications-in-ci-and-rest-checked-on-the-program.md)).
- [`fuzz/`](../fuzz/Cargo.toml): the fuzz targets, a project of its own outside the workspace, so
  that nothing it brings enters Yuna. Each target calls one function, which the tests run too, on
  the target's seeds. The D-Bus ones are in the module they fuzz (`crates/yuna/src/dbus/fuzzing.rs`).
  The input's reads steps of a pointer, a keyboard, virtual devices and two programs, runs them on a
  whole headless Yuna with the tests' own clients, and checks what each program was told
  (`crates/yuna/tests/headless/input_fuzzing.rs`). `scripts/fuzz.sh` runs them in the `fuzz` shell,
  on a pinned nightly toolchain, and `fuzz.yml` weekly.
- `deny.toml`: the dependency policy. `clippy.toml`: the rule that every event source goes
  through the rest auditor, and the refusal of `thread_local!`. `crates/map.toml`: the crate map.
- The measuring examples, each documented in its file, their figures in
  [`measurements.md`](measurements.md):
  - in `crates/yuna/examples/`: `frame_time.rs`, a frame's cost while `vkcube` draws;
    `agent_time.rs`, an agent's calls and captures; `motion_time.rs`, motion's budget
    ([ADR-0127](adr/0127-motions-budget-no-frame-lost-to-motion.md)); `xwayland_time.rs`, XWayland's
    start and cost; `instances.rs`, N `yuna mcp` with a seat each against one with N seats;
    `layout_time.rs`, a keyboard layout's change; `rest_cost.rs`, the rest auditor's cost;
    `events_look.rs`, the build of the events from their marks. What they share is in
    `examples/common/`, whose [`mod.rs`](../crates/yuna/examples/common/mod.rs) says which file each
    one includes;
  - `crates/yuna-layout/examples/timing.rs` and `crates/yuna-motion/examples/motion_timing.rs`:
    the models' costs at an operation and at a frame; `operations.rs` and
    `motion_operations.rs` beside them, the same operations repeated and timed by nothing, for
    [the parity script](#the-parity-script).
- `crates/yuna-bench`: [the rivals' bench](#the-rivals-bench) and
  [the parity script](#the-parity-script).

## The rivals' bench

`crates/yuna-bench` measures compositors from outside, the same way for each, Yuna among them
([ADR-0075](adr/0075-the-rivals-measured-headless-now-on-a-real-display-at-stage-2s-exit.md)).
Its crate documentation, [`lib.rs`](../crates/yuna-bench/src/lib.rs), names each part; how to
run it is in [CONTRIBUTING](../CONTRIBUTING.md). It depends on nothing of `yuna`.

A *case* is one compositor, one configuration and one scenario. A run of a case:

1. **The sandbox** ([`sandbox.rs`](../crates/yuna-bench/src/sandbox.rs)): a transient systemd
   scope, an environment built from nothing, a private session bus. The compositor moves itself
   into a child group, `core`. The scope is the *stack*, `core` the *core*.
2. **The recipe** ([`recipes.rs`](../crates/yuna-bench/src/recipes.rs), whose table gives each
   compositor's backend, pace, frame count and driver): the compositor's program, environment
   and configuration, *as shipped* or at *equal work*
   ([ADR-0072](adr/0072-budgets-set-against-the-peers-the-same-day.md)).
3. **Ready, then checked**: once the compositor is ready, and again once a scenario's clients are
   up, the case is *refused* if a process breaks the sandbox's rules. The sandbox detects; it
   does not prevent.
4. **The windows** (`scenarios.rs`): exact CPU times from the control groups' `cpu.stat`; each
   thread's time and wake-ups and each DRM client's engine times from readers every 250 ms
   (`sampler.rs`); the machine's state each second (`machine.rs`); memory once ready and after
   the cost window.
   In `game`, a small program beside keeps the GPU awake
   ([`awake.rs`](../crates/yuna-bench/src/awake.rs), [ADR-0209](adr/0209-the-budgets-of-a-frame-and-memory-on-the-new-high-tier-a-game-measured-with-the-gpu-kept-awake.md)).
5. **The frames**: a cost a frame only from an exact count of the window's own frames, by KWin's
   frame log, Umbriel's commits, or mpv in `game`. A count through `ext-image-copy-capture`, in a
   window apart, is a lower bound.
6. **The stop**, as the recipe says, then `cgroup.kill` for what is left.

The run file (`record.rs`) holds every figure with its unit, versioned. The bench writes it again
after each case, through a temporary file and a rename (`cli.rs`): a run cut short keeps every
case it ran.

`yuna-bench report` ([`report.rs`](../crates/yuna-bench/src/report.rs)) ranks only the runs of one
day and one machine state, only where the runs' spreads do not overlap, and never a lower bound;
its documentation gives the rules for each scenario. The rivals on wlroots' headless backend draw
up to 250 frames a second for a 240 Hz mode, so their costs a second rank apart from the others'
(`recipes::Pace`). niri and cosmic-comp have no recipe that runs, and are measured on the owner's
tour alone (`recipes::TOUR_ONLY`). mpv can stay at its first frames on Mutter: the bench then
fails the case rather than measure an empty scene.

## The parity script

`yuna-bench parity run` compares two builds of Yuna, a *base* and a *head*, by the rule of
[ADR-0142](adr/0142-parity-a-pinned-baseline-figures-in-classes-three-verdicts.md). Every step of
Stage 2a must keep their figures
([ADR-0139](adr/0139-stage-2-in-three-gated-parts-2as-path-revised.md)). CI runs it at each push,
the head against the pinned baseline. Its modules are in
[`crates/yuna-bench/src/parity/`](../crates/yuna-bench/src/parity/mod.rs); how to run it is in
[CONTRIBUTING](../CONTRIBUTING.md#the-parity-script). It depends on nothing of `yuna`: it drives
both builds through `yuna mcp`, whose tools are its contract with them.

**The tiers** (`--tier`), ADR-0142's three:

- **CI** (`ci`, the default), at each push: figures the machine's load does not move, callgrind's
  instructions, DHAT's allocations ([ADR-0143](adr/0143-allocations-a-frame-counted-by-dhat.md)),
  memory, wakes, the layout's and motion's operations, and the scene's latch with
  [ADR-0189](adr/0189-the-latch-measured-ordered-groups-counts-at-each-push-timed-on-the-owners-go.md)'s
  two checks. The numbered steps below are its flow.
- **GPU** (`gpu`), an agent's run on the desktop, never CI: each CI scenario natively on `yuna
  mcp --gpu`, which opens the render node alone, and at rest after its measured periods the
  kernel's DRM memory of Yuna's DRM clients, each client once: *GPU memory*, `resident` less
  `shared`, every region summed (*parity*), and `shared` (*recorded*). Judged as the CI tier's
  figures are.
- **Timed** (`timed`), once per milestone, by an agent on the high tier's desktop under
  [ADR-0115](adr/0115-priorities-uwui-first-the-owners-activity-measures-that-check-their-load.md)'s
  rules: timed runs judged over pairs, cold starts, and a soak ([below](#the-timed-tier)).
  `timed,gpu` runs both tiers, and the timed runs on the GPU too.

A run of the CI tier:

1. **The builds** (`build.rs`). Each side is a revision, checked out as a git worktree in the
   work folder, or a folder built as it is. Each builds in its own development shell, `nix
   develop <tree>`, with its own toolchain and Mesa, both recorded, for release with line tables
   and in one codegen unit, so that a change elsewhere in a crate does not move what is inlined
   ([ADR-0148](adr/0148-parity-builds-each-side-in-one-codegen-unit.md)), in a target folder of
   its own, its paths remapped: one tree built twice gives the same binary,
   and two trees of one revision the same code (`.text`), their files differing only by the run
   path the shell's linker wrapper writes. `yuna` is built with rustix's `use-libc-auxv`, so that
   valgrind can run it. Each tree's thresholds file is read with it. The baseline files of the
   head and of the push before are read before any build, from git or the folder, so that a run
   that cannot tell which moves are new fails at once.
2. **The plan** (`mod.rs`): each scenario five ways on each side (natively, and under callgrind
   and DHAT, each `n` and `2n` periods), each case of the counted programs twice (`n` and `2n`
   repeats) under callgrind, the latch's under DHAT too, all in a random order from a recorded
   seed, several at once.
3. **Each run** (`scenario.rs`, `launch.rs`) is a user namespace of its own, with its own PID, mount
   and network namespaces and its own `/tmp`. In it, a launcher starts `yuna mcp --seat-server
   --manual-clock`, one server without the front, alone or under valgrind, and beside it the
   *lockstep client* (`lockstep.rs`). The script speaks MCP to Yuna on its standard input and
   output, and to the client through a socket. Each *period* gives Yuna one refresh of work, always
   in this order: the scenario's MCP calls (pointer motions, a workspace's switch), the client's
   step (its commits, then a round trip), and one advance of the clock by the output's period, which
   draws the frame. Nothing else runs. In its namespaces, Yuna's start and stop see the same
   processes and X displays in every run.
4. **The figures** (`figures.rs`). A valgrind figure a frame is the run of `2n` periods less the
   run of `n`, over `n`: Yuna's start, warm-up and stop cancel. Allocations a frame leave out
   what an advance costs alone, `idle`'s, and LLVM's, whose count at Yuna's start varies from run
   to run with where the heap's blocks land. A DHAT run ends Yuna by a signal it does not handle,
   SIGUSR1, so that it frees nothing first: the heap it still holds then, over the frames, is
   its heap's growth, a leak among it, but for Mesa's table of GL fences, which grows once at some
   runs and not others. Native runs send each message only once Yuna's main
   thread sleeps, and read `rest`'s wakes, the context switches of Yuna's own threads (its main
   thread and those it names `yuna-…`, never Mesa's), and, once Yuna is at rest (`clock now`
   arms no deadline), its wakes over 2 s of real time and its `Pss`. llvmpipe draws on Yuna's
   thread (`LP_NUM_THREADS=0`): under valgrind, threads that wait by spinning count what the
   scheduling gives them. LLVM, compiling llvmpipe's shaders at Yuna's start, still counts
   differently from run to run, its hash sets keyed by address, the heap laid out after Yuna's
   hash maps, which take random keys: tens of thousands of instructions, which the total's floors
   absorb (a filled shader cache does not spare that work). A timer on real time would distort
   every valgrind figure in proportion to the machine's slowness; none runs in a parity run
   today. A counted program's figure is likewise its run of `2n` repeats less its run of `n`,
   over `n`: one operation's instructions; or, for the latch, one repeat of a case's
   instructions, the whole case (its batch written and applied, the latch, the list's return),
   and one latch's allocations, its list's return included and its batch left out. The latch's
   program names two functions. What runs in `latch::uncounted`, each repeat's digest, neither
   tool counts: callgrind toggles its collection off there (`--toggle-collect`), and DHAT's
   blocks whose stack passes through it are left out. What runs in
   `latch::allocations_uncounted`, each repeat's batch, callgrind counts and DHAT leaves out:
   applying a batch may allocate; the latch must not. A build whose stacks do not show either
   function counts that work too, more and never less.
5. **Equal work, then the rule** (`rule.rs`, `thresholds.rs`). A scenario's figures are compared
   only if every run of it, on both sides, drew the same frames for the same causes, took the
   same commits, and gave its client the same frame callbacks, pointer events and configures,
   and made it the same buffers; otherwise they are *void*. Each figure has a class: *parity*,
   worse beyond its threshold; *budget*, against a figure of the ROADMAP or an ADR; *recorded*,
   never judged. The classes and thresholds are data,
   [`crates/yuna-bench/parity-thresholds.toml`](../crates/yuna-bench/parity-thresholds.toml),
   each threshold about three times its spread with a floor, by scenario or case where they
   differ. The head's file judges; a figure whose class the head changes, or whose threshold or
   budget it loosens, against the base's file is void unless a new move of the baseline names
   it. A figure that cannot be measured, its program missing from a tree included, is void; a
   budget figure needs the head's value alone. The exit status is 1 if a figure is worse, else 2
   if one is void, else 0.
6. **The move, and the push before** (`mod.rs`). `--before` names the push before: CI passes a
   push's `github.event.before`, a pull request's base (`HEAD^1`, the first parent of the merge
   commit it checks out) and, for the schedule, the head itself. The moves the head's baseline
   file holds and the push before's lacks are the head's *new* moves; never judged against the
   base's file, which cannot hold the move to itself. By hand, a run against the pinned baseline
   needs `--before`. The head's moves must be the push before's with new ones at the end, and a
   new move may not pin the commit the move before it pinned; otherwise the run fails. At a push
   with a new move, the head is also run against the old baseline, the one the push before
   pinned: every figure worse there, or judged more loosely than the old baseline's file judges
   it, must be named by a new move, else the run is void. A figure the old baseline cannot
   measure, its tree lacking the figure's counted program, is new: a new move that names it, or
   its kind, gives it to the baseline; unnamed, it voids the run too. That check runs at that push alone: a
   move check that fails or is cancelled is never redone by CI, since the next push's push
   before holds the move. It is run again by hand, with `--before` the commit before the move,
   and no push goes on top of a red or cancelled move check. When a figure is worse, the push
   before is run on the scenarios that flagged and compared with the head, to say whether this
   push moved them, unless it is the head's own commit; it never changes the verdict.
7. **The run file and its report** (`record.rs`, `report.rs`): versioned JSON, written again
   after each run through a temporary file and a rename, and its Markdown, appended to the CI
   job's summary.

**The scenarios**, each with its windows and what changes each period: `idle` (nothing: an
advance alone), `partial` (a 64 × 64 square at 1080p), `full` (two whole windows; its runs,
shorter than the half second of drawings Yuna keeps to predict its lead, start after 121 periods
of a square, which fill the drawings Yuna keeps), `motion` (workspaces switched and a window
moved on springs), `scaled` (a square at 4K and scale 1.5), `many` (a square among 30 windows)
and `input` (8 pointer motions). Popups, X11 and captures
are not covered yet. The counted programs, `crates/yuna-layout/examples/operations.rs`,
`crates/yuna-motion/examples/motion_operations.rs` and `crates/yuna-scene/examples/latch.rs`,
print a digest of the work they did; two builds whose digests differ are not compared. The
latch's cases are ADR-0189's seven on its four scenes: 15, 150 and 1,500 windows drawn in a grid,
and 10,000 on one strip with about 15 drawn. Its two checks are budgets, judged on the head's
figures alone whatever the base's: the most a warm latch allocates in any case, none; and, case
by case, the strip's instructions a repeat, the whole case, within twice the 15 windows', so
that the strip's upkeep in its batches counts too. `overlap` is not compared: on the strip it
stacks 1,500 drawn windows, on the scene of 15 its 15.

**The baseline.** [`crates/yuna-bench/parity-baseline.toml`](../crates/yuna-bench/parity-baseline.toml),
the head's, names the commit every push is compared with, and each of its moves: the commit, an
earlier one that holds the change, the figures it moves, why, and the ADR or the owner's go. A
base that lacks a program the head has, an operations program for instance, makes its figures
void, but for its budgets, judged on the head alone.

**The controls.** The base against itself, the *self control*, must pass, in every tier. Each
*canary*, built into the head with the `parity-canary` feature of `yuna`, `yuna-layout` or
`yuna-motion` and turned on by `YUNA_PARITY_CANARY`, injects one cost about twice its figure's
threshold, which must be flagged: for the CI tier `spin` (Yuna's own instructions), `spin-total`
(the total's), `allocate`, `leak`, `memory`, `wake` (at rest), `frame-wake` (a wake and a context
switch a frame, more than twice: one a frame is the least), `round`, `layout`, `motion`; for the
timed tier `spin-draw` (the processor kept busy inside each frame's drawing, which its time
counts) and `start` (a sleep as Yuna starts) ([`canary.rs`](../crates/yuna/src/canary.rs)). No
canary covers the GPU tier's memory, nor the latch's figures, yet. No shipped build has the
feature; `scripts/check.sh` lints it.

### The timed tier

[`timed.rs`](../crates/yuna-bench/src/parity/timed.rs) runs its cases one run at a time, never
beside another of the script's, after reading the machine's load for 3 s:

- **Frames**: `partial` (1080p, a 64 × 64 square a frame), `scaled` (4K at scale 1.5, the same
  square) and `full-4k` (4K at scale 1.5, two windows whole each frame), on the manual clock with
  the lockstep client as in the CI tier, but with llvmpipe on its own threads, the agents' case,
  and Yuna logging each frame at debug. Two figures: *a frame's drawing time*, the median of the
  measured frames' `took_us`, which the log's `frame drawn` lines give; and *CPU time a frame*,
  every thread of Yuna's process, llvmpipe's included, from each thread's `schedstat`. Every
  run reads the shaders of a shader cache the whole parity run shares: LLVM compiles the same
  shaders differently from start to start, and about one run in ten then drew 20 % faster with
  40 % less of the processor. On llvmpipe, `full-4k`'s figures are *recorded*: ADR-0139 judges
  the processor tier on its own budget, which no ROADMAP row or ADR sets yet.
- **Starts** ([`start.rs`](../crates/yuna-bench/src/parity/start.rs)): `start-1080p` (1920 ×
  1080 at 60 Hz) and `start-4k` (the seats' default, 3840 × 2160 at 240 Hz and scale 1.5). `yuna
  mcp` starts alone in the run's namespaces, on the real clock, *cold*: a new home, so an empty
  Mesa shader cache. The launcher writes the wall-clock time it starts Yuna to the log; the
  script writes `seat create` at once, and times its reply as it reads it, and the seat's first
  frame by Yuna's first `frame drawn` line on its output. As the owner chose on 2026-11-21, its
  `TMPDIR` depends on what is judged:
  - the *parity* figures, judged over pairs, take a `TMPDIR` of 40,000 files of no Yuna's, as a
    busy `/tmp` holds, so that a start that reads each entry it sweeps shows (`58f2e75` fixed
    one);
  - the *budget* figures of
    [ADR-0100](adr/0100-the-budgets-of-yuna-mcp-at-their-conditions.md) are judged at that ADR's
    conditions, an empty `TMPDIR`: after the pairs, the head alone starts until it has 20 quiet
    starts, and the longest of exactly those 20 is judged against 100 ms to the reply, and 150 ms
    to the first frame on llvmpipe, 100 on the GPU. A disturbed one is replaced until 20 were
    dropped; fewer than 20 quiet ones make the budgets void.
- **The soak** ([`soak.rs`](../crates/yuna-bench/src/parity/soak.rs)), after the pairs: ten `yuna
  mcp` of each side, a seat and a lockstep client each, held at rest on the real clock for 10
  minutes, both sides at once (an instance's anonymous memory is its own); each side's
  `Pss_Anon`, summed, read every 30 s. Its figure is the head's least-squares slope, with
  Student's one-sided bounds on it, against no growth
  ([ADR-0082](adr/0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md) item
  25): no worse when the upper bound is below the threshold's floor, in KiB a minute; worse when
  the lower bound is above 0 and the slope above the floor; otherwise inconclusive.

**Pairs.** A pair is a run of the base and a run of the head of one case. One warm-up run of each
build comes first, discarded. Then each case's least pairs, every case's mixed in an order drawn
from the run's seed, and each pair's two runs in an order drawn from it too. Each figure is then
judged by the three verdicts of [`rule.rs`](../crates/yuna-bench/src/parity/rule.rs): over the
quiet pairs, the mean of `ln(head / base)` and Student's one-sided 95 % bounds on it; *no worse*
when the upper bound is below `ln(1 + T)`, *worse* when the lower bound is above 0 and the mean
above `ln(1 + T)`, otherwise more pairs, a batch at a time, up to a cap, then *inconclusive*,
which never passes. Frames take 10 pairs at least and 30 at most; starts 20 and 60. `T` is each
figure's `relative` in the thresholds file, twice the widest standard deviation of `ln(head /
base)` the tree against itself gave, so that the self control passes on its least pairs; the
classes are the file's too, `full-4k`'s recorded and the longest starts' budgets.

**Disturbed runs.** The machine is read each second of each run (`machine.rs`). A run is
*disturbed* when the other programs used more than ADR-0115's limits, 2 cores or 10 % of the
GPU's drawing engines, on average or in any second; or when Yuna's own threads (its main thread
and its `yuna-…` ones) waited on the run queue for more than 5 % of the time they ran
(`schedstat`'s second field): a quiet machine keeps it at 2 to 3 % in a frame's run, a fraction
of a percent in a start. A pair with a disturbed run is dropped and replaced, until as many
were dropped as the cap; a figure left with fewer quiet pairs than its least is *void*. The
other programs' share of the GPU is read only where their DRM files can be: in an agent's
sandbox, which hides them, it is unknown. On llvmpipe the run file (`gpu_load_unread`) and the
report's headline then say so for each case it touched; a case on the GPU, which a game there
would slow unseen, is void, unless `--gpu-load-unknown-ok` says by hand that the GPU was free. A
run that fails voids its case's figures. The frames' runs must do equal work, as in the CI tier.

A head from before the GPU and timed tiers, whose thresholds file has no entry for their kinds,
is judged on them by the script's own file's entries, which the report says. A base from before
them may not let the head loosen them unseen either: for each such kind, the head's entry is
checked against the push before's, else the script's own.

## WLCS

WLCS, the Wayland conformance suite of Canonical's Mir, runs its tests against Yuna
([ADR-0149](adr/0149-wlcs-nixpkgs-1-8-1-a-shim-on-the-interface-every-tests-outcome-expected.md)).
Its baseline is part of Stage 2a's parity: what passes on Smithay's core today keeps passing.

**WLCS is built here.** `flake.nix` takes a pinned commit of WLCS's `main`, applies
[`wlcs.patch`](../crates/yuna-wlcs/wlcs.patch), and builds nixpkgs' package from it
([ADR-0229](adr/0229-wlcs-its-main-branch-pinned-its-windows-patched-to-wait-for-their-first-configure.md)).
The shell `.#wlcs` alone holds it, and names the runner by its store path (`YUNA_WLCS_RUNNER`):
`scripts/check.sh` enters it for its `wlcs` step, and one job of CI builds it.

**WLCS loads Yuna.** The runner loads `libyuna_wlcs.so` into its own process. For each test it asks
the module for a compositor, starts it, connects clients through the sockets the module returns,
places windows, moves a pointer and presses keys, then stops it. Its tests run one after another in
that one process.

**One thread per compositor.** [`crates/yuna-wlcs`](../crates/yuna-wlcs/src/lib.rs) answers each
start with a thread, `yuna-wlcs-server`, that owns a `Compositor`:

- on the processor and the real clock;
- one agent's seat, whose windows open floating;
- one 1920×1080 output at (0, 0).

WLCS's hooks run on its test thread. Each sends one request through a channel of one message,
wakes the compositor with its `Waker`, and waits for the answer. The thread lets Yuna settle,
applies the request, lets Yuna settle again, then answers. Settling means no deadline due within
two refresh periods: a frame asked just after another aims at the boundary after next. Yuna gives
keyboard focus and activation at a refresh, and WLCS asserts right after one roundtrip, so an
answer before the refresh would make its tests race.

**The seams it uses.** These are hidden from the documentation:

- `Compositor::waker`;
- `connect_client_keyed` and `window_of_surface`, which find the window of a client's `wl_surface`;
- `set_seat_opens_floating`;
- `place_window`, a move of a floating window that sends no configure;
- `key_code`, a key pressed or released by Linux's code, as a real keyboard names it. The input's
  fuzz target uses it too.

**What it cannot do.** Yuna has no touch. A touch hook prints `yuna-wlcs: unsupported: touch`, and
the test counts as *unsupported*, never passing. So does whatever Yuna refuses by design: a client
past the seat's bound, a placement of a tiled or hidden window, a pointer move off the output, a
press of a button held; WLCS asks none of them today. A fault of the module prints `yuna-wlcs: error:
…` and fails. A panic, or a hook unanswered in 10 s, aborts the process with its message.

**The runner judges.** `yuna-bench wlcs`
([`crates/yuna-bench/src/wlcs/`](../crates/yuna-bench/src/wlcs/mod.rs)) reads each test's lines
from WLCS's output. It judges them against
[`crates/yuna-wlcs/expected.txt`](../crates/yuna-wlcs/expected.txt), one expected outcome per
test.

- `wlcs check --listed`, a step of `scripts/check.sh`, runs the tests expected to pass.
- `wlcs check --full`, the `wlcs` job of CI, runs them all:
  - a sentinel group first;
  - then one process per gtest suite, several at once;
  - a suite resumed after a crash;
  - a breaker after hangs in a row;
  - a deadline.
- `wlcs record` runs each test alone, many times, and its merge writes the file.

## Where to start reading

1. [`crates/yuna-layout/src/lib.rs`](../crates/yuna-layout/src/lib.rs), then
   [`layout.rs`](../crates/yuna-layout/src/layout.rs) for the operations, and a few scenarios,
   such as [`scrolling.rs`](../crates/yuna-layout/tests/scenarios/scrolling.rs).
2. [`crates/yuna-motion/src/lib.rs`](../crates/yuna-motion/src/lib.rs), then
   [`arrangement.rs`](../crates/yuna-motion/src/arrangement.rs).
3. [`crates/yuna/src/lib.rs`](../crates/yuna/src/lib.rs), then
   [`compositor.rs`](../crates/yuna/src/compositor.rs) for a round,
   [`frames.rs`](../crates/yuna/src/frames.rs) and [`shell.rs`](../crates/yuna/src/shell.rs),
   and a story of [`tests/headless/main.rs`](../crates/yuna/tests/headless/main.rs).
4. For X11: [`xwayland/mod.rs`](../crates/yuna/src/xwayland/mod.rs), then
   [`xwayland/windows.rs`](../crates/yuna/src/xwayland/windows.rs) and the manager's
   [`manager/mod.rs`](../crates/yuna/src/xwayland/manager/mod.rs).
5. For agents: [`mcp/mod.rs`](../crates/yuna/src/mcp/mod.rs), then the module of the tool you
   change, and [`tests/headless/mcp.rs`](../crates/yuna/tests/headless/mcp.rs).
6. For the rivals' bench: [`crates/yuna-bench/src/lib.rs`](../crates/yuna-bench/src/lib.rs), then
   [`scenarios.rs`](../crates/yuna-bench/src/scenarios.rs).
7. For programs that drive Yuna: [`ipc/mod.rs`](../crates/yuna/src/ipc/mod.rs), then
   [`shapes.rs`](../crates/yuna/src/ipc/shapes.rs) and
   [`server.rs`](../crates/yuna/src/ipc/server.rs), the client
   [`msg.rs`](../crates/yuna/src/msg.rs), and the stories of
   [`tests/headless/socket.rs`](../crates/yuna/tests/headless/socket.rs).
