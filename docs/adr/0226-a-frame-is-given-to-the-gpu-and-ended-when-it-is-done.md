# 0226. A frame is given to the GPU, and ended when it is done

- Status: Accepted; supersedes in part
  [0118](0118-frames-presentation-times-and-the-clock.md) (when frame callbacks go out, how a drawing
  is timed) and
  [0208](0208-vulkan-in-yuna-behind-a-switch-one-copy-a-surface-the-loop-waiting-for-each-frame.md)
  (the loop waits for each frame)
- Date: 2026-12-25

## Context

With Vulkan, Yuna gave each frame to the GPU, then waited for it on its event loop, as GLES does. A
slow drawing held the input, the clients and every other output for as long. ADR-0211 ended the wait
for clients' drawings; what was left is the GPU's queue. Beside a program that takes 70 ms an image on
the same GPU, Yuna's frames took a median of 32 ms, and 41 at the longest
([measurements](../measurements.md)): the queue is one, and Yuna's drawing starts after what clients
gave it before.

[ADR-0082](0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md) item 6 asks that
nothing block the state thread, and
[ADR-0135](0135-priority-against-a-game-amds-master-override-turned-on-at-2b-on-a-measure.md) that the
lead come from the GPU's timestamps. ADR-0208 left both to this milestone, on figures.

What the drivers allow was tried on 2026-12-25, on Mesa 26.3.2. Lavapipe, which CI and agents without
a GPU use, exports a fence as a file only once the work is done: the export blocks as the wait did.
Both RADV and lavapipe give the GPU's time on `CLOCK_MONOTONIC` (`VK_EXT_calibrated_timestamps`). RADV
refuses a high priority to a program without privilege; lavapipe grants it.

## Decision

- **With Vulkan, the loop gives a frame to the GPU and goes on.** A task, `yuna-gpu`, waits for the
  frames in turn, in the GPU's order, and wakes the loop when one is done (`frame_done`, in the rest
  auditor). The loop then asks the GPU itself which frames are done: the task only rings. If the
  task ends early, by a panic, the loop waits as before. Without a thread for it, Yuna does not start.
- **An output has one frame in flight at most.** It holds what the GPU reads: its list, and the
  clients' dmabufs it shows, which go back to them once the renderer has let go of them. What asks for
  a refresh meanwhile waits for its end.
- **The next refresh is armed as if the loop had learned the frame's end at once**, from the GPU's
  time: a loop woken late loses no refresh by it.
- **Frame callbacks go out once the frame is given**, stamped then. The other rules of ADR-0118 stand:
  presentation feedback is taken with the frame, and sent at the boundary it is presented at.
- **A drawing is timed from its deadline to its end on the GPU**, by the GPU's timestamps, bounded by
  when the loop gave the frame and when it learned its end. The lead, the refresh it is presented at
  and the record follow that time. With GLES, a drawing ends when it returns, as before.
- **A frame not done after 5 seconds is overdue.** Its refresh has failed: its captures fail, to be asked
  again. The refreshes that follow arrange the windows, call the clients back and draw nothing, so
  that a GPU that hangs holds the picture alone. Once it is done, the output is drawn again.
- **On the manual clock, the loop waits for each frame**, and its end is the clock's time: a test and
  an agent that steps the clock see what they saw. A test may hold the frames in flight, or make them
  overdue (`Compositor::hold_frames`), to act meanwhile.
- **What changes under a frame**: an output given another size or scale presents the frame but keeps
  none of its pixels; given another rate, it presents it at the refresh promised if it is done by
  then; removed, the frame's image and buffers are kept until the GPU is done.
- **The GPU is given 32 frames at most**, those of outputs that went included. Past them, a refresh
  does as over an overdue frame, until one is done.
- **A capture asked meanwhile is of the frame in flight**, unless something newer already waits.
- **The queue's priority is a parameter of the renderer** (`QueuePriority`), normal for every Yuna
  today, agents' always (ADR-0135). A device that refuses a high one gives a normal one. The one
  granted is in the log.

## Alternatives considered

- **The loop polls a file of the fence's** (`VK_KHR_external_fence_fd`): no task, and the same cost.
  Lavapipe blocks on it, and every test runs on lavapipe. At Stage 2b, a screen's frames give theirs
  to the kernel instead.
- **The whole renderer on a task**: it would also take the recording and the copies of the clients'
  memory off the loop. A larger change: the scene, the captures and the imports would cross threads.
  What is left on the loop is measured ([measurements](../measurements.md)).
- **Two frames in flight an output**, as KWin and Mutter queue when a drawing passes a period. On the
  processor both would share the same cores, and what the second shows would be older.
- **Starting the next frame at once after one longer than a period**: by arithmetic, 137 to 160 frames
  a second at 240 Hz where the boundaries give an even 120. The frames would come unevenly.
- **Waking the loop only when something waits for the frame**: it saves a wake a frame, 4 to 14 µs of
  the processor. A frame nobody waits for would keep its buffers until the next event.
- **No limit**, as [ADR-0163](0163-constraints-tokens-the-core-gives-the-transactions-time-the-crates.md)
  has it for clients' drawings: one client's hold there. Here every seat's windows would stop being
  arranged.

- **Waiting on the loop, kept**: simpler. Under load on lavapipe it presented fewer frames in each of
  eight rounds, and beside a program that saturates the GPU each frame held the loop 33 ms.
- **Giving the work to the GPU from another thread too**: it would end the last waits, below. A larger
  change, which uwui's drawing on the same queue (M2.11) may undo. The owner chose, on 2026-12-25, to
  wait for M2.11.

## Consequences

- One or two frames a run still hold the loop, 7 to 38 ms, when a window opens or closes: in the
  kernel's call that takes the GPU's work, and in the driver's first use of its cache on the disk
  ([debt](../debt.md#the-vulkan-renderer)). The bound set before the measures, 5 ms, is missed there.
- A slow frame delays its own output, and what follows it in the GPU's one queue: another output's
  frame, and a capture's copy, which the loop still waits for
  ([debt](../debt.md#the-vulkan-renderer)).
- A client that draws at each callback starts its next image while Yuna's frame is drawn, and what
  shows is older by that drawing.
- ADR-0135's separate queues stay to be done with what would use them, the copies
  of captures (M2.10) and uwui's drawing (M2.11).
- The figures: [measurements](../measurements.md).

## Validation and reconsideration

- **Tested on lavapipe**, frames held: a capture, a commit, a new size, scale and rate, an output or a
  seat removed, two outputs; an overdue frame; sequences drawn at random, their end compared with the same
  drawn at once.
- **Not tested**: a frame overdue by the 5 seconds themselves, and a GPU lost with a frame in flight
  (M2.10, which loses it on demand).
- **To look at again** at M2.10 and M2.11, and at Stage 2b, with the screen's own fences.
