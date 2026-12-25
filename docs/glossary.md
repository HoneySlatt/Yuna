# Glossary

Terms Yuna uses in a sense of its own, or that a newcomer may not know.

- **Accessibility bus**: a D-Bus bus of an agent's seat of its own, on which programs started
  with `accessibility: true` publish their accessibility trees and Yuna is the registry; its
  `dbus-daemon` starts with the seat's first such program, beside the seat's *session bus*.
- **Accessibility tree**: what a program's toolkit tells of its interface through AT-SPI: nodes,
  each with a role, a name, states and extents, from an application's root down to its windows,
  their widgets and their text.
- **Achieved rate** (bench): the frames a second a compositor really drew in a cost window: its
  own exact count, else in `pacing` the frames it presented, else the frames window's capture, a
  lower bound. On wlroots' headless timer, a frame 4 ms after each commit, it is up to 250 for a
  240 Hz mode; at the mode's rate, 240 at most. The run's file keeps it; it decides no
  ranking: the *pace* does.
- **Activation token**: a string a client asks Yuna for and hands on, a launcher to the program
  it starts, so that a window can be activated with it (`xdg-activation-v1`); valid only when
  asked from the surface that has the keyboard focus, a window or its open menu, and for 10 s,
  and used once, by a window of the seat it was asked on.
- **Agent's output**: a virtual output given to one agent, never shown unless the owner asks, drawn
  at full rate ([ADR-0138](adr/0138-agents-seats-one-seat-per-yuna-from-stage-2s-core.md)).
- **Area filter**: how Yuna draws an X11 window on an output below XWayland's scale: each
  physical pixel the average of the X11 pixels it covers, weighted by how much of each, in a
  texture shader of Yuna's ([ADR-0124](adr/0124-x11-windows-across-outputs-of-different-scales.md)).
- **As shipped**: a rival run with its own defaults in the rivals' bench, beside *equal work*
  ([ADR-0075](adr/0075-the-rivals-measured-headless-now-on-a-real-display-at-stage-2s-exit.md)).
- **Asked size**: the size a window's client is told in a configure, in whole logical units; 0 on
  an axis lets the client choose it ([ADR-0111](adr/0111-the-layout-models-shape-plain-ids-a-branch-per-seat-asked-and-committed-sizes.md)).
- **AT-SPI**: the accessibility interface of Linux desktops, over D-Bus: GTK, Qt, the ATK bridge
  of Firefox and Chromium, and AccessKit speak it; screen readers and Yuna's `accessibility` tool
  read it.
- **Baselines** (Stage 2a): the figures taken before 2a changes anything, against which every step
  is judged, in the parity script's three *tiers*: load-insensitive ones at each push
  (instructions by callgrind, `Pss`, wake-ups, allocations a frame), the kernel's DRM memory in
  an agent's runs on the GPU, and once a milestone timed runs with controls, start time, GPU
  memory, a frame with partial damage and a soak. A step that makes one worse is reverted
  ([ADR-0139](adr/0139-stage-2-in-three-gated-parts-2as-path-revised.md),
  [ADR-0142](adr/0142-parity-a-pinned-baseline-figures-in-classes-three-verdicts.md)).
- **Bench shell**: `nix develop .#bench`, the development shell with the compositors and clients
  the rivals' bench runs, which CI's shell leaves out.
- **Blank** (the scene): the opaque black fill a capture draws in place of a node marked never
  captured, cut as the node is, nothing below it drawn
  ([ADR-0199](adr/0199-captures-and-the-lock-in-the-scene-marks-a-filter-a-copy-and-the-roots-own-space.md)).
- **Boundary** (Stage 2a): the contract between the protocol modules and the surfaces: each module
  keeps its state of a surface in a record of its own, pending then current, applied as Smithay
  applies the surface's state, then as Yuna's own queue does (`waits.rs`,
  [ADR-0139](adr/0139-stage-2-in-three-gated-parts-2as-path-revised.md),
  [ADR-0159](adr/0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md)).
- **Breaker** (WLCS): the runner's stop after 5 hangs or timeouts of WLCS in a row, the timeouts
  of tests expected to fail aside, so that a broad regression ends the `wlcs` job early and says
  so.
- **BTR**: below-the-range, amdgpu's frame insertion: under a VRR range's least rate, each frame
  is shown several times, in refreshes of a fixed length, to keep the panel inside its range
  ([ADR-0119](adr/0119-emulated-vrr-as-amdgpu-and-the-owners-monitor-do.md)).
- **Build** (events): the compositor's turning of its *marks* into `yuna_ipc::Event`s, each
  marked fact compared with what was last told; at each round's end in `yuna mcp`, and at each
  `events` call; in `yuna --headless` at each round's end while a *subscription* reads
  ([ADR-0153](adr/0153-one-event-stream-marks-at-the-change-mcps-log-per-seat-the-bound.md)).
- **Batch** (Stage 2a): in `yuna-surfaces`, the content updates one input applies together, a
  parent's before its children's: a candidate's graph, or a transaction's members
  ([ADR-0166](adr/0166-yuna-surfaces-interface-effects-in-the-callers-buffer-three-classes-of-constraints.md));
  in `yuna-scene`, the typed operations the core applies to the scene between two latches, all or
  none ([ADR-0188](adr/0188-the-scenes-contract-recycled-lists-two-releases-refusal-and-its-bounds.md)).
- **Camera**: the position of a scrolling workspace's view on its strip, `view_x`; it moves on a
  spring while windows keep their places
  ([ADR-0111](adr/0111-the-layout-models-shape-plain-ids-a-branch-per-seat-asked-and-committed-sizes.md)).
- **Canary** (parity): a cost injected on purpose into a build, about twice the threshold of the
  figure that must flag it, so that the parity script proves it sees what it watches; compiled in
  only with the `parity-canary` feature, which no shipped build has.
- **Canvas** (the renderer): the images one view is drawn into in turn, which knows how old each is,
  so that only what changed since is drawn again (`yuna_render::Canvas`).
