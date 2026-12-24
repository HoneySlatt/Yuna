# 0200. The high tier moves to a Ryzen 7 7800X3D and an RX 9070 XT

- Status: Accepted; supersedes [0006](0006-machines-and-gpus.md); superseded in part by
  [0207](0207-intel-and-nvidia-supported-by-design-said-unverified-until-they-run.md) (the GPUs supported)
- Date: 2026-12-18

## Context

[ADR-0006](0006-machines-and-gpus.md) named the owner's machines and made the desktop the high
tier: a Ryzen 7 5800X and an RX 6900 XT (RDNA2, GFX10.3). On 2026-12-18 the owner replaced that
desktop. The drives, NixOS and its configuration moved to the new machine unchanged, apart from its
interfaces' names. The other machines did not change.

The new desktop, read from the machine on 2026-12-18:

- **Processor**: AMD Ryzen 7 7800X3D, 8 cores and 16 threads, up to 5.05 GHz. Its integrated
  Radeon 610M (Raphael) is enabled; no monitor is plugged into it.
- **GPU**: AMD Radeon RX 9070 XT (Navi 48, RDNA4, GFX12), 16 GiB, on amdgpu and RADV, Mesa 26.3.2,
  Linux 7.3.8. It is `/dev/dri/renderD128`; the integrated GPU is `renderD129`.
- **Memory**: 32 GB.
- **Monitors**, both on the RX 9070 XT: the ASUS PG32UCDM (QD-OLED, 3840 × 2160, 240 Hz,
  scale 1.5) and an MSI G244F E2 (1920 × 1080, 180 Hz).

Every timed figure in [`measurements.md`](../measurements.md) dated before 2026-12-18 that names
the high tier or the desktop was measured on the former desktop. That includes the rivals'
figures [ADR-0077](0077-the-budgets-of-a-frame-memory-and-rest-set-from-the-rivals.md) set the
budgets from. [ADR-0072](0072-budgets-set-against-the-peers-the-same-day.md) compares Yuna with a
rival only on the same scenario and machine tier, measured the same day, and it rejected absolute
figures because they go out of date with each kernel, Mesa or machine.

## Decision

- **Linux only.**
- **The high tier** is the new desktop: Ryzen 7 7800X3D, RX 9070 XT, the PG32UCDM at
  3840 × 2160 and 240 Hz, scale 1.5, so 4.17 ms a frame.
- **The lowest tier** is the HP laptop: AMD Athlon Silver 3050U, two cores, Radeon Vega graphics,
  4 GiB of single-channel memory, on niri. Every feature works there, with lighter effects, and it
  is never less fluid at its own refresh rate.
- **The Steam Deck's desktop mode** is supported; its game mode keeps gamescope.
- **AMD and Intel GPUs first**, on Mesa. **NVIDIA** comes at a later stage of its own.
- **Figures from before the change** stay as they were measured. Each one names its machine. A
  new run is compared with them only for a count that does not depend on the machine, such as
  instructions, allocations or wakes, never for a time.

## Alternatives considered

- **Keeping the former desktop's figures as the high tier's**: nothing would need measuring
  again. But a run on a faster processor and GPU would meet them without proving anything, which
  is exactly what ADR-0072 rejected absolute figures for.
- **Keeping the 6900 XT's numbers as a second, older tier**: no machine of the owner runs it
  any more, so nothing could ever be measured against it again.
- **AMD only**, **NVIDIA from the start** and **replacing gamescope on the Deck**: rejected in
  ADR-0006 for the same reasons. AMD only is simpler, but Intel shares Mesa's drivers and costs
  little more. NVIDIA's driver differences would slow every stage. Steam depends closely on
  gamescope.

## Consequences

- **The rivals' figures**: ADR-0077's figures for a frame's cost and for memory, measured on
  2026-11-16, belong to the former desktop. On the high tier, those budgets have no valid figure
  until the rivals are measured again on the new desktop, a timed run on the owner's go
  ([ADR-0115](0115-priorities-uwui-first-the-owners-activity-measures-that-check-their-load.md)).
  Until then, a run reports its figures without judging them met or missed.
- **The timed runs** still waiting for the owner's go run on the new desktop. None of them is
  judged against a time measured on the former one.
- **Priority against a game**: the RX 6900 XT had a second graphics ring, which a high-priority
  context takes. The RX 9070 XT (GFX12) has only one, so there high priority only orders the
  kernel's software queue ([survey](../survey.md#blending-and-a-compositors-priority)). The
  desktop now behaves like the laptop in this respect. The Steam Deck (GFX10.3) is the only machine
  left with a high-priority pipe. [ADR-0135](0135-priority-against-a-game-amds-master-override-turned-on-at-2b-on-a-measure.md)'s
  mechanism and its measure at Stage 2b stand; that measure now reads a desktop without a
  second ring.
- **Two GPUs**: the integrated GPU shows up as a second Vulkan and EGL device. Yuna draws on one
  device ([ADR-0106](0106-vulkan-alone-and-uwui-hosted-for-what-yuna-draws.md)); a run drawn on
  the integrated GPU is not the high tier's, and the log names the render node a run drew on.
- **The laptop's display, storage and Vulkan driver** are still to be read; its measures wait for
  them.
- **CI** tests the headless mode on a CPU renderer (Mesa's llvmpipe or lavapipe).

## Validation and reconsideration

The hardware was read from the machine itself on 2026-12-18: `lscpu`, `lspci`, `vulkaninfo`,
the monitors' EDID, and `/dev/dri/by-path`. `scripts/check.sh` passed there. Nothing was timed on
it at that date. A new ADR is
proposed when the owner changes a machine again, or when a tier has to be split.
