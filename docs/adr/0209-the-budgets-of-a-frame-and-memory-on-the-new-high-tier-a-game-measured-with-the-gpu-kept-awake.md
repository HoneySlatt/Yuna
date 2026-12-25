# 0209. The budgets of a frame and memory on the new high tier, a game measured with the GPU kept awake

- Status: Accepted; supersedes [0077](0077-the-budgets-of-a-frame-memory-and-rest-set-from-the-rivals.md)
- Date: 2026-12-25

## Context

[ADR-0077](0077-the-budgets-of-a-frame-memory-and-rest-set-from-the-rivals.md) set the budgets of a
frame's cost and of memory from the peers measured on the former desktop. The high tier has since
moved to an RX 9070 XT ([ADR-0200](0200-the-high-tier-moves-to-a-ryzen-7-7800x3d-and-an-rx-9070-xt.md)),
where they had no valid figure.

Measured there on 2026-12-23, memory gave its figures, but a game's GPU time did not: one
compositor's runs differed by up to 2.6 times. The cause was found on 2026-12-25
([measurements](../measurements.md#a-game-again-the-gpu-kept-awake-2026-12-25)). The kernel counts a
job ([ADR-0030](0030-a-frames-gpu-time-from-the-kernel.md)) from the moment it is handed to the GPU's
queue. After a pause between two frames, that count grows by about 135 µs, more or less as each
compositor's pauses fall. Neither the GPU's level `high` nor `profile_peak` prevents it. A small load
beside, which leaves the GPU no such pause, does: three runs of a peer then stay within 3 µs.

## Decision

The method stays [ADR-0072](0072-budgets-set-against-the-peers-the-same-day.md)'s: at most the best
peer in features (niri, Hyprland, Umbriel, KWin), at equal work, the same day. Each figure is the
best peer's lowest run; each growth a window, the difference of the means at 1 and at 150 windows.

- **A game is measured with the GPU kept awake.** The bench starts `keep_awake`, an example of
  `yuna-render`, beside every compositor, the same for each: a small image drawn, then a pause of
  0.6 ms. If it ends before the measure does, the case fails.
- **Timed measures on the GPU run at the level `profile_peak`**, which the owner sets for the time of
  the measure, and each figure names its level. It holds the clock still, so figures compare; it is
  not what a player gets, whose card, at `auto`, goes higher in a heavy game.
- **A frame's cost**, in the game scenario (mpv fullscreen at 240 frames a second, its frames counted
  by mpv): at most **157 µs of CPU and 77 µs of GPU**, Umbriel's on both. Yuna, with GLES: 128 to
  132 µs and 74 to 76 µs: met, the GPU's by 1 µs.
- **The process's memory** (`Pss_Anon` + `Pss_File`), at rest with 15 still windows: at most
  **99.7 MiB**, Umbriel's; its growth a window from 1 to 150, at most **0.0021 MiB**, Hyprland's.
  Yuna: 84.2 to 84.4 MiB, met; 0.0119 MiB a window, missed, debt.
- **The GPU's memory** (the kernel's DRM `resident-vram` + `resident-gtt`), at rest with 15 windows:
  at most **132 MiB**, KWin's; its growth a window, at most **2.06 MiB**, Hyprland's. Yuna: 121 MiB
  and 0.21 MiB, met.
- **The clients' buffers a compositor holds** (`Pss_Shmem`) are recorded beside, not a budget: Yuna
  keeps each window's last one by choice
  ([ADR-0083](0083-a-windows-last-wl-shm-buffer-kept-until-its-next.md)).
- **At rest**: 0 frames, 0 own wake-ups a second, 0 % of a core.
- **Motion** has its own budget ([ADR-0127](0127-motions-budget-no-frame-lost-to-motion.md)).
- **Start** stays set at Stage 2; **input to present, power and the laptop's figures** wait for the
  tour at Stage 2's exit ([ADR-0075](0075-the-rivals-measured-headless-now-on-a-real-display-at-stage-2s-exit.md),
  [ADR-0076](0076-input-to-present-read-by-mode.md)).
- **The figures are checked** by the bench's equal-work series, run again at each stage's end; no
  test of `scripts/check.sh` holds them, since they need the GPU and the rivals.

The owner agreed to the load and to these figures on 2026-12-25, and to `profile_peak` the same day.

## Alternatives considered

- **`profile_peak` alone**, with no load: nothing to run beside. But Yuna's runs went from 275 to
  309 µs and Umbriel's from 377 to 427, against KWin's 114 to 116: the pauses still decided.
- **The level `high`**: with the load, it gives the same figures within a few µs, at 67 W where
  `profile_peak` draws about 150. But without a load, the clock falls to 1,100 MHz between short
  frames, so other measures need `profile_peak`: one level for all is simpler, and SlimeEngine's
  figures are taken there too.
- **The GPU's own timestamps**: the exact time, with no wait counted; but only a program's own code
  reads them, and the rivals give none.
- **The card's `gpu_busy_percent`**: the client's work is in it, and it reads 100 at `profile_peak`.
- **KWin's 119 µs as measured without the load**: it would have made Yuna miss by more than twice,
  for a difference the load shows to be the instrument's.

## Consequences

- The load takes about 6 % of the GPU, and the kernel's count still holds some 30 µs a frame more
  than the drawing itself: the figures compare compositors, they are not a frame's exact cost.
- A run with the load and a run without do not compare. Figures of `game` from before 2026-12-25
  rank no GPU time on the RX 9070 XT.
- The pause weighs on the processor's time too: KWin's fell from 416–461 to 198–201 µs a frame.
- The growth a window's budget is three times stricter than ADR-0077's 0.0063 MiB
  ([debt](../debt.md)).
- niri, a peer, is in no figure until Stage 2's exit; the budgets may tighten then.

## Validation and reconsideration

A frame's figures come from the series of 2026-12-24, 23:21 UTC: 27 cases, three runs each, at
`high`, the load a hand-patched `compose`. The bench's own load was then run at `profile_peak`, but
the level went back to `high` during the series: 14 good cases before, 12 after. All of them agree
with the first series: CPU within 4 µs for Yuna and the peers, GPU within 8 µs, the largest KWin's.
Three whole runs of each at `profile_peak` were not made, at the owner's choice. That the pause's
cost is the GPU waking is inferred, not observed. Memory's figures are of 2026-12-23, at `auto`.

To be measured again once Vulkan is Yuna's default (M2.9), and with the rivals at Stage 2a's exit.
Proposed again if niri or another peer changes which is best, or if a kernel counts a job from its
first instruction.
