- `yuna mcp`'s `events` and the IPC socket's subscription tell the workspaces each output of the
  seat lists: `workspace_added` and `workspace_changed` (workspace_id, name, output, shown), when
  a workspace comes to an output or its name, its output or whether its output shows it changes,
  all as they are now, once a build; `workspace_removed` (workspace_id) when it is listed no more.
  A workspace added and removed between two builds is not told, nor a special workspace; `kinds`
  takes the three. Folded with the state, the events now give the whole of `workspaces` but the
  order of its lists (ADR-0182).
