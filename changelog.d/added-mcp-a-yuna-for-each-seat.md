- `yuna mcp`'s seats each have a Yuna of their own: one that crashes, is killed or hangs fails its
  own calls, with the cause, and leaves the other seats running. Its handle stays dead: the agent
  creates another seat. `seat create` and `seat list` give the `pid` of a seat's Yuna, and `seat
  list` says `answering: false` for one that is stuck, which `seat close` ends all the same
  (ADR-0222).
- `yuna mcp`'s `clock` takes a `seat`: each seat has its own clock, and several seats may each step a
  manual one. Without it, the only live seat's is read (ADR-0222).
- `yuna mcp`'s tools that only read, `windows`, `events`, `frames`, `accessibility` and `rest`, say so
  with `readOnlyHint`, so that a client may send several at once (ADR-0222).
