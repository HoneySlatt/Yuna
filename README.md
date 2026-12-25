<p align="center">
  <img src="logo/yuna.svg" alt="Yuna's logo: a pink hibiscus flower on a purple ribbon, between two white wings" width="256">
</p>

# Yuna

A Wayland compositor in Rust, for Linux: scrolling columns, dwindle and floating windows, HDR, VRR
and animations, for daily use, games and films. It also runs without a screen, where agents and
tests drive it.

## State

Stage 1, the headless core, is done and released as 0.1 ([ROADMAP](docs/ROADMAP.md),
[history](docs/history.md)); Stage 2, the desktop, has its design and starts with Yuna's own
base, headless ([PLAN](docs/PLAN.md)).
Yuna runs without a screen: virtual outputs drawn offscreen, windows placed by its layout model,
frames that follow damage, animations, emulated VRR and HDR outputs, and X11 programs through
Xwayland. Real applications (Alacritty, GTK 4, Qt 6, Vulkan, mpv, Wine) run in it in CI, and it
rests when they do; SlimeEngine's examples and Opium, the owner's music player, run in it every
week, Opium driven by an agent.

`yuna mcp` is an agent's toolbox: each agent gets a seat of its own, starts programs there on a
throwaway home, finds their windows and their accessibility trees, clicks, types and drags,
between X11 and Wayland programs too, captures what they show, reads and sets the clipboard,
waits for events, and asks what woke Yuna. Other projects drive their programs in
`yuna --headless --agent-seat` as in a headless sway. The desktop session comes at Stage 2.

## Build

On Linux, with Nix:

```sh
nix develop -c scripts/check.sh    # build, test and check everything
nix develop -c cargo run -- --help
nix develop -c cargo run -- --headless    # prints WAYLAND_DISPLAY=<socket>; Ctrl-C stops it
```

Yuna's package runs without the shell, with its own Mesa and Xwayland:

```sh
nix run github:HoneySlatt/Yuna -- --headless --agent-seat
```

[`CONTRIBUTING.md`](CONTRIBUTING.md) gives the detail.

## Contributing

Issues are welcome: bugs, protocols an application needs, ideas. Pull requests are taken from
0.1 on, as [`CONTRIBUTING.md`](CONTRIBUTING.md#from-outside-the-project) says
([ADR-0085](docs/adr/0085-outside-contributions-issues-now-pull-requests-from-0-1.md)). A
vulnerability is reported privately, as [`SECURITY.md`](SECURITY.md) says, never in an issue.

## The parts

Yuna is one repository, cut into parts with one role each. Each has a README of its own; the last
column tells how it fits with the others
([ADR-0212](docs/adr/0212-one-repository-for-yuna-a-part-for-each-role-a-repository-for-what-lives-without-it.md)).

| Part | Its role | In ARCHITECTURE |
|---|---|---|
| [`yuna`](crates/yuna) | The compositor itself and the `yuna` program: the event loop, the Wayland protocols, the virtual outputs. | [The headless compositor](docs/ARCHITECTURE.md#the-headless-compositor) |
| [`yuna`, `xwayland`](crates/yuna/src/xwayland/mod.rs) | X11 programs, with Yuna's own window manager. | [XWayland](docs/ARCHITECTURE.md#xwayland) |
| [`yuna`, `mcp`](crates/yuna/src/mcp/mod.rs) | An agent's seat, driven over MCP. | [The MCP server](docs/ARCHITECTURE.md#the-mcp-server) |
| [`yuna`, accessibility](crates/yuna/src/mcp/accessibility/mod.rs) | What the programs say of their windows' content, on [D-Bus](crates/yuna/src/dbus/mod.rs). | [Accessibility](docs/ARCHITECTURE.md#accessibility) |
| [`yuna`, `ipc`](crates/yuna/src/ipc/server.rs) | The socket `yuna msg` speaks to. | [The IPC socket](docs/ARCHITECTURE.md#the-ipc-socket) |
| [`yuna-types`](crates/yuna-types) | The words every other part shares: the ids of windows, outputs and seats, the geometry, and an output's scale. | [Crates and dependencies](docs/ARCHITECTURE.md#crates-and-dependencies) |
| [`yuna-ipc`](crates/yuna-ipc) | What a caller may ask of Yuna, why Yuna refuses, and what it tells has happened: the commands and the events. | [Crates and dependencies](docs/ARCHITECTURE.md#crates-and-dependencies) |
| [`yuna-layout`](crates/yuna-layout) | Where every window goes: scrolling columns, dwindle, floating windows, special workspaces. | [The layout model](docs/ARCHITECTURE.md#the-layout-model) |
| [`yuna-motion`](crates/yuna-motion) | The animations: it turns the layout's jumps into springs and curves, read at the time each frame is shown. | [Motion](docs/ARCHITECTURE.md#motion) |
| [`yuna-surfaces`](crates/yuna-surfaces) | What a client's commits become, what they wait for and when they apply. | [The queue of commits](docs/ARCHITECTURE.md#the-queue-of-commits) |
| [`yuna-colour`](crates/yuna-colour) | What a surface's or an output's colours mean, and a view's final colour steps, as data. | [Colours](docs/ARCHITECTURE.md#colours) |
| [`yuna-scene`](crates/yuna-scene) | What is on screen, kept as a tree from one frame to the next, and what of it must be drawn again. | [The scene](docs/ARCHITECTURE.md#the-scene-fed-and-checked) |
| [`yuna-render`](crates/yuna-render) | The Vulkan renderer: it draws the scene's lists into images. | [Drawn through Vulkan](docs/ARCHITECTURE.md#drawn-through-vulkan) |
| [`yuna-process`](crates/yuna-process) | The programs Yuna starts: how they are started, contained, watched and ended. | [Crates and dependencies](docs/ARCHITECTURE.md#crates-and-dependencies) |
| [`yuna-wlcs`](crates/yuna-wlcs) | The bridge that lets WLCS, the Wayland conformance suite, test Yuna. | [WLCS](docs/ARCHITECTURE.md#wlcs) |
| [`yuna-bench`](crates/yuna-bench) | The bench that measures Yuna and its rivals the same way, from outside. | [The rivals' bench](docs/ARCHITECTURE.md#the-rivals-bench) |
| The tests | In `crates/*/tests`, and in each module. | [Tests](docs/ARCHITECTURE.md#tests) |

What lives without Yuna has a repository of its own:

- [uwui](https://github.com/HoneySlatt/uwui): the interface framework that will draw what Yuna shows of its own.
- [Hollow](https://github.com/HoneySlatt/Hollow): the desktop shell for Yuna, optional: the bar, the launcher,
  notifications, the lock screen.
- [smithay](https://github.com/HoneySlatt/smithay): the fork of the library Yuna leaves along Stage 2a.

## Read next

- [`docs/ROADMAP.md`](docs/ROADMAP.md): what Yuna is, its quality bar and its stages.
- [`docs/PLAN.md`](docs/PLAN.md): the work in progress.
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md): how the code is organised.
- [`docs/adr/`](docs/adr/README.md): the decisions and why.
- [`docs/survey.md`](docs/survey.md): the facts of the field behind them, with sources.
- [`AGENTS.md`](AGENTS.md): the rules for agents working here.

## Licence

The code is under GPL-3.0-or-later, in [`LICENSE`](LICENSE). The logo is not under it: its author keeps its rights, and
[`logo/README.md`](logo/README.md) says how it may be shown.
