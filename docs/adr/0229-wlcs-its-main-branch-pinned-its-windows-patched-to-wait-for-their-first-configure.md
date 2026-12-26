# 0229. WLCS: its main branch, pinned, its windows patched to wait for their first configure

- Status: Accepted; supersedes [0225](0225-wlcs-its-main-branch-pinned-and-patched.md);
  supersedes in part
  [0149](0149-wlcs-nixpkgs-1-8-1-a-shim-on-the-interface-every-tests-outcome-expected.md) (the
  version, and where it comes from)
- Date: 2026-12-25

## Context

ADR-0149 took WLCS 1.8.1 from nixpkgs. ADR-0225 moved to WLCS's `main`, for its tests of the keyboard
and of drags, with a patch of its surface builder, about ten lines, said to free 259 tests that fail
on WLCS's own fault. M2.12b built it, ran it, and found that count wrong
([survey](../survey.md#input-in-the-rivals-and-wlcs-read-on-2026-12-25),
[measurements](../measurements.md#m212b--the-net-2026-12-25)):

- **The fault.** xdg-shell forbids a buffer before the first configure is acknowledged. WLCS attaches
  one at once, and Yuna ends its client before the test judges anything.
- **It is in four places, not one.** With the surface builder patched alone
  (`src/surface_builder.cpp`), 180 of the tests no longer fail, but the 56 popup tests all still do:
  they build their parent window themselves (`tests/xdg_popup.cpp`). So do the tests that map a
  window again after an unmap (`tests/wl_surface_input_region.cpp`) and those that move or resize
  one by hand (`tests/xdg_toplevel_stable.cpp`).
- **The last two places hide little.** Patched as a trial, they turned one test of 13 to `pass`: Yuna
  opens a window mapped again as a new one, and has no interactive move or resize before Stage 2c.

## Decision

The owner chose, on 2026-12-25:

- **WLCS's `main`, pinned to a commit** (`1f68639` at first), with a patch of Yuna's.
- **The patch makes the surface builder and the popup tests' parent window wait** for the first
  configure. It leaves the two other places as they are.
- **The patch lives in this repository**, [`crates/yuna-wlcs/wlcs.patch`](../../crates/yuna-wlcs/wlcs.patch),
  its reason at its top. It changes WLCS and stays under WLCS's licence, GPL-3.0-only.
- **The shell builds it** with the nixpkgs that `flake.lock` pins, as ADR-0149 requires of the glibc
  and libstdc++ that WLCS and Yuna's module share.
- **Yuna returns to a release** once one holds the fix.

The rest of ADR-0149 stands: the module, and every test's outcome expected.

## Alternatives considered

- **The surface builder alone** (ADR-0225 as written): the popup tests stay blind while M2.13
  rewrites the popups.
- **All four places**: one more test, for more lines to carry through each move of the pin.
- **1.8.1 with the same patch**: a release, but no test of the keyboard; it is built too, since
  nixpkgs' cache holds no patched one.
- **No change**: nothing to maintain, but the tests of the pointer and the popups stay blind while
  both are rewritten.

## Consequences

- WLCS is built whenever its pin, its patch or `flake.lock` changes, on each machine, and at each run
  of CI, which keeps no cache of it: some two minutes. A shell of its own holds it, `.#wlcs`, so
  that one job of CI pays them, not each one. That job runs `scripts/check.sh`'s step `wlcs` too, in
  place of the job `check`.
- `yuna-wlcs` gives WLCS a keyboard: ten more `unsafe` in `crates/yuna-wlcs/src/hooks.rs`, four C
  functions and what they read of the pointers WLCS hands back, as the pointer's hooks beside them
  ([ADR-0151](0151-the-crate-map-checked-by-rustc-and-a-script-yuna-transitional.md) asks that they be
  named here). The expected outcomes are recorded again, on Smithay's seat,
  before Yuna's replaces it.
- WLCS moves by its own pin, no longer with `flake.lock`.
- The patch is not sent to WLCS: that is the owner's to decide.

## Validation and reconsideration

Checked by the outcomes recorded in [`expected.txt`](../../crates/yuna-wlcs/expected.txt): of the 293
tests that failed on 1.8.1, 128 pass, 99 are unsupported, needing touch, 65 fail for reasons
[the debt](../debt.md#wlcs) gives, and one is gone from WLCS. Proposed again if a pin breaks the
module often, if the patch no longer applies, or when Stage 2c brings the interactive move.
