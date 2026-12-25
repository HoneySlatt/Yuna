# 0227. The front as built: its bounds, its children and the programs' logs

- Status: Accepted; supersedes in part
  [0222](0222-yuna-mcp-a-small-front-that-starts-a-yuna-for-each-seat.md) (a call's line forwarded
  as it is)
- Date: 2026-12-25

## Context

[ADR-0222](0222-yuna-mcp-a-small-front-that-starts-a-yuna-for-each-seat.md) decides that `yuna mcp`
is a small front that starts a Yuna for each seat, and leaves to M2.12a the totals of its bounds and
how its parts are built. This ADR gives those that a newcomer would question. The figures' home is
the code: [`mcp/front/mod.rs`](../../crates/yuna/src/mcp/front/mod.rs) and
[`mcp/programs/log.rs`](../../crates/yuna/src/mcp/programs/log.rs).

What the bounds rest on: one server's programs' logs could take 160 MiB, 128 of 1.25 MiB. A runtime
folder is a file system in memory, a tenth of the machine's by default under systemd: 800 MiB on a
machine of 8 GiB, which 16 seats would have filled three times over, taking the user's session with it.

## Decision

- **The model is apart from the processes.** `front/model.rs` takes lines, ends and times, and gives
  lines and three actions: start, finish, kill. It holds no descriptor and reads no clock, so that a
  property test runs whole sessions of random clients and Yunas on it and checks one reply for each
  request, or none once cancelled.
- **A call goes through under a number of the front's**, never used twice, with its parameters, read
  and written again; the reply comes back as it is, the client's id in that number's place. A Yuna's
  late reply to a call that the front answered in its place, or that was cancelled, is then known
  for what it is and dropped, even when the client gave its id to another call since. A capture's 5
  MB is copied, not parsed.
- **The logs share 32 MiB a seat.** Up to there a program's log keeps its first 256 KiB and its last
  1 MiB, as before. Past it, the oldest programs that ended are forgotten, with their logs and their
  exit codes, when that makes room for a whole log, once the new program has started; else the new
  program's log keeps 64 KiB of each end. A forgotten program's log is emptied, and takes nothing
  more though a tree it left still writes. A seat's logs take 45 MiB at worst and 16 seats' 760 MiB.
- **A start that fails is told by `seat create`.** `yuna mcp` itself needs no more than
  `XDG_RUNTIME_DIR`, and reads its options before: one Yuna does not take still ends it, status 2, a
  usage error. What stops a Yuna (no GPU, a panic's message) comes on a pipe of its own, since
  standard error is the log, which no agent reads.
- **The time an answer may take**: 55 s for a call, `MAX_WAIT` and 5 s; 2 s for each Yuna's part of
  `seat list`, past which the seat is given with `answering: false`; for `seat close`, 5 s from the
  answer to `seat create`, past which the Yuna is killed, then 2 s for the kernel to end it. This
  time stands still while the client's unread replies keep the front from reading the Yunas.
- **A stop is bounded too**: 10 s for the Yunas to end by themselves, whatever calls they left
  unread, a kill and 2 s, then 1 s for the client to read its last replies and 5 s for the last
  sweep.
- **The child's options are hidden**: `--seat-server[=HANDLE]` and `--say-why-to=PATH` are missing
  from `--help` and are no contract. Without a handle, `--seat-server` is one whole server on the
  standard streams, with several seats: what the tests of one server and the parity script run.
- **The front looks at its children by their pidfd**, in one `poll` with their sockets, with no
  handler of SIGCHLD and no thread for each.

## Alternatives considered

- **The client's id kept in the line passed on**: no line written again, but MCP 2026-07-28 lets a
  client use an id again once it was answered, and a stuck Yuna that wakes would answer the wrong
  call.
- **A thread for each seat, blocking**: shorter code, but two threads a seat, and the answers written
  under a lock.
- **calloop, as in the compositor**: the same loop everywhere, but callbacks around a state the model
  already holds, for one list of descriptors.
- **The logs' bound shared by the front**: a seat alone would keep whole logs longer, but each Yuna
  would ask the front before each `spawn`.
- **A failed start that ends `yuna mcp`**, as before: an agent then sees a server that is gone, and not
  why.

## Consequences

- An option that only a compositor can refuse, such as a GPU that is not there, is told at the first
  `seat create`, not at `yuna mcp`'s start.
- A session that starts very many programs that write much keeps less of each new one's log.
- The front holds at most 112 MiB of replies being read, were 16 Yunas each stopped in the middle of
  their largest, and 32 MiB of calls they have not read; in use, the few it is passing.
- What one Yuna bounds for itself is multiplied by 16: 8.5 GB of outputs' buffers, were every seat
  to have sixteen 4K ones, 1,024 programs' trees. No bound is shared but the captures'; the module's
  documentation gives them all.
- A call's parameters may be longer written again than they came. One whose line would then pass the
  1 MiB that a Yuna reads is refused, and costs no seat.
- `yuna mcp`'s input may be a file, which its `poll` always finds ready, where a server alone, whose
  loop cannot watch one, refuses it.
- Today's server can still hold several seats in one compositor, which only its tests use, until
  M2.12c takes them out.

## Validation and reconsideration

`tests/mcp_front.rs` kills, stops and jams the Yunas; the property test holds the replies;
`the_programs_logs_keep_to_their_share` holds the logs. Looked at again if an agent misses the part of
a log that was dropped, or if a client gives up before 55 s.
