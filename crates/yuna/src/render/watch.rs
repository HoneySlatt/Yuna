//! The task that waits for the GPU so that the loop does not: [`FrameWatch`], given each frame the
//! loop gave to the GPU, wakes the loop when the GPU is done with it, or when it is overdue
//! ([`Task::GpuWatch`](crate::tasks::Task)).

use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use calloop::ping::Ping;
use yuna_render::{Frame, FrameWaiter, RenderError};

use crate::Error;
use crate::render::vulkan::FRAME_BOUND;
use crate::tasks::{Task, TaskThread, spawn};

/// How long the task waits for the GPU before it looks whether it is asked to stop: ten looks a
/// second at most, while a frame is being drawn alone.
const SLICE: Duration = Duration::from_millis(100);

/// The frames being drawn, watched on a thread of its own, which sleeps while there is none.
pub(crate) struct FrameWatch {
    shared: Arc<Shared>,
    /// None once stopped.
    thread: Option<TaskThread>,
}

impl fmt::Debug for FrameWatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FrameWatch").finish_non_exhaustive()
    }
}

/// What the loop and the task share.
struct Shared {
    asked: Mutex<Asked>,
    changed: Condvar,
}

#[derive(Default)]
struct Asked {
    /// The frames given to the GPU and not known done, in that order, which is the GPU's: at most
    /// one an output, and those of outputs gone, `MOST_FRAMES_OUT` in all (`flights.rs`). With each,
    /// when it was given.
    frames: VecDeque<(Frame, Instant)>,
    /// How many of them, from the first, the loop was woken for because they are overdue.
    told_overdue: usize,
    stop: bool,
    /// The task takes no frame any more, asked to stop or not.
    ended: bool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Asked> {
        // What a panic would leave is whole: each change of it is one call.
        self.asked.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl FrameWatch {
    /// Starts the task, which pings `done` each time a frame ends, or is overdue.
    pub(crate) fn start(waiter: FrameWaiter, done: Ping) -> Result<FrameWatch, Error> {
        let shared = Arc::new(Shared {
            asked: Mutex::default(),
            changed: Condvar::new(),
        });
        let task = Arc::clone(&shared);
        let thread = spawn(Task::GpuWatch, move || watch(&task, &waiter, &done))
            .map_err(|e| Error::Renderer(format!("no thread to wait for the GPU on: {e}")))?;
        Ok(FrameWatch {
            shared,
            thread: Some(thread),
        })
    }

    /// Has the loop woken once the GPU is done with `frame`, the last given to it, or
    /// [`FRAME_BOUND`] from now.
    pub(crate) fn add(&self, frame: Frame) {
        self.shared.lock().frames.push_back((frame, Instant::now()));
        self.shared.changed.notify_one();
    }

    /// Whether the task runs: a frame given to one that ended would never be told done.
    pub(crate) fn runs(&self) -> bool {
        !self.shared.lock().ended
    }
}

impl Drop for FrameWatch {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.changed.notify_one();
        if let Some(thread) = self.thread.take() {
            thread.join_by(Instant::now() + Task::GpuWatch.join_bound());
        }
    }
}

/// However the task ends, a panic included, says so, then wakes the loop, which waits for the frames
/// still out itself.
struct TellTheEnd<'a> {
    shared: &'a Shared,
    done: &'a Ping,
}

impl Drop for TellTheEnd<'_> {
    fn drop(&mut self) {
        self.shared.lock().ended = true;
        self.done.ping();
    }
}

/// The task: waits for each frame asked, in turn, and pings `done` after it, and for each overdue.
fn watch(shared: &Shared, waiter: &FrameWaiter, done: &Ping) {
    let _end = TellTheEnd { shared, done };
    while let Some(frame) = next(shared) {
        if !wait(shared, waiter, &frame, done) {
            return;
        }
        let mut asked = shared.lock();
        asked.frames.pop_front();
        asked.told_overdue = asked.told_overdue.saturating_sub(1);
        drop(asked);
        done.ping();
    }
}

/// The next frame to wait for, once there is one; none once asked to stop.
fn next(shared: &Shared) -> Option<Frame> {
    let mut asked = shared.lock();
    loop {
        if asked.stop {
            return None;
        }
        if let Some(&(frame, _)) = asked.frames.front() {
            return Some(frame);
        }
        asked = shared
            .changed
            .wait(asked)
            .unwrap_or_else(PoisonError::into_inner);
    }
}

/// Waits until the GPU is done with `frame`, or lost; `false` once asked to stop. Meanwhile, pings
/// `done` for each frame overdue since its last look.
fn wait(shared: &Shared, waiter: &FrameWaiter, frame: &Frame, done: &Ping) -> bool {
    loop {
        match waiter.wait(frame, SLICE) {
            Ok(()) | Err(RenderError::DeviceLost) => return true,
            Err(error) => {
                let mut asked = shared.lock();
                if asked.stop {
                    return false;
                }
                let is_overdue = |(_, given): &&(Frame, Instant)| given.elapsed() >= FRAME_BOUND;
                let overdue = asked.frames.iter().take_while(is_overdue).count();
                if overdue > asked.told_overdue {
                    asked.told_overdue = overdue;
                    done.ping();
                }
                drop(asked);
                // A wait that failed may have returned at once.
                if error != RenderError::TimedOut {
                    std::thread::sleep(SLICE);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use super::*;

    /// A task that panics is known to have ended: the loop leaves no frame to it.
    #[test]
    fn a_task_that_panics_says_that_it_ended() {
        let shared = Shared {
            asked: Mutex::default(),
            changed: Condvar::new(),
        };
        let (done, _source) = calloop::ping::make_ping().expect("a ping");
        let ended = catch_unwind(AssertUnwindSafe(|| {
            let _end = TellTheEnd {
                shared: &shared,
                done: &done,
            };
            panic!("the task panics, as this test asks");
        }));
        assert!(ended.is_err());
        assert!(shared.lock().ended);
    }
}
