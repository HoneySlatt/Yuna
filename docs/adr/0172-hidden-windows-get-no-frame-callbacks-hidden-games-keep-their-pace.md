# 0172. Hidden windows get no frame callbacks; hidden games keep their pace

- Status: Accepted; supersedes in part [0118](0118-frames-presentation-times-and-the-clock.md) (hidden windows' frame callbacks)
- Date: 2026-12-13

## Context

[ADR-0118](0118-frames-presentation-times-and-the-clock.md) gives a hidden window at most one
frame callback a second, and xdg-shell's `suspended` state. Hidden means on a workspace not shown,
or in a column scrolled out of view. The owner chose it on 2026-11-12 over no callback at all, as
Hyprland does, because games and Vulkan clients that block on their next frame would freeze. The
same ADR keeps a hidden game drawing, paced at a configured rate, 60 frames a second by default;
that pace comes at Stage 2c, with `content-type-v1` ([ROADMAP](../ROADMAP.md#2c--the-features)).
Today's code sends the one callback a second (`HIDDEN_FRAME_INTERVAL` in `crates/yuna/src/frames.rs`);
the game's pace is not built.

The [field watch of 2026-12-13](../survey.md#field-watch-of-2026-12-13) found:

- niri, which sent one callback a second as Yuna does, stopped on its main branch on 2026-11-27
  (`8cace164`): "unconditional 1 FPS callbacks aren't actually a good idea. Other compositors
  (Mutter, sway) don't send them, and clients developed their own workarounds", naming GLFW, SDL2
  and Xwayland. Firefox takes a second without a callback as the sign that its window is hidden;
  callbacks every second kept it from noticing, and niri's author expects the change to fix
  Firefox's video quality drops and sound stutters while hidden. niri keeps the old behaviour as
  a window rule, `offscreen-fps`, for games that stall when hidden, and lets it raise the rate.
- Chromium tells its pages they are hidden from xdg-shell's `suspended` state from version 6, and
  from a callback timeout below it (`e770f4225`, 2026-12-07). Yuna sends `suspended` already.
- [ADR-0168](0168-yuna-minimises-a-window-out-of-the-layout-silent-back-in-its-place.md) already
  sends a minimised window nothing.

## Decision

The owner chose, on 2026-12-13, among no callback but for games, today's one a second, and one a
second with a rule that turns it off per program:

- **A hidden window gets no frame callback** until it is shown again; it keeps xdg-shell's
  `suspended` state. Shown again, it gets its callbacks with the next frame that draws it.
- **A hidden game keeps its pace**, as ADR-0118 says: recognised by `content-type`, by a rule of
  the configuration, or by being fullscreen, it is paced while hidden at its configured rate.
- **A rule of the configuration can give any window a hidden pace**, up to its output's rate, for
  a program that stalls when hidden and is not recognised as a game.
- **The change lands with the hidden game's pace, at Stage 2c, never before it**, so that no
  hidden game freezes in between. Until then, today's one callback a second stays.
- The milestone that builds it decides, each with a test, what a window the layout refused and an
  X11 menu no output shows get: today both are treated as hidden windows.

## Alternatives considered

- **Today's one callback a second**: no client ever freezes; but Firefox cannot tell it is hidden,
  and Yuna wakes every second for each hidden window that waits.
- **One a second, with a rule that turns it off per program**: Firefox served by a rule, but a
  list of exceptions to keep, the opposite of what Mutter, sway and now niri do.
- **No callback, and no pace for hidden games**, as Hyprland: the games the owner chose to
  protect would freeze.

## Consequences

- At rest, a hidden window no longer wakes Yuna once a second; only a hidden game, or a window a
  rule paces, does.
- A program that is not a game and stalls while hidden resumes when shown, unless a rule paces it.
- `ARCHITECTURE.md` and the glossary describe today's one callback a second until the change
  lands; the ROADMAP's 2c names it.

## Validation and reconsideration

Checked, when it lands, by headless tests: a hidden window gets no callback for 10 s on the
manual clock and gets one with the frame that shows it again; a hidden game gets its pace; a
window a rule paces gets its rate. Evidence at the time: niri's commit message and Chromium's,
read on 2026-12-13; Firefox's behaviour as niri's author describes it, not reproduced in Yuna.
Proposed again if a program the owner uses freezes while hidden in a way no rule can fix.
