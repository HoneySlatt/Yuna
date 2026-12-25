# 0221. Between X11 and Wayland: text in its encoding, a clear for both sides, a refusal told, atoms bounded

- Status: Accepted; supersedes in part
  [0101](0101-an-agents-clipboard-through-mcp.md) (what `clipboard clear` empties, and a refused
  `clipboard get`)
- Date: 2026-12-25

## Context

[ADR-0091](0091-the-clipboard-between-x11-and-wayland-who-reads-and-its-bounds.md)'s bridge left
four debts, due when Yuna's own code took the selections:

- **Text crossed as its bytes.** ICCCM 2.6.2 defines X11's `STRING` as Latin-1. Yuna served it
  UTF-8, so a program that asks for `STRING` alone showed `dÃ©jÃ ` for `déjà`; and an old
  program's Latin-1 reached Wayland as broken UTF-8.
- **A clear on Wayland's side stopped there.** The X11 program that owned the selection kept it,
  and X11 programs still pasted what an agent, or a password manager, had cleared.
- **A refusal looked like an empty copy.** `clipboard get` read a pipe that closed at once.
- **Atoms grew without bound.** Each MIME type offered to X11 becomes an atom, which Xwayland
  never frees.

## Decision

- **`STRING` is Latin-1, both ways.** The source's UTF-8 becomes Latin-1 as it passes, a character
  Latin-1 lacks becoming `?`; bytes that are no UTF-8 pass as they are. An X11 program's answer of
  type `STRING` or `COMPOUND_TEXT` to `STRING` or `TEXT` becomes UTF-8. Every other target passes
  its bytes untouched: a MIME type says what they are.
- **Wayland's `text/plain` is read from the X11 program's `UTF8_STRING`** when it has it, from
  `STRING` or `TEXT` otherwise: the first loses no character.
- **A selection cleared on Wayland's side is lost in X11 too**, whoever clears it: an agent, a
  client with the keyboard, or data control. The manager sets X11's selection to no owner, naming
  the time its owner took it, so that a later owner keeps it.
- **`clipboard get` fails, and says why**, when the bridge or the X11 program refuses the data, or
  the transfer ends short. The manager tells how a transfer ended before it closes the pipe.
- **Xwayland makes 4,096 atoms at most for Wayland's MIME types**, for as long as it runs
  (`MAX_X11_MIME_ATOMS`). Past them, a new type is not offered to X11; text and every type X11
  knows already still are.

These hold for a drag's data as for a selection's: both use the same transfers.

## Alternatives considered

- **Refusing `STRING` when a character does not fit**: ICCCM's own way to say no, but a transfer
  has begun, in chunks, before its last character is read.
- **`\u20ac` for such a character**, as GTK writes it: nothing is lost, but no program reads it
  back, and it is shown as it is. Qt writes `?`.
- **Not offering `STRING` at all**: the programs that ask for it alone paste nothing.
- **The manager taking X11's selection, then releasing it**, to clear it: the same end in two steps,
  with an owner seen between them.
- **A bound on atoms that ends the client past it**: the types are a session's, not one client's,
  and [ADR-0131](0131-bounds-on-what-a-client-or-an-agent-may-ask.md) refuses the one request,
  never the client.

## Consequences

- A Wayland client that closes its pipe without a word still gives an empty copy: Wayland has no
  way to refuse ([debt](../debt.md)).
- One program that offers thousands of invented types keeps the seat's others from offering a type
  X11 never saw, until Xwayland starts again. A warning in the log says so.
- `clipboard get` fails where it answered empty data, and `clipboard clear` reaches X11: both are
  announced ([ADR-0079](0079-yunas-contracts-in-0-x-changes-announced-never-silent.md)).

## Validation and reconsideration

Evidence: the stories of `tests/headless/x11_text.rs` (`STRING` short and through INCR, an old
program's text, 4,097 types, a clear by a client), those of `selection_mcp.rs` on a refusal and an
agent's clear, and `xwayland/latin1.rs`'s tests at every cut of a text. No real old X11 program was
run. Proposed again if one shows `?` where another desktop shows its text.
