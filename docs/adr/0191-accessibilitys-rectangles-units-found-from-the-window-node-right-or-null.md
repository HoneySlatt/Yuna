# 0191. Accessibility's rectangles: units found from the window node, right or null

- Status: Superseded by [0195](0195-accessibilitys-rectangles-units-found-from-the-window-node-none-without-its-extents.md)
- Date: 2026-12-14

## Context

The `accessibility` tool gives each node a rectangle in its output's logical units, which
`pointer` clicks ([ADR-0190](0190-accessibility-a-session-bus-beside-each-seats-chromium-woken-nothing-awake-at-rest.md)).
Today it is where Yuna draws the window plus the node's extents, in window coordinates, less its
window node's, the toolkit's units taken for Yuna's. That holds for GTK 4 and for Qt on Wayland
and X11. A prototype on 2026-12-14, an output at scale 1.5 and a tiled window of 616 × 688
logical units, found it wrong elsewhere ([survey](../survey.md#the-agents-toolbox)):

- GTK 3 on X11 counts in X11 pixels: its window node is 924 × 1032, 1.5 times the window.
- GTK 3 on Wayland counts from its surface, its 20-unit shadow kept while tiled: a click lands 20
  units up and left.
- Chromium counts from its surface: its browser window keeps a 10-unit border while tiled. Its
  own interface is in logical units; its web content in device pixels, 1.5 times, its offset
  scaled too. On X11 the two are mixed the other way.
- egui scales its tree by its pixels per point: its widgets are in device pixels, and its window
  node has no extents of its own.

Yuna tells each surface two scales, the fractional one and an integer buffer scale
(`scale.rs`); a toolkit counts in the one it uses.

## Decision

The owner chose, on 2026-12-14:

- **A rectangle is right or absent.** When Yuna cannot tell in what units and from what origin a
  node is counted, its `rect` is null and the node carries a short reason (for example "units
  unknown: the window node has no extents"). The field is added to the tool's contract, whose
  revision rises.
- **Units and origin found, not listed per toolkit.** For each window, Yuna compares its window
  node's extents with what it knows of the window: the window geometry's size and corner, the
  surface's, and the scales the client uses (the fractional scale it bound, else its committed
  buffer scale; Xwayland's for an X11 window). The one candidate, an origin and a unit, whose size
  and position both match within a pixel gives the transform; none, or two tied, give null and a
  reason. A window node without extents is measured by its largest descendant that spans the
  window, or gives null.
- **Each unit space calibrated.** A subtree that changes units, Chromium's web document, is
  calibrated against the native node that holds it: its ratio must be 1, the client's scale or
  its inverse, and its position must agree; otherwise null and a reason.
- **Figures from real programs as tests.** What the prototype and M2.18d's runs read of GTK 3,
  Chromium and egui (window nodes, nodes, geometry, scales) become unit tests of the calibration,
  run by `scripts/check.sh` at each push.

## Alternatives considered

- **A table of rules per toolkit name and version**: direct, but it breaks without a word when a
  toolkit changes, and fixes Chromium's mixed units by its name.
- **A best-effort rectangle marked "guessed"**: the agent always has a target, but a hurried agent
  ignores the mark and clicks beside the node.
- **Null without a reason**: no contract change, but the agent cannot tell why a node is not
  placed.

## Consequences

- An agent never clicks beside a node in silence; it is told why a node has no rectangle and may
  use the keyboard instead.
- A toolkit that fixes its units (Chromium's web content in logical units one day) is followed
  without a change in Yuna.
- A window whose shape makes two candidates match, a square of 80 units with a 20-unit shadow at
  scale 1.5, has no rectangles for its nodes.
- A node on a surface of its own, a popover or a menu in a window of its own, stays placed as its
  toolkit counts it from its window, untested ([debt](../debt.md#accessibility)).

## Validation and reconsideration

M2.18d is done when egui's, Chromium's and GTK 3's nodes are clicked right at scales 1 and 1.5,
on Wayland and, for GTK 3 and Chromium, on X11; GTK 4's and Qt's stories keep passing. Proposed
again when a toolkit's units cannot be found this way, or when a Wayland protocol gives each
surface its accessible root and units.