- **Capture mapping**: how a capture's image maps to its output's logical coordinates: the
  logical point of its top-left corner, and the logical units one pixel covers.
- **Captures in flight** (MCP): the captures `yuna mcp`'s seats have started and not yet encoded,
  waiting for their frame or their encoder, or encoding; one more than the encoders it runs at once,
  at most ([ADR-0179](adr/0179-replies-bounded-in-bytes-reserved-at-a-calls-start.md)).
- **Case** (bench): one compositor, one configuration and one scenario, the unit the rivals'
  bench runs, measures and refuses.
- **Column**: in scrolling columns, windows stacked from top to bottom that are asked one width;
  the column is as wide as the widest of them as drawn.
- **Committed size**: the window geometry a client last committed; the layout draws the window at
  it, and places scrolling columns by it ([ADR-0111](adr/0111-the-layout-models-shape-plain-ids-a-branch-per-seat-asked-and-committed-sizes.md)).
- **Congested client**: a client whose last flush returned `WouldBlock`, until a flush completes;
  from Stage 2a's M2.12e, Yuna keeps the pointer's state it is owed instead of queuing each motion
  ([ADR-0223](adr/0223-the-seats-rules-a-pure-crate-and-one-input-chain.md)).
- **Constraint** (Stage 2a): what a *content update* waits on before it may apply: a fence, a
  syncobj point, a FIFO barrier, a commit-timing target, a *transaction*; a token the core gives
  `yuna-surfaces`
  ([ADR-0163](adr/0163-constraints-tokens-the-core-gives-the-transactions-time-the-crates.md)).
