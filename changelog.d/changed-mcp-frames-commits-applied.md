- In MCP's `frames`, a commit's `time_ns` is when Yuna applied it, once its buffer was drawn: later
  than when its program asked for it, if a GPU was not done. `rest` counts Yuna's wakes for it under
  a new source, `client_fence` (ADR-0211).
