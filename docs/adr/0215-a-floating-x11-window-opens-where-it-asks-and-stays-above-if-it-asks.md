# 0215. A floating X11 window opens where it asks, and stays above if it asks

- Status: Accepted; supersedes in part [0110](0110-the-layouts-and-their-behaviours.md) (where a
  floating X11 window opens)
- Date: 2026-12-25

## Context

Some programs reopen their windows where they were left, or keep them above the others: trading
programs with detached charts (TradingView, Java programs such as TWS, programs under Wine), music
plugins, 3D tools. They are X11 programs
([survey](../survey.md#the-uses-of-a-desktop-read-on-2026-12-25)).

Yuna places every managed X11 window itself and ignores the place it asks
(`crates/yuna/src/xwayland/windows.rs`); it does not read `_NET_WM_STATE_ABOVE`.
[ADR-0110](0110-the-layouts-and-their-behaviours.md) opens a floating window centred on its parent.
[ADR-0061](0061-yunas-uses.md) counted on `xdg-foreign` for the windows of Wine and of plugins, which
neither uses: they too are the X11 window manager's.

## Decision

The owner chose, on 2026-12-25: **Yuna honours these two requests for floating windows alone.**

- **Its place.** A floating X11 window that asks a place opens there, moved inside an output when it
  would fall outside. One that asks none opens as ADR-0110 says. A place its toolkit fills in without
  meaning it is not a request; real programs settle which hints count, at the milestone.
- **Above.** A floating window that asks to stay above is drawn over the other floating windows of
  its workspace. It does not follow to other workspaces, which is a pinned window's part, and hides
  like them while a fullscreen window has the focus.
- **A tiled window decides nothing**: its place is the layout's, and a request to stay above waits
  until it floats.
- **Rules per application** come first: they make a program's windows float, all or by title, and
  refuse either request.

## Alternatives considered

- **By rules alone**: no program decides anything, but each needs its rule, and the places it saved
  are lost.
- **Both requests ignored, as today**: nothing to build; programs with several windows are arranged
  by hand at each start.
- **Every window's place honoured**, tiled ones too: it would undo the layouts.

## Consequences

- Built at Stage 2c, with the rules per application, each case a test. Nothing runs at rest.
- Without a rule, a program's main window still opens in a column.
- A native Wayland window cannot ask either. Session restore (`xdg-session-management-v1`, 2c) puts
  back the windows of programs that speak it; the experimental `xx-zones` protocol is read at the
  field watches.

## Validation and reconsideration

Evidence: the code, and the programs' documents; no trading program was run in Yuna. Accepted when
one with three detached windows, closed and started again, finds them in place. Proposed again if
programs abuse either request.
