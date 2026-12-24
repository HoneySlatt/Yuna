- `--renderer=vulkan`, for `yuna --headless` and `yuna mcp`, draws with Yuna's own Vulkan renderer in
  place of GLES, the default: on the processor alone for now, so not with `--gpu`, and with no
  `linux-dmabuf` for clients, which then share memory (ADR-0208).
