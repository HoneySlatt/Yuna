# 0158. The `frames` tool's contract: numbers per output, a page bounded in records, no wait

- Status: Accepted
- Date: 2026-12-12

## Context

[ADR-0155](0155-a-frames-identity-an-opaque-id-numbered-rings-and-a-frames-tool.md) gives each
frame a `FrameId` and each seat three rings: inputs, commits, frames. A `frames` tool reads an
output's frames "after a cursor, with `missed`, as `events` does". It leaves open:

- **What the cursor counts.** A seat's ring of frames holds every output of the seat. A `FrameId`
  is opaque, and a refresh disarmed before it runs, by a change of rate, leaves its id unused.
- **How big a reply gets.** A frame covers the inputs and commits since its output's frame
  before. An 8,000 Hz pointer gives some 33 inputs a frame at 240 Hz; an output idle for a minute
  covers everything its seat recorded meanwhile. Claude Code takes 25,000 tokens of tool output
  by default.
- **Whether it waits**, as `events` does.
- **How an agent finds its own input** among the seat's: an MCP call's JSON-RPC id is chosen by
  the client, of any type, and the agent never sees it.
- **Where `FrameId` lives.** `yuna-types` takes a type when more than one crate needs it
  ([ADR-0157](0157-yuna-types-takes-the-logical-geometry-and-a-windows-shell.md)).

The owner was away and let the agent decide, on 2026-12-12.

## Decision

- **A frame is numbered among its output's frames**, from 1, and that number is the cursor
  (`seq`). The output counts its frames, so `missed` is exact: the frames after the cursor older
  than the oldest of the output's still in the ring, or all of them when none is. The `FrameId`
  stays the frame's identity, never a cursor.
- **Inputs and commits are numbered per seat**, and a frame records the range it covers. A reply
  gives its frames, then the inputs and commits those frames cover, once each.
- **A reply holds at most 32 frames, and 256 inputs and 256 commits**
  (`MAX_FRAMES_PER_REPLY`, `MAX_RECORDS_PER_REPLY`), some 24,000 tokens at the worst. A frame whose
  records would pass the limit ends the page before it; a first frame past it alone comes with its
  latest records, and the earlier ones are counted in `left_out_inputs` and `left_out_commits`.
  What the rings dropped is counted in `missed_inputs` and `missed_commits`.
- **It never waits.** A frame comes at a refresh: on the manual clock only once `clock advance`
  passes it, on the real clock within a period. An agent reads again after its next action.
- **`pointer` and `keyboard` number each call** they answer, and give the number as `call`; each
  input the call sends records it, and `frames` gives it back.
- **`FrameId` lives in `yuna`**, beside the record, until a second crate needs it: the KMS
  crate's commit at Stage 2b, or `yuna-ipc` when Hollow reads frames.

## Alternatives considered

- **The `FrameId` as the cursor**: one number less, but ids skip where a refresh was disarmed, so
  `missed` would count frames that never ran.
- **A ring of frames per output**: the cursor is then the ring's own number, but memory grows with
  the outputs rather than the seats, against ADR-0155's one set per seat.
- **Each frame's inputs and commits inside it**: easier to read, but an input or commit covered by
  frames of two outputs is told twice, and each frame needs its own cap.
- **A wait, as `events`**: an agent on the real clock would get its frame in one call, but it adds
  a kind of waiting call and its bound, for a frame that comes within a period anyway.
- **The JSON-RPC id as the call**: no new number, but it is the client's, of any type, and the
  agent never sees it.

## Consequences

- Agents correlate an action and its frame by `call`, and read presentation times without a
  capture.
- A reply's size is bounded whatever the input rate: some 120 tokens a frame, some 40 a record.
- A frame record costs a constant amount to write; MCP's read walks the seat's ring of frames,
  1,024 records at most, once a call.

## Validation and reconsideration

Checked by the record's unit tests (pages, missed, left out, another output's frames), a VRR
story where a refresh is aimed again under one id, and an MCP story where a pointer call and a
buffer are read back from `frames`. Proposed again if agents need to wait for a frame, or if
Hollow's interface reads frames another way.
