# What the owner's other projects need of Yuna

Each project's needs, as the project stated them, and Yuna's answer: the decision that covers it,
the stage that builds it, or what is still to design
([ADR-0126](adr/0126-yuna-and-the-owners-other-projects.md)). Yuna never changes
another project's repository; each project keeps its own copy of what it asked.

Every project but Hollow and Magnolia measures or tests in a headless compositor today: sway,
Weston, KWin or Mutter. Each moves to Yuna in its own sessions, by starting `yuna --headless
--agent-seat` where it started sway: an agent's seat, its virtual keyboard and pointer, and
`wlr-screencopy` ([ADR-0126](adr/0126-yuna-and-the-owners-other-projects.md)). Yuna's tests run
uwui's and Pluto's drivers that way, at a pinned revision (`crates/yuna/tests/consumers.rs`).
What sway's IPC (`swaymsg`) gives, the outputs and the window tree, Yuna's IPC socket and
`yuna msg` give since M2.6c ([ADR-0170](adr/0170-a-command-interface-for-programs-an-ipc-socket-and-yuna-msg.md),
[ADR-0183](adr/0183-the-ipcs-reads-and-commands-minimise-a-floating-size-outputs.md)). SlimeEngine's
`resized`, once its session rewrites it to resize by `yuna msg`, is held by Yuna's CI at a pinned
revision.
[`protocols.md`](protocols.md) says what each protocol below is in Yuna. Read in each repository
on 2026-11-17; SlimeEngine's rows from 2026-12-13 as its session stated them, while it moved its
windowed checks from Weston to Yuna, done on 2026-12-24. "Not decided" rows are placed with the owner one at a time.

## The projects that measure and test

