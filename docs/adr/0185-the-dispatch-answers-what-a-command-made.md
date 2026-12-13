# 0185. The dispatch answers what a command made

- Status: Accepted; supersedes in part
  [0146](0146-the-compositors-interface-yuna-types-and-yuna-ipcs-commands.md) (the dispatch)
- Date: 2026-12-13

## Context

[ADR-0146](0146-the-compositors-interface-yuna-types-and-yuna-ipcs-commands.md) gives every caller
one dispatch, `Compositor::command(Caller, Command) -> Result<(), Refusal>`: a command applied
answers nothing. [ADR-0183](0183-the-ipcs-reads-and-commands-minimise-a-floating-size-outputs.md)
makes adding an output a command, `AddOutput`, so that MCP and the IPC socket share its seat check
and an agent's bounds. Its caller needs the new output's id: MCP's `outputs create` answers the
output it made.

At M2.6c, 123 calls of `command` in the code and the tests; none compared its answer with `Ok(())`
except one test.

## Decision

Decided while building M2.6c and validated by the owner on 2026-12-13, restating ADR-0146's point
on the dispatch whole:

- **The dispatch knows its caller**: `Compositor::command(Caller, Command) -> Result<Done, Refusal>`.
  `Caller` holds the caller's seat now; the lock's permission and Hollow's role become fields of it
  when they come. A command from an unknown seat is refused first. A command that names a window or
  an output of another seat is refused there, in one place, so that an agent's seat never reaches
  another's ([ADR-0138](0138-agents-seats-one-seat-per-yuna-from-stage-2s-core.md)), and an agent's
  bounds are checked there too (ADR-0183). A command applied changes the layout as a key binding
  would, animated; a command refused changes nothing and draws nothing.
- **`Done` says what a command made**, `#[non_exhaustive]`: `Applied` for most, `OutputAdded` with
  the new output's id for `AddOutput`. A command that makes something new names it here.

## Alternatives considered

- **`AddOutput` kept out of the command type**, a `Compositor` method taking a caller: the seat
  check and the bounds in two places, against ADR-0082 item 14's one command type.
- **The new output found afterwards** in the outputs or the events: a caller races any other
  output added meanwhile.

## Consequences

- `Command` is no longer `Eq`: `AddOutput` and `ConfigureOutput` hold rates and scales as `f64`,
  with MCP's exact meaning. Announced, with `Done`, by a `changed-` fragment.
- A caller that ignores the answer writes `.map(|_| ())` or matches `Ok(_)`.

## Validation and reconsideration

Checked by the tests of the output commands, which read `OutputAdded`'s id. Proposed again if a
command's answer needs more than what it made.
