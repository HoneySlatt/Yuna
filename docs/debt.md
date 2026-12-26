# Known debt

What is known to fall short, why it stays for now, and when it is paid. Each item is short; the
[PLAN](PLAN.md) links here. Paid items are removed. An item kept on purpose says "Kept:" and why.

An item about Smithay's own behaviour goes with Smithay at Stage 2a's gate, where Yuna's own core
replaces it ([ADR-0139](adr/0139-stage-2-in-three-gated-parts-2as-path-revised.md)). Each
of Smithay's own behaviours becomes a test in the milestone that replaces its module, so that the
replacement does not repeat it.
The owner placed every other item on 2026-11-19: in a milestone of Stage 2a
([ADR-0139](adr/0139-stage-2-in-three-gated-parts-2as-path-revised.md)), in Stage 2b, 2c or a
later stage, or as "Kept" ([audit](audits/2026-11-18-stage-1.md)). Each item, or its section's
head, names its place.

Smithay's facts here were read at upstream `8fd9fe0`, but where an item names `7ff0ede4`; the pin
moved to upstream `7ff0ede4` at M1.13 ([patches](smithay-patches.md)), and the others were not
read again.

## Smithay and the HDR prototype

- The HDR metadata's primaries are sent red, green, blue; that order is not checked against
  CTA-861-G (M1.3's prototype sent them so and the monitor showed HDR; Stage 5 checks the order).
- Smithay `8fd9fe0` stops reading a CRTC's properties at the first of `ACTIVE` and
  `VRR_ENABLED` (`State::current_state`), so one of the two is not read back. Yuna builds no
  Smithay DRM backend: its own, on drm-rs, comes at Stage 2b.
- Smithay's `DrmDevice`, dropped while active, commits back every property it read at opening,
  immutable ones and `DPMS` among them, which the kernel likely refuses: an exit may not give the
  previous state back.
- Smithay's connector property patch has debt to pay before main uses it
  ([patches](smithay-patches.md)).
- Smithay's `create_dmabuf` posts `invalid_dimensions` for a width or a height under 1, then goes
  on: with a height of 0, a plane's offset and stride added past `u32::MAX` panic in a debug
  build (`src/wayland/dmabuf/mod.rs`, `plane.offset + plane.stride`), which stops Yuna as any
  panic of its state, and wrap in a release build, where EGL then refuses the buffer. Seen with
  a test client, in a test not kept since it panics; its fix is a patch to the fork, not made
  yet.
- A client that resizes its `wl_shm` pool to 0 ends Yuna, with either renderer: Smithay posts the
  error, then goes on and panics (`src/wayland/shm/handlers.rs`). Its fix is a patch to the fork, not
  made yet ([#26](https://github.com/HoneySlatt/Yuna/issues/26)).

## The layout model

- A dwindle tree deeper than its space gives its last windows empty slots: they are asked 1 × 1
  and not drawn ([ADR-0020](adr/0020-the-layout-models-shape.md) left it to M1.4).
  Paid at Stage 2c: such a window floats, as Hyprland's does
  ([ADR-0141](adr/0141-a-dwindle-window-that-does-not-fit-floats.md)).
- "Float, then tile" on a workspace of 100 windows sits close to
  [ADR-0111](adr/0111-the-layout-models-shape-plain-ids-a-branch-per-seat-asked-and-committed-sizes.md)'s
  25 µs at the 99th percentile: met on a quiet machine at M1.7, 19.1 and 23.9 µs, missed under
  load, up to 32 µs at M1.4 and 25.4 µs at M1.7, main's code before M1.7 too
  ([measurements](measurements.md)). Met again at M1.13, 24.13 µs; callgrind gives 22.8 % of its
  instructions to hashing `WindowId`s with SipHash. M2.5 hashed the layout's maps with FxHash,
  23.5 % fewer instructions ([ADR-0160](adr/0160-the-layouts-maps-hashed-by-rustc-hash.md)). On
  the high tier's new desktop, 16.5 µs at most, on 2026-12-24: met with room there, not measured on
  a slower machine since.

## The headless compositor

- At a fractional scale, a client that draws at an integer buffer scale, rather than at its
  output's physical size through fractional scale and a viewport, is scaled when drawn: where its
  window geometry starts inside its surface, its right and bottom edges may blend up to one pixel
  of its margin ([Scale](ARCHITECTURE.md#scale)). Kept: such a client's pixels are scaled anyway.
- The lead's floor and margin, 2 ms and 1 ms, are KWin's, kept at M2.8e: shorter ones missed more
  frames of those recorded, at 1080p and 240 Hz ([measurements](measurements.md)). No 4K frame was
  recorded so. On llvmpipe, the lead sits at its cap, one period.
  [ADR-0076](adr/0076-input-to-present-read-by-mode.md)'s budget, no frame missed, is missed:
  0.4 to 0.9 % on llvmpipe at 1080p, 0 or 1 frame in 2,400 on the GPU at 4K; the lead that
  comes from the GPU's timestamps, with Vulkan, still missed 2 in 1,800 on lavapipe at 1080p on a
  quiet machine, and none on the GPU, the first two frames of a run apart. Each late frame is named by its record, `late` in MCP's `frames`
  ([ADR-0155](adr/0155-a-frames-identity-an-opaque-id-numbered-rings-and-a-frames-tool.md)); Paid
  at Stage 2b, on KMS, where the budget counts.
- `Compositor::advance`, which the tests use, may run virtual time ahead of real time, while
  [ADR-0118](adr/0118-frames-presentation-times-and-the-clock.md) says never while real clients
  are connected. Kept: MCP's `clock` refuses it, and in the tests every client is the test's own.
- No test covers `--gpu`, its dmabuf feedback and a GPU's dmabufs: CI has no GPU, and the tests
  never use it ([ADR-0123](adr/0123-the-headless-backend-virtual-outputs-llvmpipe-and-dmabufs.md)).
  With Vulkan, an agent runs `scripts/compare-devices.py` when the renderer changes; with GLES they
  were checked once, by hand, on the RX 6900 XT the machine then had
  ([measurements](measurements.md)). Kept: GLES goes at M2.9. On
  llvmpipe, a GPU client's dmabufs, Mesa's Vulkan's linear copies outside its video memory
  (`dmabuf.rs`), were checked once too, by hand: `gtk4-demo` on that GPU, through `yuna mcp`. How
  fast llvmpipe reads them is not measured: radv puts them in system memory the GPU writes
  combined, which the processor reads uncached. The stories check the feedback that leads such a
  client there, draw a client's dmabuf on llvmpipe from a sealed memfd, and refuse files llvmpipe
  cannot map and strides shorter than a row. No real application in CI uses `linux-dmabuf`: on
  llvmpipe, Mesa's clients on the processor draw through `wl_shm`.
- On llvmpipe, a GPU client that is not Mesa's may share a buffer in video memory the processor
  cannot map: the `dev_t` 0 of the feedback steers only clients that compare it with their GPU,
  as Mesa does, which the protocol tells them not to rely on
  ([ADR-0123](adr/0123-the-headless-backend-virtual-outputs-llvmpipe-and-dmabufs.md)).
  Yuna refuses such a buffer, which ends that client, all its windows with it, if it used
  `create_immed`. Chromium, by its source, binds version 4, logs an error for device 0, and uses
  `create_immed`; what Chromium, Firefox, VA-API's video decoders and NVIDIA's driver send is not
  verified. Paid at Stage 2a, M2.15 (the other protocols), with Yuna's own `linux-dmabuf`, under
  [ADR-0131](adr/0131-bounds-on-what-a-client-or-an-agent-may-ask.md)'s rule.
- On llvmpipe, `linux-dmabuf` offers no YUV format: a program that shares decoded video as YUV
  dmabufs must draw another way there. Offering them needs each plane's layout checked, as the
  one plane of an RGB format's is. Goes with Smithay's GLES renderer at Stage 2a, M2.9 (Vulkan the
  default), whose Vulkan renderer draws on lavapipe headless
  ([ADR-0106](adr/0106-vulkan-alone-and-uwui-hosted-for-what-yuna-draws.md)).
- On llvmpipe, Yuna's checks of each dmabuf cost, per plane, two maps and unmaps of its file and
  a few seeks, at its creation; not measured. Goes with Smithay's GLES renderer, at Stage 2a, M2.9
  (Vulkan the default).
- Mesa 26.2's llvmpipe never frees the buffer of a plane's size it allocates for a file it
  cannot map (`dri_sw_displaytarget_from_handle`). Yuna refuses such a file before the import;
  only a client that seals its file against writing while Mesa imports it reaches that path,
  and Yuna then refuses the buffer, but the size leaks each time. Goes with Smithay's GLES
  renderer, at Stage 2a, M2.9 (Vulkan the default).
- On llvmpipe, Yuna's default output, 3840 × 2160 at 240 Hz, does not hold its rate when the
  whole output changes at each frame: with two `vkcube` covering it, a frame takes about 7 ms,
  and Yuna draws 116 a second, keeping 8.7 to 8.8 of the desktop's 16 threads busy
  ([measurements](measurements.md)). The bar's budget for an agent's output, full rate while
  its programs draw, is missed there; `--gpu` holds it, as ADR-0123 foresaw. Stage 2a's renderer
  on the processor, lavapipe, holds a budget of its own
  ([ADR-0082](adr/0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md)
  item 26). Paid at Stage 2a, M2.9 (Vulkan the default), the processor tier's own budget
  ([ADR-0139](adr/0139-stage-2-in-three-gated-parts-2as-path-revised.md)).
- On llvmpipe, Smithay logs `Erroneous EGL call didn't set EGLError` once at start (seen since
  M1.4's B1); its cause is not read.
- Every output draws one background frame when it is created, even with no client. So does
  Vulkan. Kept: a capture of an empty output needs the frame; it costs one drawing an output.
- A panic of Yuna's state stops it through `_exit`, no destructor run
  ([ADR-0080](adr/0080-what-survives-a-failure-and-yunas-own-panics.md)): `yuna --headless`
  leaves its socket and its lock in `XDG_RUNTIME_DIR`, and its Xauthority folder beside them;
  the hook removes the X displays' locks and file sockets in `/tmp`, which name its pid. The next
  server takes the Wayland socket as stale by its lock, but the Xauthority folder of a socket
  name no later Yuna takes stays. The fatal path of `yuna --headless` has no test, its trigger
  being an MCP tool's: it was run by hand on Smithay's own panic when libEGL is missing. Taken up
  with the keeper that restarts Yuna, at Stage 2b.
- The development shell's `LD_LIBRARY_PATH` (libglvnd, for EGL) applies to every program run in
  it. Paid at Stage 2a, M2.9 (Vulkan the default), when EGL leaves and the Vulkan loader is
  linked.
- Without libEGL on its library path, `yuna --headless` panics inside Smithay `8fd9fe0`
  (`src/backend/egl/ffi.rs:154`) rather than reporting the error and exiting.
- A toplevel made again on a surface that kept its old buffer is mapped at its next commit, never
  configured; xdg-shell calls that its client's error, and wlroots refuses it. Yuna should end
  that client with a protocol error. Taken up with Yuna's own xdg-shell at Stage 2a, M2.13
  (xdg-shell and popups).
- A popup is placed when it is created and when it asks again; a reactive popup
  (`set_reactive`) is not placed again when its window moves or resizes. A popup of a window
  shown on no output is placed without constraint. Taken up with Yuna's own popups at Stage 2a,
  M2.13 (xdg-shell and popups).
- Smithay resets a popup's role when it commits without a buffer, its parent included, before
  Yuna sees the commit. Yuna dismisses that popup, but cannot let its client show it again: any
  later commit of it is a protocol error for its client (Smithay `8fd9fe0`,
  `src/wayland/shell/xdg/mod.rs:1974`), which xdg-shell does not ask. Clients destroy their
  popups rather than unmap them.
- A menu's surface that waits for a frame callback, given to a new menu of a hidden window, is not
  counted as waiting (`popup_created`, `crates/yuna/src/popups.rs`) until that menu's first commit,
  which every menu must make: no program is harmed. The tests' `check_windows` notices, once in
  seventeen whole runs of the tests at M2.12b
  (`random_requests_from_busy_starts_keep_yuna_up`: "hidden and waits for frame callbacks, but is
  not counted waiting"). Paid at Stage 2a, M2.13 (xdg-shell and popups), or before, by calling
  `hidden_window_may_wait` there.
- `MAX_POPUPS_PER_WINDOW` bounds the popups Yuna tracks on a window, not every `xdg_popup` a
  client keeps: Smithay lists every live one, dismissed or not, and walks that list, all clients
  together, when a popup is destroyed or asks a grab. A client that keeps thousands of dismissed
  popups slows those two requests for every client, until it destroys them.
- Smithay passes on only the activation tokens it keeps: a token used already, or pushed out by
  64 newer ones of its client, is ignored without marking its window urgent.
- Smithay `8fd9fe0` gives a surface the role it has again: a second `xdg_toplevel` or
  `xdg_popup` while the first lives, which xdg-shell forbids. Yuna refuses it itself, with
  `xdg_surface.already_constructed`; for a second `xdg_surface` on the surface, xdg-shell names
  `xdg_wm_base.role`, which Yuna cannot send: Smithay keeps the `xdg_wm_base` to itself.
- The owner's seat has no pointer headless, and takes no input: its clients' tokens and popup
  grabs carry a keyboard `enter` serial alone, and they start no drag. Its input comes with the
  desktop's libinput, at Stage 2b.
- The modal hint of `xdg-dialog-v1` is read but not used: a modal dialog does not yet keep its
  parent from the focus. Paid at Stage 2c.
- A sandbox engine shares its listening socket with Yuna (`security_context.rs`), and could make it
  block again and take a connection in the moment between Yuna's `fcntl` and its `accept`: Yuna's
  loop would wait there until another program connects. Linux has no accept that never waits on a
  shared socket. Kept: an engine is no sandboxed program, and already acts as the user.
- A Wayland drag's icon (`wl_drag_icon`) is dropped, and the cursors clients ask are recorded,
  not drawn: a capture shows neither, and a client asking cursors painted into its frames gets
  none. An X11 drag's icon is a menu, drawn. Touch has no drag: Yuna has no touch. Since M2.7b
  Yuna's scene lets the core mark cursors and drag icons, so that a capture leaves them out or not
  ([ADR-0199](adr/0199-captures-and-the-lock-in-the-scene-marks-a-filter-a-copy-and-the-roots-own-space.md));
  cursors are drawn from M2.10, with the captures, and a drag's icon from M2.12f (the seat's rest).
- A client's shared-memory pools and the descriptors they hold, its buffers' memory, a window's
  subsurfaces and a client's windows not yet mapped are unbounded: their protocols refuse only by
  ending the client. The owner kept them so on 2026-11-18, until Stage 2's core and its queue of
  pending commits bound them
  ([ADR-0131](adr/0131-bounds-on-what-a-client-or-an-agent-may-ask.md)). Their bounds and the
  behaviour past them are decided
  ([ADR-0164](adr/0164-the-bounds-of-the-queue-and-the-surfaces-a-merge-at-32-inert-objects.md)):
  modelled at M2.6 (the queue and the store, alone), paid when wired, at M2.16 (the store, wired
  behind a switch), the buffers' memory a client set then.
- The queue's worst cases at its bounds take about a frame at 240 Hz: a client gone with 4,096
  surfaces each holding 32 updates, 4.1 ms at the median and 4.7 at the longest, and a window
  destroyed whose held updates reach 1,023 children's full queues, 3.8 ms
  ([measurements](measurements.md)). Only a client gone wrong fills its queues so. Once M2.16 runs
  the store on the state thread, such a client can cost the other clients a frame. To weigh at
  Stage 2a, M2.16 (the store, wired behind a switch), where it runs there.
- A synchronised subsurface's state set without its own commit applies with its desynchronised
  parent's commit: Smithay's behaviour (`compositor/tree.rs:257` at `4b54d2f`), which Yuna's
  protocol modules follow
  ([ADR-0159](adr/0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md));
  wayland 1.26 applies only what the child committed
  ([ADR-0161](adr/0161-the-queue-of-commits-wayland-1-26s-content-update-graph.md)). And a
  synchronised subsurface whose parent is destroyed stays synchronised without a parent, so its
  commits never apply until it is attached again (`compositor/handlers.rs:549`), where Yuna's
  queue makes it a root
  ([ADR-0167](adr/0167-the-content-update-graph-where-the-text-is-silent-drops-and-merges.md)).
  Paid at Stage 2a, M2.16 (the store, wired behind a switch), on Yuna's side of the switch, and
  gone with Smithay at M2.19.
- A seat's 256 clients, all frozen, can make Yuna hold each one's outgoing buffer and the
  descriptors its events carry: up to 1 MiB each, some 256 MiB a seat
  ([ADR-0136](adr/0136-a-client-that-stops-reading-1-mib-and-its-motion-merged.md)). The owner
  accepted it until Stage 2a bounds it
  ([ADR-0147](adr/0147-a-seat-connects-256-clients-at-most.md)): M2.12e (the seat wired) knows
  which clients are congested, and M2.15 (the other protocols) brings per-client budgets. One
  program may still open 256 connections on each seat it reaches: a bound per process follows
  Stage 2's client identity
  ([ADR-0082](adr/0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md)
  item 15). The refusals past the bound are told an agent at most once a second, without a timer:
  those after the last told wait for a later refusal, and are not told if none comes, which a test
  holds (`mcp.rs`). Paid at
  Stage 2a, M2.12e (the seat wired), with the departures MCP names.
- One commit of a window whose subsurfaces are synchronised in a deep chain costs Smithay a linear
  search of its transaction at each level (`transaction.rs:119`, `tree.rs:267` and `:277`, at
  `7ff0ede4`), about
  the cube of the chain's depth: such a commit took 0.14 to 0.30 s for a chain of 1,000 in
  release, 1.0 to 1.7 s for 2,000, on a disturbed machine, most of it Smithay's
  ([measurements](measurements.md)). Yuna's own share grows with the depth, and, while
  commits of its client wait for their drawing, with the depth times their number, 512 at most.
- Smithay keeps a record of every seat it made and offers no way to drop one: each seat closed
  leaves its record, without keyboard or pointer, until Yuna stops. An agent that makes and
  closes seats without end grows it.
- A pointer is moved onto what is under it after each arrangement, not when a surface changes
  its input region or a popup opens under it between arrangements. Taken up with Yuna's own seats
  and input at Stage 2a, M2.12e (the seat wired).
- An offer of a selection stays readable after its client loses the focus, where
  `wl_data_device` ends it. Kept: a program that pastes while its window loses the focus pastes
  what it showed, and it reads only what it was offered (`selection/protocol.rs`).
- The bound on a failing renderer's log is tested on `FailedDrawings` alone: no test makes a
  drawing fail (`frames.rs`, `State::draw`), which needs a renderer a test can break. Stage 2a,
  M2.10 (captures and the GPU's loss), loses the GPU on demand
  ([ADR-0082](adr/0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md)
  item 22).
- On the manual clock, removed outputs' and closed seats' globals wait until the clock is
  stepped 10 s. Kept: only a test that makes and removes many and never steps the clock keeps
  them all, disabled.
- A client's capture whose read fails warns at the first refresh of its output's run of
  failures, then logs at the debug level until a refresh reads every client's capture of that
  output (`FailedCopies`, `capture.rs`): runs are kept by output, not by capture session, so a
  failing region read beside the whole output read alone at other refreshes begins a run, and a
  warning, each time. No test makes a read fail. Stage 2a, M2.10 (captures and the GPU's loss),
  loses the GPU on demand (ADR-0082 item 22).
- After `outputs configure` shrinks an output, the pointer keeps its logical place, as after an
  output's removal: it may sit on no output until it moves
  ([ADR-0090](adr/0090-an-outputs-mode-and-scale-changed-whole-through-mcp.md)). Taken up with
  Yuna's own seats and input at Stage 2a, M2.12e (the seat wired).
- The seat's faults below are Smithay's, or come from how Yuna uses it. The story named holds each,
  and changes with it: all are in `input_net_more.rs`, the drag's in `drags.rs`. Paid at Stage 2a,
  M2.12e (the seat wired):
  - while a button is held outside its window, `Compositor::pointer` and MCP give the window
    pressed, but the place in the window under the pointer, or none
    (`a_pointer_held_outside_its_window_is_described_in_another`);
  - a button that two devices hold is released by the first that lets it go, where a key waits for
    both (`a_button_held_twice_is_released_by_the_first`);
  - two `wl_pointer`s of one program, bound below version 8, share the parts of a wheel's step: the
    first is told no step, the second a whole one at each half
    (`two_older_pointers_of_a_program_share_the_parts_of_a_step`);
  - a window moved from under a pointer that holds its button is told places from where it was
    (`a_window_that_moves_under_a_held_button_is_told_its_place_in_it`);
  - a menu's grab that ends otherwise than by a press gives the pointer back without the `frame`
    that ends its `enter` or its motion, until the next event
    (`a_menu_closed_by_its_program_gives_the_pointer_back`);
  - a submenu that takes its grab with its menu's serial has the keyboard pass by the window, and a
    menu opened on it with that serial is refused
    (`a_submenu_takes_its_grab_with_its_menus_serial`);
  - a menu takes a grab over one that asked for none, which xdg-shell makes an error
    (`a_menu_takes_a_grab_over_one_without`);
  - a virtual keyboard without a keymap that locks a group leaves it locked when it goes
    (`a_virtual_keyboards_group_outlives_it`);
  - a program that dies while its button is held leaves the next window a release without its press
    (`a_program_that_dies_frees_the_pointer_its_button_held`);
  - a cursor shape the protocol does not know is ignored, which cursor-shape-v1 makes an error
    (`an_unknown_cursor_shape_is_ignored`);
  - a drag whose source is destroyed over a Wayland window goes on, and drops what no one can read,
    where it ends over an X11 window (`a_drag_ends_when_its_source_goes`).

## Colours

- A client may make any number of `color-management-v1` feedback objects: each is a map entry,
  made and dropped in constant time, which Yuna checks after every arrangement. Kept: the
  protocol has no graceful refusal, wayland-server bounds no count of objects, and a cap per
  client would end the client ([ADR-0047](adr/0047-color-management-v1-kwins-list.md)).
- An HDR output's captures show its clients' values unconverted: nothing is drawn in its
  colours until Stage 5 ([ADR-0128](adr/0128-hdr-virtual-outputs-and-when-colour-is-chosen.md)).
- `wp_presentation` is version 2 in wayland-protocols 0.32.13: the `variable_rate` flag of
  version 3, which tells a client its output runs under VRR, cannot be sent yet. Paid at Stage 4,
  with games' VRR, once wayland-protocols has version 3.

## VRR

What the emulation does not reproduce of the owner's monitor, from its two traces
([ADR-0119](adr/0119-emulated-vrr-as-amdgpu-and-the-owners-monitor-do.md)); to take up at Stage
4, with games' VRR:

- After the panel's own refresh, when no frame came for 1/48 s, the monitor holds a new frame 7
  to 12 ms more; the emulation shows it a vertical blank later, or at the shortest refresh's end.
  About 6 % of the traces' frames.
- After a perturbation, BTR's count of refreshes may differ: at 25 fps, 41 % of the frames are
  counted wrong, 34 % with more refreshes than the monitor shows, the emulation keeping 4 where
  the monitor goes back to 3.
- A change that brings no buffer, a subsurface moved or restacked or a viewport changed alone,
  is paced as if nothing were new: it may show up to a shortest refresh later than the monitor
  would show it.
- `freesync.c`'s workaround that holds the top rate after flips close to a vertical update, and
  its writes of the refresh's range deferred to a worker, are not emulated.
- The kernel's commit path sometimes shows a frame 0.9 ms after its submission rather than 0.5;
  the emulation always takes the vertical blank, 461 µs.

## Text input

- What an enabled text field tells of itself, its surrounding text, its cursor's rectangle and its
  content type, is read off the wire and left: nothing in Yuna reads them. The input method of
  Stage 2c will.
- The owner's seat has no input method: a real one, `input-method-v2`, comes at Stage 2c.

## Keyboard layouts

- A change of an agent's layout compiles XKB's files and reads the keymap's keys on the state
  thread, which answers no client meanwhile: 2.8 ms in the middle in release, 5.1 ms at most
  for four layouts with 14 group options, and 11.1 ms in a debug build
  ([measurements](measurements.md#m111--a-keyboard-layouts-change-2026-11-18)). Smithay
  compiles it a second time, which goes at Stage 2a, M2.12e (the seat wired). The rest is kept, and
  measured again at Stage 2b
  ([ADR-0224](adr/0224-keyboards-that-share-a-keymap-share-a-state-compiled-on-the-state-thread.md)).
- `type` reads the keys again at each call from a state other than the plain one, such as Num
  Lock or Caps Lock on: 0.2 to 0.5 ms more a call in release (measurements). A cache by state
  would keep them. Paid at Stage 2a, M2.12f (the seat's rest), by a cache by state.
- `type` never holds a key that reaches a group only while held, such as `grp:switch`'s Right
  Alt: it locks groups alone. Every keymap of the evdev rules has the layout key `<I592>`,
  which locks the next group (`inet(evdev)` in xkeyboard-config 2.49). X11 never gets that key, but
  an X11 program that asked for XKB, as every toolkit does, reads the right group with each letter
  (`an_x11_window_reads_a_group_locked_by_a_key_x11_has_not`); one that did not is told none. Kept.
- `type` sends what no key types through a keymap of its own, whose keys start from Escape's: with
  Escape held, or 1 for the second such character, the program is told that key pressed again, then
  released, while the agent holds it still. The fuzz target `input` found it, and
  `a_character_no_key_types_presses_a_held_escape_again` holds it. Paid at Stage 2a, M2.12e (the
  seat wired), where Yuna sends the keymap and its keys itself.

## Captures

- `wlr-screencopy` frames are `wl_shm` alone, their damage the whole frame: a tool that asks a
  dmabuf, or reads the damage to copy less, gets none
  ([ADR-0121](adr/0121-captures-what-is-seen-at-the-logical-size.md)). Paid at Stage 2a, M2.10
  (captures and the GPU's loss), which rewrites the protocol.
- Smithay `8fd9fe0` asks a session's buffer constraints (`capture_constraints`) without naming
  its client: a client of another seat is told that output's size and formats before Yuna stops
  its session. It learns no more than that output's `wl_output` tells it already.
- Smithay `8fd9fe0` ignores what `ext-image-copy-capture-v1` calls protocol errors: a buffer
  attached or damaged after `capture`, a damage of no area, a second `capture`; a `capture`
  without a buffer fails the frame rather than end the client with `no_buffer`. Fixing it needs
  a patch to Smithay.
- Smithay `8fd9fe0`'s `Frame::success` sends no damage for `None`, which its documentation calls
  full damage: Yuna gives the whole buffer as damage on every frame. No frame tells less, so a
  recorder copies every pixel each time.
- A capture's copy holds the main thread while the renderer reads its pixels back, at the
  refresh: 4 ms at 4K on the GPU, up to 39 ms; 47 ms on llvmpipe. An agent that captures without
  pause costs its output 6 % of its frames on the GPU, 37 % on llvmpipe at 4K
  ([measurements](measurements.md)): the full rate of an agent's output is missed meanwhile, and
  on the desktop a capture would cost a game frames. A readback into a buffer the GPU fills
  while the loop goes on, read at a later refresh, would free it. Paid at Stage 2a, M2.10 (captures
  and the GPU's loss), by Yuna's Vulkan renderer, whose acceptance includes it (ROADMAP), the owner chose on
  2026-11-18; the same measure compares the two. A client's frame copies the whole output once a
  refresh for all the sessions that wait on it, 16 at most.
- An agent's capture is refused past 8,000 pixels a side once its pixels are read, not when it
  is asked: one readback wasted, one capture of a seat at a time. Paid at Stage 2a, M2.10, with the
  readback off the loop.
- On a manual clock, a capture copied has no time limit until the clock reaches its frame's
  boundary. Kept: the agent advances it.
- An agent's capture of a 4K output takes 68 to 79 ms to encode in a release build, on its own
  thread, and about 1.2 s in a debug build, as the tests run; a logical image, its pixels
  averaged first, takes longer than a physical one. Kept: it runs on its own thread and costs no
  frame.
- Every client of `yuna --headless` may capture its seat's outputs without being asked; consent
  comes with the share picker at Stage 2c
  ([ADR-0121](adr/0121-captures-what-is-seen-at-the-logical-size.md)).
- A capture waiting on an output whose size or scale changes fails, an agent's with a reason, an
  `ext-image-copy-capture-v1` frame as `unknown` rather than `buffer_constraints`, after its
  session is told its new size. Kept: the client asks again either way. A frame whose buffer is
  larger than the new size is not refused.
- `png` and `flate2` build two versions of `miniz_oxide`, 0.8 and 0.9, until `png` moves to 0.9:
  looked at again when the crates are raised, at each field watch.

## The rest auditor

- The rest auditor's command is the start option `--rest-audit` until Hollow's interface,
  `yuna-ipc`, at Stage 2c, as the owner chose
  ([ADR-0096](adr/0096-a-rest-auditor-naming-what-wakes-yuna-or-makes-it-draw.md)).
- An X11 program is named by its process, through XRes, only while it has a window Yuna knows:
  the X11 manager's events of no window, selections and drags, are its seat's alone, and a
  program whose process XRes cannot tell is named without one. Its draws are its seat's
  Xwayland's, the one Wayland client of every X11 program. Kept: what is shown of an X11 program
  is its windows'; revisited when the X11 manager becomes a task, at Stage 2a, M2.17.
- Damage is not followed by client: a commit counts among a frame's causes when it brought a
  buffer, whatever part of the frame it damaged. Kept: the frame record names each commit's
  window, and damage is per output, in Smithay's tracker and in the scene's lists; looked at again
  at Stage 2a, M2.9, once the scene alone draws.
- Each client costs Yuna a second descriptor, so a seat's socket runs out of descriptors at about
  half the clients it did. A client whose second descriptor cannot be made is served unnamed,
  counted among the unnamed wakes. Kept: the limit is raised at start; the pidfd taken at accept
  is closed before the client is served
  ([ADR-0156](adr/0156-a-clients-pidfd-at-accept-its-life-read-by-poll.md)), so it adds none.
- `rest`'s programs are those remembered: one forgotten in a window, past 128 or with its seat,
  is not listed, its wakes counted in the sources. A client's program is found as a departure's
  is ([below](#the-mcp-server)), once, in the round that accepted it, and kept with the client
  ([ADR-0156](adr/0156-a-clients-pidfd-at-accept-its-life-read-by-poll.md)): a client still
  names its program once the program is forgotten. Kept: only a program that ended is forgotten,
  and its wakes stay counted in the sources.
- The log of each second runs on real time, a manual clock's too. A Yuna that stops within a
  second does not log it. Kept: it is a log for people; `rest` reads the counters.

## The MCP server

- Claude Code 2.1.318 ran the done-when's story through `yuna mcp` alone
  ([measurements](measurements.md)). Codex and OpenCode have not: Codex 0.174.0 needs an OpenAI
  account the owner does not have now, and OpenCode 2.5.0's free models refused every request on
  2026-12-14 ("Free usage limit reached"). What is checked instead
  ([survey](survey.md#the-clients-on-the-wire)): Codex's requests, as it was seen sending them,
  replayed by `tests/mcp.rs`; OpenCode connected to `yuna mcp` and listed its 14 tools. Not
  checked: how each client's model reads the results, a capture's image above all. Kept until a
  model is available, by the owner's choice of 2026-12-14: the story is then run as M1.11's,
  OpenCode with `codemode` off and every tool but `yuna_*` denied.
- A `yuna mcp` killed by SIGKILL leaves its seats' folders of sockets and logs, up to 45 MiB each,
  in `XDG_RUNTIME_DIR` until the next `yuna mcp` starts there and sweeps them; its seats' homes,
  bounded by the disk alone, stay in `TMPDIR` until a `yuna mcp` starts with the same `TMPDIR`. A
  seat's Yuna that is killed, aborts, overflows its stack or panics inside its panic hook leaves its
  own too, no hook running then, or none to its end: the front, which lives on, sweeps them. The
  programs, the Xwayland and the buses' daemons of a Yuna that ends so end with it, by their seats'
  inits and their parent-death signals
  ([ADR-0174](adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md)); a panic of
  its state ends them and removes the folders
  ([ADR-0080](adr/0080-what-survives-a-failure-and-yunas-own-panics.md)). Kept: no process is left
  to remove a folder once Yuna is killed, and the next start sweeps every folder that no living Yuna
  holds, one a crash cut as it was made included (`mcp/programs/folder.rs`).
- A Yuna started with one of its standard streams closed (`2>&-`) may give that number to a
  socket: Xwayland and a seat's dbus-daemon, which take their descriptors above 2, are then
  refused their start with `InvalidInput`, where before they got the wrong descriptor silently.
  Kept: an MCP client gives its server all three; a program started without them fails loudly.
- The sweep removes a folder of a `yuna mcp`'s name that holds neither lock, its own nor its
  lock file's: a Yuna older than the lock files that still runs, from before M1.11, would lose
  its folder; so would a Yuna of the build before M2.18a, caught in the instant between its
  half-made folder's `mkdir` and its lock file's creation, which then fails to start. Kept: such
  builds are not run beside today's for long, and without it a folder that no lock holds would
  never be removed. On NFS, a directory's `flock` may be refused: the lock file alone decides
  there, so that a half-made folder whose lock file was never made is not swept.
- Stopping waits in each seat's Yuna, all of them at once, for the init's answer to the ending
  signal, up to 5 s, then its end, up to 2 s in namespace mode and 6 s in tree mode, before the
  programs' 2 s of grace and 1 s of SIGKILL: past 10 s the front kills that Yuna, which ends its
  programs; past 5 s for a seat's `close`, which answers within 3 s only while its init answers at
  once. An MCP client may kill Yuna sooner (Claude Code does after 0.5 s), which ends the programs
  all the same. A seat's init that does not answer within 5 s ends every program of its seat. Paid
  at Stage 2a, M2.17
  ([ADR-0177](adr/0177-a-seats-init-answered-on-the-state-thread-until-m2-17.md)).
- In tree mode, where the kernel refuses a seat's namespaces (Ubuntu's AppArmor, Docker's
  seccomp, Flatpak), a seat's init SIGKILLed, or ended by the OOM killer, at the same moment as
  Yuna leaves its programs running, unless their guardians live to end them; the programs see the
  machine's `/proc`, a setuid program elevates, and a program's `kill -9 -1` reaches every
  process of the user's, Yuna, its MCP client and the user's session included. Kept: ADR-0174
  states it; namespace mode closes it, and each program's `containment` says which applies.
- The front counts the captures in flight by the calls it waits for: a capture cancelled is no
  longer counted, though its seat's Yuna may still encode it. An agent that cancels again and again
  has each seat's own bound alone, one more than its encoders. Kept: only a client that captures and
  cancels on many seats at once meets it, and a count that follows the encoders would need a message
  of its own between a Yuna and the front.
- `windows` pages by window id, 128 windows a page at most, but a call that gives neither
  `after` nor `limit` lists every window of its seat up to the 1 MiB its text takes at most,
  where it stops and gives `next`
  ([ADR-0179](adr/0179-replies-bounded-in-bytes-reserved-at-a-calls-start.md)): past a few
  hundred windows, its reply passes Claude Code's 25,000 tokens of tool output. Such a call has
  the compositor describe every window of the seat that matches, those past the cut included. A
  page describes its own windows alone since M2.6c, but still reads every window's state, in one
  walk of the layout (`shell.rs`, `describe_windows_pages`): ADR-0183's "a page costs its windows
  alone" holds for the descriptions, not that walk, which a layout that reads one window's state
  without a search would end (M2.13). Kept: the tool's description says that such a call passes
  an agent's limit past a few hundred windows, where a reply stops and how to read on, and an
  agent that expects many windows pages.
- `windows` with `colour` gives each window's colours whole, one entry for each of its surfaces
  that declared them, with no cap: the cut by bytes stops only between windows, so one window
  whose client made very many colour-managed surfaces, its subsurfaces having no bound, can pass
  the 7 MiB a reply may take alone
  ([ADR-0179](adr/0179-replies-bounded-in-bytes-reserved-at-a-calls-start.md)). The reply is
  then replaced by the backstop's failure, whose message names `colour` among the ways to ask
  less. A `windows` call that waited reserved 1 MiB for its answer: one such window past it makes
  the answer pass its reservation, which is replaced by a failure that names `colour` too, and
  logged as a warning (`tools/reservations.rs`, `reserved_line`). Kept: the client makes its own
  surfaces, and a call without `colour` lists its window.
- `workspaces` answers every action with the seat's workspaces, which stop before the one that
  would take the reply's text past 1 MiB: past some 560 workspaces named with 256 control
  characters, or some 17,000 of one-character names, those after the cut are counted in
  `left_out_workspaces`, and no argument lists them
  ([ADR-0179](adr/0179-replies-bounded-in-bytes-reserved-at-a-calls-start.md)). Kept: the number
  of workspaces has no bound yet ([the IPC socket](#the-ipc-socket)), and `windows` names each
  window's workspace.
- A seat whose agent forgets it keeps its programs until Yuna stops: there is no lease. Kept: each
  agent's `yuna mcp` ends with its MCP client.
- A closed seat's programs are forgotten with their logs: an agent reads a log, through
  `spawn log`, before it closes the seat. Kept: the contract is written.
- Once its program has written more than 1.25 MiB, a log's file holds its newest bytes in a
  ring: `spawn log` reads them in order, the file's path does not. `spawn log`'s text is lossy
  UTF-8 cut at byte offsets: a character split by `max_bytes` shows as replacement characters,
  its first bytes at the read's end and the rest at the next read's start. The cut by a reply's
  size falls on a character's edge, at the text's end, or at its start for a read of the newest
  bytes ([ADR-0179](adr/0179-replies-bounded-in-bytes-reserved-at-a-calls-start.md)). Kept: `from`
  and `to` are byte offsets, which a read from `to` follows without skipping or repeating a byte.
- Every reply is written once, as its line (`tools/bounds.rs`, `bounded_line`;
  `ToolResult::into_line`), then copied into the output queue (`ipc/lines.rs`,
  `OutputQueue::push_line`, shared with the IPC socket): a capture's 5 MB once more. Kept: the
  queue is the IPC socket's too; one that took the line's own buffer when it is empty would save
  the copy.
- `spawn list` describes each program's log by its path, in Yuna's `XDG_RUNTIME_DIR`: a folder
  whose path nears Linux's 4 KiB of control characters, the user's own, would make 128
  programs of 4 KiB commands of control characters pass the 7 MiB a reply may take, and
  `spawn list` would fail, saying so. Kept: the folder is the user's own setting; under a test's
  folder, those 128 programs took 3.7 MB.
- `events` tells what the compositor builds from marks at its change points
  ([ADR-0153](adr/0153-one-event-stream-marks-at-the-change-mcps-log-per-seat-the-bound.md)),
  reading the windows marked alone. What stays:
  - A change point that does not mark tells its fact late, or never. The oracle test
    (`crates/yuna/tests/headless/event_stream.rs`) finds the marks its random steps reach; X11
    windows' are not among them, their texts and unresponsiveness tested by their own stories
    alone. Kept: each core that replaces today's state (M2.13 to M2.17) keeps the oracle.
  - A window that opens and closes before a build is read at its close: one whose client left
    first is told opened without its process id, and an X11 window destroyed before it was
    unmapped, or whose Xwayland ended, without its texts. A change of a window's process id
    after it opened is not told. Kept: the window is told, which it was not before.
  - The marks hold what changed since the last build, the windows opened and closed meanwhile
    with their texts among them: the MCP server builds at each round's end, so that they hold
    one round's; a library caller that watches the events and never takes them keeps them
    growing (`Compositor::watch_events`). Kept: the caller's choice.
  - A seat with no output arranges nothing, since an arrangement runs at an output's refresh: a
    window's place waits until an output comes, and the last `window_placed` may name an output
    removed. The comparison before did the same. Kept: `windows` and `output_removed` say it.
- An event's title, application id or workspace's name is cut to 512 bytes, at a character's
  boundary, and the reads cut them alike (ADR-0182): a change past the cut is not told. Kept: an
  event holds 1 KiB of text at most (`yuna_ipc::MAX_EVENT_TEXT`), and once read its line, those
  texts escaped, 6.3 KB at the very worst; a seat's log some 7.7 MB at the very worst, about 0.4 MB
  in practice (`ipc/log.rs`).
- An event read keeps its texts twice: as they came, from which its line was written, and escaped
  in its line, up to 1 KiB more an event than the line alone (`ipc/log.rs`). Kept: the line is
  written when first read, so that an event no reader reads costs no JSON, and dropping the texts
  then would need the log's readers to hold it mutably.
- After any arrangement while a reader watches the events, every window told fullscreen, on every
  seat, is read again with `Layout::window`, whose cost grows with its workspace's windows, and
  every window told minimised that the layout says is back (`events.rs`,
  `mark_states_others_change`): no change point names a fullscreen another window ended, nor a
  window brought back by focusing. Kept: in use, one game window; a layout that reports the
  windows whose state an operation changed would end it, with the layout's work at M2.13.
- A client's program is the one whose tree its process is in, as its seat's init tells in the
  round that accepted it
  ([ADR-0174](adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md)); a
  process in no seat is resolved, as before, from the processes above it when Yuna accepted it,
  or its process group. The peer's pidfd, taken at the accept and polled once the lineage is
  read, fixes the client's own process
  ([ADR-0156](adr/0156-a-clients-pidfd-at-accept-its-life-read-by-poll.md),
  [ADR-0082](adr/0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md) item
  15). What stays inexact: the init is asked once the round's dispatch has ended, so a client
  that exited meanwhile, its pid taken by another, would be named by that process's tree; each
  parent above a client in no seat may have been replaced while Yuna read; a client whose
  process exited before the accept has no program, whatever the kernel answers, one not yet
  reaped included; a kernel before Linux 6.5 refuses the pidfd, and the walk alone is kept,
  marked inexact, where a peer reaped before the accept whose pid another process took gives
  that process's lineage; and an X11 client keeps the pid XRes gives, which may be stale. Kept:
  ADR-0156 states these limits.
- Yuna keeps no protocol trace of a client: wayland-rs has none, and a fork for it was not
  taken. `WAYLAND_DEBUG=client` is the client's own, in its log, for clients on libwayland or
  wayland-rs, set before the program starts. Kept: the client's own trace is enough; Stage 2a's parity
  checks compare clients' traces.
- `slow` paces a program on real time: a manual clock does not, so a slowed program makes a
  manual-clock run depend on the machine's timing. Kept (the owner's choice, 2026-12-13): no
  clock of Yuna's makes a program's own speed exact; `spawn slow`'s description says so.
- A frozen program that is sent events is cut off once the 1 MiB Yuna keeps for its connection
  and its socket's buffer are full (`CLIENT_BUFFER_BYTES`): within a few keyboard `type`s of
  4,096 characters, and within 5 to 7 s of a pointer moving at 8,000 Hz over it
  ([measurements](measurements.md)). Its windows close, and MCP tells it `closed`, as a client that
  left. Paid at Stage 2a, M2.12e (the seat wired): a congested client is owed the seat's state, not
  its events, so that motion never ends it, and its departure is named
  ([ADR-0223](adr/0223-the-seats-rules-a-pure-crate-and-one-input-chain.md)).
- A program forgotten past the 128 remembered once its own process ended, while a process it
  left runs, keeps its tree's place among the 64 that run at once, and no call can name it: its
  tree ends when it ends, or when its seat closes. A process left by a guardian killed directly,
  by `kill -9` of its pid or by the OOM killer, stays in its seat under no program, counted
  nowhere, until it ends or its seat closes. Kept: a program is forgotten once its own process
  ends, so that a client keeps its forgotten program's name (`tests/mcp.rs`); a guardian is
  killed only from inside its seat.
- The state thread waits for a seat's init's answer: at `spawn start`, `stop`, `freeze`, `thaw`,
  `slow`'s first continue, a seat's closing and Yuna's stop, `ANSWER_BOUND` (5 s) at most each,
  the guardian's walks of a tree 2 s at most; and for the init's start at a seat's first `spawn`,
  5 s at most, twice the first time the kernel refuses the namespaces. A walk reads the tree
  through each process's `children` files, and a signal's last walk the whole of `/proc`, the
  machine's in tree mode, since a `children` file may skip a process as its siblings end
  (`yuna-process`'s `tree.rs`); a slowed program's steps read the `children` files alone. On a
  kernel built without them (`CONFIG_PROC_CHILDREN`), every walk reads the whole of `/proc`, and
  a slowed program's stops come late. Paid at Stage 2a, M2.17, where the inits' answers are read
  in Yuna's loop ([ADR-0177](adr/0177-a-seats-init-answered-on-the-state-thread-until-m2-17.md)).
- A panic of Yuna's state waits `END_GRACE` before SIGKILL whenever a seat has an init, its
  programs ended or not: the inits and the guardians ignore SIGTERM, and the panic hook, given no
  state, cannot tell them from a program that ignores it. Kept: the fatal path stays within its
  bound, `END_GRACE` + `KILL_WAIT`, as ADR-0080 says.
- The programs' logs and runtime folders are deleted when Yuna stops: an agent reads them
  before it closes Yuna's input. Kept: they are throwaway by design.
- A call that may wait reserves its answer's worst line when it starts, 1 MiB for a `windows`,
  `events`, `rest` or `accessibility` wait whose answer most often takes a few KB, so that 31 of
  them fill the 32 MiB that may be reserved, and a 32nd is refused at once, its reason given, though
  64 calls may wait; 64 wait only when most reserve little, a `clipboard get` of a few bytes or a
  `spawn` waiting for its seat's bus
  ([ADR-0179](adr/0179-replies-bounded-in-bytes-reserved-at-a-calls-start.md)). Kept: the owner's
  choice; agents run a few waits at once, and a reservation that fits each answer exactly would
  make a call fail or succeed by its timing alone.
- A seat's closing reserves its answer, 65,876 bytes with an id of one digit, and is never
  refused, even past the 32 MiB that may be reserved. Those that wait for a program's tree are
  64 at most, the trees that run at once; those that wait only for their seat's accessibility
  daemon, or for processes no program holds, are bounded by time alone, each answered within 3 s
  (`END_GRACE` and `KILL_WAIT`) once its seat's init answers: an agent that closes seats faster
  holds 65,876 bytes more for each (`tools/reservations.rs`, `MAX_PROMISED`). Kept: a refusal
  would leave a closed seat's processes without their last SIGKILL
  ([ADR-0179](adr/0179-replies-bounded-in-bytes-reserved-at-a-calls-start.md)).
- `clipboard set` takes 256 KiB of text, a quarter of a request's line (`MAX_LINE`, 1 MiB), so
  that any text but control characters fits it once escaped as JSON; a text of control
  characters, 6 bytes each once escaped, may still pass the line, which ends the connection
  rather than refusing the call. Kept: the 256 KiB is
  [ADR-0101](adr/0101-an-agents-clipboard-through-mcp.md)'s decision.
- `clipboard get` lists a client's first 64 MIME types of 255 bytes at most, those X11 is
  offered: a longer type is not listed, and cannot be named. Kept: these are
  [ADR-0091](adr/0091-the-clipboard-between-x11-and-wayland-who-reads-and-its-bounds.md)'s bounds.
- `clipboard get`'s data is held whole until it is answered: up to `max_bytes`, 1 MiB, and one
  byte more, in a buffer that never grows past them (`clipboard.rs`, `append_within`). Each read
  reserves four times `max_bytes` for its answer, so that the reads waiting hold 8 MiB of data at
  most beside the 32 MiB reserved. Kept: the answer gives the data whole, and is made once it has
  all come.
- A `clipboard get` of the agent's own text, answered at once, is refused all the same while 64
  calls wait, or while its reservation would pass the 32 MiB reserved: the bounds are checked
  before Yuna knows who holds the selection, so that no program is asked for data in vain. Kept:
  the bounds are checked before any program is asked.
- A `clipboard get` of a Wayland program that closes its pipe at once answers empty data, as a
  paste would: nothing tells a refusal from an empty copy. Kept: Wayland gives a source no way to
  refuse.
- Yuna's writes of an agent's text, and the transfers between X11 and Wayland, are bounded per
  seat, not per program: 8 at once, each ended after 5 s without progress. A Wayland client that
  starts 8 reads and never drains them holds every other program's paste of the agent's text, or
  of X11 data, up to that limit, at a time; an X11 program that starts 8 requests, the same for
  X11. It is one seat and one user's programs. An offer a client keeps keeps the text it offered,
  256 KiB at most, until the client destroys it. Paid at Stage 2a, M2.15 (the other protocols), with
  per-client budgets
  ([ADR-0082](adr/0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md) item
  15).

## The IPC socket

- No event tells where a workspace stands in its output's list, nor where a window stands in its
  workspace: the oracles compare both as sets (`events.rs`). Kept: telling a position would tell
  again every workspace after one removed; paid if a reader needs the order, with Hollow's
  interface (Stage 2c).
- The number of workspaces has no bound: an agent may add them without end, by name, each one
  more entry in what the events told and one more read at each build that compares them. Kept:
  no bound is decided (ADR-0131 bounds a name's bytes alone); bounded with the configuration's
  workspaces (Stage 2b).
- A build that compares the workspaces reads every output's (`Layout::workspaces`), each
  workspace's windows' ids copied and unused, however few changed: after a command that may add,
  rename or empty one, an output added or removed, a window closed on an unnamed workspace not
  last told shown, or an output that shows another (`events.rs`). Kept: the layout gives no
  lighter read; one comes with the layout's work at M2.13.
- A subscription's state and pages wait until no arrangement is pending (`ipc/server.rs`): a
  seat with no output never arranges, so its subscriber gets no state until an output comes, and
  a client that changes the layout after every refresh holds it back as long. Kept: an agent's
  seat always has an output, and the wait keeps a page from mixing a window's new workspace with
  its old place; revisited at Stage 2a, M2.9, once the scene alone draws.
- An idle connection keeps its place among the socket's 64 for as long as it stays open: a
  program that leaks 64 connections locks every other one out, told `too_many_connections`, until
  it closes them or ends. `yuna msg` has no time limit on a reply: a Yuna that stops answering
  holds it until it is killed. Kept: the socket is the user's own, and no consumer leaks or
  waits yet; taken up with Hollow's interface (Stage 2c), which keeps connections open.
- The socket's mode, 0600, is set by its path after `bind` (`ipc/server.rs`, `bind`): a program
  of the same user that swaps the file in the runtime folder, mode 0700, between the two calls
  makes `chmod` change its file instead, and the socket keeps the mode the umask gave it. Kept:
  another user cannot reach the folder, and each connection's user is checked all the same;
  bound under a umask of its own when the socket moves to the keeper (M2.19).
- No `Refusal` for adding or removing an output on a display, which ADR-0183 promises: every
  output is virtual today. Paid with the first display backend (Stage 2b).
- ADR-0180's "a command added cannot compile without its wire form" holds as a lint, not the
  compiler: `Command` is `#[non_exhaustive]` outside `yuna-ipc`, so `command_kind`'s exhaustive
  match is clippy's `wildcard_enum_match_arm`, and a new kind's example in `socket.json` is asked
  by the contract's test. Kept: Rust gives no stable lint for the missing variants of another
  crate's enum.
- A subscription naming an event kind an older Yuna does not know is answered `invalid_value`, and
  `yuna msg` compares no protocols then, as it does for `unknown_command`. A request giving `kind`
  twice runs the last. Kept: no consumer subscribes by kinds a Yuna may lack yet; paid with the
  next kind added.
- A subscriber of a seat with more than 1,024 windows, slower than its events, may fall off the
  log while its state's pages go out, and be sent `missed` and the state again, round after round,
  as long as the events come faster than it reads (`ipc/server.rs`). Kept: inherent to ADR-0182's
  log; no such seat or reader yet.

## Accessibility

- Tested: GTK 4.24 on Wayland; Qt 6.12 on Wayland and on X11 at scale 1.5; GTK 3.24 on Wayland
  and X11, Chromium 159 on Wayland and X11 and egui 0.37 (accesskit_unix 0.24.1) on Wayland, each
  clicked right at scales 1 and 1.5, Chromium and egui in the accessibility job
  ([ADR-0195](adr/0195-accessibilitys-rectangles-units-found-from-the-window-node-none-without-its-extents.md),
  [ADR-0192](adr/0192-accessibilitys-real-programs-gtk-3-in-the-shell-chromium-and-egui-in-a-job-of-their-own.md)).
  Untested: Firefox, Electron, Java, and Brave and VS Code, the owner's. Kept: tested when an
  owner's program needs it.
- A node on a surface of its own, a GTK 4 popover or a menu in a window of its own, is placed as
  its toolkit counts it from its window: untested. Kept: tested when an owner's program needs it.
- Yuna registers no event listener, so that GTK, Qt and the ATK bridge send nothing (AccessKit
  sends its events all the same): a waiting call walks the trees
  again when a client commits, an application embeds, and every second, rather than when a tree
  changes. A walk makes three calls a node; the ATK bridge's `Collection.GetMatches`, which
  would search Firefox's and Chromium's large trees on their side, is not used. Kept: programs send
  nothing while none listens.
- Yuna's registry sets no application's `Id` and sends no `ChildrenChanged`: an assistive program
  other than Yuna on a seat's bus would not see applications come and go. Kept: no other assistive
  program runs on agents' buses.
- egui's AccessKit sends its tree's change signals with no listener asked: the accessibility
  daemon wakes when an egui tree changes, though not once it is still
  ([measurements](measurements.md#m218c--the-buses-at-rest-2026-12-14)). Kept: the rest budget
  holds with it, counted in the accessibility job beside Chromium and a stopped program.
- A program said not answering is asked nothing until a message comes from it, and nothing asks
  it to send one: a program that answered every call but one whose reply was lost (refused by a
  daemon whose queue to Yuna was full, say) would stay not answering until it leaves the bus. No
  such loss is seen: a Chromium page of 9,000 buttons, whose every walk is cut at its deadline,
  answers its stuck calls and is walked again (`a_wide_chromium_page_loses_no_reply`). Kept: a
  way back would change ADR-0190 and goes to the owner.
- A Chromium program whose wake could not be sent, Yuna's connection to its bus failing at that
  moment, is never asked again: its pages stay off for its life, and no note says so. Kept: a
  send fails only as the bus ends, which ends the program's bus too.
- A walk of a Chromium page of some 9,000 nodes is cut at its application's 3 s deadline, every
  time, on the Steam Deck: with its web content on from the page's load (ADR-0196), a walk read
  some 200 nodes, the page's own none, under a load average of 9 to 15
  (`a_wide_chromium_page_loses_no_reply`); one of some 3,000 nodes is read whole. A walk makes
  three calls a node and does not use `Collection.GetMatches`, which would search on Chromium's
  side. Not planned: the owner decides whether and when ([PLAN](PLAN.md#ideas)).
- The wakes of a seat's session bus are named as the accessibility bus's in the rest audit
  (`accessibility_bus`, `accessibility_daemon`, `accessibility_address`, `accessibility_start`,
  `accessibility_log`): the two buses share their sources' names (`crate::rest::Source`). Kept:
  both serve accessibility alone, and a wake names its seat.
- A Flatpak program's connection is its D-Bus proxy's, whose process is not the program's: its
  nodes would get no window. Kept: no agent runs a Flatpak program.

## Motion

- Leaving an unnamed workspace whose last window closed shows the workspace focused without
  sliding: the layout removes the empty one left in the same operation, so no switch starts from
  it. Paid at Stage 2c, with motion's polish.
- A fade holds one special workspace: a second shown while the first fades out replaces it at
  once, the first vanishing rather than fading out, and the new one fades in from 0. Paid at Stage
  2c, with motion's polish.
- On llvmpipe at 1080p, motion misses more than half its frames, against 1.9 % still: Yuna's
  main thread takes 2.7 ms a frame in motion against 1.0 ms, and clients in view draw on the
  CPU beside llvmpipe ([measurements](measurements.md)). The cause is not isolated; the GPU at
  4K misses none. Stage 2a's renderer on the processor, lavapipe, holds a budget of its own
  (ADR-0082 item 26). Paid at Stage 2a, M2.9 (Vulkan the default), the processor tier.
- A motion wholly outside an output (a column off the view widening) keeps that output
  refreshing until it ends, drawing nothing new, about 80 refreshes at 240 Hz. Paid at Stage 2a,
  M2.9 (Vulkan the default): the scene draws nothing, so nothing refreshes.
- `SpringParams::time_to_rest` and `Motion::set_settings` have no caller but tests: the 1.5 s
  refusal of [ADR-0053](adr/0053-springs-in-closed-form-keeping-their-velocity.md) comes with the
  configuration file at Stage 2b, settings changed live at Stage 2c.
- A failed drawing of a motion's last frame is drawn again at the next boundary; no test covers
  it, since a drawing cannot be made to fail headless. Stage 2a, M2.10 (captures and the GPU's
  loss), loses the GPU on demand (ADR-0082 item 22).
- On a VRR output, a motion that starts after a pause shows its second frame about 12 ms after
  its first, amdgpu's insertion of refreshes after a pause, as `vrr.rs` emulates it; then every
  shortest refresh. Kept: it is what amdgpu does, and the desktop runs at a fixed rate
  ([ADR-0014](adr/0014-vrr-without-flicker.md)), so it matters for motion on agents' VRR outputs
  only.

## The owner's other projects

- `crates/yuna/tests/consumers.rs` loads uwui's `measure.py` with its check that no game runs
  answering none, and puts on the `PATH` a `sway` and a `swaymsg` that fail, which `--display`
  checks for and never runs. Kept: a later `measure.py` that runs either in `--display` fails the
  test, as it should, and needs the test changed.
- A virtual keyboard with its own keymap switches its seat's keyboard to it at each of its keys,
  and Yuna's own keys switch it back: an agent's `keyboard` tool and a virtual keyboard used in
  turn send a keymap to the focused client at each change, and the group the agent locked is lost
  (`a_keymap_starts_in_its_first_group`). A seat's keyboard has one state for all its devices: a
  virtual keyboard's Caps Lock makes Yuna's own keys capitals while it lives, where wlroots keeps a
  state for each keyboard. Its modifiers are released when it goes. Paid at Stage 2a, M2.12e (the
  seat wired): a state for each keymap in use
  ([ADR-0224](adr/0224-keyboards-that-share-a-keymap-share-a-state-compiled-on-the-state-thread.md)).
- `scripts/test-check.sh` runs by hand, after a change of `check.sh` or before a release, not in
  CI. Kept: it takes about as long as the check twice.
- Opium's weekly job builds Opium from its Nix package uncached: 29 minutes on GitHub's runner
  at its first run, 2026-11-19, and the test's step 12 minutes, its build included. It turns off the AppArmor rule of the runner's
  Ubuntu that keeps an unprivileged user from a network namespace, on that throwaway machine
  alone. Opium, built from its own nixpkgs, loads the development shell's Mesa, which holds while
  that Mesa needs no newer glibc than Opium's nixpkgs gives (`tests/opium.rs`). Kept: it is weekly,
  off the push's path.
- SlimeEngine's windowed lifecycle test, which the SlimeEngine workflow runs in Yuna, judges by the
  clock and fails now and then: a frame that says 17 ms where 117 were measured, 100 too many each
  time, or frames slower than it allows. It did three times on GitHub on 2026-12-24, then passed
  on the same commit. On the owner's desktop, on two or four of its processors, it failed 4 runs of
  54 with the `yuna` from before M2.8c and none of 54 with M2.8c's. Where the 100 ms come from is
  not known. The repair is SlimeEngine's, put to the owner; until then such a failure is read before
  it is run again.

## WLCS

What WLCS's runs against Yuna found: 1.8.1 at M2.3
([ADR-0149](adr/0149-wlcs-nixpkgs-1-8-1-a-shim-on-the-interface-every-tests-outcome-expected.md)),
then its `main`, patched, at M2.12b
([ADR-0229](adr/0229-wlcs-its-main-branch-pinned-its-windows-patched-to-wait-for-their-first-configure.md)).
Each failing test is `fail` in [`expected.txt`](../crates/yuna-wlcs/expected.txt). Each item is
paid in the milestone that rewrites its module, which turns its tests to `pass`.

**WLCS's own limits.**

- **Touch.** Yuna has no touch. WLCS's 207 tests that touch are *unsupported*. Paid when touch input
  comes. No stage plans it yet: the ROADMAP names the Steam Deck's touch only as an idea.
- **Buffers before the first configure.** WLCS attaches a buffer before the first configure, which
  xdg-shell forbids, and Yuna, through Smithay, refuses it. Yuna's patch of WLCS repairs the two
  places that blinded the pointer's and the popups' tests; two others stay, by the owner's choice.
  They fail the tests that map a window again (`*_unmapped_and_remapped`, but two, below) and those
  of the interactive move and resize (`XdgToplevelStableTest`). Looked at again at Stage 2c, with
  Yuna's interactive move.
- **Popups: a serial Yuna refuses.** Four tests ask a grab with their last serial, a button's
  release. xdg-shell names the press of a button or of a key; Yuna takes the keyboard's `enter` too,
  and no release (`*popup_gets_done_event*`, `*popups_get_done_events*`,
  `grabbed_popup_gets_keyboard_focus`, `does_not_get_popup_done_event_before_button_press`). Kept.
- **Popups: two expectations.** `popup_can_be_repositioned` wants the popup moved before its client
  commits; `popup_gives_up_pointer_focus_when_gone` wants a `leave` for a surface its client
  destroyed. Kept: the protocols ask neither.
- **Drags and the clipboard.** `data_device_receives_drop_when_button_released_over_target_surface`
  wants a drop on a target that accepted nothing;
  `data_copied_into_clipboard_is_the_same_as_data_pasted_from_clipboard` wants a program that reads
  the clipboard through ext-data-control not to be told of the selection it sets itself. Kept:
  `wl_data_device` cancels the first, and ext-data-control tells each device every selection.
- **A window placed by its corner** (`input_seen_by_subsurface_after_parent_unmapped_and_remapped/8`
  and `/10`). It sets no geometry, then a subsurface goes beyond its left edge. Its corner is its
  whole tree's, and stays where it was put, as xdg-shell says; WLCS counts from the main surface.
  Kept.
- **`XdgToplevelStableTest.wm_capabilities_are_sent`** never commits its surface, and wants the
  capabilities at the toplevel's creation. Yuna sends them
  ([ADR-0173](adr/0173-the-window-managers-capabilities-fullscreen-and-maximise-not-yet-minimise.md))
  with the first configure, as xdg-shell allows. Kept.
- **`ShmTest.create_buffer_with_unknown_format_is_an_error`** sends a stride of 0 with its unknown
  format, and gets the stride's error, checked first. Kept: either error is true.
- **`XdgDecorationV1Test.destroying_toplevel_before_decoration_throws_orphaned`** expects the
  `orphaned` error on the decoration manager. It belongs to the decoration's own interface, where
  Yuna raises it. Kept: WLCS's expectation looks wrong.

**Yuna's behaviours it found.** These were read from WLCS's failures and sources; their causes in
Yuna's code were not traced, but where one is named.

- **Parts outside the window's rectangle take no pointer**: a subsurface that goes beyond its parent,
  and what is drawn outside the window geometry, such as a shadow's margin. `State::hit_test`
  (`crates/yuna/src/input.rs`) looks inside the rectangle alone. These are
  `*_dragged_off_surface/6`, `input_hits_parent_after_falling_through_subsurface/6` and eight of
  `RegionSurfaceInputCombinations`: the ten pass once it looks past it. Paid at M2.12e (the seat
  wired). `subsurface_extends_parent_input_region` still fails then, by its subsurface's position
  (below).
- **A popup anchored to a rectangle of no size** is refused by Smithay, where xdg-shell allows it
  (`XdgPopupTest.zero_size_anchor_rect_stable`). Paid at M2.13 (xdg-shell and popups).
- **Popups whose parent moves** (`XdgPopupTest.when_parent_surface_is_moved_*`): the tests move it by
  hand, which Yuna has not. Paid at Stage 2c, with the interactive move.
- **A drag tells nothing before the pointer's first motion after its start**, where the program under
  a still pointer should be told it enters (`data_offer_advertises_source_mime_type`). Paid at
  M2.12e.
- **A cursor's surface may be given another role**
  (`a_cursor_surface_cannot_be_given_a_different_role`). Paid at M2.12e.
- **Subsurfaces.** These are the `*Subsurfaces/Subsurface*Test` tests.
  - A desynchronised subsurface's position is applied at its own commit, not its parent's
    (`subsurface_extends_parent_input_region` among others).
  - `place_above` and `place_below` do not change which surface the pointer hits.
  - A surface that moves under a still pointer is not entered again.
  - The buffer a synchronised subsurface's newer commit replaces before its parent's is not released
    then.
  - `wl_surface.set_buffer_transform` takes a value that is no transform (`SurfaceTest`).
  - Paid at M2.16 (the store, wired behind a switch), which moves the surfaces' own state: M2.5's
    boundary moved the protocol modules' state alone
    ([ADR-0159](adr/0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md)).
- **xdg-shell.** These are `XdgSurfaceStableTest`, `XdgToplevelStableTest` and
  `XdgToplevelStableConfigurationTest`.
  - `get_xdg_surface` on a surface with a role or a buffer raises no error.
  - A wrong `ack_configure` ends its client with `xdg_wm_base`'s error, not `xdg_surface`'s; one
    sent before any configure, with `not_constructed`, not `invalid_serial`.
  - A buffer attached before the configure errors at the commit rather than at once.
  - A window unmapped and mapped again opens as a new one, centred.
  - Paid at M2.13 (xdg-shell and popups).
- **The WLCS seat's windows cannot maximise**, since floating windows do not:
  the four tests of `XdgToplevelStableConfigurationTest` that maximise fail. Kept: the seat opens its
  windows floating by the owner's choice (ADR-0149).
- **Selections.** A selection set with serial 0 by a client without the keyboard is not offered to
  the focused client (`CopyCutPaste`, `PrimarySelection`,
  `copy_from_primary_selection_client_reaches_clipboard`). WLCS says its test works only "while Mir
  fails to validate the serial". Kept: the owner's rule
  ([ADR-0219](adr/0219-who-sets-a-selection-the-keyboard-or-a-later-action.md)).
- **Viewporter, fractional scale and decorations.**
  - A second viewport or fractional scale on one surface raises its error on `wl_surface`, not on
    its manager.
  - A source rectangle out of the buffer, or a source of fractional size with no destination,
    raises nothing.
  - xdg-decoration's `set_mode` and `unset_mode` are answered with no configure; the two tests that
    make a decoration again stop there. A decoration asked of version 1 after a buffer raises no
    error.
  - Paid at M2.15 (the other protocols).
- **Captures** (`ExtImageCopyCaptureTest`). A frame asked without a buffer raises no error; one of the
  wrong size, and a second one after damage, are never answered in the tests' time; a cursor's
  session tells no place and no image. Paid at M2.10 (captures and the GPU's loss).
- **wlr-virtual-pointer.** Its events reach the client without the virtual pointer's `frame`
  (`VirtualPointerV1Test.if_frame_is_not_sent_client_sees_no_events`). Paid at M2.12e (the
  seat wired).

**The module and its runner.**

- **Log noise.** Every compositor start logs Smithay's
  `Erroneous EGL call didn't set EGLError` at warn, once a test. Paid with Smithay's renderer, at
  M2.9 (Vulkan the default).
- **A test leaving `pass` is checked by review alone.** ADR-0149 makes it a commit of its own
  that cites the owner's go or an ADR; `wlcs record --merge` names each one against the file it
  replaces, but no check compares `expected.txt` with the push before, as the parity script does
  its baseline's moves. Paid when a test first leaves `pass`, or at Stage 2a's gate review.
- **A second copy of a test helper.** `yuna-bench`'s `ends_with_its_thread`
  (`src/wlcs/running.rs`) copies `crates/yuna/tests/common/dies_with_test.rs`, because
  `yuna-bench` depends on nothing of Yuna's (ADR-0075). Kept while the two crates share no crate
  below them.

## Tests and examples

- `yuna-bench`'s test `jobs_run_their_batches_at_once` tells that three batches run together by
  their time, under 2 s where one after another takes 3: on a machine whose processor or disk other
  builds fill it takes 3 to 11 s, and `scripts/check.sh` fails, as on 2026-12-24. So did, once, the
  same day, `a_process_that_never_stops_printing_meets_the_deadline_too`, its run ended before its
  tests were listed. Paid when the WLCS runner's code is next touched, by checking that the three
  batches overlap rather than their time, and by a deadline that starts once the tests are listed.
- A move of the parity baseline whose check fails, or is cancelled, has no repair path: a move is
  never changed or dropped, a second move to the same commit is refused, and a move to another
  commit is checked only against the failed one. Its repair, moving back to the old baseline first
  or rewriting history, is the owner's decision when it first happens. Paid at the baseline's
  first move: M2.2 made none, its 1 MiB moving no figure; the next foreseen is M2.9 (Vulkan the
  default).
- The parity script's `parity` job takes 18 to 29 minutes on GitHub's runner, over the method's bar
  of 20 for a CI job, in 4 of M2.2's 8 runs; its thresholds come from the desktop's spreads alone,
  and every run on the runner from M2.1 to M2.8e passed ([measurements](measurements.md)). A figure
  called worse has the job build and run the push before too: on 2026-12-25, five scenarios so
  called took one run past the job's 40-minute timeout, its report lost. The runs take most of it: a
  side's build takes 1.4 to 2 minutes, so caching the baseline's build would save about 2. A push
  that moves the baseline also builds and runs the old baseline, about 13 minutes more: some 42 on
  the slowest runner seen, past the job's 40-minute timeout. How to keep a move's push inside it is
  put to the owner before the first move. Paid before the baseline's first move: M2.2 made none; the
  next foreseen is M2.9 (Vulkan the default).
- The parity script's timed tier has no control for a frame's CPU time (`spin-draw` moves it 3 %
  against 4 % in `partial`), the GPU tier's memory or the soak; inside `agent-headless` the other
  programs' GPU load cannot be read, so a timed case on the GPU is void unless asked by hand. Paid
  at Stage 2a, M2.9 (Vulkan the default): the tier draws with GLES until then, and M2.8e (time), first
  named here, measured Vulkan with runs of its own ([measurements](measurements.md)).
- About one start in thirty of `yuna mcp` on llvmpipe at 4K takes 95 to 101 ms to `seat create`'s
  reply, against a median of 88, on a quiet machine with a full `TMPDIR`; why is not known. ADR-0100's
  budget is judged on an empty `TMPDIR` (the owner's choice, 2026-11-21), where the longest of 20
  was 82.6 to 96.0 ms. To look into by a timed run at the owner's go, now that each wake is
  named and each frame recorded (M2.4d); followed by Stage 2a, M2.18a (the programs contained).
- The parity script has no scenario for popups, X11 windows, captures or subsurfaces; the held
  captures (`captures_held/`) hold how they look, not what they cost. Paid before the milestones
  that rewrite them: subsurfaces at M2.16 (the store, wired), X11 windows at M2.9 (Vulkan the
  default), captures at M2.10, popups at M2.13.
- The parity script's "allocations a frame through Yuna's binary" counts the blocks whose stack,
  within DHAT's 12 frames, passes through Yuna's binary, Mesa's allocations called from Yuna
  included; ADR-0140's target needs the innermost frame outside the allocator. Paid at
  Stage 2a, M2.9 (Vulkan the default), whose target it is.
- Two X11 stories absorb a race between the manager's thread and the story by retrying:
  `a_surface_committed_after_its_windows_serial_is_paired_with_it` (three tries, a 500 ms sleep)
  and the managers' burst in `x11_bounds.rs` (up to eight). Paid at Stage 2a, M2.17 (the X11 manager, a
  task), where the manager runs inline; no clock removes a race between threads
  ([ADR-0152](adr/0152-the-table-of-tasks-one-spawner-the-x11-manager-inline-at-m2-17.md)).
- `yuna mcp`'s start is measured on the desktop alone: the laptop and the lowest machine are not,
  and no budget holds with programs open
  ([ADR-0100](adr/0100-the-budgets-of-yuna-mcp-at-their-conditions.md)). Paid at Stage 2b, with
  the owner's runs on the laptop.
- Yuna's own code allocates on every frame: 83 allocations and 404 KiB on a still frame, 91 and 390
  KiB in motion, none at rest, measured by heaptrack on llvmpipe at 1080p; half are vectors rebuilt
  in the elements' path ([ADR-0140](adr/0140-rust-1-100s-features-what-yuna-takes.md)). The target
  is none on a still or a moving frame, checked by DHAT in the parity script (ADR-0143). Paid at Stage 2a,
  M2.9 (Vulkan the default).
- The parity script's "context switches at rest" is not free of the machine's load, though its
  threshold rests on a spread of 0: on 2026-12-24, beside other builds, 4 runs of 17 read 3 in
  place of 2, the pinned baseline's `idle` among them, and the verdict was "worse". Repeated 7
  times, 42 runs of 42 read 2, on both sides. Such a verdict is measured again with `--repeat`
  before it is believed; the threshold stays. Paid at M2.9, which moves the baseline.
- The parity script leaves one allocation out of the heap's growth a frame: Mesa's table of GL fences,
  which grows once, by 352 bytes, in the longer run alone at some runs and not others, and had CI
  refuse `3a5413b`, then `54f0953` twice ([measurements](measurements.md)). The owner chose so on
  2026-12-25. Every other byte is judged, the fences themselves among them. `FENCE_TABLE`
  (`crates/yuna-bench/src/parity/valgrind.rs`) goes at M2.9, with GLES.

## XWayland

- X11 acknowledges no configure: after a change of mode or `SetFloatingSize` asks an X11 window
  a size, its next commit is taken as the answer (`xwayland/windows.rs`,
  `x11_answer_size_asked`), even one Xwayland sent at the old size before it took the new one.
  The window is then placed at the old size until its next commit, at the size X11 was
  configured to, which it follows. `_NET_WM_SYNC_REQUEST` would name the answering commit; taken
  up with the X11 manager's task at Stage 2a, M2.17.
- A hidden X11 window keeps the `_NET_WM_STATE_MAXIMIZED` it was told while shown, though its
  fullscreen state follows the layout while it is hidden (`xwayland/windows.rs`, `tell_x11`). The
  rule came from a lookup's cost, gone since M2.5. Kept: telling it live is a change of
  behaviour no story asks for yet; decided with the X11 manager's task at Stage 2a, M2.17.
- An X11 application that does not scale itself (xterm, xeyes, Motif) is small on outputs at
  XWayland's scale: drawing it at one X11 pixel per logical unit needs a per-application rule
  ([ADR-0124](adr/0124-x11-windows-across-outputs-of-different-scales.md)). Wine's programs are
  small the same way unless their prefix's DPI is 96 × S: Wine reads its registry's `LogPixels`,
  not `Xft.dpi` (`wine reg add "HKCU\Control Panel\Desktop" /v LogPixels /t REG_DWORD /d 144`
  at 1.5). Paid at Stage 2c, with the rules per application.
- Drags between X11 and Wayland programs
  ([ADR-0102](adr/0102-drag-and-drop-between-x11-and-wayland-a-drag-session-beside-smithays-grabs.md))
  were run with one real toolkit, Qt, on X11 and on Wayland. GTK 3 and 4, Chromium and Electron,
  Java and Wine were not: their sources are read, not run. Chromium's X11 source takes as its
  target only a window with a `WM_NAME` and `XdndAware` 5 or more (its `window_cache.cc` and
  `x11_drag_drop_client.cc`, read on 2026-11-18): the proxy window has both. Kept: checked when one
  of them is first needed.
- On the manual clock, the X11 manager's transfers and drags run on the time Yuna sends it at
  each round's end, not on Yuna's clock itself: a stamp the manager takes from an X11 event or a
  pipe may lag Yuna's time by the advances whose time it has not taken yet, one most often,
  never ahead; Yuna's commands run at the time they were sent with. A time limit an advance
  passes takes effect once the manager's thread has run, after the advance returns, at the time
  the advance reached rather than at its own (ADR-0152). Paid at Stage 2a, M2.17 (the X11
  manager, a task), where the manager runs inline.
- Three races of an X11 drag are left, Yuna's loop never waiting for the manager's thread; the
  owner kept them, the second on 2026-11-18 and all three on 2026-11-19, against holding the
  release until the manager confirms
  ([drag_session.rs](../crates/yuna/src/xwayland/drag_session.rs)):
  - released onto a Wayland window in the round of its last motion, the source may look for its
    target before the manager has mapped the proxy, find the X11 window under the pointer,
    hidden or covered, and drop there: about 1 in 12 at rest with the tests' source, likely more
    with real toolkits. Such a drop is refused, never given to the Wayland window;
  - released onto an X11 window in the round it came over it, the source may still find the proxy,
    and the drop is lost: Yuna repeats the motion once the proxy is hidden, but the release
    reached the source first (1 drop in 20 lost before that repeat, none in 80 after, at M1.12's
    closing review);
  - a press that reaches Xwayland before the manager has unmapped the proxy, in the round of the
    motion over an X11 window that hid it, goes to the proxy: MCP's `click` given a place does
    that.

  A hand gives the manager the time; MCP's `pointer` given a place moves and presses or releases
  in one round. A passive grab on the proxy that replays the press was tried and not finished.
  Kept: the owner's choice; looked at again at Stage 2a, M2.17, with Yuna's own X11 window
  manager.
- Two stories of `x11_drags.rs` fail at times on a loaded machine: 5 runs of the module in 60, four
  at once, on 2026-12-26. In
  `an_x11_drag_released_onto_a_wayland_window_never_drops_into_a_hidden_window_idle` no program finds
  the proxy within 5 s of the release; in `an_x11_to_x11_drag_is_left_to_x11` the source never sees
  its press. Likely of the same cause as the races above, not confirmed. Paid at Stage 2a, M2.17 (the
  X11 manager, a task).
- After an X11 drag dropped on a Wayland window, as after any press, motion and release, the
  pointer's focus stays on the pressed window until the next motion: Smithay's grab of a held
  button does not look again at its end. A click without a motion then reaches the pressed
  window, not the one under the pointer. Yuna looks again after a Wayland drag's grab only. MCP's
  answer to the release that ends a Wayland drop on an X11 window names no window, being made
  before the round's end. Paid at Stage 2a: the focus at M2.12e (the seat wired), with Yuna's own
  grabs, MCP's answer at M2.12f (the seat's rest).
- An X11 source's `XdndDrop` that reaches the manager after Yuna gave the drag up, 5 s after the
  release, gets no `XdndFinished`: the source waits for its own time limit. Paid at Stage 2a,
  M2.12f (the seat's rest), with Yuna's own drags.
- A drag out of a menu that holds a popup grab, an entry of a bookmarks' menu, is refused: the
  pointer's grab is the menu's, and keeps the serial it opened with. Taking the pointer from that
  grab would leave the menu open with nothing to close it. Paid at Stage 2a, M2.12e (the seat
  wired), where Yuna's own grabs both start from the serials the seat sent.
- A drag refused is logged, and its source told nothing: a program may wait for its end. The owner
  chose on 2026-12-25 that it be told `cancelled`, as a refused copy is (ADR-0219); a test holds
  today's silence (`selection.rs`) and changes with it. Paid at Stage 2a, M2.12e (the seat wired),
  with Yuna's own grabs.
- `finish` on an offer of a selection is ignored, where `wl_data_offer` makes it an error; a source's
  `target` may name a type it never offered, as its target said it. No toolkit is known to do
  either. Kept.
- No test holds four paths of the selections: a device of a seat that is gone told `finished`, a
  sandbox committed on a seat just removed, X11's `COMPOUND_TEXT` read as Latin-1, and a Wayland copy
  that crosses an X11 one, a race no test can order yet. To test when one of them is next changed.
- A Wayland drag released over an X11 window relies on the order in which Smithay's drag grab
  ends its source and then calls its handler; a story holds it.
- Between X11 and Wayland, the targets `MULTIPLE`, `SAVE_TARGETS` and `DELETE` are refused: an
  X11 clipboard manager cannot keep a Wayland selection after its source goes, and nothing asks
  several targets at once of Yuna yet. Kept: nothing asks them.
- X11's `COMPOUND_TEXT`, given for a text target, is read as Latin-1, as a title's is: the other
  character sets it may switch to come out wrong. Kept: every program that writes them offers
  `UTF8_STRING`, which Yuna reads first.
- An X11 owner that lost its selection, then exits mid-transfer, ends its transfers only at the
  time limit, 5 s: XFixes tells of a client gone only while it owns the selection. Kept: XFixes
  tells no more.
- The bound on the MIME types made known to X11, 4,096 (`MAX_X11_MIME_ATOMS`), is the seat's, not
  each program's: one that offers thousands of invented types keeps the others from offering X11 a
  type it never saw, until Xwayland starts again. Paid at Stage 2a, M2.15 (the other protocols),
  with per-client budgets.
- An X11 requestor window the manager does not follow, given a Wayland selection through INCR,
  keeps the manager's `PropertyChange` mask for its life: its property changes wake the manager,
  which leaves them. Kept: the wakes are harmless.
- No X11 keyboard grab (`xwayland-keyboard-grab`): a virtual machine's viewer cannot take every
  key, until Stage 2c, with the keyboard shortcuts' inhibitor
  ([ADR-0066](adr/0066-yunas-own-x11-window-manager-on-x11rb.md), [ROADMAP](ROADMAP.md)).
- On llvmpipe, Yuna's resident set grows by 37 to 50 MiB while an Xwayland with one small window
  runs, and keeps about 20 MiB once it has ended; on the GPU, less than 1 MiB. Not live data:
  heaptrack finds 30 KB more live heap. It is likely, by its size, the freed llvmpipe texture of
  the X11 window's buffer, whose pages glibc keeps; why glibc keeps them when told to trim at every
  free is open ([measurements](measurements.md#stage-2s-opening-design-2026-11-19)). Paid at Stage
  2a, M2.9 (Vulkan the default), when that path leaves with GLES.
- On llvmpipe, Xwayland runs without GLX: Mesa's GLX for Xwayland loads the machine's own drivers
  and opens a display node (`/dev/dri/card*`), which agents never take. X11 programs drawing
  through GLX (Wine's OpenGL among them) need `--gpu`, where Xwayland opened only the render
  node (checked on 2026-11-14 with the cards hidden, `glxinfo` on the GPU). Kept for headless
  agents on llvmpipe; the desktop at Stage 2b owns its display device and keeps GLX.
- An X11 menu drawn with a window keeps its offset from that window as it was when the menu was
  placed, so that it slides with the window. If the window moves while the menu stays open, X11
  still has the menu at its own place: a click on the window where X11 has the menu goes to the
  root, as Xwayland picks the window under the pointer through X11's stacking. Toolkits close
  their menus when their window moves. Paid at Stage 2c, with interactive moves.
- A menu over a fullscreen game in an emulated mode is placed by its offset in X11 pixels, not
  scaled by the viewport Xwayland gives the game's surface. Paid at Stage 4, with games.
- A menu drawn with no window enters no output (`wl_surface.enter`): Xwayland's surfaces have one
  scale, which outputs do not change. Kept: nothing reads it for X11 yet; revisited at Stage 2a,
  M2.13 (xdg-shell and popups).
- A menu drawn with its window is drawn only on the outputs its window overlaps: one overflowing
  onto the next output is cut there, as an xdg popup is. Paid at Stage 2a, M2.13 (xdg-shell and
  popups), with xdg popups', in Yuna's own scene.
- A menu past its own client's 64 waits for its next map or commit; one past its Xwayland's 256
  shows once another of that Xwayland goes, lowest in X11's stacking first: one program can delay
  another's menus, never for good
  ([ADR-0131](adr/0131-bounds-on-what-a-client-or-an-agent-may-ask.md)). Kept: it is ADR-0131's
  rule.
- No reparenting (`xwayland/manager/mod.rs`): Yuna draws no frames, so a window stays a child of
  the root. Java's AWT waits for a reparenting manager unless it runs with
  `_JAVA_AWT_WM_NONREPARENTING=1`; its windows otherwise stay blank. Decided with the desktop at
  Stage 2b: Yuna setting it for its programs, or reparenting.
- An X11 window's size hints give its limits alone: its increments and base size (a terminal's
  cells) and its aspect are read and not followed, as tiling managers do; its window type gives
  only whether it is managed: a dialog, a splash or a utility window opens tiled unless it names
  a parent through `WM_TRANSIENT_FOR`. Paid at Stage 2c, with the rules per application.
- `_NET_WM_SYNC_REQUEST` uses the basic counter alone: the extended one, which tells each frame
  drawn, is left. A window that never answers waits 100 ms at each resize, where KWin stops
  syncing it after a timeout. Paid at Stage 4, where games' frames are paced.
- A ping carries `CurrentTime`, not the time of the event that asked to close, and its answer is
  matched by its window alone, so that any X11 client of the seat can answer another's ping and
  clear its "unresponsive"; one ping waits at a time. Kept: X11 isolates nothing within a seat
  ([ADR-0067](adr/0067-one-xwayland-per-seat-on-demand-behind-a-cookie.md)); the timestamp is
  paid with `WM_TAKE_FOCUS`'s below.
- `_NET_STARTUP_ID` is read when a window asks to be mapped, not when it changes later; X11's
  startup notification messages (`_NET_STARTUP_INFO`) are not read. X11 keeps its clients apart
  in nothing: another X11 client of the seat can read a window's startup id and use its token
  first. Seats stay apart: a token activates its own seat's windows alone. Startup messages are
  read at Stage 2c, with the launcher.
- `WM_TAKE_FOCUS` is sent with `CurrentTime`, not the time of the event that moved the focus, as
  ICCCM asks: a client that checks it may refuse the focus. Paid at Stage 2b, with real input
  timestamps from libinput.
- `_NET_WM_MOVERESIZE` is taken and does nothing: Yuna has no interactive move. Paid at Stage
  2c, with Super-drag.
- A minimised X11 window stays mapped in X11: ICCCM 4.1.4's way back, its client mapping it
  again, reaches no manager, since X ignores a map of a mapped window. Wine and Qt restore a
  window that way, so a game that minimises itself and restores itself stays minimised until
  `FocusWindow`. Unmapping it would close its surface in Yuna's pairing; the way to fix it is
  a decision, put to the owner when Yuna's X11 manager becomes a task (M2.17) or sooner if a
  program needs it. A window its client withdraws and maps again, ADR-0168's "new map", closed
  in the layout at the withdrawal: it opens again as a new window, where new windows go, not in
  its place.
- A minimised window is still told when its output's preferred colours change
  (color-management-v1's `preferred_changed`), rare as an output's mode or HDR changing is:
  ADR-0168's "nothing" holds for frames, configures and outputs. Paid with the colour
  pipeline's own rework, if a client ever wakes for it.
- An X11 window mapped with `WM_HINTS`' initial state `IconicState` opens shown; removing or
  toggling `_NET_WM_STATE_HIDDEN` does not minimise or bring back, only adding it minimises
  (ADR-0168, and EWMH's advice); and `_NET_ACTIVE_WINDOW` brings a window back only while a
  window of its own X11 client has the focus, the rule for every X11 activation, so a program
  whose one window it minimised cannot raise it itself. Paid when a program needs it.
- A managed window typed a menu, a notification or a tooltip, not override-redirect, is managed
  as any window: tiled, unless it names a parent. Paid at Stage 2c, with the rules per
  application.
- An X11 window's minimum size is bounded by its seat's largest output, and follows the outputs
  as they change; its own size, kept on an axis the layout leaves to it, is not bounded by them.
  The limits follow the outputs after the windows were sized: one more configure per output
  change, bounded, which moving the follow-up before the arrangement would remove. No story makes
  that follow-up matter: removing an output re-sizes X11 windows through another path in every
  scenario tried. Paid at Stage 2a, M2.17 (the X11 manager, a task).
- An X11 client's windows are bounded per connection: the manager reads the properties of 1,000
  of one X11 client, each title and class kept to 4 KiB, about 35 KiB a window measured on Yuna's
  side, and Xwayland's own 194 KiB ([measurements](measurements.md)). A program that opens many
  connections multiplies it. A window past the 1,000 is never shown, even after its client's
  other windows go, and its surface gets no frame callbacks: a program that paces it with
  Present might wait on it, not checked. Unmapped windows of a Wayland client are left unbounded
  until Stage 2a, M2.16, the owner chose on 2026-11-18 ([above](#the-headless-compositor)). The
  missing frame callbacks of a window past the 1,000 are paid at Stage 2a, M2.17 (the X11 manager, a
  task).
- Override-redirect windows past their client's 1,000, or past the menus' caps, are not lowered:
  they may lie above windows Yuna shows and take their clicks. A managed window past the 1,000
  made override-redirect and raised stays on top until the next full restack, which sends one
  `ConfigureWindow` for each mapped window past the limit, their number unbounded (4,000 in the
  flood story). Stacking the new bottom just below the old one, when it stays mapped, would need
  one. Paid at Stage 2a, M2.17 (the X11 manager, a task).
- An X11 client's `_NET_ACTIVE_WINDOW` is taken as xdg-activation without a token: the window
  takes the focus only when its client has it already; a pager's request (source 2) is no better.
  Revisited at Stage 2c, with Hollow's taskbar.
- An X11 window's place is cut to X11's 16-bit coordinates: with outputs past 32,767 X11 pixels
  from the root's origin, many outputs side by side at a large scale, a window there is told a
  place its pointer and Xwayland's emulated modes miss. An output whose logical position is not a
  whole unit is told to Xwayland rounded, so that its windows' X11 places may be a pixel off its
  own. An X11 window whose extent crosses X11's 32,767 never shows: Xwayland never commits its
  first frame (seen in M2.1's drag stories). Kept: no output layout so large is planned.
- Commands to a manager go at the end of the round that made them; the X11 focus and a window's
  place reach Xwayland on its manager's connection, the keyboard's `enter` on its Wayland one, in
  no set order between them. Kept: no client found that depends on the order.
- Two X11 stories failed once each on a machine loaded 40 to 65 times its cores' worth, and
  passed again: `an_x11_window_asks_fullscreen` read `_NET_WM_STATE` empty just after the window
  took the output's size, once more in CI on 2026-12-25, and `x11_reads_the_wayland_selection_only_while_an_x11_window_has_the_keyboard`
  read no selection (M2.1). Each looks like a race between the manager's thread and the story's
  reads; neither is reproduced. Two stories, `the_x11_cap_counts_x11_clients_not_xwayland` and
  the 5,000-window flood of `x11_misbehaving.rs`, name the layout's 1,000 where the properties'
  bound, `MAX_PROPERTIES_PER_CLIENT`, of the same figure, stops the windows. Paid at Stage 2a,
  M2.17 (the X11 manager, a task).
- A backlog of the managers' events that comes back at least every 11 s keeps moving a stalled
  manager's watchdog, so that it is not ended; its memory stays within what Yuna may owe it. Paid at
  Stage 2a, M2.17 (the X11 manager, a task): the recovery is wrong, not the memory.
- The area filter reads each texel 1/1024 past its centre, which holds for buffers up to about
  8,000 texels a side (`area_filter.frag`): past it, a sampler's rounding may take a texel's
  neighbour, a slight blur of one X11 window wider than 8,000 pixels below XWayland's scale.
  `yuna-render` reads texels by their number and has no such limit. Paid at M2.9 (Vulkan the
  default), where this filter goes with GLES.
- The X11 element declares no opaque region: the damage tracker draws what lies under an opaque
  X11 window too, the background and the windows below it, where a Wayland surface's opaque
  region would let it skip them; a whole frame costs up to that overdraw more on each output.
  The Vulkan renderer draws nothing there. Paid at Stage 2a, M2.9 (Vulkan the default), where this
  element goes with GLES.

## Architecture

Today's code against [ADR-0082](adr/0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md); Stage 2's core
replaces it, and nothing new is built on it that Stage 2 would undo.

- One `State` of 59 fields, 49 of them public, implements 24 of Smithay's handler traits on
  2026-11-19 (`grep -E '^impl .*Handler for State' -r crates/yuna/src | wc -l` counts them): any
  handler can change any state. Smithay's shape; Stage 2's core gives each protocol module its
  own objects. Paid at Stage 2a, M2.19's done-when (Smithay removed).
- The boundary's modules, colour management and the X11 shell, keep their records of surfaces
  and return their notices
  ([ADR-0159](adr/0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md)),
  but their request handlers still receive the whole `State`, as wayland-server's `Dispatch`
  gives it: that a module reads the core alone and changes it only by what it returns is kept by
  review, not by a type. Paid with the entry above, at M2.19.
- The X11 manager's thread is not yet a task of ADR-0082 item 6 whole
  ([ADR-0152](adr/0152-the-table-of-tasks-one-spawner-the-x11-manager-inline-at-m2-17.md)): its
  inbox is a list under a `Mutex` the state thread locks too (`xwayland/manager/owed.rs`), and
  when a new Xwayland's pidfd cannot be watched, the state thread kills and reaps it while it
  serves, waiting up to `REAP_BOUND`, 1 s (`xwayland/mod.rs`), where it waited without end
  before M2.4b. A process left past the bound stays a zombie until Yuna ends. Paid at Stage 2a,
  M2.17 (the X11 manager, a task), where it runs inline.
- A global, `OPENED_DISPLAYS` (`crates/yuna/src/render.rs`), keeps EGL displays alive because
  tests run several compositors in one process; Yuna's Vulkan core needs none. Paid at Stage 2a,
  M2.9 (Vulkan the default): it leaves with EGL.
- wayland-rs grows a client's outgoing buffer, up to its 1 MiB, before it flushes it, and never
  shrinks it, where libwayland flushes at 4 KiB and gives the room back: a healthy client keeps the
  largest burst of events one round sent it, rounded up to a power of two. Yuna's own bursts, a
  `type`'s keys, flush as they go. Kept: wayland-rs's; the queue of Stage 2's core sends what a
  round makes, and a buffer of its own is a fork's (ADR-0136).
- Every event Yuna sends stays under 4,096 bytes, which a client of wayland-rs cannot read past
  however large the server's buffer; one can pass it: a `wl_display.error` that wayland-rs writes
  for a `wl_registry.bind` of a long and malformed interface name, sent to that client alone as it
  is ended, and none else, since a client's requests are read 4 KiB at most and an event forwards
  one request's string at most.
- `yuna` is the transitional crate
  ([ADR-0151](adr/0151-the-crate-map-checked-by-rustc-and-a-script-yuna-transitional.md)): levels
  2 to 4 at once, it holds `unsafe` code, globals and files that name Smithay, each listed in
  [`crates/map.toml`](../crates/map.toml). The check keeps the lists exact; review keeps them
  shrinking, an entry added only by an ADR that names it. Each milestone that empties a module
  removes its entries. Paid at Stage 2a, M2.19's done-when (Smithay removed).
- Clippy's refusal of `thread_local!` is expected at the root of `yuna`'s program
  (`crates/yuna/src/main.rs`), for `fatal.rs`'s mark of the state thread, since clippy honours
  that lint's `expect` at a crate's root alone: in the program's two files (`main.rs`,
  `fatal.rs`) no macro of `clippy.toml`'s `disallowed-macros` is refused. The
  map refuses a second `thread_local!`'s static there. Kept: tried again at each toolchain raise,
  and gone when the mark is, the `expect` then unfulfilled.
- The process's memory grows by 0.0119 MiB a window, measured on 2026-12-23, against the budget's
  0.0021, Hyprland's the same day
  ([ADR-0209](adr/0209-the-budgets-of-a-frame-and-memory-on-the-new-high-tier-a-game-measured-with-the-gpu-kept-awake.md)). It was
  0.0087 on 2026-11-16; neither its cause nor its rise is isolated
  ([measurements](measurements.md)). Paid at Stage 2a, M2.16 (the store, wired behind a switch): the new store is
  measured against the budget.
- `yuna-bench`'s test `a_child_that_outlives_wlcs_is_killed_and_crashes_its_batch` reads whether the
  child still runs right after it is killed, without waiting for its end: it failed once on
  2026-12-25, the checks at low priority on a busy machine, then passed 12 times out of 12. To
  wait, within a bound, when `yuna-bench` is next changed.
- `mcp.rs`'s test `a_seats_bus_starts_on_demand_is_its_own_and_ends_with_its_seat` did not find its
  program's `DBUS_SESSION_BUS_ADDRESS` in the log once on 2026-12-25, drawn with Vulkan, the load
  average near 40, then passed 9 times out of 9. The log read before the program had printed it all
  is likely, not confirmed. To look at when that test is next changed, or fails again.
- `mcp.rs`'s test `a_panic_of_the_state_ends_every_program_and_removes_the_folder` gives Yuna a second
  to stop beside its two waits: on 2026-12-25, load average 50 to 60, it took more twice in 6 runs,
  4.3 s once. Writing the panic's trace is likely what takes it, not confirmed. The same day, load
  average 45 to 70, two others of that file missed theirs:
  `closing_a_seat_ends_its_processes_and_no_other_seats` once, 4.4 s for 4, and
  `a_slowed_program_runs_half_the_time_and_its_stops_wake_nothing` twice, stopped 0.39 and 0.64 of
  the time for 0.4 to 0.6. At 61, two more: `a_panic_with_no_program_stops_yuna_at_once`, 1.8 s, and
  `a_seats_bus_starts_on_demand_is_its_own_and_ends_with_its_seat`, no session bus in time. Near
  120, three stories of `x11_selections.rs`, drawn with Vulkan, waited in vain for Xwayland. Each
  passed when run again. To look at when one of them is next changed.
- The bench does not mark as failed a `game` run in which its client showed no frame: one of
  Mutter's three on 2026-12-23. Until it does, a run's frames are read before its figures. Before
  the rivals are next measured, at Stage 2a's exit.
- GLES types are named by `render.rs`, `render/gles.rs`, `render/x11_surface.rs`, `dmabuf.rs` and
  `scene/read.rs`, which asks whether GLES imported a buffer. Yuna's Vulkan renderer replaces them.
  Paid at Stage 2a, M2.9 (Vulkan the default).
- Two places say which output shows a window: `scale.rs` reads the last arrangement, `colour/`
  the layout as it is; between a change and the next arrangement they may differ. Stage 2's core
  gives each fact one owner, at Stage 2a, M2.19's done-when (Smithay removed). Found by the [audit
  of 2026-11-17](audits/2026-11-17-architecture.md).

## The scene

`yuna-scene`, checked against GLES in the tests
([ADR-0205](adr/0205-the-scene-fed-from-each-frame-and-checked-against-smithays.md)) and drawn by the
program with `--renderer=vulkan`
([ADR-0208](adr/0208-vulkan-in-yuna-behind-a-switch-one-copy-a-surface-the-loop-waiting-for-each-frame.md)).

- A latch walks every visible node and compares each entry with its record, so that a change of
  one window among 1,500 drawn costs about 3.5 million instructions, a moving camera 6.9 million
  ([measurements](measurements.md)): a cost in proportion to what is drawn, not to what changed
  ([ADR-0082](adr/0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md)
  item 4). Skipping a subtree nothing changed needs marks recorded when a batch applies, which
  ADR-0133 rules out. The latch's timed run of 2026-12-23 met ADR-0133's 417 µs at 1,500 drawn
  windows, a moving camera closest, 405 µs at the 99th percentile ([measurements](measurements.md)):
  a layout that draws more, or a slower machine, passes it. Past it, an ADR that revisits ADR-0133
  is put to the owner.
- A render list's entries do not yet carry their update rate nor whether an effect touches them,
  which ADR-0133 gives them so that planes need no rework: nothing reads them before planes.
  Paid at Stage 2b, with direct scanout
  ([ADR-0137](adr/0137-planes-yunas-own-allocator-scanout-and-the-cursor-plane-at-2b.md)).
- The scene's memory at every bound of ADR-0188 together is about four times its estimates:
  39 MB for its nodes against 11 MiB, 418 MB with 16 full views against 96 MiB
  ([measurements](measurements.md)), a tenth of the lowest tier's 4 GiB, a usual desktop a few
  hundred KB. Kept until a real client nears a bound (ADR-0188's reconsideration); an entry of a
  list, about 640 bytes with what the latch keeps for it, is where it would shrink first.
- The scene's node bounds know a client by its connection: every X11 program shares Xwayland's,
  so its windows share one client's bounds, where ADR-0131 counts per X11 client. Kept: only what
  an output shows has nodes, two for most X11 windows, so that 4,096 are far from any real use.
- The place Yuna gives a popup's group is a whole number of its output's pixels, so the output's
  scale is in it: a change of scale moves the group, and one popup seen by two views of different
  scales would be placed right for one alone. Today each view has its own nodes. Paid at M2.13
  (xdg-shell and popups), where Yuna places popups itself.
- Windows are fed one by one, each at its place on the output: a workspace that scrolls moves
  every window, where the scene could move one group. Paid when the core feeds the scene from the
  layout, at Stage 2a, M2.16 (the store, wired).
- The scene draws the old place of a node that went, or left the view, even where opaque entries
  hide it: a hidden popup that closes redraws its box once. Kept: too much is drawn, never too
  little, and to know better the latch would compare the order of what was in front, then and now.
- A scene has 16 views and Yuna 16 outputs at most: with that many, none is left for a capture.
  Paid at M2.10, which gives captures views.
- Reordering what an output shows sends the fewest moves, but the scene applies each by walking
  its siblings: a client that shuffles thousands of subsurfaces at each commit costs the square of
  their number. ADR-0164 bounds them at 4,096. Paid, if a measure shows a cost, at M2.15 (budgets
  per client).
- Reading an output's popups allocates at each frame: Smithay lists them in a vector. The
  program does so with Vulkan alone. Paid at M2.9, whose target is no allocation a frame.
- A buffer its client turned by a quarter, and cut by its window or its viewport, shows its
  opposite part through GLES: Smithay takes the turn the other way round, for a surface's damage
  too. The scene is fed the right part, and such a buffer's damage whole. No program is known to
  turn its buffers here, no output being turned. Paid at M2.9 (Vulkan the default), where Smithay
  draws no more; the damage read as given, at M2.16 (the store, wired).
- A content told opaque within its translucent shadow leaves, at a fractional scale, see-through
  pixels in the output's edge columns: the filter mixes the shadow in, and GLES does not blend what
  is told opaque (alpha 159 and 223 seen, where 255 is right). `yuna-render` draws them opaque
  ([ADR-0206](adr/0206-the-vulkan-renderer-as-built-opaque-pieces-an-area-filter-and-a-closed-set-of-pipelines.md)).
  Paid at M2.9 (Vulkan the default), where GLES goes.
- A window that goes from a format without alpha to one with alpha, at one size, stays opaque
  through GLES: Smithay keeps its first texture. Vulkan is right. Paid at M2.9 (Vulkan the default),
  where GLES goes.
- Beside a surface its viewport crops, or hidden behind another window, the scene may damage one
  column of pixels too many: drawn for nothing, never wrong. The check against GLES then fails where
  Smithay finds nothing to draw: seen in random stories, once in seventeen whole runs of the tests
  at M2.12b (`random_requests_with_animations_from_busy_starts_keep_yuna_up`). Paid at M2.9, where
  that check goes.
- The scene is fed no colour description: every surface is taken as sRGB, as GLES draws it. Paid
  at Stage 5.
- The scene trusts the core with the lock: a client's node the core puts under a group marked
  shown while locked shows while locked. The scene refuses only a client's node marked so itself
  ([ADR-0199](adr/0199-captures-and-the-lock-in-the-scene-marks-a-filter-a-copy-and-the-roots-own-space.md)).
  Kept: the locker's surfaces are a client's and must show; the core's lock, at Stage 2b, is
  tested on the tree it builds.
- A view holds no rate or priority yet, which
  [ADR-0133](adr/0133-yunas-scene-retained-its-damage-found-at-each-latch.md) gives it: nothing
  reads them before M2.10, which latches captures at their consumer's rate and skips them when the
  renderer is behind. Paid at M2.10.
- A fill's opaque region is trusted even when the fill's colour is translucent: the core gives a
  fill an opaque region only when it is opaque. Kept: the scene trusts every opaque region it is
  given, a surface's as its client sent it.
- A snapshot copies every node of its window, those outside the window's box included, and a
  preview walks its window again at each latch, whatever changed. Neither is bounded by what
  shows, only by the nodes a snapshot may freeze and the entries a list may hold. Kept while the
  core freezes and previews windows, whose nodes are few; measured again with Stage 6's overview
  ([ADR-0202](adr/0202-snapshots-and-previews-as-built-a-frozen-copy-walked-as-its-window-yunas-own-bounds.md)).
- One client can take the whole of the clients' bound of frozen nodes, 65,536, by many snapshots of
  windows of many nodes: until some end, the other clients' windows close without an effect.
  ADR-0198 bounds each client's snapshots and their bytes, not their nodes. Kept while no effect
  uses them; decided at Stage 6, with the effects.
- A window stretched by its snapshot or its preview may have an inner edge a pixel off its own box's
  where that edge falls half-way between two pixels: the two are rounded from products taken in
  another order. Reasoned, never seen; at the window's own size they are the same. Looked at with
  Stage 6's effects.
- The scene trusts the core with the snapshots: their buffers' bytes, their owner (a client's
  window frozen in Yuna's name would escape the client's quarter) and their end. It reports what
  they hold; the core's use of it, and the soak test that it returns to zero, come with the
  snapshots' first user, at Stage 6 (ADR-0198).

## The Vulkan renderer

`yuna-render`
([ADR-0206](adr/0206-the-vulkan-renderer-as-built-opaque-pieces-an-area-filter-and-a-closed-set-of-pipelines.md)),
and Yuna drawing with it
([ADR-0208](adr/0208-vulkan-in-yuna-behind-a-switch-one-copy-a-surface-the-loop-waiting-for-each-frame.md)).

- The staging buffer of a large upload shrinks after a few frames that need less: a view that draws
  no more keeps it, 32 MiB for a whole 4K buffer, in each image of its canvas; so does a texture
  forgotten while its frame was drawn, until the next one. 13.5 MiB seen at rest at M2.8c
  ([measurements](measurements.md)). Paid at M2.9 (Vulkan the default), against the budget at rest.
- Each image, buffer and imported dmabuf is an allocation of its own, and a device may allow no more
  than 4,096, as NVK does; Mesa's drivers for AMD, Intel and the processor set no such bound. Past
  them the renderer makes no more, and an entry without its texture is drawn black or not at all, a
  line in the log saying so. Accepted: it takes thousands of surfaces shown at once.
- A buffer that cannot be read is tried again at each frame, and each frame is drawn whole while it
  shows. Yuna checks a buffer when it is made, so only a device out of memory leaves one, or, on
  lavapipe, a client that seals its own file against writing afterwards. Accepted, and logged: trying
  again is what shows it once there is memory.
- **A program that draws in the image it shows** still holds Yuna's frames, or shows an image not
  finished where the driver waits for nothing: its commit is past, so nothing is left to hold
  ([ADR-0211](adr/0211-a-commit-waits-in-its-queue-until-its-buffer-is-drawn.md)). With Vulkan,
  each such frame is counted (`Counters::frames_with_unfinished_images`) and the program named in the
  log, once, and its total when it leaves; with GLES, nothing says it. The owner decides whether Yuna
  copies such images on what is counted, before M2.9 (Vulkan the default). No program of M2.8e's
  runs did it.
- A driver that gives no fence has Yuna's frame wait, or show an image not finished, as before
  ADR-0211: by their sources, Intel's on Xe but through Mesa's Vulkan, and perhaps NVIDIA's own,
  not read. So does a commit let go early: of a client with too many waiting, or of a window that a
  popup or a dialog needs. Paid at M2.15 for the clients of `linux-drm-syncobj`.
- The commits that wait for their drawing are bounded in number, 512 a client, not in memory: 256
  that each carried an input region of 100,000 rectangles took 489 MiB. A client needs a drawing
  that lasts to do so. Paid at M2.16, which sets the bound on a client's memory (ADR-0164).
- An image not drawn shows when a synchronised subsurface removes its buffer, then commits another,
  while one under it waits: two stories of `crates/yuna/tests/headless/late_drawing.rs` that commit at
  random find it now and then, with GLES and with Vulkan, and fail
  ([#33](https://github.com/HoneySlatt/Yuna/issues/33)). No program known does so. Paid at M2.16, which
  replaces Smithay's queue.
- Each plane counts as a fence: a client whose images have three planes has the 172nd that waits no
  longer held. Accepted: no program known waits for so many.
- A dmabuf is imported at each swap of a client's buffers
  ([ADR-0210](adr/0210-clients-dmabufs-with-vulkan-imported-while-shown-and-let-go-before-the-frame-that-no-longer-shows-them.md)):
  the state thread pays 20 to 35 µs at each frame of a game, of the 157 it has
  ([measurements](measurements.md)). Timed on a loaded machine alone. Timed again at M2.11 (uwui
  hosted), whose work an unmapping would wait for.
- With Vulkan, `linux-dmabuf` offers no YUV format, nor a buffer whose planes lie in several files,
  where GLES offers YUV on a GPU: a video player must convert its images itself. To be put to the owner
  at M2.9, which removes GLES.
- Smithay drops the device a client names for its buffer (`set_sampling_device`, of `linux-dmabuf`
  version 6) unless its DRM backend is built: Yuna takes each dmabuf as one of its own device, and
  the driver refuses what it cannot read. One device a Yuna today. Paid at M2.15, with Yuna's own
  `linux-dmabuf`.
- Without memory for a frame's staging buffer, every buffer it copies is missing, not the largest
  alone. Paid at M2.10 (captures and the GPU's loss), which exhausts the memory on demand.
- With GLES, the default, Yuna's loop waits for each frame: a slow one holds the input and the clients
  for as long, up to 3.7 s seen once with `--gpu`
  ([#25](https://github.com/HoneySlatt/Yuna/issues/25)). One cause is found, a wait for what clients
  draw, and is gone but for the programs above (ADR-0210, ADR-0211); that it made the wait seen is not
  shown. With Vulkan the loop waits for no frame
  ([ADR-0226](adr/0226-a-frame-is-given-to-the-gpu-and-ended-when-it-is-done.md)). Paid at M2.9, which
  removes GLES.
- On one GPU, Yuna's drawing starts after what clients gave the GPU before it: a frame comes as late as
  they are slow ([measurements](measurements.md)). Mesa refuses Yuna a higher priority without a
  privilege (ADR-0226). Agents' Yunas stay so, by ADR-0135; the session's is weighed at Stage 2b.
- With Vulkan, one or two frames still hold the loop when windows open or close
  ([measurements](measurements.md)): 26 to 38 ms in the kernel's call that takes the GPU's work, when
  a program saturates the GPU; 7 to 14 ms once a Yuna, while RADV opens its shaders' cache on the disk.
  The owner accepted them on 2026-12-25, over giving the work from another thread now. Paid at M2.11
  (uwui hosted), which settles who gives work to the GPU's queues.
- With Vulkan, the loop still waits for the copy of a capture, and the GPU makes it after every frame
  given before, another output's included. Paid at M2.10 (captures), which reads back off the loop.
- With Vulkan, a client that commits a buffer again while a frame that shows it is in flight, another
  shown between the two, is told it may draw in it when that frame ends, though its surface shows it:
  Smithay tells so for each commit. No program known does. Paid at M2.16, which owns the buffers.
- After a frame that failed, the output shows nothing new until something changes or is captured:
  nothing draws it again by itself, with GLES either; an overdue one is drawn again. No test has the
  renderer refuse a frame in Yuna. Paid at M2.10, with the GPU lost on demand.
- With Vulkan, no test sees six faults of Yuna's own: an overdue frame's causes lost, and what a
  frame of the size or scale before says it holds (`Flight::superseded`), another check
  standing beside it (`crates/yuna/src/flights.rs`); a frame overdue by its 5 seconds, which the tests make so at once
  (`render/watch.rs`); a buffer too large not logged (`scene/mod.rs`); a dmabuf's memory
  allocated without saying which image it is for, and imports let go but not yet freed left out of
  their count (`crates/yuna-render`). Paid at M2.10, with the frames that fail on demand.
- A surface hidden keeps the buffer it showed last, one, its pool mapped, though its client
  destroyed it: the feed reads what shows alone. Paid at M2.16 (the store, wired), which owns the
  buffers.
- A snapshot would freeze the name of a surface's shared memory, whose pixels go on changing under it
  (ADR-0208): the feed must then name the surface's content afresh. Nothing takes snapshots yet. Paid
  at Stage 6, with the effects.
- With GLES, a subsurface shows the parent it hides while a special workspace fades: it fades each
  surface alone, where Vulkan joins the window's picture
  ([ADR-0217](adr/0217-a-group-faded-or-rounded-one-picture-an-image-only-where-its-layers-overlap.md)).
  Paid at M2.9 (Vulkan the default), which removes it.
- A special workspace fades window by window: a window or a popup over another lets it through while
  it fades. One group of the scene around the workspace's windows would make it one picture; it needs
  nothing more of the renderer. The owner chose that on 2026-12-25. Paid at Stage 6 (effects and
  polish), with the animations.
- Many windows faded or rounded at once cost more than they need. Each drawn apart past the first
  breaks the output's pass in two, as when a special workspace of several such windows fades: on a
  GPU that draws by tiles, each break is a load and a store of the output. From about 25 rounded
  windows, the wallpaper is drawn behind some of them: a region is cut into 128 rectangles at most.
  And the latch of 1,500 rounded windows takes twice the instructions of 1,500 square ones
  ([measurements](measurements.md)), which would pass its 417 µs with a moving camera. None is timed.
  Paid at Stage 6 (effects and polish), the first to round windows.
- A view of one window, a capture's to come, would show the window's own fade and black corners: the
  scene still counts its root's opacity and radius, which
  [ADR-0218](adr/0218-a-captured-window-shows-neither-its-fade-nor-its-rounded-corners.md) leaves
  out. Paid at M2.10 (captures and the GPU's loss).
- No test makes an image for a group fail: the plan without one is tested, the frame that falls back
  on it is not. Paid at M2.10, with the frames that fail on demand.
- A window drawn below a quarter of its size averages the middle 4 texels of each pixel's footprint
  on an axis and skips the others: thin lines may vanish. Paid at Stage 6 (effects and polish), whose
  overview is the first to draw windows that small.
- WLCS runs with GLES alone. Paid at M2.9 (Vulkan the default).
- No test sees a wait missing between two frames that use one image, or before one is read back, nor
  memory freed a frame early: the validation layer says nothing, and lavapipe draws right, but for a
  client's dmabuf, whose memory freed early crashes the `headless` tests two runs in five. Nor does
  one see a dmabuf not taken from its client, or not given back: the layer does not follow the
  layout of an imported image. Nor does one fail a frame half way, lose the device, hang it or
  exhaust its memory. Paid at M2.10 (captures and the GPU's loss), which loses the GPU on demand.
- lavapipe turns a pipeline into machine code when it is first drawn with: 60 to 300 ms a pipeline on
  a loaded machine, a few milliseconds once its cache on disk holds it
  ([measurements](measurements.md)). An agent's Yuna given an empty cache pays it at its first frame.
  Paid at M2.9 (Vulkan the default), against the processor tier's budget and the start's: a draw
  ahead of the few pipelines a first frame needs, or a cache Yuna keeps.
- A fill's shader keeps llvmpipe off a shortcut that reads the wrong colour (Mesa 26.3.2,
  `shaders/entry.frag`). Not reported to Mesa. Removed when a fixed Mesa is the oldest Yuna runs on.

## Dependencies

- `polling`, under calloop, is held at 3.11.0 below the 3.12.0 that `cargo update` takes. In
  3.12.0 its epoll backend no longer disarms its timerfd before a wait without a timeout, so a
  timer a previous wait armed wakes the next wait once for nothing
  ([smol-rs/polling#284](https://github.com/smol-rs/polling/issues/284)). The X11 tests of
  `crates/yuna/tests/applications.rs` see it as one context switch at rest: three runs in three
  with 3.12.0, none in three with 3.11.0, at the field watch of 2026-12-13. Kept until a release
  fixes it: after `cargo update`, `cargo update -p polling --precise 3.11.0`; looked at again at
  each field watch ([ADR-0171](adr/0171-the-field-watched-every-six-weeks-the-updates-with-it.md)).
