# 0197. Accessibility's waits: a node placed, or one never placeable

- Status: Accepted
- Date: 2026-12-14

## Context

[ADR-0093](0093-a-call-that-waits-for-the-seats-events.md) rejected
a `wait_ms` on each tool, "one waiting rule per tool"; the `accessibility` tool has had one all
the same since it was built at M1.11, which ended a wait at the first walk with any matching
node. Since
[ADR-0195](0195-accessibilitys-rectangles-units-found-from-the-window-node-none-without-its-extents.md),
a node may have no rectangle, and a reason. In M2.18d's runs, the first match is often not yet
placeable: a program has its tree before its window, and a window just opened or resized gives
its nodes' extents before its tree follows its new size (GTK 3, Chromium's web document). Under
the old rule, an agent that clicks would call again. A challenger found two ends too early in a
first rule that waited for a placed node: a window not yet arranged was taken for one hidden, and
extents a cut walk never received for a node without an area.

## Decision

The owner chose, on 2026-12-14, a call with `wait_ms` ends at the first walk where a match:

- **is placed**: it has a rectangle; or
- **can never be placed**, its reason lasting: an application's root; a node its toolkit gives no
  area, (-1, -1, -1, -1) from AccessKit included; a node whose extents its toolkit refused; a
  window minimised; a window on no output when no arrangement is pending.

Every other reason keeps it walking (100 ms after a commit, at least each second), each told
apart in `no_rect`: no window yet; a window not shown yet (arranged at the next refresh, or told
visible and not yet slid into view); extents not yet answered, its walk cut; units unknown while
a window settles. So do the reasons that may pass or last (a window node that fits its window in
two ways, several windows of the process none titled as its window node, a window node without
extents): a match held by one costs walks until the wait ends, at most 50 s. When the wait ends,
the call gives the last whole walk's nodes, each with its reason, `timed_out` true, rather than
the walk the wait's end cut. A call without `wait_ms` answers its one walk.

## Alternatives considered

- **The first match ends the wait**, ADR-0094's rule: one walk, but an agent that clicks gets
  nodes without rectangles just after `spawn` and must call again.
- **An argument, `placed: true`**: nothing changes for who does not ask, but nearly every call
  that clicks would pass it.
- **Ending the wait on the lasting-or-passing reasons too**: fewer walks, but a window still
  settling would end it.

## Consequences

- An agent's first call after `spawn`, with `wait_ms`, gets a node it can click, or a reason that
  will not pass.
- A wait on a node that keeps a passing reason walks the program's tree once a second until its
  end: nothing runs once it is answered.
- The tool's description states the rule; it is a change of the tool's contract.

## Validation and reconsideration

Unit tests of each reason and of the end of a wait during a walk (`mcp/accessibility/tests.rs`);
the stories that click GTK 3's, GTK 4's, Qt's, Chromium's and egui's nodes. Proposed again when an
agent's client needs a wait that ends on any match, or a reason is found to pass that is counted
lasting, or the reverse.
