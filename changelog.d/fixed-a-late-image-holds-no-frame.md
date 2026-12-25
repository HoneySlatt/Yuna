- A program whose GPU has not finished an image no longer holds every window until it has: its
  window shows the image before, and the rest goes on (ADR-0211). One that draws again in the image
  it shows still does; with the Vulkan renderer, the log names it.
