# 0194. The latch's counts: the whole case in instructions, the latch alone in allocations

- Status: Accepted; supersedes in part
  [0189](0189-the-latch-measured-ordered-groups-counts-at-each-push-timed-on-the-owners-go.md)
  (what the latch's counts count)
- Date: 2026-12-14

## Context

[ADR-0189](0189-the-latch-measured-ordered-groups-counts-at-each-push-timed-on-the-owners-go.md)
counts `yuna-scene`'s `latch` example at each push, in the parity job's figures the load does not
move ([ADR-0142](0142-parity-a-pinned-baseline-figures-in-classes-three-verdicts.md),
[ADR-0143](0143-allocations-a-frame-counted-by-dhat.md)), with two checks: a warm latch allocates
nothing; the strip of 10,000 costs within twice the scene of 15 drawn windows, in instructions.
It is proposed again if the counts show the ordered group's upkeep costing more than it saves.

Wiring it at M2.7a met three questions it leaves open. Each case of the example applies a batch,
then latches, then returns the list; the scene's contract lets a batch allocate (a new node, a
group's children), so the first check cannot count the batch. Counted without the batch, the
strip's upkeep, done when a batch moves its children, reached no figure: the strip's
`open-close` cost 1.04 times the grid's in its latch, and 3.20 times counted whole. And the
parity rules had no figure judged against a fixed budget rather than the baseline, nor a way for
the baseline to gain the figures of a program its tree lacked.

## Decision

The owner chose, on 2026-12-14, that **the strip's check is judged on the whole case**; the rest
was settled at M2.7a within ADR-0142 and ADR-0189.

- **Instructions count the whole case** (`instructions a latch's case`): the batch written and
  applied, the latch and the list's return, a repeat at a time; only the digest each repeat
  prints is left out. A cost moved from the latch into the batch, or the strip's upkeep, shows in
  the figure and in the check.
- **Allocations count the latch and the return alone** (`allocations a latch`): the batch is left
  out of DHAT's count, by a function of the example's whose name the parity script knows, and so
  is the digest. A renamed or inlined function counts what it holds: the figure goes up, never
  down.
- **The checks are budgets, judged on the head alone**: allocations a latch, the most of any case,
  at most 0; the strip over the scene of 15 drawn windows, case by case, at most 2, `overlap`
  apart, since it draws 1,500 windows on the strip and 15 on the grid. A base that lacks the
  program does not void them.
- **A move of the baseline gains a new program's figures**: where the old baseline's tree built
  but lacks the counted program, a move that names those figures, or their kinds, adds them; a
  void figure of a program the old tree holds stays unnamed.
- **The thresholds**: instructions within 0.1 % or 100, the floor of the operations' figures;
  allocations within 0.5 a latch, as a frame's. The counts are the same in every measurement
  on the Steam Deck: five a side with the batch left out, three a side with the whole case.

## Alternatives considered

- **The latch alone in instructions, the batch in a figure of its own**: ADR-0189's text names the
  latch; but the check would then never see the upkeep ADR-0189 asks to watch, and a figure for
  the batch alone would be judged only against the baseline, with no bound.
- **The latch alone in instructions, nothing more**: the upkeep, and any cost moved into the
  batch, reach no figure.
- **The batch in the allocations too**: the first check would fail by the scene's own contract.
- **Thresholds at three times the spread, 0, with the floor of 100 alone**: every change of
  codegen in the 178-million-instruction case would move the baseline.

## Consequences

- The strip's upkeep is judged at each push. M2.7a brought it within the check: a group's
  children are kept in chunks of 128, so that a child inserted among 10,000 shifts no more; the
  strip costs 0.90 to 1.14 times the scene of 15, case by case.
- `CONTRIBUTING.md`'s parity section says how the latch is counted and how a move gains a new
  program's figures.
- Nothing injects a slowdown or an allocation into the latch: its checks' failures are tested on
  figures made up in the parity script's tests, not by a canary.

## Validation and reconsideration

Evidence: the counts of M2.7a ([measurements](../measurements.md)), the parity script's tests,
and the review of the wiring of 2026-12-14. Proposed again if a timed run, on the owner's go,
shows instructions misleading for the latch (memory-bound walks), or if CI's parity job nears its
40-minute limit.
