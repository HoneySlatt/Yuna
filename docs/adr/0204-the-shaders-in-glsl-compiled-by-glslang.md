# 0204. The shaders in GLSL, compiled by glslang

- Status: Accepted
- Date: 2026-12-24

## Context

Vulkan takes its shaders in SPIR-V, which a compiler makes from a language people write. Yuna's
renderer has a few small shaders: a quad, a fill, rounded corners, X11's area filter, the dither
of the final step. They are compiled when Yuna is built, never when it runs, so that the start
budget holds and no compiler ships. The compiler is a choice of the owner's, as every
dependency of Stage 2a ([ADR-0139](0139-stage-2-in-three-gated-parts-2as-path-revised.md)).

What exists is in GLSL: M1.9's prototype, and `area_filter.frag`, which draws X11 windows today.
Pipelines are specialised by constants (the transfer, the depth of the dither), so that one
shader's variants need no copies.

The field, read on 2026-12-24 (the projects' repositories, nixpkgs, crates.io):

- **glslang**: Khronos' reference compiler, 16.7.0 of 2026-12-01, 16.6.0 in nixpkgs; mostly
  BSD-3-Clause, its other files under free licences.
- **naga**: 31.0.1 of 2026-12-05, MIT or Apache-2.0, `wgpu`'s compiler, a crate. It writes no
  specialisation constants into SPIR-V (`wgpu` issues 4324 and 9650 are open); GLSL is a second
  language to it; about 15 crates to build; a major version about every five months.
- **Slang**: 2026.24.2 of 2026-12-18, Apache-2.0 with LLVM's exception, by Khronos too; a release
  most weeks, 2,390 open issues.
- **shaderc**: its repository was archived on 2025-09-06.
- **rust-gpu**: 0.11.0, shaders in Rust; it needs a nightly toolchain.

## Decision

The owner chose, on 2026-12-24, **GLSL, compiled to SPIR-V by glslang**.

- **`yuna-render`'s `build.rs` runs `glslangValidator`** on each shader of its `shaders/` folder
  and the crate includes the result. Without the program, the build stops and says what to
  install.
- **It is a tool of the build**, given by the flake's shell and package, like the linker: no crate
  is added, and nothing of it is in what Yuna ships.
- **A shader's variants are specialisation constants**, not text pasted together.

## Alternatives considered

- **`naga`, in WGSL**: no tool outside Cargo, and `wgpu`'s language. Without specialisation
  constants each variant is a shader of its own, or a value read at every pixel; the prototype
  and the area filter would be written again.
- **Slang**: modules and generics, for a renderer of many shaders; Yuna has a few. Weekly releases
  would move the output under it.
- **`shaderc`**: no longer maintained.
- **`rust-gpu`**: one language for all, against the toolchain Yuna pins, a stable one.
- **SPIR-V committed beside its source**: no tool to install; but a reader cannot check that the
  binary comes from the source, and the two drift.

## Consequences

- Who builds Yuna outside Nix installs glslang, which every distribution packages.
- Another version of glslang may write other SPIR-V from the same source: the flake's lock pins
  it for CI and the package.
- uwui's shaders stay its own: `wgpu` compiles them, with `naga`.

## Validation and reconsideration

Evidence: the area filter's shader and M1.9's prototype, both GLSL. Checked from M2.8b by the
renderer's tests, which draw on lavapipe with the shaders built so. Proposed again if the shaders
come to share so much that GLSL's includes no longer serve, Stage 6's effects first.
