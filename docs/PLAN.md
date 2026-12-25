# Plan

What is being worked on now: the milestones of the current stage, their status and how each is
checked. Direction beyond this stage is in [`ROADMAP.md`](ROADMAP.md); decisions are in
[`adr/`](adr/README.md). A *stage* is a step of the roadmap; a *milestone* is a small, verifiable
step of a stage.

Every milestone ends with the definition of done in [`AGENTS.md`](../AGENTS.md#definition-of-done).

## Current

- Stage 1 is done, 0.1 tagged `v0.1.0` on 2026-11-19 ([history](history.md)); Stage 2's opening
  design on 2026-11-19 (ADR-0133 to ADR-0141).
- **Done**: M2.1 to M2.5 (2026-11-21 to 2026-12-12); M2.6 on 2026-12-13 (ADR-0161 to ADR-0167);
  M2.6b, M2.6c, M2.18a on 2026-12-13 (ADR-0168, 0169, 0180 to 0185, 0174 to 0177); M2.18b, M2.18c,
  M2.18d, M2.7a, M2.7b on 2026-12-14 (0178, 0179, 0186 to 0190, 0193 to 0199).
  Their timed runs, left to the owner's go, were made on 2026-12-23: parity holds, the latch meets
  its 417 µs ([measurements](measurements.md)).
- **A new high tier** from 2026-12-18: a Ryzen 7 7800X3D and an RX 9070 XT
  ([ADR-0200](adr/0200-the-high-tier-moves-to-a-ryzen-7-7800x3d-and-an-rx-9070-xt.md)). The
  rivals were measured again there from 2026-12-23 to 25, and the budgets set anew
  ([ADR-0209](adr/0209-the-budgets-of-a-frame-and-memory-on-the-new-high-tier-a-game-measured-with-the-gpu-kept-awake.md)). `--gpu` draws on the primary GPU,
  `--gpu=NODE` on another (ADR-0201).
- **M2.7c** and **M2.8a** to **M2.8c** done on 2026-12-24 (ADR-0202 to ADR-0208), **M2.8d** on
  2026-12-25 (ADR-0210), **M2.8d2** to **M2.8f**, **M2.12a**, **M2.12b** and **M2.14** the same day
  (ADR-0211, 0217, 0219 to 0221, 0226, 0227, 0229). Waiting for the owner: M2.8b's frame on the
  laptop ([owner runs](owner-runs.md)); the timed parity run; copying images drawn in while shown
  ([debt](debt.md#the-vulkan-renderer)). Next: **M2.9**.
- **A design session on Yuna's uses** was held on 2026-12-25, building nothing: its facts are in the
  [survey](survey.md#the-uses-of-a-desktop-read-on-2026-12-25). Decided: the parts and repositories
  (ADR-0212); colour
  ([ADR-0213](adr/0213-colours-joined-as-applications-author-them-computed-in-light-the-panel-once-at-the-end.md));
  games before the image; no OLED care (ADR-0214); floating X11 windows open where they ask
  (ADR-0215); Sunshine and Steam's streaming a condition of 2c's exit.
- The owner works on `main` directly: push only a state where `scripts/check.sh` passes, and
  follow CI to green after each push.
- **Field watch** every six weeks
  ([ADR-0171](adr/0171-the-field-watched-every-six-weeks-the-updates-with-it.md)): next due
  2026-12-28, after Rust 1.101.0.

## Stage 2a — Yuna's own base, headless

Along [ADR-0139](adr/0139-stage-2-in-three-gated-parts-2as-path-revised.md)'s path. Every
milestone keeps parity (ADR-0139): the tests unchanged in what they assert, WLCS's passing tests
kept, traces and captures compared, the baselines' figures no worse; a step that regresses is
reverted. New code meets [ADR-0082](adr/0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md)
from its first commit. Each Smithay behaviour [debt](debt.md) lists becomes a test in the
milestone that replaces its module. A new dependency is put to the owner at its milestone's start.

- **M2.1 Baselines.** Done: a parity script (ADR-0142, ADR-0143): at each push in CI, figures the
  load does not move; once per milestone, timed runs interleaved, against controls; traces;
  captures.
- **M2.2 The interface.** Done: `yuna-types`; the `Compositor` interface free of Smithay's types;
  1 MiB per client and a bound on the clients a seat connects
  ([ADR-0136](adr/0136-a-client-that-stops-reading-1-mib-and-its-motion-merged.md)).
- **M2.3 WLCS.** `yuna-wlcs`, in CI. *Done when* CI fails if a passing test fails.
- **M2.4a to M2.4d** done: the map's checks and the contracts (ADR-0151); the table of tasks
  (ADR-0152); one event stream and the pidfd (ADR-0153, ADR-0156, ADR-0157); a frame's identity
  (ADR-0155).
- **M2.5 The boundary.** Done: its contract
  ([ADR-0159](adr/0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md)),
  over Smithay's cached state; colour management and the X11 shell moved onto it.
- **M2.6 The queue and the store, alone.** Done: a pure crate: blockers as descriptors, transactions
  with their timeout, the bounds of what ADR-0131 leaves unbounded; property tests (ADR-0161 to
  ADR-0167).
- **M2.6b Minimising and a floating agent's seat.** ADR-0168: minimised, a state of the layout
  model, sent nothing, back in its place; X11 too. ADR-0169: `--floating`. Done, both stories
  tested.
- **M2.6c The IPC.** Done on 2026-12-13 (ADR-0180 to ADR-0185): the socket, `yuna msg`, reads,
  events, commands. *Done when* a story of SlimeEngine's `resized` passes through `yuna msg`, and
  uwui's and Pluto's queries through `yuna msg --json`.
- **M2.7a The scene's core, alone.** Done: `Scale` in 120ths and the spaces' types in
  `yuna-types`; `yuna-colour`; `yuna-scene`; held captures at 1.25 and 1.5; the latch counted in
  CI ([ADR-0193](adr/0193-the-scene-as-built-a-groups-box-clips-ordered-groups-draw-by-place-lists-name-their-scene.md),
  [ADR-0194](adr/0194-the-latchs-counts-the-whole-case-in-instructions-the-latch-alone-in-allocations.md)).
- **M2.7b Captures, the lock and cursors.** Done: the lock, captures' filters, a capture's copy
  of its output, views rooted at a window and reconfigured in place, cursors and drag icons
  marked ([ADR-0199](adr/0199-captures-and-the-lock-in-the-scene-marks-a-filter-a-copy-and-the-roots-own-space.md));
  snapshots' bounds set first
  ([ADR-0198](adr/0198-snapshots-and-previews-previews-live-snapshots-bounded-in-screens.md)).
- **M2.7c Snapshots and live previews.** Done: a snapshot node, its buffers' bytes from the core,
  its bounds; a node drawing a live subtree again; the latch's records keyed by what each entry
  draws ([ADR-0202](adr/0202-snapshots-and-previews-as-built-a-frozen-copy-walked-as-its-window-yunas-own-bounds.md)).
- **M2.8a The scene fed.** Done: `ash` and glslang chosen
  ([ADR-0203](adr/0203-the-vulkan-binding-ash.md),
  [ADR-0204](adr/0204-the-shaders-in-glsl-compiled-by-glslang.md)); in the tests, each frame feeds
  the scene, checked against Smithay's
  ([ADR-0205](adr/0205-the-scene-fed-from-each-frame-and-checked-against-smithays.md)).
- **M2.8a2 Late frames at 240 Hz**, asked by SlimeEngine ([needs](client-needs.md)). Done: a loaded
  machine makes them, Yuna's software drawing more than Weston's
  ([measurements](measurements.md)).
- **M2.8b The Vulkan renderer, alone.** Done, but for the laptop's times: `yuna-render`, from render
  lists, with no compositor
  ([ADR-0206](adr/0206-the-vulkan-renderer-as-built-opaque-pieces-an-area-filter-and-a-closed-set-of-pipelines.md),
  [measurements](measurements.md)). *Done when* ADR-0133's pixel test and
  [ADR-0134](adr/0134-blending-gamma-2-2-everywhere-its-precision-set-by-the-content.md)'s ramp test
  pass on lavapipe, and an `A2B10G10R10` composition is timed per tier.
- **M2.8c The renderer in Yuna, behind a switch.** Done: `--renderer=vulkan`, GLES the default;
  clients' shared memory drawn, its damaged regions alone uploaded; captures
  ([ADR-0208](adr/0208-vulkan-in-yuna-behind-a-switch-one-copy-a-surface-the-loop-waiting-for-each-frame.md)).
  *Done when* every headless test passes on both renderers, those of GPU buffers set apart.
- **M2.8d The GPU's buffers.** Done: dmabufs imported while shown, each one's device named, `--gpu`
  with Vulkan
  ([ADR-0210](adr/0210-clients-dmabufs-with-vulkan-imported-while-shown-and-let-go-before-the-frame-that-no-longer-shows-them.md)).
  *Done when* an agent's script finds RADV and lavapipe alike, nothing deduced from the GPU's
  maker (ADR-0207).
- **M2.8d2 A client's late drawing.** Done: a commit waits, whole, until its buffer is drawn
  ([ADR-0211](adr/0211-a-commit-waits-in-its-queue-until-its-buffer-is-drawn.md)).
  *Done when* a client's fence held back holds no frame of Yuna's; true but for one that draws in the
  image it shows, counted, and a wait let go early ([debt](debt.md#the-vulkan-renderer)).
- **M2.8e Time.** Done: with Vulkan, the loop waits for no frame; the lead from the GPU's timestamps,
  the queue's priority a parameter
  ([ADR-0226](adr/0226-a-frame-is-given-to-the-gpu-and-ended-when-it-is-done.md),
  [measurements](measurements.md)). *Done when* M2.8a2's runs under load are made again on lavapipe,
  drawing off the loop weighed on them.
- **M2.8f What colour asks of the core.** Done: a group faded or rounded drawn as one picture; the
  blend target's curve and the luminance of 1.0
  ([ADR-0217](adr/0217-a-group-faded-or-rounded-one-picture-an-image-only-where-its-layers-overlap.md)).
  *Done when* a half-opaque window over its subsurface shows nothing it hides.
- **M2.9 Vulkan the default.** GLES, EGL and their globals removed. *Done when* the processor
  tier meets its budget, Yuna's own code allocates nothing a frame, and the start budget holds.
- **M2.10 Captures and the GPU's loss.** Readback off the loop; `wlr-screencopy` with dmabufs and
  damage; a captured window neither faded nor rounded (ADR-0218); the GPU lost on demand; amdgpu's
  hang of another device, an owner's run. *Done when* a capturing agent loses no frame against
  Stage 1's 6 % and a capture fails retryably on a loss.
- **M2.11 uwui hosted.** By the contract the owner validated on 2026-12-25
  ([SlimeEngine's ADR-0359](https://github.com/HoneySlatt/SlimeEngine/blob/main/docs/adr/0359-the-contract-between-uwui-and-yuna-the-gpu-lent-the-images-and-the-failures.md)).
  Its crate, stand-ins and cases come first, in uwui's repository (its Y1); then Yuna's side, here,
  with an ADR for what changes in ADR-0080, 0106 and 0135. *Done when* Yuna's side passes the
  contract's cases, alone and with uwui's.
- **M2.12 Seats and input**, designed on 2026-12-25 (ADR-0222 to ADR-0229): six milestones, after
  M2.14, on the owner's go; a and b may run together, the others follow.
  - **M2.12a The front.** Done, but for its timed run, on the owner's go: `yuna mcp` starts a Yuna
    for each seat (ADR-0227). *Done when* ten agents' Yunas meet their budgets.
  - **M2.12b The net.** Done: WLCS's `main`, patched (ADR-0229); today's behaviours as tests; the
    input's fuzz target, which M2.12d points at `yuna-seat`.
  - **M2.12c One seat per Yuna.** Several seats leave the core. *Done when* each test removed is
    listed.
  - **M2.12d The rules, beside.** `yuna-seat` and `yuna-input`, compared with Smithay's seat. *Done
    when* no test finds a difference outside a written list.
  - **M2.12e The seat wired.** Pointer, keyboard, grabs and virtual devices, at once. *Done when* a
    game frozen 10 s under an 8,000 Hz pointer keeps its connection, in a drag too.
  - **M2.12f The seat's rest.** A drag's icon, the late `XdndFinished`, the debt left. *Done when*
    each debt naming M2.12 is paid, or moved on the owner's go.
- **M2.13 xdg-shell and popups.** Yuna's own, on the boundary; reactive popups; menus across
  outputs. *Done when* Smithay's popup behaviours the debt lists are tests that pass.
- **M2.14 Selections and text.** Done, in Yuna's own code: the selections, data control hidden from
  sandboxes, the X11 bridge, text input (ADR-0219 to ADR-0221); D-Bus fuzzed weekly
  ([`fuzz/`](../fuzz/Cargo.toml)). *Done when* their stories and the D-Bus fuzz target run.
- **M2.15 The other protocols.** `linux-dmabuf` with a scanout tranche, `linux-drm-syncobj`,
  presentation, viewporter, fractional scale, activation, the captures' protocols; per-client
  budgets. *Done when* the damage flood scenario passes.
- **M2.16 The store, wired behind a switch.** Both stores built and tested in CI. *Done when*
  recorded request streams give the same results in both and memory a window meets its budget.
- **M2.17 The X11 manager, a task.** Its watchdog, bounds and restacking; its round trips
  answered without blocking, so that it runs inline on the manual clock, and the state thread no
  longer locks its inbox nor waits on its reap (ADR-0152), nor on a seat's init's answer
  (ADR-0177). *Done when* its debt's stories pass on
  the own core, the two retry stories without retrying.
- **M2.18a The programs contained.** Done: a namespace per seat, a tree where refused.
- **M2.18b Replies bounded.** Done: results given once, replies bounded in bytes; Codex's and
  OpenCode's stories wait ([debt](debt.md#the-mcp-server)).
- **M2.18c The buses.** Done: session buses; egui read; nothing awake at rest.
- **M2.18d The coordinates.** Done: units found or null (ADR-0195); Chromium woken; the
  accessibility job.
- **M2.19 The switch, and Smithay removed.** Yuna's store the default a week under agents' use;
  Smithay, its fork and `smithay-patches.md` removed. *Done when* no `State` shared by handlers
  remains, ADR-0139's gate scenarios pass, and 2a's gate review is done.

## Status

| Stage | Goal | Status |
|---|---|---|
| [1](history.md#stage-1--the-headless-core--01) | Agents and tests drive Yuna without a screen; every layout behaviour a test | Done, 0.1 |
| 2a | Yuna's own base, headless ([ROADMAP](ROADMAP.md)) | M2.1 to M2.8f, M2.12a, M2.12b, M2.14, M2.18a to M2.18d done |
| 2b, 2c | A desktop to log in to; the features | After 2a's gate |

## Ideas

- Chromium's wide pages, whose walks are cut at 3 s ([debt](debt.md#accessibility)): for the
  owner.
- Scripts inside Yuna, on events only, bounded in time; an effect governor that lightens the
  costliest effect near a frame's deadline; a replay capsule for agents, after M1.11
  ([ADR-0062](adr/0062-the-compositors-comfort-and-look.md)).
- Layout behaviours the owner uses in Umbriel and ADR-0005 does not list: maximize-to-edges
  (Mod+Alt+M) and per-window heights in a column (Mod+Ctrl+Shift+R, Mod+Shift+Minus/Equal).
- The RemoteDesktop and InputCapture portals, for remote control, which the owner wants without
  hurry, or a mouse shared between machines, with an indicator and a shortcut that stops them;
  whether it connects with nobody there is open ([ADR-0057](adr/0057-what-yuna-does-and-what-the-shell-does.md)).
- A settings application, apart from Hollow, on uwui, opened from its control centre: it sets
  Yuna through Yuna's commands or an include of its own, and is the first client of an
  output-management protocol ([ADR-0064](adr/0064-what-the-best-desktops-taught-yuna.md)).
- A command that sets one configuration key until the next reload, as `hyprctl keyword` does,
  beside variants ([ADR-0057](adr/0057-what-yuna-does-and-what-the-shell-does.md)).
- Directional focus that goes on to the next output at a strip's end (niri's `-or-monitor`
  actions).
- From Claude Code's run of M1.11: a window moved to an output by one call; a removed output's
  windows shown, or said hidden. (A click's result telling what it pressed: `pointer`'s result
  names the window under the pointer already, the newcomer test found.)

- A second Xwayland at scale 1 for games, on its own display, so that a game on an output of a
  smaller scale always draws at its mode ([ADR-0069](adr/0069-fullscreen-x11-games-gamescope-and-xwaylands-emulated-modes-kept.md)).
- Each of `yuna`'s entries in `crates/map.toml` naming its ADR, which the map's script checks
  exists, so that the check refuses an entry added without one.

## Known debt

In [`debt.md`](debt.md).
