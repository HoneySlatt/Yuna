# 0186. `yuna-colour` made at M2.7a: image descriptions and the final steps' shape

- Status: Accepted
- Date: 2026-12-14

## Context

[ADR-0133](0133-yunas-scene-retained-its-damage-found-at-each-latch.md) gives each node of the
scene a colour description, and each view its final colour steps and target description.
[ADR-0134](0134-blending-gamma-2-2-everywhere-its-precision-set-by-the-content.md) makes the blend
primaries, the image's format and its alpha bits parameters of each target.
[ADR-0082](0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md) item 5 fixes
the final steps' order: night light, filters, dimming, display profile, encoding.

The crate map puts this vocabulary in `yuna-colour`, of level 1, the one crate of that level
`yuna-scene` may depend on
([ADR-0159](0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md)).
At `e5c3898` it does not exist. The image description lives in
`crates/yuna/src/colour/description.rs`: 773 lines that use `std::fmt` alone and name no Smithay
type, written for `color-management-v1`
([ADR-0047](0047-color-management-v1-kwins-list.md)).

## Decision

The owner chose, on 2026-12-14:

- **`yuna-colour` is made at M2.7a**, pure, `#![forbid(unsafe_code)]`, depending on `yuna-types`
  alone.
- **The image description moves into it whole**, in a commit of its own that changes nothing
  else. The parity script judges it
  ([ADR-0139](0139-stage-2-in-three-gated-parts-2as-path-revised.md)); if its figures move, it is
  reverted and put to the owner again. The protocol module in `yuna` and the scene then name one
  type.
- **The final steps' shape, as data**: a closed list in the fixed order of ADR-0082 item 5, each
  step present or absent:
  - night light, a per-channel gain on encoded values;
  - filters, an affine map of three channels, a 3 × 4 matrix, so that inversion (1 − x) is one;
  - dimming, a gain on encoded values;
  - the display profile, by reference;
  - the encoding, a transfer function of the description.
- **A target's blend parameters**: the blend primaries, the image's format and its alpha bits
  (ADR-0134).
- **Nothing computes colour here yet.** The renderer's shaders (M2.8) and Stage 5's conversions
  read these types; this crate states them.
- **The scene interns descriptions.** A batch that sets a description on a node puts it in one
  table of the scene, counted by the nodes that use it. Nodes and render lists carry its index.
  The latch copies indices and never compares descriptions. Past the table's bound
  ([ADR-0188](0188-the-scenes-contract-recycled-lists-two-releases-refusal-and-its-bounds.md)),
  the node is left undrawn, as
  [ADR-0164](0164-the-bounds-of-the-queue-and-the-surfaces-a-merge-at-32-inert-objects.md)'s rule
  says, never drawn in another description's colours.

## Alternatives considered

- **An opaque colour id in the scene, `yuna-colour` left to M2.8 or Stage 5**: less now, but the
  lists could not tell the renderer what to convert, the steps' shape ADR-0133 lists would be
  missing, and the description would move later anyway.
- **The colour types in `yuna-types`**: level 0 is the vocabulary every crate shares; colour has
  its own crate in the map.
- **A 3 × 3 filter matrix**: inversion, a common accessibility filter, needs a constant term.
- **Descriptions compared at the latch** to build a per-list table: up to 1,500 entries times the
  table's size compared each frame, of a value about 100 bytes long that cannot be hashed.

## Consequences

- `crates/map.toml` lists `yuna-colour`'s files; `yuna`'s colour module keeps only the protocol.
- The scene's tests and M2.8's renderer use these types; Stage 5 fills the steps with values.
- A description's change of shape at Stage 5 is a change of this crate, not of the scene.

## Validation and reconsideration

Evidence: the code at `e5c3898`, ADR-0082, ADR-0133, ADR-0134 and the challenge of 2026-12-14 of
M2.7's draft design (the affine filter, the interning). Checked by the move's parity figures, the
map's check and the scene's tests. Proposed again if Stage 5's pipeline needs a step this shape
cannot hold.
