# 0207. Intel and NVIDIA supported by design, said unverified until they run

- Status: Accepted; supersedes in part [0200](0200-the-high-tier-moves-to-a-ryzen-7-7800x3d-and-an-rx-9070-xt.md) (the GPUs supported)
- Date: 2026-12-24

## Context

[ADR-0200](0200-the-high-tier-moves-to-a-ryzen-7-7800x3d-and-an-rx-9070-xt.md) put AMD and Intel
GPUs first and NVIDIA at a later stage of its own, because its driver's differences would slow every
stage. The owner may change to an NVIDIA GPU, at a date not set, and wants Yuna to work there on
that day, and on Intel's GPUs too, even though nobody can test either now: every GPU of the owner's
machines is AMD's, and CI has none. ADR-0200 named Intel beside AMD without saying that Yuna has
never run there.

Yuna's own renderer, its `linux-dmabuf` and its display backend are being written during Stage 2.
What NVIDIA's driver does differently ([survey](../survey.md#nvidias-driver)) costs little while
they are designed, and a rewrite afterwards.

## Decision

The owner chose, on 2026-12-24, that **Yuna works on Intel and NVIDIA as on AMD, from Stage 2 on**.

- **AMD, Intel and NVIDIA GPUs are supported**, where their driver speaks the Vulkan 1.3 that
  `yuna-render` asks. On Intel, the target is Mesa's driver. On NVIDIA, the target is NVIDIA's own
  driver, the one games are played with. NVK, Mesa's driver, goes through the same code and gets
  none of its own.
- **Yuna asks the driver what it can do, and never deduces it from the GPU's maker**: extensions,
  formats and modifiers, queues, planes, what the display accepts.
- **A path for one maker alone is an addition**: without it, Yuna works. AMD's priority override
  ([ADR-0135](0135-priority-against-a-game-amds-master-override-turned-on-at-2b-on-a-measure.md)) is
  one; Intel's, `CAP_SYS_NICE`, stays the owner's choice, machine by machine.
- **Explicit synchronisation comes before the desktop**: `linux-drm-syncobj-v1` is part of M2.15.
- **Nothing needs an overlay plane.** The primary and the cursor planes are used where the display
  accepts them, and composition is always there behind them.
- **It is said unverified until it has run.** No document says that Yuna works on Intel or on NVIDIA
  before a run on such a GPU, whose steps are in the [owner's runs](../owner-runs.md). Each
  milestone that touches the GPU or the display says, in its review, what it assumes of the driver.

## Alternatives considered

- **NVIDIA at a later stage of its own** (ADR-0200): faster now, but a change of GPU before that
  stage would leave the owner without Yuna, and the synchronisation and the display backend might
  have to be written again.
- **Waiting for a card before writing anything for it**: nothing unverified in the code, with the
  same result on the day the card changes.
- **NVK alone**: Mesa's code, close to what Yuna already runs on, but the owner's games would run on
  a driver behind NVIDIA's own.

## Consequences

- Defects will remain that only the hardware shows, likely fewer on Intel, whose driver shares
  Mesa's code. The first run on each is expected to find some, and time is kept for them then.
- M2.8c, M2.15 and Stage 2b's display backend carry these rules. No milestone is added.
- The budgets stay measured on the owner's machines
  ([ADR-0200](0200-the-high-tier-moves-to-a-ryzen-7-7800x3d-and-an-rx-9070-xt.md)). Intel and NVIDIA
  have no figure.

## Validation and reconsideration

Evidence: NVIDIA's documentation of its driver 620.73.04, read on 2026-12-24. Intel's driver was not
read for this decision. Not verified: anything on an Intel or an NVIDIA GPU. Proposed again when
Yuna first runs on one, or if a rule here costs the owner's AMD machines a budget.
