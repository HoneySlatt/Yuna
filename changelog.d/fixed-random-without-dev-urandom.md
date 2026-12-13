- `yuna mcp` starts, and a seat gets its X display, in a sandbox without `/dev/urandom`: Yuna
  takes its random numbers, its folders' names and its X displays' cookies, from the kernel's
  `getrandom` (ADR-0175).