- **Containment** (a seat's): how a *seat's init* holds the seat's programs, as `spawn` names it:
  `namespace`, in new user, PID and mount namespaces of the seat's own; `tree`, the same tree of
  *guardians* on the machine's own processes, where the kernel refuses namespaces
  ([ADR-0174](adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md)).
- **Content update** (Stage 2a): the state a `wl_surface.commit` makes, numbered in its surface's
  order; *sync* when the surface is effectively synchronised at the commit, *desync* otherwise;
  wayland 1.26's term, the unit of Yuna's queue of commits. Past the queue's bound, later commits
  merge into the newest one waiting, which keeps its number: one update may then hold several
  commits
  ([ADR-0161](adr/0161-the-queue-of-commits-wayland-1-26s-content-update-graph.md),
  [ADR-0167](adr/0167-the-content-update-graph-where-the-text-is-silent-drops-and-merges.md)).
  A *candidate* is a desync update with no sync update in front of it in its queue: the graph it
  reaches applies once nothing in it is held.
- **Core** and **stack** (bench): a compositor's core is its own process and its descendants, in
  the `core` control group of its sandbox; its stack is every process of the sandbox, its session
  bus included, the bench's clients left out.
- **Cost window** (bench): a measured window whose costs the bench reads; for a compositor whose
  frames are counted by capture, the **frames window** after it runs the same scenario again with
  the frame counter, whose copies would weigh on the costs.
- **Crate map**: the levels of Yuna's crates and which may depend on which, stated in
  [ADR-0151](adr/0151-the-crate-map-checked-by-rustc-and-a-script-yuna-transitional.md) and
  checked from the *map file*.
- **Cursor** (MCP): the number an agent gives `events` as `after`, an event's `seq` or a reply's
  `next`: the agent keeps it, Yuna keeps nothing between calls.
- **Data control**: `ext-data-control-v1`, which lets a client, such as a clipboard manager, read
  and set the selections without the keyboard focus.
- **Development shell**: the environment `nix develop` opens from `flake.nix`, with the pinned
  toolchain and every tool the checks use; CI runs in it too.
- **Dialog**: a window that names a parent, as xdg-shell's `set_parent`; it opens floating, centred
  on its parent, and takes the focus only from it.
- **Dismissed popup**: a popup Yuna told `popup_done`, as xdg-shell lets a compositor do: it
  leaves its window, is no longer drawn, takes no keyboard grab, and waits for its client to
  destroy it.
- **Disturbed** (bench): said of a measured window during which the machine's other programs
  used more than 2 cores, or more than 10 % of the GPU's drawing, on average; a run with one is
  shown, marked †, never ranked. In the parity script's timed tier, a run is disturbed by the
  same limits on average or in any second, or when Yuna's own threads waited on the run queue
  more than 5 % of their time on a core; its pair is dropped.
- **Dmabuf**: a buffer a client shares with Yuna by file descriptor, through `linux-dmabuf`,
  most often in GPU memory; Yuna offers the protocol only where its renderer imports dmabufs.
- **Drag session**: what Yuna's loop knows and decides of one drag between a seat's X11 and
  Wayland programs, in plain Rust with no Smithay, Wayland or X11 type
  (`xwayland/drag_session.rs`); a seat holds two, three for an instant when a client starts a
  second drag in one grab ([ADR-0102](adr/0102-drag-and-drop-between-x11-and-wayland-a-drag-session-beside-smithays-grabs.md)).
- **Draw hook**: a test's function that the compositor runs each time a frame's drawing ends
  (`Compositor::set_draw_hook`); on the manual clock, one that passes time makes the drawing take
  that long, to test a late frame.
- **Drawn rectangle**: where a frame draws a window during motion, rounded once to the physical
  grid; pointer, clicks and captures use it. Its client is told from its **place**, the
  rectangle the layout gives it ([ADR-0118](adr/0118-frames-presentation-times-and-the-clock.md)).
- **DRM usage statistics**: what the kernel counts for each client of a GPU, read in the
  `fdinfo` of its render node: each engine's busy time in nanoseconds (`drm-engine-gfx`), the
  measure of a frame's GPU time ([ADR-0030](adr/0030-a-frames-gpu-time-from-the-kernel.md)).
- **Dwindle**: a layout where each new window splits the space of the focused one in two.
- **Dynamic workspaces**: an option of the layout: each output keeps one empty unnamed workspace
  last, as niri does ([ADR-0018](adr/0018-workspaces.md)).
- **EDID**: what a monitor tells the computer of itself: its modes, its VRR range, its colours
  and HDR luminances; the owner's monitor's give the HDR outputs' colours.
- **Embed**: an AT-SPI program's announcement of its tree to the registry, `Socket.Embed`; GTK 4
  publishes nothing until the registry has answered it.
- **Equal work** (bench): a rival run with its effects, wallpaper and XWayland off in the rivals'
  bench, so that compositors that draw more are compared on the same work
  ([ADR-0072](adr/0072-budgets-set-against-the-peers-the-same-day.md)).
- **Equal work** (parity): what two builds must share for the parity script to compare a
  scenario's costs: in every run of it, the same frames drawn, for the same causes, the same
  commits taken, and the same frame callbacks, pointer events, configures and buffers its client
  received; otherwise its figures are void
  ([ADR-0142](adr/0142-parity-a-pinned-baseline-figures-in-classes-three-verdicts.md)).
- **Expected outcome** (WLCS): what `crates/yuna-wlcs/expected.txt` says a WLCS test does on Yuna:
  `pass`, `fail`, `skip`, `unsupported` or `flaky`; the runner judges each run against it
  (ADR-0149).
- **Fake fullscreen**: an application told it is fullscreen while its column keeps its size.
- **Fatal path**: what Yuna does when its state thread panics: it stops at once, never unwinding
  through a state left half changed; a seat's Yuna first tells the *front* why, then ends its
  programs and removes its folder and its throwaway home
  ([ADR-0080](adr/0080-what-survives-a-failure-and-yunas-own-panics.md)).
- **Fence**: a file the kernel makes readable once some work given to a GPU is done: here, a client's
  drawing in the buffer it committed (`fences.rs`,
  [ADR-0211](adr/0211-a-commit-waits-in-its-queue-until-its-buffer-is-drawn.md)).
- **Field watch**: a session every six weeks, after each Rust release, that reads what the field
  released (protocols, the kernel, drivers, Vulkan, the rivals, the clients), writes it in the
  survey with each finding's outcome, and raises the toolchain, the crates and `flake.lock`
  ([ADR-0171](adr/0171-the-field-watched-every-six-weeks-the-updates-with-it.md)).
- **Floor** (bench): the figures of the rivals that draw least, sway and dwl, recorded beside
  the budgets, never a budget ([ADR-0072](adr/0072-budgets-set-against-the-peers-the-same-day.md)).
- **Fractional scale**: an output scale that is not a whole number, such as 1.5. A client that
  follows `wp_fractional_scale_v1` draws its buffer at its output's physical size and sets its
  viewport (`wp_viewporter`) to its logical size: one buffer pixel per physical pixel.
- **Frame id** (`FrameId`): an opaque number a frame takes when its output's refresh is first
  armed, kept if the refresh is aimed again; its record tells its causes, the inputs and commits
  it covers, and when it was drawn and presented
  ([ADR-0155](adr/0155-a-frames-identity-an-opaque-id-numbered-rings-and-a-frames-tool.md)).
- **Frame record**: a seat's three rings of its last inputs, commits and frames, each record
  numbered and written in place over the oldest; a frame covers the inputs and commits since its
  output's frame before ([`frame_record.rs`](../crates/yuna/src/frame_record.rs)).
- **Front** (MCP): `yuna mcp` as the process that speaks to the agent's
  client, with no compositor in it; it starts a Yuna for each seat and hands it that seat's calls
  ([ADR-0222](adr/0222-yuna-mcp-a-small-front-that-starts-a-yuna-for-each-seat.md)).
- **Full width**: a column that spans the working area, gaps aside; in dwindle, a window
  maximised over the working area. Umbriel calls it "maximize".
- **Fullscreen state**: what Yuna tells the shell is fullscreen: a game, a film, plain fullscreen
  or nothing; the shell decides what follows, such as holding notifications back
  ([ADR-0107](adr/0107-what-yuna-does-itself-and-what-it-leaves-to-the-shell.md)).
- **Game mode**: what Yuna does for a fullscreen game, from Stage 4: VRR in its band, the
  fullscreen state telling the shell a game is shown, and what the settings say a game turns
  off, blur, glass or animations, each on its own; effects stay on by default
  ([ADR-0109](adr/0109-animations-and-effects-what-moves-reduced-motion-and-games.md)). The
  shell decides what follows, such as holding notifications back
  ([ADR-0107](adr/0107-what-yuna-does-itself-and-what-it-leaves-to-the-shell.md)).
- **The games' band**: the high, narrow range of refresh rates Yuna keeps a game's VRR in, by
  showing frames several times ([ADR-0014](adr/0014-vrr-without-flicker.md)).
- **Greeter mode**: Yuna running under greetd as the login screen's compositor, without command
  socket, MCP, global shortcuts, portals or XWayland ([ADR-0107](adr/0107-what-yuna-does-itself-and-what-it-leaves-to-the-shell.md)).
- **Guardian** (a program's): the small subreaper, `yuna-init` in its second role, that starts one
  program an agent spawns and reaps every process under it, so that the program's processes are
  exactly its tree ([ADR-0174](adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md)).
- **Hang guard** (WLCS): the runner's kill of a WLCS process that prints nothing for 60 s; its
  running test is a hang, which fails the check whatever was expected.
- **HDR10**: high dynamic range output as monitors take it: the PQ curve, BT.2020 primaries, at
  least 10 bits per channel, and static metadata sent with the picture (`HDR_OUTPUT_METADATA`).
- **Headless mode**: Yuna running without a physical screen, on virtual outputs.
- **Hidden window**: a window on a workspace not shown, or in a column scrolled out of view; it gets
  at most one frame callback a second ([ADR-0118](adr/0118-frames-presentation-times-and-the-clock.md)).
  A *minimised window* is hidden too, but gets none.
- **Home output**: the output a workspace goes back to when that output returns after being
  unplugged ([ADR-0018](adr/0018-workspaces.md)).
- **In flight** (a frame): given to the GPU, which has not finished it; the event loop goes on, and
  ends it when the GPU has (`flights.rs`,
  [ADR-0226](adr/0226-a-frame-is-given-to-the-gpu-and-ended-when-it-is-done.md)). Not to be confused
  with the captures in flight.
- **Inconclusive** (parity): a timed figure whose pairs, at their cap, show it neither no worse
  than its threshold nor worse; it never passes
  ([ADR-0142](adr/0142-parity-a-pinned-baseline-figures-in-classes-three-verdicts.md)).
- **Image description**: in `color-management-v1`, what a surface's pixel values mean or what an
  output expects: a transfer function, primaries, luminances and a target colour volume. Each
  has an **identity**, a number no other ever has, so that a client tells a copy from a new one
  ([ADR-0047](adr/0047-color-management-v1-kwins-list.md)).
- **Inert object** (Stage 2a): an object past its bound: it exists for its client, is never drawn,
  and Yuna keeps no resource for it, its buffers released at once and its frame callbacks answered
  ([ADR-0164](adr/0164-the-bounds-of-the-queue-and-the-surfaces-a-merge-at-32-inert-objects.md)).
- **IPC socket**: `yuna-N` beside a seat's `wayland-N`, through which programs and `yuna msg`
  read the compositor and send it commands, one JSON line each way
  ([ADR-0180](adr/0180-the-ipcs-wire-json-lines-its-shapes-written-once-in-yuna-shared-with-mcp.md),
  [ADR-0184](adr/0184-the-ipcs-socket-one-per-seat-the-users-alone-its-bounds-mcps.md)).
- **Joined group** (the scene): a window, a workspace or any group faded or rounded, which its
  *render list* names so that the renderer joins it to what lies behind as one picture. It *weighs*
  where its opacity or its corners count: everywhere if it is faded, else in the squares of its
  corners. It is *flat* when each pixel shows one of its entries alone there, and is then drawn with
  no image; else it is drawn *apart*, into an image that is joined once
  ([ADR-0217](adr/0217-a-group-faded-or-rounded-one-picture-an-image-only-where-its-layers-overlap.md)).
- **Latch**: the instant a scene view takes the scene as it is and makes its render list; the
  view finds its damage there, by comparing the new list with its last
  ([ADR-0133](adr/0133-yunas-scene-retained-its-damage-found-at-each-latch.md)).
- **lavapipe**: Mesa's Vulkan driver that draws on the CPU; the applications' tests give it to
  every Vulkan client.
- **Late member** (Stage 2a): a window that was not ready at a *transaction*'s deadline: it is
  left out of later transactions at once, until it commits an update tagged with one
  ([ADR-0165](adr/0165-transactions-across-windows-one-in-flight-200-ms-a-late-member-left-out.md)).
- **Layer**: the part of a workspace a window is placed in: the strip of scrolling columns, the
  tiles of dwindle, the floating windows, or the pinned ones above them
  ([ADR-0111](adr/0111-the-layout-models-shape-plain-ids-a-branch-per-seat-asked-and-committed-sizes.md)).
- **Lead**: how long before a refresh boundary an output starts drawing its frame: its longest
  drawing of the last half second, at least 2 ms, plus 1 ms, at most one period
  ([ADR-0118](adr/0118-frames-presentation-times-and-the-clock.md)). An output is **idle** when the
  boundary after its last refresh has passed; it then draws a commit at once.
- **llvmpipe**: Mesa's OpenGL driver that draws on the CPU; the headless mode's default
  ([ADR-0123](adr/0123-the-headless-backend-virtual-outputs-llvmpipe-and-dmabufs.md)).
- **Lockstep client** (parity): the parity script's Wayland client, `yuna-bench client lockstep`,
  whose windows commit only when the script tells them, then make a round trip, so that two
  builds of Yuna are given the same work frame by frame.
- **Line** (MCP): one JSON-RPC message as `yuna mcp` writes it, a reply with its newline; its
  bytes are what the bounds in bytes count ([ADR-0179](adr/0179-replies-bounded-in-bytes-reserved-at-a-calls-start.md)).
- **Logical coordinates**: the layout's units, shared by all outputs: an output of 3840 × 2160
  pixels at scale 1.5 measures 2560 × 1440 logical units. Rectangles are snapped to the
  **physical grid**, the output's own pixels.
- **Managed window**: an X11 window its manager places, as Yuna's layout does an `xdg_toplevel`:
  one that asks to be mapped, neither override-redirect nor a dock or a desktop
  ([ADR-0066](adr/0066-yunas-own-x11-window-manager-on-x11rb.md)).
- **Managers' slice**: the part of a round of Yuna's loop in which it handles its X11 managers'
  events: until 1 ms before the earliest deadline armed when the round began, 8 ms at most
  (`MANAGER_SLICE`), one event at least; the rest wait, in order, for the next rounds, which come
  at once.
- **Manual clock**: the compositor's clock in tests, and in `yuna mcp --manual-clock`: it starts at
  the real monotonic time and moves only when a test, or an agent through the `clock` tool,
  advances it, running each deadline it passes, in order
  ([ADR-0118](adr/0118-frames-presentation-times-and-the-clock.md)). An agent never moves it past real
  time. The X11 managers follow it on their threads: each is sent Yuna's time at a round's end,
  so that a limit of theirs an advance passes takes effect after the advance returns
  ([ADR-0152](adr/0152-the-table-of-tasks-one-spawner-the-x11-manager-inline-at-m2-17.md)).
- **Map file**: `crates/map.toml`, the machine-readable *crate map*: each crate's level, the
  outside libraries' owners, the modules allowed `unsafe` code and every global, which
  `scripts/crate-map.py` checks (ADR-0151).
- **Mark**: what the core notes where state changes, a window and the fields that changed, an
  output, the focus, a client gone; the round's marks become its events
  ([ADR-0153](adr/0153-one-event-stream-marks-at-the-change-mcps-log-per-seat-the-bound.md)).
- **Marks** (the scene): what a batch sets on a node, covering all it holds: never captured, a
  cursor or a drag icon, shown while locked; a view's filter and the lock read them (ADR-0199).
  Not the core's *mark* above.
- **Master override** (amdgpu): the kernel's `AMDGPU_SCHED` ioctl, allowed to the DRM master alone,
  whose process operation raises the priority of every context of an amdgpu file it is given by
  descriptor, with no capability; the way the session's Yuna can raise its composition from Stage 2b
  ([ADR-0135](adr/0135-priority-against-a-game-amds-master-override-turned-on-at-2b-on-a-measure.md)).
- **MCP**: the Model Context Protocol, through which an agent's client calls a server's tools;
  `yuna mcp` is one, on its standard input and output ([ADR-0120](adr/0120-the-mcp-server-a-private-yuna-on-stdio.md)).
- **Menu** (X11): an override-redirect window Yuna shows, a menu, a tooltip or a list: drawn with
  the window the rules give it, just above it and sliding with it as a popup does, or, with none,
  **alone**, at its own X11 position over every window
  ([ADR-0066](adr/0066-yunas-own-x11-window-manager-on-x11rb.md)).
- **Minimised window**: a window its client asked to hide (`xdg_toplevel.set_minimized`, X11's
  iconify): out of the layout, drawn nowhere, and once told it is suspended sent nothing, not even
  frame callbacks, its workspace keeping its place until activation or `FocusWindow` puts it back
  ([ADR-0168](adr/0168-yuna-minimises-a-window-out-of-the-layout-silent-back-in-its-place.md)).
- **Motion**: a value moving to a target on a spring or a curve, a function of time alone, held by
  `yuna-motion`; it ends when it can no longer move a pixel
  ([ADR-0053](adr/0053-springs-in-closed-form-keeping-their-velocity.md)).
- **Move** (parity): a commit that moves the parity script's pinned baseline to an earlier commit
  holding a change made on purpose, by adding a `[[move]]` to `parity-baseline.toml` that names
  the figures moved, why, and the ADR or the owner's go. A move is *new* to a push when the push
  before's file lacks it; at that push the head is also run against the old baseline, where only
  what the move names may be worse
  ([ADR-0142](adr/0142-parity-a-pinned-baseline-figures-in-classes-three-verdicts.md)).
- **Newest frame**: what a capture shows: the frame an output's armed refresh draws, else the
  one its buffer holds.
- **Notice** (the boundary): what a protocol module returns to the core when a surface's apply
  changed something the core must act on within the commit; the X11 shell's first serial, which
  pairs the surface with its window ([ADR-0159](adr/0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md)).
- **Offset**: a window's drawn position minus its place, after a layout operation moved it; it
  decays to 0 on a spring ([ADR-0052](adr/0052-motion-in-a-pure-crate.md)).
- **Opaque piece** (the scene): a rectangle of a view's pixels where an entry hides what lies behind
  it: its opaque region, cut by its clips and its round corners. What changes behind is no damage,
  so the renderer draws it at alpha 1
  ([ADR-0206](adr/0206-the-vulkan-renderer-as-built-opaque-pieces-an-area-filter-and-a-closed-set-of-pipelines.md)).
- **Oracle test**: a test that checks one way of computing a result against another trusted one;
  the events folded into a state are compared with what the compositor describes (ADR-0153).
- **Ordered group** (scene): a group whose children lie along one axis, a strip of columns, kept
  ordered by position, so that a latch finds the first visible one by binary search
  ([ADR-0189](adr/0189-the-latch-measured-ordered-groups-counts-at-each-push-timed-on-the-owners-go.md)).
- **Overdue frame**: a frame in flight that the GPU has not finished after 5 seconds: its refresh has
  failed, and its output shows nothing new until the GPU is done with it
  ([ADR-0226](adr/0226-a-frame-is-given-to-the-gpu-and-ended-when-it-is-done.md)). A frame *late* is
  another thing: one presented after the refresh it aimed at.
- **Override-redirect**: said of an X11 window its client places itself, past its manager:
  menus, tooltips, a drag's icon.
- **Owed commands** (X11): the commands Yuna sent a seat's X11 window manager that its thread
  has not taken yet, held in a bound (`manager/owed.rs`); the latest focus, stacking and
  selection replace the one owed. On the manual clock, Yuna's times sit among them, so that the
  manager carries out each at the time it was sent with. While a manager owes commands from an earlier round, its
  **watchdog** is armed: a manager that takes none for `MANAGER_STALL`, and still none
  `STALL_RECHECK` later, is stalled, and its Xwayland is ended, as one owed past the bound is.
- **Parent** (bench): a compositor that another runs inside, in the same sandbox, counted in the
  stack, not the core: Hyprland's headless dwl, which lends it a render node.
- **Pair** (parity): in the timed tier, a run of the base and a run of the head of one case, in an
  order drawn from the run's seed; each gives `ln(head / base)`, and a figure is judged over its
  quiet pairs ([ARCHITECTURE](ARCHITECTURE.md#the-timed-tier)).
- **Parity script** (Stage 2a): `yuna-bench parity`, which compares two builds on the baselines'
  figures, on the same machine, with its controls
  ([ADR-0139](adr/0139-stage-2-in-three-gated-parts-2as-path-revised.md),
  [ARCHITECTURE](ARCHITECTURE.md#the-parity-script)).
- **Pace** (bench): how a backend times the frames of a compositor whose client draws as fast as
  it can, as each recipe records it: wlroots' headless timer, a frame 4 ms after each commit, or
  the mode's rate. In `game` and `pacing`, costs a second rank only within one pace.
- **Pace** (MCP): how much of the time a program's tree may run: free, frozen until thawed, or
  slowed to a share of each 100 ms (`spawn freeze`, `thaw`, `slow`).
- **Pairing**: matching an X11 window with the Wayland surface Xwayland draws it into, through
  the serial `xwayland-shell-v1` gives both, in either order.
- **Peers** (bench): the rivals with Yuna's features, niri, Hyprland, Umbriel and KWin: Yuna's
  budgets of a frame's cost and of memory are their best figure at equal work, measured the same
  day ([ADR-0072](adr/0072-budgets-set-against-the-peers-the-same-day.md)).
- **Picture** (Yuna's feed of the scene): what one output shows at one frame, as plain values:
  its windows, popups and menus, their surfaces, places and buffers. Compared with the last, it
  gives the scene's next batch
  ([ADR-0205](adr/0205-the-scene-fed-from-each-frame-and-checked-against-smithays.md)).
- **Pinned window**: a floating window shown over whichever workspace its output shows.
- **Popup grab**: a popup's request for its seat's keyboard and pointer until it is dismissed, as
  an open menu holds them; granted only with a serial its client's own seat sent to its window,
  and only to a popup not dismissed. While it holds, the keyboard stays within its window, and a
  click outside the client's surfaces dismisses it.
- **Portal**: a D-Bus service an application calls to ask the desktop for something, such as
  sharing the screen; those that need the compositor are served by `yuna-portal`, a program of
  its own beside Yuna ([ADR-0107](adr/0107-what-yuna-does-itself-and-what-it-leaves-to-the-shell.md)).
- **PQ**: SMPTE ST 2084, the perceptual quantizer: the curve that turns an absolute luminance, up
  to 10,000 cd/m², into an HDR signal. A **PQ code** is that signal as a 10-bit integer, 0 to
  1,023.
- **Preferred description**: the image description Yuna tells a surface to draw in, its
  window's workspace's output's ([ADR-0128](adr/0128-hdr-virtual-outputs-and-when-colour-is-chosen.md)).
- **Preview** (the scene): a node that draws a live window again, stretched to its own size, as the
  overview and Alt-Tab show windows; it holds no buffer
  ([ADR-0202](adr/0202-snapshots-and-previews-as-built-a-frozen-copy-walked-as-its-window-yunas-own-bounds.md)).
- **Primary selection**: the text last selected, pasted with the middle button; a second selection
  beside the clipboard, from X11.
- **Processor tier**: the tier of machines that draw on the processor, through lavapipe: CI and
  an agent's Yuna without a GPU. It has a budget of its own and draws only what changed
  ([ADR-0082](adr/0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md)
  item 26).
- **Program** (MCP): a process an agent started through `spawn`, with its log; what it starts in
  turn, its **tree**, stays under its *guardian*, a **subreaper**, in its *seat's init*, and ends
  with its seat and with Yuna.
- **Promised** (MCP): what a seat's Yuna holds or may hold for its client: the *reservations* of the
  calls waiting and the answers held, as their lines' bytes; 32 MiB at most ([ADR-0179](adr/0179-replies-bounded-in-bytes-reserved-at-a-calls-start.md)).
- **Protocol module**: Yuna's own handler of one protocol, owning its objects and its records of
  surfaces: today colour management and the X11 shell ([ADR-0159](adr/0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md)).
- **Protocol revision**: the IPC socket's number for its contract, given by `version`, raised
  with each change of the socket announced as `changed-` or `removed-`
  ([ADR-0181](adr/0181-the-ipcs-contract-in-0-x-examples-checked-both-ways-a-protocol-revision.md)).
- **Proxy window** (drags): the X11 manager's own InputOnly window over the whole root,
  `XdndAware` 5, mapped while an X11 program's drag is over a Wayland window or over nothing, so
  that the X11 source finds a target in X11 there and talks to Yuna through it. It is kept after
  the release, until the source drops or leaves, the drag ends or the pointer comes over an X11
  window, so that a source that looks late still finds it. It is not an `XdndProxy`, XDND's
  property by which a window names another to receive its messages.
- **Pure crate**: a crate of levels 0 and 1 of the *crate map*, `yuna-types`, `yuna-layout`,
  `yuna-motion` and `yuna-ipc` today: no Wayland, no Smithay, no system call, no `unsafe` code.
- **Recipe**: how the rivals' bench runs one compositor, as data in `crates/yuna-bench`: its
  program, environment and configuration, how it is ready, stopped and driven, and how its frames
  are counted.
- **Registry** (AT-SPI): the program that owns `org.a11y.atspi.Registry` on an accessibility bus
  and knows the applications embedded; on an agent's seat, Yuna itself, without
  `at-spi2-registryd`.
- **Refresh boundary**: the moment an output could start showing a new frame; a virtual output's
  come every `1 / rate` seconds of Yuna's clock ([ADR-0118](adr/0118-frames-presentation-times-and-the-clock.md)).
  A VRR output has none: its panel starts a refresh when a frame is ready, within its range.
- **Refused** (bench): said of a case whose sandbox broke its rules, or whose scene was not the
  scenario's (mpv not fullscreen): the bench stops it and measures nothing. A refusal is not a
  failure.
- **Render list**: what a scene view produces at a latch: an immutable list of draw operations,
  each naming its node, buffer, opacity, visible region and update rate, which goes to the
  renderer by message ([ADR-0133](adr/0133-yunas-scene-retained-its-damage-found-at-each-latch.md)).
- **Reservation** (MCP): the bytes a call that may wait sets aside at its start for its answer's
  line at its worst, its request's id included; kept in the call's own record until it is
  answered or dropped ([ADR-0179](adr/0179-replies-bounded-in-bytes-reserved-at-a-calls-start.md)).
- **Rest auditor**: the part of Yuna that names what woke it and what made it draw, counted
  by source, by client and by a frame's cause (`rest.rs`), which MCP's `rest` and the start
  option `--rest-audit` read
  ([ADR-0096](adr/0096-a-rest-auditor-naming-what-wakes-yuna-or-makes-it-draw.md)). At rest it
  names nothing.
- **Retarget**: giving a running motion a new target; a spring goes on from its value and its
  velocity ([ADR-0053](adr/0053-springs-in-closed-form-keeping-their-velocity.md)).
- **Run file**: the versioned JSON file a run of the rivals' bench writes, every figure with its
  unit; `yuna-bench report` summarises run files.
- **Sandbox** (bench): what each compositor and client of the rivals' bench runs in: a systemd
  scope of its own, an environment built from nothing, a runtime folder and session bus of its
  own. It detects a process that reaches the owner's display, devices, runtime folder or bus, and
  refuses its case; it prevents nothing
  ([`sandbox.rs`](../crates/yuna-bench/src/sandbox.rs)).
- **Sandboxed client**: a program that a sandbox engine, such as Flatpak, isolates and connects
  through `wp-security-context-v1`: it never sees the sensitive protocols
  ([ADR-0220](adr/0220-sensitive-protocols-hidden-from-sandboxed-programs-data-control-on-every-seat.md)).
- **Seat**: a set of input devices, a pointer and a keyboard, with its own focus. Each agent has
  one, apart from the owner's, with its own outputs and Wayland socket; a client belongs to the
  seat whose socket it came through ([ADR-0138](adr/0138-agents-seats-one-seat-per-yuna-from-stage-2s-core.md)). Its **handle** is
  the number `seat create` gives, which every tool takes, `clock` and `rest` unless one
  seat alone is live.
- **Seat's init**: `yuna-init` as the pid 1 of a seat's PID namespace, made at the seat's first
  program; when it dies, the kernel ends every process of the seat; where the kernel refuses
  namespaces, the root of the seat's tree
  ([ADR-0174](adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md)).
- **Seat's session bus**: a D-Bus session bus of an agent's seat of its own, given only to the
  programs started with `accessibility: true`, beside its *accessibility bus*: Yuna owns
  `org.a11y.Bus` there and says that accessibility is on, which AccessKit waits for
  ([ADR-0190](adr/0190-accessibility-a-session-bus-beside-each-seats-chromium-woken-nothing-awake-at-rest.md)).
- **Selection**: what a client offers to paste, as a list of MIME types: the clipboard or the
  primary selection. Each seat has its own.
- **Self control** (parity): the parity script run with one tree as both base and head, which
  must find no figure worse, void or inconclusive: proof that it flags nothing of its own. Its
  report says whether the two builds have the same code (`.text`).
- **Sentinel**: in the compositor's tests of misbehaving clients and random requests, a
  well-behaved client that joined first; its frame callbacks, at the exact deadline of its frame,
  show that the others did not stop its frames.
- **Sentinel group** (WLCS): the tests `wlcs check --full` runs first, `SelfTest`,
  `FrameSubmission` and `XdgSurfaceStableTest`; one expected to pass that fails stops the run as
  a broad failure.
- **Settle** (WLCS): what `yuna-wlcs` does before and after each of WLCS's requests: run Yuna until
  no deadline is due within two refresh periods, at most 0.5 s, so that a focus or an activation
  Yuna gives at a refresh has reached the client before WLCS asserts it.
- **Share picker**: the selection Yuna draws when an application asks to share the screen, the same
  as for captures; choosing is the consent
  ([ADR-0107](adr/0107-what-yuna-does-itself-and-what-it-leaves-to-the-shell.md)).
- **Seat's Yuna**, or **sibling Yuna**: the headless Yuna that `yuna mcp`'s *front* starts for each
  seat an agent creates, one seat per Yuna
  ([ADR-0138](adr/0138-agents-seats-one-seat-per-yuna-from-stage-2s-core.md)).
- **Snapshot** (the scene): a node that keeps drawing a window as it was when the snapshot was made,
  holding its buffers: a closed window's last image, the old image under a resize's crossfade. Its
  copies of the window's nodes are *frozen*
  ([ADR-0198](adr/0198-snapshots-and-previews-previews-live-snapshots-bounded-in-screens.md),
  [ADR-0202](adr/0202-snapshots-and-previews-as-built-a-frozen-copy-walked-as-its-window-yunas-own-bounds.md)).
- **Soak** (parity): the timed tier's ten MCP servers of each side, a seat and a lockstep client
  each, held at rest for 10 minutes; its figure is the slope of their `Pss_Anon`, against no
  growth.
- **Shown while locked** (the scene): the mark of a node of Yuna's own, directly under a view's
  root, that the view draws while the scene is locked: an output's lock group, the cursors' group
  (ADR-0199).
- **Special workspace**: a hidden workspace shown over the current one by a key.
- **State thread**: the thread that runs Yuna's event loop and owns its state; a panic there is
  fatal, unlike one on the X11 manager's or an encoder's thread.
- **Stuck call**: a call of an accessibility walk that still waits for its application's reply
  once its walk ended, at its deadline or its wait's end: it counts against that application
  until a reply, or the application's end, releases it. An application with a stuck call past
  its deadline and no message since is *not answering*: a walk asks it nothing and says so
  ([ADR-0190](adr/0190-accessibility-a-session-bus-beside-each-seats-chromium-woken-nothing-awake-at-rest.md)).
- **Strip**: in scrolling columns, the row of columns of a workspace; the **view** is the part of
  it the output shows, and scrolls to keep the focused column whole.
- **Subscription** (IPC): a connection to the IPC socket that asked `subscribe`: it is sent a
  `state` (outputs, workspaces, focus, a first page of windows), the other pages, `synced`, then
  the seat's events after the state; `missed`, then the state again, when it fell off the seat's
  log ([ADR-0182](adr/0182-the-ipcs-events-the-seats-log-read-by-a-cursor-the-state-first.md)).
- **Suspended**: an `xdg_toplevel` state telling a client its window cannot be seen; Yuna sends it
  to hidden windows, to clients whose `xdg_wm_base` version has it (6 and later).
- **Sync request**: `_NET_WM_SYNC_REQUEST`, a value an X11 window is sent before a configure that
  resizes it, which it sets in its sync counter once it drew the new size; meanwhile Xwayland
  holds its commits, for 100 ms at most, so that its frame shows whole.
- **Table of tasks**: every thread Yuna starts, each with its owner, inbox and bound, behaviour
  when full, place in the stop order, failure, scheduling class and clock; one spawner starts
  them all
  ([ADR-0152](adr/0152-the-table-of-tasks-one-spawner-the-x11-manager-inline-at-m2-17.md)).
- **Text block** (MCP): the text item of a tool result's `content` that holds its JSON
  ([ADR-0178](adr/0178-a-tools-result-given-once-in-content.md)); what it costs in its *line*, its
  JSON escaped again as a string, is what a reply that lists records cuts at 1 MiB ([ADR-0179](adr/0179-replies-bounded-in-bytes-reserved-at-a-calls-start.md)).
- **Theme file**: a colours-only file a shell or theme tool writes and Yuna's configuration
  includes, reloaded live; its format is a public interface
  ([ADR-0129](adr/0129-configuration-in-kdl-its-includes-and-variants.md)).
- **Throwaway home** (MCP): the home a seat's programs share, `seat-<id>` in the folder
  `yuna-mcp-homes-<pid>` in `TMPDIR`, named by `HOME` and the XDG base folders' variables the
  agent does not give; removed with its seat, so that a program never reads or writes the user's
  settings, data or caches
  ([ADR-0105](adr/0105-an-agents-programs-on-a-throwaway-home.md)).
- **Tier** (parity): the figures the parity script measures together, where and when
  [ADR-0142](adr/0142-parity-a-pinned-baseline-figures-in-classes-three-verdicts.md) says: the
  *CI tier* at each push, figures the machine's load does not move; the *GPU tier* in an agent's
  runs on the GPU, the kernel's DRM memory; the *timed tier* once a milestone, on the high tier's
  desktop. Only the CI tier is built. Not the tiers of machines, such as the *processor tier*.
- **Tour**: the owner's run of the rivals on a real display, by hand, from a spare virtual terminal,
  one after another ([ADR-0075](adr/0075-the-rivals-measured-headless-now-on-a-real-display-at-stage-2s-exit.md)).
  A rival that cannot run headless, niri or cosmic-comp, is measured there alone: **tour only**.
- **Transaction** (Stage 2a): a layout change whose windows show their new size in one frame: the
  core holds each member's *tagged* content update, the one that acks the change, until all are
  ready or 200 ms pass
  ([ADR-0165](adr/0165-transactions-across-windows-one-in-flight-200-ms-a-late-member-left-out.md)).
- **Transitional crate**: `yuna`, Stage 1's crate, which holds levels 2 to 4 of the *crate map*
  at once until M2.19; its `unsafe` code, globals, outside libraries and files naming Smithay are
  listed, the lists kept exact by the check and shrinking by review (ADR-0151).
- **Typed request** (the boundary): a change a protocol module asks of the core as a value of a
  closed type, which the core applies after the dispatch, or within the commit for a *notice*
  ([ADR-0159](adr/0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md)).
- **Unresponsive**: said of an X11 window asked to close that left its ping (`_NET_WM_PING`)
  unanswered 5 s; it stays until it answers one, never ended on a timer.
- **Unsupported** (WLCS): the outcome of a WLCS test that called a hook Yuna cannot honour, such
  as touch; the module prints `yuna-wlcs: unsupported: …`, and the test never counts as a pass,
  even when gtest says it passed.
- **Urgent**: said of a window that asked for the focus and did not get it, because its request
  came without a valid activation token or a fullscreen window held the screen; it stays urgent
  until it gets the focus or closes. Nothing shows it yet.
- **Vacuous pass** (WLCS): a test gtest passes only because the input it sent did nothing, as a
  touch test that asserts no surface was touched; filed *unsupported*.
- **Variant**: a named set of settings in the configuration, applied over it and switched on
  command, such as the shell's compact mode
  ([ADR-0129](adr/0129-configuration-in-kdl-its-includes-and-variants.md)).
- **View** (scene): one consumer of the scene, with its own mapping from logical space to its
  pixels, filter, colour target, priority and frames in flight: an output, a capture, or one
  window. Each finds its own damage
  ([ADR-0133](adr/0133-yunas-scene-retained-its-damage-found-at-each-latch.md)).
- **Virtual keyboard** (bench): the bench's client that types key chords through
  `zwp_virtual_keyboard_v1` into one compositor's sandboxed instance, for one driven by its keys
  alone, dwl; its keys reach no other compositor.
- **Virtual output**: an output no monitor shows, drawn offscreen at its own size, rate and scale
  ([ADR-0123](adr/0123-the-headless-backend-virtual-outputs-llvmpipe-and-dmabufs.md)).
- **Void** (parity): a figure the parity script could not measure on a side, its program missing
  from a tree included, or measured on unequal work, with the reason; a void figure never passes.
- **VRR**: variable refresh rate; the monitor refreshes when a frame is ready rather than at a fixed
  rate.
- **Wake-up**: a round of the compositor's event loop in which something had work for it: a
  client, a new connection or the clock's timer. At rest there are none.
  In the rivals' bench, a voluntary context switch of a thread, which the kernel counts for any
  process: each time the thread slept, and was woken later.
- **Window node**: in an accessibility tree, a window's own node, a child of its application's
  root; Yuna maps it to a window by its process and title, and finds from its extents the units
  and the origin the window's nodes are counted in.
- **Working area**: the part of an output tiled windows go in; the whole output until panels
  reserve zones of it.
- **XWayland's scale**: S, the largest scale among a seat's outputs when its Xwayland started,
  fixed for that Xwayland's life: how many X11 pixels a logical unit is
  ([ADR-0124](adr/0124-x11-windows-across-outputs-of-different-scales.md)).
- **Yuna's own processes**: the programs Yuna starts itself, outside every *seat's init*: Xwayland
  and each seat's two dbus-daemons. Each starts through `yuna_process::spawn_own_process`, in a
  session of its own, ends with Yuna by its parent-death signal, and keeps none of Yuna's ambient
  capabilities ([ADR-0174](adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md)).
