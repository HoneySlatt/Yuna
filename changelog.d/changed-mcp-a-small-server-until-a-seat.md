- `yuna mcp` holds no compositor until its first `seat create`: a session that never uses Yuna costs
  a process of a few MiB. What stops a Yuna from starting, a GPU that is not there for example, is
  told by `seat create`, where `yuna mcp` ended before (ADR-0222, ADR-0227).
- `yuna mcp` holds 16 seats at once at most, and the ids of a seat's outputs, windows, programs and
  captures start a million after the seat's before (ADR-0222).
- `yuna mcp`'s `rest` without a `seat` is refused when several seats are live (ADR-0222).
- `yuna mcp` keeps 32 MiB of its programs' logs for each seat, where 128 programs kept 1.25 MiB each.
  Past it, the oldest programs that ended are forgotten, with their logs and their exit codes; when
  that is not enough, a new program's log keeps 64 KiB of its start and of its end (ADR-0227).
- `yuna mcp` reads its requests from a file too (`yuna mcp < requests`), which it refused
  (ADR-0227).
- `yuna mcp` bounds the captures in flight for all its seats together, as it did for one server
  (ADR-0222).
