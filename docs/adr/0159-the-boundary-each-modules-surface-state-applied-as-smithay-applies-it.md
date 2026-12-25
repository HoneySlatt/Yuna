# 0159. The boundary: each module's surface state, applied as Smithay applies it

- Status: Accepted; supersedes in part
  [0082](0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md) (item 2, one
  owner of the state) and [0151](0151-the-crate-map-checked-by-rustc-and-a-script-yuna-transitional.md)
  (the map, whole); superseded in part by
  [0162](0162-yuna-surfaces-stores-the-cores-record-the-modules-keep-their-copies.md) (the
  boundary's calls, and where `DoubleBuffered` goes) and
  [0223](0223-the-seats-rules-a-pure-crate-and-one-input-chain.md) (the crate map:
  `yuna-seat` added, what `yuna-input` owns)
- Date: 2026-12-12

## Context

[ADR-0139](0139-stage-2-in-three-gated-parts-2as-path-revised.md) asks for the boundary's
contract before M2.5's code: "roles, each module's double-buffered state applied at commit,
checks before a commit that may end a client with a protocol error, notices after it, a
read-only view and typed requests; implemented over Smithay's cached state first; both of today's
own modules moved onto it". It asks this ADR to place the crate of the queue of commits and the
surfaces' store, which M2.6 builds alone.

Yuna's two protocol modules of its own keep their surface state in Smithay's surface data, at
`d709896`:

- **Colour management** (`colour/`): a surface's description, `SurfaceColour`, in Smithay's
  cached state, written pending by `set_image_description`, `unset_image_description` and the
  colour surface's `destroy`, read current by `State::window_colours`; and a mark that the surface
  has a colour management surface, `HasColourSurface`, in its data map, so that a second is a
  protocol error.
- **The X11 shell** (`xwayland/shell.rs`): a surface's serial, `Serial`, in the cached state,
  written pending by `set_serial`, read current at the commit, which pairs the surface with its
  X11 window; and the serial it was paired by, `Paired`, in the data map.

How Smithay applies a surface's state, read in its source at the pinned `4b54d2f`
(`src/wayland/compositor/handlers.rs`, `tree.rs`, `transaction.rs`, `cache.rs`):

- At `wl_surface.commit`, the surface's pre-commit hooks run, then its pending state is cached.
  A desynchronised surface's transaction applies at once: each surface's cached state becomes
  current, then `CompositorHandler::commit` is called for it.
- Each synchronised child of the surface has its *pending* state cached again and put in the
  transaction, whether it committed or not; its own commit request applies nothing. So a
  synchronised child's state applies with its desynchronised parent's commit, as it is pending
  then, and `commit` is called for each such child at each of the parent's commits.
- Yuna adds no blocker: every transaction applies within the commit request that makes it.

What the field does (`survey.md`, pending commits, read 2026-11-16): wlroots holds a surface's
state while it is locked; KWin and Mutter apply transactions with fences; Hyprland queues states
blocked on a fence, FIFO or a timer. Each holds a commit's state until what blocks it clears.

The agent decided while the owner was away, after a challenge of the first draft; the owner
approved the decision on 2026-12-12.

## Decision

- **The parties.**
  - A *protocol module* owns its objects, the requests on them, and its record of each surface
    it has state of. It refuses what is wrong at the request, with a protocol error.
  - The *boundary* is Yuna's handling of commits (`state.rs`): when Smithay applies a surface's
    state, it tells each module the surface applied; when the surface is destroyed, it tells
    each module so. Registering a module is one line in each of these two calls.
  - The *core* owns the rest of the state: the layout, the toplevels, X11's pairing. A module
    reads it through the core's methods and changes it only by what it returns to the core.
- **Double-buffered: pending, then current.** A module's state of a surface is *pending* while
  requests write it. When Smithay applies the surface's state, the boundary tells the module,
  which copies pending to current. While Yuna adds no blocker, that is exactly Smithay's cached
  state: the apply runs within the commit request that makes it, the surface's own or its
  desynchronised parent's, and a synchronised child applies what is pending then, as Smithay
  does. With blockers (M2.6), a commit's state waits in the queue as numbered copies, never as one
  slot.
- **One case differs, and is kept.** A synchronised subsurface C of a synchronised subsurface P
  commits, P commits, so that Smithay holds C's state in P's transaction; C then sets new state
  without a commit, and its `wl_subsurface` is destroyed. At the window's next commit Smithay
  applies C's old state, and the module C's new state, which shows once C is attached again,
  where Smithay holds the old one until C's new parent commits. Nothing reads a detached
  surface's state, and M2.6's numbered copies close the case.
- **Each module keeps its records** in a map of its own, by surface, created at the first request
  that gives a surface state, dropped when the boundary tells it the surface is destroyed. Its
  marks are in the same record: the colour management surface's mark, and the serial a surface
  was paired by. The pending and current pair is one generic type, `DoubleBuffered`, in `yuna`'s
  `surfaces.rs` until M2.6 moves it into the queue's crate.
- **Notices after.** What a surface's apply changed for a module is returned to the boundary,
  which acts on it within the commit: the X11 shell returns a serial applied for the first time
  (`SerialApplied`), and the core pairs the surface at once, before it handles the commit as a
  window's, as before. Colour management returns none.
- **Typed requests.** A module never changes the core's state itself: it returns a value of a
  closed type that the core applies. A notice that must act within its commit is applied there;
  any other is applied after the dispatch. Today's two modules return that one notice alone.
- **The read-only view is a rule, not yet a type.** wayland-server hands each request to a
  `Dispatch` handler on the whole shared `State`, so a module's handlers can reach the core's
  state. Until the core leaves that shared state (M2.19), the rule that a module reads the core
  and changes it only by what it returns is kept by review: the boundary's calls take the
  module's own records alone, and its notices are returned to `state.rs`.
- **Checks before a commit** run at the pre-commit hook, on the pending state, and may end the
  client with a protocol error. Neither module has one: the X11 shell logs and ignores a serial of
  0, which the protocol calls invalid, and a second serial. The step comes with its first user,
  xdg-shell at M2.13, which settles what Smithay does with a commit after the error.
- **ADR-0082 item 2, restated whole.** One owner of the state. Each protocol module owns only its
  own objects and its records of surfaces, reads the rest through a narrow read-only interface,
  and asks for changes with typed requests the core applies after dispatch, or within the commit
  for a notice that must act there, such as X11's pairing. No shared mutable global state. Its
  `unsafe` code and globals are ruled by ADR-0151. Until M2.19, the read-only interface is kept
  by review, as above.
- **The queue's crate**: `yuna-surfaces`, of level 1, pure, depending on `yuna-types` alone. It
  knows surfaces by Yuna's own ids, and records whose types the core defines: it names no
  module's type. Its blockers are tokens the core gives; the core waits on their descriptors. It is
  listed in `crates/map.toml` now and made at M2.6.
- **The map, whole**, ADR-0151's with that crate.

"→" reads "depends on". Edges go only down a level, and within level 1 only along the edges the
table names; the crates of level 2 never depend on each other and meet only in `yuna-core`. The
session opens the input devices, and the core hands their descriptors to `yuna-input` ahead of
use: libinput's opening of a device answers from them, never through `yuna-session` nor a D-Bus
call that would make the state thread wait.

| Level | Crates | Depend on |
|---|---|---|
| 0 | `yuna-types`: ids, coordinate spaces as distinct types, transforms, scale in 120ths, time values, dma-buf descriptors | nothing |
| 1 | `yuna-layout`, `yuna-motion`, `yuna-clock`, `yuna-colour`, `yuna-scene`, `yuna-output`, `yuna-config`, `yuna-ipc` (the commands and events, the crate Hollow uses, under semver), `yuna-surfaces` (the queue of commits and the surfaces' store) | level 0, and within level 1 only motion → layout, config → ipc, scene → colour, output → clock and scene |
| 2 | one crate per outside library: `yuna-wayland`, `yuna-render` (Vulkan, uwui's hosting), `yuna-kms`, `yuna-headless`, `yuna-input`, `yuna-session`, `yuna-xwm`, `yuna-process` | levels 0 and 1 |
| 3 | `yuna-core`: the state, the loop, the frame scheduler, the command dispatcher, the `Compositor` interface the tests drive | everything below |
| 4 | `yuna`, `yuna-mcp`, `yuna-keeper` (types and IPC only), `yuna-portal`, `yuna-wlcs`, fuzz targets | the core's interface, and the types it names (`yuna-types`, `yuna-ipc`) |

Motion depends on the layout because it turns the layout's jumps into frames
([ADR-0052](0052-motion-in-a-pure-crate.md)); the configuration depends on `yuna-ipc` because its
actions are commands of `yuna-ipc`'s one type (ADR-0082 item 14). `yuna-surfaces` depends on no
other crate of level 1: it knows surfaces by id, and the scene reads what it applied through the
core.

`yuna-bench` stands outside the map: it measures Yuna from outside, depends on no crate of
Yuna's, and Yuna's tests and examples may use it as a development dependency. Each crate is
created when its code exists, except `yuna-ipc`, which Hollow depends on. `unsafe` code is
allowed in the level-2 crates, in `yuna-wlcs` (WLCS's C interface and two calls of
libwayland-client, with a test that compares its declarations with WLCS's installed headers), and
in `yuna` while it is transitional. Each crate's documentation states what it promises, its
bounds, its failure behaviour, and what it never does.

## Alternatives considered

- **Keep the modules' state in Smithay's cached state until M2.16**: no change now, but every
  module written before then is written twice, the reason ADR-0139 put the boundary first.
- **A copy taken at the pre-commit hook, made current at the apply** (this ADR's first draft): a
  synchronised child that sets state without committing would apply its old copy where Smithay
  applies its pending state.
- **One store naming every module's field**: one place to read, but the store's crate would name
  modules' types, against the map, and every module added would change it.
- **A map of states by type (`TypeId` → `Box<dyn Any>`)**, as Smithay's: no list of modules, but a
  lookup and a downcast at each read, and nothing that says which modules exist.
- **The pairing as a request applied after the dispatch**: ADR-0082's letter, but the commit that
  applies the serial is handled as the window's in the same call; delayed, that commit would be
  handled as an unpaired surface's.

## Consequences

- `colour/` and `xwayland/shell.rs` keep no state in Smithay's surface data, M2.5's done-when.
- Each module's records are bounded by the surfaces alive with its state; a story checks colour
  management's, and the X11 shell's are made only with a role and dropped with the surface.
- The read-only view and the typed requests are kept by review until M2.19 (`debt.md`).
- What WLCS's subsurface tests and the parity script's subsurface scenario wait for, the
  surfaces' own state (`debt.md`), stays Smithay's until Yuna's store is wired, at M2.16.
- M2.6 makes `yuna-surfaces` with the queue and its numbered copies; M2.13 adds the checks' step
  for xdg-shell; M2.15 moves viewporter and fractional scale onto the boundary.

## Validation and reconsideration

Checked by the colour stories: a description applied at commit; a synchronised subsurface's set
without its own commit applied with its parent's commit, as Smithay applies it; a subsurface made
desynchronised after a synchronised commit, applied at its own next commit; the records ended with
their surfaces, before or after their colour management surface, and with their client; a colour
management surface asked twice; and the X11 pairing stories in both orders. Proposed again if Yuna
adds a blocker before M2.6, or if a module needs a check before M2.13.
