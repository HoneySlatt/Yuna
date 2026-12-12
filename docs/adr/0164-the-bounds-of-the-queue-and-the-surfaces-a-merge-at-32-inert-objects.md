# 0164. The bounds of the queue and the surfaces: a merge at 32, inert objects

- Status: Accepted; supersedes in part
  [0131](0131-bounds-on-what-a-client-or-an-agent-may-ask.md) (the rule, and what it left
  unbounded); superseded in part by
  [0166](0166-yuna-surfaces-interface-effects-in-the-callers-buffer-three-classes-of-constraints.md)
  (the merge at the bound)
- Date: 2026-12-12

## Context

[ADR-0082](0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md) item 1:
"The queue is bounded, its behaviour at the bound decided." ADR-0131's rule: "Over a bound, Yuna
refuses the one request, or leaves the one thing undrawn, and never ends the client". ADR-0131
left unbounded, by the owner's decision of 2026-11-18, "a window's subsurfaces, a client's
shared-memory pools and the descriptors they hold, its buffers' memory and its windows not yet
mapped", until Stage 2's core and its queue of pending commits bound them; the debt places their
model at M2.6.

No request can refuse a commit, a subsurface, a pool or a toplevel: the protocols' only answer is
an error, which ends the client. No compositor of the field bounds a surface's queue, its
subsurfaces, a client's pools or its buffers' memory
([survey](../survey.md#the-queue-of-commits-the-rivals-and-the-protocol)); Hyprland merges adjacent
unblocked states. Mesa's Wayland swapchain keeps 3 images with `fifo-v1`, 4 for mailbox, more if
the application asks; with `commit-timing-v1` it makes about two commits a present, so a usual
swapchain has 6 to 8 updates waiting at most.

## Decision

- **The rule, restated whole** (ADR-0131's). Over a bound, Yuna refuses the one request, leaves
  the one thing undrawn, makes the one object inert, or merges a surface's newest waiting updates;
  it never ends the client: losing a window or a menu is better than losing the application and
  its user's data ([ADR-0028](0028-bounds-on-what-one-client-may-ask.md)). Each bound is a named
  constant whose documentation says why its figure.
- **A surface holds at most 32 waiting content updates.** A 33rd merges into the newest one
  waiting: the merged update is the newer laid over the older's state. It takes the newer's fence,
  FIFO barrier set, commit-timing target, transaction tag and children's dependencies, and keeps
  the older's wait on a FIFO barrier alone; the older's place in a transaction is dropped as
  superseded. What the newer displaces is released as if the client had replaced it before
  committing: a buffer through its reference count, never while shown; a presentation feedback
  `discarded`; a syncobj release point signalled. Past 16 rectangles, merged damage is their
  bounding box; past 16 frame callbacks, the extra ones are answered at once. 32 covers a
  16-image swapchain with commit-timing; at 60 Hz it is more than half a second queued, which only
  a client gone wrong reaches.
- **Inert, past the other bounds.** An object past its bound exists for the client and is never
  drawn; Yuna keeps no resource for it, releases its buffers at once and answers its frame
  callbacks at the hidden windows' rate (ADR-0131), so that a client waiting on a free buffer never
  blocks. It stays inert for its life. A pool past its bound closes its descriptor at once, and its
  buffers are inert. Logged once per client.
- **What ADR-0131 left unbounded, restated whole: now bounded.**

  | Bound | Figure |
  |---|---|
  | Surfaces a client | 4,096 |
  | Subsurfaces a window | 1,024 |
  | Depth of a window's subsurfaces | 64 |
  | Shared-memory pools a client | 1,024 |
  | Windows not yet mapped a client | 1,000, ADR-0131's windows a client |
  | Buffers' memory a client | set at M2.16, with the memory a window it measures |

  The surfaces a client bound its queues: 4,096 × 32 updates. The figures are checked against real
  clients at M2.16, which wires them.

## Alternatives considered

- **A protocol error at the bound**: simple, and it ends the client, against the rule.
- **Stop reading the client at the bound**, as Yuna pauses an X11 manager's channel (ADR-0131): a
  client that signals its acquire point only after a round trip would wait for good.
- **No bound**, as the whole field: memory grows without end, against ADR-0082 and the ROADMAP's
  bar.
- **An inert object that comes back under its bound**, as X11 menus do: impossible for a pool whose
  descriptor is closed, and a state "waiting for room" in each kind of object, for a client already
  past its bounds.

## Consequences

- A client past the queue's bound loses intermediate frames, never its connection.
- M2.6 models the counters and their decisions in `yuna-surfaces`, tested; M2.16 wires them, and
  the debt's entry for ADR-0131's unbounded list is paid then.
- ADR-0131 stays in force for the rest.

## Validation and reconsideration

Property tests at M2.6: no surface over its bound, a merge under a flood of 100,000 commits, the
buffers and feedbacks displaced all returned. Proposed again if a real client reaches a bound at
M2.16.
