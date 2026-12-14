# 0196. Accessibility: Chromium woken once, at its embedding, its root asked

- Status: Accepted; supersedes in part [0190](0190-accessibility-a-session-bus-beside-each-seats-chromium-woken-nothing-awake-at-rest.md) (how Chromium's web content is woken)
- Date: 2026-12-14

## Context

Chromium exports a page's tree only in an accessibility mode with native APIs, which an AT-SPI
client's `GetAttributes` turns on, as Orca calls it
([ADR-0190](0190-accessibility-a-session-bus-beside-each-seats-chromium-woken-nothing-awake-at-rest.md)).
ADR-0190 had Yuna call it on each of a Chromium application's frames when it embeds, and say
`--force-renderer-accessibility=basic` when a page's document has no children. M2.18d found,
in Chromium's source (main, 2026-12-14; `ax_platform_node_auralinux.cc`, whose line 2272 ADR-0190
cites for 159, and `browser_accessibility_state_impl.cc`) and in runs of Chromium 159:

- `GetAttributes` on any of Chromium's objects, its application root included, turns the mode on
  for the whole process (`EnableAXModeFromPlatform`, basic and extended properties), and nothing
  turns it off: one call wakes every window, those opened later too.
- When Chromium embeds, its windows' nodes do not exist yet: a call per frame at that moment has
  nothing to call; a call made by the first walk that sees a frame leaves that walk without the
  page.
- `--force-renderer-accessibility=basic` sets a mode the wake already holds: a document without
  children after the wake is a page still loading or empty, which the switch would not change.
- Run on 2026-12-14 with one `GetAttributes` on each application's root at its embedding: GTK 3,
  GTK 4, Qt and egui answer it and change nothing; Chromium's pages are read and clicked at scales
  1 and 1.5 on Wayland and X11, and a second window's page is read with no wake of its own.

## Decision

The owner chose, on 2026-12-14:

- **Every application's root is asked its attributes once, when it embeds**, its toolkit not
  yet known, so that `accessibility: true` is enough for Chromium and Electron and Yuna never
  edits an agent's command. Its reply is not kept. A second call is not sent while one waits on
  the same connection, so that the calls Yuna waits on stay within the bus's
  `max_replies_per_connection`, which counts one wake per connection the bus takes. A wake the
  program or the bus answers with an error is not said done.
- **A note, not a switch.** For 2 s after the wake, a walk of a Chromium application says in
  `apps` that its pages' nodes come about a second after the wake, and to walk again or give
  `wait_ms`. Nothing names `--force-renderer-accessibility`.
- **Nothing awake at rest**: the wake is one call at an embedding, answered; ADR-0190's budget
  holds, counted with Chromium on the buses.

## Alternatives considered

- **ADR-0190's call on each frame at embedding**: Chromium has no frame then.
- **A call by each walk on each window it sees, each window noted once**: the call that wakes
  never sees the page, and the per-window record serves nothing, the mode being the process's.
- **A call by the first walk that sees a Chromium application**: nothing runs until an agent
  reads, and the toolkit is known; but the first call still misses the page.
- **The hint about `--force-renderer-accessibility=basic`**: it cannot fire before the wake, no
  document existing, and after it the switch adds nothing.

## Consequences

- An agent reads Chromium's pages from its first call made a second or so after the program's
  window appears, with no switch in its command.
- Every program started with accessibility is asked one call more, at its embedding.
- Chromium builds its pages' accessibility trees from their load on, not from an agent's first
  read: on the Steam Deck under load, a walk of a page of 9,000 buttons read some 200 nodes before
  its 3 s deadline, against 9,231 listed when the page loaded before the wake
  ([debt](../debt.md#accessibility)).

## Validation and reconsideration

Checked by the accessibility job's stories: Chromium's button clicked right on Wayland and X11 at
scales 1 and 1.5, a second window's page read, the rest budget with Chromium on the buses.
Proposed again when Chromium stops answering Orca's calls by turning its web content on, or turns
its mode off again, or when a toolkit reacts to a root's `GetAttributes`.
