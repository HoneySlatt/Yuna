# Measurements

What the benchmarks and the measurements by hand found, against the budgets of the quality bar in
[`ROADMAP.md`](ROADMAP.md#3-quality-bar). One section per milestone or machine, newest first. A
section names the machine, the build, the command, and the figures with their spread.

Before 2026-12-18, *the high tier* and *the desktop* are the former desktop, a Ryzen 7 5800X and
an RX 6900 XT; from then on, a Ryzen 7 7800X3D and an RX 9070 XT
([ADR-0200](adr/0200-the-high-tier-moves-to-a-ryzen-7-7800x3d-and-an-rx-9070-xt.md)). A time
measured on one is never compared with a time measured on the other.

## M2.12b — The net (2026-12-25)

No budget is touched: Yuna behaves as before. The counts are exact; the times were taken on the
owner's desktop while other sessions worked, and say an order of size alone.

- **WLCS's `main` at `1f68639`, patched** ([ADR-0229](adr/0229-wlcs-its-main-branch-pinned-its-windows-patched-to-wait-for-their-first-configure.md)):
  1,362 tests, where 1.8.1 had 1,225; 345 pass, where 149 did; 88 fail, 207 are unsupported and 722
  skip a protocol Yuna does not offer. Twenty runs of each on GitHub's runner, and twenty on the
  desktop, 32 at a time (2026-12-26, no other program at work, 3 min 54 s), all gave the same
  outcomes.
- **What became of 1.8.1's 1,225**: the 293 that failed are now 128 passes, 99 unsupported, 65
  failures and one gone; of the 149 that passed, 147 still do, and two were renamed upstream and pass
  under their new names. Of the 140 names new to `main`, 70 pass, 23 fail
  ([debt](debt.md#wlcs)), 17 are unsupported and 30 skip.
- **WLCS's build**: 1 min 36 s.
- **A program that reads nothing is cut off** after 42,400 motions of the pointer over it, 57,400 of a
  drag (`input_net.rs`, on the manual clock): 5 to 7 s of an 8,000 Hz mouse.
- **The fuzz target `input`**: about 0.1 s a run, most of it Yuna's start; 8 runs a second on four
  processes. Some 8,000 random sequences of 48 steps, and 3,429 made from the seeds, without the
  sanitizer, found one defect ([debt](debt.md#keyboard-layouts)) and one false alarm of
  `check_popups_and_keyboard`, repaired. On GitHub's runner, 600 s gave about 5,000 runs and no
  crash, and the three targets with their build took 37 min of the job's 60. The checks of what
  programs are told were made stricter after those runs; 4,000 random sequences and 3,761 of the
  fuzzer's passed them since.
- **What the net holds**, tried by changing Smithay's seat and Yuna's input one behaviour at a time,
  some 160 changes: the tests notice each but one, a virtual key whose state is past 1, counted as
  pressed.

## M2.12a — The front (2026-12-25)

On the high tier's desktop (Ryzen 7 7800X3D), Linux 7.3.9, Mesa 26.3.2, release builds, llvmpipe,
outputs of 1920 × 1080 at 60 Hz. **Every time below is disturbed**: other sessions built and tested
throughout, a load average of 45 to 75 on 16 threads. The memory is not a time. The runs on a quiet
machine wait for the owner's go:

```sh
nix develop -c cargo build --release -p yuna --bin yuna --example instances -p yuna-process --bin yuna-init
nix develop -c target/release/examples/instances
```

- **Seats started together**, `instances --phase together --rest 1`, two runs: from the first spawn
  to the last reply of `seat create`, and to every output's first frame, in ms. ADR-0100's budgets are
  100 and 150 for one start.

  | Seats | `yuna mcp`, a seat each: replies | first frames | one `yuna mcp`: replies | first frames |
  |---:|---:|---:|---:|---:|
  | 1 | 161.9, 66.1 | 180.8, 98.8 | 73.2, 95.7 | 109.1, 125.9 |
  | 2 | 82.2, 80.2 | 118.1, 108.8 | 65.1, 67.7 | 103.3, 111.4 |
  | 4 | 96.6, 73.4 | 136.9, 107.0 | 79.1, 68.4 | 124.6, 99.3 |
  | 6 | 139.3, 76.0 | 182.2, 111.5 | 161.8, 69.3 | 210.1, 113.2 |
  | 8 | 306.2, 90.8 | 363.9, 148.4 | 73.9, 93.0 | 117.5, 110.1 |
  | 10 | 96.3, 164.3 | 126.9, 210.2 | 119.8, 75.3 | 163.3, 122.4 |

  A run before them, made while a build of Yuna started beside it, had two outliers, 4,986 ms for two
  seats of one `yuna mcp` and 6,384 ms for four. Neither came back in those two runs nor in 32 more
  starts of 1 to 8 seats, 685 ms the longest: taken as that build's, their cause not proved.
- **Memory at rest**, each seat with Alacritty: 10 seats of one `yuna mcp`, 455.5 MiB of the seats'
  Yunas' own, 45.6 each, and 1.3 of the front's; 10 `yuna mcp`, 495.4 and 10.5. One seat's Yuna
  alone, 74.8 to 85.7 MiB, for a budget of 125: the pages of Mesa's files that several share are no
  one's own.
- **The front**: 0.8 MiB of anonymous memory, 5.0 MiB of `Pss` with no seat, one thread; the compositor
  that each idle `yuna mcp` held before took 24.7 MiB and 34 threads
  ([ADR-0222](adr/0222-yuna-mcp-a-small-front-that-starts-a-yuna-for-each-seat.md)). Its first reply
  comes 1.7 ms after its spawn, median; a call passes through it in 15 to 20 µs; `seat create`
  through it takes 59.8 ms at the least, 57.6 without it.
- **At rest**, 10 s with real applications open (`tests/applications.rs`): no context switch in the
  front nor in the seats' Yunas.
- **Parity**, the script's whole CI tier on the desktop: it holds, every scenario's own instructions a
  frame under the baseline's, once the maps of Yuna's ids are hashed by rustc-hash
  ([ADR-0228](adr/0228-yunas-maps-keyed-by-its-own-ids-hashed-by-rustc-hash.md) has the figures).

## M2.8e — Yuna's drawing off its event loop (2026-12-25)

On the high tier's desktop (Ryzen 7 7800X3D, RX 9070 XT and the processor's own GPU), Linux 7.3.9,
Mesa 26.3.2, governor `powersave`, the GPU's level left to itself. **The machine was quiet**: the
owner had every other session pause; the other programs used 0.2 to 0.6 cores throughout. *Waits* is
`04b2912`, whose loop waits for each frame with Vulkan; *off the loop* is the milestone's code
([ADR-0226](adr/0226-a-frame-is-given-to-the-gpu-and-ended-when-it-is-done.md)).

- **M2.8a2's runs under load again**: SlimeEngine's `window` example, Vulkan on lavapipe, 600 frames
  asked at 240 a second, output of 1920 × 1080 at 240 Hz, compositor, example and four busy
  processes held to four threads, release builds, eight rounds in turn. A frame is late past 6 ms after
  the one before. Medians of the eight, their least and most between brackets:

  | Compositor | Frames a second | Late, of 589 | 99 % under, ms | Its CPU a frame, ms |
  |---|---:|---:|---:|---:|
  | GLES on llvmpipe, the default | 93 (88–107) | 586 (573–589) | 15.7 | 6.33 |
  | Vulkan on lavapipe, waits | 75 (73–85) | 589 (588–589) | 20.1 | 7.69 |
  | Vulkan on lavapipe, off the loop | 89 (79–112) | 586 (582–588) | 18.1 | 7.73 |
  | Vulkan on the GPU, waits | 190 (182–197) | 175 (146–208) | 10.2 | 0.33 |
  | Vulkan on the GPU, off the loop | 196 (188–202) | 146 (123–181) | 10.1 | 0.37 |
  | Weston, pixman | 209 (207–215) | 98 (64–111) | 7.8 | 0.83 |

  Off the loop presents no fewer frames and no more late ones than waiting in 8 rounds of 8 on
  lavapipe, and in 7 of 8 on the GPU, where it costs 0.04 ms more of the processor a frame. It does not
  close the gap with Weston: on the processor, the drawing's own cost decides, as at M2.8a2.
- **Beside a slow program**, `scripts/slow-client.py`, debug builds, 1080p at 60 Hz, 4 s each, one run
  a case. The time of a frame, and how long one held the loop, in ms:

  | Yuna draws on, with Vulkan | the slow program on | waits: median | longest | off the loop: median | longest | the loop held, longest |
  |---|---|---:|---:|---:|---:|---:|
  | RX 9070 XT | the same | 0.7 | 16.1 | 0.6 | 7.1 | 6.9 |
  | the processor's GPU | RX 9070 XT | 1.7 | 19.0 | 1.5 | 7.9 | 7.2 |
  | RX 9070 XT | the processor's GPU | 0.9 | 1.7 | 0.5 | 1.7 | 1.5 |
  | the processor's GPU | the same | 32.7 | 40.9 | 33.0 | 41.2 | 38.7 |

  On one saturated GPU a frame is as late as before, but the loop is held 0.4 ms by the median frame,
  not 33. **One or two frames a run still hold it**, past the 5 ms set as the bound before the
  measures. Traced: 26 to 38 ms, when a window opens or closes on the saturated GPU, in the kernel's
  call that takes the GPU's work (`DRM_IOCTL_AMDGPU_CS`); 7 to 14 ms, once a Yuna, while RADV opens
  its cache of its own shaders on the disk. With GLES, the longest frame held it 75 ms.
- **The lead's floor and margin kept**, 2 and 1 ms. The drawings of ten runs of 1,800 frames, quiet
  and loaded, were replayed under shorter pairs. 1 ms and 1 ms misses as many or more: 6 frames of
  1,778 for 2 in one loaded run on the GPU, 1 for 0 in a quiet one. 1 ms and 0.5 ms shortens the mean
  lead from 3.0 to 1.6 ms on a quiet GPU, and misses 9 and 10 frames for 4 and 2 when loaded. In 2.4 s
  runs, the shorter pairs seemed free.
- **On a quiet machine**, the same example, 1,800 frames, its cores its own, two runs each: 0 late with
  GLES on llvmpipe, 2 and 2 with Vulkan on lavapipe, 0 and 14 on the GPU. By
  its record, Yuna presented late the first two frames of each run, and two more in each on lavapipe;
  the 14 are refreshes for which the example had given nothing yet.
- **ADR-0139's timed parity run** waits for the owner's go: it takes over half an hour. One run on
  `main` serves M2.8d2, M2.8f, M2.14 and this milestone.

## M2.14 — Selections and text (2026-12-25)

No frame, start or memory budget is touched: nothing here runs while a frame is made, and nothing at
rest (the stories end on `assert_rests`).

- **A selection told**, at most: 8 devices of a client, 2 selections, 20 KiB each (16 KiB of MIME
  types and their events' headers), twice a round: 640 KiB, within the 1 MiB a client's buffer
  holds. Computed, and held by `copies_made_at_once_end_no_other_client`.
- **Fuzzing** (`scripts/fuzz.sh 120`, a debug build with the address sanitizer): 1,469,266 messages
  and 194,644 connections, 120 s each, no crash once two defects it found were fixed.
- **`motion`'s heap growth is Mesa's**, not the milestone's. CI refused `54f0953` for it, 2.86 bytes a
  frame, in two passes of three; the other was cut at its 40 minutes. On the owner's desktop the
  code before, `3879939`, gave the same 2.86 and `54f0953` -0.72: DHAT's sites differ by one
  allocation of 352 bytes, `set_rehash` under `_mesa_fence_sync`. The parity script now leaves that
  one out ([debt](debt.md)).
- **ADR-0139's timed parity run** waits for the owner's go, as each milestone's does.

## M2.8d2 — A client's late drawing (2026-12-25)

On the high tier's desktop (Ryzen 7 7800X3D, RX 9070 XT, the processor's own GPU), Linux 7.3.9, Mesa
26.3.2, debug builds. **The times are disturbed**: other sessions built throughout, a load average of
22 to 35. They show what holds a frame, not what one costs.

- **Yuna's frames beside a slow program**, `scripts/slow-client.py`'s: mpv made to work some 70 ms an
  image on the processor's GPU, a few on the RX 9070 XT, with Vulkan, beside an mpv that shares
  memory at 60 images a second; output of 1920 × 1080 at 60 Hz, 4 s each, `1968641` then the
  milestone's code in turn. The time to draw a frame, in ms, and how many were drawn:

  | Yuna draws on | the slow program on | | before: median | longest | frames | after: median | longest | frames |
  |---|---|---|---:|---:|---:|---:|---:|---:|
  | RX 9070 XT | the processor's GPU | Vulkan | 73.3 | 148 | 53 | 1.4 | 6.9 | 239 |
  | | | GLES | 70.7 | 84 | 54 | 2.5 | 15 | 227 |
  | the processor's GPU | the same | Vulkan | 75.5 | 83 | 55 | 32.1 | 41 | 104 |
  | | | GLES | 69.3 | 92 | 57 | 31.6 | 75 | 95 |

  With the slow program on the RX 9070 XT, no frame waited before either: medians of 1.0 to 3.4 ms
  on both sides. The slow program shows as many images before and after. On two
  GPUs, no frame waits for it any more; on one, Yuna's drawing still queues behind the program's, which M2.8e left so
  ([above](#m28e--yunas-drawing-off-its-event-loop-2026-12-25)).
- **Nearly every image of the slow program comes undrawn**: Yuna woke for a fence for 92 to 99 % of the slow program's
  commits.
- **The disk held Yuna's loop**, not a client: with its log on the machine's btrfs disk, full of other
  work, the loop stopped 0.5 to 1 s at a time; in memory, never, before nor after. One frame of 165 ms,
  in 26 runs, was seen waiting for the disk too: Mesa keeps the pipelines it compiles, at their first
  use, in a cache there. Another of 1.3 s was not sampled, and is not explained.
- **RADV and lavapipe alike**, `scripts/compare-devices.py`: no pixel differs, on either GPU. The
  renderer's 41 drawing tests pass on both, those of imports included from now on. On the processor's
  GPU, under load, GTK 4's image differed by a few letters in 8 runs of 36, the wait in place. In 48
  more, each buffer was read when its fence was done, then again: the 7 wrong images came each from a
  buffer already wrong at its fence, which never changed. GTK's or Mesa's fault, not Yuna's.
- **Its cost at each commit**, counted by the parity script on shared memory, the pinned
  baseline then the milestone's code: 112,612 then 112,765 instructions a frame of Yuna's own
  (`partial`), 145,729 then 145,843 (`full`, two commits a frame), the same allocations. The
  milestone's first code, `3a5413b`, cost some 4,200 instructions and three allocations more a
  commit, which CI's `parity` refused.
- **What a dmabuf adds** (one system call a plane if the image is drawn, seven and a wake if not) is
  not timed: left to a quiet machine.
- **`motion`'s heap growth is not Yuna's.** It passed its bound in some runs, at 2.86 to 3.03 bytes a
  frame: Mesa's table of fences (`_mesa_fence_sync`) grew once, by 352 bytes, in the longer run alone.
  The same program, after the same three cycles of warm-up, grew it in one run and not in another.
  CI refused `3a5413b` for it in its own run, and not in the next push's, which measured it again.

## M2.8d — The GPU's buffers with Vulkan (2026-12-25)

On the high tier's desktop (Ryzen 7 7800X3D, RX 9070 XT, the processor's own GPU), Linux 7.3.9, Mesa
26.3.2. **The times are disturbed**: other sessions built throughout, a load average of 40 to 160.

- **RADV and lavapipe alike**, `scripts/compare-devices.py`: `yuna-render`'s 40 drawing tests pass on
  each GPU under Vulkan's validation layer (the 8 of imports return at once there: they need a file
  of memory as a dmabuf, which lavapipe alone reads). Then `gtk4-demo` and mpv, drawn on the GPU,
  shown at 1920 × 1080 and scale 1.5 by a Yuna on lavapipe and by one on the GPU: **no pixel
  differs**, neither on the RX 9070 XT, its buffers in the layout `0x200000000082305`, nor on the
  processor's GPU, GTK's in `0x20000000056bb03`, mpv's drawn by the other GPU, linear. lavapipe read
  them all linear. `vkcube` ran on both; it moves, so was looked at, not compared.
- **A frame waits for what other programs draw in a buffer still imported**, whether it reads it or
  not, on both GPUs. A submission that reads nothing, while another process draws 330 to 380 ms in a
  buffer made for implicit synchronisation: 0.3 to 7 ms with the buffer not imported, 313 to 365 ms
  with it, 0.8 to 3.5 ms once let go. In a buffer made for explicit synchronisation: no wait.
- **An import**, a buffer of 64 MiB, median of 19: 15 to 22 µs, and 4 to 14 µs to let it go.

## M2.8c — Yuna drawing with Vulkan, on the processor (2026-12-24)

`yuna --headless`, built for release at `c33627f`, with `--renderer=gles` then `vulkan`, on Mesa
26.3.2's llvmpipe and lavapipe, on the high tier's desktop (Ryzen 7 7800X3D). **The times are
disturbed**, but for the first pair: other sessions built throughout, a load average of 6 to 67.

- **A frame**, `examples/frame_time.rs`, two `vkcube` that fill the output, each frame drawn whole:

  | Output | | GLES | Vulkan |
  |---|---|---:|---:|
  | 3840 × 2160 at 240 Hz, scale 1.5 | processor time a frame, 4 runs | 55.0–61.7 ms | 62.1–65.6 ms |
  | | drawing, median, the first pair (load 3.4) | 5.3 ms | 7.2 ms |
  | | frames a second, the first pair | 117 | 107 |
  | 1920 × 1080 at 60 Hz, scale 1 | processor time a frame, 8 runs | 14.9–16.8 ms | 16.8–20.0 ms |

  Lavapipe costs 9 % more processor than llvmpipe at 4K, 15 % more at 1080p, on average. At 1080p
  the drawing's median went from 2.9 to 19.6 ms with GLES and from 11.9 to 23.2 with Vulkan, as the
  load did: it compares nothing. Neither holds 240 Hz at 4K. The processor tier's budget is M2.9's.
- **A start**, from the command to the socket printed, 12 each in turn, load 20: median 102 ms with
  GLES (52 to 182), 88 ms with Vulkan (35 to 131), lavapipe's pipelines on disk already.
- **Memory**, one output of 3840 × 2160 at scale 1.5, `/proc/<pid>/smaps_rollup`, in MiB:

  | | GLES, whole | anonymous | Vulkan, whole | anonymous |
  |---|---:|---:|---:|---:|
  | no window | 89.5 | 58.5 | 91.0 | 22.2 |
  | 1 `vkcube` | 98.3 | 66.1 | 102.3 | 22.6 |
  | 2 | 111.8 | 73.1 | 121.3 | 22.8 |
  | both closed | 98.2 | 66.3 | 106.0 | 22.8 |

  Lavapipe keeps its images in shared memory, which the kernel does not call anonymous. A client's
  own buffers count by half, shared with it. Once the windows close, Vulkan keeps 13.5 MiB of
  staging memory, the size of the last large upload ([debt](debt.md#the-vulkan-renderer)).
- **At rest**, 0 ms of processor in 3 s with either, windows shown or closed.
- **An hour of a session**, Vulkan at 1920 × 1080, 60 Hz and scale 1.25: 576 times one of `vkcube`,
  Alacritty, GTK 4's and GTK 3's demos opened, 1 to 4 at once, and killed 8 to 20 s later. None left
  by itself, Yuna logged no warning, held 26 descriptors throughout and stopped cleanly. Its memory
  went between 33 and 91 MiB without growing, 36.5 MiB at the end; the builds beside had part of it
  swapped out, which this does not count.

## M2.8b — The Vulkan renderer, alone (2026-12-24)

`yuna-render` with no compositor, on the high tier's desktop (Ryzen 7 7800X3D, RX 9070 XT, Linux
7.3.9, Mesa 26.3.2, rustc 1.100.1). **Every time below is disturbed**: other sessions built
throughout. The first run of each device had 6 to 8 cores of theirs beside it on average, 13 to 15 at
most, their share of the GPU not read; the second 5 to 8, 12 at most, and 3 to 5 % of the GPU.

- **A frame of 3840 × 2160**, `examples/compose.rs`, one frame at a time, waited for: each case's
  median drawing, by the device's own timestamps, in the two runs. The RX 9070 XT at the level `auto`,
  its clock read between 610 and 1,716 MHz, 500 rounds; the processor's own GPU at 2,200 MHz, 100;
  lavapipe, 30.

  | Case | RX 9070 XT, 8 bits | 10 bits | Its processor's GPU, 8 bits | 10 bits | lavapipe, 8 bits | 10 bits |
  |---|---:|---:|---:|---:|---:|---:|
  | 1 window | 95–117 µs | 102–117 µs | 1.1–1.2 ms | 1.2–1.4 ms | 6.0–10.0 ms | 6.2–10.1 ms |
  | 6 windows | 107–116 µs | 108–116 µs | 1.2–1.3 ms | 1.3–1.4 ms | 6.4–9.5 ms | 6.4–10.9 ms |
  | 15 windows | 112–117 µs | 111–117 µs | 1.2 ms | 1.3 ms | 6.2–9.8 ms | 6.6–11.0 ms |
  | 15 translucent | 138–144 µs | 135–144 µs | 1.8–1.9 ms | 1.8–1.9 ms | 7.4–12.6 ms | 9.3–14.7 ms |
  | 15 drawn smaller, area filter | 200–202 µs | 182–190 µs | 6.6–6.8 ms | 6.6–6.7 ms | 24.2–35.0 ms | 23.5–35.4 ms |
  | 15 drawn larger, bilinear | 84–119 µs | 84–118 µs | 1.3 ms | 1.3 ms | 5.7–9.5 ms | 6.2–11.3 ms |
  | 15 through night light | 182–234 µs | 184–234 µs | 2.6–2.7 ms | 2.7–3.0 ms | 12.8–21.5 ms | 12.8–21.8 ms |
  | 256 × 256 of one window changed | 5–14 µs | 5–14 µs | 11 µs | 14 µs | 307–515 µs | 306–488 µs |

  **`A2B10G10R10` costs the desktop's GPU as much as 8 bits**, within the spread of the runs; its
  processor's GPU up to 12 % more over a whole frame. On lavapipe the load moves a figure by more than the format does,
  up to 25 %: to be timed again at rest. No budget is judged on these, nor M1.9's figures compared:
  another scene, another GPU, another clock.
- **The 99th percentile**: at most 243 µs on the RX 9070 XT, 9.0 ms on the processor's GPU. On lavapipe
  it is the longest of 30, up to 101 ms: the builds beside held its threads.
- **`Renderer::draw`'s time on the processor**: 24 to 45 µs at the median for the RX 9070 XT. Copying
  a whole 4K buffer adds 1.1 ms to it, and 1.2 to 1.3 ms of the GPU's own time.
- **A start**, with the driver's cache on disk warm: the device opened in 42 to 51 ms, the 26
  pipelines of both formats compiled in 3 to 6 ms, 62 ms with the cache empty. On lavapipe, 63 to 66
  and 15 to 23 ms, then each pipeline's first frame 27 to 152 ms, against 6 to 40 for its second;
  with the cache empty, 60 to 300 ms at 640 × 400.
- **Memory**, all nine cases in both formats at once: 678 MB of textures, 668 MB of images drawn into,
  67 MB of transfers.
- **The laptop, the lowest tier, is not measured**: no agent reaches it. It is the owner's run
  ([owner runs](owner-runs.md)).
- **The pixel test**: 2,400 random sequences on lavapipe, 12 processes of 200, each its own seed: each
  frame drawn from its damage is the frame drawn whole, bit for bit, and both follow the model. It
  found a fault of the scene, an opaque region changed alone and not damaged. The closing review drew
  32,243 frames more, of wider scenes, snapshots among them, and found none.
- **That the tests see faults**: of 41 the closing review put in by hand, 25 were caught, 13 passed
  and 3 changed nothing. Tests written since, and the layer's check of what shaders read, catch the
  others but for two kinds: some missing waits, and a frame that fails half way
  ([debt](debt.md#the-vulkan-renderer)). Six put in the code changed after it are caught.
- **The scene's latch** now looks at each entry's opaque region: 12 instructions an entry more, by
  callgrind, 20 repeats a case, built as the parity script builds it. Still, no case is worse than
  the parity baseline, `2546881`: 0.3 to 1.8 % fewer instructions, and 5 more, of 120, when nothing
  changed. A latch allocates nothing. Comparing the rectangles themselves cost 3 to 6 %.

  | Case | Baseline | `8d7e3fb`, before | After |
  |---|---:|---:|---:|
  | `grid-15/commit` | 47,760 | 46,861 | 47,264 |
  | `grid-1500/commit` | 3,533,358 | 3,437,431 | 3,473,471 |
  | `grid-1500/camera` | 7,019,511 | 6,875,500 | 6,908,540 |
  | `strip-10000/column` | 56,467 | 55,524 | 56,202 |
- **The parity script's timed tier was not run**: the machine never rested, and nothing in the `yuna`
  program draws with the crate; the tests alone feed the scene.

## M2.8a2 — Who makes a client late at 240 Hz (2026-12-24)

SlimeEngine's `window` example, Vulkan on lavapipe, one window of 1280 × 720, 600 frames asked at 240
a second, on a headless output of 1920 × 1080 at 240 Hz; on the Ryzen 7 7800X3D, governor
`powersave`. A frame is late when it comes more than 6 ms after the one before. Weston 16 draws
with its pixman renderer, as it did in SlimeEngine's CI. No run was made on the runner itself.

- **Under the same load, the drawing's cost decides.** Yuna, the example and four busy processes
  held to the same four threads, eight rounds in turn, 4,800 frames each; other sessions used 4 to 13
  cores besides, in every round. Yuna `d1b9fe2`, which SlimeEngine pins:

  | Compositor | Late | Rounds, least and most | Its CPU a frame |
  |---|---:|---:|---:|
  | Yuna on llvmpipe | 4,607 (96 %) | 567 to 585 of 600 | 5.8 to 6.2 ms |
  | Yuna on the GPU (`--gpu`) | 2,000 (42 %) | 202 to 347 | 0.31 to 0.41 ms |
  | Weston, pixman | 961 (20 %) | 84 to 242 | 0.74 to 0.84 ms |

  The order is the same in all eight. Yuna on the GPU still doubles Weston's late frames, for less
  CPU: why is not known.
- **On a quiet machine**, the same four threads and no busy process: 13 late of 2,360 for `78826cb`,
  6 of 2,360 for `d1b9fe2`, 3 of 1,770 for Weston. SlimeEngine's runner saw 2.5 to 7.8 %: such a run
  does not show it.
- **Why the drawing counts**: Yuna draws and waits for it on its one event loop, and sends the frame
  callbacks after. The client has the period less Yuna's drawing to make its next frame. 2 ms added
  to the drawing, in a copy, took 54 late frames of 589 to all of them, in one pair of runs.
- **What made each of 108 late frames**, traced in the two least loaded runs, other programs using
  2.4 and 4.9 cores: Yuna's drawing too long, 56; the client's rendering, 36, the example and
  lavapipe not told apart; Yuna woken late or reading the commit late, 9; the client woken late, 7.
- **Not explained**: a few single gaps of 0.1 to 0.8 s in early runs, in Yuna.
- **Not the deadline's lead**, by reading: with a steady lead, the client's time is the period less
  the drawing wherever the deadline lies. No run changed the lead.
- **Sending the callbacks before the drawing does not cure it**: 85 late against 54, in one pair of
  runs. The commit then waits for the loop, still held by the drawing.

## M2.8a — The scene fed and checked (2026-12-24)

Counts, which no load moves, on the high tier's desktop (Ryzen 7 7800X3D, 32 GB, Linux 7.3.9,
rustc 1.100.1), other projects' builds running beside.

- **What the check saw** ([ADR-0205](adr/0205-the-scene-fed-from-each-frame-and-checked-against-smithays.md)):
  every frame of the 633 headless tests, those that run the `yuna` program apart, and of WLCS's
  149, and of 800 more random sequences of requests (`PROPTEST_CASES=200`): no difference left.
  Its first version saw 3,600 more. On the way it found one bug of the scene, a node past the
  device limit squeezed, and several of the feed. By hand, with the check turned on in the `yuna`
  program: the 81 tests of `applications`, `consumers` and `mcp`, and the accessibility job's six
  stories of Chromium, on Wayland and X11, and egui, all pass.
- **The cut at the device limit**: over 60,000 random nodes, 40,830 of them cut, through each turn
  of the buffer and of the view, snapshots and previews, at four scales, each pixel sampled shows
  what the whole node would, no region is told opaque wrongly, and every changed pixel is in the
  damage (the closing review's own test, not kept: 22 s).
- **That it sees faults**: each put in the feed by hand, then tests run. The first four against the
  headless tests without the random ones, stopped at 280 s; the others, which the closing review
  found the first version blind to, against 85 to 86 of them (`surface_state`, `scale`, `outputs`,
  `popups`, `x11_menus`, `traces`, `dmabuf`, and the sequences found before):

  | Fault | Tests failed |
  |---|---:|
  | a surface's damage cut to its left half | 38 |
  | a popup a pixel to the right | 16 |
  | a group's change of opacity not sent | 3 |
  | the groups never restacked | 40 |
  | a new buffer of the same size not told | 8 |
  | every buffer under one name | 27 |
  | every surface told opaque | 42 |
  | a change of the part shown not sent | 2 |
  | a change of turn not sent | 1 |
  | a change of opaque region not sent | 1 |
  | a quarter turn taken the other way round, for the turn | 3 |
  | the same, for the part shown | 1 |
  | an output that went kept in the scene | 1 |
  | a surface's name kept past its life | 5 |
  | a buffer's name kept past its life | 4 |

- **What its first version cost the tests**: with and without it, side by side on a loaded machine,
  342 s against 331 s for 619 headless tests. The program, which leaves it off, pays nothing.
- **The latch's instructions**, a repeat of each case of `crates/yuna-scene/examples/latch.rs`,
  built as the parity script builds it, callgrind at 40 and 20 repeats, the difference over 20.
  Before: `35e003b`; after: a node past the device limit cut with its source, on a path of its own.

  | Case | Before | After |
  |---|---:|---:|
  | grid-15, one surface committed | 47,435 | 46,861 |
  | grid-1500, one surface committed | 3,494,435 | 3,437,431 |
  | grid-1500, the camera moved | 6,932,500 | 6,875,500 |
  | grid-1500, a window opened, one closed | 3,429,406 | 3,372,410 |
  | grid-1500, 1,500 overlapping opaque windows | 3,276,134 | 3,219,130 |
  | strip-10000, the camera moved | 66,396 | 65,784 |

  Some 38 fewer an entry. The first build, which cut the source inside `emit`, cost 36 more an
  entry, and the parity script refused it.
- **Parity** ([ADR-0142](adr/0142-parity-a-pinned-baseline-figures-in-classes-three-verdicts.md))
  against the baseline `2546881`, at `1c40bb1`: `idle` (10 runs) and `operations` (348 runs) hold,
  no figure worse, the latch's instructions 0.8 to 2.9 % fewer. The other scenarios are left to
  CI.
- **The latch's time was not measured at rest: other programs disturbed every run** (0.3 to 7 cores
  busy). Over three runs of 2,000 rounds, a moving camera at 1,500 windows took 394.5 to 398.6 µs
  at the median and 484 to 604 µs at the 99th percentile, past ADR-0133's 417 µs, which it met on
  2026-12-23 (405 µs). Before and after the change, four runs each side by side, medians of 375.9
  to 389.8 and 381.6 to 422.2 µs: no difference to be told from the noise. To time again on a
  quiet machine.

## M2.7c — Snapshots and previews in the scene (2026-12-24)

Counts, which no load moves, but for the latch's time, on the high tier's desktop (Ryzen 7 7800X3D,
32 GB, Linux 7.3.9, rustc 1.100.1).

- **The latch's instructions**, a repeat of each case of `crates/yuna-scene/examples/latch.rs`,
  built and counted as M2.7b's below. Before: `3a2f314`; after: M2.7c's code. No scene of the
  example draws a snapshot or a preview: this is what they cost a desktop without any. Every case
  gave the same digests before and after, and none costs more.

  | Case | 15 windows | 150 | 1,500 | strip of 10,000 |
  |---|---:|---:|---:|---:|
  | nothing changed | 124 → 120 | 124 → 120 | 124 → 120 | 124 → 120 |
  | one surface committed | 47,783 → 47,435 | 364,399 → 360,553 | 3,533,381 → 3,494,435 | 51,229 → 50,870 |
  | the camera moved | 73,601 → 72,827 | 924,019 → 915,942 | 7,013,538 → 6,932,500 | 67,223 → 66,396 |
  | a window opened, one closed | 76,252 → 76,146 | 386,936 → 383,237 | 3,468,120 → 3,429,406 | 85,888 → 85,756 |
  | a column of three resized | 53,087 → 52,769 | 369,732 → 365,891 | 3,538,782 → 3,499,853 | 56,484 → 56,142 |
  | 1,500 overlapping opaque windows | 35,978 → 35,603 | 333,815 → 329,942 | 3,315,107 → 3,276,134 | 3,321,613 → 3,282,643 |
  | a list returned | 41,728 → 41,409 | 358,376 → 354,523 | 3,527,335 → 3,488,382 | 45,197 → 44,843 |

  About 13 instructions fewer an entry, 27 when every entry moves. The first build counted 6.8 %
  more: with the latch's functions made once for the live tree and once for what is drawn through
  a snapshot, the compiler no longer inlined those `emit` calls. `emit` is one function again,
  what a snapshot changes given to it as values; a node's whole opaque region no longer goes
  through an intersection with its own box.
- **Parity**, `parity run --scenario operations` against `2546881`: it holds, no figure worse over
  348 runs, the latch's cases, their allocations and the compositor's operations.
- **The latch's time, disturbed**: `latch --time`, `3a2f314` and M2.7c's code run in turn, 1,500
  windows, in µs. At the quietest, 1,000 rounds each, the other programs using 0.34 and 0.29 cores:
  a commit 228.7 → 229.4 at the median, the camera 382.9 → 377.4. Over eight runs each of 500
  rounds, beside 0.35 to 4.8 cores: a commit 232.6 → 239.6, the camera 389.7 → 390.3, the medians
  of the runs' medians. The 99th percentile judges nothing here: the camera's, 479 → 456 at the
  quietest, passes ADR-0133's 417 before the change as after, where the quiet machine of the
  section below gave 405. That bound is to be timed again on a machine at rest.
- **An entry drawn through a preview** costs some 420 instructions more than one drawn from its own
  place: 4,161 against 3,739 in the latch alone, over 10 latches of a full list, 16,384 entries,
  whose every surface committed (`crates/yuna-scene/examples/bounds.rs`, `one-preview` and
  `one-view`, under callgrind).
- **The snapshots' memory at their bounds**, DHAT's peak of the heap (`At t-gmax`), a release build of
  `crates/yuna-scene/examples/bounds.rs`: `valgrind --tool=dhat target/release/examples/bounds <part>`.

  | Part | Peak |
  |---|---:|
  | `windows`: 16 clients of 2,048 nodes, each surface with a buffer | 18.1 MB |
  | `snapshots`: `windows`, and 131,072 nodes frozen, the clients' bound and Yuna's | 59.1 MB |
  | `nodes`: every node of ADR-0188's bounds | 39.5 MB |
  | `one-view`: `nodes`, and a view with two full lists out | 90.7 MB |
  | `views`: `nodes`, and 16 such views | 418.2 MB |
  | `one-preview`: `one-view`, every entry drawn through a preview | 91.4 MB |
  | `desktop`: 150 windows, one 4K view, one list | 0.66 MB |

  A frozen node takes 313 bytes, 20.5 MB at each bound. A view that draws a full list through
  previews keeps 0.7 MB more, the map of their records.
- **The property tests** with `PROPTEST_CASES=2000`, in release: all
  passed. The reference rasteriser met 2,797 snapshots and 2,749 previews, 168,913 entries drawn
  through them, and compared 8,207 of them with the group they draw, at its place, entry by entry,
  69,174 entries in all. The random batches made 1,397 snapshots inert past a budget of bytes.
  Eighteen errors put into the new code one at a time, in its bounds, its releases, its marks and
  its arithmetic, each failed a test.
- **Allocations**: none in a warm latch and return with a snapshot and a preview shown, in an output,
  two captures and a window's view, the lock flipping, at one and two frames in flight
  (`crates/yuna-scene/tests/allocations.rs`).

## The measures left to the owner's go, on the new desktop (2026-12-23 and 24)

The timed measures that M2.4b to M2.7b left to the owner's go, taken on the owner's go of
2026-12-23. Machine: the high tier's new desktop
([ADR-0200](adr/0200-the-high-tier-moves-to-a-ryzen-7-7800x3d-and-an-rx-9070-xt.md)), Ryzen 7
7800X3D (16 threads), 32 GB, RX 9070 XT on amdgpu, Linux 7.3.9, Mesa 26.3.2, rustc 1.100.1. One
measure at a time, with the other programs' load read beside it or before and after it. Release
builds of `9d5fb12` for the parity script, of `c23034b` for the others, whose code under measure is
`9d5fb12`'s.

### The parity script's timed tier

The head, `9d5fb12`, against the pinned baseline, `2546881`, 182 runs (seed
`1798059418720310409`), inside `agent-headless`. That sandbox was given `--net`: its cache folder
is a throwaway, so the trees' `nix develop` fetched their flake inputs again, and fails without the
network. The network moves none of the figures. The other programs used 0.04 cores on average
before the timed runs, and 0.03 over the soak. **Parity holds**: no figure is worse, no pair was
dropped.

```sh
nix develop .#parity -c cargo run --release -p yuna-bench -- parity run --tier ci --scenario idle \
  --head HEAD --before HEAD --work target/parity/work-timed-20261223   # the builds, with the network
nix develop .#parity -c agent-headless --net -- target/release/yuna-bench parity run --tier timed \
  --head HEAD --before HEAD --work target/parity/work-timed-20261223
```

| Figure | Base | Head | Head / base, 95 % bounds | Allowed |
|---|---:|---:|---|---:|
| partial: a frame's drawing time, µs | 141 | 140 | −0.78 % (−1.53 to −0.03) | +6.5 % |
| partial: CPU time a frame, µs | 619 | 616 | +0.18 % (−0.80 to +1.16) | +4.0 % |
| scaled: a frame's drawing time, µs | 187 | 186 | −0.56 % (−1.64 to +0.52) | +5.0 % |
| scaled: CPU time a frame, µs | 1,280 | 1,279 | −0.19 % (−0.87 to +0.50) | +6.0 % |
| full-4k: a frame's drawing time, µs (recorded) | 4,928 | 4,938 | +0.49 % (−0.66 to +1.65) | — |
| full-4k: CPU time a frame, µs (recorded) | 56,260 | 56,586 | +0.70 % (−0.48 to +1.89) | — |
| start-1080p: `seat create`'s reply, ms | 71.28 | 71.01 | +0.56 % (−0.22 to +1.34) | +11.0 % |
| start-1080p: first frame, ms | 98.93 | 98.31 | +0.23 % (−0.47 to +0.93) | +9.0 % |
| start-4k: `seat create`'s reply, ms | 73.52 | 75.69 | +0.66 % (−0.39 to +1.71) | +11.5 % |
| start-4k: first frame, ms | 90.66 | 92.81 | +0.52 % (−0.44 to +1.50) | +10.5 % |
| soak: `Pss_Anon` growth, KiB a minute | 0.00 | 0.00 | — | ≤ 4.00 |

ADR-0100's budgets, on the head's 20 starts on an empty `TMPDIR`: `seat create`'s reply 69.6 ms at
the longest at 1080p and 74.5 ms at 4K, within 100; the first frame 93.0 and 93.7 ms, within 150.
The soak held 10 instances a side for 600 s: neither side's memory moved.

### The scene's latch, timed

[ADR-0189](adr/0189-the-latch-measured-ordered-groups-counts-at-each-push-timed-on-the-owners-go.md)'s
timed run: `crates/yuna-scene/examples/latch.rs --time 2000`, 2,000 rounds of its 28 cases,
interleaved, in 4.0 s. The latch alone, then the whole repeat (the batch written and applied, the
latch, the list returned), in µs; the other programs used 0.09 cores on average, 0.22 at most.

| Case | Latch: median | 99th | Longest | Whole: median | 99th |
|---|---:|---:|---:|---:|---:|
| grid-15, a commit | 3.1 | 4.3 | 14.9 | 3.4 | 4.6 |
| grid-15, the camera | 4.5 | 6.3 | 17.9 | 4.7 | 6.5 |
| grid-150, a commit | 23.6 | 28.9 | 82.4 | 24.5 | 29.9 |
| grid-150, the camera | 47.4 | 53.8 | 124.5 | 48.3 | 54.8 |
| grid-1500, nothing changed | 0.0 | 0.0 | 0.1 | 0.1 | 0.1 |
| grid-1500, a commit | 227.5 | 246.4 | 681.9 | 234.4 | 253.3 |
| grid-1500, the camera | 386.3 | 405.0 | 844.4 | 393.3 | 411.8 |
| grid-1500, a window opened, one closed | 215.2 | 233.7 | 671.3 | 223.4 | 242.7 |
| grid-1500, a column resized | 227.0 | 246.2 | 659.8 | 234.5 | 253.8 |
| grid-1500, 1,500 overlapping | 217.4 | 233.9 | 631.2 | 217.6 | 234.1 |
| grid-1500, a list returned | 227.3 | 241.7 | 652.0 | 234.4 | 248.9 |
| strip-10000, a commit | 3.8 | 4.7 | 14.3 | 4.1 | 5.2 |
| strip-10000, the camera | 4.4 | 5.4 | 14.1 | 4.7 | 5.9 |
| strip-10000, 1,500 overlapping | 216.8 | 232.1 | 283.6 | 217.0 | 232.3 |

- **ADR-0133's 417 µs at 1,500 drawn windows is met** at the median and the 99th percentile in
  every case. A moving camera, every drawn node damaged, is the closest: 405.0 µs at the 99th
  percentile, 97 % of the bound. The longest repeat of each case at 1,500 windows, 631 to 844 µs,
  is one repeat in 2,000.
- The strip of 10,000 windows latches as the grid of 15 does, but for `overlap`, which draws 1,500
  windows on it.

### The scene's latch with rounded windows, counted

M2.8f, `crates/yuna-scene/examples/latch.rs`, instructions a repeat under callgrind, which load does
not move, counted as the parity job does: 20 repeats taken from 40, the digest left out. In the
`rounded` scenes each window has corners of 12 units, its subsurface over one of them, so that all
are drawn apart
([ADR-0217](adr/0217-a-group-faded-or-rounded-one-picture-an-image-only-where-its-layers-overlap.md)).
No time was taken.

| Case | 15 square | 15 rounded | 1,500 square | 1,500 rounded |
|---|---:|---:|---:|---:|
| Nothing changed | 124 | 124 | 124 | 124 |
| A commit | 47,513 | 84,686 | 3,494,510 | 7,310,255 |
| The camera | 73,466 | 161,786 | 6,989,627 | 13,596,172 |

Windows neither faded nor rounded pay for the look at whether they are: over the job's cases but the
one where nothing changed, 0.3 to 1.4 % more instructions than the commit before, and no
allocation.

### `events_look`, in a release build

`crates/yuna/examples/events_look.rs`, 1,000 rounds of each case, the machine's load average 0.74
before and after. Each round's build of what changed, in µs:

| Windows | Nothing changed: median | 99th | A frame: median | 99th | A title: median | 99th | Longest |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 100 | 0.1 | 0.1 | 0.1 | 0.1 | 1.0 | 2.6 | 5.5 |
| 1,000 | 0.1 | 0.1 | 0.1 | 0.1 | 1.0 | 1.1 | 3.8 |
| 2,000 | 0.1 | 0.1 | 0.1 | 0.1 | 1.1 | 1.2 | 4.2 |

A title changed costs about 1 µs at any count: the cost follows what changed, not how many windows
there are.

### The queue's worst cases at the bounds

`crates/yuna-surfaces/examples/queue.rs --time-bounds 20`: each case set up afresh, then the one
call timed, in ms; the other programs used 0.02 cores.

| Case | Median | 99th | Longest |
|---|---:|---:|---:|
| A client gone, its 4,096 surfaces each holding 32 updates | 4.10 | 4.70 | 4.70 |
| A window destroyed, its held updates reaching 1,023 children's full queues | 3.84 | 3.88 | 3.88 |

Both take about a frame at 240 Hz, 4.17 ms, on the state thread, where they will run once M2.16
wires the store ([debt](debt.md#the-headless-compositor)).

### A seat's first `spawn`

`crates/yuna/examples/instances.rs --phase spawn`: 20 `yuna mcp` on llvmpipe, a seat each, then two
`spawn start` of `sleep infinity`, each timed from its call to its reply. Every seat got
`namespace` containment. The other programs used 0.06 cores.

| Spawn | Median | Longest |
|---|---:|---:|
| The first: the seat's namespaces made, its init started | 4.5 ms | 4.9 ms |
| The second | 1.2 ms | 1.4 ms |

The namespaces and the init cost about 3.3 ms, once a seat, at its first `spawn`, outside
`seat create`'s 100 ms, where
[ADR-0174](adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md) put them. The
lowest tier is not measured.

### The layout, timed

`crates/yuna-layout/examples/timing.rs`, three runs, the machine's load average 0.78 before and 0.91
after. "Float, then tile" at 100 windows, the operation closest to
[ADR-0111](adr/0111-the-layout-models-shape-plain-ids-a-branch-per-seat-asked-and-committed-sizes.md)'s
25 µs, at the 99th percentile: 12.24, 13.66 and 12.42 µs in the scrolling layout, 16.43, 15.67 and
16.48 µs in dwindle. **Met**, as by every other operation at 100 windows.

```sh
nix develop -c cargo build --release -p yuna-layout --example timing
target/release/examples/timing
```

### The rivals headless, at equal work

The bench of [M1.9](#m19--the-rivals-headless-at-equal-work-2026-11-16), its command unchanged, on
Yuna `c23034b` (the tree held changes to documents alone): 189 cases, three runs of each in a
random order (seed `1798060810941268948`), from 21:20 UTC on 2026-12-23 to 00:27 the next day. No
case failed, and none passed the bench's mark for a disturbed run, 2 cores or 10 % of the GPU on
average; the highest were 1.2 cores and 9.9 %. **The GPU's level was `auto`**, where M1.9's was
`high`. Versions: sway 1.12, dwl 0.9, mango 0.19.4, Umbriel 0.1.0, Hyprland 0.57.2, KWin 6.8.4,
Mutter 51.1. niri has no headless mode and was not measured. Each figure is the lowest and highest
of three runs.

**A game**, mpv fullscreen at 240 frames a second:

| Compositor | Frames a second | CPU a frame, µs | GPU a frame, µs |
|---|---:|---:|---:|
| Yuna | 240 | 132–157 | 114–291 |
| Umbriel | 243–244 | 161–166 | 194–454 |
| Hyprland | 239–240 | 179–185 | 268–305 |
| KWin | 240 | 451–468 | 124–138 |
| Mutter (two runs) | 240 | 210–250 | 218–293 |
| sway | 244–245 | 119–135 | 238–451 |
| sway on Vulkan | 231–240 | 204–369 | 282–323 |
| dwl | 245 | 124–125 | 192–461 |
| mango | 244–245 | 128–132 | 169–385 |

- **CPU: Yuna costs the least of the peers in features**, each of its runs below Umbriel's lowest,
  161 µs.
- **GPU: these figures rank nothing.** One compositor's runs differ by up to 2.6 times. They split
  by what else drew: for the seven compositors that had both kinds of run, every run where other
  programs used under 0.1 % of the GPU cost more than every run where they used 0.7 % or more.
  Yuna: 291 µs alone, 114 and 126 µs beside others. The shader clock, read each second, stayed
  between 1,669 and 1,714 MHz in every run that drew, so it does not explain the split. KWin's
  three runs, all alone, gave 124 to 138 µs, under half of Yuna's one run alone. The cause was
  found on 2026-12-25: the kernel's counter grows when the GPU has a pause between two frames
  ([below](#a-game-again-the-gpu-kept-awake-2026-12-25)).
- One of Mutter's three runs showed no frame: mpv, fullscreen, stayed idle for the 10 s. The bench
  did not mark it as failed. Its cause was not looked for; the table leaves the run out.

**Memory at rest**, in MiB, as M1.9 counts it; the growth a window from 1 to 150 windows is the
means' difference over 149, with the range over every pair of runs in brackets for Yuna and
Hyprland:

| Compositor | Process: 1 / 15 / 150 windows | A window | GPU: 1 / 15 / 150 windows | A window |
|---|---|---:|---|---:|
| Yuna | 84.1 / 84.2–84.4 / 85.8–85.9 | 0.0119 (0.0115–0.0123) | 89.8 / 121 / 121 | 0.21 |
| Umbriel | 99.6–99.8 / 99.7–99.8 / 102–103 | 0.0195 | 140 / 379 / 2,531 | 16.0 |
| Hyprland | 129 / 129 / 129–130 | 0.0021 (0.0011–0.0034) | 464–466 / 1,190–1,192 / 771–773 | 2.06 |
| KWin | 228–230 / 229–231 / 235–237 | 0.050 | 74.1 / 132 / 538 | 3.11 |
| Mutter | 110 / 112 / 115–116 | 0.035 | 124 / 181 / 590–592 | 3.14 |
| sway | 91.4–91.5 / 91.6–91.8 / 95.1–95.2 | 0.025 | 180 / 278–281 / 894 | 4.79 |
| sway on Vulkan | 82.4 / 82.6–82.8 / 85.6 | 0.022 | 271 / 364 / 1,419 | 7.70 |
| dwl | 83.8–84.1 / 85.3–85.4 / 87.9–88.0 | 0.027 | 178 / 213–217 / 664–671 | 3.28 |
| mango | 93.2–93.5 / 94.0–94.5 / 99.2–100 | 0.044 | 746 / 780 / 1,361 | 4.13 |

- **Yuna's process and its GPU memory at 15 windows are the least of the peers in features**: 84 MiB
  against Umbriel's 99.7, and 121 MiB against KWin's 132. Its GPU memory's growth is the least of
  all.
- **The process's growth a window misses Hyprland's**, 0.0119 MiB against 0.0021, the ranges now
  apart. It was 0.0087 at M1.9; what raised it is not looked for ([debt](debt.md)).
- The clients' buffers Yuna holds mapped: 15.2 MiB at 1 window, 30.4 at 15 and at 150; KWin and
  Mutter 2.6, 39.6 and 396; the others none.

**At rest**, still windows: Yuna, sway, sway on Vulkan and dwl used no CPU time and never woke.
Hyprland woke 3.5 to 3.6 times a second, Umbriel 10.1; mango 0.03, but 12.5 at 150 windows, with
71 to 73 ms of CPU a second. No GPU time but mango's at 150 windows, 0.5 ms a second.

**Pacing**: no presentation more than 1.5 periods after the last, for any. Yuna and KWin present at
4,166 µs, at the median and the 99th percentile.

**A film**, 24 frames a second for 10 s: every compositor showed its 240 frames, none dropped or
delayed.

**Motion**: eight actions, no comparison of frames across backends; Yuna and Mutter take no outside
command and were not run.

**Start**, polled every 50 ms, the lowest, median and highest of 18 or 21 starts, in ms: Yuna 60,
71, 71; dwl 66, 76, 76; sway on Vulkan 81, 86, 91; sway 76, 116, 127; mango 116, 126, 126; Mutter
126, 191, 192; Umbriel 181, 236, 236; KWin 237, 247, 292; Hyprland with its parent 321, 331, 392.

Against [ADR-0077](adr/0077-the-budgets-of-a-frame-memory-and-rest-set-from-the-rivals.md)'s rule,
at most the best peer's lowest run the same day: the CPU a frame, the process's memory and the
GPU's memory and its growth are met; the process's growth is missed; the GPU a frame is not judged.
The budgets' figures are since [ADR-0209](adr/0209-the-budgets-of-a-frame-and-memory-on-the-new-high-tier-a-game-measured-with-the-gpu-kept-awake.md)'s. The run file is kept locally with
the bench's others.

### A game again, the GPU kept awake (2026-12-25)

The bench's `game` scenario alone, Yuna `e2d9231` drawing with GLES, its default, the GPU's level
`high`, the versions of 2026-12-23: 27 cases twice, from 23:06 UTC on 2026-12-24, then from 23:21
with a small load beside. Each figure is the lowest and highest of three runs.

**Alone, the level `high` was not enough** (seed `1798153591743920577`): the GPU's time a frame
went from 283 to 323 µs for Yuna and from 319 to 444 µs for Umbriel, against KWin's 119 to 133 µs.
For sway, dwl and mango, the compositor and mpv together were counted 27 to 30 % of the GPU's time,
where the card said it was busy 19 to 20 %.

**The cause: a pause between two frames makes the kernel's counter grow.** `drm-engine-gfx`
([ADR-0030](adr/0030-a-frames-gpu-time-from-the-kernel.md)) runs from the moment a job is handed to
the GPU's queue to its end (`amdgpu_ctx_fence_time`, Linux 7.3.9), not from its first
instruction. `yuna-render`'s example `compose`, patched to read the counter beside the GPU's own
timestamps, drew one 4K window:

| How | Timestamps, µs a frame | Kernel, µs a frame |
|---|---:|---:|
| One frame after another | 87–95 | 117–128 |
| A pause of 3.8 ms before each | 83 | 217–219 |
| The same pause, another program drawing a little every 0.6 ms | 84–85 | 115–116 |

- So a pause adds about 135 µs, where frames in a row add about 30. That it is the GPU waking up is
  inferred, not observed. Work queued behind another program's did not make the counter grow.
- It explains 2026-12-23: the cheap runs were those where another program used the GPU a little.

**The GPU kept awake** (seed `1798154492776162361`), by `compose` changing 256 × 256 pixels, then
pausing 0.6 ms, the same beside every case: 6.2 to 6.4 % of the GPU, under the bench's 10 % for a
disturbed run.

| Compositor | Frames a second | CPU a frame, µs | GPU a frame, µs |
|---|---:|---:|---:|
| Yuna | 240 | 128–132 | 74–76 |
| Umbriel | 243–244 | 157–158 | 77–79 |
| Hyprland | 239–240 | 173–176 | 160–162 |
| KWin | 240 | 198–201 | 120–122 |
| Mutter (one run, 164 frames a second) | 164 | 212 | 210 |
| sway | 244–245 | 116–118 | 76–78 |
| sway on Vulkan | 244–245 | 120–123 | 219–236 |
| dwl | 245 | 115–117 | 77–78 |
| mango | 244–245 | 123–125 | 77–79 |

- **Yuna costs the least of the peers in features, on both**: each of its runs is below the best
  peer's lowest, Umbriel's 157 and 77 µs. On the GPU the two are 1 µs apart at the nearest, too
  near to call Yuna's lead more than a tie.
- KWin's CPU a frame fell from 416–461 µs to 198–201, and sway on Vulkan's from 333–369 to 120–123:
  the pause weighs on their processor time too. Yuna's did not move much, 130–138 before.
- Two of Mutter's three runs failed, its clip not starting, and the third lost frames; alone, two
  of three ran at 54 and 67 frames a second. The cause was not looked for: Mutter is not a peer
  the budgets are set from.
- `compose` was patched by hand for this. The bench now starts a like load itself, `keep_awake`
  ([ADR-0209](adr/0209-the-budgets-of-a-frame-and-memory-on-the-new-high-tier-a-game-measured-with-the-gpu-kept-awake.md)).

**At `profile_peak`**, Yuna `d93978a`, the same code: 27 cases without the load, from 00:02 UTC on
2026-12-25 (seed `1798156972824226083`), then with the bench's own, from 00:13 (seed
`1798157591024969129`). During the second series the level went back to `high`: 14 good cases came
before, 12 after, and one of Mutter's failed. The clock stayed between 2,341 and 2,374 MHz in both.

| Compositor | GPU a frame alone, µs | With the load, µs | CPU a frame with it, µs |
|---|---:|---:|---:|
| Yuna | 275–309 | 74; at `high`, 75 | 129; at `high`, 131–133 |
| Umbriel | 377–427 | 77; at `high`, 77–79 | 157; at `high`, 155–157 |
| Hyprland | 345–374 | 159–162; at `high`, 159 | 176–180; at `high`, 175 |
| KWin | 114–116 | 114–115 | 197–202 |

- **A still clock is not enough**: without the load, the figures rank nothing at `profile_peak`
  either.
- **With the load, the level hardly counts**, but for the power: about 153 W at `profile_peak`, 67 W
  at `high`.

## M2.7b — Captures, the lock and cursors in the scene (2026-12-14)

Counts alone, which no load moves: no time was measured; the latch's timed run still waits for
the owner's go ([ADR-0189](adr/0189-the-latch-measured-ordered-groups-counts-at-each-push-timed-on-the-owners-go.md)).
On the Steam Deck (4 cores, 16 GiB).

- **The latch's instructions**, a repeat of each case of `crates/yuna-scene/examples/latch.rs`,
  the whole case, built and counted as the parity job does: one codegen unit, line tables,
  callgrind at 40 and 20 repeats, the difference over 20, `latch::uncounted` toggled off. Before:
  `9683372`, whose `yuna-scene` is the pinned baseline's; after: M2.7b's code. Both trees counted
  from paths of the same length, which moves a few cases by up to 40 instructions. Every case gave
  the same digests before and after. The parity threshold is 0.1 % or 100 instructions, whichever
  is more; the most any case uses is 41 % of it.

  | Case | 15 windows | 150 | 1,500 | strip of 10,000 |
  |---|---:|---:|---:|---:|
  | nothing changed | 115 → 124 | 115 → 124 | 115 → 124 | 115 → 124 |
  | one surface committed | 47,760 → 47,782 | 364,376 → 364,398 | 3,533,358 → 3,533,380 | 51,194 → 51,228 |
  | the camera moved | 73,634 → 73,600 | 924,592 → 924,018 | 7,019,511 → 7,013,537 | 67,260 → 67,222 |
  | a window opened, one closed | 76,229 → 76,251 | 386,907 → 386,935 | 3,468,097 → 3,468,119 | 85,865 → 85,887 |
  | a column of three resized | 53,058 → 53,086 | 369,703 → 369,731 | 3,538,753 → 3,538,781 | 56,467 → 56,483 |
  | 1,500 overlapping opaque windows | 35,937 → 35,978 | 333,774 → 333,815 | 3,315,066 → 3,315,107 | 3,321,572 → 3,321,613 |
  | a list returned | 41,706 → 41,727 | 358,342 → 358,375 | 3,527,301 → 3,527,334 | 45,175 → 45,196 |

  About 25 instructions more a latch, the root's ancestors read included; 2 fewer an entry when
  every entry moves (the camera), from where the compiler keeps the latch's values.
  The first build counted 1.35 to 3.17 % more: helpers that `emit` shares with a capture's blank
  were no longer inlined. Counting with the release profile's default sixteen codegen units, as
  first done, showed 0.4 to 1.3 % fewer: only the parity job's build is a reference.
- **The reference rasteriser's property test**, extended with never-captured and cursor marks, the
  lock, and a capture beside the output, copying it: with `PROPTEST_CASES=2000` in release, all
  passed, reaching 2,217 blanks, 3,593 lists latched locked and 8,306 copies whose image was
  compared with the output's frame it names.
- **Allocations**: none in a warm latch and return of an output, a blanking capture, a copying
  capture and a window's view, the lock flipping, at one and two frames in flight
  (`crates/yuna-scene/tests/allocations.rs`).

## M2.7a — The scene's core, alone (2026-12-14)

Counts alone, which no load moves: no time was measured; the timed latch waits for the owner's
go ([ADR-0189](adr/0189-the-latch-measured-ordered-groups-counts-at-each-push-timed-on-the-owners-go.md)).
On the Steam Deck (4 cores, 16 GiB), standing in for the desktop.

- **The scene's memory at ADR-0188's bounds**, DHAT's peak of the heap (`At t-gmax`), a release
  build of `crates/yuna-scene/examples/bounds.rs` at the commit that counts the latch's whole case:
  `valgrind --tool=dhat target/release/examples/bounds <part>`.

  | Part | Peak | ADR-0188's estimate |
  |---|---|---|
  | `empty`: the root alone | 8.6 KB | |
  | `desktop`: 150 windows of a group, a surface and a subsurface, one 4K view at 1.5, one list | 0.64 MB | a few hundred KiB |
  | `nodes`: 65,536 clients' nodes and Yuna's 4,096, each surface with a buffer | 38.3 MB | about 11 MiB |
  | `one-view`: `nodes`, and a view with two lists of 16,384 entries out, its ages full | 88.6 MB | |
  | `views`: `nodes`, and 16 such views | 416.1 MB | about 96 MiB |

  The peaks hold the caller's batch of 69,632 operations (7 MB) and the batch's check's scratch
  (5 MB). A full list takes about 10 MB in the vectors the latch fills, about 640 bytes an entry,
  where ADR-0188 estimated 2 MiB at 128 bytes an entry. The usual desktop stays at a few hundred
  KB, within the quality bar's 0.0063 MiB a window; at every bound together the scene takes about
  a tenth of the lowest tier's 4 GiB. Before the latch's rewrite below: 38.0, 87.4 and 407.2 MB.
- **The latch's instructions**, a repeat of each case of `crates/yuna-scene/examples/latch.rs`,
  the whole case counted (the batch written and applied, the latch, the list's return;
  [ADR-0194](adr/0194-the-latchs-counts-the-whole-case-in-instructions-the-latch-alone-in-allocations.md)),
  by the parity script's callgrind runs at 20 and 40 repeats. Before: the scene as first built,
  each window's surface at its corner; after: its rewrite and the closing review's fixes, each
  window's root surface marked and at an offset of 3 by 2 units, a toolkit's shadow, placed by
  ADR-0187's rule (about 210 instructions a drawn window more than an unmarked surface at its
  corner). No case allocates in its latch or its return.

  | Case | 15 windows | 150 | 1,500 | strip of 10,000 |
  |---|---:|---:|---:|---:|
  | nothing changed | 115 → 115 | 115 → 115 | 115 → 115 | 115 → 115 |
  | one surface committed | 60,986 → 47,760 | 734,421 → 364,376 | 8,762,387 → 3,533,358 | 130,604 → 51,194 |
  | the camera moved | 201,421 → 73,634 | 17,215,728 → 924,592 | 177,940,160 → 7,019,512 | 310,592 → 67,260 |
  | a window opened, one closed | 151,602 → 76,230 | 554,309 → 386,908 | 4,515,134 → 3,468,097 | 531,650 → 85,865 |
  | a column of three resized | 74,904 → 53,058 | 767,830 → 369,704 | 8,795,752 → 3,538,754 | 144,908 → 56,468 |
  | 1,500 overlapping opaque windows | 45,735 → 35,937 | 431,244 → 333,774 | 4,326,325 → 3,315,066 | 4,384,779 → 3,321,572 |
  | a list returned | 53,394 → 41,706 | 726,842 → 358,342 | 8,754,808 → 3,527,301 | 123,018 → 45,175 |

  ADR-0189's strip check, the strip over the scene of 15, whole case: 0.91 to 1.13 after; 2.14,
  3.51 and 2.30 before, on `commit`, `open-close` and `return`. Not in proportion to what
  changed: a latch walks every node its view shows ([debt](debt.md#the-scene)). Its time at 1,500
  drawn windows, against ADR-0133's 417 µs, waits for the owner's go.
- **The parity script's CI tier** judged each move into `yuna-types` and `yuna-colour` at its own
  push, on GitHub's runner, CI's `parity` job: every figure no worse at `dad2979`, `Scale` in
  120ths (run 49202630735); `62f9973`, `FrameId` (run 49206750521); `7b1b680`, the spaces' types
  (run 49209385507); `a7b1e1e`, the image description moved (run 49213293976); `870f4f3`, the
  final steps (run 49216306578); and `783c1b6`, the held captures (run 49219128497).
- **The held captures** of today's placement at 1.25 and 1.5: the six PNGs came out
  byte-identical over seven rewrites, with llvmpipe's default threads and with 0, 1 and 4.
- **The reference rasteriser's property test** reached, in 256 cases, 64 runs on a 160 × 90 view,
  131 with two frames in flight, 641 lists returned out of order, 1,090 ages at their 32
  rectangles, 84 nodes made inert, and 23 entries a billion pixels or more across; with
  `PROPTEST_CASES=2000` in release, all passed.
## M2.18d — The buses at rest with every toolkit (2026-12-14)

The rest budget of [ADR-0190](adr/0190-accessibility-a-session-bus-beside-each-seats-chromium-woken-nothing-awake-at-rest.md)
with Chromium and egui on the buses and a program that owes calls: a count of context switches,
not a time, read as in M2.18c's section below. `yuna mcp`, debug build of the M2.18d work on
`2291194`, uncommitted, on the owner's second machine (AMD Custom APU 0932, 8 threads, Linux
7.3.5-valve1), in the shell `.#accessibility`: Chromium 159.0.8154.58, uwui's egui hello world
(egui 0.37.0, AccessKit 0.24.1), GTK 4.24.1, GTK 3.24.52 and Qt 6.12.0. The test
`yuna_and_the_buses_rest_with_chromium_egui_and_a_stopped_program` (`crates/yuna/tests/mcp.rs`,
run by `scripts/accessibility.sh`, each application's root woken at its embedding as ADR-0196
decides) starts a Qt program, reads it and stops it (`spawn freeze`),
then starts GTK 4's and GTK 3's demos, Qt's `qml`, egui and Chromium on one seat with
`accessibility: true`, reads each one's button, and walks all six once: the stopped program
does not answer within its 3 s, its calls left stuck.

| What | Walk | Yuna over 30 s | Accessibility bus | Session bus |
|---|---|---|---|---|
| GTK 4, GTK 3, Qt, egui, Chromium and a stopped Qt program | 475 nodes, one call | 0 context switches (2,080 → 2,080) | 0 (559 → 559) | 0 (102 → 102) |

- Load: not read during the run; other sessions built and tested beside it, the load average
  between 6 and 15 that hour. A process at rest does not switch context under load: nothing here
  is a time. An earlier run, with Chromium woken by a walk, counted 0 too.
- It replaces M2.18c's row run by hand with egui, `yuna_and_the_buses_rest_with_egui_on_them`,
  removed: the accessibility job runs this one at each push.
- Not measured: a walk's time, and how many nodes a walk reads within an application's 3 s
  ([debt](debt.md#accessibility)).

## M2.18c — The buses at rest (2026-12-14)

Whether anything runs in Yuna or in a seat's two buses once a walk is answered, with no reply
timeout on either bus
([ADR-0190](adr/0190-accessibility-a-session-bus-beside-each-seats-chromium-woken-nothing-awake-at-rest.md)).
A count of context switches, not a time. `yuna mcp`, debug build of the M2.18c work on
`b157a7b`, uncommitted, on the owner's second machine (AMD Custom APU 0932, 8 threads, Linux
7.3.5-valve1), dbus 1.16.4, GTK 4.24.1, GTK 3.24.52 and Qt 6.12.0 of the shell, on llvmpipe and
lavapipe. The test `yuna_and_the_bus_rest_once_a_tree_is_read` (`crates/yuna/tests/mcp.rs`)
starts `gtk4-demo --run=dialog`, `gtk3-demo --run=dialog` on Wayland and Qt's `qml` with
`accessibility: true` on one seat, finds each one's button, then walks all three once; from 1 s
after that walk's answer, it reads the context switches of every thread of Yuna and of each
daemon, `/proc/<pid>/task/*/status`, before and after 30 s.

| What | Walk | Yuna over 30 s | Accessibility bus | Session bus |
|---|---|---|---|---|
| GTK 4, GTK 3 and Qt on one seat | 237 nodes, one call | 0 context switches (1,658 → 1,658) | 0 (463 → 463) | 0 (44 → 44) |
| The same and egui's hello world, by hand | 242 nodes, one call | 0 (1,732 → 1,732) | 0 (347 → 347) | 0 (51 → 51) |

- M1.11 waited 6 s of quiet before counting, past the reply timeout's wake
  ([M1.11](#m111-accessibility-at-rest-2026-11-18)); with no reply timeout, counting from 1 s
  finds none.
- Load: the one-minute load average, read from `/proc/loadavg`, was 2.51 before the run and 1.52
  after it: other work ran beside it. A process at rest does not switch context under load:
  nothing here is a time.
- egui's row is `yuna_and_the_buses_rest_with_egui_on_them`, `#[ignore]`, run by hand with uwui's
  egui hello world built apart (one-minute load average 4.67 just before): AccessKit's tree,
  still, wakes nothing.
- Not measured: Chromium on the buses (M2.18d's job, ADR-0192); a seat at rest with a program
  stopped while it owes calls; a walk's time.

## M2.18b — Replies in bytes (2026-12-14)

Sizes alone, in bytes, which no load moves: no time was measured. Built from the worst inputs
each tool's bounds allow, by the tests named, in a debug build at commit `e5c3898`, on the owner's
second machine. A *line* is a whole JSON-RPC reply with its newline; a *text block* what the
result's JSON costs in it ([ADR-0179](adr/0179-replies-bounded-in-bytes-reserved-at-a-calls-start.md)).

| Reply | Before | After | Test |
|---|---|---|---|
| `spawn log`, 1 MiB of `\x1b[31m` | 13,631,866 (given twice) | 1,048,702 line; 476,555 raw bytes, read on from `to` | `a_logs_reads_stay_within_1_mib_and_read_on_from_to` |
| `spawn log`, 1 MiB with invalid UTF-8 | — | 1,048,706 line; 349,474 raw bytes | same |
| `spawn list`, 128 programs of 120 KiB of U+0001 | about 110,000,000 | 3,714,557 line | `a_program_list_of_long_commands_stays_under_the_bound` |
| `windows` without a page, 170 windows of 512-byte texts | 19,179,104 at 10,000 windows (modelled) | 111 windows, 1,041,776 text block, `next` | `a_windows_reply_stops_before_1_mib_and_reads_on` |
| `accessibility`, 128 applications of 10,000 windows | 29,582,464 (modelled) | 4 applications, 924,507 text block | `a_calls_applications_stop_before_their_text_passes_its_bound` |
| `rest` at its bounds | 1,163,729 | 1,048,400 text block | `a_rest_answer_stays_under_the_bound` |
| `seat close`, 1,000,000 pids | 16,000,302 | 4,096 pids a list, about 65,900 line | `a_seats_closing_caps_its_pid_lists_and_counts_them` |

What a call that waits reserves, with an id of one digit: a wait 1,048,771; a capture 5,000,600;
a `clipboard get` of 1 MiB 4,194,686 and up to 115,902 more for 64 types of 255 control
characters; a `spawn` waiting for its bus 57,961; a closing 65,876. 32 MiB holds six captures or
31 waits. The most `yuna mcp` holds for a client that does not read: the output queue and one
reply past it, 24,117,248; the reservations and the answers held, 33,554,432; 64 closings
waiting for program trees, 4,216,448: 61,888,128 bytes, about 59 MiB, against about 280 MB
before. These count lines; closings that wait only for a daemon add 65,876 bytes each for their
3 s ([debt](debt.md#the-mcp-server)).

What each client sends and reads is in the [survey](survey.md#the-clients-on-the-wire).

## M2.6c — The seats' event log and `motion`'s heap growth (2026-12-13)

On the owner's second machine (AMD Custom APU 0932), loaded by other sessions (load average 2.7
to 49): counts alone, which the load moves not. The parity script's CI tier, in
`nix develop .#parity`, `cargo run --release -p yuna-bench -- parity run --tier ci` and:

- **`--base a555f9b --head e7aee64 --scenario motion`**: `motion`'s heap growth a frame, 1.57
  bytes and 118. Over the 96 frames the long run adds, `e7aee64` keeps 11.3 KB more: twelve
  events a cycle, eight `window_placed` and four `focus`, each kept as a `serde_json::Value`, 16
  `BTreeMap` leaves of 632 bytes and their keys (DHAT's sites: `shapes::event_fields`, serde_json's
  `to_value`, `EventLog::record`). Its allocations a frame, 64.68 blocks against 63.08: worse too.
- **`--head-path . --before HEAD`**, every scenario, the log keeping each event as the compositor
  gave it, its JSON written when first read (`ipc/log.rs`): every figure no worse against the
  pinned baseline but `motion`'s heap growth, 5.16 bytes against 1.57; its allocations a frame
  63.09 blocks against 65.06. The events now keep 24 bytes over those 96 frames, the workspaces'
  names, as the baseline's do. The 352 bytes left are one rehash of Mesa's set of GL sync objects
  (`_mesa_fence_sync`), in the long run alone, which `e7aee64` has too and the baseline and
  `a555f9b` have not; every run makes the same fences otherwise.
- **`--base-path . --head-path . --canary leak --scenario motion`**: the tree alone has that
  rehash, 5.32 bytes; built with the canary, which keeps 64 bytes every 16 frames, it has none,
  5.57 bytes with the canary's 4: when the set rehashes moves with the heap's layout. So the leak
  canary, which this figure must flag, was not flagged.
- **Written as logged, a line each**, the events would keep 13 to 16 bytes a frame in `motion`:
  estimated from the lines' lengths below, not measured.
- **An event's heap**, beyond its 192-byte place in the ring, counted with a counting allocator in
  a test not kept, glibc's chunks included: unread, a `focus` holds nothing, a `window_placed` 32
  bytes, an `output_added` 208, a `window_opened` with its texts at the cut 1,056; read, add its
  line: a `focus` 64 bytes, a `window_placed` 144 to 176, a `window_opened` with short texts 160,
  an `output_added` 288, a `window_opened` with texts at the cut 1,152, 6,272 if they are all
  control characters. A ring of 1,024 events takes 196,624 bytes.
- **serde_json's floats**, version 1.0.157, by a program outside the tree: of 1,000,000 random
  floats in [0, 4000) written and read back, 115,389 came back a unit of the last place off
  without `float_roundtrip`, none with it.


- **CI, `28645d2`**: `motion`'s heap growth a frame back at 1.57 bytes, the baseline's: the rehash
  of the local runs does not happen there. The run failed on `full`'s instructions a frame, Yuna's
  own, +0.70 % against 0.60 %, where `e7aee64`'s run gave +0.15 %: the baseline itself measured
  146,207 and 145,865 instructions in the two runs, and the push before, documents alone, as bad.

- **`motion` warmed up for three cycles** (`crates/yuna-bench/src/parity/scenario.rs`,
  `MOTION_WARM_UP_CYCLES`), against the baseline `500e804`, at `f658bcd` with that change: parity
  holds; `motion`'s heap growth a frame -0.72 bytes, no rehash of Mesa's fence set left in the
  measured periods; the baseline's own, 68.49 bytes, is its event log still filling, which the
  longer warm-up moves into them (load average 2).

The IPC socket's costs, counted by the stories, not timed (`crates/yuna/tests/headless/`):

- **A page of windows** (`core_costs.rs`): 10 among 1,000 describes 10, one read of the layout's
  states; filtered by an application id, 3 of 1,000 reads 400 windows' facts and describes 3;
  8 waiting `windows` calls beside 100 windows read each window once a round, against 740 to 800
  reads before.
- **A subscription of 10,000 windows** (`socket/subscription.rs`): its state in pages of 1,024,
  nine and one of 784, each round describing one page's windows alone.
- **Workspace events** (`core_costs.rs`, 201 workspaces): a title, an arrangement, a focus, a
  float, a fullscreen, a window opened or closed on the shown workspace and an output's mode read
  no workspace; adding or showing one reads 202 and copies one window id.
- **At rest**: four connections open (idle, holding half a line, a subscriber that never reads,
  `yuna msg subscribe`) wake nothing in 6 s (`--rest-audit`, the closing review's run); the story
  `an_idle_or_closed_connection_wakes_nothing` checks it on every run.
## M2.6b — Minimising and a floating agent's seat (2026-12-13)

On the owner's second machine, loaded by other sessions (load average 20 to 43): nothing timed.

- **What the milestone touches**: the layout's operations on a window, which now ask whether it is
  minimised, a lookup of its record; and each arrangement, which tells a minimised window it is
  hidden without counting it waiting. CI's parity job counts their instructions at the push
  (ADR-0142), against its pinned baseline; no figure was taken by hand.
- **Bounds**: a minimised window costs the layout a place in its workspace's list, walked only to
  bring it back, to read its state (`Layout::window`) and by the invariants' check. The windows'
  caps bound the list (`MAX_WINDOWS`).
- **Not measured**: any time, and the parity's timed runs, which wait for the owner's go with
  those of M2.4b to M2.6.

## M2.6 — The queue and the store, alone (2026-12-12)

On the owner's second machine. Counts, not times: the machine's load moves neither.

- **A frame's work on the model**, `yuna-surfaces`' `queue` example in release
  (`crates/yuna-surfaces/examples/queue.rs`, its cases described there), in `nix develop .#parity`:
  callgrind's instructions at 1,000 and 2,000 frames after 1,000 of warm-up, their difference over
  1,000; DHAT's total allocations at 10,000 and 20,000 frames. The record stored is a buffer id
  alone; the core's, at M2.16, will cost more to move. The commands, for each case `<case>`:

```sh
nix develop .#parity -c cargo build --release -p yuna-surfaces --example queue
nix develop .#parity -c valgrind --tool=callgrind --callgrind-out-file=/dev/null \
    target/release/examples/queue <case> 1000    # then 2000; "Collected" is the count
nix develop .#parity -c valgrind --tool=dhat --dhat-out-file=/dev/null \
    target/release/examples/queue <case> 10000   # then 20000; "Total" is the count
```

| Case | Instructions a frame | Allocated at 10,000 and 20,000 frames |
|---|---|---|
| `plain`: a commit that nothing holds | 1,580 | 5,703 bytes in 27 blocks, both |
| `game`: a fenced commit, its fence cleared | 2,570 | 6,074 bytes in 30 blocks, both |
| `video`: a fenced subsurface and its window | 4,891 | 6,939 bytes in 37 blocks, both |
| `column`: a transaction over three windows | 10,694 | 7,176 bytes in 36 blocks, both |
| `chain`: 65 surfaces, a sync chain 64 deep | 122,684, about 1,890 a surface | 117,047 bytes in 269 blocks, both |
| `flood`: every commit merged at the bound | 1,714 | 17,683 bytes in 66 blocks, both |

- No case allocates once warm: its totals are the same at 10,000 and 20,000 frames. The chain's
  cost grows with its surfaces, not their square.
- **The properties at length**: the three of `crates/yuna-surfaces/tests/properties.rs` pass at
  400,000 cases each (`PROPTEST_CASES=400000`, release), 2026-12-13.
- **Not measured**: any time. The worst cases at the bounds run on the state thread and may
  take more than a frame: a client gone with 4,096 surfaces of 32 waiting updates each, a window
  destroyed whose held update reaches 1,023 children's full queues. They are timed on the owner's
  go, on a quiet machine, before M2.16 wires the crate. Nor the bytes a surface, and the core's
  `Effects`, keep after a burst: both keep their largest capacity.
- No check yet guards "no allocation a frame" for this crate: the parity script counts the
  compositor's, which reaches the crate at M2.16.

## M2.5 — The boundary (2026-12-12)

On the owner's second machine, loaded as for M2.4d.

- **The layout's operations**, callgrind's instructions an operation on the `operations` example
  in release, the parity script's way, at 100 and 200 repeats, each case's digest the same in
  every build ([ADR-0160](adr/0160-the-layouts-maps-hashed-by-rustc-hash.md)):

| Case | Before M2.5 | The windows' index | And FxHash |
|---|---|---|---|
| `float-tile@100-scrolling` | 264,930 and 265,761 | 263,268 and 263,384 | 201,595 |
| `open-close@100-scrolling` | not counted | 206,313 | 154,623 |
| `arrange@1000-scrolling` | 1,277,358 and 1,278,334 | 1,273,878 and 1,271,438 | 985,903 |
| `focus-left-right@1000-scrolling` | 1,750,914 and 1,751,858 | 1,748,865 and 1,748,055 | 1,318,097 |

- The index alone saves one walk of the windows a lookup; the cases measured hold one
  workspace, where it pays least. FxHash saves 22.5 to 25.1 %.
- **Every window's state in one walk** (`Layout::window_states`), against `Layout::window` asked
  for each window, as the arrangement, MCP's `windows` and the checks asked it before: a
  throwaway headless story, never merged, a client's 1,000 windows of 1 × 1 pixel on one
  scrolling workspace, a release build, three runs, load average 3.9 to 5.4 while it ran. Asked
  for each: 1.85 to 1.87 ms. One walk: 16 to 65 µs, the first run the slowest.
  `Compositor::windows`, which reads the states in one walk since: 1.22 to 1.81 ms, its cost
  now the windows' descriptions; it was not timed before the change.
- **Not measured**: the 99th percentile of "float, then tile" against ADR-0111's 25 µs, a timed
  run left to the owner's go on a quiet machine.

## M2.4d — A frame's identity (2026-12-12)

On the owner's second machine (4 cores, 8 threads, 16 GB), a debug build, while a system rebuild
and another session's builds ran: load average 11 to 28 throughout, so nothing timed counts.

- **A seat's rings** hold 425,984 bytes when full (2,048 inputs, 2,048 commits, 1,024 frames),
  reserved when the seat is made and touched as they fill (`frame_record.rs`,
  `a_seats_rings_hold_under_half_a_mib`).
- **The parity script's CI tier** judged the frame path's new work (a record a frame, one a
  commit, one an input) at the push of `ddc44a0`, run 48953633190: every figure no worse, within
  its allowance, and no scenario's causes moved.
- **The timed tier** was not run: the machine was loaded, and a timed run waits for the owner's
  go. Nor was the slow start of `yuna mcp` one time in thirty looked into (`debt.md`).
- **Under load**, three stories that wait on real time failed in the full suite and passed alone:
  `captures::an_image_too_large_for_a_model_is_refused` (its 10 s for a 2048 × 2048 capture,
  encoded in a debug build), `mcp::a_client_that_does_not_read_its_replies_stops_being_read` (its
  20 s for 32 MiB of replies) and `x11_bounds::commands_to_a_stalled_manager_are_bounded`.

## M2.4c — One event stream and the pidfd (2026-11-23/25)

- **The parity script's CI tier**, on GitHub's runner (`ubuntu-24.04`, Linux 7.0, 4
  processors), CI's `parity` job: every figure no worse at each push of the milestone:
  `f3e8c82`, the refusals' sentences (run 45138455087); `df8b552`, the geometry moved to
  `yuna-types` (run 45141055875), so the move across crates left the layout's operation counts
  as they were (ADR-0157); `51bc7e8`, the pidfd (run 45144154866); `8e5dacb`, `windows` paged
  (run 45148215968); `d29efc5`, the event stream (run 45687711857).
- **The timed tier** was not run, nor `crates/yuna/examples/events_look.rs`, which times a build
  of the events in a release build: a timed run waits for the owner's go. What a build costs is
  counted instead, by the windows it reads (`tests/headless/core_costs.rs`): among 1,000 windows,
  a title changed reads one window, an arrangement that moves none reads none, and a client
  that only draws reads none.
- **The oracle**, `tests/headless/event_stream.rs`, a debug build on the desktop: 128 cases of 40
  steps at most, animations off and on, 7.1 to 8.0 s each; with `PROPTEST_CASES=2000`, 118.1 s
  and 120.2 s, all passed.
- **Under load**, one core shared with a busy loop (`taskset`), a debug build: the pidfd's eleven
  tests (`seats::tests`, `compositor::tests`, `process::tests`) passed twenty runs out of twenty;
  the event stream's nine stories and the oracle passed ten runs out of ten, 36 s a run.
- **The kernel's answers**, on the desktop's Linux 7.3.4: a socket pair's `SO_PEERPIDFD` gives a
  pidfd of Yuna itself; a peer reaped before the accept gives a pidfd that polls ready, Linux 6.16
  and later's answer. Linux 6.5 to 6.15's `EINVAL` and an older kernel's `ENOPROTOOPT` are tested
  as answers given to the record, not on such a kernel.

## M2.4b — The table of tasks (2026-11-22)

- **The parity script's CI tier**, on GitHub's runner (`ubuntu-24.04`, 4 processors), CI's
  `parity` job: every figure no worse at each push of the milestone, `60a681c` (run
  45067304580) and `b239118` (run 45074090740). No parity scenario runs X11 or a capture
  ([debt](debt.md)), so neither the X11 manager's change nor the encoders' cap moves a figure.
- **The timed tier** was not run: a timed run waits for the owner's go.
- **Stopping**: `yuna --headless`, a debug build, with a seat's Xwayland and its manager
  (`cargo test -p yuna --test command_line sigterm_ends`), on the desktop: the process ended
  0.031 s after SIGTERM, no bound of the stop order passed.
- **The X11 stories on the manual clock**, a debug build, `cargo test -p yuna --test headless
  -- manual_clock_passes third_drag`, not a timed measure but what they cost the suite: run
  alone on the desktop, the three new ones took 6.1 to 6.3 s each, of which 6 s hold the clock
  short of a limit, longer in real time than the 5 s limit; the third drag's, 1.8 s. On one
  core shared with a busy loop, the four at once took 7.3 s in one run and 22.3 to 23.3 s in
  three others, as the desktop's other load varied; all passed.

## M2.3 — WLCS, and the parity thresholds on one-unit builds (2026-11-22)

**WLCS 1.8.1 against Yuna** ([ADR-0149](adr/0149-wlcs-nixpkgs-1-8-1-a-shim-on-the-interface-every-tests-outcome-expected.md)),
the module a debug build:

- **The outcomes**: 1,225 tests. 149 pass, 293 fail, 716 are skipped (protocols an agent's seat
  does not offer) and 67 are unsupported (touch). None varied over 20 runs at 32 processes at
  once on the desktop. Of Smithay's four groups, 23 pass, the 4 self-tests of WLCS's skipping
  skip as designed, and 1 fails on WLCS's build (`BadBufferTest.test_truncated_shm_file`,
  [debt](debt.md#wlcs)).
- **On GitHub's runner** (`ubuntu-24.04`, 4 processors), pull request 10:
  - the `wlcs` job took 2 min 12 s, its run of every test 24.1 s;
  - `check.sh`'s `wlcs` step ran the 149 expected to pass in 8.3 s;
  - a record of 20 runs took 11 min 46 s.
- **On the desktop**, 20 runs of every test, 32 at once, took 3 min 58 s.
- **What load found.**
  - The process crashed at exit, 12 times in 24,500, before the module was linked `NODELETE`.
  - Tests raced Yuna's next frame, 1 in about 640 for `pointer_respects_window_geom_offset`
    under 16 processes and 8 of the virtual pointer's tests on the runner, while the module
    settled on deadlines within one refresh only. With two refreshes, none in 5,760 runs of the
    two racing tests, nor in 480 of the virtual pointer's suite.
- **The canary.** With the module never moving the pointer, CI failed: `check`, 62 of the 149
  failing, and `wlcs`, stopped by its breaker (run 45002832309).

**The parity script's CI tier on one-unit builds** (ADR-0148). Two more series of the tree
against itself, five a side, `e1e8ab3`, on the desktop: both exit 0, no figure worse or void.

| Series | Wall time | Others' cores: median, max | Disturbed |
|---|---|---|---|
| 1 | 57.0 min | 1.55, 14.6 | yes, 27 of 57 minutes above 2 cores, builds beside it |
| 2 | 52.5 min | 0.22, 13.3 | lightly, 8 of 53 |

- **What the script judges.** The difference of the two sides' medians stayed under 19 % of every
  threshold.
- **The widest range of ten, over the threshold:**
  - Yuna's instructions a frame in `full`: 106 %, from one base run 0.6 % under the other nine;
  - `switch-tiling@100-scrolling`: 68 %;
  - `move-left-right@100-scrolling` and `move-left-right@1000-dwindle`: 64 %.
- **Allocations, wakes and context switches** had a range of 0, but for a fraction of a block in
  `motion` and `many`. `Pss_Anon` ranged over 88 to 216 KiB, against 512.
- **The thresholds stay**, by the owner's choice
  ([thresholds](../crates/yuna-bench/parity-thresholds.toml)).
- **LLVM's allocations, left out.** On GitHub's runner, M2.3's pull request failed `parity` 6
  times in 6. Every time, one side's runs of a scenario counted about 450 blocks more or fewer
  in LLVM, compiling llvmpipe's shaders at Yuna's start. That is ±3.76 blocks a frame on a
  difference of two runs, and `idle`'s, subtracted from every drawing scenario's, moved them all.
  Yuna's own allocations never moved. The same code passed 8 times: the pull request's first run,
  6 runs of debugging on the runner and the desktop. The total now leaves LLVM's blocks out (`valgrind.rs`, the owner's choice of
  2026-11-22); its instructions are still judged.

## M2.1 — The timed and GPU tiers, and M2.2's head (2026-11-21)

At the owner's go, the desktop quiet (others 0.04 to 1.8 cores at most in any second; 2 of 286
pairs disturbed and replaced), Linux 7.3.4, each side built in one codegen unit (ADR-0148). Every
run through the agents' exclusive lock, inside `agent-headless`; the proofs are the local
`.delegation/m2.1-timed-2` and `m2.1-timed-3`.

- **The CI tier, the tree against itself**, one series of five a side, every scenario: no figure
  worse (50 min on 4 cores). Its spreads, the first of the three series M2.3 kept the thresholds
  by ([M2.3](#m23--wlcs-and-the-parity-thresholds-on-one-unit-builds-2026-11-22)): Yuna's instructions a frame 0.224 % at most (full), motion 0.126 %; the total's
  ranges 5,724 (idle) to 23,441 (input); allocations a frame 0, even in motion; heap growth 0.20
  bytes a frame; `Pss_Anon` 212 KiB; the operations 0.02 to 2.2 %.
- **Canaries**: `spin-total` flagged the total in every drawing scenario (+0.19 % in full to +31 %
  in partial); `frame-wake` +1.00 wake and +1.00 context switch a frame everywhere; `full` against
  itself passes, its heap growing 2.8 to 3.0 bytes a frame (54 before its warm-up).
- **The timed tier, the tree against itself** (pairs in a seeded order, ln(head/base) judged by a
  one-sided 95 % interval): no figure worse or inconclusive. Medians and the σ of ln a pair:

| Case | Drawing, CPU a frame | σ of ln | Threshold T |
|---|---|---|---|
| partial (1080p) | 160 µs, 770 µs | 1.28 %, 1.99 % | 6.5 %, 4 % |
| scaled (4K at 1.5) | 228 µs, 1,805 µs | 0.79 %, 0.71 % | 5 %, 6 % |
| full-4k on llvmpipe (recorded, ADR-0139) | 8.0 ms, 82.5 ms | 1.50 %, 0.43 % | none |
| start 1080p, reply and first frame (full `TMPDIR`) | 76 ms, 106 ms | 2.02 %, 1.84 % | 11 %, 9 % |
| start 4K | 88 ms, 110 ms | 1.46 %, 1.51 % | 11.5 %, 10.5 % |

- **Its canaries**: `spin-draw` (28 µs a frame) flagged worse, partial +17.6 %, scaled +12.0 %;
  `start` (24 ms) worse on all four start figures, +22 to +31 %.
- **The soak**: ten `yuna mcp`, a seat and a lockstep client each, 10 minutes: 0.00 KiB a minute on
  both sides, about 491.7 MiB together.
- **The GPU tier**: the tree against itself passes; DRM memory, `resident` less `shared`, 46,352 KiB
  (idle, input), 48,400 (partial, full, many), 54,924 (motion), 119,864 (scaled); shared 0.
- **The starts' budgets** ([ADR-0100](adr/0100-the-budgets-of-yuna-mcp-at-their-conditions.md)),
  judged on 20 cold starts with an empty `TMPDIR` (the owner's choice, 2026-11-21); their parity
  figures keep a `TMPDIR` of 40,000 files, which guards `58f2e75`. With the full one, about one
  4K start in thirty took 95 to 101 ms to the reply ([debt](debt.md)). Longest of 20, empty
  `TMPDIR`, three runs: 1080p reply 69.4 to 86.9 ms, first frame 101 to 107 ms; 4K reply 82.6 to
  96.0 ms, first frame 104 to 117 ms; budgets 100 and 150 ms: met.
- **M2.2's head, `c7ce632`, against the baseline `500e804`**: the timed tier no worse on every
  figure (partial −0.25 % / +0.10 %, scaled −0.35 % / −0.01 %, full-4k +0.30 % recorded, starts
  −0.71 to +0.82 %), the soak 0.00 KiB a minute, the GPU tier's memory identical in every scenario.

## M2.2 — The interface (2026-11-20/21)

The high tier's desktop, shared with other sessions' work; no timed run (the timed tier waits for
the owner's go). The proofs are the tasks' local `.delegation/` folders (`m2.2-*`).

- **Parity, the CI tier**: every push of M2.2 against the pinned baseline `500e804`, on GitHub's
  runner, no figure worse and none void. The `parity` job took 18 min 43 s (`74e5388`), 27 min
  54 s (`d6eb217`), 19 min 9 s (`0cb5164`), 18 min 4 s (`e81d3f9`), 27 min 36 s (`682b0e2`),
  22 min 11 s (`cf1872c`), 17 min 55 s for the 1 MiB alone, in pull request 8, and 21 min 23 s
  for it on main (`4646b80`). No move of
  the baseline: the 1 MiB moved no figure, the parity scenarios sending a client under 4 KiB a
  round.
- **The parity job's time, decomposed** (run 44745258897, before M2.2): a side's build 119 s, its
  97 runs 2,699 s of work on 4 runners, the job 1,709 s; a push that moves the baseline would add
  the old baseline's build and runs, about 13 min, some 42 min on that runner, past the job's
  40-minute timeout ([debt](debt.md)).
- **A client that never reads** (`misbehaving.rs`): ended after 48,600 syncs, 97,200 events of 12
  bytes, with each client's buffer at 1 MiB (`CLIENT_BUFFER_BYTES`), against 5,100 at 4 KiB.
- **A seat's closing under load** (`closing_a_seat_ends_its_program_and_its_child…`): with 16
  copies at once, 22 failures in 3,840 runs, the test counting a process its parent was reaping
  (`X` in `/proc`) as alive; after the fix, 0 in 1,600 under the same load.
- **Codegen units and Yuna's own instructions** (desktop, 2026-11-21, quiet, valgrind alone):
  `input`'s instructions a frame in `yuna`, `8e6dce1` against a head with the closing review's
  fixes, none on the pointer's path: 565,886 and 577,989 (+2.14 %) built in the release
  profile's sixteen codegen units; 541,964 and 542,024 (+0.01 %) built in one. The difference was
  MCP's generic JSON code inlined in one build and called in the other ([ADR-0148](adr/0148-parity-builds-each-side-in-one-codegen-unit.md)).
- Not measured: the memory a healthy client keeps after a `type` of 4,096 characters, with the
  flushes every 16 characters and without.

## M2.1 — The baselines (2026-11-19/20)

The high tier's desktop (Ryzen 7 5800X, RX 6900 XT), shared with other sessions' work; the kernel
7.3.1 until a restart on 2026-11-20, 7.3.4 after. Each timed run read the other programs' load
before and during it (ADR-0115). The proofs are the tasks' local `.delegation/` folders
(`m2.1-mcp-start`, `m2.1-start-fix`, `m2.1-motion-2`, `m2.1-lavapipe-2`, `m2.1-parity-2`,
`m2.1-captures`, `m2.1-traces-2`).

### `yuna mcp`'s start: the cause of 58.7 to 110.3 ms

- **Isolated**: M1.11's `yuna` in main's shell started as fast as in its own (65–94 ms to the
  first frame), main's `yuna` in either shell as slowly (128–145 ms): the binary, not Mesa. A
  bisection between `264087e` and main put it between `ae639b0` (61–65 ms) and `84f19c2`
  (121–124 ms), which sweeps a killed Yuna's homes' folders from the temporary folder at start.
  The sweep read every entry's metadata before its name; `/tmp` held 38,700 entries, and
  `instances` starts Yuna with no `TMPDIR`. Fixed in `58f2e75`: the name first.
- **After the fix**, `instances --phase start`, 20 cold starts each, quiet (others 0.4–1.5 cores):

| Device, output | Reply, median / longest | First frame, median / longest | Budget (ADR-0100) | Verdict |
|---|---|---|---|---|
| GPU, 1080p | 57.6 / 63.4 ms | 69.6 / 75.9 ms | first frame ≤ 100 ms | met (M1.13: 110.3) |
| GPU, 4K | 56.0 / 61.2 ms | 58.3 / 63.7 ms | ≤ 100 ms | met (M1.11: 126, disturbed) |
| llvmpipe, 4K | 91.9 / 98.3 ms | 113.3 / 120.1 ms | `seat create` ≤ 100 ms | met (M1.13: 128.8) |

### Motion's budget ([ADR-0144](adr/0144-motions-budget-its-clients-draw-on-the-gpu.md))

`motion_time --gpu --output 3840x2160@240,1.5`, 10,000 frames each phase, at `cc29acd`, quiet:

| Clients | Still baseline, % of 240 Hz | Missed still | Missed in motion | Heaviest frame | Verdict |
|---|---|---|---|---|---|
| radv (`--client-vulkan`) | 100 % | 0 | 0 | 1,482 µs | met |
| lavapipe | 99.6 % | 41 | 3,674 (102 in an operation's first 3 frames) | 11,931 µs | recorded: the clients took about 8.6 cores in motion |

At 1080p on llvmpipe (recorded, no pass mark), others at 1.6 cores on average: 67 missed still,
4,123 in motion.

### The same 4K scene on llvmpipe and on the Vulkan prototype's lavapipe

The scene Yuna draws at its default output, 3840 × 2160 at 240 Hz and scale 1.5: two `wl_shm`
windows of 1884 × 2112 pixels at (24, 24) and (1932, 24), full damage (both buffers uploaded) or
one 64 × 64 region a frame. Yuna at `1877694` with a throwaway client, against the prototype's
`scene` command (`prototype/vulkan`, `1ce1c01`); both on Mesa 26.3.0, the same cadence, output
captures identical byte for byte. Median of each fully quiet round's median, Linux 7.3.4, at least
three fully quiet rounds a row, 1,200 frames a run:

| Damage, rasterizer threads | Yuna, llvmpipe | Prototype, lavapipe | Gap | CPU a frame, both |
|---|---|---|---|---|
| full, default (16) | 8,294–8,399 µs | 8,081–8,113 µs | −3.2 % | 88.9–89.9 ms |
| partial, default | 223–226 µs | 165–166 µs | −26.1 % | |
| full, 8 | 10,465–11,078 µs | 10,776–10,796 µs | +2.7 % | |
| partial, 8 | 141–158 µs | 125–133 µs | −15.4 % | |

M1.9's 9.6–12 ms on lavapipe drew another scene (rounded corners, shadows) on Mesa 26.2.6.

### The parity script's figures (`yuna-bench parity`, ADR-0142)

The tree against itself, three series of five measurements a side, every scenario on the manual
clock with lockstep `wl_shm` clients; medians:

| Scenario | Yuna's instructions a frame | Total | Allocations a frame (through Yuna's binary) | Wakes a frame |
|---|---|---|---|---|
| idle (an advance alone) | 40,787 | 55,644 | 93.00 (93.00) | 1.01 |
| partial | 121,768 | 473,865 | 48.03 (46.03) | 3.01 |
| full | 155,388 | 80.63 M | 73.05 (65.05) | 3.02 |
| motion | 119,797 | 73.50 M | 65.06 (54.68) | 2.09 |
| scaled (4K at 1.5) | 121,808 | 604,382 | 48.03 (46.03) | 3.01 |
| many (30 windows) | 124,650 | 480,294 | 48.67 (46.67) | 3.01 |
| input (8 motions a frame) | 571,664 | 795,584 | 1,057.3 (1,057.3) | 9.02 |

- **Spreads**, each figure's widest range over its median: Yuna's instructions 0.196 % (motion
  0.375 %); the total 0.026 % to 15.5 % (idle); allocations 0 (motion 0.31 blocks); heap growth
  0.40 bytes a frame; `Pss_Anon` within 16 KiB, but one run in five 384 KiB less, cause not found.
  Each threshold and its spread is in `crates/yuna-bench/parity-thresholds.toml`.
- **Canaries**, each about twice its threshold, each flagged: a spin of Yuna's own instructions
  (+1.6 to +2.1 %), one allocation a frame, 4 bytes kept a frame, 1 MiB kept, a timer at rest, work
  each round, and work in the layout's focus and motion's update.
- **The CI tier's time**: 709 s on 4 of the desktop's cores, quiet; on GitHub's runner
  (`ubuntu-24.04`) the `parity` job took 21 min 40 s on a pull request (job 136221466738) and
  18 min 10 s on main's push (job 136233239285), 28 min 29 s once `full` warmed up past the
  drawings Yuna keeps (run 44745258897), its two 10,000-window motion cases 200 to 270 s
  each. One run, base `500e804` against head `4aa4451`, the same Yuna code, passed; the runner's
  own spreads are not measured.
- `Pss_Anon` about 48.8 MiB in most scenarios (motion 52.7, scaled 96.6); at rest, 0 wakes and 2
  context switches in every scenario. In `full`, the heap of both builds grows 54.2 bytes a frame: 51.2 is
  `Drawings::recent` (`frames.rs`) filling up to its `DRAWING_WINDOW` of 500 ms, 120 entries at
  240 Hz, between the 40- and 80-period runs, and 3 one llvmpipe fence held at the end; bounded,
  not a leak (M2.1's closing review).

### The held captures and traces

- **Captures** (`captures_held.rs`): on llvmpipe, 0 difference run to run in every class over 9 runs
  with 0, 1, 4 and the default rasterizer threads. The same GLES path on radeonsi: windows exact,
  blended and filtered pixels 1 level at most, and every background pixel 1 level off until the
  background took whole 8-bit levels (`959d62a`).
- **Traces** (`traces.rs`): 116 to 339 lines each; the whole set 7.8 to 11.4 s in a debug build on
  a loaded machine (load 29 to 53); identical with the tests on one CPU and with four copies on
  one CPU.

## Stage 2's opening design (2026-11-19)

Five measures taken for the decisions of Stage 2's opening, at `a551df7`, on the high tier's
desktop (Ryzen 7 5800X, RX 6900 XT, Linux 7.3.1), shared that day with other sessions' work. Each
says whether the load could touch it. The proofs are the tasks' local `.delegation/` folders
(`s2d-wire`, `s2d-ch-wire`, `s2d-heaptrack`, `s2d-ch-scene`, `s2d-rust`).

### A client that stops reading ([ADR-0136](adr/0136-a-client-that-stops-reading-1-mib-and-its-motion-merged.md))

- **Build and command**: a throwaway headless story, never merged, on the test profile:
  `S2D_BATCH=<n> cargo test -p yuna --test headless stops_reading_is_ended_by_pointer_motions -- --nocapture`.
  An agent's seat of 1920 × 1080 at 60 Hz; a test client on a socket pair reads its `enter`, then
  is never read; each round makes `S2D_BATCH` pointer motions and one dispatch, which ends with the
  flush, until the client is ended. Five runs a batch, kernel 7.3.1.
- **Load**: not read. The counts follow the kernel's accounting of sends, not the clock, and the
  five runs of each batch were identical to the motion.
- **Wayland-rs's buffer** holds 4,096 bytes; each motion with its frame is 28 bytes, so 146 sit in
  that buffer when the client is ended (computed, `4096 / 28`; confirmed exactly at batch 1).

| Motions a flush | Motions accepted (min / median / max) | Bytes on the socket | Motions on the socket | Survives at 8,000 Hz |
|---|---|---|---|---|
| 1 | 424 / 424 / 424 | 7,784 | 278 | 53.0 ms |
| 4 | 1,258 / 1,258 / 1,258 | 31,136 | 1,112 | 157.2 ms |
| 33 (8,000 Hz over a 240 Hz loop) | 3,215 / 3,215 / 3,215 | 85,932 | 3,069 | 401.9 ms |

Each run ended with `ClientDeparture { …, error: None }`: the client was ended for what was
written to it, not for a protocol error. The first five runs at batch 4 failed on the story's own
assertion (written for a batch of one), not on the measure, and gave the same 1,258; they were
run again with the assertion corrected.

- **The socket counts sends, not bytes.** `SO_SNDBUF` is 212,992 on both ends of a socket pair,
  the same as `/proc/sys/net/core/wmem_default`. An AF_UNIX pair whose reader never reads accepted:

| Send size | Sends accepted | Bytes |
|---|---|---|
| 28 | 278 | 7,784 |
| 112 | 278 | 31,136 |
| 924 | 93 | 85,932 |
| 4,088 | 44 | 179,872 |

- **Computed, not measured** (a throwaway script of the design's challenge, from the figures above): survival of a
  client that stops reading at 8,000 Hz, a flush a motion, by buffer size. The 28-byte motion
  checks against the measure (424).

| Buffer | Motion and frame, 28 bytes | Motion, relative motion and frame, 60 bytes | Memory one such connection pins, buffer full, socket included |
|---|---|---|---|
| 4,096 | 424 motions, 53.0 ms | 346 motions, 43.2 ms | 212 KiB |
| 65,536 | 2,618, 327.2 ms | 1,370, 171.2 ms | 272 KiB |
| 262,144 | 9,640, 1,205.0 ms | 4,647, 580.9 ms | 464 KiB |
| 1,048,576 | 37,727, 4,715.9 ms | 17,754, 2,219.2 ms | 1,232 KiB |
| 4,194,304 | 150,074, 18,759.2 ms | 70,183, 8,772.9 ms | 4,304 KiB |

  At 1 MiB and 28 bytes, a flush every 33 motions gives 40,518 motions, 7.4 % more than a flush a
  motion. Five seconds of 60-byte motion at 8,000 Hz is 2.29 MiB (a buffer rounds up to 4 MiB).
  Ten thousand such connections at 1 MiB pin 11.75 GiB. MCP's `type` of 4,096 characters in one round writes
  196,608 bytes and grows a healthy client's buffer to 262,144 bytes, which it keeps.
- **Assumed**: the socket takes 278 sends of 40 and 60 bytes too, as it does of 28 and 112.
- **Not measured**: a real frozen program (a game also binds objects that cost events); a motion
  with `relative-pointer`'s 60 bytes (computed only); another kernel or `wmem_default`; libwayland's
  wake on a writable socket (not read).

### Allocations a frame ([ADR-0140](adr/0140-rust-1-100s-features-what-yuna-takes.md))

- **Build and command**: release with `line-tables-only` debug information, Mesa 26.3.0, llvmpipe
  (LLVM 21.1.8), heaptrack 1.5.0-unstable on the `yuna` process itself (`heaptrack --record-only
  -- yuna mcp --animations`), inside `agent-headless`, driven over MCP. 1920 × 1080 at 240 Hz, scale 1, two
  `vkcube` windows, still layout; the motion runs add a pointer scroll every 200 ms and a
  workspace switch every 2 s. Frames are Yuna's `frame drawn` log lines at `debug`.
- **Method**: heaptrack's merged trace has no timestamps, so a frame's figure is the difference of
  two runs of one scenario, 10 s and 40 s, over the difference of their frames; start-up and the
  3 s warm-up cancel.
- **Load**: a run is marked disturbed when other programs used more than 2 cores on average, or
  the GPU's highest sample passed 10 %: stricter than the bench's rule, which averages the GPU.

| Run | Frames (rate a second) | Allocations (trace) | Other programs, mean / max cores; GPU busy, highest | Load |
|---|---|---|---|---|
| still, 10 s | 2,369 (236.9) | 484,827 | 1.12 / 4.14; 16 % | disturbed (the GPU) |
| still, 40 s | 9,506 (237.6) | 1,077,718 | 0.68 / 3.38; 21 % | disturbed (the GPU) |
| still, 10 s, repeat | 1,753 (175.3) | 433,081 | 6.70 / 14.15; 3 % | disturbed (the processor) |
| still, 40 s, repeat | 6,767 (169.2) | 834,706 | 6.67 / 14.38; 8 % | disturbed (the processor) |
| motion, 10 s | 1,090 (109.0) | 391,145 | 0.46 / 5.40; 5 % | quiet |
| motion, 40 s | 5,208 (130.2) | 767,029 | 0.87 / 11.73; 22 % | disturbed (the GPU) |

| Pair | Frames apart | Allocations a frame | Bytes a frame |
|---|---|---|---|
| still | 7,137 | 83.1 | 403.8 KiB |
| still, repeat | 5,014 | 80.1 | 388.2 KiB |
| motion | 4,118 | 91.3 | 390.0 KiB |

  The repeat moved the figure by 4 % while its frame rate fell by a quarter, so the figure follows
  the frames, not the clock. No repeat of the motion pair exists (its second run hung on an MCP
  call and was stopped). Where a run is marked disturbed for the GPU, the load came from other
  programs; Yuna drew on llvmpipe.
- **Where they are**, by the difference of the still runs: 14.0 a frame in the `.collect()` of
  `render::window_elements` (`render.rs:186`) and 2.0 in its vector's growth; 8.0 in Smithay's
  client dispatch (`compositor.rs:726`); 4.0 in the log line's formatting (a counting artefact: at
  `info`, about 79 a frame); 4.0 Mesa EGL fences; 4.0 in `FenceSync`; 2.0 each in damage rendering's vector and Smithay's GLES renderer. About
  half are `Vec` growth in the drawing path; none is a `Box` or `Arc` in Yuna's own state. Motion
  adds clones of the xdg toplevel state (4.3 a frame), the server state (2.1) and the commit (2.1).
- **At rest**: `yuna mcp`, no seat, no client: 0 frames and 0 allocations in 60 extra seconds
  (133,442 allocations in a 10 s run, 133,171 in a 70 s one: start-up alone; one wake-up in the
  whole 70 s). Quiet (0.26 and 0.40 cores).
- **Not measured**: the GPU's allocations a frame (`--gpu`), dropped for the machine's load; a
  frame of a GPU renderer; a repeat of the motion pair.

### The memory kept after an Xwayland (the 22 MiB of M1.13)

`yuna --headless`, 3840 × 2160 at 240 Hz, scale 1.5, one `xeyes` window, `smaps_rollup` before,
with the window and after Xwayland ended; the heap live at that moment read by cutting the
trace. The first `xeyes` run was disturbed, its repeat quiet; they agree to 0.3 MiB.

| | Baseline, no X11 client | With the window | After Xwayland ended | Repeat, quiet |
|---|---|---|---|---|
| Yuna's `VmRSS` | 164,212 KiB | 215,416 KiB | 184,316 KiB | 163,988 / 215,176 / 184,088 KiB |
| Anonymous | 74,852 KiB | 93,992 KiB | 93,740 KiB | 74,984 / 94,236 / 93,980 KiB |
| `[heap]` resident | 32,560 KiB | 35,484 KiB | 35,484 KiB | 32,692 / 35,728 / 35,728 KiB |
| Heap live at the cut | 875.83 KiB | not taken | 906.29 KiB | 906.29 KiB |

The run grew 50.0 MiB and kept 19.6 MiB (M1.13: 37.0 and 22.0, another window and client). Of the
kept memory, 15.2 MiB is one anonymous mapping (15,580 KiB), 2.9 MiB the `[heap]` mapping's pages.
**The verdict**: not live data (30 KB more live heap at the cut). The mapping is likely, by its
size, the allocation `heaptrack_print` shows of 15.95 MB in one call, Mesa llvmpipe's texture for
the imported X11 window's shared-memory buffer (`llvmpipe_texture_layout`, through
`import_shm_buffer`, `render/x11_surface.rs:283-284`), freed and its pages kept; no test proves
the mapping is that texture's. This sits oddly beside M1.13's run with glibc told to trim at every
free and keep one arena, which kept the memory too: why it is not returned stays open. Not run: a
run with Xwayland started and no window; the GPU, where M1.8 measured less than 1 MiB. The path
leaves with GLES at Stage 2a.

### The scene's latch, a model

- **A latch model** ([ADR-0133](adr/0133-yunas-scene-retained-its-damage-found-at-each-latch.md); a throwaway program, `latch.rs` in the local `.delegation/s2d-ch-scene/`, not Yuna's code; synthetic): the desktop, Ryzen 7
  5800X, rustc 1.99.0 `-C opt-level=3`, pinned to one core, while the machine was loaded (load average 9.07 before
  and after; a browser and rust-analyzer running); one run, so an order of magnitude only. Time of
  a latch, median and 99th percentile, with every node drawn:

  | Nodes | Walk | Diff by slot index | Diff through a hash map |
  |---|---|---|---|
  | 15 | 140 ns, 270 ns | 110 ns, 170 ns | 350 ns, 521 ns |
  | 150 | 1,462 ns, 2,394 ns | 942 ns, 1,363 ns | 3,086 ns, 4,418 ns |
  | 1,500 | 14,969 ns, 19,938 ns | 9,077 ns, 12,764 ns | 33,263 ns, 40,426 ns |
  | 10,000 | 95,721 ns, 112,933 ns | 65,454 ns, 82,507 ns | 254,031 ns, 288,326 ns |

  With 14 nodes drawn of 10,000 on one strip, the walk takes 65,574 ns and the diff by slot
  130 ns. A journal of operations (the other way to find damage) takes 191 to 221 ns to map for
  one changed node; recording 10,000 nodes moved one by one takes 43,513 ns.

### Rust 1.100's features in Yuna's code ([ADR-0140](adr/0140-rust-1-100s-features-what-yuna-takes.md))

Read, not run: `rustc 1.100.0 (0ef1bc386 2026-11-09)`'s library and a `grep` over the tree at
`a551df7`. Sites that a feature would change, and whether for the better:

- custom allocators: 9 allocation sites in the drawing and arrangement paths, 0 better (no
  allocator type or arena crate in the tree; no figure shows allocation costing);
- `DropGuard`: 24 `Drop` implementations and 1 clean-up by hand: 1 better (the X11 display's lock
  file), 4 neutral, 20 worse;
- `bool::toggle`: 3 exact `x = !x`, among 23 assignments from a negation;
- `trim_prefix` and `trim_suffix`: 55 `strip_*` call lines (46 and 10, one holding both), 0
  improved, 9 read worse, each needing to know whether the pattern was there;
- `Vec::from_fn`: 15 replaceable expressions, 0 better, 8 neutral, 7 worse; 4 more it cannot express;
- `!` and `Infallible`: 0 `Infallible`; 2 functions returning `!`, legal before 1.100.

## M1.13 — Stage 1's budgets measured again (2026-11-19)

The release candidate, at `e132353`, on the high tier (RX 6900 XT, Ryzen 7 5800X), release builds,
each run with the load of the machine's other programs read before and during it; another
session's builds and a uwui program of 19 GiB loaded the machine for part of the morning. The
commands are CONTRIBUTING's; the proofs, `.delegation/m1.13-perf/`.

| Budget | Now | Before | Verdict |
|---|---|---|---|
| The layout's "float, then tile", 100 windows, p99 ≤ 25 µs | scrolling 21.28 µs, dwindle 24.13 µs; every other operation ≤ 16.31 µs; at 1,000 windows ≤ 222.30 µs (300) | M1.7: 19.1 and 23.9 µs | met, by 0.9 µs; a run under load missed it, 29.65 µs, not kept |
| Motion, 4K at 240 Hz on the GPU (ADR-0127) | the still baseline drew 175.3 frames a second, 73 % of the rate | M1.7: 0 missed of 10,000 | not judged: the baseline was not the output redrawn whole, the machine disturbed |
| Motion, 1080p at 240 Hz on llvmpipe (recorded, no pass mark) | still 42 missed of 10,000, motion 576 | M1.7: 190 and 5,755 | ten times fewer missed than at M1.7 |
| A frame's cost, the bench's `game` at equal work, against Umbriel the same day | Yuna 173–183 µs CPU, 194–220 µs GPU, 70.5 MiB; Umbriel 202–206, 203–204, 86.4 MiB | M1.9: Yuna 160–166, 191–196 | met: CPU and memory below, GPU equal |
| At rest, 10 s, an idle Alacritty | 0 frames, 0 wakes, 0 % of a core | 0 | met |
| `yuna mcp`, first frame: GPU 1080p ≤ 100 ms | 110.3 ms, quiet | M1.11: 58.7 ms | missed, cause not isolated ([debt](debt.md#the-mcp-server)) |
| `yuna mcp`, `seat create` on llvmpipe 4K ≤ 100 ms | 128.8 ms, quiet | M1.11: 80.6 ms | missed, cause not isolated |
| `yuna mcp`, memory on llvmpipe 4K: anonymous ≤ 70 MiB (ADR-0100) | 142.2 MiB, anonymous 64.2, alone on its Mesa | M1.11: 93.7, anonymous 64.8, its Mesa shared | met; the file-backed part, 78.0 MiB, as M1.11's 75.9 alone on its Mesa at 1080p |
| `yuna mcp`, every other start and memory phase; ten together for 5 minutes | within their budgets; ten together grew 0.0 MiB | M1.11 | met; the llvmpipe 1080p times disturbed, not judged |
| XWayland's start (no budget) | 30.79 ms cold, Xwayland's PSS 35.3 MiB | M1.8: 28.63 ms, 35.5 MiB | as before |

- **A profile of "float, then tile"** at 100 windows, by valgrind's callgrind (instructions, so
  untouched by the load): 22.8 % of the instructions hash `WindowId`s with the standard
  library's SipHash, 15.4 % in `f64::floor`, 15.4 % in `Area::sizing`, 12.3 % in
  `Area::place_in_slot`. A faster hasher for the layout's maps is the first lead ([PLAN](PLAN.md)).
- **Yuna's memory after an Xwayland on llvmpipe**: it grew 37.0 MiB and kept 22.0 MiB, as at M1.8,
  and the same with glibc told to trim at every free and keep one arena: the memory kept is live,
  or mappings malloc does not own, not glibc's free lists. Heaptrack on Yuna itself read it
  later: [Stage 2's opening design](#stage-2s-opening-design-2026-11-19).
- **Allocations a frame**, which a decision on Rust 1.100's custom allocators would rest on: not
  measured here, heaptrack's traces came out empty under the measures' drivers; measured at
  [Stage 2's opening design](#stage-2s-opening-design-2026-11-19).

## M1.13 — Stage 1's audit fixes (2026-11-18/19)

What the fixes of Stage 1's audit changed, from the runs of the tasks that made them, not measured
again. Machine: the high tier's desktop, Ryzen 7 5800X (16 threads), shared with other sessions'
builds and tests, the one-minute load average given where a run recorded it. Build: the test
stories' debug build, unless a row says release. Base: `6ef69e0`, Stage 1's audit's fixes on top.
No budget of the quality bar is set for these; each is a bound the audit asked, or a cost that
grew faster than the work.

The X11 window manager (`tests/headless/x11_bounds.rs`, each memory story in a process of its
own; load not recorded):

| What | Before | After |
|---|---|---|
| Yuna's memory for 1,500 clipboard changes while a manager is stopped (SIGSTOP) | 27,524 KiB, 18,789 bytes a change | 428 KiB, 292 bytes a change |
| A stopped manager's Xwayland ended | never | 10.1 s after the SIGSTOP; about 11.1 s once the 1 s recheck came |
| Yuna's memory for each unmapped X11 window with long titles | 647 KiB | 35 KiB, the same in five runs; Xwayland's own 194 KiB |
| Long atom names in a selection's targets | 30,508 KiB kept | 1.0 to 1.3 MiB, seven runs |
| A window mapped after a client's made-up `KeymapNotify` | never shown within 10 s | shown within 11 ms |
| Variables in Xwayland's environment | about 200 | 8 |
| Wakes of a manager's watchdog in 12 s at rest, the manager caught up | 1 (`xwayland_timeout`) | 1, the manager's ping that disarms it |
| A manager owed past a bound lowered to 4 KiB | still ran after 4,096 changes | ended 118 ms after the stop, 128 changes later; 30 ms under load |

The flood story's longest round, CPU time of Yuna's thread, debug build:

| Code | Load | Longest round |
|---|---|---|
| The managers' slice kept | 5 to 9 | 27 ms |
| The slice ignored | about 7 | 111 ms |
| The slice ignored, the channel unbounded | about 10 | 308 ms |
| The whole flood in one round | about 90 | 930 ms |
| The slice kept, three runs | 85 to 125 | 629 ms, 1.08 s, 361 ms |
| The slice kept, three runs beside a release build | 89 to 146 | 726, 598, 769 ms |

No bound on a debug round's CPU time tells the slice from one huge round under load: the story
now checks that at most 2 rounds in a row, each begun when the sentinel's frame was due, end
without it, and prints the frames a second; the 16 ms a round stays checked in a release build
alone.

Yuna's side of XWayland, disturbed, load 20 to 190:

| What | Before | After |
|---|---|---|
| A window whose minimum size passes every output | configured 32,766 × 32,766, never listed | configured 2880 × 1620, listed |
| Menus drawn by one program on five X11 connections | 320 | 256, `MAX_MENUS_PER_XWAYLAND` |
| An X11 drag released onto a Wayland window, the idle story | dropped into the hidden X11 window | 17 passes in 20 at a load of about 30 before the story held its source; then every run, the race left as debt |
| Pairings over the X11 window and menu stories | | 1,024 with the commit first, 27 with the serial first |

The core's costs (`tests/headless/core_costs.rs`), release builds, before and after run in turn,
three rounds; disturbed, load 30 to 41, so the ratios hold and the figures are upper bounds:

| What | Before | After |
|---|---|---|
| One commit of a synchronised chain of 1,000 subsurfaces | 479, 326, 417 ms | 297, 158, 136 ms |
| The same, a chain of 2,000 | 2.86, 1.38, 1.52 s | 1.24, 0.99, 1.73 s, most of it Smithay's |
| One commit of a fan of 4,000 subsurfaces | 841, 629, 582 ms | 39, 35, 47 ms |
| An arrangement and its frame, 10,000 windows asked, 9,000 refused, 15 each | 12.4 to 41.2 ms | 4.7 to 27.0 ms, 4.7 to 5.8 ms in 12 of 15 |
| 200 first commits of a new client, 1,000 windows on the seat | 94.7, 168.3, 134.0 ms | 7.8, 6.8, 4.2 ms |
| The same, 4,000 windows on the seat | 928.8, 454.5, 372.3 ms | 1.9, 3.2, 2.3 ms |

A seat's input and descriptors (`tests/headless/input_bounds.rs`, `tests/command_line.rs`), load
35 to 41 for the stories run three times:

| What | Before | After |
|---|---|---|
| A new client while one client fills Yuna's table of 256 descriptors | Yuna exits with 1, every client lost | Yuna lives, 0 to 2 clock ticks every 200 ms; the client waiting is served once the other leaves |
| `yuna --headless`'s soft limit of open files, started at 256 under a hard 524,288 | 256 | 524,288; its program is given 256 |

The MCP server (`tests/mcp.rs`, `tests/headless/mcp.rs`), load 20 to 49 for the stories run three
times:

| What | Before | After |
|---|---|---|
| An accessibility walk's names, 21 nodes | 66,060,288 bytes | 21,063 bytes |
| A reply to `clipboard get` of 1 MiB of control characters | 13,632,031 bytes | 2,796,749 bytes |
| The replies queued while calls that waited were answered | 16,802,706 growing to 16,863,634 bytes, past the 16 MiB bound | past it by one reply at most, the other answers held until the client reads |
| Peak memory of the story of an 8,192 × 8,192 output | | 356,332 kB, against 134,548 kB for another MCP story |

Opium, `crates/yuna/tests/opium.rs` against Opium's package at `d5b0b3d`, on 2026-11-18 by hand;
on GitHub's runner on 2026-11-19, its first run, the build took 29 minutes and the test's step 12,
its build included, the story 16.4 s:

| What | Figure |
|---|---|
| Opium's build from its Nix package, its dependencies from the binary cache, load 24 to 38 | 14 min 11 s |
| The test, three runs in a row, load 13 to 20 | 21.17, 23.88, 19.32 s |
| Opium's window shown after `spawn` | 0.9, 2.1, 1.0 s |
| Frames Yuna drew after the click, until quiet | 15, 14, 24 |
| `seat close` answered | 127, 114, 82 ms |
| Then 10 s of rest | 0 context switches in Yuna's 36 to 39 threads; 0 frames, callbacks, configures, commits and wake-ups |

Mutation testing of the models, cargo-mutants 27.1.0, `--jobs 4 --timeout-multiplier 3`, load 8
to 40: the mutants that survived the audit in the functions the new tests cover, then those still
missed; a timeout is a mutant that hung the tests.

| Where | Before | After: missed | After: timeouts |
|---|---|---|---|
| `yuna-layout/src/geometry.rs` | 37 | 0 | 0 |
| the rest of `yuna-layout` | 103 | 12, argued equivalent | 25 |
| `yuna-motion` | 63 | 30 | 1 |
| `yuna/src/keymap.rs` | 18 | 0 | 0 |
| `yuna/src/xwayland/drag_session.rs` | 8 | 0 | 1 |

## M1.12 — Drags between X11 and Wayland (2026-11-18)

`qml_drags_text_and_a_uri_between_x11_and_wayland` (`crates/yuna/tests/applications.rs`), on
the owner's desktop machine, a debug build of M1.12 after its closing review's fixes, llvmpipe,
one agent seat at 1920 × 1080 and scale 1.5: Qt 6's `qml` on X11 and on Wayland side by side, three drags through MCP's
pointer, each of 24 moves, Wayland to Wayland, X11 to Wayland and Wayland to X11. Each dropped
the text and the URI it offered. Then 10 s of rest: 0 context switches in Yuna's 36 threads, 0
frames, frame callbacks, configures, commits and wake-ups. The test took 17 s. No budget of the
quality bar is set for a drag; the bar's rest holds after them.

## M1.11 — `yuna mcp` with a real MCP client (2026-11-18)

Claude Code 2.1.318, `claude -p` with Sonnet 5.5 and `yuna mcp` as its only MCP server, no other
tool, Yuna's Nix package (llvmpipe, 1920 × 1080 at 60 Hz, scale 1), the programs on a throwaway
home, asked in plain words to do M1.11's done-when.

- **At `547fdf3`**: the protocol error found (`wl_subcompositor`, object 5, code 0, "Surface already
  has a role.", through `events` and `spawn list`) and its log read; then Yuna died of SIGSEGV as
  soon as `gtk4-demo` drew with the machine's GPU, accessibility on or off
  ([ADR-0098](adr/0098-on-llvmpipe-dmabufs-offered-for-no-device-and-checked-as-llvmpipe-maps-them.md)).
  17 turns, 0.14 USD.
- **At `85b9d90`, after the fix**: all five steps passed in 30 turns, 0.19 USD: the error found; the
  "Message Dialog" button found in the accessibility tree and pressed at its centre, the dialog
  opened and closed by its Cancel button; the window moved to the second output through a named
  workspace, the output removed, the window hidden with its workspace until shown, then captured;
  the seat closed with nothing left running.
- What got in its way: no tool moves a window to an output; a removed output's windows are hidden
  with their workspace, which only a refused capture tells; a click tells nothing of what it
  pressed. They are in the PLAN's ideas.

## M1.11: the rest auditor (2026-11-18)

What the rest auditor costs Yuna (`rest.rs`), measured by `crates/yuna/examples/rest_cost.rs` in
a release build of the rest auditor on `36994d8`, uncommitted. One agent seat, one output of
640 × 480 at 60 Hz and scale 1 that nothing draws on, on a manual clock; the clients connect
through socket pairs and send `wl_display.sync`, or commit a surface without a role. Each case
timed 10,000 times. Machine: Ryzen 7 5800X (16 threads), Linux 7.3.1. **Not disturbed**: the
one-minute load average read 0.30 before and after, no process above 3.2 % of a core; the
five-minute average, 3.04, still fell from other sessions' builds before
(`.delegation/m1.11-rest-auditor-2/18`, local).

| Clients | Case | Median | p99 | Longest |
|---|---|---|---|---|
| 10 | naming, one ready | 0.43 µs | 0.44 µs | 7.3 µs |
| 10 | naming, all ready | 0.99 µs | 1.01 µs | 25 µs |
| 10 | round, one ready | 6.67 µs | 9.55 µs | 26 µs |
| 10 | round, one commit | 6.51 µs | 6.78 µs | 23 µs |
| 10 | round, 100 commits | 81.7 µs | 88.3 µs | 215 µs |
| 100 | naming, one ready | 0.48 µs | 0.50 µs | 7.2 µs |
| 100 | naming, all ready | 6.60 µs | 6.91 µs | 36 µs |
| 100 | round, one ready | 7.01 µs | 9.69 µs | 14 µs |
| 100 | round, one commit | 6.79 µs | 7.09 µs | 26 µs |
| 100 | round, 100 commits | 82.7 µs | 87.9 µs | 116 µs |

- **Naming**: after a wake of the display, a wait of no time on the auditor's epoll and a count
  for each client ready. With one client ready, as when one program draws, it costs under half a
  microsecond at 10 and at 100 clients: the epoll gives the ready clients alone, never a walk of
  all. Every client ready costs about 65 ns a client.
- **A round**, one client's request read and answered, every count it feeds included: the naming
  is 6 to 7 % of it. The round grows by 0.3 µs from 10 to 100 clients.
- **A commit** costs 0.76 µs at 10 clients and 0.77 µs at 100: the batch of 100 against one,
  divided by 99, Yuna's whole handling of a commit of a surface without a role, its client named
  and its commit counted, included. Its client is read once for the seat's commits and the
  auditor together; the auditor's own share, a map's lookup by the client's number, is not
  measured apart, nor a round without the auditor, which cannot be turned off.
- Two earlier runs, on `5200b93` and disturbed at loads of 6.55 and 24.5, gave the naming with one
  client ready at 0.47 µs and 0.68 µs at 10 clients (`.delegation/m1.11-rest-auditor/02`, `/11`,
  local).

## M1.11 — `yuna mcp`, one and many (2026-11-18)

What agents' Yunas cost: one `yuna mcp` alone, and N `yuna mcp` with a seat each against one
`yuna mcp` with N seats, the figures Stage 2's choice of
[ADR-0078](adr/0078-agents-seats-in-one-yuna-frozen-until-stage-2s-core.md) and the ROADMAP's
budgets of `yuna mcp` rest on
([ADR-0082](adr/0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md), item
25). Measured by `crates/yuna/examples/instances.rs`, whose documentation says how each figure is
read, in a release build of `264087e`, the example uncommitted. Machine as in M1.9: Ryzen 7 5800X
(16 threads), 32 GB, RX 6900 XT on amdgpu, Linux 7.3.1, Mesa 26.2.6. Each seat's output is
1920 × 1080 at 60 Hz and scale 1; the starts and the seats together have one series more at
Yuna's default, 3840 × 2160 at 240 Hz and scale 1.5. Yuna draws on llvmpipe, `yuna mcp`'s
default, or with `--gpu` on the render node. Each seat's client is Alacritty 0.17.0, in the applications' tests' environment, its cursor
still and its child `sleep infinity`: it draws its window and rests. It draws on llvmpipe on both
of Yuna's devices, so that it is the same client in every run. No Xwayland started: Alacritty is a
Wayland client.

```sh
nix develop -c cargo build --release -p yuna --bin yuna --example instances -p yuna-process --bin yuna-init
nix develop -c env TMPDIR=<folder> target/release/examples/instances --phase start
nix develop -c env TMPDIR=<folder> target/release/examples/instances --gpu --phase together
nix develop -c env TMPDIR=<folder> target/release/examples/instances --phase together --output 3840x2160@240,1.5
nix develop -c env TMPDIR=<folder> target/release/examples/instances --phase soak
```

Judged against [ADR-0100](adr/0100-the-budgets-of-yuna-mcp-at-their-conditions.md)'s budgets, at
their conditions, one seat and no program: every quiet start and every instance at rest meets
them, at 1080p and at 4K, but the start at 4K on the GPU, measured only disturbed (126 ms at the
longest, [debt](debt.md)). With a program open, as the seats together run, no budget applies: the
program's buffers are its own. Ten instances together grow nothing in five minutes.

**Disturbed.** Other sessions' test suites ran through most of the runs, from 04:28 to 05:59 UTC,
at times on all 16 threads. A window is disturbed when the other programs used more than 2 cores
or 10 % of the GPU on average (`yuna_bench::machine`); each table says which. A disturbed window's
times are not a budget's evidence. Its memory figures stand, with one caveat. `Pss` gives each
process a share of the pages it maps with others, and other sessions' tests load the shell's Mesa
from the same store path, so they lower Yuna's `Pss_File`. Each reading counts those processes,
"others on its Mesa". `Pss_Anon`, which no other program shares, does not move with them. No page
was swapped out at any reading that reads `SwapPss`, from run `06` on. The proofs are kept locally
in `.delegation/m1.11-instances/`: each run's command, its output, and the machine's state before
and after.

### One start

Each of the 20 starts of a kind is a new `yuna mcp`, its `seat create` written at once. The
figures are the time from the spawn to the reply, read as it arrives, and to the end of the seat's
output's first frame, at the time of Yuna's `frame drawn` log line. Then Yuna at rest with no
client: its own memory (`Pss_Anon` + `Pss_File`,
[ADR-0077](adr/0077-the-budgets-of-a-frame-memory-and-rest-set-from-the-rivals.md)), of it the
anonymous part, and its GPU memory (DRM `resident-vram` + `resident-gtt`). *Cold*: a new home each
time, so Mesa's shader cache is empty, as an agent's thrown-away folders leave it (ADR-0082, item
27). *Warm*: one home, which a first start filled.

| Device, output | Start | Reply: median, longest | First frame: median, longest | Own memory, median (anonymous) | GPU memory | Others on its Mesa | Other programs | Run |
|---|---|---|---|---|---|---|---|---|
| llvmpipe, 1080p | cold | 75.3, 88.7 ms | 105.5, 113.5 ms | 116.6 MiB (40.7) | none | at 5 of 20 starts | 1.19 cores, quiet | `10` |
| llvmpipe, 1080p | warm | 51.7, 70.6 ms | 67.2, 87.5 ms | 72.6 MiB (34.3) | none | 15 of 20 | 3.80, disturbed | `10` |
| GPU, 1080p | cold | 46.8, 52.2 ms | 58.7, 60.9 ms | 83.3 MiB (19.4) | 26.5 MiB | 0 of 20 | 0.08, quiet | `14` |
| GPU, 1080p | warm | 44.0, 430.7 ms | 56.6, 445.5 ms | 81.2 MiB (18.8) | 26.5 MiB | 5 of 20 | 3.61, disturbed | `14` |
| llvmpipe, 4K | cold | 80.6, 88.6 ms | 102.2, 110.6 ms | 93.7 MiB (64.8) | none | 20 of 20 | 0.64, quiet | `15` |
| llvmpipe, 4K | warm | 61.7, 124.1 ms | 68.3, 136.6 ms | 97.2 MiB (58.8) | none | 20 of 20 | 6.19, disturbed | `15` |
| GPU, 4K | cold | 77.0, 119.7 ms | 79.9, 126.0 ms | 59.4 MiB (19.5) | 50.1 MiB | 20 of 20 | 9.90, disturbed | `16` |
| GPU, 4K | warm | 45.5, 79.7 ms | 48.3, 84.7 ms | 51.9 MiB (18.8) | 50.1 MiB | 19 of 20 | 3.98, disturbed | `16` |

- The quiet cold starts draw their first frame in 106 ms on llvmpipe at 1080p, 114 ms at the
  longest; 102 ms at 4K; 59 ms on the GPU at 1080p, 61 ms at the longest. The reply comes 12 to
  30 ms before the frame. An empty output's first frame is a clear, which costs llvmpipe no more
  at 4K than at 1080p.
- A warm shader cache saves llvmpipe 34 to 38 ms of the first frame and 6 MiB of anonymous
  memory, though its warm runs were disturbed.
- Alone on its Mesa at 15 of 20 starts on llvmpipe and at all 20 on the GPU, Yuna's own memory is
  116.6 MiB on llvmpipe and 83.3 MiB on the GPU, at 1080p. In the other rows, the other processes'
  shares lower it, to between 51.9 and 97.2 MiB; its anonymous part does not move with them. On
  the GPU it equals the desktop Yuna's of M1.9, 83.6 to 84.0 MiB with 15 windows.
- Earlier runs, disturbed by 2.0 to 15.6 cores, drew their cold first frames in 108 to 118 ms on
  llvmpipe and in 73 to 185 ms on the GPU, at 1080p (`01`, `02`, `04`, `06`, `11`). Their
  anonymous memory is the same within 0.4 MiB, in each run but `01`, which did not read it.

### N seats together

For N = 1, 2, 4, 6, 8 and 10, the N seats start together, as N `yuna mcp` with a seat each, then
as one `yuna mcp` with N seats: N spawns, or N `seat create` written at once, then each seat's
Alacritty through `spawn` once its seat has replied. The time runs from the first spawn to the end
of the frame that first shows the last seat's Alacritty. Then 60 s at rest. † marks a disturbed
case.

| N | llvmpipe, 1080p: N Yunas | 1 Yuna | GPU, 1080p: N Yunas | 1 Yuna | llvmpipe, 4K: N Yunas | 1 Yuna | GPU, 4K: N Yunas | 1 Yuna |
|---|---|---|---|---|---|---|---|---|
| 1 | 281 ms | 291 ms | 253 ms † | 548 ms † | 391 ms † | 372 ms † | 414 ms † | 334 ms † |
| 2 | 294 ms | 308 ms † | 447 ms † | 477 ms † | 386 ms † | 418 ms † | 249 ms † | 357 ms † |
| 4 | 411 ms | 356 ms † | 714 ms † | 546 ms † | 394 ms † | 552 ms | 395 ms † | 638 ms † |
| 6 | 372 ms | 394 ms | 973 ms † | 1,753 ms † | 408 ms | 587 ms | 649 ms † | 329 ms † |
| 8 | 355 ms | 450 ms | 4,202 ms † | 399 ms † | 455 ms | 767 ms † | 327 ms | 361 ms |
| 10 | 410 ms | 521 ms † | 1,899 ms † | 547 ms † | 584 ms † | 1,399 ms † | 371 ms | 467 ms |

Runs `17`, `09`, `12` and `13`, in the order of the columns; a first series on llvmpipe at 1080p,
`05`, was disturbed in 11 of its 12 cases.

- At N = 1 both columns are the same set-up: 281 and 291 ms give the noise. At 6 seats and more,
  in each case quiet in both columns, N Yunas show every seat's client sooner than one Yuna, by
  22 to 179 ms. They start side by side, where one Yuna makes its seats one after another: at 8
  seats on llvmpipe at 1080p, one Yuna's last seat replied at 151 ms, the 8 Yunas' last at 81 ms
  (`17`); at 10 seats on the GPU at 4K, 135 and 75 ms (`13`).
- When other programs take the cores, the N Yunas compete for them, and some disturbed cases
  turn the other way: on the GPU at 1080p, 8 Yunas took 4.2 s, one Yuna 0.4 s (`09`).

The memory at rest. Per agent is the growth from 1 to 10, divided by 9.

| Device, output | The Yunas' anonymous: N Yunas, 1 → 10 | 1 Yuna, 1 → 10 seats | Per agent: its own Yuna | a seat | Everything at 10, `Pss`: N Yunas, 1 Yuna | The GPU's: N Yunas, 1 → 10 | 1 Yuna, 1 → 10 seats |
|---|---|---|---|---|---|---|---|
| llvmpipe, 1080p (`17`) | 45.3 → 451.3 MiB | 45.3 → 155.1 MiB | 45.1 MiB | 12.2 MiB | 1,084.4, 784.9 MiB | none | none |
| GPU, 1080p (`09`) | 20.1 → 205.5 MiB | 20.6 → 24.9 MiB | 20.6 MiB | 0.5 MiB | 852.7, 663.2 MiB | 36.9 → 368.9 MiB | 36.9 → 154.0 MiB |
| llvmpipe, 4K (`12`) | 80.8 → 810.4 MiB | 80.9 → 507.5 MiB | 81.1 MiB | 47.4 MiB | 1,794.8, 1,446.0 MiB, the second beside 16 others on its Mesa | none | none |
| GPU, 4K (`13`) | 20.8 → 203.1 MiB | 19.8 → 24.8 MiB | 20.3 MiB | 0.6 MiB | 1,197.4, 1,013.9 MiB | 83.6 → 835.6 MiB | 83.6 → 516.1 MiB |

- "Everything" is the processes under the Yunas: the Yunas, each Alacritty and its `sleep`. Each
  Alacritty holds about 46 MiB of anonymous memory, the same in both cases.
- An agent's own Yuna costs more than a seat of a shared one. On llvmpipe it costs 33 to 34 MiB
  more of anonymous memory, at both sizes. On the GPU it costs 20 MiB more of anonymous memory,
  and 24 MiB at 1080p or 36 MiB at 4K more of the GPU's. At ten agents, everything's `Pss` is
  300 MiB more on llvmpipe at 1080p, and 190 MiB more on the GPU with 215 MiB more of the GPU's
  memory; at 4K, 184 and 320 MiB more on the GPU.
- A seat of a shared Yuna costs 12 MiB at 1080p and 47 MiB at 4K of the process's memory on
  llvmpipe, and 13 MiB and 48 MiB of the GPU's on the GPU: about its output's buffer and its
  window's texture, by their sizes.
- Shared library pages count once across the Yunas: at ten, each Yuna's `Pss` is 53.6 MiB on
  llvmpipe and 28.9 MiB on the GPU at 1080p, against 90.6 and 63.6 MiB for a Yuna alone with its
  client.
- At rest, every one of the 60 windows of 60 s, in the five series, drew 0 frames, and everything
  under the Yunas used 0.0 ms of CPU. The anonymous memory after the window equalled the memory
  before it in 59 of them, and was 0.1 MiB less in the last.

### Ten together for 5 minutes

Ten `yuna mcp`, each with a seat and Alacritty, at 1080p, held at rest for 300 s, their memory read
every 30 s. No other process mapped the shell's Mesa at any reading.

| Device | Everything, `Pss` (anonymous): at 0 s, at 300 s | The Yunas' own: at 0 s, at 300 s | The GPU's | Furthest from 0 s at a reading | Frames, CPU | Other programs | Run |
|---|---|---|---|---|---|---|---|
| llvmpipe | 1,089.9 (915.2), 1,088.8 (915.2) MiB | 501.4, 500.7 MiB | none | −1.0 MiB | 0, 0.0 ms | 11.48 cores, disturbed | `07` |
| GPU | 851.5 (666.7), 851.4 (666.7) MiB | 251.4, 251.3 MiB | 368.9 MiB at each reading | +0.5 MiB | 0, 0.0 ms | 15.41 cores, disturbed | `08` |

Nothing grows: the anonymous memory and the GPU's are the same at every reading, and the file
pages move by a megabyte at most. At rest the ten use nothing, so nothing they share is contended;
started together, the last of ten quiet Yunas replied at 96 ms, against 70 ms for one alone
(`17`).

## M1.11 — The events' look (2026-11-18)

What `yuna mcp`'s look for events costs a round (`mcp/events.rs`), measured by
`crates/yuna/examples/events_look.rs` in a release build of branch `m1.11-events` after
`6e271a3`, its correction round uncommitted. One agent seat, one output of 1920 × 1080 at 60 Hz
and scale 1, on a manual clock; the windows from clients of the example's own, 1,000 a client at
most, each 64 × 64 pixels. Each case timed 1,000 times, the look alone. Machine: Ryzen 7 5800X
(16 threads), Linux 7.3.1. **Disturbed**: the one-minute load average read 15.8 before and 16.5
after; other sessions' tests ran meanwhile, one of SlimeEngine at 730 % of a core and another
worktree's Yuna tests (`.delegation/m1.11-events-2/13`, local).

| Windows | Case | Median | p99 | Longest |
|---|---|---|---|---|
| 100 | no change | 0.1 µs | 0.1 µs | 0.5 µs |
| 100 | a frame | 0.2 µs | 0.4 µs | 1.7 µs |
| 100 | a title | 130 µs | 209 µs | 2.5 ms |
| 1,000 | no change | 0.1 µs | 0.1 µs | 0.5 µs |
| 1,000 | a frame | 0.2 µs | 0.4 µs | 0.8 µs |
| 1,000 | a title | 4.4 ms | 8.4 ms | 28 ms |
| 2,000 | no change | 0.1 µs | 0.1 µs | 0.7 µs |
| 2,000 | a frame | 0.2 µs | 0.3 µs | 0.6 µs |
| 2,000 | a title | 11 ms | 29 ms | 38 ms |

- **No change** and **a frame**, one window's buffer committed and its output refreshed, as a game
  draws: the look reads the compositor's description generation and stops, at any count.
- **A title**: every window and output described and compared, one event recorded. The comparison
  is linear; describing the windows is not: `Layout::window` walks the windows of its workspace
  for each window, so the cost grows with their square. At 1,000 windows a look after a change
  takes a 240 Hz frame's time ([debt](debt.md#the-mcp-server)).
- The checker's measure of the first comparison alone, which searched every window's list for
  each window seen before, gave 2.41 ms at 2,000 windows, disturbed too
  (`.delegation/m1.11-events-check/01`, local).

## M1.11 — A keyboard layout's change (2026-11-18)

`crates/yuna/examples/layout_time.rs`, on M1.11's keyboard layouts before their commit (base
`6e271a3`): Yuna in the example's own process, on the manual clock, with one agent's seat and no
client. It times `Compositor::set_keyboard_layout` from the call to its return, on the state
thread: XKB's compile from the names, Yuna's reading of the keys, Smithay's compile from the
keymap's text and its keymap file. 20 changes to each layout in turn, after one change of each
to warm the file cache. Then `Compositor::type_text`, 20 calls of a line: plain, and with Num
Lock on, a state whose keys `type` reads again at each call. Machine: Ryzen 7 5800X, Linux
7.3.1. Other programs used 0.05 cores in the debug run and 0.07 in the release run: not
disturbed.

```sh
nix develop -c cargo run -p yuna --example layout_time
nix develop -c cargo run --release -p yuna --example layout_time
```

A change, median and longest:

| Layout | Release | Debug |
|---|---|---|
| `fr` | 2.72, 2.75 ms | 4.26, 4.31 ms |
| `de` | 2.78, 2.81 ms | 4.31, 4.35 ms |
| `us,ru`, `grp:alt_shift_toggle` | 3.15, 3.17 ms | 6.45, 6.54 ms |
| `us` | 2.57, 2.62 ms | 4.08, 4.11 ms |
| The limit: `us,fr,de,ru`, 14 `grp:` options in 247 bytes | 5.04, 5.09 ms | 11.04, 11.13 ms |
| All 100 changes | 2.78, 5.09 ms | 4.31, 11.13 ms |

- The first change to each layout, from a cold file cache: 2.5 to 5.1 ms in release, 4.0 to
  11.1 ms in debug.
- XKB's compile alone, the same in both builds: 1.4 to 2.8 ms from the names, 0.7 to 0.9 ms from
  the keymap's text.
- **Over 10 ms**: only the limit, in a debug build. Its key tables, four groups of them, are most
  of the difference from release.

`type`, one call, median and longest:

| Line | Release, plain | Release, Num Lock | Debug, plain | Debug, Num Lock |
|---|---|---|---|---|
| 63 characters on `us` | 0.05, 0.06 ms | 0.17, 0.19 ms | 0.40, 0.43 ms | 1.46, 1.47 ms |
| The same and `é ж`, 67 characters on the limit | 0.06, 0.07 ms | 0.46, 0.48 ms | 0.46, 0.49 ms | 3.69, 3.75 ms |

Earlier runs, on code since changed, before one compile took the place of two and the scans
shared their xkb states:

| Build | Median, longest | Other programs | Disturbed |
|---|---|---|---|
| Debug | 9.46, 23.99 ms | 10.5 cores | yes |
| Debug | 10.07, 17.95 ms | 13.3 cores | yes |
| Debug | 4.51, 10.11 ms | 2.9 cores | yes |
| Release | 5.54, 12.70 ms | 11.3 cores | yes |
| Debug | 4.01, 6.40 ms | 0.02 cores | no |
| Release | 2.76, 3.66 ms | 0.08 cores | no |

Not measured: a change with clients connected, each of which is sent the keymap's file; a
change while a program types.

## M1.11: accessibility at rest (2026-11-18)

Whether anything runs in Yuna or in a seat's accessibility bus once an agent has read a tree.
`yuna mcp`, debug build of the M1.11 accessibility work on `6e271a3`, on the desktop (Ryzen 7
5800X, Linux 7.3.1, dbus 1.16.2 and GTK 4.24.0 of the shell). The test
`yuna_and_the_bus_rest_once_a_tree_is_read` (`crates/yuna/tests/mcp.rs`) starts `gtk4-demo
--run=dialog` with `accessibility: true` on llvmpipe and lavapipe, finds its "Message Dialog"
button, waits until Yuna and the daemon have gone 6 s without a context switch, then reads the
context switches of every thread of each, `/proc/<pid>/task/*/status`, before and after 30 s.

| What | Settled after the walk | Yuna over 30 s | dbus-daemon over 30 s |
|---|---|---|---|
| A walk of 24 nodes | 5.1 s | 0 context switches (289 → 289) | 0 (54 → 54) |

- The daemon wakes once after a walk, up to its reply timeout, 5 s, later: its timer of calls
  waiting for a reply stays armed when the replies come, fires once, finds nothing and stops
  (dbus 1.16.2, `bus/expirelist.c`). A first run that waited 2 s of quiet saw that one wake,
  dbus-daemon 1 context switch and Yuna 0 over 30 s.
- Disturbed: other sessions' builds kept the load average at 28 to 40 during both runs. A process
  at rest does not switch context under load; nothing here is a time.
- Not measured: a walk's time on a large tree, Qt's programs at rest, several programs on one
  bus.

## M1.10 — A program's presentation in Yuna against a headless sway (2026-11-17)

uwui's own `scripts/measure.py`, at the revision `flake.nix` pins (`fb77f0d`), measures `vkcube`
in each compositor, from outside, as uwui measures its programs: the frames the compositor
presents, counted through `wlr-screencopy`'s copies with damage, each timed by the compositor's
`ready`; its threads' CPU from `/proc`; the GPU's load and power from amdgpu. In sway, its
default mode: a headless sway 1.12 of its own, GLES2 on the GPU. In Yuna, `--display`, on `yuna
--headless --agent-seat --gpu`, release build of commit `d8ef6d1`. Both at 3840 × 2160, 240 Hz,
scale 1.5; `vkcube --wsi wayland` on RADV, its window alone on the output; 2 s, then 10 s
measured. Machine as in M1.9: Ryzen 7 5800X, RX 6900 XT, Linux 7.3.1, Mesa 26.2.6. Two runs,
from the bench's shell (`nix develop .#bench`): the processor idle at 99 to 100 % by `vmstat`
before each, no game, the GPU at 0 %; another session's `cargo test` was started but idle.

| Run | Compositor | Frames in 10 s | Rate | p50 | p95 | p99 | Longest | Compositor's CPU | GPU busy | GPU power |
|---|---|---|---|---|---|---|---|---|---|---|
| 1 | sway | 2,439 | 243.9 Hz | 4.10 ms | 4.11 ms | 4.13 ms | 4.39 ms | 5.8 % of a core | 3.9 % | 36.2 W |
| 1 | Yuna | 2,400 | 240.0 Hz | 4.17 ms | 4.17 ms | 4.17 ms | 4.17 ms | 5.2 % | 5.4 % | 35.6 W |
| 2 | sway | 2,442 | 244.2 Hz | 4.09 ms | 4.11 ms | 4.13 ms | 4.70 ms | 5.4 % | 2.8 % | 36.7 W |
| 2 | Yuna | 2,400 | 240.0 Hz | 4.17 ms | 4.17 ms | 4.17 ms | 4.17 ms | 5.0 % | 3.4 % | 35.5 W |

- Yuna presents at its output's rate exactly, every interval one refresh of 240 Hz, on its own
  clock ([ADR-0023](adr/0023-frames-presentation-and-the-clock.md)). wlroots' headless output, sway's,
  draws whole milliseconds after each commit, 4 ms at 240 Hz, so about 244 frames a second
  ([survey](survey.md#the-rivals-measured)), which uwui's measurements record as 243 Hz.
- The compositor's CPU includes the copies `measure.py` asks, one a frame, of a single pixel;
  its share is close in both. The GPU figures are the card's whole, a few percent either way.
- Not measured: a program at its own rate below the output's, a pointer in motion, Xwayland's
  programs; the figures of one machine.

## M1.9 — The rivals headless, at equal work (2026-11-16)

The bench (`crates/yuna-bench`, [ADR-0075](adr/0075-the-rivals-measured-headless-now-on-a-real-display-at-stage-2s-exit.md)),
commit `627f160`, every recipe at equal work (effects, wallpaper and XWayland off), every scenario,
three runs of each case in a random order (seed `1794809641392719660`), 189 cases from 06:14 UTC,
none failed, none disturbed by other programs. Machine as in M1.4's B4: Ryzen 7 5800X, RX 6900 XT,
Linux 7.3.1, Mesa 26.2.6, every compositor also loading nixpkgs' libgbm 26.1.3; the GPU's level `high`, as the owner set it. Every compositor on the
render node, one output at 3840 × 2160, 240 Hz, scale 1.5, read back from the compositor. Versions:
sway 1.12 on wlroots 0.20.2 (GLES2, and Vulkan as sway-vulkan), dwl 0.9, mango 0.18.4, Umbriel
`d171ccb`, Hyprland 0.57.1 (inside a dwl parent counted outside its core, without realtime
scheduling), KWin 6.8.2, Mutter 51.0, Yuna on Smithay's GLES. Command:

```sh
nix develop .#bench -c cargo run --release -p yuna-bench -- headless \
  --compositor sway,sway-vulkan,kwin,yuna,dwl,mango,umbriel,hyprland,mutter \
  --configuration equal-work --scenario rest,game,film,pacing,motion --runs 3
```

The lowest and highest of the three runs. wlroots' headless backend draws 4 ms after each commit,
so its rivals run at up to 250 frames a second where the others hold 240: costs a second compare
only within one pace; costs a frame, from exact counts, compare across.

**A game**: mpv fullscreen, a 240-frame-a-second clip drawn with Vulkan on radv, 10 s; frames
counted by mpv in the window itself.

| Compositor | Frames a second | CPU a frame | GPU a frame | PSS |
|---|---|---|---|---|
| Yuna | 240 | 160–166 µs | 191–196 µs | 69.4–69.5 MiB |
| Umbriel | 242 | 198–200 µs | 203–207 µs | 86.3–86.6 MiB |
| Hyprland | 239 | 210–214 µs | 336–343 µs | 126 MiB |
| KWin | 240 | 244–247 µs | 332–336 µs | 189–192 MiB |
| Mutter | 240 | 248–249 µs | 289–292 µs | 91.6–91.7 MiB |
| sway | 244 | 150–153 µs | 215–218 µs | 76.8–77.0 MiB |
| sway on Vulkan | 242 | 169–170 µs | 290–296 µs | 62.3 MiB |
| dwl | 244 | 150–152 µs | 215–217 µs | 70.5–70.6 MiB |
| mango | 244 | 156–157 µs | 216–219 µs | 78.2–78.5 MiB |

**At rest**, still windows, 60 s after 5 s: no compositor used GPU time, and those whose frames
were counted drew none (Mutter's were not counted; those counted by capture, a lower bound, showed
none). Wake-ups a second: Umbriel 10.1 (its timer for hidden windows), Hyprland 3.5 to 3.6, mango
0.03; Yuna, sway, sway on Vulkan and dwl used no CPU time at all in the window, so none of their
threads woke; KWin and Mutter used 0.07 to 0.15 ms in each, their wake-ups not all seen.

Memory after the rest window, in MiB, the lowest and highest of the three runs, and its growth a
window from 1 to 150 windows (the means' difference over 149; for Yuna and Hyprland, whose figures
are near, the range over every pair of runs in brackets): the process's own (`Pss_Anon` +
`Pss_File`); the clients' `wl_shm` buffers it holds mapped (`Pss_Shmem`); its GPU memory, the
kernel's DRM `resident-vram` + `resident-gtt`. A window's size depends on each compositor's layout,
which the series did not record.

| Compositor | Process: 1 / 15 / 150 windows | A window | Clients' buffers at 15 | A window | GPU: 1 / 15 / 150 windows | A window |
|---|---|---|---|---|---|---|
| Yuna | 83.6–83.7 / 83.6–84.0 / 84.9–85.1 | 0.0087 (0.0075–0.0103) | 30.4 | 0.31 | 83.6 / 115.1 / 147.1 | 0.43 |
| Umbriel | 102.1–102.4 / 102.5–102.8 / 105.5–105.7 | 0.0225 | 0 | 0 | 124.1 / 364.0 / 2,526.6 | 16.1 |
| Hyprland | 131.7–131.9 / 131.8 / 132.7–132.9 | 0.0063 (0.0054–0.0079) | 0 | 0 | 427–429 / 1,159–1,161 / 772–774 | 2.31 |
| KWin | 206.8–208.7 / 207.3–209.4 / 211.9–212.8 | 0.029 | 39.6 | 2.64 | 59.9 / 115.4 / 523.0 | 3.11 |
| Mutter | 107.2–107.3 / 108.3 / 112.2 | 0.034 | 39.6 | 2.64 | 109.5 / 164.3 / 577.9 | 3.14 |
| sway | 93.9–94.0 / 94.4–94.7 / 97.3–97.5 | 0.023 | 0 | 0 | 163.7 / 260.2 / 874.3 | 4.77 |
| sway on Vulkan | 84.2 / 84.4–84.5 / 86.8 | 0.017 | 0 | 0 | 255.2 / 347.9 / 1,402.7 | 7.70 |
| dwl | 85.4–85.5 / 86.9–87.2 / 89.4–89.5 | 0.027 | 0 | 0 | 164.0 / 196–200 / 633.9 | 3.15 |
| mango | 94.6–94.8 / 95.6–96.0 / 100.3–100.5 | 0.038 | 0 | 0 | 757 / 1,482 / 3,785–3,896 | 20.7 |

**Start**, from the compositor's start to the sign of its being ready (a log line, a D-Bus name or
a reply, each recipe's own), polled every 50 ms, so accurate to about 50 ms and not one method
across compositors; the lowest, median and highest of the series' 18 to 21 starts each: Yuna 61,
71, 71 ms; dwl 76, 76, 126 ms; sway on Vulkan 101, 106, 111 ms; sway 86, 126, 127 ms; mango 121,
131, 131 ms; Mutter 126, 192, 237 ms; Umbriel 186, 236, 287 ms; KWin 237, 247, 247 ms; Hyprland
with its parent 321, 331, 336 ms.

**Pacing**, `weston-presentation-shm` in a small window, 10 s: no presentation more than 1.5
periods after the last, for any. Yuna, KWin, Mutter and Hyprland present at 4,166 µs (their p99
4,166, 4,166, 4,212 to 4,223 and 4,218 to 4,235 µs); the wlroots rivals at 4,010 to 4,093 µs.

**A film**, mpv playing a 24-frame-a-second clip, 10 s: every compositor showed its 240 frames,
none dropped or delayed; 5 to 10 ms of CPU a second.

**Motion**, the recipe's actions through its own commands, 8 actions: no comparison of frames
across backends (ADR-0075); Yuna and Mutter take no outside command and were not run. Yuna's own
motion is M1.7's, below.

- **Yuna costs the least of the peers in a game**: 160 to 166 µs of CPU and 191 to 196 µs of GPU a
  frame, against Umbriel's 198 to 200 and 203 to 207 µs, the next. Frames counted by mpv in the
  window make a cost a frame comparable across backends; sway and dwl, the floor
  ([ADR-0072](adr/0072-budgets-set-against-the-peers-the-same-day.md)), spend 150 µs of CPU and
  215 µs of GPU a frame. sway costs the GPU more on Vulkan (290 µs) than on GLES (215 µs).
- **Yuna's own memory is the least of the peers'**, 84 MiB at 15 windows against Umbriel's 102.5,
  and so is its GPU memory's growth; its GPU memory at 15 windows is 0.3 MiB below KWin's, the
  least of the peers', in every run. Its
  proportional set size grows with its clients' buffers, which it keeps mapped until they are
  replaced where the wlroots rivals release them once copied: 0.31 MiB a window, from code reading
  and these figures, the mechanism not traced further.
- These are headless figures, the costs the clock does not decide; frames missed on a real
  display, input to present and watts come from the owner's tour at Stage 2's exit
  ([ADR-0075](adr/0075-the-rivals-measured-headless-now-on-a-real-display-at-stage-2s-exit.md)).

**As shipped**, one run of each case from 10:21 UTC (commit `3943e48`, the same code), for context
and never ranked: 18 of its 63 cases were disturbed by other programs, by more than 2 cores or
10 % of the GPU, and are marked so in the run file. This run held the lock of the agents' service
it was started from, not the one all agents share, so other agents' timed work was not held off. In the game, the undisturbed ones: Umbriel, its blur and
shadows on, 248 µs of CPU and 169 µs of GPU a frame; Hyprland 224 and 348 µs; KWin 276 and 339 µs;
dwl 165 and 208 µs; sway 182 and 211 µs. Mutter's game drew 38.5 frames a second as shipped, its
cause not looked for. The run file is kept locally with the bench's others.

## M1.9 — The Vulkan prototype, on the desktop and lavapipe (2026-11-16)

The throwaway prototype of [ADR-0073](adr/0073-vulkan-alone-uwui-for-what-yuna-draws-and-a-prototype-of-what-no-rival-measures.md),
commit `86984e3` of branch `prototype/vulkan`, run from GitHub as the owner runs it
([owner's runs](owner-runs.md#1-the-vulkan-prototype-on-the-laptop-and-the-steam-deck)), at
3840 × 2160, under the agents' exclusive lock:
`nix run 'github:HoneySlatt/Yuna/prototype/vulkan#vulkan-prototype' -- report --size 3840x2160`,
on device 0, then with `VK_ICD_FILENAMES` on the shell's lavapipe. Machine as in M1.4's B4: RX 6900
XT through RADV, the system's Mesa 26.2.6, Linux 7.3.1; the GPU's performance level `high`, sclk
2,530 MHz, mclk 1,000 MHz, read and left as the owner set it. Microseconds: median / 99th
percentile / longest.

Other programs disturbed parts of both runs, by ADR-0060's rule, the prototype's own estimate: on
RADV six of its eight timed parts, the 1920 × 1080 upload and every composition but the one window
in 16-bit floats, others using 2.0 to 3.6 logical CPUs and at most 2.3 % of the GPU, so the load
was the processor's and the GPU's timestamps were not contended; on lavapipe, which draws on the
processor, three of ten, both staging uploads and the one window in 16-bit floats, whose 99th
percentile below is about three times the other rows', its longest five times. The RADV CPU
figures below come from disturbed parts. Neither run was
repeated quiet.

- **The driver**: both report Vulkan 1.4.354 and offer every extension asked (modifiers, dma-buf
  import and export, foreign queues, sync files, timeline semaphores, host memory), but for
  lavapipe's `VK_EXT_physical_device_drm`: it has no render node.
- **Modifiers**: on RADV, every modifier offered is exported, imported into a second device and
  sampled correctly: 7 for `B8G8R8A8_UNORM` and `A2B10G10R10_UNORM_PACK32`, 6 for
  `R16G16B16A16_SFLOAT`, DCC ones included; two DCC modifiers allow at most 2560 × 2560. lavapipe:
  linear only.
- **Explicit sync**: a semaphore and a fence exported as sync files while the client's work still
  ran, imported into the second device and waited; a timeline semaphore. All pass on both.
- **`wl_shm`'s path**: RADV refuses a memfd's pages as a host pointer
  (`VK_ERROR_INVALID_EXTERNAL_HANDLE`) while anonymous memory imports: on AMD a `wl_shm` buffer
  goes through a staging copy, from system memory over PCIe.

| Upload of one `wl_shm` buffer | CPU | GPU |
|---|---|---|
| RADV, 1920 × 1080, staging | 342 / 416 / 433 | 319 / 395 / 405 |
| RADV, 3840 × 2160, staging | 1,461 / 1,716 / 1,853 | 1,263 / 1,278 / 1,288 |
| lavapipe, 3840 × 2160, staging | 1,650 / 2,297 / 2,944 | 1,962 / 2,437 / 3,056 |
| lavapipe, 3840 × 2160, host pointer | 3.3 / 12.8 / 16.6 | 1,592 / 2,051 / 2,206 |

- **The composition's floor**: windows as textured quads with rounded corners and a shadow,
  sampled from imported dma-bufs, blended over a clear, 1,000 frames; CPU to record and submit,
  GPU by timestamps.

| Windows | Output | RADV: CPU | RADV: GPU | lavapipe: GPU |
|---|---|---|---|---|
| 1 | `R16G16B16A16_SFLOAT` | 6.4 / 25.8 / 65.0 | 71.1 / 71.4 / 74.3 | 12,276 / 42,151 / 69,128, disturbed |
| 1 | `B8G8R8A8_UNORM` | 8.4 / 41.8 / 67.5 | 53.6 / 55.2 / 56.5 | 9,571 / 10,751 / 12,009 |
| 15 | `R16G16B16A16_SFLOAT` | 11.7 / 36.0 / 60.6 | 74.8 / 86.4 / 110.6 | 12,462 / 13,713 / 14,127 |
| 15 | `B8G8R8A8_UNORM` | 10.2 / 36.2 / 76.9 | 56.2 / 60.3 / 74.6 | 9,917 / 11,607 / 13,567 |

- **A high-priority queue**: refused on RADV without privileges (`VK_ERROR_NOT_PERMITTED_KHR`) at
  `HIGH` and `REALTIME`; lavapipe grants both.
- On the desktop, a composition at 4K costs Vulkan about 56 µs of GPU in 8 bits and 75 µs in
  16-bit floats, and 10 µs of CPU, whatever the number of windows up to 15: 1.3 to 1.8 % of a
  240 Hz period. Yuna's current GLES path drew M1.4's two `vkcube` windows in 117 µs of GPU and
  162 to 178 µs of CPU; the scenes differ, so this is the order of the gap, not its measure. A 4K
  `wl_shm` upload costs 1.3 ms of GPU, 30 % of a period: the cost of clients that do not send
  dma-bufs. On lavapipe a 4K composition takes 10 to 12 ms, more than a 240 Hz period.
- The laptop and the Steam Deck, the owner's runs, follow.

### The laptop (2026-11-16, the owner's run)

The same commit, `report --device 0 --size 1920x1080`, run by the owner on the lowest tier, whose
panel is 1600 × 900 (below): an upper bound for it. AMD
Athlon Silver 3050U (2 logical CPUs, 3.2 GiB visible), Radeon Graphics "RAVEN2" through RADV,
Mesa 26.1.5, Linux 7.1.5; the GPU's level `auto`. No timed part disturbed.

- **The driver**: Vulkan 1.4.354, every extension asked but `VK_EXT_host_image_copy`.
- **Modifiers**: every one offered imports into a second device and samples correctly, DCC ones
  included: 10 for `B8G8R8A8_UNORM` and `A2B10G10R10_UNORM_PACK32`, 9 for `R16G16B16A16_SFLOAT`.
  jay's note that modifiers fail on AMD before RX 5000 does not hold for this GPU's rendering;
  its display engine is checked by the owner's display check.
- **Explicit sync**: all three checks pass, the sync files still pending at import.
- **`wl_shm`**: the memfd's pages refused as a host pointer, as on the desktop; a 1920 × 1080
  upload through staging costs 1,321 µs of CPU and 2,201 µs of GPU (medians), 13 % of a 60 Hz
  period; 3840 × 2160, 8.9 ms of GPU.
- **The composition's floor** at 1920 × 1080: 1 to 15 windows cost 1,089 to 1,199 µs of GPU in 8
  bits and 1,362 to 1,430 µs in 16-bit floats (medians; 99th percentiles 1.18 to 2.43 ms), and 28 to
  44 µs of CPU: 7 to 9 % of a 60 Hz period. The GPU's clock rose from 400 to 1,100 MHz during the
  parts (`auto`), so the first frames ran slower.
- **A high-priority queue**: refused, as on the desktop.

### The laptop's display (2026-11-16, the owner's run)

The [display check](owner-runs.md#2-the-laptops-display-through-a-vulkan-compositor): sway 1.12
on wlroots 0.20.2's Vulkan renderer (`WLR_RENDERER=vulkan`), from a virtual terminal, on the
laptop's panel, a Chimei Innolux eDP panel at 1600 × 900 and 60 Hz (40 Hz also offered), with
`vkcube` and mpv's test pattern for about 3 min 20 s. The owner saw both smooth. wlroots drew
with RADV "RAVEN2" (Mesa 26.1.5) and the panel showed its buffers allocated with a compressed
modifier, `GFX9 64KB_S_X DCC` in `XR24`: the display engine scans out what Vulkan draws, DCC
included. The only errors came as sway left the display. The second run, without modifiers
(`WLR_DRM_NO_MODIFIERS=1`), did not start: its session was not the active one within 10 s; it
was a fallback for modifiers failing, which they did not, and was not run again.

### The Steam Deck (2026-11-16, the owner's run)

The same commit and command, at 1920 × 1080 rather than the panel's 1280 × 800: an upper bound
for the panel. AMD Custom APU 0932 (8 logical CPUs, 14.5 GiB), "VANGOGH" through RADV, Mesa
26.2.0-devel, Linux 7.2.7-valve2, under NixOS; the GPU's level `auto`.

- **The driver**: Vulkan 1.4.350, the same extensions as the desktop's.
- **Modifiers**: 7, 7 and 6 offered, all imported and sampled correctly, DCC ones included.
- **Explicit sync**: all three checks pass.
- **`wl_shm`**: the memfd refused as a host pointer; a 1920 × 1080 upload through staging, 691 µs
  of CPU and 247 µs of GPU; 3840 × 2160, 1,306 µs of GPU. The 1920 × 1080 part is marked
  disturbed: one reading of the GPU, at 95 % busy over a part of 0.3 s, against the prototype's
  own 21 %; another program is not established, the estimate being one reading.
- **The composition's floor** at 1920 × 1080: 315 to 348 µs of GPU in 8 bits and 394 to 429 µs in
  16-bit floats (medians), 12 to 34 µs of CPU: at most 4 % of a period at 90 Hz, the fastest the Deck's panels refresh.
- **A high-priority queue**: refused.

## M1.8 — A flood of X11 windows and menus (2026-11-15)

What one X11 program flooding its seat costs the other windows (ADR-0070): the story
`x11_misbehaving::five_thousand_windows_and_menus_hold_the_caps_and_stall_no_frame`, in a release
build of branch `m1.8` after `f0a39dc` with the closing review's fixes, run alone under the
agents' exclusive lock (`.delegation/m1.8-lead/01`, local). One X11 program maps 5,000 windows,
another 5,000 override-redirect windows; a Wayland sentinel on the same seat asks a frame
callback each frame. Load: no other process above 5 % of a core and the GPU 0 % busy before and
after; the one-minute load average read 6.0, the release build that had just ended. Quiet.

| What | Figure |
|---|---|
| 5,000 windows sent | 29 ms |
| 1,000 open, the cap of one X11 client | 2.68 s |
| 5,000 menus mapped, 64 shown, the cap | 5.43 s |
| The sentinel's frames meanwhile | 354, the longest gap between two 43 ms |
| The longest round of Yuna's loop | 8.6 ms of CPU |

- Before ADR-0070's bounds, one round took up to 455 ms (the story's first runs, in a debug build,
  without a proof kept).
- CI runs the story in a debug build, where it checks only that the sentinel gets 4 callbacks a
  second or more; the bound of 16 ms a round is checked in a release build alone, by hand.

## M1.8 — XWayland's start and memory, the area filter on the GPU (2026-11-15)

Machine and Mesa as in M1.4's B4 below; Xwayland 24.1.14 from the development shell. Build:
release, of branch `m1.8` at `d1f8f46` with the applications' tests' change, before its X11
menus (`ae57ce4`) were merged. One run of each, in order, under the agents' exclusive lock, outside
`agent-headless`, whose sandbox hides other processes' GPU files; `yuna --headless` opens no
display. `--gpu` drew on the render node, where Xwayland then draws with glamor. Commands, after
`nix develop -c cargo build --release -p yuna --bin yuna --example xwayland_time`:

```sh
nix develop -c target/release/examples/xwayland_time [--gpu]
nix develop -c target/release/examples/xwayland_time --area-filter [--gpu]
```

`xwayland_time` (`crates/yuna/examples/xwayland_time.rs`) runs `yuna --headless` on Yuna's
default output, 3840 × 2160 at 240 Hz and scale 1.5. A start is an X11 program's wait, from its
`connect` to the reply to its first request; *cold* is the first X11 program in a new Yuna, 30
Yunas; *warm* is in one Yuna once the Xwayland before ended when idle, 30 times. Yuna's own
figure is from Xwayland's spawn to its manager owning `WM_S0`, logged in whole milliseconds.

The program reads, every 2 s, what the machine's other programs use: their processor time, the
machine's busy time less the program's own and its descendants', Yuna and Xwayland among them;
and their GPU time on the drawing engines, `gfx` and `compute`, from the DRM statistics of the
8 other processes holding GPU files. A phase is disturbed when they used more than 2 cores or
10 % of that GPU time on average. Every phase below is quiet by that rule; the other programs'
GPU time was nil in each, their processor time is given.

| XWayland's start | Drawing | Median | 90th percentile | Longest | Yuna's spawn to `WM_S0`: median, p90 | Other programs: cores on average, at most |
|---|---|---|---|---|---|---|
| Cold | llvmpipe | 28.63 ms | 29.56 ms | 31.70 ms | 24 ms, 25 ms | 0.15, 0.74 |
| Warm | llvmpipe | 28.64 ms | 30.90 ms | 65.79 ms | 24 ms, 26 ms | 0.58, 5.76 |
| Cold | GPU | 75.53 ms | 78.86 ms | 87.52 ms | 73 ms, 76 ms | 0.40, 3.13 |
| Warm | GPU | 75.47 ms | 79.70 ms | 227.08 ms | 73 ms, 77 ms | 0.95, 11.50 |

| Memory, one X11 window of 256 × 256 at rest | llvmpipe | GPU |
|---|---|---|
| Xwayland's PSS (its RSS) | 35.5 MiB (45.4 MiB) | 60.8 MiB (91.0 MiB) |
| Yuna's RSS before the first X11 program | 130.9 MiB | 82.5 MiB |
| Yuna's RSS with the window shown | 167.7 MiB | 83.3 MiB |
| Yuna's RSS once Xwayland ended | 152.7 MiB | 83.5 MiB |
| Other programs: cores on average, at most | 0.95, 2.71 | 0.19, 0.26 |

With `--area-filter`, a fullscreen X11 window is filled with a new colour without pause, so
that each frame draws it whole; a frame's time is Yuna's `took_us`, as the test's figure below,
over 10 s after 3 s of warm-up, on 3840 × 2160 outputs at 60 Hz. The area filter's case has a
second output at 1.5, which makes XWayland's scale 1.5. Yuna's and Xwayland's GPU time a frame
are the kernel's, on the `gfx` engine.

| What is drawn | Drawing | Frames in 10 s | A frame: median | 90th percentile | Longest | GPU a frame: Yuna, Xwayland | Other programs: cores |
|---|---|---|---|---|---|---|---|
| 5760 × 3240 to 3840 × 2160, area filter | GPU | 601 | 422 µs | 478 µs | 824 µs | 319 µs, 414 µs | 0.68, 3.44 |
| 3840 × 2160 copied at 1.5 | GPU | 598 | 246 µs | 326 µs | 5,104 µs | 138 µs, 303 µs | 1.78, 5.20 |
| 5760 × 3240 to 3840 × 2160, area filter | llvmpipe | 194 | 40,891 µs | 42,366 µs | 80,931 µs | | 1.00, 3.32 |
| 3840 × 2160 copied at 1.5 | llvmpipe | 301 | 14,943 µs | 15,526 µs | 16,232 µs | | 0.87, 3.10 |

- **A start costs an X11 program 29 ms on llvmpipe, 76 ms on the GPU**, by the medians, cold or
  warm alike: each Xwayland starts afresh. Yuna's own figure, from Xwayland's spawn to its
  manager owning `WM_S0`, is 24 and 73 ms of it; the other 2 to 5 ms run from the program's
  connection to the spawn, and from `WM_S0` to the program's reply. On the GPU, Xwayland starts
  glamor on the render node, which llvmpipe's shared memory spares it: the likely cause of the
  difference, not isolated. The longest warm starts, 66 and 227 ms, came in the phases where
  other programs once reached 5.8 and 11.5 cores over 2 s; that the two coincide is likely, not
  checked.
- **Xwayland holds 35 MiB on llvmpipe, 61 MiB on the GPU**, by its proportional set size, with
  one small window; 45 and 91 MiB resident. A proportional set size divides shared pages among
  the processes that map them: an earlier run beside other programs read 48 MiB on the GPU for
  the same resident size. On llvmpipe, Yuna's resident set grows by 37 MiB while
  Xwayland runs and keeps 22 MiB of it after Xwayland ends; on the GPU it grows by less than
  1 MiB; read again at [Stage 2's opening design](#stage-2s-opening-design-2026-11-19).
- **On the GPU, the area filter costs about 180 µs a frame more than the plain copy** at 4K:
  422 µs against 246 µs by the median, 319 µs against 138 µs of Yuna's GPU time; 4 % of a
  240 Hz period. Both drew every refresh at 60 Hz. ADR-0068's question, the filter's cost on the
  GPU, is answered for this machine. The kernel's GPU time a frame was the same in the runs that
  other programs disturbed: 319 µs and 137 µs.
- **On llvmpipe, the program's frames cost more than the test's below**, 40.9 ms against 22.1 ms
  for the area filter, most likely because Xwayland draws in shared memory there, and Yuna
  uploads its 75 MB buffer into a texture at each frame, which the test, drawing a texture it
  made once, does not; not isolated. The ratio to the copy, 2.7, is near the test's 3.3.
- Earlier runs the same day, beside a game and other sessions' builds, are not kept: they gave
  95 to 141 ms for a start on the GPU, and 1,096 µs against 775 µs for the area filter.

## M1.8 — The X11 element's area filter, on llvmpipe (2026-11-14)

Machine as in M1.4's B4 below: Ryzen 7 5800X (16 threads), Linux 7.3.1, Mesa 26.2.6 from the
development shell. Build: the test profile (debug), from commit `30b9999` with the X11 element's
changes not yet committed; the drawing is llvmpipe's, built for release by Nix. Two runs, under
the agents' exclusive lock; the table gives the first. Command:

```sh
nix develop -c cargo test -p yuna --lib --locked x11_element_drawing_time -- --ignored --nocapture --test-threads=1
```

The test `x11_element_drawing_time_at_4k` (`crates/yuna/src/render/x11_surface.rs`) draws a
3840 × 2160 output whole, 200 times after 10 to warm up, with one X11 window of noise, XWayland's
scale 1.5. A frame's time is `render::draw`'s: from the start of the drawing to the end of its
wait for the renderer, the background cleared included. Two cases on an output at 1: a window as
wide as X11 sees that output, 5760 × 3240 X11 pixels, which covers it, the heaviest a window gets;
and 3840 × 2160 X11 pixels, drawn at 2560 × 1440. Each is drawn through the area filter, then
through the renderer's own bilinear filter, Smithay's default shader, at the same size. The plain
copy is 3840 × 2160 X11 pixels on an output at 1.5.

| What is drawn | A frame: median | 90th percentile | longest |
|---|---|---|---|
| The background alone, at 1 | 1,558 µs | 1,694 µs | 1,904 µs |
| 5760 × 3240 to 3840 × 2160, area filter | 22,135 µs | 24,123 µs | 29,026 µs |
| 5760 × 3240 to 3840 × 2160, bilinear | 8,011 µs | 8,471 µs | 9,198 µs |
| 3840 × 2160 to 2560 × 1440, area filter | 15,875 µs | 16,366 µs | 17,485 µs |
| 3840 × 2160 to 2560 × 1440, bilinear | 4,729 µs | 4,937 µs | 5,181 µs |
| 3840 × 2160 copied at 1.5 | 6,743 µs | 7,289 µs | 12,517 µs |

- **On llvmpipe, the area filter costs about three times the bilinear filter**: 20.6 ms against
  6.5 ms for a window over the whole output, the background's 1.6 ms taken off, and 14.3 ms
  against 3.2 ms at 2560 × 1440. It reads up to 3 × 3 texels a pixel at a ratio of 2/3, each a
  sample of llvmpipe's bilinear filter, where the default shader takes one sample: most likely
  the cause, not isolated. A frame with a window over a whole 4K output at 1 takes longer than a
  60 Hz period on llvmpipe. Only an agent's seat with outputs of two scales pays it there; an
  agent's single output is at XWayland's scale, where its windows are copied.
- **The load**: before the first run, a load average of 1.80 over a minute (7.52 and 8.67 over 5
  and 15 minutes, from earlier builds), the processor 95.5 % idle; after it, 3.94, most likely
  the run's own, llvmpipe's 16 threads busy for its 17 s, and the processor 93.4 % idle. The
  exclusive lock kept other measurements out; other sessions' builds were not watched during the
  run.
- **The second run**, on the element as it is to be committed (its damage and tests changed
  since, not its drawing), gave every median within 2 % of the first: 21,785 µs and 7,974 µs
  over the whole output, 15,865 µs and 4,731 µs at 2560 × 1440, 6,701 µs copied, 1,543 µs for
  the background. It counts as disturbed: its load average was 5.11 over a minute, from the
  checks run just before it, though the processor was 98.9 % idle at its start.
- **Not measured on the GPU here**: tests never take the GPU, and no measurement program drew X11
  windows yet. `xwayland_time --area-filter` measures it since, in the section above.

## M1.7 — Motion (2026-11-14)

Machine and Mesa as in M1.4's B4 below. Build: release, commit `92fb627`. One run each, in
order, under the agents' exclusive lock, inside `agent-headless`; `--gpu` drew on the render
node. Command: `target/release/examples/motion_time` ([ADR-0056](adr/0056-motions-budget-judged-on-the-gpu-against-a-still-baseline.md)):
Yuna in the example's process on the real clock, six `vkcube`, four of them in columns as wide
as the output; 10,000 frames still, then 10,000 while a round of 14 operations repeats
(scrolls, a column moved and back, a workspace switch down and up, the special workspace in and
out, a scroll turned back after 30 ms), each started once the motion before ended. A frame
*missed* was presented after the boundary it aimed at. The machine's load was read each second
beside the runs, as [ADR-0060](adr/0060-development-first-agents-in-their-own-yuna.md) asks.

| Output, drawing, clients | Phase | Frames a second | Missed | A frame's time: median | p99 | longest |
|---|---|---|---|---|---|---|
| 3840 × 2160 at 240 Hz, scale 1.5, GPU, radv | still | 237.6 | 34 of 10,000, 0.34 % | 214 µs | 2,752 µs | 10,956 µs |
| | motion | 240.0 | 0 of 10,000 | 226 µs | 587 µs | 1,306 µs |
| 1920 × 1080 at 240 Hz, scale 1, llvmpipe, lavapipe | still | 233.6 | 190 of 10,000, 1.90 % | 2,206 µs | 4,538 µs | 22,056 µs |
| | motion | 149.4 | 5,755 of 10,000, 57.6 % | 4,108 µs | 7,694 µs | 36,022 µs |

- **On the GPU at 4K, ADR-0056's budget is met**: motion missed no frame, against 34 for the
  still output. The heaviest frame, the second after the special workspace shown, took 1.3 ms
  of a 4.17 ms period. A frame cost Yuna 201 µs of CPU and 116 µs of GPU in motion, against
  236 µs and 112 µs still.
- **The still phase on the GPU was disturbed**: another session's SlimeEngine tests kept the
  processor up to 74 % busy during it (10 to 44 % most seconds), against 2 to 7 % during the
  motion phase. Its 34 misses may owe to them; motion's zero meets the budget even counted
  alone.
- **On llvmpipe at 1080p, motion misses more than half its frames**, recorded without a pass
  mark, most likely because every client in view draws on the CPU while windows slide in (35 ms
  of client CPU a frame, against 14 ms still; not isolated by a run of its own), and llvmpipe's
  rasterizer and the `vkcube` on lavapipe share
  the 16 threads; the machine sat at 51 to 77 % busy, the runs' own load, quiet before. Misses
  fall 485 in a motion's first three frames, 5,270 elsewhere. Yuna's main thread took 2.7 ms a
  frame in motion against 1.0 ms still. This is motion's cost on llvmpipe, its cause not
  isolated ([debt](debt.md#motion)).
- **The two phases on the GPU did not run under the same load**, as ADR-0056 asks: during the
  still phase a link (`ld.mold`, 5 to 11 cores) and SlimeEngine's tests ran; the motion phase was
  quiet. The verdict holds, since motion missed none. The figures are of commit `92fb627`;
  `eed33e0` changed only frames drawn at once after rest, which the motion phase had none of.

### The layout and the motion, on one core

`taskset -c 6`, release, under the exclusive lock, the load read beside each run. The layout's
`timing` example ([M1.2](#m12--the-layout-model-2026-11-11), its command below) and `yuna-motion`'s
`motion_timing` (`crates/yuna-motion/examples/motion_timing.rs`). Medians and 99th percentiles
in microseconds.

**What M1.7 cost the layout**, two runs each, back to back, of main before M1.7 (`da44c97`) and
of `b14d618`, at a load average of 4 to 5: in scrolling columns `arrange` at 100 windows went
from 6.9 to 8.6, focusing from 10.2 to 12.8; dwindle 10 to 15 % more. Sizing the arrangement's
lists once and a column id that is never 0 (`769ce2d`) gave it back: 7.0 and 7.1 for `arrange`
in scrolling columns, dwindle as main's.

**The layout at `769ce2d`**, one run, the processor 3 % busy beside it, load average 1.2 to 3.7:

| Operation, then `arrange` | Windows | Scrolling: median | p99 | Dwindle: median | p99 |
|---|---|---|---|---|---|
| Arrange alone | 100 | 6.95 | 7.83 | 7.71 | 9.96 |
| Focus left, then right | 100 | 10.5 | 14.2 | 10.8 | 14.7 |
| Open a window, then close it | 100 | 12.6 | 16.2 | 14.4 | 15.7 |
| Move the focused window, then back | 100 | 10.6 | 13.8 | 10.9 | 13.9 |
| Fullscreen on, then off | 100 | 12.4 | 15.5 | 8.05 | 8.71 |
| Float, then tile | 100 | 18.1 | 19.1 | 20.5 | 23.9 |
| Switch the tiling, then back | 100 | 12.5 | 13.8 | 9.68 | 12.7 |
| Arrange alone | 1,000 | 75.4 | 86.6 | 80.3 | 88.1 |
| Float, then tile | 1,000 | 181 | 194 | 203 | 220 |

Every row meets [ADR-0020](adr/0020-the-layout-models-shape.md)'s budgets, 25 µs at 100
windows and 300 µs at 1,000. Under a load average of 4 to 5, "float, then tile" in dwindle
reached 25.1 to 25.4 µs at the 99th percentile, as main's own code did, 24.4 to 25.3
([debt](debt.md#the-layout-model)).

**The motion at `769ce2d`**, the same run's conditions; each update one 240 Hz refresh after
the last, interrupting the motion it started:

| What is timed | Windows | Median | p99 |
|---|---|---|---|
| `Motion::update`: focus 2 columns left, then back | 100 | 29.9 | 50.9 |
| `Motion::update`: open a column left, then close it | 100 | 40.5 | 57.8 |
| `Motion::frame`, while a column opens | 100 | 4.7 | 6.9 |
| `Motion::update`: focus 2 columns left, then back | 1,000 | 317 | 377 |
| `Motion::update`: open a column left, then close it | 1,000 | 435 | 517 |
| `Motion::frame`, while a column opens | 1,000 | 48.5 | 75.5 |

An update runs once per operation, beside the layout's; a frame's sampling once per refresh,
about 5 µs of a 4.17 ms period at 100 windows. No budget is set for them yet: M1.9 sets the bar's
budgets from the rivals'. "Float, then tile" could not be profiled: the agents' isolation
refuses `perf` its events.

## M1.6 — mpv in the applications' tests (2026-11-14)

On GitHub's `ubuntu-24.04` runner, for commit `f9f32bb`: CI's one job took 3 min 39 s, against
2 min 41 s at M1.5's end; mpv's 348 MB come with it. The applications' tests took 32.6 s there
(commit `71cfee2`).

Machine and Mesa as in M1.4's B4 below, load average 1.5 to 3.6. Build: debug, mpv's
two tests (commit `32bfc5a`) on `e04dee7`. Command: `nix develop -c cargo test -p yuna --test applications`, with
and without `-- --skip mpv`, on all 16 threads and on two cores (`taskset -c 0,1`), run with
`run.sh --exclusive` (its proof does not record the lock), outside `agent-headless`, since `yuna mcp` and `yuna --headless`
open no display. The figure is libtest's own time for the whole file.

| What | Runs | Without mpv → with |
|---|---|---|
| The applications' tests, all threads | 3 + 3 | 16.43 s → 16.45–16.46 s |
| The same on two cores, where libtest runs two tests at a time | 2 + 2 | 31.4–31.7 s → 47.3–47.6 s |
| mpv's two tests alone, two cores | 1 | 16.4 s |
| Both mpv cases in one test, run at once, on two cores (measured, not kept) | 2 | 32.3 s |
| What mpv 0.42.0 adds to the shell | 1 | 348 MB, 52 store paths |

- Each mpv test takes about 16 s: mpv shows its 24 frames, Yuna drew 23 to 27 frames from 69
  to 81 commits, then 2 s of quiet, the read, mpv's exit, 2 s of quiet and 10 s of rest, with
  no context switch in Yuna's 35 threads.
- On all threads they run beside the others and add nothing measurable. On two cores they add
  16 s; in one test, both at once, they would add 1 s. CI's own time comes with the first push.

## M1.6 — Presentation times under emulated VRR (2026-11-14)

On the manual clock, the VRR stories (`crates/yuna/tests/headless/vrr.rs`) pin the emulation on a
1920 × 1080 output of 48 to 240 Hz, after six frames of warm-up from a pause of 1 s: at 100 fps,
every presentation 10 ms after the last and one refresh later; at 300 fps, none sooner than
1/240 s, the frames that could not be shown discarded; at 24 fps, 41.667 ms apart within 1 µs,
three refreshes later each, as amdgpu's BTR inserts them; at 23.976 fps, at most 2 of 41
intervals a whole number of 1/240 s periods, against all of them on a fixed 240 Hz output.
Checked against the owner's monitor ([ADR-0046](adr/0046-emulated-vrr-amdgpus-rule-checked-on-the-monitor.md),
[ADR-0051](adr/0051-emulated-vrr-as-the-monitors-traces-showed.md)): the owner ran the throwaway
`vrr-trace` twice from a text console on 2026-11-14, Linux 7.3.1, mode 3840 × 2160 at 240.016 Hz,
VRR on: steady rates from 23.976 to 300 fps while other builds loaded the machine, then probes
on a quiet machine, frames late and early by 0.5 to 16 ms, gaps and changes of rate. Reduced, they
are `crates/yuna/tests/fixtures/vrr-trace-pg32ucdm*.txt`. Per frame, the monitor showed 3
refreshes at 24, 25 and 30 fps, 2 at 48, one from 60, at most 240 Hz above; under BTR, the first
`n − 1` of a fixed length (13.9 ms at 24 fps), the last variable; after a phase's last frame, 20.83 ms refreshes (12.5 ms
during the idle seconds that open each run, a state the console left). A flip
came 0.5 ms after its submission when nothing held it (0.5 to 0.95 ms), 1.2 ms at 240 fps and
3.0 ms at 300, held by the flip before. After the panel's own refresh, a frame waited 7 to 12 ms
more. Replayed through `vrr.rs`, every frame, the panel set back on the monitor's history after
each: a frame's start within 500 µs of the monitor's for 91 % of the steady rates' 8,319 frames
and 82 % of the probes' 7,330; its refresh's number for 96 % and 94 %. The model before the
traces gives 63 % for the steady rates ([debt](debt.md#vrr)).

On the real clock: machine as in M1.5's B4 below, Linux 7.3.1. Build: release, commit `e04dee7`
with the log's `presented_at_us`. One run, with the owner's consent, under the agents' lock of
exclusive runs, no game running; other agents' builds ran meanwhile. Command: `nix develop -c
agent-headless -- target/release/examples/frame_time --output 1920x1080@240,1,vrr=48 --seconds
20`: two `vkcube` on lavapipe, Yuna on llvmpipe, 20 s after 3 s of warm-up.

- 4,515 frames drawn, 225.7 a second; a frame's time median 2,343 µs, p99 7,792 µs, longest
  40.4 ms.
- Between two presentations, 4,514 intervals: shortest 4,166 µs, p1 4,166 µs, median 4,167 µs,
  p99 8,391 µs, longest 52.0 ms; none sooner than 1/240 s.
- 15 frames presented after the refresh they aimed at; Yuna's own CPU, llvmpipe apart, 1,316 µs
  a frame.

## M1.5, C5 — An agent's calls and captures (2026-11-13)

Machine and Mesa as in B4 below. Build: release, commit `6023949`. One series, run with
`.delegation/m1.5-c5-measures/series.sh` (local) under the agents' lock of exclusive runs, after
30 s with no build, game or other measure of this session; other sessions' work kept the load
average at 3.4 to 4.1 at the start, and the series' own runs raised it to 13.5 at its end.
Command: `nix develop -c target/release/examples/agent_time <row>`, the rows `--output
3840x2160@240,1.5`, `--output 1920x1080@240,1` and `--gpu --output 3840x2160@240,1.5`, outside
`agent-headless`, since `yuna mcp` opens no display; three runs of each row. Two `vkcube` on
lavapipe, started through `spawn`, cover the output; each window lasts 10 s, after 3 s of warm-up. The ranges
give the three runs' medians, and the highest p99 and longest. `--gpu` drew on the RX 6900 XT's
render node, with the owner's consent, no game running.

An MCP call, timed by the client from its request written to its reply read, 1,000 calls of
each, on every row:

| Calls | Median | p99 | Longest |
|---|---|---|---|
| `clock now`, `windows`, `pointer move`, `keyboard get`, at rest | 53–70 µs | 89 µs | 442 µs, but the first call after a seat's creation, 2.3–22.6 ms |
| `clock now`, two `vkcube` drawing, llvmpipe at 4K | 61–80 µs | 8.9 ms | 10.1 ms |
| the same, llvmpipe at 1080p and 240 Hz | 64–69 µs | 2.1 ms | 2.8 ms |
| the same, `--gpu` at 4K | 87–91 µs | 2.0 ms | 2.9 ms |

Captures of the whole output at the logical size, one after the other for 10 s, against 10 s
without:

| Output | Frames in 10 s, without → with | Missed, without → with | A capture's call: median, p99 | Its copy on the main thread: median, p99, longest | Its encoding: median, p99 | At the physical size, 5 calls: median |
|---|---|---|---|---|---|---|
| llvmpipe, 3840 × 2160 at 240 Hz, scale 1.5 | 952–959 → 594–610 | all → all | 149–151 ms, 168 ms | 47.2–47.8 ms, 50.6 ms, 50.6 ms | 77.8–78.7 ms, 95.9 ms | 99–104 ms |
| llvmpipe, 1920 × 1080 at 240 Hz, scale 1 | 2,391–2,399 → 1,901–1,909 | 0.1–0.4 % → 12.4–13.2 % | 46.0–46.4 ms, 55.3 ms | 8.3–8.4 ms, 9.9 ms, 10.6 ms | 29.6–30.1 ms, 36.8 ms | 21–24 ms |
| `--gpu`, 3840 × 2160 at 240 Hz, scale 1.5 | 2,400–2,403 → 2,253–2,266 | 0–1 → 6–8, 0.3–0.4 % | 76.4–77.2 ms, 108 ms | 3.8–4.1 ms, 21.0 ms, 39.0 ms | 67.3–67.8 ms, 77.9 ms | 33–38 ms |

- An MCP call costs about 60 µs at rest. Under load it most likely waits for the frame being
  drawn, the loop serving calls between frames: its p99 is about one drawing, 8 ms on llvmpipe at 4K,
  2 ms at 1080p or on the GPU. A seat's first call waits for the output's first frame.
- A capture's copy holds the main thread for as long as the renderer reads the pixels back:
  47 ms at 4K on llvmpipe, 8 ms at 1080p, 4 ms at 4K on the GPU, up to 39 ms. While an agent
  captures without pause, the output draws 6 % fewer frames on the GPU, 20 % fewer at 1080p and
  37 % fewer at 4K on llvmpipe, and misses 12.4 to 13.2 % of its frames at 1080p on llvmpipe.
  The bar's budget for an agent's output, full rate while its programs draw, is missed while it captures
  ([debt](debt.md#captures)).
- The encoding, on its own thread, takes longer than the copy: 30 ms at 1080p, 68 to 79 ms at 4K.
  At 4K a logical image, 2,560 × 1,440, takes longer than a physical one, 3,840 × 2,160: its
  pixels are averaged over each unit first. No capture at the physical size passed 5 MB.
- An agent waits about 150 ms for a 4K capture on llvmpipe, 77 ms on the GPU, 46 ms at 1080p.

### `yuna mcp` with a real MCP client

Claude Code 2.1.318, `claude -p` with Opus 5.5 and `yuna mcp` as its only MCP server, Yuna's
release build of commit `6023949`, on llvmpipe, asked in plain words to do the done-when's
story. In 14 turns, its own: it created a seat, started SlimeEngine's `interface`, captured its
window, clicked its text field through that capture's id, read that a field was enabled,
selected all, typed `Grüße`, checked it by a capture, clicked "view", read the bar's new text,
"pressed view, 1 presses", and closed the seat; every check passed. What it asked for is in the
PLAN's ideas; the revision of MCP it spoke was not recorded.

### The weekly SlimeEngine job

On GitHub's `ubuntu-24.04` runner, run 43508415512 on `m1.5` at commit `a44f801`, by hand: 7 min,
of which 5 min 39 s built the three examples and cooked their data, its cache empty, and 70 s
ran the tests, 40 s of them building. The story's field asked for an input method 203 ms after
its click; `window` and `editor` left Yuna at rest.

## M1.5 — Frames drawn ahead of their boundary (2026-11-13)

Machine and Mesa as in B4 below. Build: release, commit `87d0857`. One series, run with
`.delegation/m1.5-frames-measures/series.sh` (local), after 30 s under 1.5 cores busy with no
build, game or other measure; the machine had started 10 minutes before, and the load average
was 6.4 at the series' start, up to 10.1 at its end, from the series' own runs. Command:
`nix develop -c agent-headless -- target/release/examples/frame_time --output <mode>`, on
llvmpipe, two `vkcube` on lavapipe covering the output, 10 s measured after 3 s of warm-up, three
runs of each row. A frame *missed* was presented after the boundary it aimed at; the lead is the
log's `lead_us` ([ADR-0031](adr/0031-frames-drawn-ahead-of-their-boundary.md)).

| Output | Frames a second | A frame's time: median | p99 | longest | Lead: median | Missed |
|---|---|---|---|---|---|---|
| 1920 × 1080 at 240 Hz, scale 1 | 237.2–239.1 | 1,986–2,280 µs | 3,443–3,994 µs | 6.0–7.3 ms | 4,097–4,166 µs | 9–21 of 2,373–2,392, 0.4–0.9 % |
| 3840 × 2160 at 240 Hz, scale 1.5 | 103.2–108.4 | 7,518–7,689 µs | 9,154–9,537 µs | 11.3–15.3 ms | 4,166 µs | all |

- At 1080p the output holds its rate. Its lead sits at its cap, one period: within any half
  second, one drawing, timed from its deadline, took longer than 3.17 ms, the period minus the
  margin. The frames missed are those whose drawing took longer than the period; no margin within
  the cap would have saved them. [ADR-0032](adr/0032-input-to-present-read-by-mode.md)'s count,
  zero, is missed here; its high tier draws on the GPU, not measured. An animating client's commit is then presented about two
  periods after it, as before ADR-0031: on llvmpipe, drawing time varies too much for less.
- At 4K every drawing takes longer than the period, as B4 found: every frame is presented late,
  and the feedback says so. 103 to 108 frames a second here against B4's 115 to 117: the drawings
  took 7.5 to 7.7 ms here, 6.9 to 7.2 ms in B4, at a higher load. Not compared under the same
  conditions; no cause found beyond the load.
- Floor and margin stay KWin's, 2 ms and 1 ms: where they matter, on a GPU, where a drawing takes
  0.2 ms, nothing was measured; `--gpu` waits for the owner's consent ([debt](debt.md)).
- Nothing was drawn at once but one frame: the clients draw continuously.

## M1.4, Phase B4 — A frame's cost, rest at 4K, the layout again (2026-11-12)

Machine: the high tier's desktop, Ryzen 7 5800X (16 threads), RX 6900 XT, Linux 7.3.1; Mesa
26.2.6 from the development shell, for Yuna and its clients. One measurement at a time, each
series started after 30 s with no build, game or other measure and under 1.5 cores busy; the
load averages below rise from the series' own runs. Everything ran through `agent-headless`;
`--gpu` drew on the render node, never on a display device. Build: release, from the sources
of commit `29f9f54`, built before it was made, with `frame_time` as it was before its fix to
stop its clients at its end; debug for rest, as the test runs. The scripts that ran each series
and their outputs are kept locally, in `.delegation/m1.4-b4-measures/`; the layout's runs A and
B and the rest run were started by hand, with the commands given here.

### A frame on the 4K output

Command: `nix develop -c cargo build --release -p yuna --bin yuna --example frame_time`, then
`nix develop -c agent-headless -- target/release/examples/frame_time` with the options below
(`--gpu`; `--client-vulkan` with the shell's Mesa's `radeon_icd.x86_64.json`):
Yuna's default output, 3840 × 2160 at 240 Hz and scale 1.5; two `vkcube` windows, side by side
in columns of half the width, so that the whole output changes at each frame; 10 s measured
after 3 s of warm-up; three runs of each row, the lowest and highest given. Load average at the
series' start 0.9, then up to 8.7.

What the figures are ([ADR-0030](adr/0030-a-frames-gpu-time-from-the-kernel.md)):

- **A frame's time** is Yuna's own: from when it starts to build the frame, its clients' new
  buffers imported (a `wl_shm` buffer copied into a texture), to when the drawing is done, as
  logged in `frame drawn` (`took_us`). Its presentation follows from it
  ([ADR-0023](adr/0023-frames-presentation-and-the-clock.md)).
- **CPU time** is the time each of Yuna's threads ran on a core, read in
  `/proc/<pid>/task/<tid>/schedstat` before and after, divided by the frames drawn. On llvmpipe,
  its 16 `llvmpipe-N` threads rasterize: their time is the work a GPU would do. On the GPU,
  `yuna:cs` and `yuna:gdrv` are radeonsi's threads, which submit Yuna's commands.
- **GPU time** is the busy time of the GPU's engines for Yuna's DRM client, from the kernel's
  `drm-engine-<engine>` counters in `/proc/<pid>/fdinfo`, divided by the frames drawn.

| Yuna on | Clients' buffers | Frames a second | A frame's time: median | p99 | longest | Yuna's CPU per frame | GPU per frame |
|---|---|---|---|---|---|---|---|
| llvmpipe | `wl_shm`, from lavapipe | 115.4–117.4 | 6,851–7,225 µs | 8,572–9,108 µs | 9.3–10.7 ms | 2.3–2.4 ms, the main thread | 72.0–73.9 ms of llvmpipe's threads, on the CPU |
| the GPU, `--gpu` | `wl_shm`, from lavapipe | 240.0 | 1,375–1,393 µs | 1,648–1,853 µs | 2.3–3.7 ms | 1,234–1,254 µs: the main thread 1,126–1,144 µs | 770–775 µs (gfx) |
| the GPU, `--gpu` | dmabufs, from radv | 239.9–240.0 | 198–207 µs | 235–247 µs | 459–503 µs | 162–178 µs: the main thread 140–153 µs | 117 µs (gfx) |

- On llvmpipe, every frame takes longer than the 4.17 ms period: each is presented a boundary
  late, and Yuna draws about 116 frames a second for 240. Yuna then keeps 8.7 to 8.8 of the 16
  threads busy, almost all of it llvmpipe's, and its two clients 3.4 more (28.5 to 29.4 ms of CPU per frame). The bar's
  budget for an agent's output, full rate while its programs draw, is missed there
  ([debt](debt.md)).
- On the GPU, no frame took longer than the period. With `wl_shm` clients, each frame copies
  both clients' buffers into textures; with dmabufs nothing is copied, and a frame costs 0.17 ms
  of Yuna's CPU and 0.12 ms of the GPU. The difference, about 1.1 ms of CPU and 0.65 ms of GPU,
  is most likely the copy: not measured apart. The `vkcube` clients
  themselves took 171 to 184 µs of CPU and 87 to 88 µs of GPU per frame on radv, 24.8 to 25.2 ms
  of CPU on lavapipe.
- No budget of the bar names a frame's cost yet: M1.9 sets it from the rivals'.

`--gpu`, run for the first time, works: Yuna announces `zwp_linux_dmabuf_v1` version 6 with its
default feedback. A `vkcube` on radv, with `WAYLAND_DEBUG=1`, binds it, asks the default
feedback, gets its main device, its format table and one tranche, then creates its buffers with
`create_params`; Yuna imports and draws them, and holds 16 dma-bufs for the two clients. With
lavapipe's clients, it holds none, only their `wl_shm` memfds.

At scale 1 (`--output 3840x2160@240,1`), on llvmpipe, one run at a load average of 5.3: 65.8
frames a second; a frame 12.1 ms at the median, 17.8 ms at the 99th percentile; Yuna's CPU 92.6
ms per frame, the main thread 5.5 ms and llvmpipe's threads 87.1 ms; the clients' 68.6
ms. Scale 1.5 is lighter most likely because `vkcube` follows no fractional scale: it draws at its
logical size, and Yuna scales it up. At scale 1 its buffers have 2.25 times the pixels, and the
clients' CPU and Yuna's main thread, which copies them, take about 2.4 times as long. Not
verified apart.

### Rest on the 4K output

`YUNA_APPLICATIONS_OUTPUT=3840x2160@240,1.5 nix develop -c agent-headless -- cargo test --locked
-p yuna --test applications -- --nocapture`, one run, Steam open on the desktop with no game:
Alacritty, `gtk4-demo` and `qml` with their windows open, and `vkcube` after it drew 120 frames
and left, each leave Yuna with 0 context switches in its 34 or 35 threads over 10 s, and no
frame, frame callback, configure, commit or wake-up, as at 1920 × 1080 and 60 Hz in B3.
`vkcube` left to draw fails the check: 1,408 frames in 10 s, its window half of the output.

### The layout again, on a quiet machine

The command of M1.2 below: `taskset -c 6 target/release/examples/timing`, three runs, load
average 0.6 to 0.8, nothing else running. Medians and 99th percentiles in microseconds, the
lowest and highest of the three runs:

| Operation, then `arrange` | Windows | Scrolling: median | p99 | Dwindle: median | p99 |
|---|---|---|---|---|---|
| Arrange alone | 100 | 6.3 | 6.5–8.8 | 6.7–9.7 | 6.8–13.0 |
| Focus left, then right | 100 | 9.2–9.3 | 9.4 | 9.6–9.8 | 12.0–15.0 |
| Open a window, then close it | 100 | 10.9–11.0 | 14.2–15.3 | 13.4–13.6 | 15.5–17.8 |
| Move the focused window, then back | 100 | 9.2–9.3 | 9.4–12.4 | 10.1–10.2 | 13.1–13.8 |
| Fullscreen on, then off | 100 | 10.8–10.9 | 14.0–17.9 | 6.9–7.0 | 7.5–10.2 |
| Float, then tile | 100 | 15.7–24.2 | 15.9–32.1 | 18.3–18.7 | 21.5–27.6 |
| Switch the tiling, then back | 100 | 10.8–17.2 | 11.6–21.1 | 8.6–8.7 | 8.9–13.8 |
| Arrange alone | 1,000 | 65.1–66.1 | 71.7–112 | 63.8–65.2 | 69.3–71.4 |
| Focus left, then right | 1,000 | 93.9–154 | 102–169 | 92.2–94.2 | 100–124 |
| Open a window, then close it | 1,000 | 111–112 | 118–142 | 126–127 | 143–154 |
| Move the focused window, then back | 1,000 | 93.9–95.5 | 101–162 | 93.5–95.2 | 103–106 |
| Fullscreen on, then off | 1,000 | 110–111 | 119–184 | 65.9–67.6 | 72.8–88.8 |
| Float, then tile | 1,000 | 159–161 | 169–251 | 175–178 | 186–212 |
| Switch the tiling, then back | 1,000 | 108–109 | 118–121 | 83.3 | 90.6–97.8 |

Against [ADR-0020](adr/0020-the-layout-models-shape.md)'s budgets at the 99th percentile,
25 µs at 100 windows and 300 µs at 1,000: runs 2 and 3 meet them on every row. Run 1 misses
"float, then tile" at 100 windows, 32.1 µs in scrolling columns and 27.6 µs in dwindle, and is
slower on other rows too, for a cause not found. Two more runs, right after a frame measure on
llvmpipe, at a load average of 7 to 8 and with every median about 15 % higher, missed that row
again, 28.2 µs in scrolling columns, 30.5 and 31.1 µs in dwindle, and no other. That row's
median, 15.7 to 24.2 µs, leaves too little room under its budget: it stays debt
([debt](debt.md)). At 1,000 windows every run of every row meets its budget; the worst, 270 µs.
In runs 2 and 3, the medians at 100 windows are within a few percent of Phase A's below.

### CI

On GitHub's `ubuntu-24.04` runner, for commit `a29bca8`, one run each: CI's one job took 2 min
47 s (run 43306298277), the applications' test 15.7 s of it, against 2 min 41 s at B3;
SlimeEngine's workflow, which the push started since it changes the drawing path, 1 min 32 s
with the example's binary from its cache (run 43306298246).

## M1.4, Phase B3 — Real applications in CI (2026-11-12)

Machine: the high tier's desktop, Ryzen 7 5800X (16 threads), not alone on the machine; one
measurement at a time. Build: debug for the tests, release for SlimeEngine's example. Each
application in its own `yuna --headless` at 1920 × 1080, 60 Hz, scale 1, on llvmpipe, through
`agent-headless`.

| Application | Shown after | Before going quiet | Then, in 10 s |
|---|---|---|---|
| Alacritty 0.17 | 0.4 s | 3 frames, 2 callbacks, 2 configures, 3 commits | 0 context switches in Yuna's 34 threads; no frame, callback, configure, commit or wake-up |
| `gtk4-demo` (GTK 4.24, Vulkan on lavapipe) | 1.1 s | 2 frames, 1 callback, 2 configures, 3 commits | the same, 35 threads |
| `qml` (Qt 6.12, EGL on llvmpipe), still file | 0.4 s | 3 frames, 2 callbacks, 2 configures, 3 commits | the same, 34 threads |
| `vkcube` 1.4.363, 120 frames, then leaves | | 121 commits, 120 frames, 119 callbacks | the same, 35 threads, after it left |
| SlimeEngine's `window` (`dc4ceaa`), 120 frames, then leaves | | 121 commits, 121 frames, 119 callbacks | the same, 35 threads, after it left |
| `vkcube` left to draw (the proof) | | | 600 frames, 600 callbacks, 600 commits, 1,200 wake-ups, 33,770 context switches: the check fails |

All five draw through `wl_shm`; none uses `linux-dmabuf`.

| What | Runs | Measured |
|---|---|---|
| `cargo test --test applications`, its two tests at once | 5 | 15.3 s each |
| The same, on two cores (`taskset -c 0,1`), within `scripts/check.sh` | 2 | 15.7 and 16.1 s |
| `scripts/check.sh`, warm, on two cores | 1 | 1 min 11 s |
| The EGL race test before its fix, on two cores, 100 rounds a run | 20 | failed 9 times, hung once |
| The same, on sixteen threads | 20 | never failed |
| The same after the fix, on two cores | 27 | never failed |
| SlimeEngine's `window` example, release, from nothing, in Yuna's shell | 1 | 58 s; a 26 MB binary |
| What the applications add to the shell | 1 | 403 store paths, 1.34 GB unpacked |

On GitHub's `ubuntu-24.04` runner, for commit `9ea2271`: CI's one job took 2 min 41 s (run
43243317324), the applications' test 15.6 s of it, against 3 min 23 s at B2, for a cause not
measured: one run each. SlimeEngine's workflow took 4 min 11 s when it built the
example (run 43243317407; the build 2 min 43 s) and 1 min 38 s with the binary from its cache
(run 43244291340). Yuna has 11 threads there, against 34 or 35 on the 16-thread desktop.

## M1.4, Phase B2 — The protocols and the robustness tests (2026-11-12)

Machine: the high tier's desktop, Ryzen 7 5800X (16 threads), load average 6 to 9 from other
work; one measurement at a time. Build: debug, at the commit that adds this section.

| What | Runs | Measured |
|---|---|---|
| The two random-request tests, 80 cases each | 1 | 5.8 s |
| The compositor's in-process tests (89), `cargo test --test headless` | 3 | 8.8 to 9.3 s |
| The same, before the random tests were split in two | 3 | 16.1 to 17.4 s |

`yuna --headless` (release) with Alacritty 0.17 inside, through `agent-headless`, on llvmpipe:
at 1920 × 1080 at 60 Hz, scale 1, and at 2880 × 1620 at 60 Hz, scale 1.5, 3 frames drawn,
then 0 context switches in 10 s for every thread of Yuna and of Alacritty. Alacritty draws
through `wl_shm` and takes the fractional scale (120, then 180) and a viewport.

How often the random requests that need the keyboard's focus took effect, over 1,000 cases,
500 of each start: grabs granted 592 of 785 (75 %), tokens asked validly 631 of 3,650 (17 %),
activations that moved the focus 104 of 798 (13 %), selections taken 585 of 2,755 (21 %). From
busy starts alone: 75 %, 31 %, 20 % and 37 %; from the sentinel alone, where a random client
rarely has the keyboard before it breaks the protocol: 80 %, 4 %, 1 % and 5 %.

CI's one job on GitHub's `ubuntu-24.04` runner, without a cache: 3 min 23 s for commit
`0b398f0` (run 43192826739), against 2 min 47 s at B1; the B2 tests and their proptests run
in it.

## M1.4, Phase B1 — CI with Smithay (2026-11-12)

CI's one job on GitHub's `ubuntu-24.04` runner, without a cache, from its start to its end:
2 min 47 s for commit `2850e0b`, the first that builds Smithay's `wayland_frontend`,
`desktop` and `renderer_gl` and runs the compositor's 20 in-process stories on llvmpipe; 1 min
35 s to 1 min 51 s for the commits before it. The applications of B3 were not in the shell yet.

## M1.4, Phase A — The layout model with real clients (2026-11-12)

The same measure as M1.2's below, after the model learned clients' limits and committed sizes
([ADR-0026](adr/0026-real-clients-in-the-layout.md)) and dwindle stopped recursing.

Machine: the high tier's desktop, with the owner's consent, 18 minutes after a restart. Not idle:
another agent's `cargo check` of SlimeEngine ran on other cores during the runs, which spreads the
99th percentiles; the medians agree to a few percent across runs. Build: the release profile, Rust
1.99.1, commit `447d014`. Command: `nix develop -c cargo build --release -p yuna-layout --example
timing`, then `taskset -c 6 target/release/examples/timing`, three runs.

Medians and 99th percentiles in microseconds, the lowest and highest of the three runs:

| Operation, then `arrange` | Windows | Scrolling: median | p99 | Dwindle: median | p99 |
|---|---|---|---|---|---|
| Arrange alone | 100 | 6.4–6.7 | 9.7–18.2 | 6.7–6.9 | 9.4–13.0 |
| Focus left, then right | 100 | 9.4–9.7 | 13.4–23.6 | 9.7–9.9 | 13.4–17.7 |
| Open a window, then close it | 100 | 11.0–11.3 | 16.2–40.4 | 13.4–13.6 | 17.5–45.3 |
| Move the focused window, then back | 100 | 9.3–9.7 | 13.2–20.7 | 10.2–10.4 | 14.0–41.5 |
| Fullscreen on, then off | 100 | 10.9–11.2 | 15.7–23.3 | 7.0–7.2 | 7.6–10.6 |
| Float, then tile | 100 | 15.8–16.6 | 20.6–49.6 | 18.6–18.8 | 22.9–55.0 |
| Switch the tiling, then back | 100 | 10.9–11.1 | 14.2–19.4 | 8.6–8.8 | 12.6–15.2 |
| Arrange alone | 1,000 | 65.6–68.3 | 134–178 | 64.6–67.3 | 123–135 |
| Focus left, then right | 1,000 | 95.1–97.0 | 176–202 | 93.2–95.7 | 159–171 |
| Open a window, then close it | 1,000 | 111–115 | 202–299 | 128–130 | 209–335 |
| Move the focused window, then back | 1,000 | 94.6–97.3 | 185–284 | 94.2–96.7 | 165–179 |
| Fullscreen on, then off | 1,000 | 111–114 | 225–460 | 67.3–69.2 | 108–127 |
| Float, then tile | 1,000 | 160–167 | 295–322 | 178–181 | 282–304 |
| Switch the tiling, then back | 1,000 | 110–111 | 178–316 | 84.3–86.3 | 146–312 |

Against [ADR-0020](adr/0020-the-layout-models-shape.md)'s budgets, 25 µs at 100 windows and
300 µs at 1,000, at the 99th percentile: the best run of every row meets them; the worst runs miss
them on several rows, by up to 55 µs at 100 windows and 460 µs at 1,000. Whether the misses are
the other build's or the model's is not known until a quiet machine measures again. The medians
rose from M1.2's: about 1.7 times on scrolling columns at 1,000 windows, where the view now reads
every column's drawn width; dwindle's barely.

## M1.3 — HDR through Smithay, the owner's run (2026-11-12)

A verdict by the owner's eye and the monitor's own indicator; nothing was timed. Moved here from
the PLAN when M1.4 closed.

The owner ran the prototype from a text console under KDE, once KWin's colour settings were off:
KWin had left a `GAMMA_LUT`, which the prototype refuses. It set `max bpc` 10, `Colorspace`
`BT2020_RGB` and `HDR_OUTPUT_METADATA` (each tested with a modeset), scanned out `Xbgr2101010` at
3840 × 2160 and 240 Hz, and gave all three back at exit. The monitor switched to HDR. Pattern 1's
steps rose in order from a true black; above the panel's peak, pattern 2's squares kept rising up
to 4,000 cd/m², so the monitor compresses highlights rather than clips them (Stage 5's tone
mapping must know); pattern 3 showed from 0.005 cd/m²; BT.2020's primaries were more saturated
than BT.709's. A change of `Colorspace` is a modeset: the screen goes black about a second while
amdgpu trains the DisplayPort link again, its first DPCD writes failing. Not observed: whether
the monitor reads `Colorspace`, pattern 5's bands, the depth the monitor shows. The program and
its branch are deleted, its run steps with them; the patch stays in the fork for Stage 5
([patches](smithay-patches.md)).

## M1.2 — The layout model (2026-11-11)

These figures describe the model before M1.4 gave it real clients' sizes (see above).

What one operation of the layout model costs, followed by `arrange`, which a compositor calls to
draw the result: what a key press costs the model. No budget of the bar names it; it is measured
against the frame at 240 Hz, 4.17 ms on the high tier.

Machine: the high tier's desktop, Ryzen 7 5800X, with the owner's consent. The program ran pinned
to one core. The machine was not idle: two builds and an audio test of other projects ran on other
cores, at low priority for the builds, with a load average of 11 to 12, which raised some figures:
`arrange` alone on 1,000 windows in dwindle measured 44 µs at a load of 3 on the same path before
the fixes, 59 µs here. The second round of review's fixes came after, on paths these rows do not
time but for a check of a few steps before fullscreen and maximise. Build: the release profile, Rust 1.99.1,
the code of the commit that adds this section. Command:
`nix develop -c cargo build --release -p yuna-layout --example timing`, then
`taskset -c 6 target/release/examples/timing`; three runs of 5,000 samples per row, on the 4K
output at scale 1.5. Each operation goes one way, then back, and the program checks first that
it changes what is shown or focused. In dwindle, where each window halves the one before, only the
first dozen windows have a size; the third one is focused.

Medians and 99th percentiles in microseconds, the lowest and highest of the three runs:

| Operation, then `arrange` | Windows | Scrolling: median | p99 | Dwindle: median | p99 |
|---|---|---|---|---|---|
| `arrange` alone | 100 | 4.1–6.7 | 6.4–7.1 | 5.0–5.2 | 6.7–7.1 |
| Focus left, then right | 100 | 4.9–7.8 | 8.0–8.4 | 8.5–8.8 | 11.3–12.3 |
| Open a window, then close it | 100 | 4.8–8.2 | 8.2–8.7 | 14.3–14.7 | 19.5–20.4 |
| Move the focused window, then back | 100 | 4.7–4.8 | 7.7–8.3 | 8.6–8.8 | 11.5–11.9 |
| Fullscreen on, then off | 100 | 4.9–5.0 | 7.8–8.4 | 5.2–5.3 | 6.7–7.3 |
| Float, then tile | 100 | 7.2–7.5 | 12.1–12.7 | 17.3–17.7 | 23.6–24.2 |
| Switch the tiling, then back | 100 | 8.9–9.2 | 15.0–16.0 | 9.0–9.2 | 14.0–15.0 |
| `arrange` alone | 1,000 | 39–40 | 61–66 | 59–60 | 80–84 |
| Focus left, then right | 1,000 | 44–51 | 69–80 | 92–95 | 118–123 |
| Open a window, then close it | 1,000 | 45–50 | 73–80 | 147–148 | 194–208 |
| Move the focused window, then back | 1,000 | 44–49 | 71–79 | 93–96 | 119–129 |
| Fullscreen on, then off | 1,000 | 46–48 | 74–82 | 58 | 76–79 |
| Float, then tile | 1,000 | 67–68 | 102–109 | 196–197 | 266–283 |
| Switch the tiling, then back | 1,000 | 87–95 | 135–152 | 88–99 | 146–153 |

At 100 windows, every operation stays under 25 µs at the 99th percentile, about half a percent of
a frame at 240 Hz. Ten times the windows cost about ten times the time: the model is linear in the
seat's windows. The first measures were not: `arrange` cost 490 µs at 1,000 windows and switching
the tiling 2.4 ms, from searches repeated for every window; they were fixed. A first set of
figures was withdrawn after the closing review found that some of its rows timed operations that
changed nothing.

## M1.1 — The workspace and its checks (2026-11-11)

No budget of the bar applies yet; these figures are the base later milestones compare against.

Machine: the high tier's desktop, Ryzen 7 5800X (16 threads), the repository on a local NVMe drive.
Build: the debug profile at commit `2f52384`, with Rust 1.99.1, cargo-deny 0.20.2 and lychee 0.24.2.
Command: `nix develop -c scripts/check.sh`, timed from
outside, the development shell already built and the crates already downloaded.

| What | Runs | Measured |
|---|---|---|
| The check, cold: `target/` emptied by `cargo clean` | 4 | 11.1 to 15.3 s, median 13.1 s |
| The check, warm: nothing changed | 5 | 1.1 to 1.3 s, median 1.2 s |

CI, on GitHub's `ubuntu-24.04` runner, without a cache: run 43084961577 of commit `2f52384`, the
first, a single run.

| What | Measured |
|---|---|
| The job, from start to end | 82 s, of which 5 s to install Nix and 72 s for the check |
| Minutes counted | 2, by GitHub's rule that rounds each job up to the minute |
