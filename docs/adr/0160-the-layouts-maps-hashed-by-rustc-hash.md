# 0160. The layout's maps hashed by rustc-hash

- Status: Accepted
- Date: 2026-12-12

## Context

The layout model keeps every window's record in a `HashMap` by `WindowId`, and builds another of
the sizes asked on an output when that output's configuration changes. At M1.13, callgrind gave
22.8 % of "float, then tile"'s instructions on a workspace of 100 windows to hashing `WindowId`s
with the standard library's SipHash ([measurements](../measurements.md)). That operation sits close to
[ADR-0111](0111-the-layout-models-shape-plain-ids-a-branch-per-seat-asked-and-committed-sizes.md)'s
25 µs, and missed it under load ([debt](../debt.md)). M2.5 asks for "a faster hasher, measured".

SipHash resists flooding by keys an attacker chooses. The layout's keys are Yuna's own ids,
numbers Yuna gives in order: no client chooses them.

The candidates, both under licences `deny.toml` allows:

- **rustc-hash** 2.1 (MIT or Apache-2.0), the Rust project's own, FxHash: an add and a multiply
  a word, a rotate at the end (read in its 2.1.4 source), the same result on every run, no
  dependency.
- **foldhash** (Zlib), hashbrown's default: faster than SipHash and of better quality than FxHash,
  but seeded per process by default, so that iteration orders differ from run to run.
- **A hasher of Yuna's own**, the same few lines as FxHash: no dependency, but code Yuna would
  keep, for no gain over the Rust project's.

The agent chose while the owner was away; the owner approved the new dependency on 2026-12-12.

## Decision

- **The layout's map of windows, and its map of the sizes asked on an output when its
  configuration changes, hash with rustc-hash's `FxHashMap`.** The cases measured below never
  build the second: their gain is the first's. Its other maps, built only by its checks, keep the
  standard library's.
- rustc-hash is listed in `crates/map.toml` from level 0: pure, no system call.
- **Measured**, with callgrind on the layout's `operations` example in release, the parity
  script's way, the windows' index of M2.5 in both builds, instructions an operation:

| Case | SipHash | FxHash | Change |
|---|---|---|---|
| `float-tile@100-scrolling` | 263,384 | 201,595 | −23.5 % |
| `open-close@100-scrolling` | 206,313 | 154,623 | −25.1 % |
| `arrange@1000-scrolling` | 1,271,438 | 985,903 | −22.5 % |
| `focus-left-right@1000-scrolling` | 1,748,055 | 1,318,097 | −24.6 % |

  Each case's digest is the same in both builds: they did the same work.

## Alternatives considered

- **foldhash**: as fast, but seeded per process; its fixed-seed variant gives up the quality
  that is its reason.
- **A hasher of Yuna's own**: the same code as rustc-hash's, kept by Yuna.
- **SipHash kept**: no dependency, a fifth of each operation spent hashing ids no client chooses.

## Consequences

- One small dependency, maintained by the Rust project, with no dependency of its own.
- A map keyed by what a client chooses never takes it: such a map keeps SipHash.

## Validation and reconsideration

The parity script's layout figures measure it at each push in CI. Proposed again if a layout map
is ever keyed by what a client chooses, or if rustc-hash stops being maintained.
