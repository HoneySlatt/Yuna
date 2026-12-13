- The command `Minimise` of `yuna-ipc` minimises a window, the focused one when none is named,
  as its client would ask: it leaves the layout and gets nothing, frame callbacks included, an
  X11 window told `IconicState` and hidden, until `FocusWindow` brings it back to its place
  (ADR-0183).
- The command `SetFloatingSize` asks a floating window's client for a size in logical pixels,
  once, in a configure sent even when the window has that size already: its corner kept, larger
  than its output allowed, up to 100,000 on a side, and kept within the minimum and maximum its
  client set. The window follows its client's commits after, as any floating window that
  chooses its own size; one that a rule's size or an earlier resize held is freed from it for
  good. It is refused for a tiled window, a minimised one, and a side of 0 or above the bound
  (ADR-0183).
- The command `MoveWindowToOutput` moves a window to the workspace an output of the caller's seat
  shows, the seat following it; a minimised window named comes back first, and a window on that
  output already stays (ADR-0183).
