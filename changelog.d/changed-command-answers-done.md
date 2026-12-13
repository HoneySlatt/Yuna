- `Compositor::command` answers a command applied with `yuna_ipc::Done`, where it answered `()`:
  `Done::Applied`, or what the command made, `Done::OutputAdded` for an output added. A caller
  that only checked for a refusal reads `Ok(_)` (ADR-0183).
- `yuna_ipc::Command` is no longer `Eq`, only `PartialEq`: the values of an output it adds or
  configures hold rates and scales, `f64`s (ADR-0183).
- A command whose caller's seat Yuna does not hold, never made or removed, is refused
  `UnknownSeat` before anything else, whatever window, output or workspace it names, where it
  could be refused for what it named first (ADR-0146).
