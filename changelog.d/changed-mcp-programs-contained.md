- `yuna mcp` runs every program an agent starts under its seat's init, `yuna-init`, which the Nix
  package installs beside `yuna`: in user, PID and mount namespaces of the seat's own, or as a tree
  of the machine's processes where the kernel refuses them. A `yuna mcp` killed by SIGKILL, or
  whose process group is killed as Codex does, leaves no program running; closing a seat ends a
  double fork that emptied its environment and left its group and session; `spawn stop`, `freeze`,
  `thaw` and `slow` reach the program's whole tree; and a program whose own process exited keeps
  its place among the 64 while a process it left runs (ADR-0174, ADR-0175).
- In namespace mode a program sees its namespace's pids and its own `/proc`, and setuid programs
  such as `sudo` do not elevate (ADR-0174).
- MCP's `spawn`: `group_running` tells whether any process of the program's tree runs, not of its
  process group; `pid` is null for a program that ended before Yuna read it; and `exit_code` and
  `signal`, in `spawn list` and `program_exited`, are both null when its end is unknown
  (ADR-0174).
