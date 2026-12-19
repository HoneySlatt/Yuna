# 0201. The GPU `--gpu` draws on: the one named, else the primary one

- Status: Accepted
- Date: 2026-12-18

## Context

`--gpu` makes headless Yuna and `yuna mcp` draw on a GPU's render node rather than on llvmpipe
([ADR-0123](0123-the-headless-backend-virtual-outputs-llvmpipe-and-dmabufs.md)). Until now it took
the first EGL device that had a render node, and nothing chose between two GPUs.

The high tier's desktop has two GPUs
([ADR-0200](0200-the-high-tier-moves-to-a-ryzen-7-7800x3d-and-an-rx-9070-xt.md)): the RX 9070 XT,
`renderD128`, and the Ryzen 7800X3D's integrated Radeon 610M, `renderD129`. On 2026-12-18 EGL
listed the integrated GPU first, so `--gpu` drew there. Every GPU figure taken on that desktop
would have been the integrated GPU's. Render nodes are numbered in the order the kernel probes the
GPUs, so their numbers are not a stable name across boots; `/dev/dri/by-path/` gives each one a
name by its PCI address.

The kernel marks, for each PCI display device, whether it is the one the firmware showed the boot
on: `boot_vga` in the device's sysfs folder, `1` for that one. Smithay's `primary_gpu`, wlroots and
niri choose their primary GPU this way. On the desktop it is `1` for the RX 9070 XT, which drives
both monitors, and `0` for the integrated GPU. Reading it opens no device.

## Decision

The owner chose, on 2026-12-18, an option of Yuna's over turning the integrated GPU off in the
firmware.

- **`--gpu=NODE`** draws on the GPU whose render node is `NODE`: `/dev/dri/renderD128`, or a
  link to it such as `/dev/dri/by-path/pci-0000:03:00.0-render`. Yuna resolves the links and
  compares the result with each render node EGL lists. It never opens `NODE` itself. Anything
  else, a display device such as `/dev/dri/card1` included, is refused at start, with the render
  nodes EGL lists named.
- **`--gpu` alone** draws on the primary GPU: the first GPU EGL lists whose PCI device has
  `boot_vga` at `1`, or else the first GPU EGL lists.
- **The log names the render node** the renderer drew on, and whether it was asked for or chosen
  as the primary.

## Alternatives considered

- **Turning the integrated GPU off in the firmware**: no code at all. But Yuna would stay wrong on
  any other machine with two GPUs, and the Stage 2b desktop has to choose its GPU anyway.
- **The discrete GPU, by Vulkan's device type**: closer to "the dedicated card". But Yuna draws
  through GLES until M2.8, and Vulkan would have to start just to choose. On a laptop with two
  GPUs it would pick the GPU that does not drive the panel.
- **The GPU with the most video memory**: amdgpu shows it in sysfs, but other drivers show it
  differently or not at all.
- **An environment variable**: hidden from `--help` and from an agent's command line.

## Consequences

- Each of the owner's machines has a single GPU, apart from the desktop, where the primary GPU is
  the RX 9070 XT. On a laptop with two GPUs, `--gpu` alone takes the one the firmware booted on,
  normally the integrated one, and `--gpu=NODE` names the other.
- `yuna-bench` passes `--gpu` alone, so its GPU runs draw on the primary GPU.
- The choice is a pure function of the render nodes and their `boot_vga`, tested without a GPU.
  The tests never use `--gpu` (ADR-0123).
- A path that is not valid UTF-8 is refused as an unknown argument, as every other argument is.

## Validation and reconsideration

`yuna --headless --gpu` was run on the desktop before and after the change: its log named
`renderD129` before, and `renderD128`, the RX 9070 XT, after. `--gpu=` with a render node, a
`by-path` link, a display device and a missing path was run there too. A new decision is proposed
if a machine's primary GPU is not the one Yuna should draw on headless, or when the Vulkan renderer
(M2.8) chooses its device.
