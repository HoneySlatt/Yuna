- A program `yuna mcp` starts with `accessibility: true` now gets a session bus of its seat's own,
  `DBUS_SESSION_BUS_ADDRESS`, unless the agent gives one, on which Yuna says that accessibility is
  on: AccessKit's programs, egui's among them, are read by `accessibility`. A GApplication is
  unique on its seat as on a desktop: a second `gtk4-demo` started with accessibility hands over
  to the first. The seat's accessibility bus can end and start again without ending its
  programs, though those started before it stay off the new bus until started again; closing
  the seat ends both buses (ADR-0190).
- `accessibility` no longer waits for a program that still owes an earlier call's replies past
  their deadline and has sent nothing since, one stopped by SIGSTOP say: its status in `apps`
  says it is not answering, and it is read again once it answers. Once a call is answered, Yuna
  and a seat's two `dbus-daemon`s no longer wake with GTK and Qt programs on its buses; an
  AccessKit program, egui's, still wakes the accessibility bus's daemon each time its tree
  changes (ADR-0190).
