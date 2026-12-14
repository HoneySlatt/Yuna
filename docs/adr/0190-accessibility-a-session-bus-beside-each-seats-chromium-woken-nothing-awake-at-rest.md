# 0190. Accessibility: a session bus beside each seat's, Chromium woken, nothing awake at rest

- Status: Accepted; supersedes 0094; superseded in part by [0196](0196-accessibility-chromium-woken-once-at-its-embedding.md) (how Chromium's web content is woken)
- Date: 2026-12-14

## Context

[ADR-0094](0094-the-accessibility-tree-yuna-as-the-registry-of-each-seats-bus.md) made Yuna the
AT-SPI registry of one `dbus-daemon` per agent's seat, read through the `accessibility` tool.
Three of its limits are debt that M2.18c and M2.18d pay ([debt](../debt.md#accessibility)): egui
and every AccessKit program export nothing, Chromium's web content needs a switch the agent must
know, and the daemon wakes once after each walk. Facts read on 2026-12-14
([survey](../survey.md#the-agents-toolbox)):

- AccessKit 0.24.1, egui 0.37's, opens the session bus first and reads `IsEnabled` of
  `org.a11y.Status` on `org.a11y.Bus`; only when it is true does it connect to
  `AT_SPI_BUS_ADDRESS`. A program of Yuna's has no session bus, so AccessKit never turns on.
- GLib's shared session-bus connection is made with `exit-on-close` true
  (`gio/gdbusconnection.c:7983`): a GTK program, a GApplication, or the ATK bridge of GTK 3,
  Chromium and Firefox is sent SIGTERM when its session bus closes.
- Chromium 159 turns its ATK bridge on with `ACCESSIBILITY_ENABLED=1`, but exports a page's tree
  only in an accessibility mode with native APIs. An AT-SPI client's `GetAttributes` on a node,
  which Orca calls, sets that mode (`ax_platform_node_auralinux.cc:2272`). Run on 2026-12-14:
  without `--force-renderer-accessibility` Yuna saw Chromium's application and frame alone; after
  one `GetAttributes` on the frame, the page's button.
- dbus-daemon 1.16.4 arms a timer when a call waits for a reply and lets it fire once after the
  reply came (`bus/expirelist.c`): the wake measured at M1.11. Without a `reply_timeout`, its
  default is "never" (`bus/config-parser.c:551`), and the timer disarms when no call waits. A
  call to a program that leaves is answered at once with an error (`bus/connection.c:1895-1910`).
- The bus refuses a connection's calls past `max_replies_per_connection` waiting for replies
  (`bus/connection.c:2003-2014`).

## Decision

The owner chose, on 2026-12-14, one decision at a time:

- **Yuna is the registry** of each seat's accessibility bus: it owns `org.a11y.atspi.Registry` and
  answers what GTK, Qt, AccessKit and the ATK bridge ask of it, every call at once; it registers
  no event listener and sends no ping. Unchanged from ADR-0094.
- **Two `dbus-daemon`s per seat, from nixpkgs**: the accessibility bus, and beside it a session
  bus given only to the programs started with accessibility. Yuna owns `org.a11y.Bus` on the
  session bus and answers `org.a11y.Bus.GetAddress` with the accessibility bus's address and
  `org.a11y.Status` with `IsEnabled` true and `ScreenReaderEnabled` false, through `Get` and
  `GetAll`; it never sends `PropertiesChanged`. Both start with the seat's first program started
  with accessibility, never before; a program is given their addresses only once Yuna owns both
  names, and Yuna keeps both names until the buses end. They belong to the seat and end with it
  and with Yuna. Each is watched on its own: an accessibility bus that ends is removed and started
  again on demand while the session bus stays, and Yuna's answers name the same address; a
  session bus that ends takes its GLib programs with it, and is started again on demand. The
  session bus is the at-spi launcher's pattern: the accessibility bus can fail or restart without
  ending the programs, which GLib would end with their session bus.
- **No reply timeout.** Neither bus sets `reply_timeout`, so that nothing runs once every call is
  answered. Yuna bounds what a program that never answers costs: its calls past their deadline
  count against that program's own in-flight calls, never against the bus's; a program is said not
  answering when nothing has come from it since its oldest such call and its deadline, and gets no
  new call then; the accessibility bus's `max_replies_per_connection` covers every call Yuna can
  have waiting, its in-flight calls and the stuck calls of every application together. A call to
  a program that ends is answered by the daemon.
- **Yuna wakes Chromium's web content.** When an application whose toolkit is Chromium embeds,
  Yuna calls `GetAttributes` once on each of its frames, as Orca does, so that `accessibility:
  true` is enough for Chromium and Electron and Yuna never edits an agent's command. When a
  Chromium page's document still has no children, the result says that
  `--force-renderer-accessibility=basic` turns it on.
- **D-Bus through Yuna's own connection on `zbus` 6.3 without its default features**, on its event
  loop, with no thread and no runtime. Unchanged from ADR-0094.
- **Accessibility is off by default.** `spawn start` takes `accessibility: true`; without it a
  program runs as the owner's does, told by `NO_AT_BRIDGE` and `GTK_A11Y=none` not to look, and
  has no session bus. Unchanged from ADR-0094, but for the session bus.
- **The `accessibility` tool** walks the trees of the seat's applications, bounded in nodes,
  depth, calls in flight and a deadline per application, and gives each matching node its role,
  name, states and a rectangle in the output's logical units, which `pointer` clicks
  ([ADR-0191](0191-accessibilitys-rectangles-units-found-from-the-window-node-right-or-null.md)).
- **Nothing wakes at rest**, the budget: from 1 s after a walk's answer and for 30 s, Yuna and
  both daemons switch context 0 times, with GTK 3, GTK 4, Qt, Chromium and egui on the buses,
  counted from `/proc` by an automatic test. A count of context switches is not a time: it runs
  without the owner's go. The programs' own wakes are not counted.

## Alternatives considered

- **The accessibility bus as the session bus too**: one daemon and the least code, but its death
  or restart would end, by SIGTERM, every GTK, Chromium and Firefox program of the seat, where
  today they only lose their tree.
- **A session endpoint of Yuna's own, with no daemon**: no process more and no GApplication
  uniqueness, but a bus that lies to toolkits (it would grant every name and route nothing), and
  more code reading untrusted bytes.
- **The agent passes `--force-renderer-accessibility=basic`**: nothing hidden, but a forgotten
  switch costs the agent a round trip, and ADR-0094's single switch is lost for Chromium.
- **Yuna adds the switch to a Chromium command**: Yuna would edit an agent's command and guess
  which programs are Chromium (Brave, Electron, wrappers).
- **A reply timeout kept, or one wake tolerated after each walk**: simpler bookkeeping, but
  something wakes at rest.
- **Counting after 6 s of quiet**, M1.11's method: it hides any wake under 6 s, the one removed
  here among them.
- **`at-spi2-registryd`, `zvariant`, Yuna's own encoding, zbus's own connection, the `dbus` crate,
  accessibility on by default**: rejected by ADR-0094, for its reasons, which hold.

## Consequences

- AccessKit programs are read: egui's nodes, with no change to egui.
- A program started with accessibility now has a session bus: a GApplication is unique on its
  seat, as on the owner's desktop (a second `gtk4-demo` hands over to the first); a program may
  own names there; a call to a service nobody provides fails at once, since the bus has no
  service folder.
- `IsEnabled` is true for every program on the session bus. That holds only while the session bus
  is given to programs started with accessibility alone: a program without accessibility given a
  session bus later, for portals or notifications, would need its answer per caller or a bus of
  its own.
- AccessKit sends its tree's change signals with no listener asked
  (`accesskit_unix/src/atspi/bus.rs:491`): the accessibility daemon wakes when an egui tree
  changes; Yuna does not, its one match rule being the bus's `NameOwnerChanged`.
- A program with accessibility holds up to three connections: its toolkit's to the accessibility
  bus, GLib's to the session bus, and Chromium's own.
- One more process per seat with accessibility, a `dbus-daemon` of a few MiB, started on demand.
- Chromium's web content is in the accessibility mode Orca's calls set (basic and extended
  properties), lighter than the bare switch's complete mode with a screen reader.

## Validation and reconsideration

Evidence at the decision: sources of AccessKit 0.24.1, egui 0.37.0, dbus 1.16.4, GLib and
Chromium 159; a prototype run of Chromium 159 woken by one `GetAttributes`; a challenger's review
of the design, whose findings shaped the second daemon, the bound on frozen programs and the
budget's count. M2.18c is done when egui's nodes are read and Yuna and both daemons meet the
budget; M2.18d when egui's, Chromium's and GTK 3's nodes are clicked right. Proposed again when a
Wayland protocol linking a surface to its accessible root is merged (`xdg-dbus-annotation-v1`),
when a program without accessibility needs a session bus, when Chromium stops answering Orca's
calls by turning its web content on, or when the desktop needs a real registry for a screen
reader.
