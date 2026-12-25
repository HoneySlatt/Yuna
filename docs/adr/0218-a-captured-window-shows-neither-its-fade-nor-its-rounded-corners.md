# 0218. A captured window shows neither its fade nor its rounded corners

- Status: Accepted; supersedes in part
  [0199](0199-captures-and-the-lock-in-the-scene-marks-a-filter-a-copy-and-the-roots-own-space.md)
  (the root's own opacity)
- Date: 2026-12-25

## Context

A window alone is captured through a view rooted at its group. Under ADR-0199 the root's own size,
opacity and clip count there, and since
[ADR-0217](0217-a-group-faded-or-rounded-one-picture-an-image-only-where-its-layers-overlap.md) a
group has a corner radius too. Captured so, a window that fades would darken in a shared screen, and
a rounded one would have black corners, since nothing lies behind it. The owner decided on
2026-12-25.

## Decision

- **In a view of its own, a window is drawn at opacity 1 with square corners**, as its application
  drew it. What it holds keeps its own opacity and corners, and the root's size and clip still count.
- **Every other view is unchanged**: an output's capture shows what the output shows, fades and
  rounded corners included.
- **Done at M2.10**, with the captures. Until then the scene still counts the root's opacity and
  radius; nothing captures a window through it yet.

## Alternatives considered

- **The corners without the fade**: the window keeps its shape, but only a program that takes an
  alpha channel sees clear corners; the others see them black.
- **Both, as on the screen**: exact, but a shared window darkens while it fades.

## Consequences

- A captured window differs a little from the same window on the screen.
- A fade or a new radius of the window changes nothing in its capture, so it damages nothing there.
