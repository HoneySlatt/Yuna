# 0178. A tool's result given once, in `content`

- Status: Accepted
- Date: 2026-12-13

## Context

Until M2.18b, every result of `yuna mcp`'s tools was given twice: as JSON in `structuredContent`,
and serialized again in a text block of `content`, with a capture's PNG as an image block beside
it. MCP asks this of a server that gives structured content: since 2025-06-18, "a tool that
returns structured content SHOULD also return the serialized JSON in a TextContent block".

The clients do not read the same half ([survey](../survey.md#the-clients-on-the-wire)):

- **Codex 0.174.0** gives its model the serialized `structuredContent` alone whenever it is
  present, and drops `content`, its images included (`codex-rs/protocol/src/models.rs`,
  `as_function_call_output_payload`). Its model never saw a capture.
- **OpenCode 2.5.0** gives its model `content`, and `structuredContent` only when `content` is
  empty (`packages/core/src/tool/mcp.ts`).
- **Claude Code** does not say which it gives its model.

Giving both also doubles every reply: 1 MiB of a terminal's colour codes read by `spawn log` made
a reply of about 13 MiB ([debt](../debt.md#the-mcp-server)).

No tool of Yuna declares an `outputSchema`. MCP requires `structuredContent` only of a tool that
does.

## Decision

The owner chose, on 2026-12-13:

- **A tool's result is given once, in `content`**: its JSON as one text block, and a capture's
  PNG as an image block after it. No result has `structuredContent`.
- A failure is a text block, as before, with `isError` true.
- The JSON is the same as `structuredContent` held: a client or a test that read
  `structuredContent` parses the text block instead.

## Alternatives considered

- **Both, as before**: Codex's model sees no capture, and every reply is twice its size.
- **Both, except for a result with an image**: Codex sees captures, but every other reply stays
  doubled, and a result's shape depends on its tool.
- **`structuredContent` alone, `content` empty**: OpenCode would read it, but Codex would still
  drop the image, which only `content` can carry.

## Consequences

- The three clients see the same result, and Codex's model sees a capture.
- Every reply is about half its size, which the bounds in bytes of M2.18b count.
- A tool that later declares an `outputSchema` must give `structuredContent` again: that is a new
  ADR, which says how such a result keeps Codex's images.
- The tests read a result's JSON from its text block, through the helpers that read
  `structuredContent` before; what they assert does not change.
