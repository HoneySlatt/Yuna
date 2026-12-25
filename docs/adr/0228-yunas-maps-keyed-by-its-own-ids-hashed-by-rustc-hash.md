# 0228. Yuna's maps keyed by its own ids hashed by rustc-hash

- Status: Accepted; extends [0160](0160-the-layouts-maps-hashed-by-rustc-hash.md) to `yuna` and
  `yuna-motion`
- Date: 2026-12-25

## Context

After M2.8e and M2.12a, Yuna's own instructions a frame reached the parity script's limit, 0.6 %
over the baseline: two scenarios failed in CI at 0.62 %
([ADR-0142](0142-parity-a-pinned-baseline-figures-in-classes-three-verdicts.md)). callgrind gave the
largest single cost of a frame of Yuna's code to SipHash, 6,300 instructions in `scaled`. Each frame
hashed twelve times an id that Yuna gives itself, a window's, an output's, a workspace's or a seat's,
at about 145 instructions each.

SipHash resists keys that an attacker chooses. No client chooses these ids: Yuna gives them in
order. ADR-0160 took rustc-hash for the layout's maps for that reason, and `yuna-scene`,
`yuna-surfaces` and `yuna-render` followed; `yuna` and `yuna-motion` still used the standard
library's.

## Decision

- **In `yuna-motion`, and in the files of `yuna` that a frame goes through, a map or a set keyed by
  `WindowId`, `OutputId`, `SeatId`, `WorkspaceId` or `ColumnId` hashes with rustc-hash**: the
  windows, the frames, the events, the scene's trees and the seats' log.
- **A map keyed by what a client chooses, or by an id that names a client's object, keeps SipHash**:
  Smithay's and wayland-backend's `ObjectId`, X11's windows, texts. ADR-0160's rule stands.
- The maps of `yuna`'s other files change when a measure asks for it.
- **Measured** by the parity script, Yuna's own instructions a frame against the baseline, before
  and after, on the desktop; its other figures hold:

  | Scenario | Before | After |
  |---|---:|---:|
  | `idle` | +0.27 % | −0.19 % |
  | `partial` | +0.53 % | −1.33 % |
  | `scaled` | +0.55 % | −1.31 % |
  | `full` | +0.51 % | −0.87 % |
  | `many` | +0.49 % | −1.24 % |

## Alternatives considered

- **Raising the limit, or moving the baseline**: hides a cost instead of paying it.
- **Saving only what M2.12a added**: done too, and not enough. It left 60 to 90 instructions of
  margin, less than the difference between two machines.
- **Every map of `yuna` at once**: more lines changed for code that no frame runs.

## Consequences

- `yuna` and `yuna-motion` depend on rustc-hash, which the owner approved for the workspace on
  2026-12-12; no new crate enters it.
- These maps iterate in the same order on every run, where SipHash's order changed. No code may
  rely on it.

## Validation and reconsideration

The parity script measures it at each push. ADR-0160's conditions for a new proposal hold here too.
