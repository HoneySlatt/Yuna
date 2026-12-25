# 0216. A window never captured is hidden from what asks Yuna

- Status: Accepted; supersedes in part [0061](0061-yunas-uses.md) (point 2, a window never captured)
- Date: 2026-12-25

## Context

[ADR-0061](0061-yunas-uses.md) point 2 promises that a window marked *never captured* is a flat area
in "every capture, by any tool". Some recorders do not ask the compositor: gpu-screen-recorder and
Sunshine can read the display's buffer through the kernel, with a privilege the user gave them
([survey](../survey.md#the-uses-of-a-desktop-read-on-2026-12-25)). No compositor can hide a window
from them: what they read is what the screen shows.

## Decision

- **A window marked never captured is a flat area in every capture Yuna serves**: its own captures
  and recordings, its capture protocols, the portals, a window's own stream included. It comes at
  Stage 2c, as ADR-0061 set.
- **A program that reads the display through the kernel sees it**, and the setting's documentation
  says so.

The rest of ADR-0061's point 2 stands.

## Alternatives considered

- **The promise kept as written**: false, and about privacy.
- **A second, clean picture shown while such a program runs**: Yuna has no sure way to know that one
  does.

## Consequences

- A stream that must hide a window goes through a portal, as OBS's does, not through the kernel.

## Validation and reconsideration

Evidence: the recorders' documents, read, not run. Proposed again if the kernel lets a compositor
know of such readers or refuse them.
