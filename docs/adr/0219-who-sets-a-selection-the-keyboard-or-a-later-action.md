# 0219. Who sets a selection: the client with the keyboard, or one answering a later action

- Status: Accepted
- Date: 2026-12-25

## Context

A program copies with `set_selection`, which names the serial of the event it answers. Smithay took
it from the client with the keyboard alone, whatever serial it named, and dropped any other's
without a word. M2.14 replaces Smithay's selections with Yuna's own, so the rule had to be chosen.
Neither protocol asks for the focus or says which serials are valid.

The other compositors' sources and trackers, read on 2026-12-25:

| Compositor | Needs the keyboard | The serial | A refusal |
|---|---|---|---|
| wlroots (sway) | no | sent to that client, no older than the selection's | silent |
| KWin | no | no older than the selection's | `cancelled` |
| Mutter | yes | no older than the selection's | `cancelled` for the keyboard, silent for the serial |
| Weston | no | no older than the selection's | silent |
| Hyprland | no | never read | none |
| Smithay (niri, COSMIC) | yes | never read | silent |

What broke real programs:

- KWin's check of the keyboard broke copies from a panel's menus; it was removed in August 2024
  (KDE bug 490803).
- A silent refusal leaves Chromium, Electron and GTK believing the clipboard theirs: they paste
  their old data (Smithay issue 2216, niri issue 4885, GTK issue 8527).
- GTK names serial 0 before any input, and some programs copy with no event at all: a check of the
  serial refuses them though they have the keyboard (GTK issues 5250 and 8527).
- With a comparison alone, a client that names a huge serial keeps every other from copying (sway
  issue 4079).

No report was found of a program in the background taking the clipboard for want of a check.

## Decision

The owner chose, on 2026-12-25:

- **The client with the keyboard always may** set its seat's clipboard and primary selection, or
  clear them, whatever serial it names.
- **Another may only in answer to an action of the user's**: a key or a button, pressed or
  released, that Yuna did send it on that seat, no earlier than the one the selection was set for.
  The `enter` of a pointer or a keyboard is no action.
- **A refused source is told `cancelled`**, on a device that is inert too. The selection's own
  source, set again, is not: it is still the selection.

How it is kept:

- Each seat remembers its last 128 actions (`sent_actions.rs`), each with its client: an older one
  counts as never sent.
- Actions are compared by their order on the seat, not by their serials, which wrap and which a
  client may invent.
- A selection set by an agent, an X11 program or a data-control client, which name no serial,
  counts as an answer to the seat's last action.

## Alternatives considered

- **The keyboard alone**, with the refusal told: nothing to remember, but no menu without the
  keyboard can copy, the owner's future shell's among them.
- **wlroots' rule**, a serial always: tried since 2019, but it refuses programs that have the
  keyboard and no event to name, which copy in Yuna today.

## Consequences

- No program that copied before is refused.
- A program that copies late, once the keyboard has left it, is taken unless something newer was
  copied.
- WLCS's `CopyCutPaste` and `PrimarySelection` tests set a selection with serial 0 from a client
  without the keyboard: they stay failing, as expected.
- Two tests changed what they assert or their name, for this decision:
  `a_selection_from_a_client_without_the_focus_is_refused`, whose sources are now cancelled, and
  `the_client_with_the_focus_copies_whatever_serial_it_names`.
- Touch, when Yuna has it, adds its own actions to the record.
