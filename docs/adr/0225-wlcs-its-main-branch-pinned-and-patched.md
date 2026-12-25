# 0225. WLCS: its main branch, pinned and patched

- Status: Superseded by
  [0229](0229-wlcs-its-main-branch-pinned-its-windows-patched-to-wait-for-their-first-configure.md);
  supersedes in part
  [0149](0149-wlcs-nixpkgs-1-8-1-a-shim-on-the-interface-every-tests-outcome-expected.md) (the
  version, and where it comes from)
- Date: 2026-12-25

## Context

ADR-0149 took WLCS 1.8.1 from nixpkgs and had a newer one put to the owner before the seats and
input are rewritten. Read on 2026-12-25
([survey](../survey.md#input-in-the-rivals-and-wlcs-read-on-2026-12-25)):

- 1.8.1 is still the latest release. `main` held 68 more tests on 2026-11-21, the keyboard and drags
  among them, with a hook through which the module gives a keyboard.
- Of the 293 tests Yuna fails, 259 fail because WLCS's surface builder attaches a buffer before the
  first configure, which xdg-shell forbids. `main` has the same fault. A function beside it,
  `create_xdg_shell_stable_surface`, waits as it should: the fix is about ten lines.
- About 100 of the 259 judge the pointer and 56 the popups; the others need touch, which Yuna lacks.

## Decision

The owner chose, on 2026-12-25:

- **WLCS's `main`, pinned to a commit, with a patch of Yuna's** that makes the builder wait for the
  first configure. The patch lives in this repository, its reason beside it.
- **The shell builds it** with the nixpkgs that `flake.lock` pins, as ADR-0149 requires of the glibc
  and libstdc++ it loads.
- **Yuna returns to a release** once one holds the fix.

The rest of ADR-0149 stands: the module, and every test's outcome expected.

## Alternatives considered

- **1.8.1 with the same patch**: a release, but no test of the keyboard; it is built too, since
  nixpkgs' cache holds no patched one.
- **No change**: nothing to maintain, but those tests stay blind while the pointer and the popups
  are rewritten.

## Consequences

- CI builds WLCS whenever its pin, its patch or `flake.lock` changes.
- `yuna-wlcs` gains the keyboard's hook, and the expected outcomes are recorded again, on Smithay's
  seat, before Yuna's replaces it.
- WLCS moves by its own pin, no longer with `flake.lock`.
- The patch is not sent to WLCS: that is the owner's to decide.

## Validation and reconsideration

Evidence: WLCS's sources at `1f68639` and Yuna's expected outcomes. Not tried: the patch, its build
and its time in CI. Checked at M2.12b by the 259 tests' new outcomes. Proposed again if a pin breaks
the module often, or if the patch no longer applies.
