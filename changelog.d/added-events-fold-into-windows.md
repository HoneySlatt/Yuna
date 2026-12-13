- `yuna mcp`'s `events` tells `window_state_changed` (window, floating, fullscreen, minimised)
  when any of the three changes, all three as they are now, and `window_responsive` (window) when
  a window told `window_unresponsive` answers a ping again; `kinds` takes both. A window told
  opened is tiled, not fullscreen, not minimised and answering until told otherwise, in the same
  build when it opens so. Folded, the events give what `windows` gives of each window
  (ADR-0182).
- `yuna mcp`'s `window_placed` events and `windows` give a window's `workspace_id`, which its
  workspace keeps for its life, named or not, and `workspaces` gives each workspace's `id`
  (ADR-0182).
