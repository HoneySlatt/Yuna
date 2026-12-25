# 0223. The seat's rules: a pure crate, and one input chain

- Status: Accepted; supersedes in part
  [0136](0136-a-client-that-stops-reading-1-mib-and-its-motion-merged.md) (what is kept for a
  congested client) and
  [0159](0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md) (the crate
  map: `yuna-seat` added, what `yuna-input` owns)
- Date: 2026-12-25

## Context

Yuna replaces Smithay's seat, pointer, keyboard, grabs, virtual devices and cursor shape: about
9,000 lines at `76f2b326`.
[ADR-0082](0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md) item 10 asks
for one ordered input chain that every source enters the same way.

- sway, Hyprland, niri and Mutter write that order as fixed code; KWin sorts filter objects by a
  fixed list ([survey](../survey.md#input-in-the-rivals-and-wlcs-read-on-2026-12-25)).
- Smithay's drag runs on Smithay's pointer, and its text input ends the compositor on a `wl_seat`
  that is not its own: the seat can be replaced only whole, and after M2.14 has replaced selections
  and text.
- M2.14 keeps a drag's data, in Yuna's own types, and gives each seat a bounded record of the
  serials of the presses and touches it sent, with their clients.

## Decision

The owner chose, on 2026-12-25, **the rules of a seat in a pure crate, tested alone and compared
with Smithay's seat before they replace it.** How, after a challenge of the first draft:

- **`yuna-seat`, of level 1, pure**, depending on `yuna-types` alone. It holds the focus, the keys
  and buttons held and their bounds, the pointer's place, the three grabs (a held button's, a
  popup's, a drag's), and what each congested client is owed. Surfaces and clients are ids. It takes
  events and gives what to send to whom.
- **`yuna-input`, of level 2, owns xkbcommon** and depends on `yuna-seat`. It holds the keyboards'
  states and keymaps
  ([ADR-0224](0224-keyboards-that-share-a-keymap-share-a-state-compiled-on-the-state-thread.md)) and
  the chain. libinput joins it at Stage 2b. The rest of ADR-0159's map stands.
- **The chain is one function, its order written as code**: accessibility filters; the device's
  state and the bounds; the lock; the switch of virtual terminal; Yuna's shortcuts and gestures;
  inhibitors; the grab; pointer constraints; the input method; the client. A link is written when
  its feature is, at the place this list gives it.
- **What is under the pointer is asked, not given**: the chain calls a lookup the core passes it,
  once it knows whether a grab needs one. Hit tests, the popups' tree and Xwayland's proxy stay
  outside.
- **Compared first.** In every headless test, the model runs beside Smithay's seat: after each
  input, its focus, place, held keys, modifiers and grab must be Smithay's, but for a written list,
  as [ADR-0205](0205-the-scene-fed-from-each-frame-and-checked-against-smithays.md) did for the
  scene. Then all of the seat is wired in one milestone, the drag's grab included.
- **A congested client is owed a state, not events.** Yuna keeps what the client was last told and
  what is true now: the surface under the pointer, the place in it, the scroll summed by source, the
  place of a drag over it. The difference is written before the client's next button or drop, and
  when its socket drains. So neither crossings between its surfaces nor a drag's motion end a frozen
  client. The rest of ADR-0136 stands: 1 MiB, the flush by client, tablets never merged, the end of
  a client whose other events pass 1 MiB, named in MCP.
- **A drag or a popup grab starts from a serial in M2.14's record**: one rule for both.
- **When a grab ends**, the pointer looks again at what is under it; after an X11 program's drag,
  only once its source has dropped or left, or its 5 s have passed, since that source may still look
  for its target.

## Alternatives considered

- **Written in `yuna`, on Wayland's types**: shorter at first, but tested through clients alone and
  replaced at once, with nothing to compare.
- **The chain in `yuna-seat`**: a key needs xkbcommon in its middle, which a pure crate cannot call.
- **The chain in `yuna`**: out of the property tests' and the fuzz target's reach.
- **A list of filter objects**, as KWin: an extension point that nothing needs.
- **The motion merged as one pending event** (ADR-0136): holds against buttons, not against
  crossings, drags and scrolls of several sources.

## Consequences

- The seat, once wired, needs no type of Smithay's; its popups' tree stays Smithay's until M2.13.
- `keymap.rs` moves to `yuna-input`, and `yuna` reaches xkbcommon through it.
- `crates/map.toml` lists `yuna-seat` when it is made.
- The three races of an X11 drag stay as the owner kept them on 2026-11-19; they are looked at again
  at M2.17, when the X11 manager runs inline.

## Validation and reconsideration

Evidence: Smithay at `76f2b326`, Yuna at `1968641`, the rivals' sources, two challenges. Checked by
property tests and a fuzz target on the model, by the comparison in every test, and by the bar's
scenario: a game frozen 10 s under an 8,000 Hz pointer is not ended and then gets the right place,
in a drag too. Proposed again if a link needs what its place cannot give.
