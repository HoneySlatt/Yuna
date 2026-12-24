# 0203. The Vulkan binding: `ash`

- Status: Accepted
- Date: 2026-12-24

## Context

Yuna draws with Vulkan alone from Stage 2a on
([ADR-0106](0106-vulkan-alone-and-uwui-hosted-for-what-yuna-draws.md)), with its own renderer,
in `yuna-render` ([ADR-0159](0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md)).
Rust reaches Vulkan through a binding, a dependency the owner chooses at the milestone that needs
it ([ADR-0139](0139-stage-2-in-three-gated-parts-2as-path-revised.md)).

uwui draws inside Yuna with its host's `wgpu` device. `wgpu` is built on `ash`: a device made with
`ash` is lent to it as it is, one made with another binding is converted handle by handle, its
table of functions loaded twice.

The field, read on 2026-12-24 (crates.io, the projects' repositories):

| Binding | Last release | Vulkan | Licence |
|---|---|---|---|
| `ash` | 0.38.0, 2024-04-01 | 1.3.281 | MIT or Apache-2.0 |
| `jay-ash` | 0.28.0, 2026-12-18 | 1.4.372 | MIT or Apache-2.0 |
| `vulkanalia` | 0.35.0, 2026-02-15 | 1.4.338 | Apache-2.0 |
| `vulkano` | 0.35.2, 2025-08-16 | its own layer over it | MIT or Apache-2.0 |

`ash` had 30 million downloads in the 90 days before, `vulkanalia` 10,000.

## Decision

The owner chose, on 2026-12-24, **`ash` 0.38**, for `yuna-render` alone.

- **It enters the manifest with the code that uses it**, at M2.8b.
- **No type of `ash` crosses `yuna-render`'s interface**: the crates above it see Yuna's types,
  so that a change of version, or of binding, stays in one crate.
- **Yuna moves to `ash` 0.39 when `wgpu` does**, in one change: before it, uwui's device could no
  longer be lent as it is.
- **An extension newer than 1.3.281** that Yuna needs is declared in `yuna-render`, from the
  Vulkan registry: its structures and its functions' types, each with its test.

## Alternatives considered

- **`jay-ash`**: `ash`'s next interface, kept up to date with Vulkan every week or two. One
  author, a breaking version each time, types that `wgpu` does not take; its own documentation
  asks never to expose them in a public interface.
- **`vulkanalia`**: maintained, close to C. Few users, and types that `wgpu` does not take.
- **`vulkano`**: safe, but it brings its own management of memory and synchronisation, which Yuna
  must hold itself: deadlines, buffers shared with clients, explicit synchronisation.
- **`wgpu` for Yuna's own drawing too**: one device for both, no `unsafe`. It hides what a
  compositor needs: dmabuf modifiers, timeline semaphores exported, a queue's priority
  ([ADR-0106](0106-vulkan-alone-and-uwui-hosted-for-what-yuna-draws.md)).

## Consequences

- Calls to Vulkan are `unsafe`: `yuna-render` is among the crates the map allows them in, each
  block with its reason, the validation layers on in its tests.
- `ash` has made no release since April 2024, though its repository is active: its 0.39 changes
  the interface (`push_next`, the loading of extensions). Yuna pays that migration once.
- Its one dependency, `libloading`, loads the Vulkan loader at run time: Yuna still starts where
  there is none, and says so.

## Validation and reconsideration

Evidence: M1.9's prototype drew with `ash` 0.38 on RADV and lavapipe
([ADR-0106](0106-vulkan-alone-and-uwui-hosted-for-what-yuna-draws.md)). Not verified: a device
lent to `wgpu`, which M2.11 tests with uwui's stub. Proposed again if `wgpu` leaves `ash`, or if
the extensions declared by hand grow past a few.
