# 0224. Keyboards that share a keymap share a state, compiled on the state thread

- Status: Accepted
- Date: 2026-12-25

## Context

A seat's keyboard has one state for all its devices: Caps Lock on a program's virtual keyboard makes
the agent's own keys capitals. The plan asked for a state per device, and for keymaps compiled off
the state thread.

- **The rivals** ([survey](../survey.md#input-in-the-rivals-and-wlcs-read-on-2026-12-25)). KWin and
  Mutter keep one state a seat. jay keeps one for each keymap. sway groups the physical keyboards of
  one keymap and never a virtual one, since a virtual keyboard once overrode every layout. With a
  state for each device, Shift held on one keyboard does nothing to a letter typed on another.
- **The compile.** A change of layout holds the state thread 2.8 ms in the middle, 5.1 ms at most
  ([measurements](../measurements.md#m111--a-keyboard-layouts-change-2026-11-18)). Yuna compiles the
  keymap, then Smithay compiles it again. Switching between the layouts of one keymap compiles
  nothing.

## Decision

The owner chose, on 2026-12-25:

- **One state for each keymap in use.** The seat's own keymap has one, which the agent's keyboard, a
  virtual keyboard that sends no keymap and, from Stage 2b, the physical keyboards of that keymap
  share. A virtual keyboard that brings a keymap has a state of its own.
- **Keymaps are compiled on the state thread, once.** Smithay's second compile goes with its
  keyboard.

As implementation:

- **When the state in use changes**, the client is told the keymap, if it differs, then the
  modifiers. With keys held, its surface is left and entered again, so that the keys it is told are
  those of the state in use, as jay does.
- **A device that goes** releases its keys and its modifiers.
- **A client's keymap** keeps today's guards: read without mapping it, checked against its file's
  size and refused past 1 MiB.
- **Characters that no key types** and no text field takes keep a keymap made for them, which
  Smithay injects today.

## Alternatives considered

- **A state for each device**: the simplest rule, but two physical keyboards do not work together.
- **One state for the seat**, as today: nothing to change, but one device's modifiers reach
  another's keys.
- **A worker thread for the compile**: the loop never waits, but the seat's keys must wait for the
  keymap, and its pointer too, else Ctrl and a click sent after a change become a plain click. The
  change is rare and its agent waits for the answer.

## Consequences

- The [debt](../debt.md#keyboard-layouts) of the compile is paid in part: about 2 ms saved,
  estimated.
- A click takes the modifiers its client was last told: a virtual keyboard that types between the
  agent's Ctrl and its click makes it a plain click.

## Validation and reconsideration

Checked by stories: Caps Lock on a virtual keyboard leaves the agent's keys alone; Shift held on one
device and a letter on another of the same keymap give a capital. The compile is measured again at
Stage 2b, where a frame at 240 Hz lasts 4.2 ms, and the thread proposed again if a change costs one.
