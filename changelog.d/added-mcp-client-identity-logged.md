- `yuna mcp` logs its client's name, version and revision once, from the first request that
  gives a name, each cut to 128 bytes and escaped, so that which revision each client speaks is
  on record (ADR-0033).
