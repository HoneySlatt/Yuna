- `accessibility` with `wait_ms` waits for a node that matches and has a rectangle, or whose
  `no_rect` no later walk changes (an application's root, a node without an area or whose extents
  its toolkit refused, its window minimised or hidden), rather than for any match; when its wait ends, it gives its last whole
  walk's nodes, with their reasons, `timed_out` true (ADR-0197).
