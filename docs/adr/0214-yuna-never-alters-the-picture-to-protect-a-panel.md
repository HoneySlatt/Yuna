# 0214. Yuna never alters the picture to protect a panel

- Status: Accepted; supersedes [0130](0130-oled-care-chosen-at-stage-5s-design.md)
- Date: 2026-12-25

## Context

The owner's main screen is an OLED, which still content marks over time.
[ADR-0130](0130-oled-care-chosen-at-stage-5s-design.md) planned to protect static elements at
Stage 5, by means to be chosen from a survey. The owner has since put the fidelity of colours first
([ADR-0213](0213-colours-joined-as-applications-author-them-computed-in-light-the-panel-once-at-the-end.md)).

The [survey](../survey.md#the-uses-of-a-desktop-read-on-2026-12-25) of 2026-12-25 found that less
brightness and less still content help, that moving the picture by a pixel helps little, that no
Linux compositor protects an OLED, and that the owner's monitor has protections of its own. What
helps is thus what changes the picture.

## Decision

The owner chose, on 2026-12-25: **while a screen is in use, Yuna never dims, shifts or recolours
what it shows to protect the panel**, and offers no option that does.

- **The protection is idle's**, already Yuna's
  ([ADR-0107](0107-what-yuna-does-itself-and-what-it-leaves-to-the-shell.md)): the outputs dimmed,
  then turned off.
- **The monitor's own care is left to the monitor.**
- **Nothing tracks what stays still**: no wear map.

## Alternatives considered

- **An option, off by default**: the same exact picture until it is turned on, but code to write, to
  test and to keep for a need nobody has shown.
- **Still regions dimmed at all times, a reference mode turning it off**: the best protection;
  colours wrong outside that mode, which must be remembered.

## Consequences

- Stage 5 loses OLED care. The panel's luminance is still read, for tone mapping.
- A bar or a chart shown all day wears the panel, as under any other compositor. A shell may hide or
  dim its own bar: that is the shell's choice, not Yuna's.

## Validation and reconsideration

Evidence: reviews and tests read, none made on the owner's monitor. Proposed again if that monitor
shows a mark, or if a measure shows a protection that does not change the picture.
