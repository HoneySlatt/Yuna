- `yuna mcp`'s `windows` cuts a window's title, application id and workspace's name to 512 bytes,
  at a character's boundary, as `events` cuts them, where it gave them whole, and `workspaces`
  cuts its names the same way: a reader folding the events gets what `windows` gives. Its
  `app_id` filter finds, for an id of 512 bytes at most, the windows whose id so cut is it, so
  that the id it lists finds its window; a longer id is compared whole (ADR-0182).
