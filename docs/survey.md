# Survey of the field

The facts behind Yuna's first decisions, read in their sources on 2026-11-11. Each section names its
sources; versions and dates are those of that day. Update a fact when it is found wrong; a decision
that rests on it is reopened in an ADR. Every six weeks a field watch reads what the field released
since and adds its own dated section ([ADR-0171](adr/0171-the-field-watched-every-six-weeks-the-updates-with-it.md)).

## Foundations

- **Smithay** ([github.com/Smithay/smithay](https://github.com/Smithay/smithay)): MIT. Latest release
  0.7.0 (2025-06-24); compositors build on git revisions. 234 commits by 60 authors in the six months
  before the survey. GLES, glow and pixman renderers, a multi-GPU wrapper, no Vulkan renderer (its
  main author is writing one, per a comment of 2026-05-12 on pull request 982). Atomic and legacy
  DRM, overlay and cursor planes, direct scanout, `linux-drm-syncobj-v1`, libei, an X11 window
  manager for XWayland. No colour management or HDR: pull requests 982 and 1143 are drafts. No
  tearing (pull requests 1325, 1948, 2276 open). No headless output backend. CI runs part of WLCS
  against its sample compositor, anvil. `AI.md` asks that AI-generated code be flagged in commit
  messages and advises against language models.
- **niri** ([github.com/niri-wm/niri](https://github.com/niri-wm/niri)): GPL-3.0-or-later, v26.04
  (2026-04-25), effectively one maintainer. Scrolling columns, floating windows, tabbed columns; no
  dwindle. Animations on springs or curves. No HDR, tearing or explicit sync. XWayland through
  xwayland-satellite, whose X11 windows are slightly blurry at fractional scales (its issue 479).
  One seat. Property tests of the layout, snapshot tests, a test clock, a headless backend for
  tests. Its contribution policy refuses code written by language models.
- **cosmic-comp** ([github.com/pop-os/cosmic-comp](https://github.com/pop-os/cosmic-comp)):
  GPL-3.0-only, a tiling tree with floating and stacked windows, VRR on fullscreen, no HDR (tracking
  issue 1384), tied to COSMIC's protocols and libcosmic.
- **jay** ([github.com/mahkoh/jay](https://github.com/mahkoh/jay)): GPL-3.0-only, v1.15.0
  (2026-09-28), one author, about 301,000 lines of Rust with no Smithay. Its own Vulkan renderer
  (about 9,900 lines), `wp_color_manager_v1` v3 and HDR10 output (no tone or gamut mapping, per its
  1.10 notes), VRR and tearing modes, explicit sync, headless and virtual outputs, overlay
  ("special") workspaces, XWayland rendered at the highest integer scale then downscaled. An
  i3-like layout, no animation system.
- **Umbriel** ([github.com/noctalia-dev/umbriel](https://github.com/noctalia-dev/umbriel)): MIT,
  C++23 on wlroots 0.20 and a fork of SceneFX, no tagged release. `xwayland_native_resolution` shows
  X11 applications the physical size, so they are sharp.

## HDR and colour

- `color-management-v1` is in wayland-protocols' staging, at version 3 since wayland-protocols 1.49
  (1.50, of 2026-10-29, is the newest). KWin, Mutter, Hyprland, jay, Weston and wlroots 0.20
  implement it; gamescope uses a protocol of its own. Clients: mpv, Kodi, Wine's Wayland driver,
  Mesa's Vulkan WSI, Firefox, Chromium (on by default), GTK, Qt.
- The kernel's per-plane colour pipeline (`COLOR_PIPELINE`) merged in Linux 6.19, with amdgpu and
  i915. KWin, Weston and jay (off by default) use it. The older connector properties
  `HDR_OUTPUT_METADATA` (from 5.3) and `Colorspace` remain.
- **KWin**, the reference most cite
  ([invent.kde.org/plasma/kwin](https://invent.kde.org/plasma/kwin)): colour descriptions and
  pipelines; blending in a gamma 2.2 space; SDR brightness as a reference luminance; tone mapping in
  ICtCp when content is brighter than the output; SDR and HDR ICC profiles; luminance from the
  EDID's HDR static metadata, overridable, 800 cd/m² when missing; night light as a white-point
  change with a final colorimetric step, correct under HDR.
- Hyprland's wiki still marks HDR experimental, and its releases 0.55.1 to 0.57.2 fix HDR bugs.
- What compositors list in `color-management-v1`, read on 2026-11-14 (KWin `01a35d1f`, Mutter
  and Weston `main`, wlroots 0.20.2, jay `ede5bd77`): KWin version 3, parametric, no ICC, no
  `srgb` transfer function ("intentionally not supported"); Mutter version 2, ICC, `srgb` to
  version-1 clients; Weston version 2, ICC; wlroots version 2, gamma 2.2 and PQ; jay version 3,
  no ICC. KWin announces its blending space (gamma 2.2 over BT.2020) as outputs' and surfaces'
  preferred description; jay announces PQ with the display's EDID volume. None caps a client's
  descriptions.
- What clients need from it, read the same day: mpv 0.42 (`video/out/wayland_common.c`) uses it
  only with `parametric`, sets PQ over BT.2020 with 0 / 10,000 / 203 cd/m² and HDR metadata, and
  by default copies its surface's preferred description as its target. Mesa's Vulkan WSI binds
  version 1, exposes a Vulkan colour space when its primaries and transfer function are listed,
  takes a colour surface for sRGB swapchains only when `srgb` is listed, and turns a refused
  description into a lost surface when `extended_target_volume` is listed. GTK 4 binds version 1
  and drops colour management without `srgb`; Chromium needs `parametric`.
- In `color-management-v1` version 1, `max_cll` and `max_fall` outside the target range are a
  protocol error; version 2 drops the rule. Mesa binds version 1.
- `wp_presentation` version 3 (wayland-protocols 1.50) adds the flags `fixed_rate` and
  `variable_rate`; KWin, Mutter and wlroots send version 2, where a VRR output's refresh is its
  fastest rate or 0. No other protocol tells a client that VRR is on. KWin's and Mutter's main
  branches send version 3 since December 2026 ([field watch](#field-watch-of-2026-12-13)).
- No compositor reads panel luminance from DisplayID (libdisplay-info does not parse it yet), models
  an OLED's automatic brightness limiting, or protects OLEDs from burn-in.
- No Wayland protocol lets a client ask for a refresh rate; no compositor switches the rate itself
  for 23.976, 24 or 25 fps video. KWin's open merge request 9882 proposes `content-frame-rate-v1`.

## VRR flicker

- OLED gamma is tuned for one refresh rate; a change of rate shifts dark greys
  ([TFTCentral, 2025-06-05](https://tftcentral.co.uk/articles/exploring-and-testing-oled-vrr-flicker);
  [RTINGS](https://www.rtings.com/monitor/learn/research/vrr-flicker)). On QD-OLED, TFTCentral finds
  short spikes at random rates, more frequent at low rates. RTINGS notes visible VRR flicker on the
  PG32UCDM.
- The PG32UCDM's firmware (MCM112, 2026-09-22) has no anti-flicker setting; ASUS's "OLED
  Anti-Flicker", on other models, narrows the VRR range (for example 160 to 240 Hz).
- On Linux desktops, the rate falls to the panel's minimum at rest and jumps on each cursor move
  (KDE bug 477016). Mitigations shipped: VRR on fullscreen only (KWin's default "Automatic", Hyprland
  2 and 3, niri `on-demand`), cursor updates that do not raise the rate (Hyprland
  `no_break_fs_vrr`, niri `skip-cursor-only-updates-during-vrr`, KWin merge request 7700). KWin
  turned adaptive sync off by default (merge request 7684), citing flicker "we can't properly limit
  without new KMS APIs". No compositor limits the rate's change per frame or holds a floor.
- amdgpu repeats frames below the panel's minimum (BTR, `freesync.c`, Linux master `97d73c82`,
  2026-11-13, the same as 6.17): from the time between the last two flips it picks `n`
  refreshes of equal, fixed length near the range's middle, with hysteresis; at 48–240 Hz, a
  24 fps film gets 3 refreshes of 13.9 ms. Ranges under 2× take `apply_fixed_refresh`, which
  holds the top rate after five slow frames. KMS exposes only a `VRR_ENABLED` boolean.
- In amdgpu's display code (Linux `e0d8e8de`, 2026-11-08, the same in 7.3): BTR's flip
  timestamp is taken in the commit's plane loop; its writes of the refresh's range are deferred
  from the vertical-update interrupt to a worker that takes the lock the flip holds; after five
  flips close to a vertical update, a workaround holds the top rate and skips BTR; the commit
  waits in 1 ms steps while the CRTC is in its blank. A flip event's time is the next active
  area's start.
- Under VRR, KWin, Mutter, niri and gamescope aim a frame at the last presentation plus 1/max and
  report the page flip's time; KWin and gamescope hold cursor-only updates, Mutter coalesces at
  30 Hz, gamescope can hold the Steam interface at its rate; none limits how fast the rate
  changes (KWin `01a35d1f`, Mutter `35f64c3d`, gamescope `56603967`).
- The owner's monitor's EDID (read 2026-11-14): 48–240 Hz, PQ and BT.2020, desired content
  luminance 1015.2 cd/m², 265.0 on a frame's average.

## Games

- No desktop compositor upscales games; gamescope offers FSR, NIS and others, a frame limiter and
  HDR.
- Tearing control: KWin, Hyprland, sway, jay; not niri or COSMIC. Games are recognised by the
  `content-type-v1` hint (Hyprland, KWin, Umbriel).
- XWayland at fractional scale: KWin lets applications scale themselves; Hyprland's
  `force_zero_scaling`; Umbriel's native resolution; jay's downscaled mode; COSMIC's
  `descale_xwayland`.
- XWayland across outputs of different scales (read on 2026-11-14): X11 has one scale for every
  output, and no compositor found keeps an X11 window both sharp and the right size on each.
  - Umbriel's native resolution draws X11 at the largest output's scale and does not correct it
    elsewhere ([its configuration
    reference](https://github.com/noctalia-dev/umbriel/blob/main/docs/user/configuration.md)). Seen
    by the owner on 2026-11-14: an X11 window sharp on an output at 1.5 stays 1.5 times too large
    when moved to an output at 1.
  - KWin's "apply scaling themselves" has the same limit (KDE bugs
    [459183](https://bugs.kde.org/show_bug.cgi?id=459183) and
    [474738](https://bugs.kde.org/show_bug.cgi?id=474738)). Its developers call downscaling on one
    of the screens unavoidable with one XWayland, and name one XWayland per application as a
    possible future fix ([502390](https://bugs.kde.org/show_bug.cgi?id=502390)).
  - The approach proposed at Linux Plumbers 2019 ([Roman Gilg, "XWayland multi
    DPI"](https://lpc.events/event/5/contributions/358/attachments/457/712/xwayland_multi_dpi.pdf)):
    X11 draws at the largest scale, and the compositor scales each window down on outputs of a
    smaller scale. It is sharp on the largest scale, the right size everywhere and a little softer
    on smaller scales.
- No measured comparison of compositors' power was found; only users' reports.

## XWayland

Read on 2026-11-14 for M1.8's design, in each project's source unless a document is named;
Xwayland at its tags 24.1.15 and 26.0.99.904 (both 2026-11-10); the pinned nixpkgs has 24.1.14.

- **Xwayland.** Rootless, it always draws at buffer scale 1 and learns each output's size and
  position from `xdg_output`'s logical values only (`hw/xwayland/xwayland-output.c`): a compositor
  sets X11's scale by what it reports. With `-wm`, it listens on its sockets only once a client
  owns `WM_S0` (`xwayland.c`); `-initfd` is a socket accepted at once, for setup clients.
  `-terminate <delay>` fires only when every client left has XFixes' disconnection mode set
  (`dix/dispatch.c`). Without `-auth` it admits any process of the same user (`os/access.c`).
  `xwayland-shell-v1` since 23.1. The `_XWAYLAND_GLOBAL_OUTPUT_SCALE` property is a draft merge
  request (733), in no release.
- **Mode emulation.** With `wp_viewporter`, a fullscreen client may set a smaller RandR or vidmode
  mode; Xwayland gives its surface a viewport to the output's size and converts its pointer. 24.1
  lists the output's current size, then common modes no larger; 26.1 lists the native mode first
  (merge request 2095). A window gets its viewport only at the output's origin with exactly the
  emulated size; the rectangles are in `_XWAYLAND_RANDR_EMU_MONITOR_RECTS`.
- **KWin** (master, 2026-11-14): Xwayland on the first connection, `-terminate 10` since
  2026-11-03; one scale for X11, the largest output's, through a per-client scale on Xwayland's
  connection; Plasma writes `Xft.dpi` with `xrdb`. **Mutter** (main, 2026-11-13): on demand by
  default; native scaling, non-experimental since 50, uses the ceiling of the largest scale.
  **cosmic-comp** (2026-11-10): Smithay's `client_scale` and XSETTINGS, one scale. **Hyprland**
  (2026-11-13): starts Xwayland at once; `force_zero_scaling` shows X11 at physical size.
  **sway** and wlroots 0.20: lazy start. None corrects an X11 window's size per output.
- **xwayland-satellite** 0.8.3 (2026-09-24, MPL-2.0, two maintainers, an async rewrite under way,
  its issue 373): with mixed scales it gives X11 the smallest (`server/mod.rs`); supersampling is
  its open pull request 452; no drag and drop from Wayland to X11 (pull request 534). Its issue
  479 is a one-pixel rounding at 1.25. niri 25.08 holds the X11 sockets and spawns it on the first
  connection.
- **gamescope** (2026-11-12): a nested Xwayland whose one output is the game's resolution, scaled
  by gamescope's own compositor (FSR, NIS, integer).
- **Wine** (11.22) does not read `Xft.dpi`: its DPI is the registry's `LogPixels`, 96 by default;
  under X11 it sets real RandR modes. Valve's Proton runs `winex11` by default and documents a
  fullscreen upscaling of its own.
- **Smithay's `xwayland` module** at Yuna's pin: 8,168 lines; spawns Xwayland at once, with no
  `-initfd` and no on-demand start; takes `WM_S0` first; waits on X11 replies in its event
  handling; three `unwrap`s an X11 client's messages reach (`xwm/mod.rs:2463`, `:2755`, `:2800`);
  open issues 1209 (deadlock when Xwayland crashes), 1410 (no exit event), 1117 and 1562 (leaks).
  Its `client_scale` rounds a surface's size to whole logical units before drawing
  (`backend/renderer/utils/wayland.rs`).
- No published figure of Xwayland's memory or start time was found: Yuna measures its own.
- No compositor runs one Xwayland per seat or per security context; Xwayland's issue 1383 asks for
  an unprivileged mode for sandboxes.

## Surviving a crash

- KWin's wrapper keeps the Wayland socket and restarts KWin; Qt 6 reconnects with
  `QT_WAYLAND_RECONNECT`; GTK's reconnection is a draft; SDL's is disabled
  ([KDE wiki, Restarting](https://invent.kde.org/plasma/kwin/-/wikis/Restarting)).
  [wl-restart](https://github.com/Ferdi265/wl-restart) does the same for other compositors.
- `xdg-session-management-v1` is in staging since 2026-03; KWin and Mutter implement it.

## Testing and automation

- WLCS, Mir's conformance suite, runs in Smithay's CI on anvil. niri tests its layout with property
  tests and snapshots on a test clock. KWin's integration tests run on a virtual backend with
  llvmpipe. Weston alone compares renders with reference images. wl-fuzzer
  targets sway and labwc; no other compositor was found fuzzed
  ([below](#input-in-the-rivals-and-wlcs-read-on-2026-12-25)).
- libei/EIS in KWin, Mutter, Hyprland and Smithay; `ext-image-copy-capture-v1` in wlroots, Hyprland,
  Smithay, niri and COSMIC; `security-context-v1` in wlroots, Hyprland, Smithay, niri, COSMIC and
  KWin.
- Shells: Quickshell needs `wlr-layer-shell`, `ext-session-lock-v1`, foreign toplevel management,
  `ext-workspace-v1` and image capture.

## Hidden workspaces

- Hyprland sends frame callbacks only to shown workspaces; niri sends hidden windows about one a
  second (`FRAME_CALLBACK_THROTTLE`, 995 ms); KWin suspends hidden windows unless held for
  offscreen rendering; Mutter suspends them after 3 s. None renders a hidden workspace at full rate
  by default.

## Animations

Read in their sources on 2026-11-14: niri `73a04441` (`src/animation/`, `src/layout/scrolling.rs`,
`monitor.rs`, `src/niri.rs`), hyprutils `ab978a33` and Hyprland `0767f634`, KWin `c90230b7`
(`src/effect/springmotion.cpp`, `animationclock`), libadwaita `main` of 2026-11-07, Apple's
`SwiftUI.Spring` documentation and WWDC23 session 10158.

- **The spring.** All solve `x'' + c x' + k x = 0`, mass 1, around the target. niri and
  libadwaita evaluate it in closed form from (from, to, velocity, start); Hyprland steps a
  normalised (value, velocity) by the elapsed time, exactly since hyprutils PR #110
  (2026-05-22), by Euler with a clamped step before; KWin integrates it by RK4 at 10 ms.
- **Its parameters.** niri, KWin, libadwaita and Android: damping ratio and stiffness. Hyprland:
  mass, stiffness and damping. SwiftUI: duration and bounce, where stiffness = (2π/duration)² and
  bounce = 1 − damping ratio for bounce ≥ 0; its "duration" is perceptual, not the time to rest.
- **When it ends.** niri and libadwaita compute a duration once, from the envelope `e^(−βt)`
  falling under epsilon; for a critically damped spring this ignores the factor `1 + ωt`, and
  niri ends a 1,280-unit move about 2 physical pixels short at scale 1.5, then jumps.
  Hyprland ends on epsilons of position and velocity; KWin on one epsilon of 1 pixel for both.
- **Interrupted.** Hyprland's springs and SwiftUI keep the velocity; niri restarts the camera
  and the workspace switch at velocity 0 (its own `FIXME`s); Hyprland's Bézier curves restart
  from the current value over their full duration. Springs since Hyprland 0.55 (2026-05-09).
- **The scrolling view.** niri keeps one camera per workspace, relative to the active column,
  and gives each moved column an offset that decays to 0, so that logical positions jump and
  nothing on screen does; its workspace switch is one fractional index over the whole stack.
  Hyprland animates the leaving and the entering workspace each by its own offset or alpha.
- **Time.** niri samples every animation at the frame's predicted presentation, KWin at the
  view's next presentation, with a step capped at one 60 Hz period; libadwaita at GDK's frame
  time. Hyprland ticks every millisecond on the wall clock.
- **Tests.** niri's layout runs on a frozen clock that tests advance by milliseconds, with linear
  1,000 ms animations so that positions are exact, and snapshots them; random sequences of
  operations check its invariants.
- **Pointer.** niri does not refresh the pointer's focus while a transition runs under it, and
  hit-tests the positions it draws.
- **Defaults.** niri: springs of ratio 1 and stiffness 800 for the view and windows, 1,000 for
  workspaces; a 150 ms fade to open and to close. Hyprland's example: a spring of ratio 0.785 for
  windows; a fade for workspaces.

## When a frame is drawn

Read in their sources on 2026-11-12, at the commits named; latencies are derived from the code,
not published. T is the refresh period.

- **niri** (`589bc406`, `src/niri.rs`, `src/backend/tty.rs`): an idle output draws a commit at
  once; a commit while a frame waits for vblank is drawn just after it. No prediction, no margin.
  Frame callbacks after drawing, at most one per surface per refresh cycle, "to prevent
  empty-damage commit busy loops". Its headless backend presents at once, refresh
  unknown.
- **sway** (`1652c54b`, `sway-output(5)`): `max_render_time off`, the default, composites right
  after the refresh, about 2T for an animating client; `max_render_time <ms>` composites that
  long before the next refresh, set by hand. wlroots' headless backend (`72956e71`) sends
  `frame` from a timer, 60 Hz by default.
- **KWin** (`ad9ba773`, `src/core/renderloop.cpp`, `renderjournal.cpp`,
  `src/backends/drm/drm_commit_thread.cpp`): composites at the next vblank minus the expected
  compositing time, capped at 2T: an exponential average of render times, each measured from
  the scheduled wake-up and at least 2 ms, plus twice a decaying peak of overshoot, plus a safety
  margin of the mode's vblank time and 1 ms, raised at once on a miss. After 100 idle refreshes it
  starts at once. Its latency setting was removed in 2023 for "one hardcoded algorithm". Frame
  callbacks after compositing; its virtual output sends `presented` from a timer at the frame's
  target.
- **Mutter** (`5bdc78fd`, `clutter/clutter/clutter-frame-clock.c`): dispatches at the next
  presentation minus its longest update time and margins (1 ms and up to T/4, raised on a miss),
  capped at 3T; after an idle period it dispatches at once, for "lowest average latency for
  sporadic user input".
- **gamescope** (`865a71c4`, `src/vblankmanager.cpp`): wakes at vblank minus a decaying peak of its
  draw time, which jumps up at once, and a red zone of 1.65 ms; under T.
- **Smithay** (`9ff2c5a4`) ships no scheduler; anvil repaints a fixed 0.6 T after each vblank.
- Mesa's Vulkan WSI ends `vkWaitForPresentKHR` when `wp_presentation_feedback.presented` arrives,
  whatever time it carries; its FIFO mode uses the `fifo-v1` and `commit-timing-v1` protocols
  where offered.

## Agents and MCP

Read on 2026-11-13 (modelcontextprotocol.io, the clients' documentation, crates.io, GitHub).

- **MCP 2026-07-28** (released 2026-07-28): stateless. No `initialize`; each request carries
  `io.modelcontextprotocol/protocolVersion` and the client's capabilities in `_meta`; servers
  answer `server/discover`; a server must not rely on earlier requests of the same connection;
  -32022 answers an unsupported revision. Revision 2025-11-25 and earlier open with `initialize`
  and `notifications/initialized`.
- **stdio**: the client starts the server; one JSON-RPC message per line; nothing but MCP on
  standard output; logs on standard error; the server exits when its input closes.
- **Clients**: Claude Code accepts stdio and HTTP, warns past 10,000 tokens of tool output and
  caps it at 25,000; Codex accepts stdio and Streamable HTTP, 60 s per call by default; OpenCode
  accepts a command or a URL and speaks the old revision by default. None documents Unix sockets.
- **Images**: `{"type": "image", "data": <base64>, "mimeType": "image/png"}`. Claude's API takes
  at most 5 MB of base64 and 8,000 pixels a side, and scales past 2,576 pixels on the long edge;
  the model answers in the coordinates of the image it sees.
- **rmcp** 3.10.0, the official Rust SDK: Apache-2.0, older contributions MIT; both revisions;
  tokio required. Other Rust crates (rust-mcp-sdk, pmcp, turbomcp) are smaller and use tokio too.
- **Prior art**: kwin-mcp (MIT) starts a private `kwin_wayland --virtual`, gives input through
  KWin's EIS interface and captures through ScreenShot2, over stdio, screenshots as files by
  default; computer-use-linux (MIT, Rust) speaks stdio or loopback HTTP with a token; swampcy
  drives a headless sway; computer-use-mcp (Rust, rmcp) a nested sway. niri's IPC is JSON lines
  inside calloop. gamescope makes itself subreaper to end a program's whole tree.
- **Seats**: upstream Smithay announces each `wl_seat` global to every client, with no filter per
  client; GLFW keeps the first seat it sees, SDL2 one input for all seats, vkcube the first
  pointer.

### The clients on the wire

Read again on 2026-12-13, from each client's source at its tag (Codex `rust-v0.174.0`, rmcp 3.6.0;
OpenCode `v2.5.0`, `@modelcontextprotocol/client` 2.4.0), Claude Code's documentation and
changelog, and seen on the wire for Codex and Claude Code through a server that logged their
lines. This supersedes the *Clients* line above where they differ.

| | Claude Code 2.1.337 | Codex 0.174.0 | OpenCode 2.5.0 |
|---|---|---|---|
| First request on stdio | `server/discover`, 2026-07-28 (seen) | `server/discover`, 2026-07-28 (seen) | `server/discover`, 2026-07-28 (source); connected to `yuna mcp` and listed its 14 tools on 2026-12-14 |
| Falls back to `initialize` | on an error or silence; asks `2025-11-25` (inferred, not public) | on an error or silence; asks `2025-06-18`, accepts any answer | on an error or silence within 5 s; asks `2025-11-25`, disconnects on a revision it does not list |
| What its model reads of a result | not public; images shown inline | `structuredContent` alone when present, `content` and its images dropped; else `content` | `content`; `structuredContent` only when `content` is empty |
| Its model's share of a result | 25,000 tokens by default (`MAX_MCP_OUTPUT_TOKENS`); a text over 50,000 characters saved to a file | a per-model limit, 10,000 bytes when the model names none | 2,000 lines or 50 KiB, the rest saved to a file |
| A line from the server | not documented | 8 MiB at most on the 2026-07-28 path; a longer line closes the connection | 16 MiB at most; a longer line closes the connection |
| A call's time | `MCP_TOOL_TIMEOUT`, about 28 hours by default | 300 s in the code (60 s in its documentation) | 12 hours |

- Codex 0.174.0 speaks only OpenAI's Responses API (`wire_api = "chat"` is "no longer
  supported"): it cannot use a model served only through Chat Completions, DeepSeek's among them.
- OpenCode 2.5.0 is MIT-licensed, packaged in nixpkgs as `opencode`, runs headless with
  `opencode run`, and lists free models of its own (`opencode/...-free`). Version 2 starts a
  background service unless given `--standalone`. By default it hands a server's tools to its
  model through *Code Mode*, a tool that runs code calling them; `"codemode": false` in a server's
  configuration lists them as tools of their own, and `permissions` rules (`action`, `resource`,
  `effect`) deny or allow tools by name, `<server>_<tool>`.

### One MCP connection, several workers

Read on 2026-12-25 for
[ADR-0222](adr/0222-yuna-mcp-a-small-front-that-starts-a-yuna-for-each-seat.md): the specification
at `88fe441`, Claude Code's documentation, Codex `rust-v0.180.0`, OpenCode `v2.6.7`, Playwright's
`main` at `d1e04e6`, Chrome DevTools MCP 1.17.0, supergateway at `f4b7d14`. No client was run.

- **The specification, 2026-07-28.** A client may interleave unrelated requests; state kept between
  requests must be named by an explicit identifier
  ([basic](https://raw.githubusercontent.com/modelcontextprotocol/modelcontextprotocol/88fe441100626c7a07778661ce13ae4491e116c9/docs/specification/2026-07-28/basic/index.mdx)).
  A call against an unknown or expired handle should return a tool error that says so, "so the model
  can recover by creating a new one"
  ([tools](https://raw.githubusercontent.com/modelcontextprotocol/modelcontextprotocol/88fe441100626c7a07778661ce13ae4491e116c9/docs/specification/2026-07-28/server/tools.mdx)).
  Once a request is cancelled, a server on stdio sends nothing more for it
  ([stdio](https://raw.githubusercontent.com/modelcontextprotocol/modelcontextprotocol/88fe441100626c7a07778661ce13ae4491e116c9/docs/specification/2026-07-28/basic/transports/stdio.mdx)).
  No message was found by which a server tells that something died between calls.
- **Calls at the same time.** Claude Code runs in parallel the tools marked `readOnlyHint` and the
  others in turn; its subagents share their parent's connection
  ([MCP](https://code.claude.com/docs/en/mcp.md), [agent
  loop](https://code.claude.com/docs/en/agent-sdk/agent-loop.md)). Codex does so for a server set to
  allow it, or for tools marked `readOnlyHint`
  ([source](https://raw.githubusercontent.com/openai/codex/cc8ab2ea5654c15673ca3095fee461c88429a0c3/codex-rs/core/src/tools/handlers/mcp.rs)).
  No lock by call was seen in OpenCode.
- **A server that dies.** Claude Code asks its user to reconnect it, and starts it again at the next
  call in `claude -p` alone; OpenCode starts it again at the next call
  ([source](https://raw.githubusercontent.com/anomalyco/opencode/e78283a2217c8c7501c5b45a4687ab1781f8e8c2/packages/core/src/mcp/index.ts));
  Codex answers that the server is not connected
  ([source](https://raw.githubusercontent.com/openai/codex/cc8ab2ea5654c15673ca3095fee461c88429a0c3/codex-rs/codex-mcp/src/connection_manager.rs)).
- **Servers that hold a browser.** Playwright's starts it at the first tool call, and again at the
  next call after a crash, with no notice found
  ([source](https://raw.githubusercontent.com/microsoft/playwright/d1e04e6a123802949452704adbae8126e7f86165/packages/playwright-core/src/tools/utils/mcp/server.ts)).
  Chrome DevTools' does the same and says so: "the browser was restarted or reconnected since the
  last call. Page ids have changed."
  ([source](https://raw.githubusercontent.com/ChromeDevTools/chrome-devtools-mcp/chrome-devtools-mcp-v1.17.0/src/McpResponse.ts)),
  after a report that old ids then named other pages
  ([#2339](https://github.com/ChromeDevTools/chrome-devtools-mcp/issues/2339)).
- **A process for each session.** supergateway starts one; when it exits, its pending calls fail and
  its session is forgotten, later calls getting "Session not found"
  ([source](https://raw.githubusercontent.com/supercorp-ai/supergateway/f4b7d14b62bdceac011672cc2a33bc226b5b0000/src/gateways/statefulSessions.ts)).
  No server was found that keeps a process for each handle given as an argument.
- **Ending a child surely.** `PR_SET_PDEATHSIG` fires when the parent's *thread* that made the child
  ends, and not if the parent was gone before the call
  ([prctl](https://man7.org/linux/man-pages/man2/PR_SET_PDEATHSIG.2const.html)). When a pid
  namespace's init ends, the kernel kills all that is in it
  ([pid_namespaces](https://man7.org/linux/man-pages/man7/pid_namespaces.7.html)).

## An own base and Vulkan

Read on 2026-11-13 for the design study of [ADR-0039](adr/0039-leaving-smithay-step-by-step.md)
to [ADR-0042](adr/0042-main-on-smithays-fork.md).

- **jay** ([github.com/mahkoh/jay](https://github.com/mahkoh/jay)): first commit 2022-01-02;
  about 60,000 hand-written lines and its author its only user by 2022-05-31 (issue 37); 1.0 on
  2024-04-07; 3,218 commits, 97 % by one author. Its own wire protocol, generated from text
  descriptions (`wire/`, `build/wire.rs`); its own io_uring loop; its own DRM ioctls; FFI to
  libgbm and libinput; its own XKB (`kbvm`); logind over its own D-Bus client; its own X11 window
  manager. Its Vulkan renderer (about 9,800 lines, Vulkan 1.3) is the default, OpenGL kept for
  older hardware; colour works only on Vulkan. Its open defects are mostly drivers': NVIDIA,
  colour pipelines, atomic commits, `VK_ERROR_DEVICE_LOST`. In 2022 its author refused wayland-rs
  because no compositor in daily use was built on it.
- **Bases**: Mutter, KWin, wlroots, Weston, Mir, Louvre and Hyprland write their own handlers and
  link libwayland-server. Hyprland replaced wlroots in 2024 with its own backend, aquamarine, and
  kept libwayland ([blog.vaxry.net](https://blog.vaxry.net/articles/2024-wlrootsRewrite)). No
  other Rust compositor without Smithay was found in daily use.
- **wayland-rs** ([github.com/Smithay/wayland-rs](https://github.com/Smithay/wayland-rs)):
  wayland-server filters globals per client (`GlobalDispatch::can_view`); wayland-backend bounds a
  client's buffer at 4,096 bytes and its file descriptors at 28 a message, and tests each case
  against libwayland. A message of more than four arguments allocates when dispatched (pull
  request 985). No measured benchmark of its dispatch was found. No `AI.md` in wayland-rs,
  calloop, drm-rs or gbm.rs; Smithay's covers contributions to Smithay.
- **Smithay**: its Vulkan renderer is draft pull request 2165 (opened 2026-09-09, "very early");
  its author on colour (pull request 982, 2026-05-12): "I am not sure I'll bother implementing
  HDR support for the GL renderer". CI runs four groups of WLCS.
- **Vulkan in compositors**: HDR through Vulkan in production in jay and gamescope only. wlroots
  tries GLES2 before Vulkan, does colour only on Vulkan, and has HDR banding there (issue 4131).
  KWin does HDR in OpenGL; its Vulkan renderer is planned (issue 169, open since 2023). Mutter and
  Hyprland have none. No published figure compares a compositor's frame cost, latency or power in
  GL and Vulkan; one user report (wlroots issue 4035, Intel) has Vulkan using more power.
- **Drivers** (Mesa 26.3.0 source): RADV, ANV and lavapipe offer dmabuf import, DRM format
  modifiers, foreign queues, external semaphores and fences, and timeline semaphores; lavapipe
  offers modifiers only with `/dev/udmabuf`. RADV gives the kernel every imported buffer with every
  submission, which then waits for what other programs draw in them
  ([ADR-0210](adr/0210-clients-dmabufs-with-vulkan-imported-while-shown-and-let-go-before-the-frame-that-no-longer-shows-them.md)).
  A device may bound its allocations: RADV, ANV, lavapipe and turnip give none, NVK 4,096 (26.3.2;
  NVIDIA's own driver not read). RADV reports Vulkan 1.4 on GFX9, the laptop's Vega 3,
  without `host_image_copy`. jay says modifiers fail on AMD before RX 5000; the kernel lists
  modifiers for Raven. The laptop itself is unread.
- **Bindings**: `ash` 0.38 has had no release since 2024-04-01; `jay-ash` regenerates its
  bindings every six hours; `vulkanalia` is maintained; `shaderc-rs` is archived; `naga` is pure
  Rust. Read again on 2026-12-24, with the shader compilers:
  [ADR-0203](adr/0203-the-vulkan-binding-ash.md),
  [ADR-0204](adr/0204-the-shaders-in-glsl-compiled-by-glslang.md).

## Wayland protocols: the rivals and the clients

Read on 2026-11-14 from wayland.app's compositor tables and the compositors' own sources: niri
26.04, KWin 6.8.3, Hyprland 0.57.2, Sway 1.12, Mutter 51 (Mutter from wayland.app and its `main`
file list only). `Y` offered, `Yn` at version n, `N` not found, `?` unknown, `c` behind an option,
`*` from wayland.app alone. Private protocols of KDE, Hyprland and GTK, and experimental `xx-`
drafts, are left out. [ADR-0126](adr/0126-yuna-and-the-owners-other-projects.md)
makes `docs/protocols.md` the list Yuna keeps from this.

| Protocol | Status | What it does | niri | KWin | Hyprland | Sway | Mutter |
|---|---|---|---|---|---|---|---|
| wayland | core | Core: compositor, shm, seat, output, data device, subcompositor, fixes | Y | Y | Y | Y | Y* |
| linux-dmabuf-v1 | stable | Share GPU buffers with clients, with format feedback | Y | Y5 | Y5 | Y | Y5* |
| presentation-time | stable | Tell clients when a frame was shown | Y | Y2 | Y2 | Y | Y2* |
| tablet-v2 | stable | Drawing tablets | Y | Y2 | Y1 | Y | Y2* |
| viewporter | stable | Crop and scale a surface | Y | Y1 | Y1 | Y | Y1* |
| xdg-shell | stable | Application windows: toplevels and popups | Y | Y6 | Y7 | Y | Y7* |
| alpha-modifier-v1 | staging | Constant opacity for a surface | N | Y1 | Y1 | Y | N* |
| color-management-v1 | staging | Colour spaces, HDR, image descriptions | N | Y2 | Y3c | Y2 | Y2* |
| color-representation-v1 | staging | Pixel format hints: matrix, range, alpha mode | N | Y1 | N | Y | Y1* |
| commit-timing-v1 | staging | Present a commit at a chosen time | N | Yc | Yc | N | Y1* |
| content-type-v1 | staging | Hint: video, game, photo | N | Y1 | Y1 | Y1 | N* |
| cursor-shape-v1 | staging | Client names a cursor shape; compositor draws it | Y | Y2 | Y2 | Y2 | Y2* |
| drm-lease-v1 | staging | Lend a display to a VR client | Y | Y1 | Y1 | Y | Y1* |
| ext-background-effect-v1 | staging | Ask for blur behind a surface | Y | Y1 | Y1 | N | Y1* |
| ext-data-control-v1 | staging | Clipboard managers (read and set selections) | Y | Y1 | Y1 | Y1 | N* |
| ext-foreign-toplevel-list-v1 | staging | List windows for taskbars (read only) | Y1* | N | Y1 | Y | N* |
| ext-idle-notify-v1 | staging | Tell a client when the user is idle | Y | Y2 | Y2 | Y | N* |
| ext-image-capture-source-v1 | staging | Pick what to capture: output or window | N (main: Y) | N | Y | Y1 | N* |
| ext-image-copy-capture-v1 | staging | Copy a captured source into client buffers | N (main: Y) | N | Y1 | Y1 | N* |
| ext-session-lock-v1 | staging | Screen lockers | Y | N | Y1 | Y | N* |
| ext-transient-seat-v1 | staging | Short-lived seats for remote input | N | N | N | Y | N* |
| ext-workspace-v1 | staging | List and switch workspaces | Y | N | Y1 | N | N* |
| fifo-v1 | staging | Frame queue: a commit waits for the next refresh (vsync) | N | Y1 | Y1 | N | Y1* |
| fractional-scale-v1 | staging | Tell a surface its fractional scale | Y | Y1 | Y1 | Y1 | Y1* |
| linux-drm-syncobj-v1 | staging | Explicit GPU sync with timelines | N | Y1 | Y1 | Y1 | Y1* |
| pointer-warp-v1 | staging | Client moves the pointer | N | Y1 | Y1 | N | Y1* |
| security-context-v1 | staging | Sandboxed clients get a restricted socket | Y | Y1 | Y1 | Y | N* |
| single-pixel-buffer-v1 | staging | One-colour buffers without memory | N, in its tests alone ([field watch](#field-watch-of-2026-12-13)) | Y1 | Y1 | Y | Y1* |
| tearing-control-v1 | staging | Allow tearing (async present) for a surface | N | Y1 | Y1 | Y1 | N* |
| xdg-activation-v1 | staging | Ask to focus a window with a token | Y | Y1 | Y1 | Y | Y1* |
| xdg-dialog-v1 | staging | Mark a toplevel as a modal dialog | N | Y1 | Y1 | N | Y1* |
| xdg-system-bell-v1 | staging | System bell | N | Y1 | Y1 | N | Y1* |
| xdg-toplevel-drag-v1 | staging | Drag a whole toplevel (tab tear-off) | N | Y1 | N | N | Y1* |
| xdg-toplevel-icon-v1 | staging | Window icons | N | Y1 | N | N | N* |
| xdg-toplevel-tag-v1 | staging | Tag a window so placement is remembered | N | Y1 | Y1 | Y1 | Y1* |
| xwayland-shell-v1 | staging | Pair X11 windows with surfaces (Xwayland) | N | Y | Y1 | ? | N* |
| fullscreen-shell-unstable-v1 | unstable | Fullscreen shell for kiosks | N | N | N | N | ? |
| idle-inhibit-unstable-v1 | unstable | Stop idle and screen blanking | Y | Y1 | Y1 | Y | Y1* |
| input-method-unstable-v1 | unstable | Old input methods and input panel | N | Y | N | N | N* |
| input-timestamps-unstable-v1 | unstable | High-resolution input timestamps | N | N | N | N | N* |
| keyboard-shortcuts-inhibit-unstable-v1 | unstable | Let a client take the compositor shortcuts | Y | Y1 | Y1 | Y | Y1* |
| linux-explicit-synchronization-unstable-v1 | unstable | Old explicit sync with fences (replaced) | N | N | N | N | N* |
| pointer-constraints-unstable-v1 | unstable | Lock or confine the pointer | Y | Y1 | Y1 | Y | Y1* |
| pointer-gestures-unstable-v1 | unstable | Swipe, pinch and hold gestures | Y | Y3 | Y3 | Y | Y3* |
| primary-selection-unstable-v1 | unstable | Middle-click paste selection | Y | Y1 | Y1 | Y | Y1* |
| relative-pointer-unstable-v1 | unstable | Unaccelerated relative motion | Y | Y1 | Y1 | Y | Y1* |
| text-input-unstable-v3 | unstable | Text input from IME to client | Y | Y2 | Y1 | Y | Y2* |
| xdg-decoration-unstable-v1 | unstable | Server-side or client-side title bars | Y | Y2 | Y2 | Y | N* |
| xdg-foreign-unstable-v2 | unstable | Parent a window to another process's window | Y | Y | Y | Y | Y* |
| xdg-output-unstable-v1 | unstable | Logical output position, size and name | Y | Y3 | Y3 | Y | Y3* |
| xwayland-keyboard-grab-unstable-v1 | unstable | X11 keyboard grabs under Xwayland | N | Y | N | ? | Y (main) |
| input-method-unstable-v2 | unstable | Input methods (IME) | Y | N | Y1 | Y | N* |
| virtual-keyboard-unstable-v1 | unstable | Fake keyboard input | Y | N | Y1 | Y | N* |
| wayland-drm | legacy Mesa | Old Mesa buffer sharing (replaced by dmabuf) | Y2* | N | Y2 | N | N* |
| wlr-data-control-unstable-v1 | wlr | Clipboard managers (wlroots version) | Y | N | Y2 | Y | N* |
| wlr-export-dmabuf-unstable-v1 | wlr | Old screen capture as dmabuf | N | N | N | Y | N* |
| wlr-foreign-toplevel-management-unstable-v1 | wlr | List and control windows (taskbars) | Y | N | Y3 | Y | N* |
| wlr-gamma-control-unstable-v1 | wlr | Set output gamma tables (night light) | Y | N | Y1 | Y1 | N* |
| wlr-input-inhibitor-unstable-v1 | wlr | Grab all input (old lockers) | N | N | N | N | ? |
| wlr-layer-shell-unstable-v1 | wlr | Panels, wallpapers, overlays | Y | Y5 | Y5 | Y | N* |
| wlr-output-management-unstable-v1 | wlr | Configure outputs (modes, scale, position) | Y | N | Y4 | Y | N* |
| wlr-output-power-management-unstable-v1 | wlr | Turn outputs on and off (DPMS) | N | N | Y1 | Y | N* |
| wlr-screencopy-unstable-v1 | wlr | Screenshots and screen capture | Y | N | Y3 | Y | N* |
| wlr-virtual-pointer-unstable-v1 | wlr | Fake pointer input | Y | N | Y2 | Y | N* |
| xdg-session-management-v1 | staging | Save and restore app windows between sessions | N | Y | N | N | Y (main) |
| text-input-unstable-v1 | unstable | Old text input (legacy) | N | Y | Y1 | N | ? |
| xdg-foreign-unstable-v1 | unstable | Old xdg-foreign (replaced by v2) | N | N | N | Y | Y (main) |

What clients bind, read in their sources on 2026-11-14:

- **Mesa's Vulkan WSI** (`wsi_common_wayland.c`, main): `linux-drm-syncobj`, presentation time,
  `tearing-control`, `fifo-v1`, `commit-timing-v1` (with timestamps on), `color-management`,
  `linux-dmabuf` v3 or later. Every Vulkan client through Mesa, DXVK and VKD3D included.
- **SDL3** (`SDL_waylandvideo.c`, main): relative pointer, pointer constraints, keyboard shortcuts
  inhibit, idle inhibit, activation, fractional scale, cursor shape, and others. Whether it sends
  `content-type` was not settled.
- **Wine's `winewayland.drv`** (master): pointer constraints, relative pointer, `wlr-data-control`
  (not the `ext-` one), text input v3, toplevel icon, pointer warp, colour management. Whether
  Proton uses it by default is unknown.
- **Xwayland** (master): `xwayland-shell` (rootless), `tearing-control`, `drm-lease`, relative
  pointer, pointer constraints, `xwayland-keyboard-grab`, keyboard shortcuts inhibit,
  `linux-drm-syncobj`.
- **Flatpak** (main): `security-context-v1`, when built with it.
- **Chromium**, and so Electron applications such as Discord (not read): session management, idle
  notify and inhibit, `content-type`, pointer constraints, relative pointer, `xdg-foreign`,
  toplevel drag, `linux-drm-syncobj`, colour management, and others.
- **Firefox** (main): idle inhibit, pointer constraints, activation, colour management and
  representation, session management.
- **mpv** (master): `content-type`, `single-pixel-buffer`, presentation time, colour management,
  idle inhibit.
- **OBS** captures through the ScreenCast portal and PipeWire, not a Wayland protocol.
- Steam's client and Discord's own code were not read.

## A capture against a game, on the GPU

Read on 2026-11-14 in each project's source on its default branch:

- **KWin, Mutter, Hyprland and niri** draw in a high-priority GPU context (KWin realtime on NVIDIA),
  and copy a capture in that same context. When the consumer has no free PipeWire buffer, the
  frame of the capture is skipped; the game is never slowed by it. None has a setting for it;
  the portals of Hyprland and wlroots only cap a capture's rate (`max_fps`).
- **gamescope** asks a realtime Vulkan queue, given only with `CAP_SYS_NICE`; it blits a capture in
  its own paint loop.
- **OBS on Windows** gives itself a higher GPU priority than the game (realtime, or high with
  hardware scheduling), to stop its output lagging under fullscreen games. **OBS on Linux** turned
  the same down (pull request 6690, closed unmerged): OBS "is intended to be secondary" to the
  game.
- ShadowPlay, ReLive, Windows' Game Bar and macOS's ScreenCaptureKit document nothing on it.

A stream's heavy work is OBS's own (scenes, encoding); a compositor's share is a copy. The usual
remedy for a smooth stream is a cap on the game's frame rate, which leaves the GPU room.

## The rivals measured

Read on 2026-11-15 for [ADR-0071](adr/0071-the-rivals-measured-headless-by-agents-and-on-a-real-display-by-the-owner.md)
to [ADR-0073](adr/0073-vulkan-alone-uwui-for-what-yuna-draws-and-a-prototype-of-what-no-rival-measures.md), in the
sources of nixpkgs' versions (sway 1.12 on wlroots 0.20.2, dwl 0.9, mango 0.18.4, Hyprland 0.57.1
on aquamarine 0.16.0, Umbriel `d171ccb`, niri 26.04, KWin 6.8.2, Mutter 51.0, cosmic-comp 1.11.0,
gamescope 3.17.0) and on the web.

- **Without a display.** wlroots' headless backend (`WLR_BACKENDS=headless`) serves sway, dwl,
  mango and Umbriel; it draws `1000000 / refresh` milliseconds after each commit
  (`backend/headless/output.c`), 4 ms at 240 Hz, with no grid of refreshes. Aquamarine's headless
  output, Hyprland's, cannot allocate buffers alone: Hyprland needs a DRM session or a parent
  compositor. KWin's `--virtual` keeps a synthetic vblank on a grid; Mutter's `--headless
  --virtual-monitor` presents at the current time. niri's headless backend serves its own tests
  only (60 Hz, unpaced); cosmic-comp has none. gamescope has `--backend headless`.
- **Being driven.** `swaymsg`, `mmsg` (mango), `umbriel msg`, `hyprctl` (Lua configuration since
  0.57), `niri msg action`, KWin's D-Bus and scripts. dwl has no IPC; Mutter alone has none for
  windows, GNOME Shell drives it in its own process; cosmic-comp has its shortcuts.
- **What each draws by default.** sway and dwl animate nothing. mango, Umbriel, Hyprland, niri,
  KWin (desktop slide, open and close) and Mutter's default plugin (workspace switch 500 ms)
  animate. Hyprland blurs, shadows and draws its own wallpaper; niri's default configuration
  starts waybar; mango starts XWayland at launch.
- **Counting frames.** wlroots, niri, KWin and Mutter draw for a commit that asks only a frame
  callback. wlroots' `ext-image-copy-capture` asks a frame only when the output changed; its
  wlr-screencopy always asks one. KWin logs each frame with `KWIN_LOG_PERFORMANCE_DATA`, Mutter a
  rate each second with `CLUTTER_SHOW_FPS`. wlroots' headless and niri report a refresh of 0 in
  `wp_presentation`.
- **Prior measurements.** No controlled comparison of these compositors was found. wcbench
  (github.com/grigio/wayland-compositor-bench, 2026-10-29) measures the logged-in session: PSS,
  wake-ups, CPU and GPU time a frame, power from RAPL and the battery, three runs, no winner under
  the noise; its one published run compares GNOME Shell and labwc on one laptop. Other figures
  are users' reports (niri discussion 1522, mango issue 855, cosmic-comp issues 972 and 2692).
- **Power.** amdgpu on Navi 21 gives `power1_average` only, in whole watts; the laptop's APU has
  none. RAPL's `energy_uj` is readable by root only since 2020 (kernel commit 949dd0104c49); a
  battery's `current_now` and `voltage_now` are readable by anyone.
- **Upstream** on 2026-11-15 was one release ahead for Hyprland (0.57.2, which stops taking
  realtime scheduling), mango (0.18.5), KWin (6.8.3) and Mutter (51.1).
- **Vulkan.** `ash` 0.38.0 (2024-04-01, Vulkan 1.3.281; its main branch on 1.4.352); `vulkanalia`
  0.35.0 (2026-02-15, Vulkan 1.4.338). RADV on GFX9, the laptop's GPU, reports Vulkan 1.4,
  `VK_EXT_image_drm_format_modifier`, dmabuf import and export, external semaphores and fences
  (Mesa 26.2.7's source); jay's note that modifiers fail on AMD before RX 5000 is unchecked on
  that GPU. SteamOS's desktop mode is KDE Plasma (6.7.3 on 3.9, 2026-10-23).

## Stage 2's core: what the rivals reworked

Read on 2026-11-16 for [ADR-0074](adr/0074-the-requirements-of-stage-2s-core.md), in the pinned
sources of wlroots 0.20.2, sway 1.12, Hyprland 0.57.1, aquamarine 0.16.0, niri 26.04, gamescope
3.17.0, KWin 6.8.2 and Mutter 51.0. The dates of the reworks are remembered, not read.

- **Pending commits.** wlroots holds a surface's state while it is locked
  (`wlr_surface_lock_pending`, `include/wlr/types/wlr_compositor.h`), for syncobj and subsurfaces;
  KWin commits one or more surfaces atomically with fences (`src/wayland/transaction.h`), waiting
  on implicit dma-buf fences; Mutter's transactions handle FIFO, target times and dma-buf waits
  (`src/wayland/meta-wayland-transaction.c`); Hyprland queues states blocked on a fence, FIFO or a
  timer (`src/protocols/types/SurfaceState.hpp`); niri blocks commits on dma-bufs and holds
  transactions across clients up to 300 ms, sway up to 200 ms.
- **State and backends.** Hyprland split its backend into aquamarine; KWin rebuilt its scene as a
  tree of items (copyright 2021–22); niri's main crate is about 80,000 lines beside an 9,000-line
  configuration crate.
- **Captures.** niri renders separate targets for the screen, screencasts and other captures,
  blocking windows per target; KWin re-renders the scene for screenshots and casts, usually in
  sRGB (`doc/color-management.md`).
- **Frames in flight**: read again on 2026-11-19, [below](#scenes-damage-and-planes).
- **Colour.** KWin blends in gamma 2.2 in [0, 1] to avoid float framebuffers, and maps its colour
  steps onto KMS's plane colour operations; wlroots refuses scanout when a buffer's colour
  description differs from the output's.
- **Threads.** KWin (`drm_commit_thread.cpp`), Mutter (`meta-kms.c`, its input thread) and
  aquamarine (`CommitThread.hpp`) commit KMS on a thread; Mutter can run that thread in its main
  loop for tests. KWin pings systemd's watchdog and its wrapper restarts it when it hangs.
- **Outputs.** wlroots tests and commits all outputs at once, since DRM's limits are global
  (`include/wlr/backend.h`); KWin keys output settings on the connected monitors' EDIDs.
- **Input.** KWin orders its input filters (accessibility, the lock, shortcuts, input methods,
  forward: `src/input.h`); KWin, Mutter, sway, Hyprland and niri raise libwayland's buffer per
  client to 1 MiB, niri "so that it's harder to crash a frozen client with a 1000 Hz mouse";
  wayland-rs's is 4,096 bytes. Mutter moves the hardware cursor from its input thread.
- **Priority**: read again on 2026-11-19, [below](#blending-and-a-compositors-priority).
- **Tests.** KWin mocks libdrm (`autotests/drm/mock_drm.cpp`, about 1,400 lines).
- **Commands.** sway runs bindings, IPC and configuration through one `execute_command`; niri
  keeps two action types with a conversion; niri's IPC is not API-stable by its own note.

## The agents' toolbox

Read on 2026-11-17 for M1.11, in KWin master (`src/xwayland/`), Mutter main, xwayland-satellite
main, wayland-backend 0.3.17, libwayland main, at-spi2-core 2.62, GTK 4.24, Qt 6 and the agent
servers named below.

- **X11 selections.** KWin, Mutter and xwayland-satellite own a hidden X11 window per selection,
  read an X11 owner's `TARGETS` into a Wayland selection and fetch the data only on a paste,
  INCR above the request size. KWin gives X11 the Wayland selection only while an X11 window is
  active, and ends a transfer idle for 5 to 10 s; Mutter and satellite have no time limit.
  Satellite has no drag and drop; KWin's and Mutter's speak XDND 5 through a proxy window.
- **Protocol traces.** wayland-backend's Rust server reads `WAYLAND_DEBUG` once, for every client
  together, and has no hook per client; libwayland's server has `wl_display_add_protocol_logger`,
  which Weston uses for its `proto` log scope. A protocol error reaches `ClientData::disconnected`
  with its code, object, interface and message. libwayland and wayland-rs clients print their
  own trace with `WAYLAND_DEBUG=client`, and libwayland prints the error text on its client's
  standard error.
- **Accessibility.** Every toolkit read finds the AT-SPI bus through `AT_SPI_BUS_ADDRESS` first.
  GTK 4 and AccessKit export nothing until a registry answers their `Embed`; Qt exports first.
  Chromium needs `ACCESSIBILITY_ENABLED`, and `--force-renderer-accessibility` for web content;
  Firefox `GNOME_ACCESSIBILITY`; AccessKit a session bus. `at-spi2-registryd` pings every
  application every 30 s; Qt holds each key until the registry answers, 100 ms at most. On
  Wayland, extents are read in window coordinates; an application maps to its window by its bus
  peer's pid, then its title. kwin-mcp, swampcy, KDE's selenium-webdriver-at-spi and Dogtail each
  run a private bus and force accessibility on. `xdg-dbus-annotation-v1`, which would link a
  surface to its accessible root, was an open merge request of wayland-protocols on 2026-11-11.
- **D-Bus in Rust.** RustSec marked `zvariant` unmaintained on 2026-10-16
  (RUSTSEC-2026-0370), its code moved into zbus 6 as `zbus::wire`; zbus 6.3 without default
  features adds six crates and no runtime.

Read again on 2026-12-14 for [ADR-0190](adr/0190-accessibility-a-session-bus-beside-each-seats-chromium-woken-nothing-awake-at-rest.md)
and [ADR-0191](adr/0191-accessibilitys-rectangles-units-found-from-the-window-node-right-or-null.md),
in accesskit_unix 0.24.1 and accesskit_atspi_common 0.21.1 (egui 0.37.0's), egui 0.37.0, dbus
1.16.4, GLib of nixpkgs 27.05.20261209 and Chromium 159.0.8154.58; then run in a headless Yuna.

- **AccessKit** opens the session bus first (`src/context.rs:58`) and watches `IsEnabled` of
  `org.a11y.Status` on `org.a11y.Bus` (`:184-200`); only when it is true does it read
  `AT_SPI_BUS_ADDRESS`, else `GetAddress` (`src/atspi/bus.rs:43-45`). It sends its events with no
  listener asked (`:491`). Its window coordinates count from the window's content
  (`accesskit_atspi_common/src/util.rs:43-46`); egui scales its root by its pixels per point
  (`egui/src/context.rs:567`) and gives the root no bounds of its own.
- **GLib**'s shared session-bus connection has `exit-on-close` true (`gio/gdbusconnection.c:7983`):
  its program gets SIGTERM when the bus closes. The ATK bridge opens it too
  (at-spi2-core `atk-adaptor/bridge.c:1333`).
- **dbus-daemon**'s `reply_timeout` defaults to "never" (`bus/config-parser.c:551`); set, it leaves
  one wake after the last reply (`bus/expirelist.c:146-181`). A call to a program that leaves is
  answered at once (`bus/connection.c:1895-1910`).
- **Chromium** turns its ATK bridge on with `ACCESSIBILITY_ENABLED`, `GNOME_ACCESSIBILITY` or
  `QT_ACCESSIBILITY`, else with the session bus's `IsEnabled`
  (`ui/accessibility/platform/atk_util_auralinux.cc:30-35,125-166`); its toolkit is `Chromium`,
  version `1.0` (`:110-111`). A page's tree needs a mode with native APIs: the switch
  `--force-renderer-accessibility` (bare: complete and screen reader; `=basic` lighter), or an
  AT-SPI client's `GetAttributes`, as Orca calls (`ax_platform_node_auralinux.cc:2272`). Its
  window coordinates count from its surface (`ui/ozone/platform/wayland/host/wayland_window.cc:797-801`
  places the window geometry at the insets); a browser window keeps a 10-unit resize border while
  tiled (`chrome/browser/ui/views/frame/browser_frame_view_layout_linux.cc:16`); a page's extents
  are scaled by the device scale factor (`browser_accessibility_manager.cc:1531-1553`).
- **Run at scale 1.5**, a tiled window of 616 × 688 logical units: GTK 3 on X11 reports a window
  node of 924 × 1032 (X11 pixels); GTK 3 on Wayland 656 × 728 (its shadow kept while tiled);
  Chromium's browser window 636 × 708, a page's 240 × 80 button 360 × 120; Chromium `--app` 616 ×
  688; Chromium on X11 924 × 1032, the button 240 × 80. Without the switch, Yuna saw Chromium's
  application and frame alone; after one `GetAttributes` on the frame, the page's button.

Run again on 2026-12-14 for M2.18d, the raw extents each toolkit gave (`GetExtents` in window
coordinates) beside what Yuna knew of each window, at scales 1 and 1.5; they are
`placement/tests.rs`'s figures (`crates/yuna/src/mcp/accessibility/`). Two readings above were
wrong:

- **Chromium on X11** does not scale itself at XWayland's scale 1.5 (its device scale factor
  stays 1): its window, its page and the page's button are all in X11 pixels, the button 240 ×
  80 of them, 160 × 53 units on screen. Its units are not mixed.
- **egui's window node** has extents: the window's, in device pixels (924 × 1032 for a window of
  616 × 688 at 1.5). AccessKit gives the root the window's bounds
  (`accesskit_atspi_common` 0.21.1, `src/node.rs:547-558`), which accesskit_winit sets at each
  move and resize (`accesskit_winit` 0.34.2, `src/platform_impl/unix.rs:39,53`); egui's root ui
  node below it has none, as egui gives bounds to its widgets alone. AccessKit's documentation
  says setting those bounds "only makes sense under X11" (`accesskit_unix` 0.24.1,
  `src/adapter.rs:169-172`); left unset, the root answers (-1, -1, -1, -1).
- **The window node** spans either the window geometry (GTK 4, Qt, Chromium `--app`, egui, X11
  windows) or the surface (GTK 3 on Wayland, past its 20-unit shadow; a Chromium browser window,
  past its 10-unit border). A **web document** spans the node that holds it: in logical units
  at scale 1 and on X11, in device pixels with its position on Wayland at 1.5.
- Just after a window opens or is tiled, GTK 3 and Chromium give a node's extents before their
  tree follows the window's new size: a window node of 652 × 725 for a surface of 656 × 728, a
  web document of 1,575 × 966 for a view of 616 × 632.
- **Chromium's web content** comes about a second after one `GetAttributes` on its window or
  on its application's root: the call turns the mode on for the whole process, and nothing turns
  it off (`ax_platform_node_auralinux.cc:2272-2277`, `browser_accessibility_state_impl.cc`,
  Chromium main read on 2026-12-14); a second window's page is read with no call of its own.
  `--force-renderer-accessibility=basic` sets a mode that call already holds.
  Chromium applies the host's policies (`/etc/chromium/policies/managed`) to any profile: a
  force-installed extension opened its help page in a new tab, the active one, during a test;
  `--disable-extensions` keeps it out.
- **A wide page**: a page of 9,000 buttons is a tree of 9,231 nodes, which a walk of three calls a
  node does not read within 3 s on the Steam Deck; one of 3,000 buttons, 3,231 nodes, it does.
  Woken from its load on, Chromium answered some 200 nodes' calls in 3 s under load while it
  built the wide page's tree.

## Scenes, damage and planes

Read in their sources on 2026-11-19 for [ADR-0133](adr/0133-yunas-scene-retained-its-damage-found-at-each-latch.md)
and [ADR-0137](adr/0137-planes-yunas-own-allocator-scanout-and-the-cursor-plane-at-2b.md), in
wlroots 0.20.2, KWin 6.8.2, Mutter 51.0, niri 26.04, Hyprland 0.57.1 with aquamarine 0.16.0, jay
1.15.0, gamescope 3.17.0, Weston 16.0.0, libliftoff 0.5.0 and Smithay at Yuna's pinned revision
`4b54d2f`. Paths are inside each source tree.

- **Scenes kept between frames.** wlroots' `wlr_scene` is a tree whose nodes cache a `visible`
  region (`include/wlr/types/wlr_scene.h:80`). KWin keeps `Item`s (`src/scene/`) that several
  views draw. Mutter keeps Clutter actors. jay keeps a tree with a live and a rendered timeline
  (`LiveTL`, `RenderTL`) and latches an immutable `GfxRenderPass` each frame. Weston keeps views
  with a paint node per output.
- **Lists rebuilt each frame.** Smithay, so niri and Yuna today, rebuilds its render elements;
  `OutputDamageTracker` compares them with the last list by id and commit counter and keeps four
  past states (`MAX_AGE = 4`, `src/backend/renderer/damage/mod.rs:125`). Hyprland and gamescope
  also rebuild.
- **Damage and its history.**
  - wlroots adds damage to a node when it changes and keeps a ring per scene output with one
    damage per buffer, at most 20 rectangles each (`WLR_DAMAGE_RING_MAX_RECTS`,
    `types/wlr_damage_ring.c:9`).
  - KWin adds damage per item and per view; its `DamageJournal` keeps 10 frames
    (`src/utils/damagejournal.h:85`).
  - Mutter keeps 16 (`DAMAGE_HISTORY_LENGTH 0x10`, `clutter/clutter/clutter-damage-history.c:23`).
  - Hyprland keeps 3 previous regions (`src/output/DamageRing.hpp:7`); jay keeps damage per buffer.
  - wlroots' issue 3187 (open since 2021-09-09) asks for a double-buffered scene state: a surface
    added at a position is damaged at (0, 0), then at that position.
- **Occlusion.** wlroots caches each node's visible region. KWin culls per window, not per item:
  its source says "TODO make occlusion culling per item, rather than per window"
  (`src/scene/workspacescene.cpp:689`). Smithay culls per element by its opaque regions.
- **Captures.**
  - KWin adds a `FilteredSceneView` for each cast (`src/plugins/screencast/filteredsceneview.cpp`):
    one tree, several views, damage kept per view.
  - niri renders a list for each `RenderTarget`.
  - Hyprland renders a capture again; its source says "TODO: add a damage ring for output damage
    since last shared frame" (`src/managers/screenshare/ScreenshareFrame.cpp:145`).
  - wlroots uses a second scene output; jay copies the composited texture.
- **Cost of an idle or one-change frame.** No rival gave a measured figure; the trackers of
  Smithay, niri and wlroots, searched on 2026-11-19, held none.
- **Frames in flight.** KWin and Mutter adapt. KWin: each output allows two pending frames
  (`src/backends/drm/drm_output.cpp:51`), one under VRR or tearing (`src/core/renderloop.cpp:297`),
  and goes from double to triple buffering when the render journal's time and a safety margin pass
  a refresh (`renderloop.cpp:60-80`). Mutter keeps a second frame in flight only when its
  estimated update time reaches a refresh, and not in passive mode or after a direct scanout
  (`clutter/clutter/clutter-frame-clock.c:983-1005`, `:1381-1395`).
- **Planes, who uses what.**
  - Only gamescope uses libliftoff by default. It sets no deadline (`timeout_ns` at its maximum)
    and refuses any partial composition ("We don't support partial composition yet"), keeping a
    cache of layouts the kernel refused (`src/Backends/DRMBackend.cpp:3048-3090`). wlroots has an
    opt-in libliftoff interface, used only when `WLR_DRM_FORCE_LIBLIFTOFF` is set
    (`backend/drm/drm.c:90-98`; its meson option is `auto`).
  - KWin decides from what its scene knows, tests once and falls back in three steps. It keeps
    overlays off but on Intel in a release build, for amdgpu's "really slow atomic tests"
    (`recommendsOverlayUse`, `src/backends/drm/drm_output.cpp:360-372`).
  - niri keeps overlay planes off by default, for "weird performance issues" on its author's
    machine (`src/backend/tty.rs:1898`).
  - Weston tries `MIXED`, `RENDERER_AND_CURSOR`, `RENDERER_ONLY` and `PLANES_ONLY` modes, places
    planes top to bottom, tests incrementally and has underlays
    (`libweston/backend-drm/state-propose.c`).
  - Smithay's `DrmCompositor` (MIT) assigns per element and tests each assignment.
  - jay, Mutter and Hyprland (aquamarine) use the primary and cursor planes. jay discards overlay
    planes (`src/backends/metal/transaction.rs:361`).
  - wlroots waits 30 frames before it sends a scanout dmabuf feedback tranche
    (`DMABUF_FEEDBACK_DEBOUNCE_FRAMES`, `types/scene/wlr_scene.c:31`).
- **libliftoff 0.5.0**: MIT, C, 2,809 lines, libdrm alone. Its default deadline is 1 ms
  (`alloc.c:112`). Its last release is 2024-05-28; one commit since 2025-11-19 (2026-08-24, a
  documentation change). Underlays are a draft merge request since 2024-01-16 (!79); kernel
  colour pipelines are issue 85 (2025-05-15), with MR !100 of 2026-11-18 open beside it; two
  fixes for several outputs, !85 (2024-11-28) and !86 (2024-12-04), are unmerged. crates.io and
  GitHub searches found no Rust binding; `drmkit-planes` 0.1.6 is another allocator, in Rust.
- **KWin's power with overlays** (a Framework 13, 50 % brightness, 15-minute means,
  [zamundaaa.github.io, 2025-10-23](https://zamundaaa.github.io/wayland/2025/10/23/more-kms-offloading.html)):
  4K Firefox video 13.3 W without overlays, 11.5 W with; 1080p 11 W and 9.6 W; 4K HDR in mpv
  13.4 W and 12.4 W; the laptop idle, about 4.5 W.

Read again on 2026-12-14 for [ADR-0187](adr/0187-coordinate-spaces-a-windows-corner-snapped-once-the-scale-in-120ths.md)
and [ADR-0188](adr/0188-the-scenes-contract-recycled-lists-two-releases-refusal-and-its-bounds.md),
in wlroots 0.20.2, KWin 6.8.2, jay 1.15.0, niri 26.04, Smithay master `385347e` (2026-12-09),
sway 1.11 and Mutter 51.0 (four files only):

- **Rounding to device pixels.**
  - wlroots: positions are whole logical units; a box's size is
    `round((offset + length) * scale) - round(offset * scale)`, so each edge is rounded
    (`types/scene/wlr_scene.c:352-360`).
  - KWin snaps each item's position relative to its parent at paint time
    (`src/scene/item.cpp:303`) and rounds a rectangle's four edges (`src/core/rect.h:2439`).
  - Smithay sizes a surface element as `round(loc + size) - round(loc)`
    (`src/backend/renderer/element/surface.rs:326-330`).
  - niri rounds a tile's position to physical pixels every frame, also in motion
    (`src/layout/scrolling.rs:2391`).
  - jay places a root surface by origin and size, a subsurface by its two corners
    (`src/renderer.rs:500-506`).
- **Damage bounds.** jay merges a connector's damage past 32 rectangles
  (`MAX_CONNECTOR_DAMAGE`, `src/tree/output.rs:2047`). Smithay keeps 4 ages and reduces many
  rectangles to their bounding box when the largest covers 0.9 of it
  (`src/backend/renderer/damage/shaper.rs:84-89`). Mutter ignores an opaque region past 16
  rectangles (`MAX_RECTS`, `src/compositor/meta-shaped-texture.c:823-831`). KWin's journal holds
  10 by default; no caller found sets another.
- **A buffer's lifetime.** Every one counts references and releases at the last: wlroots' locks
  (`types/buffer/buffer.c:55-71`; the DRM backend keeps a plane's framebuffer until the next flip,
  `backend/drm/drm.c:2041`), KWin's `GraphicsBuffer` (`src/core/graphicsbuffer.cpp:37-59`), jay's
  `Rc` held by the GPU frame until it ends (`src/gfx_apis/vulkan/renderer.rs:1226-1260`),
  Smithay's `Arc` (`src/backend/renderer/utils/wayland.rs:68-79`), Mutter's `use_count`. jay
  builds its render pass afresh each frame (`src/gfx_api.rs:1214`); its renderer reuses only its
  scratch vectors.
- **Cursor and drag icon.** KWin's are items of the overlay, the cursor at `z = 1`
  (`src/scene/workspacescene.cpp:108`), its screencast hiding, describing or embedding it
  (`src/plugins/screencast/screencaststream.cpp:599-613`). wlroots draws a software cursor after
  the scene and its drag icon as a scene tree. jay and niri draw both in the frame, on top.
- **The lock.** sway puts a tree per output, an opaque black rectangle under the locker's
  surface, in a topmost layer (`sway/lock.c:159-170`). KWin shows only the lock screen's,
  input methods' and lock overlays' windows (`src/scene/windowitem.cpp:165-166`). niri and jay
  draw the lock at render time and tell the locker `locked` only once every output presented a
  locked frame (niri `src/niri.rs:4638-4650`; jay `src/ifs/ext_session_lock_v1.rs:29-41`).

## Snapshots and previews

Read in their sources on 2026-12-14 for [ADR-0198](adr/0198-snapshots-and-previews-previews-live-snapshots-bounded-in-screens.md):
niri 26.04, KWin at `ae556ea`, Mutter at `fda760c` with GNOME Shell at `da27479`, wlroots 0.20.2,
sway 1.12, Hyprland 0.57.2, jay 1.15.1 and gamescope 3.17.1. Paths are inside each source tree.

- **References to the client's buffers.** KWin keeps a closed window by reference count while an
  effect animates it, its surface items frozen with their `GraphicsBufferRef`
  (`src/scene/surfaceitem.h:92`). sway saves one copy of a window's scene buffers at each layout
  transaction, sharing their `wlr_buffer` (`sway/tree/view.c:1265`), for 200 ms at most
  (`sway/server.c:697`). gamescope holds two commits per focus (`HELD_COMMIT_COUNT`,
  `src/steamcompmgr.cpp:986-991`). Mutter keeps a destroyed window's actor, its texture frozen,
  while the destroy effect runs (`src/compositor/meta-window-actor.c:1037-1040`).
- **Images drawn once.** niri renders a closing tile into a texture at the workspace's scale
  (`render_to_encompassing_texture`, `src/layout/closing_window.rs:108-113`), and clones a
  surface's textures for a resize. KWin's crossfades draw into an image of 16 bits a channel when
  the GPU offers it (`src/effect/offscreeneffect.cpp:143`). GNOME Shell paints a resizing window
  into a texture of 8 bits (`js/ui/windowManager.js:1315`). Hyprland draws a whole output for a
  closing window (`src/render/Renderer.cpp:3398`).
- **Previews live.** niri's Alt-Tab draws the live window (`src/ui/mru.rs:450`); GNOME Shell's
  Alt-Tab and workspace animation use live clones (`js/ui/altTab.js:35`); KWin's thumbnails redraw
  when their window is damaged, at the window's full size
  (`src/scripting/windowthumbnailitem.cpp:121-129`).
- **Bounds.** None found on the count, the bytes or the age of snapshots in niri, KWin, Mutter or
  Hyprland, which keep them in vectors or by reference count until their effect ends; sway's age
  and gamescope's count above are the only ones.
- **Never captured.** KWin hides a window excluded from capture in a screencast's scene
  (`src/plugins/screencast/filteredsceneview.cpp:23`); Hyprland records the rule on a closing
  window's image (`WindowFadeout.cpp:74`); niri keeps a blocked-out image beside a snapshot.
- **A GPU reset.** KWin restarts compositing and deletes its effects, their snapshots with them
  (`src/compositor.cpp:330-383`); Hyprland aborts (`src/render/OpenGL.cpp:699`); wlroots asks the
  compositor to make a new renderer.

## Blending and a compositor's priority

Read in their sources on 2026-11-19 for [ADR-0134](adr/0134-blending-gamma-2-2-everywhere-its-precision-set-by-the-content.md)
and [ADR-0135](adr/0135-priority-against-a-game-amds-master-override-turned-on-at-2b-on-a-measure.md),
in Linux 6.18.60, Mesa 26.2.6, rtkit 0.14, wlroots 0.20.2, KWin 6.8.2, Mutter 51.0, Hyprland
0.57.1, jay 1.15.0, gamescope 3.17.0 and niri 26.04. Paths are inside each source tree. The
kernel read is 6.18.60, the extracted tree at hand; the desktop runs 7.3.1, not read.

**Blending**

- **KWin** blends in gamma 2.2, values in [0, 1], which "means we don't have to use blending
  shaders or floating point framebuffers" (`doc/color-management.md:96-106`). Its merge request
  6050, merged 2024-07-05, moved colour-managed outputs from linear light because gamma 2.2 "is
  more what users and app developers expect"; the document adds that it "is what applications
  were designed for". The bug that led to it, KDE 476868 (2023-11-12), reads:
  semi-transparent windows such as Konsole look more transparent once wide gamut or an ICC profile
  is on. With accuracy preferred, KWin lists the formats with the most bits per colour first;
  otherwise the fixed-point ones first, then the fewest bits a pixel
  (`src/core/outputlayer.cpp:255-285`).
- **Mutter** blends in gamma 2.2 (`clutter/clutter/clutter-color-state-params.c`) and in linear
  light for ICC colour states (`clutter-color-state-icc.c`); PQ requires 10 bits, and 16-bit floats
  are required for linear light or when the blending range passes the display's
  (`clutter-color-state-params.c:175-190`).
- **jay**'s blend space defaults to `Srgb` (`src/state.rs:2343`) and can be changed (`jay randr`).
- **Hyprland**'s FP16 work buffer is in the monitor's transfer function in SDR by default
  (`render:fp16_sdr_tf`, `src/config/values/ConfigValues.cpp:687`) and linear in HDR
  (`src/output/Monitor.hpp:408`); without FP16 it draws in the output's own format, 8 bits by default
  (`src/output/Monitor.cpp:2733`).
- **wlroots'** Vulkan renderer uses `VK_FORMAT_R16G16B16A16_SFLOAT` (`render/vulkan/renderer.c`).
  gamescope blends in linear light and **niri** composes into 8-bit formats only
  (`src/backend/tty.rs:73-78`). Windows composes in FP16 when Advanced Color is on (Microsoft's
  HDR article, read 2026-11-19).
- **The laptop's display engine** (DCN 1.0) has no colour step after blending
  (`drivers/gpu/drm/amd/display/dc/resource/dcn10/dcn10_resource.c`: `post_blend_color_processing
  = false`). KWin turns on the kernel's plane colour pipelines only when an environment variable
  asks (`src/backends/drm/drm_gpu.cpp`).
- **Costs, computed** (4K at 240 Hz, one image): 8 or 10 bits, 31.64 MiB, a full write a frame
  7.96 GB/s; 16-bit floats, 63.28 MiB, 15.93 GB/s; an encode pass over them adds 23.89 GB/s. GPU
  times of the prototype are in
  [measurements](measurements.md#m19--the-vulkan-prototype-on-the-desktop-and-lavapipe-2026-11-16):
  +33 % on the desktop at 4K, +19 to +25 % on the laptop and the Steam Deck at their sizes.
- **Quantisation, computed** (a throwaway script, 2026-11-19; not measured). The step between adjacent
  codes at 0.1 cd/m²: 8-bit gamma 2.2 over 0 to 203 cd/m², 29.58 %; 10-bit over the same range,
  7.00 %; 10-bit gamma 2.2 over 0 to 1,015 cd/m², 15.26 %; 10-bit PQ in video range (HDR10
  films), 4.44 %; FP16 in linear light, 0.097 %. Codes below 0.1 cd/m²: 15.4 for 10-bit gamma 2.2
  over 0 to 1,015; 54.6 for 10-bit video-range PQ. The ratio of the two steps is 5.77 at 0.005
  cd/m², 3.44 at 0.1, 1.21 at 10, 0.70 at 50 and 0.21 at 1,000.
- **Scale and primaries, computed.** A blend in a pure gamma 2.2 power law gives the same
  luminance whichever luminance 1.0 stands for: the largest relative difference in 100,000 cases
  is 1.1e-15; with the sRGB piecewise curve it is 1.29. A gain on encoded values equals the gain
  in linear light (0.4222 both ways). The same blend done in BT.709 or in BT.2020 primaries
  differs by up to 24.1 (ΔE76 in CIELAB) for red over green at alpha 0.5, and by 0 for white over black.
  In an 8-bit target, dimming to 30 % in a shader leaves 149 distinct codes of 256, to 50 %, 187.

**Priority**

- **amdgpu** (`drivers/gpu/drm/amd/amdgpu/`): a context above normal needs `CAP_SYS_NICE` or the
  DRM master's own open file (`amdgpu_ctx.c:100-114`). High and very high both take the high
  graphics pipe and the scheduler's high level (`amdgpu_ctx.c:68-135`). The `AMDGPU_SCHED` ioctl
  is `DRM_MASTER` alone (`amdgpu_drv.c:3089`); its process override takes a file descriptor and
  sets every context of that file, with no capability test (`amdgpu_sched.c:34-59`).
- **Rings.** The high-priority graphics queue is pipe 1, queue 0, when a part has more than one
  graphics ring (`amdgpu_gfx.c:168-188`). Graphics rings: GFX9 (the laptop's Raven) 1, GFX10.1 1,
  GFX10.3 (the RX 6900 XT; the Steam Deck) 2, GFX11 1, GFX12 1 (`gfx_v*_0.c`). Where there is one,
  high priority orders the kernel's software queue only. From Linux 7.2 the DRM scheduler's
  default policy is fair, so a priority weighs run time rather than orders a queue
  ([field watch](#field-watch-of-2026-12-13)).
- **RADV** opens the render node (`src/amd/vulkan/radv_physical_device.c:2527`) and makes one
  context per queue priority (`radv_device.c:1544`), so it is never master.
- **i915 and Xe** grant priority to `CAP_SYS_NICE` alone (`i915/gem/i915_gem_context.c:188`,
  `xe/xe_exec_queue.c:429`).
- **KWin** sets `CAP_SYS_NICE=+ep` on `kwin_wayland` (`src/CMakeLists.txt:705`) and puts its main,
  KMS commit and libinput threads on `SCHED_RR | SCHED_RESET_ON_FORK`
  (`src/utils/realtime.cpp:20-23`; callers `main_wayland.cpp:297`,
  `backends/drm/drm_commit_thread.cpp:35`, `backends/libinput/connection.cpp:144`).
- **Mutter**'s KMS thread asks rtkit for a high nice by default, realtime when
  `MUTTER_DEBUG_KMS_SCHEDULING_PRIORITY=realtime` (`src/backends/native/meta-kms.c:436-458`,
  `meta-thread.c:262-360`); Mutter, niri, Hyprland and wlroots ask EGL for a high-priority context
  (wlroots falls back to medium, `render/egl.c:416-422`).
- **jay** builds its device in a thread that holds `CAP_SYS_NICE` (`src/pr_caps.rs`). **gamescope**
  asks a realtime Vulkan queue (`src/rendervulkan.cpp:548`) and drops capabilities for its
  children (`src/Utils/Process.cpp:279`). **Hyprland** lowers the ambient `CAP_SYS_NICE`, tries
  `SCHED_RR`, then rtkit (`src/init/initHelpers.cpp`).
- **rtkit 0.14** hands out `SCHED_RR` up to 20 under an `RLIMIT_RTTIME` of 200 ms at most, and
  nice down to -15, for at most 15 processes and 25 threads a user (`rtkit-daemon.c:100-118`);
  its source holds no GPU code.
- **What a game gains or loses** from the compositor's priority: no source read nor tracker
  searched (KWin, gamescope, Mutter, niri) gave a figure.

## A client that stops reading: wayland-rs and the rivals

Read on 2026-11-19 for [ADR-0136](adr/0136-a-client-that-stops-reading-1-mib-and-its-motion-merged.md),
in wayland-backend 0.3.17, wayland-server 0.31.14 and wayland-sys 0.31.11 (crates.io), KWin
6.8.2, Mutter 51.0 and niri 26.04. The measure is in [measurements](measurements.md#stage-2s-opening-design-2026-11-19).

- **wayland-backend's Rust server backend** keeps 4,096 bytes of outgoing data per client
  (`src/rs/mod.rs:11`, "Matches `WL_BUFFER_DEFAULT_MAX_SIZE` in `libwayland`"). A message that
  does not fit after one flush fails with `TOOBIG` (`src/rs/socket.rs:251`), and the client is
  ended as `ConnectionClosed` (`src/rs/server_impl/client.rs:210-211`). The buffer doubles on
  demand up to its bound and never shrinks (`src/rs/socket.rs:356-357`, `:313`).
- **Its bound can be raised** by `Display::set_default_max_buffer_size` and
  `Client::set_max_buffer_size` (wayland-server `src/display.rs:211`, `src/client.rs:123`), behind
  the feature `libwayland_1_23`, which the Rust backend implements itself
  (`src/rs/server_impl/handle.rs:77-84`); wayland-sys's version features link nothing (its
  `build.rs` probes libraries only for `client`, `server`, `cursor` and `egl`).
- **A congested client** is told by a flush of that client alone, `Handle::flush(Some(id))`,
  which returns its socket's `WouldBlock`; `flush_clients` drops each client's error
  (`src/rs/server_impl/handle.rs:63-73`). The Rust backend registers clients for reading only
  (`EventFlags::IN`, `:371`): nothing wakes it when a full socket drains.
- **The rivals** raise libwayland's buffer to 1 MiB: KWin (`src/wayland_server.cpp:178`), Mutter
  (`src/wayland/meta-wayland.c:957-958`), and niri, which runs wayland-rs on libwayland
  ("so that it's harder to crash a frozen client with a 1000 Hz mouse", `src/main.rs:174`).
- **Marking a frozen window**: KWin pings a window when it takes the focus and marks it
  unresponsive after half its 1 s ping timeout (`src/wayland/xdgshell_p.h:39`,
  `src/wayland/xdgshell.cpp:46`); Mutter offers to end it after 5 s
  (`src/core/prefs.c:102`). None merges a client's pointer motion; Mutter merges motion for its
  own interface (`clutter/clutter/clutter-stage.c:813`).

## Input in the rivals, and WLCS, read on 2026-12-25

Read for [ADR-0223](adr/0223-the-seats-rules-a-pure-crate-and-one-input-chain.md),
[ADR-0224](adr/0224-keyboards-that-share-a-keymap-share-a-state-compiled-on-the-state-thread.md) and
[ADR-0225](adr/0225-wlcs-its-main-branch-pinned-and-patched.md), now
[ADR-0229](adr/0229-wlcs-its-main-branch-pinned-its-windows-patched-to-wait-for-their-first-configure.md),
in the sources of wlroots 0.20.3,
sway 1.12, KWin 6.8.4, Mutter 51.2, Hyprland 0.57.2, niri 26.04 (Smithay `ff5fa7df`), jay 1.15.1,
libwayland 1.26.0 and WLCS's `main` at `1f68639` (2026-12-15). Nothing was run: what a user sees is
inferred from the code.

| | Its keyboard's state | Shift on one keyboard, a letter on another |
|---|---|---|
| KWin, Mutter | one a seat (`src/keyboard_input.cpp:95`; `src/backends/native/meta-seat-impl.c:639`) | a capital |
| sway | one a group of keyboards with the same keymap and repeat, by default; a virtual keyboard joins none (`sway/input/keyboard.c:897`) | a capital in a group, else not |
| Hyprland | one a keyboard, the modifiers merged when sent (`src/managers/input/InputManager.cpp:1798`) | a capital |
| niri | one a seat; a virtual keyboard has its own (Smithay, `virtual_keyboard_handle.rs:108`) | a capital |
| jay | one for each keymap in use (`src/ifs/wl_seat.rs:742`) | a capital with the same keymap |

- **Changes of mind.** sway stopped grouping virtual keyboards in April 2020, after one overrode
  every layout ([#5134](https://github.com/swaywm/sway/issues/5134)). Upstream Smithay, on
  2026-10-07, no longer lets virtual keyboards bypass the compositor's handling of keys; niri took
  that on 2026-10-13.
- **When the state changes**, jay leaves and enters the surface again if keys are held, then sends
  the keymap and the modifiers (`src/ifs/wl_seat/wl_keyboard.rs`).
- **The order of input** is fixed code in Mutter (`src/core/events.c:127-334`), sway
  (`sway/input/keyboard.c:433`), Hyprland (`InputManager.cpp:1701-1770`) and niri
  (`src/input/mod.rs:366-520`). KWin sorts filter objects by a fixed list (`src/input.h:366`): the
  lock before the screen's edges, then drags, the global shortcuts, moves and resizes, popups, the
  input method, the client.
- **A client that stops reading.** None merges or drops motion because a socket is full. jay ends a
  client past 10 pending buffers (`src/utils/buffd/buf_out.rs:48`) or a flush of 5 s
  (`src/client/tasks.rs:133`).
- **Keymaps.** Mutter alone was seen to compile one off its main thread, which then compiles it
  again (`src/backends/native/meta-seat-impl.c:3913`, `meta-seat-native.c:197`). jay alone bounds a
  client's keymap, at 1 MiB; wlroots, Smithay and Hyprland do not.
- **Drags.** Escape cancels one in KWin and Mutter, not in wlroots. KWin and Mutter carry drags both
  ways with X11; wlroots from Wayland to X11 only (`xwayland/selection/incoming.c:504`).
- **WLCS.** 1.8.1 (2025-08-14) is the latest release, and nixpkgs' version. `main`, 331 commits
  ahead, adds a hook for the module's keyboard and tests of the keyboard, drags, shared memory and
  configures. Its surface builder still attaches a buffer before the first configure
  ([`surface_builder.cpp:85-99`](https://github.com/canonical/wlcs/blob/1f6863933c60de45c299422d56a51d8cfd5d11e0/src/surface_builder.cpp)),
  where `create_xdg_shell_stable_surface` waits for it. The popup tests' parent window, the
  tests that map a window again, and those of the interactive move and resize do as the builder does.
- **Fuzzing.** [wl-fuzzer](https://github.com/Xyene/wl-fuzzer), guided by coverage, targets sway and
  labwc and takes any compositor; many merge requests of wlroots carry its programs since
  2026-12-08. libxkbcommon fuzzes keymaps and Compose files. None was found for libwayland, Weston,
  Mutter, KWin, Mir, Smithay, niri, Hyprland, jay or cosmic-comp, by a light search.

## The queue of commits: the rivals and the protocol

Read on 2026-12-12 for [ADR-0161](adr/0161-the-queue-of-commits-wayland-1-26s-content-update-graph.md)
to [ADR-0165](adr/0165-transactions-across-windows-one-in-flight-200-ms-a-late-member-left-out.md),
in the sources of wlroots 0.20.2, Mutter 51.2, KWin 6.8.4, Hyprland 0.57.2, niri 26.04, sway 1.12,
wayland 1.26.0, wayland-protocols 1.50, Mesa 26.3.2, and Smithay at Yuna's pinned `4b54d2f`.

- **The protocol.** wayland 1.26's `wl_surface.commit` states the queue as a graph of content
  updates, sync or desync, each depending on the one in front of it and on each direct child's
  last sync update; a candidate's reachable graph applies atomically once no constraint holds it;
  other interfaces may add constraints. `wl_subsurface.destroy` "takes effect immediately"; the
  text is silent on a destroyed child's waiting updates. No bound is stated.
- **A synchronised child at its parent's commit.** wlroots, Mutter and KWin apply only what the
  child committed; Mutter and KWin tie it at the parent's commit (`meta-wayland-surface.c:1268`,
  `surface.cpp:361`), wlroots at the parent's apply (`wlr_subcompositor.c:282`). Smithay caches
  and applies the child's pending state, committed or not (`compositor/tree.rs:257`).
- **A destroyed synchronised child's waiting state**: wlroots applies it at once
  (`wlr_subcompositor.c:27`), Mutter keeps it unapplied until the surface goes, KWin drops it.
- **Bounds.** None bounds a surface's queue (wlroots `wlr_compositor.c:594`, Mutter's per-surface
  chain, KWin's `transaction.cpp:223`, Hyprland's `SurfaceStateQueue`), its subsurfaces, a
  client's shm pools or its buffers' memory; failures answer `no_memory`. Hyprland merges adjacent
  unblocked states; wlroots has a note to merge (`wlr_compositor.c:977`).
- **A fence that never signals** holds its surface for good in wlroots, Mutter, KWin and Hyprland.
  A wait that cannot be set up applies the commit at once (KWin, Hyprland, Mutter); wlroots
  releases on an eventfd error (`render/drm_syncobj.c:191`).
- **Transactions across windows.** niri: 300 ms, fixed at creation (`utils/transaction.rs:18`),
  a late window waited for again at each transaction, resizes throttled so that one is in flight.
  sway: 200 ms (`sway/server.c:696`), one transaction in flight and one pending that gathers
  changes, a late view waited for again when the next sends it a new configure. Mutter's and
  KWin's transactions are per surface tree, without a timeout.
- **Mesa's Wayland swapchain** (`wsi_common_wayland.c`): 3 images with `fifo-v1`, 4 for mailbox,
  no maximum the application cannot raise; a queued image stays busy until released; with
  `commit-timing-v1`, one buffer-less commit beside each present, so about twice the images in
  updates. `fifo-v1`'s wait is ignored for a synchronised subsurface (its text, KWin, Hyprland),
  and may be when the surface is hidden (Mutter does).

## NVIDIA's driver

Read on 2026-12-24 in the README of NVIDIA's Linux driver 620.73.04, dated 2026-11-14
([KMS](https://download.nvidia.com/XFree86/Linux-x86_64/620.73.04/README/kms.html),
[Wayland](https://download.nvidia.com/XFree86/Linux-x86_64/620.73.04/README/wayland-issues.html)),
for [ADR-0207](adr/0207-intel-and-nvidia-supported-by-design-said-unverified-until-they-run.md):

- **Synchronisation**: explicit, by DRM syncobj timelines, on Linux 6.8 or newer. That buffers reach a
  compositor without an implicit fence was read only in small compositors' reports
  ([canoe](https://github.com/roblillack/canoe/pull/118)), not in NVIDIA's text.
- **Planes**: "only primary and cursor planes are currently provided".
- **VRR**: every capable display is forced into VRR mode by default; `conceal_vrr_caps`, a parameter of
  `nvidia_modeset`, hides it.
- **Colour**: `DEGAMMA_LUT`, `CTM` and `GAMMA_LUT` on a CRTC; no `COLOR_ENCODING` nor `COLOR_RANGE`
  on a plane.
- **Display buffers**: the KMS page says that submitting GBM's buffers "is not currently supported",
  while the same README has a chapter on GBM. *To settle at Stage 2b's design.*
- **KMS** is on by default.

## The uses of a desktop, read on 2026-12-25

What each use needs of a compositor, read on 2026-12-25 for the design of Yuna's uses, in sources,
manuals and measured reviews; nothing was run. A fact marked *(reported)* comes from a review, a
forum or a bug report; one marked *(inferred)* follows from what was read. It corrects the sections
above where they differ.

**Blending and scaling**

- KWin blends gamma 2.2 values on every output
  ([color-management.md](https://invent.kde.org/plasma/kwin/-/blob/master/doc/color-management.md)).
  Mutter went back from linear to encoded values under HDR in 2025
  ([MR 4387](https://gitlab.gnome.org/GNOME/mutter/-/merge_requests/4387)); jay left forced linear
  blending in 1.12.0, which "made some transparent textures much lighter than intended"
  ([notes](https://github.com/mahkoh/jay/blob/master/release-notes.md)). wlroots' Vulkan renderer
  and gamescope blend in linear light; wlroots is told that dark tooltips look too transparent
  ([MR 4634](https://gitlab.freedesktop.org/wlroots/wlroots/-/merge_requests/4634)).
- Windows composes in linear FP16 scRGB once Advanced Color is on
  ([Microsoft](https://learn.microsoft.com/en-us/windows/win32/direct3darticles/high-dynamic-range)).
  No statement of Apple's on its blending space was found.
- `color-management-v1` never says in which space to blend, nor how to scale.
- Photo and video tools downscale in linear light: mpv's `linear-downscaling` is on by default, and
  so is its `sigmoid-upscaling`
  ([manual](https://github.com/mpv-player/mpv/blob/master/DOCS/man/options.rst)). KWin, Mutter and
  wlroots filter encoded values; gamescope decodes each texel first.

**The colour pipeline**

- KWin 6.8 ships with the kernel's plane colour pipelines off after wrong colours in games and
  videos; its main branch has them on
  ([`drm_gpu.cpp`](https://invent.kde.org/plasma/kwin/-/blob/v6.8.4/src/backends/drm/drm_gpu.cpp)).
  Its release builds use no overlay plane on any GPU.
- KWin sends the display its own EDID's HDR metadata, never the client's. gamescope sends the
  client's.
- Mutter turned its HDR tone mapping off in 50; jay and wlroots have none; KWin and Hyprland use a
  curve on ICtCp's intensity; gamescope, BT.2390.
- On the RX 9070 XT (DCN 4.0.1), planes and the output after blending share four 3D LUTs; the
  laptop's Raven (DCN 1.0) has no step after blending. No CRTC colour pipeline is in Linux 7.4.
- amdgpu dithers to the link's depth by itself, spatially, and gives no property to say otherwise.
- No protocol serves calibration. ArgyllCMS and DisplayCAL measure through XWayland. macOS alone
  has reference modes, which fix gamut, white, gamma and brightness and turn off True Tone and
  Night Shift ([Apple](https://support.apple.com/en-us/108321)).

**Displays**

- The PG32UCDM in HDR shows about 1,025 to 1,065 cd/m² on 2 % of the screen and 255 to 272 on all
  of it; in SDR with uniform brightness, a constant 245 to 265
  ([TFTCentral](https://tftcentral.co.uk/reviews/asus-rog-swift-pg32ucdm),
  [TechSpot](https://www.techspot.com/review/2805-asus-rog-swift-pg32ucdm/)). Its logo dimming
  lowers ordinary applications from 245 to about 220. *(reported)* ASUS says that turning its OLED
  care off may affect the warranty
  ([ASUS](https://rog.asus.com/articles/gaming-monitors/how-to-use-asus-oled-care-to-protect-your-rog-oled-monitor/)).
- Burn-in: less brightness and less static content help; moving the picture by a pixel helps
  little; two televisions of 2026 marked after about 600 hours
  ([RTINGS](https://www.rtings.com/tv/learn/longevity-3-0)). No compositor protects an OLED.
- `wl_output` cannot describe a triangular subpixel layout; GTK 4 antialiases in grey alone.
- On an LCD, SDR white in HDR lowered by the picture alone costs contrast: brightness belongs to
  the backlight there ([TFTCentral](https://tftcentral.co.uk/articles/heres-why-you-should-only-enable-hdr-mode-on-your-pc-when-you-are-viewing-hdr-content)).

**Films**

- mpv, Kodi and Chromium map tones themselves, to the description the compositor prefers: a false
  description, or a second mapping, spoils the picture.
- Chromium 159, thus Brave, composites its video itself by default and passes HDR metadata to KWin
  alone. Firefox 162's HDR is off on Linux, on in its nightly builds.
- KWin, Mutter and wlroots place a video's chroma samples at the centre whatever the video says.
- No compositor matches the refresh rate to a film. `content-frame-rate-v1` is a draft
  ([MR 518](https://gitlab.freedesktop.org/wayland/wayland-protocols/-/merge_requests/518)).

**Games**

- Proton starts games in XWayland by default. Mesa 26.3.0's RADV has `VK_AMD_anti_lag`
  ([notes](https://docs.mesa3d.org/relnotes/26.3.0.html)).
- Input to photon on KWin 6.7.2 with an RTX 4070 SUPER at 500 Hz: Wayland 4.93 ms, X11 4.79,
  XWayland 8.06 ([measured by photodiode](https://marco-nett.de/blog/measuring-input-latency-on-linux-x11-vs-wayland-vrr-dxvk/)).
- Linux 7.4 turns on HDMI 2.1's full rates with VRR on AMD
  ([kernelnewbies](https://kernelnewbies.org/Linux_7.4)). A KMS property that bounds VRR's rate is
  proposed ([series](https://lists.freedesktop.org/archives/dri-devel/2026-November/612050.html)).
- A nested gamescope reads a refresh of 0 in `wp_presentation` version 1 as "the host has VRR".

**Capture**

- OBS ignores the colours PipeWire announces: it takes SDR alone; HDR comes from a hook in the game,
  [obs-vkcapture](https://github.com/nowrep/obs-vkcapture). Mutter alone has released HDR casts.
- Recorders that read the display through the kernel (gpu-screen-recorder, Sunshine) bypass the
  compositor, thus any rule that hides a window. *(inferred)*
- KWin, niri and Hyprland hide chosen windows from casts.
- Sunshine captures through `wlr-screencopy`, a portal or the kernel, and sends input through uinput
  ([its configuration](https://github.com/LizardByte/Sunshine/blob/master/docs/configuration.md)).
  Steam's streaming takes the portal's PipeWire stream on Wayland; users report a black picture on
  Hyprland, a second stream that hangs on KDE, and a prompt for remote input on GNOME and KDE
  ([Steam's issues](https://github.com/ValveSoftware/steam-for-linux/issues)). *(reported)*

**Creation and 3D**

- DaVinci Resolve is an X11 program without an HDR or 10-bit viewer on Linux; its manual points to
  a DeckLink card. Xwayland draws at 8 bits a channel and carries no colour description.
- Blender shows HDR through FP16 buffers, `ext_linear` and a parametric description
  ([`GHOST_ContextVK.cc`](https://github.com/blender/blender/blob/v5.3.1/intern/ghost/intern/GHOST_ContextVK.cc));
  darktable 5.8 through 16-bit `wl_shm` formats
  ([its notes](https://github.com/darktable-org/darktable/blob/release-5.8.0/dev-doc/display_presentation.md)).
  Krita 6 speaks the colour protocol but starts in XWayland.
- Wine 12's Wayland driver and yabridge do not use `xdg-foreign`: a plugin's window is placed by the
  X11 window manager.
- SDL3 takes XWayland when the compositor lacks `fifo-v1`
  ([`SDL_waylandvideo.c`](https://github.com/libsdl-org/SDL/blob/release-3.4.4/src/video/wayland/SDL_waylandvideo.c)).
  Unreal, Houdini and, by default, Godot are X11 programs too.
- gamescope protects the focused game's video memory with the kernel's `dmem.low`.
- SteamVR and Monado need `drm-lease-v1`.

**Trading, office, browsers**

- TradingView's desktop program, Java programs (TWS, thinkorswim) and Wine's are X11: they place
  their windows and keep them on top themselves, which Yuna ignores
  (`crates/yuna/src/xwayland/windows.rs`).
- GTK 4.20 and later leaves dead keys and Compose to the compositor's input method when
  `text-input-v3` is offered ([niri's notes](https://github.com/niri-wm/niri/blob/main/docs/wiki/Application-Issues.md),
  [issue #28](https://github.com/HoneySlatt/Yuna/issues/28)).
- KWin has sent windows back to their places only at the start of a session since 2026-11-30.
- Chromium's detached tabs need `xdg-toplevel-drag-v1`. Firefox's picture in picture uses an
  experimental protocol that KWin offers, `xx-pip`. Both browsers assume an sRGB screen in SDR.

**Accessibility and reaching other machines**

- niri, GNOME and COSMIC give a screen reader its keys through a D-Bus interface
  ([niri's notes](https://github.com/niri-wm/niri/blob/main/docs/wiki/Accessibility.md)); KWin's and
  Windows' magnifiers follow the text cursor.
- KWin and GNOME serve a remote desktop, with a virtual screen of the client's size.
- An on-screen keyboard or a voice tool types through the virtual input protocols or libei; one
  that uses the kernel's uinput passes beneath any rule of the compositor.

## Field watch of 2026-12-13

The first field watch ([ADR-0171](adr/0171-the-field-watched-every-six-weeks-the-updates-with-it.md)):
what the field released or merged from 2026-11-14 to 2026-12-13, read on 2026-12-13 in release
pages, tags, merged changes and commit messages. Each item ends with its outcome. Not read:
lore.kernel.org (refused; the DRM pulls read as merge commits in Linus's tree), AMD's newsroom
(empty pages), the full notes of KWin 6.8.4 and of Xwayland's tags.

**Wayland and wayland-protocols**

- No release: wayland 1.26.0 (2026-07-16) and wayland-protocols 1.50 (2026-10-29) are the newest
  ([wayland-protocols](https://gitlab.freedesktop.org/wayland/wayland-protocols/-/tags)). Merged
  on main since 1.50: clarifications of `ext-background-effect` and of xdg-shell's sizes (never
  negative). *Nothing.*
- Proposals active in the window, none merged: `color-management` version 4 (MR 539); a capture
  source for the whole desktop (MR 557); `ext-transient-output`, virtual outputs for remote
  sessions (MR 546); `wp_content_frame_rate_v1`, a video's rate told to the compositor (MR 518);
  an xdg-shell `resize` capability for tiling compositors (MR 556). *Read again at the next watch.*

**The rivals**

- Releases: KWin 6.8.4 (2026-12-01, fixes), Mutter 51.2 (2026-12-01), gamescope 3.17.1 (a tag of
  2026-12-04, no notes: Wayland clipboard, BT.2100 image descriptions). niri 26.04, Hyprland
  0.57.2, wlroots 0.20.2 and sway 1.12 have none. niri's repository moved to
  [niri-wm/niri](https://github.com/niri-wm/niri). *Nothing.*
- **niri stops its one frame callback a second to hidden windows** (main, `8cace164`, 2026-11-27):
  "unconditional 1 FPS callbacks aren't actually a good idea. Other compositors (Mutter, sway)
  don't send them, and clients developed their own workarounds" (GLFW, SDL2, Xwayland); Firefox
  takes a second without a callback for occlusion, so niri's callbacks kept it from noticing it
  was hidden. A window rule, `offscreen-fps`, keeps them for games that stall when hidden.
  Chromium uses xdg-shell's `suspended` from version 6, and a callback timeout below it
  (`e770f4225`, 2026-12-07). Yuna sends one a second and `suspended`
  ([ADR-0118](adr/0118-frames-presentation-times-and-the-clock.md)). *Decided by the owner:
  [ADR-0172](adr/0172-hidden-windows-get-no-frame-callbacks-hidden-games-keep-their-pace.md).*
- KWin's and Mutter's main branches send `wp_presentation` version 3 and its `fixed_rate` and
  `variable_rate` flags (KWin `5c3aa832`, 2026-12-09; Mutter `f46648ab`, 2026-12-02). KWin's main
  offers `commit-timing-v1` by default; Hyprland's main offers `color-representation-v1`
  (`489b1119`, 2026-11-19). *The rivals' columns of [`protocols.md`](protocols.md) updated.*
- niri offers `single-pixel-buffer-v1` only in its tests (`src/niri.rs`, `#[cfg(test)]`): the
  survey's and `protocols.md`'s `Y` were wrong. Hyprland's `color-management-v1` is version 1
  behind `render:cm_enabled`, version 3 behind `experimental:wp_cm_1_2` as well. *Corrected.*
- Mutter's main drives adaptive backlight modulation through a KMS property (2026-11-20).
  *Read at Stage 5's design, with OLED care.*

**The clients**

- Chromium ([chromium/chromium](https://github.com/chromium/chromium), main):
  `xdg-session-management-v1` supported and on by default (`477646da9`, `c901dc5fc`,
  2026-12-02), so that GNOME and KWin put a relaunched browser's windows back on their
  workspaces; `xdg-dialog-v1` (`492b8b527`); `xdg_toplevel.wm_capabilities` honoured
  (`7b3400fd2`, 2026-12-08); occlusion reported from `suspended` or stalled callbacks
  (`999fa2e3d`); pointer lock's unadjusted movement (`4ff4fed2c`); HDR video metadata passed to
  the compositor in fullscreen, for KWin alone, recognised by a KDE global (`4f9f659a0`,
  2026-11-25). Outcomes: `wm_capabilities`, [issue #17](https://github.com/HoneySlatt/Yuna/issues/17):
  Yuna announced an empty list; it announces fullscreen and maximise since M2.6b
  ([ADR-0173](adr/0173-the-window-managers-capabilities-fullscreen-and-maximise-not-yet-minimise.md)); session management is planned at 2c already; the HDR allowlist
  is *read at Stage 5's design*.
- Firefox ([mozilla-firefox/firefox](https://github.com/mozilla-firefox/firefox), main): HDR on
  Wayland turned on in Nightly (bug 2084901, 2026-12-08), needing advertised dmabuf formats for
  HDR video (bug 2083037); the window's attention asked through `xdg-activation` (bug 2092658);
  a GPU process on Wayland (bug 1732951). *Read at Stage 5's design*; attention, *nothing* until
  Yuna's focus behaviour at 2c.
- SDL3 uses `fifo-v1` and `commit-timing-v1` for its framebuffer's vsync (`729a3ea5`,
  2026-11-17). Mesa's WSI adds scRGB and BT.2100 image descriptions. GTK, mpv, Wine and Xwayland
  start no new protocol. *`protocols.md`'s clients updated.*

**The kernel, Mesa and Vulkan**

- Linux: stable 7.3.8, mainline 7.4-rc6 (2026-12-06), 7.4 due about 2026-12-20; the survey had
  read 6.18. Since then: the DRM scheduler's default policy is fair from 7.2 (drm-next of
  2026-06-17: "change default to fair scheduler"); a `FIXED_MATRIX` colour operation with six
  YCbCr to RGB matrices in 7.4, in amdgpu and vkms; connector properties `panel_type` (OLED,
  LCD; 7.1) and colour format (7.3); amdgpu's HDMI 2.1 FRL, VRR and ALLM (7.2, 7.4); amdgpu's
  FreeSync code unchanged in substance from 6.18 to 7.4-rc6. Outcomes: the priority's measure of
  [ADR-0135](adr/0135-priority-against-a-game-amds-master-override-turned-on-at-2b-on-a-measure.md)
  records the kernel and its scheduler's policy (the survey's line
  [above](#blending-and-a-compositors-priority) updated); the colour operation and the panel's
  type are *read at Stage 5's design*; VRR, *nothing*.
- Mesa: 26.3.1 (2026-11-18), 26.2.8 and 26.3.2 (2026-12-09), fixes; 27.0's first candidate is
  due 2027-01-13. `VK_EXT_present_timing` on Wayland, in Mesa since 26.2.0, reads
  `wp_presentation` and `commit-timing` on `CLOCK_MONOTONIC`, as ADR-0118's clock. *Nothing.*
- Vulkan 1.4.369 to 1.4.371; `VK_EXT_external_semaphore_drm_syncobj` (1.4.370) imports and
  exports timeline semaphores as DRM syncobjs, not yet in Mesa. *For M2.15*, explicit
  synchronisation; M2.8d did not need it.
- Hardware: no AMD or Intel GPU that changes Yuna's tiers; no VESA or HDMI Forum publication.
  *Nothing.*

**Rust, the crates and Smithay**

- Rust 1.100.1 (2026-11-27) fixes a regression of type inference; 1.101.0 is due 2026-12-24,
  1.102.0 2027-02-04 ([Cargo's changelog](https://doc.rust-lang.org/cargo/CHANGELOG.html)).
  1.101 makes stable `Result::into_ok` (beside ADR-0140's `!`), `#[optimize(size)]`, and Cargo's
  `profile.trim-paths`. Outcomes: the toolchain raised to 1.100.1 at this watch; 1.101's
  features weighed at the next watch, with its notes.
- RustSec: three advisories against `serde_json` (RUSTSEC-2026-0649, -0650, -0659, 2026-12-06),
  fixed in 1.0.157, which `Cargo.lock` holds; `Cargo.toml` asks 1.0.154 or later. zbus 6.6.0
  (2026-11-30) bounds the D-Bus messages a peer sends (header fields over 64 MiB refused, a stack
  overflow fixed) in `zbus::wire`, which Yuna's accessibility buses use; Yuna has 6.3.0.
  Outcomes: `serde_json`'s floor raised to 1.0.157 and zbus to 6.6.0 at this watch. `polling`
  3.12.0 (2026-12-03) wakes an untimed wait once for nothing
  ([smol-rs/polling#284](https://github.com/smol-rs/polling/issues/284)), which Yuna's rest
  tests caught: held at 3.11.0 ([debt](debt.md#dependencies)).
- wayland-rs: no release since 0.31.14; its main branch reshapes `Dispatch`, drops
  `delegate_dispatch!` and `WEnum`, and carries wayland 1.26's `wl_seat`. *Read at M2.13's
  design*: Stage 2's core does not tie itself to 0.31's shapes. calloop, x11rb, drm-rs and
  xkbcommon: nothing new.
- Upstream Smithay, unreleased: `wl_keyboard` version 10's key repeat by the compositor;
  xdg-foreign exports by the compositor; an unchanged selection no longer broadcast again; no
  panic when a DRM cursor's buffer fails to map. None of Yuna's six patches
  ([smithay-patches](smithay-patches.md)) landed. *Read at M2.12 to M2.14, which replace these
  modules.*

## Agents' programs contained

Read on 2026-12-13 for [ADR-0174](adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md),
in the man pages pid_namespaces(7), user_namespaces(7), prctl(2) and PR_SET_PDEATHSIG(2const),
Linux master's `kernel/pid_namespace.c`, `kernel/exit.c` and `kernel/signal.c`, and the clients'
documentation and sources.

- **A PID namespace's init.** When it dies, the kernel kills every other process of the
  namespace (`zap_pid_ns_processes`). It receives only the signals it handles, apart from SIGKILL
  and SIGSTOP sent from an ancestor namespace. `getppid` gives it 0. A `/proc` shows the pids of
  the namespace that mounted it. `SO_PEERCRED` gives a peer's pid in the reader's namespace, 0
  if the peer is outside it. `SO_PEERPIDFD` has no namespace check.
- **`PR_SET_PDEATHSIG`** fires when the parent *thread* exits, or when a subreaper the child was
  given to exits. It is cleared on fork, on a setuid or file-capability exec, and on a change of
  uid. Orphans go to the nearest living subreaper above them, else to their namespace's init.
- **Unprivileged namespaces.**
  - A PID namespace needs `CAP_SYS_ADMIN`, which a user namespace made in the same call gives.
  - Debian 12 and 13, Arch (apart from `linux-hardened`) and NixOS allow it.
  - Ubuntu 24.04 lets an unconfined program make a user namespace but gives it no capability
    there, unless `kernel.apparmor_restrict_unprivileged_userns=0`. GitHub's `ubuntu-24.04`
    runner keeps the restriction: the proposal to lift it (actions/runner-images #11489) was
    closed unmerged.
  - Docker's default seccomp profile asks `CAP_SYS_ADMIN` for any `CLONE_NEW*` flag and answers
    `clone3` with ENOSYS. Flatpak refuses `CLONE_NEWUSER` to its apps.
- **What a user namespace changes for a program.**
  - A setuid bit is ignored when the file's owner is not mapped.
  - Files of unmapped users show as the overflow user, `nobody`.
  - User namespaces nest up to 32 levels: Chromium's and Electron's sandboxes, bwrap and Flatpak
    work inside one.
- **cgroups v2.** `cgroup.kill` (Linux 5.14) kills a whole tree, safe against forks;
  `cgroup.freeze` dates from Linux 5.2. Moving a process needs write access to the common
  ancestor's `cgroup.procs`, which a systemd user session's scopes give and CI and containers do
  not. Both need a live writer.
- **pidfds.** `pidfd_send_signal` dates from Linux 5.1, `CLONE_PIDFD` from 5.2, and
  `PIDFD_SIGNAL_PROCESS_GROUP` from 6.9. rustix 1.1.6 sends no flags and has no `clone3`. Rust
  1.100's `std::os::linux::process` (pidfds from `Command`) is unstable.
- **The MCP clients.**
  - Claude Code runs local MCP servers outside its sandbox. It stops a stdio server with SIGINT,
    SIGTERM 100 ms later and SIGKILL 400 ms after that.
  - Codex starts a server as a process group's leader. It sends SIGTERM to the group, then
    SIGKILL 2 s later. Its own commands run under bwrap with `--unshare-pid`.
  - OpenCode speaks stdio MCP and has no sandbox.
- **The rivals and tools.**
  - None of Sway, KWin, cage, gamescope or niri ends its programs once it is SIGKILLed:
    - Sway forks and calls `setsid`;
    - KWin detaches;
    - gamescope walks `/proc` at its exit;
    - niri puts its spawns in a systemd scope when it runs as a service.
  - bubblewrap's `--die-with-parent` is `PR_SET_PDEATHSIG` with SIGKILL. bubblewrap always sets
    `no_new_privs`, and runs its own init in a PID namespace.

## Compositors' command interfaces

Read on 2026-12-13 for [ADR-0180](adr/0180-the-ipcs-wire-json-lines-its-shapes-written-once-in-yuna-shared-with-mcp.md)
to [ADR-0184](adr/0184-the-ipcs-socket-one-per-seat-the-users-alone-its-bounds-mcps.md), in each
project's source and documentation: niri 87b8944 (26.04), sway afc2d54 (1.12), Hyprland 250940b
(0.57.2), Wayfire 669bbe3 (0.11.0), river dba7e0e (0.5.2), cosmic-comp 5035d8a, KWin 9522ba1,
Mutter fda760c, mango a91b766 (0.19.15).

- **Transport and format.**
  - niri: JSON lines on `$NIRI_SOCKET`, `niri.<display>.<pid>.sock`; its serde types in the
    crate `niri-ipc`, mapped from and to niri's own; "not API-stable in terms of the Rust semver",
    its JSON "should remain stable", fields and variants added.
  - sway: a 14-byte header (`i3-ipc`, a length, a type, native byte order) before JSON; command
    strings, the configuration's grammar. miracle-wm speaks it for `swaymsg` and Waybar.
  - Hyprland: text on `.socket.sock`, JSON on a `j/` flag; events `EVENT>>DATA` on
    `.socket2.sock`. 0.57 moved `dispatch` to Lua expressions: scripts of the text form broke.
  - Wayfire: a 4-byte length before JSON, methods by name. river 0.5: no socket, a Wayland
    protocol for one window manager, "stable. We do not break window managers." COSMIC: Wayland
    protocols only. Mutter: D-Bus, a serial checked when a configuration is applied.
- **Events.** niri sends the whole state first, then drops a reader past 64 queued events;
  Hyprland drops one past 64; sway past 4 MB of unwritten replies; mango sends the state first.
- **Windows.** No rival tells a window minimised but Wayfire's and mango's fields; niri has no
  fullscreen field.
- **Outputs.** sway (`create_output`), Hyprland (`output create headless`) and Wayfire
  (`create-headless-output`) add virtual outputs at run time; niri does not (a pull request open).
- **Security.** Every socket is in the runtime folder, none chmod'ed, no peer checked (Hyprland
  reads the pid for its handlers); no rival scopes commands per client or has a seat in its IPC.
