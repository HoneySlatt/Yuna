# 0220. Sensitive protocols are hidden from sandboxed programs; data control is on every seat

- Status: Accepted
- Date: 2026-12-25

## Context

`ext-data-control-v1` lets a client read and set its seat's selections at any time, without the
keyboard: what clipboard managers and `wl-copy` use. Yuna showed it to every client of the owner's
seat and to none of an agent's, so that SlimeEngine's editor could not test its copy and paste on an
agent's seat. M2.14 had to say which programs see it, on both.

The other compositors' sources, read on 2026-12-25: sway, KWin, Hyprland, niri and COSMIC show it to
every program but those of a sandbox, which they know by `wp-security-context-v1`: a sandbox engine,
Flatpak, gives the compositor a listening socket for the programs it isolates. KWin also reads the
systemd unit of Flatpak's and Snap's. Mutter and Weston have no data control. None has a list of
programs allowed, nor asks the user.

A program outside a sandbox reads the user's files and may start `wl-copy` itself: hiding a protocol
from it protects nothing.

## Decision

The owner chose, on 2026-12-25:

- **Yuna offers `wp-security-context-v1` now**, planned until then for Stage 6. The clients of a
  sandbox's socket are its seat's, as any other, but marked *sandboxed*.
- **A sandboxed client never sees the sensitive protocols**: data control, the two screen
  captures and their sources, the virtual keyboard and pointer, and `wp-security-context-v1`
  itself, so that no sandbox widens itself. [`docs/protocols.md`](../protocols.md) names them, and a
  test holds it to what Yuna announces. A protocol added later says there whether it is one.
- **Data control is shown to every other client, on agents' seats too**. A device reaches its
  client's own seat alone.

How it is kept, in `security_context.rs`:

- A seat has 128 sandboxes at once, `MAX_SANDBOXES_PER_SEAT`, each of two descriptors. One past
  them is inert, its socket closed ([ADR-0131](0131-bounds-on-what-a-client-or-an-agent-may-ask.md)).
- A sandbox outlives the client that made it, as the protocol asks. It ends when its `close_fd`
  hangs up, when its socket is shut down, or with its seat.
- A sandboxed client counts among the seat's 256 ([ADR-0147](0147-a-seat-connects-256-clients-at-most.md)).

## Alternatives considered

- **Everyone now, the filter at Stage 6**: almost nothing to write, and no Flatpak runs in Yuna
  today; but the filter this milestone promised would have stayed a debt.
- **A list of programs allowed**: the most closed, but no compositor studied does it, each
  clipboard tool would have to be named by hand, and a program outside a sandbox gets round it.
- **Flatpak's programs known by their systemd unit**, as KWin adds: a second way to say one thing,
  for engines that do not speak the protocol yet; none the owner uses is known to need it.

## Consequences

- Copy and paste can be tested on an agent's seat beside its virtual input: SlimeEngine's need, in
  [`client-needs.md`](../client-needs.md).
- An agent's programs can read and set its seat's clipboard at any time; they could already type
  and capture there.
- The names an engine gives its sandbox, its application among them, go to the log alone. Nothing
  else reads them yet.
- An X11 program run in a sandbox that lets X11 through stays a client of the seat's Xwayland, which
  isolates nothing: the sandbox's own choice.
- Capture and new keyboards asked and allowed per program stay Stage 6's.
