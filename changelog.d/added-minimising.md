- A window can be minimised: by its client, through `xdg_toplevel.set_minimized`, or for an X11
  window `WM_CHANGE_STATE` with `IconicState` or `_NET_WM_STATE_HIDDEN`. It leaves the layout,
  is told it is suspended (an X11 window `IconicState` and hidden), and then gets nothing, not
  even frame callbacks, a game's included. Activation, `_NET_ACTIVE_WINDOW` and the command
  `FocusWindow` bring it back to its place. MCP's `windows` gives each window `minimised`
  (ADR-0168).
- A command that would move or reshape a minimised window (`SetFullscreen`, `SetFullWidth`,
  `SetFloating`) is refused with the new reason `Refusal::WindowMinimised`: focus the window
  first (ADR-0168).