| Project | What it needs of a compositor | Yuna's answer |
|---|---|---|
| uwui | `measure.py` in a headless sway at 3840 × 2160, 240 Hz, scale 1.5, with Xwayland: a virtual pointer, copies with damage (`wlr-screencopy` v3) timed by the compositor, `xdg-output` | `measure.py --display` in `yuna --headless --agent-seat`, whose default output is that one; tested (ADR-0126) |
| uwui | `swaymsg` for the output's rate and the window tree; `grim` for a `shot` step | Done at M2.6c ([ADR-0183](adr/0183-the-ipcs-reads-and-commands-minimise-a-floating-size-outputs.md)): `yuna msg --json outputs` gives each output's `refresh_mhz`, `yuna msg --json windows` each window's `id` and `pid`; tested (`crates/yuna/tests/headless/socket.rs`). `grim` 1.5 speaks both capture protocols Yuna offers; SlimeEngine's checks copy the screen with 1.5.0, Yuna's own tests do not run it |
| uwui | sway's headless output refreshes at 243 Hz, not 240; no headless compositor emulates VRR | Yuna's outputs keep their rate on its clock ([ADR-0118](adr/0118-frames-presentation-times-and-the-clock.md)) and emulate VRR (M1.6) |
| uwui | Hosted by Yuna for what Yuna draws, a failure of it never taking Yuna down | [ADR-0106](adr/0106-vulkan-alone-and-uwui-hosted-for-what-yuna-draws.md), Stage 2 |
| Pluto | Its rivals' bench drives each subject in a headless sway through `pluto-input`: one virtual keyboard of its own keymap and one virtual pointer for a run | Offered on agents' seats; tested at a pinned revision (ADR-0126) |
| Pluto | The bench waits on sway's window events and tree (`swaymsg`), and shoots with `grim` | Done at M2.6c: `yuna msg --json windows` lists every window with its `pid` ([ADR-0183](adr/0183-the-ipcs-reads-and-commands-minimise-a-floating-size-outputs.md)); `yuna msg --json subscribe window_opened` tells a window opening with its `app_id`, never one there before it subscribed, and `yuna msg wait-window --app-id ID` waits for one, there or opening ([ADR-0182](adr/0182-the-ipcs-events-the-seats-log-read-by-a-cursor-the-state-first.md)); tested (`crates/yuna/tests/headless/socket.rs`, `socket/subscription.rs`). `grim` as uwui's |
| Pluto | Its own measures run in a headless Weston and read no presentation time | Yuna's presentation times are honest ([ADR-0118](adr/0118-frames-presentation-times-and-the-clock.md)) |
| SlimeEngine | Its examples in headless Yuna, sway, KWin and Mutter, Weston dropped on 2026-12-24; wlroots' virtual keyboard and pointer for sway (libei for KWin and Mutter, XTest for X11), `wlrctl` for its input-to-present measure | Its checks of a compositor pass in `yuna --headless --agent-seat --floating --output 1920x1080@240`, and its measures of start and resources run there, `--gpu` included, it says, at Yuna `d1b9fe2`. Virtual input on agents' seats (ADR-0116); libei not offered; its examples already run in Yuna's weekly job through `yuna mcp` ([ADR-0122](adr/0122-real-applications-in-ci-and-rest-checked-on-the-program.md)) |
| SlimeEngine | `ext-data-control-v1` | Offered on every seat ([ADR-0220](adr/0220-sensitive-protocols-hidden-from-sandboxed-programs-data-control-on-every-seat.md)) |
| SlimeEngine | `ext-data-control-v1` on an agent's seat too, beside its virtual input, for its copy and paste test and M6d.8; without it arboard falls back on X11, and its editor's fields copy and paste nothing: on 2026-12-24, the one thing the editor cannot exercise in Yuna | Done at M2.14: every client of an agent's seat outside a sandbox has both ([ADR-0220](adr/0220-sensitive-protocols-hidden-from-sandboxed-programs-data-control-on-every-seat.md)), tested together (`data_control_serves_its_own_seat_beside_virtual_input`) |
| SlimeEngine | A window minimised by `set_minimized` gets nothing that wakes it, for 10 s (its `drive` test) | Done at M2.6b ([ADR-0168](adr/0168-yuna-minimises-a-window-out-of-the-layout-silent-back-in-its-place.md)): told `suspended`, then nothing until `FocusWindow` or activation |
| SlimeEngine | Windows that keep the size they ask, wider than the output (`oversize`), resized while they run (`resized`, `resized-while-submitting`) | `--floating`, done at M2.6b ([ADR-0169](adr/0169-floating-an-agents-seat-whose-windows-float-at-their-own-size.md)); the resize done at M2.6c, `yuna msg request '{"kind":"set_floating_size",…}'`, tested as `resized` runs ([ADR-0183](adr/0183-the-ipcs-reads-and-commands-minimise-a-floating-size-outputs.md)) |
| SlimeEngine | On an agent's seat without a display, limited to it: move a window to another output or workspace, hide and show it, resize a floating one, change an output's scale or rate, plug and unplug outputs, add a seat; the window tree and its events | Done at M2.6c through `yuna msg request` and the socket's commands, limited to the seat of `yuna --headless --agent-seat`: `move_window_to_output`, `move_window_to_workspace`, `minimise` and `focus_window`, `set_floating_size`, `configure_output`, `add_output` and `remove_output`; the window tree by `yuna msg windows` ([ADR-0183](adr/0183-the-ipcs-reads-and-commands-minimise-a-floating-size-outputs.md)), and its events by `yuna msg subscribe` ([ADR-0182](adr/0182-the-ipcs-events-the-seats-log-read-by-a-cursor-the-state-first.md)). Another seat is another `yuna --headless --agent-seat` ([ADR-0222](adr/0222-yuna-mcp-a-small-front-that-starts-a-yuna-for-each-seat.md)) |
| SlimeEngine | An input method a test drives on an agent's seat: `input-method-v2` offered there, or a command for preedit and commit (M6d.8) | Not decided; agents have one through `yuna mcp` |
| SlimeEngine | Virtual touch on agents' seats, later a stylus and gestures (uwui-desktop reads `wl_touch`) | Not decided |
| SlimeEngine | Windows moved and resized by their client (`xdg_toplevel.move`, `.resize`), and maximised (M6d.7e); Yuna answers server-side decorations but draws no title bar: is that meant? | Moves at Stage 2c ([debt](debt.md)); maximising and decorations not decided |
| SlimeEngine | Asked on 2026-12-24, its Weston runs moving to Yuna: see on the output the shadow and the frame uwui draws around its own window, in a test on `yuna --headless --agent-seat --floating` (its test, removed with Weston, comes back with it); a lighter background would help, a dark shadow showing little on Yuna's. SlimeEngine does not wait for it: its test is in its debt meanwhile | Third in that order, before SlimeEngine changes uwui's frame on Wayland, nothing planned soon; its form is not decided. What is asked is an option for tests, the default and [ADR-0024](adr/0024-no-title-bars.md) kept. Three things stand in the way, read in the code, not tried: `xdg-decoration` is offered to all and always answers server side; every window is told it is tiled on its four edges, floating or not (`toplevel_states`, `crates/yuna/src/shell.rs`); and a Wayland window is cut to its geometry when drawn (`crates/yuna/src/render/gles.rs`), so a shadow, which lies outside it, would still not show. Moving and resizing by the title bar: Stage 2c |
| SlimeEngine | Frames that keep 240 Hz on a CI runner. Its `window` example (Vulkan on lavapipe, 600 frames asked at 240 a second), on 2026-12-24: 234.04 then 222.56 frames a second, median 4.167 ms, 99th percentile 8.3 to 8.5 ms, 9.0 ms at most: some frames, about one in forty in the first run, come a whole refresh late. In Weston on the same kind of runner, on 2026-11-11: 240.00, 4.24 ms at most; in Mutter, 227.68 in its first run. To see it, in SlimeEngine: `nix develop .#compositors -c scripts/compositors.sh yuna`, step *Frames* | Looked into at M2.8a2, on 2026-12-24 ([measurements](measurements.md)): a loaded machine makes the late frames, in Weston too, and Yuna's software drawing makes them worse. Yuna draws on llvmpipe for about 6 ms of processor a frame against 0.8 for Weston's pixman, on its event loop, and sends the frame callbacks after. Drawing on the GPU more than halved them; the rest is not explained. Not run on the runner itself. Measured again at M2.8e, on 2026-12-25, with Vulkan (`--renderer=vulkan`), whose drawing no longer holds the loop ([ADR-0226](adr/0226-a-frame-is-given-to-the-gpu-and-ended-when-it-is-done.md)): 2 frames late of 1,800 on a quiet machine; under load on the processor, 89 frames a second against 93 with GLES and 209 in Weston, the drawing's own cost deciding. So a loaded runner stays late, and SlimeEngine's two measures at 240 Hz, `scripts/input-to-present.sh` and `scripts/host-cost.py`, are better left in sway, or run on a GPU |
| SlimeEngine | A capture by `yuna msg`: a script needs `grim` or the MCP server | A comfort, no date; not decided |
| SlimeEngine | To know that Yuna is ready without reading its output file in a loop: a descriptor it writes to, or a socket's name the caller chooses | A comfort, no date; not decided. Today, standard output given as a pipe does it: Yuna writes every line at once when its sockets listen, `YUNA_SOCKET` the last, so a blocking read waits for them |
| SlimeEngine | An option that starts no Xwayland, so that nothing is written in `/tmp/.X11-unix` | A comfort, no date; not decided. Today, only a Yuna that finds no `Xwayland` starts none, and the package brings its own |
| SlimeEngine | Drag and drop between two clients with the virtual pointer, on an agent's seat | Not decided |
| SlimeEngine | `layer-shell` and `session-lock` without a display, for Hollow and Amane, which `agent-headless` still runs in sway | Not decided |
| SlimeEngine | `agent-headless`, the owner's sandbox that starts Yuna, inside its own `nix develop`: the shell's `LD_LIBRARY_PATH` holds D-Bus 1.16.2, and the sandbox's `dbus-daemon`, 1.16.4, did not start with it. Any project whose shell sets another D-Bus there met the same | Done on 2026-12-25, in the owner's configuration, not in Yuna: the sandbox starts its own programs without that variable, which the command alone keeps |
| SlimeEngine | `wp_fifo_v1` and `wp_commit_timing_v1`, so that FIFO works without frame callbacks; a hidden window not waiting a second for each frame | Stage 2, a hidden game paced at its configured rate ([ADR-0118](adr/0118-frames-presentation-times-and-the-clock.md)) |
| SlimeEngine | `xdg-foreign`; pointer constraints and relative pointer, checked by hand | Stage 2c ([ADR-0061](adr/0061-yunas-uses.md)) |
| SlimeEngine | Survive a GPU reset, which ended niri and the session | Recovery without a restart, Stage 2b ([ADR-0080](adr/0080-what-survives-a-failure-and-yunas-own-panics.md)) |
| Aerith | `color-management-v1`, `presentation-time`, `fractional-scale-v1`, `viewporter`, `linux-dmabuf-v1` | Offered; `linux-dmabuf-v1` when the renderer imports a format: with `--gpu`, and on the processor its formats of one plane ([ADR-0123](adr/0123-the-headless-backend-virtual-outputs-llvmpipe-and-dmabufs.md)) |
| Aerith | `fifo-v1`, `content-type-v1` | Stage 2c |
| Aerith | Its high tier's series measured on Yuna, and Yuna's refusals of colour descriptions in its relay's union | Once Yuna is the owner's desktop (Stage 2); HDR drawn at Stage 5 |
| Opium | Measures in a headless Weston, which paces transitions badly, at scale 1.5; window events through Umbriel's CLI, gone | Yuna paces each output on its clock; window events with Hollow's interface, Stage 2 |
| Opium | A small window kept above the others, for which Wayland has no protocol | Not decided |
| Opium | Its desktop window run in Yuna for Stage 1's exit: opened on a throwaway profile, clicked and checked by capture by an agent through `yuna mcp` alone ([ADR-0104](adr/0104-stage-1s-exit-opium-in-aeriths-place-and-its-exceptions-written.md)) | Done: `crates/yuna/tests/opium.rs`, which the weekly Opium job runs ([ADR-0122](adr/0122-real-applications-in-ci-and-rest-checked-on-the-program.md)) |
| Slatty | Measures in a headless sway at 3840 × 2160, 240 Hz, scale 1.5, with Xwayland; presentation feedback, wished | `yuna --headless`'s default output is that one, with Xwayland; `presentation-time` offered |
| Slatty | Runs in gamescope on the Steam Deck | gamescope nested in Yuna, Stage 4 |
| Magnolia | Nothing tested in a compositor. Through uwui: the next frame's predicted presentation time, a locked relative pointer, each window paced by its own output, `xdg-foreign`, popups past the window's edge | Each output paced at its own rate ([ADR-0118](adr/0118-frames-presentation-times-and-the-clock.md)); popups as `xdg-shell` places them; the rest at Stage 2c |

