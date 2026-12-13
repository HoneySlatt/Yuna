- `yuna mcp` bounds in bytes what it holds for a client that does not read: a call answered later
  (`windows`, `events` and `rest` with a wait, `accessibility`, `capture`, `clipboard get`, a
  `spawn` waiting for its seat's accessibility bus) reserves its answer's worst size when it
  starts, 1 MiB for a wait, 5 MB for a capture, four times `max_bytes` for a clipboard read, and
  the calls waiting and the answers not yet read take 32 MiB at most: a call past it is refused
  at once, its reason saying what is reserved and by what. 31 waits of 1 MiB fit at once. A
  seat's closing is never refused (ADR-0179).
- `yuna mcp`'s captures are refused while one more than the machine's encoders are in flight,
  waiting for their frame or their encoder, or encoding, so that the frames waiting for an
  encoder are one at most (ADR-0179).
- `yuna mcp`'s `events` stops before the event that would take its reply past 1 MiB, and gives
  the last event given as `next`, from which reading on gives every event once (ADR-0179).
- `yuna mcp` logs its client's name and version once, from the first request that gives them,
  each cut to 128 bytes and escaped.
- `yuna mcp`'s `spawn` refusal of a NUL character or a bad variable name shows 64 characters of
  the argument at most, where it showed it whole (ADR-0179).
