- MCP's `rest` counts a commit among a frame's causes only when it brought a buffer, never for a
  frame callback or damage alone, and a window's first buffer as its client's commit on the
  output that first shows it, no longer as a change of the layout (ADR-0155).
