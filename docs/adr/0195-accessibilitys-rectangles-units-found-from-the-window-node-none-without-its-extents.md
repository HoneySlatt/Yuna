# 0195. Accessibility's rectangles: units found from the window node, none without its extents

- Status: Accepted; supersedes [0191](0191-accessibilitys-rectangles-units-found-from-the-window-node-right-or-null.md)
- Date: 2026-12-14

## Context

The `accessibility` tool gives each node a rectangle in its output's logical units, which
`pointer` clicks ([ADR-0190](0190-accessibility-a-session-bus-beside-each-seats-chromium-woken-nothing-awake-at-rest.md)).
A toolkit gives a node's extents in its window's coordinates, but in units and from an origin of
its own, which AT-SPI does not name. [ADR-0191](0191-accessibilitys-rectangles-units-found-from-the-window-node-right-or-null.md)
decided to find them for each window from its window node, the root's child above the node, and
to measure a window node without extents by its largest descendant that spans the window. That
last rule rested on a reading of AccessKit's source in M2.18c: egui gives its root no bounds.

M2.18d ran GTK 3, GTK 4, Qt, Chromium and egui at scales 1 and 1.5, on Wayland and X11, and read
their raw extents ([survey](../survey.md#the-agents-toolbox)):

- None of 38 window nodes lacked extents. AccessKit gives its window node the window's size,
  which accesskit_winit sets on each resize (`accesskit_atspi_common` 0.21.1, `src/node.rs:547-558`);
  egui's root ui node, below it, has none, as egui gives its containers none.
- The window node spans the window geometry or the surface; a web document spans the node that
  holds it. Chromium on X11 does not scale itself at XWayland's scale 1.5: all of it, its page
  too, is in X11 pixels, not mixed as ADR-0191's context said.
- AccessKit's documentation says that setting the window's bounds "only makes sense under X11"
  (`accesskit_unix` 0.24.1, `src/adapter.rs:169-172`): an integration other than accesskit_winit
  may leave them unset on Wayland, and its window node then answers (-1, -1, -1, -1).

A challenger's review found that the descendant rule would place nothing in egui's tree, whose
containers have no bounds, and could misplace a tree whose parts count in different units: the
largest descendant of a page that fills its window is in device pixels, which would put every
native node at two thirds of its place, silently.

## Decision

The owner chose, on 2026-12-14:

- **A rectangle is right or absent.** When Yuna cannot tell in what units and from what origin a
  node is counted, its `rect` is null and the node says why in `no_rect`, a short reason. Added
  to the tool's contract. Unchanged from ADR-0191.
- **Units and origin found, not listed per toolkit.** For each window, Yuna compares its window
  node's extents with what it knows of the window: its window geometry's size and its place in
  its surface, its surface's size, and the scale its client draws at (the fractional scale it
  asked for, else its committed buffer scale; XWayland's for an X11 window). The one candidate, a
  unit (1 or that scale) and an origin (the window geometry's corner or the surface's), that puts
  the window node on the window geometry or on the surface, size and position within a pixel,
  gives the transform; none, or two that differ, give null and a reason. Unchanged from
  ADR-0191.
- **A window node without extents gives none.** Absent, or of a width or a height not above
  zero, it leaves its window's nodes without a rectangle, the reason "units unknown: its window's
  node has no extents"; no descendant stands in for it. This replaces ADR-0191's rule.
- **Each unit space calibrated.** A web document's units are found against its parent, the native
  node that holds it: their ratio must be 1, the client's scale or its inverse, size and position
  agreeing within a pixel; otherwise null and a reason. Unchanged from ADR-0191.
- **Figures from real programs as tests.** What M2.18d's runs read of GTK 3, GTK 4, Qt, Chromium
  and egui become unit tests of the calibration (`placement/tests.rs`), run by `scripts/check.sh`
  at each push. Unchanged from ADR-0191.

## Alternatives considered

- **The largest descendant that spans the window**, ADR-0191's rule: it places nothing in egui's
  tree, can misplace a tree of mixed units in silence, costs a call more a node on walks already
  cut at their deadline, and only invented trees would test it.
- **Units every spanning descendant agrees on**: safer, but still code no program seen needs, and
  it too places nothing in egui's tree.
- **A table of rules per toolkit name and version, a best-effort rectangle marked "guessed", null
  without a reason**: rejected by ADR-0191, for its reasons, which hold.

## Consequences

- An agent never clicks beside a node in silence; it is told why a node has no rectangle and may
  use the keyboard instead.
- A toolkit that leaves its window node without extents has no rectangles until its figures are
  read and a way to place it is decided.
- A toolkit that fixes its units is followed without a change in Yuna.
- A window whose shape makes two candidates fit, a square of 80 units with a 20-unit shadow at
  scale 1.5, has no rectangles for its nodes.
- A node on a surface of its own, a popover or a menu in a window of its own, stays placed as its
  toolkit counts it from its window, untested ([debt](../debt.md#accessibility)).

## Validation and reconsideration

M2.18d is done when egui's, Chromium's and GTK 3's nodes are clicked right at scales 1 and 1.5,
on Wayland and, for GTK 3 and Chromium, on X11, and GTK 4's and Qt's stories keep passing.
Proposed again when a run finds a window node without extents in a program an agent needs (an
AccessKit integration other than accesskit_winit on Wayland, which AccessKit's documentation
allows), when a toolkit's units cannot be found this way, or when a Wayland protocol gives each
surface its accessible root and units.