## Hollow

The owner's shell, on uwui ([ADR-0107](adr/0107-what-yuna-does-itself-and-what-it-leaves-to-the-shell.md),
[ADR-0106](adr/0106-vulkan-alone-and-uwui-hosted-for-what-yuna-draws.md)). One process: the bar,
popups, notifications, the launcher, on-screen displays, the tray, the lock screen on
`ext-session-lock-v1` and the polkit agent, PAM in a helper it starts. Its greeter is a program
of its own. Keys are bound in Yuna's configuration. Hollow writes no code before uwui's first
stage. Stated on 2026-11-14, rows 14 to 18 on 2026-11-17; Hollow's copy is `docs/needs.md` in its
repository. Each row keeps its number in Hollow's copy; its row 13, the layer shell and the
session lock in headless Yuna before Hollow's surfaces, has no stage there, and is not copied
here.

| # | Hollow needs | Yuna's answer |
|---|---|---|
| 1 | An event naming each program that captures or casts, for a "screen shared" indicator | Decided ([ADR-0107](adr/0107-what-yuna-does-itself-and-what-it-leaves-to-the-shell.md)), Stage 2 |
| 2 | A greeter mode: Yuna under greetd as the greeter's compositor, without command socket, MCP, global shortcuts, portals or XWayland, switching virtual terminals kept, the hand-over to the session without flicker | Decided ([ADR-0107](adr/0107-what-yuna-does-itself-and-what-it-leaves-to-the-shell.md)), Stage 2 |
| 3 | A new `ext-session-lock-v1` client taking over from a dead one, beside the dead-locker screen; every output blanked at once when locking | Decided ([ADR-0108](adr/0108-the-lock-begun-by-yuna-a-dead-or-frozen-locker-relieved.md)), Stage 2b |
| 4 | Key bindings that send a named event to Hollow on its interface, no process started per key, under Yuna's rules for games, shortcut inhibitors and the lock screen | Part of Hollow's interface ([ADR-0107](adr/0107-what-yuna-does-itself-and-what-it-leaves-to-the-shell.md)); its form designed at Stage 2 |
| 5 | A way for the on-screen keyboard to send keys (Enter, arrows), since the virtual keyboard stays off the owner's seat, and a signal to show or hide it with the focus of a text field | To design with the Steam Deck's touch, Stage 4 ([ADR-0064](adr/0064-what-the-best-desktops-taught-yuna.md) point 13, [ADR-0138](adr/0138-agents-seats-one-seat-per-yuna-from-stage-2s-core.md)); an EI path, as COSMIC has, is a candidate |
| 6 | The keyboard layout and its changes, as an event | To add to Hollow's interface, Stage 2 |
| 7 | A command to log out | To add to Hollow's interface, Stage 2 |
| 8 | The start and end of a theme switch, so that Yuna's cross-fade waits for programs to repaint | With the cross-fade, Stage 6 ([ADR-0064](adr/0064-what-the-best-desktops-taught-yuna.md) point 16) |
| 9 | A layer for desktop widgets above Yuna's wallpaper | `wlr-layer-shell`'s background and bottom layers, drawn above Yuna's wallpaper ([ADR-0107](adr/0107-what-yuna-does-itself-and-what-it-leaves-to-the-shell.md)), Stage 2 |
| 10 | Stable output names, for settings per output, beside the primary output | Output ids already follow the monitor ([ADR-0111](adr/0111-the-layout-models-shape-plain-ids-a-branch-per-seat-asked-and-committed-sizes.md)); their names given to the shell, Stage 2 |
| 11 | Care of the bar on the owner's OLED monitor, the most static thing shown | Not Yuna's: it never alters what is shown to protect a panel ([ADR-0214](adr/0214-yuna-never-alters-the-picture-to-protect-a-panel.md)). Hollow may hide or dim its own bar |
| 12 | Blur behind Hollow's surfaces (`ext-background-effect-v1` or layer rules), and which of its surfaces are never captured | Blur with the effects, Stage 6 ([ADR-0109](adr/0109-animations-and-effects-what-moves-reduced-motion-and-games.md)); never-captured surfaces of the shell, Stage 2 ([ADR-0064](adr/0064-what-the-best-desktops-taught-yuna.md) point 11) |
| 14 | The lock's state on Hollow's interface, given whole at connection: locked or not, and whether its locker lives | Decided ([ADR-0108](adr/0108-the-lock-begun-by-yuna-a-dead-or-frozen-locker-relieved.md)), Stage 2b |
| 15 | The relief of a dead locker reserved to Hollow's role | Decided: reserved to the locker the configuration names, Hollow by default ([ADR-0108](adr/0108-the-lock-begun-by-yuna-a-dead-or-frozen-locker-relieved.md)), Stage 2b |
| 16 | logind's `Unlock`, its sender checked against logind's name, unlocks the session when no locker lives | Decided ([ADR-0108](adr/0108-the-lock-begun-by-yuna-a-dead-or-frozen-locker-relieved.md)), Stage 2b |
| 17 | At the lock command and before sleep, Yuna holds logind's sleep delay inhibitor and blanks every output itself, before any client; the locker then takes over | Decided: Yuna begins every lock, the locker relieves it ([ADR-0108](adr/0108-the-lock-begun-by-yuna-a-dead-or-frozen-locker-relieved.md)), Stage 2b |
| 18 | The dead-locker screen says how to unlock from a virtual terminal | Decided ([ADR-0108](adr/0108-the-lock-begun-by-yuna-a-dead-or-frozen-locker-relieved.md)), Stage 2b |

Yuna asks of Hollow: its locker binds `xdg_wm_base` and answers its ping from the thread that
draws the lock screen, never from one kept apart; a locker that does not answer is counted dead
([ADR-0108](adr/0108-the-lock-begun-by-yuna-a-dead-or-frozen-locker-relieved.md)). Asked and accepted on 2026-11-17 (Hollow's ADR-0019).

Already decided, as Hollow needs them: workspaces, the focus, outputs and the primary output, the
fullscreen state (a game, a film), urgent windows, the bell, the wallpaper shown, brightness and
window previews ([ADR-0107](adr/0107-what-yuna-does-itself-and-what-it-leaves-to-the-shell.md)).

Useful early: `wlr-layer-shell` and `ext-session-lock-v1` in headless Yuna before Hollow's
surfaces stage. Until then, Hollow tests in a headless sway.
