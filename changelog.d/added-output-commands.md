- The commands `AddOutput`, `RemoveOutput` and `ConfigureOutput` of `yuna-ipc` add a virtual
  output to the caller's seat, remove one of its outputs, or give one another size, rate, scale,
  VRR range or HDR, whole or not at all. Each value a command leaves out is the default output's
  for an output added, `yuna mcp --output`'s, and the output's own for one configured. `AddOutput`
  answers `Done::OutputAdded` with the new output's id. MCP's `outputs` gives these commands, its
  answers and its failures unchanged (ADR-0183).
- On an agent's seat, every caller's commands meet bounds MCP alone checked: an output's side of
  8,192 pixels, the pixels of 16 outputs at 3840 × 2160 for all of Yuna's outputs together, and
  256 bytes for the name of every workspace a command names, `Command::workspace`. Past the
  pixels' bound, which the owner's outputs may pass alone, an agent's output configured is still
  given another rate or a smaller size (ADR-0183).
- `Compositor::windows_page` describes a page of a seat's windows: those after a window's id, in
  id order, filtered by application id and process when asked, and whether more follow. It reads
  the layout once and describes the page's windows alone, never every window, and MCP's `windows`
  pages through it, its waiting calls in one walk a round for all of them, its replies unchanged
  (ADR-0183).
