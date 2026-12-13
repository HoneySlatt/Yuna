# 0181. The IPC's contract in 0.x: examples checked both ways, a protocol revision

- Status: Accepted
- Date: 2026-12-13

## Context

[ADR-0079](0079-yunas-contracts-in-0-x-changes-announced-never-silent.md) lists Yuna's contracts
(the command line, the environment, MCP, the Nix package) and their rule in 0.x: a change may
come, and is announced by a changelog fragment; a file in the tests holds the contract's text;
consumers pin a revision of Yuna and Yuna's tests pin theirs; unknown arguments are refused. The
IPC socket of [ADR-0170](0170-a-command-interface-for-programs-an-ipc-socket-and-yuna-msg.md)
and [ADR-0180](0180-the-ipcs-wire-json-lines-its-shapes-written-once-in-yuna-shared-with-mcp.md)
is a fifth.

A file written from the code catches a reply that changed. It does not catch a request that older
clients still send but the new code no longer reads.

On the desktop, Yuna keeps running the build it started; a new build starts at the next login
([ADR-0082](0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md) item 13).
After a system update, the `yuna msg` on the path is then newer than the running Yuna. niri's
users meet it; `niri msg` compares the two versions after a request fails (read on 2026-12-13).

## Decision

The owner chose, on 2026-12-13:

- **The socket is a contract in 0.x, under ADR-0079's rule**: a change is announced by a
  `changed-`, `removed-` or `added-` fragment, which says what to do instead.
- **A contract file in the tests holds one example of every request, reply and event.** Its test
  checks both ways:
  - each request example is read by the current code: an example that stops parsing fails, so an
    older client is never broken by accident;
  - each reply and event the stories produce has the keys and the types of its example.
- **A protocol revision**, an integer, is raised in the same commit as any `changed-` or
  `removed-` fragment of the socket; `CONTRIBUTING.md`'s row for the socket says so.
- **A `version` request** answers Yuna's version and the protocol revision.
- **`yuna msg` compares the revisions** when a reply is `unknown_command` or cannot be read, and
  says which side is older.
- **The desktop's version skew is a question for Stage 2b**: keep one revision of compatibility on
  the desktop, or have `yuna msg` run the server's own binary when the revisions differ.

## Alternatives considered

- **Semantic versions now**, old forms kept a minor version before removal (ADR-0082's table for
  `yuna-ipc`): consumers never break, but an interface a few days old is frozen, two forms are
  kept, and Stage 2's core rewrites what lies under it.
- **No promise until Hollow** (niri's text output): no work, and a break is found when a consumer
  fails.
- **A file compared as text alone**, as `tools-list.json` is: catches a reply changed, not a
  request that older clients send and the new code refuses.

## Consequences

- A change of the socket costs an edit of the contract file, seen in the diff, and a fragment;
  a break also raises the revision.
- `CONTRIBUTING.md` lists the socket among the contracts, with the file and its test.
- Hollow's interface, at Stage 2c, may ask a stronger promise: a new decision then (ADR-0079).

## Validation and reconsideration

Checked by the contract file's test, by a story where `yuna msg` meets an older revision, and by
the consumers pinned both ways. Proposed again at Stage 2b for the desktop's skew, or when a
consumer outside the owner's projects depends on the socket.
