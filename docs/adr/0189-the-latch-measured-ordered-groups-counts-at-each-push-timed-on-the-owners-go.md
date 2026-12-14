# 0189. The latch measured: ordered groups, counts at each push, timed on the owner's go

- Status: Accepted; superseded in part by
  [0194](0194-the-latchs-counts-the-whole-case-in-instructions-the-latch-alone-in-allocations.md)
  (what the latch's counts count)
- Date: 2026-12-14

## Context

[ADR-0133](0133-yunas-scene-retained-its-damage-found-at-each-latch.md) measures the latch at 15,
150 and 1,500 drawn windows and at 10,000 on one strip "with groups outside the view skipped",
and is proposed again if the latch at 1,500 drawn windows passes a tenth of a 240 Hz frame,
417 µs. [ADR-0082](0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md)
item 4 asks a cost in proportion to what changed.

The latch model of 2026-11-19 ([measurements](../measurements.md#the-scenes-latch-a-model)) walked
15 nodes in 140 ns and a strip of 10,000 with 14 drawn in 65,574 ns: skipping a group outside the
view still tests each of the strip's children, so the walk grows with the strip, 468 times the
small scene's.

The parity job counts instructions and allocations at each push, figures the machine's load does
not move ([ADR-0142](0142-parity-a-pinned-baseline-figures-in-classes-three-verdicts.md),
[ADR-0143](0143-allocations-a-frame-counted-by-dhat.md)). A timed run needs the owner's go
([ADR-0115](0115-priorities-uwui-first-the-owners-activity-measures-that-check-their-load.md)).

## Decision

The owner chose, on 2026-12-14:

- **Ordered groups.** A group whose children lie along one axis, a strip of columns, keeps them
  ordered by position. The latch finds the first visible child by binary search, so a strip
  costs the logarithm of its children plus what is drawn. A child that moves keeps the order; its
  tests cover a column moved, a window's offset animated and a child added in the middle.
- **An example, `latch`, in `yuna-scene`**: scenes of 15, 150 and 1,500 drawn windows, and of
  10,000 on one strip with about 15 drawn; each window a group holding a surface and a
  subsurface. Its cases:
  - nothing changed;
  - one surface committed;
  - the camera moved, every drawn node damaged;
  - a window opened and another closed, a slot reused;
  - the column of three resized in one batch;
  - 1,500 overlapping opaque windows;
  - a list returned.
- **Counted at each push.** Its instructions (callgrind) and allocations (DHAT) join the parity
  job's counted figures. Two checks: a warm latch allocates nothing; the strip of 10,000 costs
  within twice the scene of 15 drawn windows, in instructions.
- **Timed on the owner's go alone**: median and 99th percentile, interleaved as parity's timed
  runs are, with the load checked before and during; figures to `docs/measurements.md`, against
  ADR-0133's 417 µs at 1,500 drawn windows. The machine is named; the Steam Deck stands in while
  the desktop is out of use, and its figures say so.

## Alternatives considered

- **A linear walk, stated as such**: simpler; the strip's latch grows with its length, and
  ADR-0082's proportion is not met on long strips.
- **A spatial index over every node** (a grid or a tree of boxes): culls any shape, but costs
  upkeep at every move of every node, for scenes Yuna's layouts do not make; a strip is the one
  long list they make.
- **One timed run, no guard**: less work now; nothing stops a later regression.

## Consequences

- The parity baseline gains the latch's figures in the commit that adds the example.
- ADR-0133's reconsideration is judged on timed figures, taken only on the owner's go.

## Validation and reconsideration

Evidence: the latch model of 2026-11-19 (synthetic, one loaded run, an order of magnitude), the
challenge of M2.7's draft design. Checked by the two checks above at each push. Proposed again if
the counts show the ordered group's upkeep costing more than it saves in Yuna's layouts.
