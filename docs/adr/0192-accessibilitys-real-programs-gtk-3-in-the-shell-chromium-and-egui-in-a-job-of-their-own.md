# 0192. Accessibility's real programs: GTK 3 in the shell, Chromium and egui in a job of their own

- Status: Accepted
- Date: 2026-12-14

## Context

M2.18c and M2.18d are done when egui's, Chromium's and GTK 3's nodes are read and clicked right
([ADR-0190](0190-accessibility-a-session-bus-beside-each-seats-chromium-woken-nothing-awake-at-rest.md),
[ADR-0191](0191-accessibilitys-rectangles-units-found-from-the-window-node-right-or-null.md)).
The applications' tests run programs from the default shell's store paths
(`YUNA_APPLICATIONS_PATH`), which CI fetches at every run. Their cost beyond today's shell, read
from the binary cache on 2026-12-14 (nixpkgs 27.05.20261209):

| Program | Download | Unpacked |
|---|---|---|
| `gtk3-demo` (`gtk3.dev`) | 6 MiB | 31 MiB |
| Chromium 159 | 171 MiB | 750 MiB |
| Electron 45 | 100 MiB | 315 MiB |

nixpkgs holds no small egui program. uwui, already an input of Yuna's flake, holds
`references/hello-world/egui`: eframe 0.37.0 with its default features, a button, and its own
`Cargo.lock`. Built with cargo, without a binary cache, it takes minutes. CI has a precedent: the
`examples` job of `.github/workflows/slimeengine.yml` builds SlimeEngine's examples with cargo in
the shell, caches the folder with `actions/cache`, and runs `#[ignore]` tests through a variable.

## Decision

The owner chose, on 2026-12-14:

- **GTK 3 in the default shell.** `gtk3.dev`, for `gtk3-demo`, joins the applications' path; its
  stories run in `scripts/check.sh`.
- **Chromium and egui in a shell and a CI job of their own.** A shell, `.#accessibility`, adds
  Chromium from nixpkgs and the libraries egui loads. Its CI job builds uwui's egui program with
  cargo inside that shell, from the source the flake pins, and caches the built program with
  `actions/cache`, keyed on `flake.lock`. The job has no path filter, lets unprivileged users make
  namespaces as the check job does, and fetches the shell with `--max-jobs 0`, so that a Chromium
  missing from the binary cache fails at once rather than building. Its stories are `#[ignore]` in
  `scripts/check.sh` and run by that job.
- **Figures in the check.** What those programs report is kept as unit tests of the calibration
  (ADR-0191), so that each push checks it without them.

## Alternatives considered

- **Everything in the default shell**: one command proves all, but 171 MiB more at every CI run
  and in every agent's shell, and egui built at every run, near the check job's 20 minutes.
- **Chromium and egui outside CI**, run by hand: the cheapest, but a change of Chromium or egui is
  seen only at the next manual run.
- **Electron rather than Chromium**: lighter and the owner's VS Code, but Brave's browser frame
  needs Chromium; it may join the job later.
- **egui built by Nix and its store path cached**: `actions/cache` keeps a folder, not a store
  path; it would need `nix copy` and a substituter trusted without signatures.

## Consequences

- The agents' shell and the check job do not grow but by GTK 3's 6 MiB.
- One more CI job, its first run and each change of `flake.lock` building egui.
- The accessibility job is where a change of Chromium's or AccessKit's behaviour shows first, the
  wake of Chromium's web content (ADR-0190) among them.

## Validation and reconsideration

M2.18d's stories pass in the job, and the calibration's unit tests in `scripts/check.sh`.
Proposed again if the job's cost grows past what a push should wait for, or if nixpkgs gains a
small egui program.
