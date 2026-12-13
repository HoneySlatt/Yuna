# 0173. The window manager's capabilities: fullscreen and maximise, not yet minimise

- Status: Accepted
- Date: 2026-12-13

## Context

xdg-shell, from version 5, lets a compositor tell each toplevel what it can do for it:
`xdg_toplevel.wm_capabilities`, a list among `window_menu`, `maximize`, `fullscreen` and
`minimize`, sent before the first configure. A client hides the controls of what is not listed:
GTK 4 hides its buttons by it, and Chromium reads it since December 2026 ("[ozone/wayland] Support
xdg_toplevel.wm_capabilities", relanded on 2026-12-08). Yuna sent all four: Smithay's
`XdgShellState::new` lists them all, and Yuna gave it no list of its own. So clients were told of
a window menu Yuna does not have, and of minimising, which did nothing until M2.6b. The field
watch raised the list ([issue #17](https://github.com/HoneySlatt/Yuna/issues/17)), believing it
empty; the protocol traces showed it whole.

Yuna does fullscreen and maximise (full width, ADR-0026), and minimises from M2.6b
([ADR-0168](0168-yuna-minimises-a-window-out-of-the-layout-silent-back-in-its-place.md)). It has
no window menu. ADR-0168 brings a minimised window back by activation or `FocusWindow` alone:
nothing by the mouse, since Yuna has no task bar and the shell's list of minimised windows comes
with the IPC (M2.6c) and the shell.

## Decision

The owner chose on 2026-12-13:

- **Yuna lists `fullscreen` and `maximize`**, for every toplevel, as what it does today.
- **Not `minimize`, yet.** From M2.6b a client's minimise button would hide its window where the
  user cannot find it again. It is listed once the shell shows the minimised windows and brings one
  back by a click.
- **Not `window_menu`**: Yuna has none.

## Alternatives considered

- **List all of what Yuna does, `minimize` included**: true to the protocol, but a click on a
  client's minimise button would lose the window for a user without the IPC.
- **List all four, as before**: no change, but a window menu that does nothing, and a minimise
  button that loses the window.
- **List nothing**: clients would hide fullscreen and maximise controls that work.

## Consequences

- Clients that read the list show their fullscreen and maximise controls, and no longer their
  minimise button nor their window menu.
  `xdg_toplevel.set_minimized` still works for a client that sends it anyway, as SlimeEngine's
  test does: the list says what a client may offer its user, not what Yuna accepts.
- WLCS's `wm_capabilities_are_sent` fails as it did with all four listed, and stays expected to:
  its client binds `xdg_wm_base` at version 5 and is never sent the list, which Yuna, through
  Smithay, sends with a toplevel's first configure, after its first commit. Whether the test
  waits for that configure was not looked into ([debt](../debt.md)).
- The protocol traces' first configures list `[2, 3]` where they listed `[1, 2, 3, 4]`.

## Validation and reconsideration

A headless story reads the list a new toplevel is sent. Proposed again when the shell shows the
minimised windows.
