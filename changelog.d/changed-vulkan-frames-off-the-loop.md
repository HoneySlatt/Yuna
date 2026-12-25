- With the Vulkan renderer, Yuna goes on serving its clients and its input while the GPU draws a frame:
  a slow one delays its own output, no other program. `rest` names the wakes of the frames' ends, a new
  source, `frame_done` (ADR-0226).
