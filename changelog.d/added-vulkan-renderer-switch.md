- `--renderer=vulkan`, for `yuna --headless` and `yuna mcp`, draws with Yuna's own Vulkan renderer in
  place of GLES, the default: on the processor, or on a GPU with `--gpu`; it reads the buffers GPU
  clients share through `linux-dmabuf` where they lie (ADR-0208, ADR-0210).
