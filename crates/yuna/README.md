# Yuna

The compositor itself and the `yuna` program: the event loop, the Wayland protocols, XWayland, the
virtual outputs, the MCP server for agents and the IPC socket. Its parts move to crates of their own
along Stage 2a.

- Its contracts and limits: [`src/lib.rs`](src/lib.rs).
- How it fits with the rest: [ARCHITECTURE](../../docs/ARCHITECTURE.md#the-headless-compositor).
- Every part of Yuna: [the map](../../README.md#the-parts).
