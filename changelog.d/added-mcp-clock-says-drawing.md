- MCP's `clock` says `drawing`, true, while the GPU still draws a frame: with the Vulkan renderer, Yuna
  is at rest once `next_deadline_ns` is null and `drawing` absent (ADR-0226).
