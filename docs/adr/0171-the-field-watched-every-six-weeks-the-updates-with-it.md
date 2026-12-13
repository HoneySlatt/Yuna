# 0171. The field watched every six weeks, the updates with it

- Status: Accepted; supersedes in part [0125](0125-the-rust-toolchain-an-exact-stable-version-a-nightly-for-fuzzing.md) (when the toolchain is raised)
- Date: 2026-12-13

## Context

Yuna aims to stay current: the newest features of the field that fit it, taken as well as the
best rival takes them ([ROADMAP](../ROADMAP.md#3-quality-bar)). Its architecture is built to take
them: one crate owns each outside library, the layout, motion and colour do not depend on the
renderer, and the parity net lets a part be replaced
([ADR-0082](0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md),
[ADR-0142](0142-parity-a-pinned-baseline-figures-in-classes-three-verdicts.md)). But only a reader
can say what the field has released.

Until this decision, Yuna looked outside at three moments:

- a design session surveys the part of the field its decision needs;
- at a stage's end, the rivals are measured again
  ([ADR-0072](0072-budgets-set-against-the-peers-the-same-day.md)), and the toolchain
  ([ADR-0125](0125-the-rust-toolchain-an-exact-stable-version-a-nightly-for-fuzzing.md)), Smithay
  ([ADR-0112](0112-smithay-pinned-patched-in-a-public-fork-left-at-stage-2.md)), the crates and
  `flake.lock` are raised ([CONTRIBUTING](../../CONTRIBUTING.md#dependencies));
- every Monday, CI's `cargo deny` reads the RustSec advisories.

Stage 2 is long: 2a alone holds more than twenty milestones, then come 2b and 2c. Nothing made
anyone read, meanwhile, what the field releases: new protocols in wayland-protocols, the kernel's
DRM features, Mesa's and the Vulkan drivers', new Vulkan extensions, what the rivals and the
clients start to use. On 2026-12-13, the rivals' columns of [`protocols.md`](../protocols.md)
dated from 2026-11-14.

Once Smithay is gone (M2.19), no upstream project follows new protocols for Yuna: each one is
Yuna's own work, so it matters more to know of it early.

Rust ships a stable release every six weeks.

## Decision

The owner chose, on 2026-12-13, a watch every six weeks, among that, a watch at each of Stage 2's
gates and each stage's end, and today's rule alone.

- **A field watch every six weeks**, in the week after each stable Rust release, once the three
  days of [ADR-0103](0103-crates-updates-wait-three-days.md) have let through the crates published
  with it. It is a session of its own, between two milestones, never inside one. The *Current*
  section of [`PLAN.md`](../PLAN.md) names the day the next one is due. The first, on 2026-12-13,
  catches up on everything since Stage 2's opening design.
- **What it reads**, primary sources first (release notes, merged changes, specifications), each
  kept with its link and date:
  - Wayland: the releases of wayland and wayland-protocols, the protocols merged or proposed;
    wayland-rs, calloop, drm-rs, x11rb and Xwayland;
  - the kernel's releases: DRM and KMS (colour, planes, VRR, HDR, synchronisation, amdgpu, i915
    and xe), and input;
  - Mesa (RADV, radeonsi, ANV, llvmpipe, lavapipe), and Vulkan's new extensions that touch
    presentation, colour, synchronisation or memory;
  - Rust's release notes and the crates Yuna depends on; what upstream Smithay adds that Yuna
    will have to own;
  - the rivals of the ROADMAP's references and of the survey: niri, KWin, Hyprland, Mutter,
    wlroots and sway, gamescope;
  - the clients that [`protocols.md`](../protocols.md) names in *Who needs it*: the protocols
    they start to use;
  - hardware within [ADR-0006](0006-machines-and-gpus.md): AMD and Intel GPUs, displays and
    their standards (HDR, VRR, refresh rates).
- **What it writes.** The facts go to [`survey.md`](../survey.md), their home: a section per
  watch, dated, with what is new and each item's outcome. A fact that changes a topic of the
  survey also updates that topic. The rivals' columns of `protocols.md` are read again, with
  their date.
- **Each item's outcome** is one of these: nothing, and why; an idea in the PLAN's *Ideas*; an
  issue; a decision it touches, put to the owner with its options, then an ADR if the owner
  changes it; a security fix, taken at once (ADR-0103). The watch itself changes no code and no
  decision.
- **The updates come with it.** At each watch: the toolchain, the crates (`cargo update`, with
  ADR-0103's delay) and `flake.lock`. Each goes in a commit of its own, once `scripts/check.sh`
  passes. A raise that moves the parity figures moves the baseline by a commit that names them
  (ADR-0142). A raise whose checks fail and need more than a small fix waits, as an issue. The
  toolchain is also raised sooner when a milestone needs a newer feature or fix
  ([ADR-0125](0125-the-rust-toolchain-an-exact-stable-version-a-nightly-for-fuzzing.md)).
- **Smithay and the rivals keep their own times.** Smithay is raised at a stage's end until it is
  gone (ADR-0112): its fork's patches make a raise a task of its own. The rivals are measured
  again at a stage's end (ADR-0072); a watch that finds a rival's release claiming a change on
  one of the bar's budgets proposes an earlier measure to the owner.

## Alternatives considered

- **A watch at each of Stage 2's gates and each stage's end**: fewer sessions, but 2a alone runs
  for many weeks without a look outside.
- **Today's rule, at a stage's end alone**: the cheapest; Stage 2 would run for months without one.
- **A watch at each milestone's close**: always current, but milestones close almost daily; most
  watches would find nothing, and each would cost a session's reading.
- **A bot that opens updates (Renovate, Dependabot)**: it covers the crates alone, which the
  watch's `cargo update` covers, and none of what matters most here: protocols, the kernel,
  drivers and the rivals.

## Consequences

- One session every six weeks without code, beside the milestones.
- The toolchain, the crates and `flake.lock` no longer wait for a stage's end. A raise between two
  milestones moves the parity baseline on purpose when it moves figures.
- `survey.md` grows a section per watch; a newcomer can tell from it when the field was last
  read, and the PLAN when it will be read next.
- ADR-0125's rule on when the toolchain is raised is replaced by this one; the rest of ADR-0125
  stands.

## Validation and reconsideration

Judged on its outcomes: what each watch found, and what followed from it, in its section of the
survey. Proposed again to the owner if two watches in a row find nothing that touches an idea, an
issue or a decision (too often), or if a feature that fits Yuna is found late by other means (too
rarely).
