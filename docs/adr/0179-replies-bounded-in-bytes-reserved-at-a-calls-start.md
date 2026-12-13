# 0179. Replies bounded in bytes, reserved at a call's start

- Status: Accepted
- Date: 2026-12-13

## Context

`yuna mcp` bounded the replies waiting for its client in number, not in bytes
([debt](../debt.md#the-mcp-server)):

- **The output queue** stops reading requests once 16 MiB of replies wait (`MAX_QUEUED_OUTPUT`),
  and passes that by one reply at most.
- **The answers of calls that waited** are held, while the queue is full, as their tools'
  results, bounded by the number of calls alone: 64 waiting calls, a capture a seat, the seats
  that close. 64 clipboard reads and 16 captures held about 280 MB at worst.
- **One reply** had no bound of its own. `spawn log` reached about 13 MiB (7 MiB once
  [ADR-0178](0178-a-tools-result-given-once-in-content.md) gave a result once); `spawn list`,
  which echoes each program's command, up to 110 MB; a seat's closing 8 bytes a pid; `windows`
  without a page 19 MB.

The clients bound what they read ([survey](../survey.md#the-clients-on-the-wire)): Codex closes its
connection on a line over 8 MiB, OpenCode over 16 MiB; no client gives its model more than
about 100 KB of a result's text.

## Decision

The owner chose, on 2026-12-13, with the details a challenge of the design added the same day:

- **A reply is 7 MiB at most** (`MAX_REPLY`), under Codex's 8 MiB. Each tool bounds its own
  reply by construction; a reply that would still pass it is replaced by a failure that says so,
  a backstop that Yuna's own tools never reach.
- **A reply that lists records is cut by bytes**: its text block costs 1 MiB at most in the line
  (`MAX_TEXT_REPLY`), cut at a record's edge, never failed:
  - `windows` gives `next`, the last window given, so that the agent reads on with `after`;
  - `accessibility` gives its applications first, then its nodes, sets `more` when it cuts, and
    counts the applications left out in `left_out_apps`;
  - `rest` stops its lists of programs, clients and X11 clients in that order, counting those
    left out;
  - `spawn log` stops at a character's edge, `to` saying where; a read of the newest bytes, with
    no `from`, starts later instead, so that it still ends at the newest byte; `max_bytes` still
    bounds the raw bytes read.
- **What no argument makes smaller is capped**: a program's echoed command at 4 KiB, with its
  whole length as `command_bytes`; a seat's closing's pid lists at 4,096 each, with their counts.
- **A call that may wait reserves its reply's worst size at its start**, the request's id
  included: a capture its image's bound, a `clipboard get` four times `max_bytes` with its list of
  types, a wait for windows, events, rest or accessibility 1 MiB, a `spawn` waiting for its
  seat's bus a program's description at its widest, a closing its capped reply. The reservations of the calls
  waiting and the answers held, kept as the bytes of their lines, take **32 MiB** at most; a call
  whose reservation would pass it is refused at once, with the reason.
  - Each waiting call holds its reservation in its own record; the sum is taken over the records
    when a call starts, so that a call ended by any path gives its reservation back.
  - An answer is serialized once, when it is ready, and checked against its reservation.
- **A seat's closing is never refused**: once its seat is gone, a refusal would leave its
  programs without their last SIGKILL. Its capped reply, about 64 KiB, counts in the sum but is
  not limited by it. A closed seat frees its slot at once, so closings are bounded by the
  program trees they wait for, 64 at most (`MAX_RUNNING`), about 4 MiB, and those that wait only
  for a daemon by their 3 s.
- **The captures copied or encoding are bounded on their own**, by the encoders Yuna runs at
  once and one more, so that frames waiting for an encoder no longer grow with the outputs.

The worst Yuna holds for its client is then about 16 + 7 + 32 + 4 MiB, 59 MiB, against 280 MB.

## Alternatives considered

- **Reading no request while a reservation does not fit**: no refusal, but a cancellation sent
  behind it waits too, and a wait of 50 s blocks every call after it.
- **Replacing an answer that passes the budget by a failure**: no reservation and no refusal, but
  a result already made, a capture or a clipboard read, is lost to a client that read late.
- **A fixed number of calls of each kind**: simple, but eight small reads would be refused as
  eight of 1 MiB.
- **Round reservations** (7 MiB a capture, 1 MiB a wait failed past it): a capture reserved 2.2
  MiB it never uses, and a `windows` call would fail or succeed by its timing alone.

## Consequences

- A reply never closes Codex's connection, and the memory held for a client that does not read
  is bounded in bytes.
- A client that reads may be refused a call while 32 MiB are reserved: about six captures, or 31
  waits, at once. Agents run a few.
- `windows` without a page may now give `next`; `spawn`'s program carries `command_bytes`; a
  closing carries its counts: changes users see, in the changelog.
- `events` is cut by bytes as `windows` is, its `next` the last event given.
- A capture is refused while the encoders and one more capture are busy, with its own reason.
