//! Yuna writing an agent's text into the pipes of those that read it: on the loop, at each reader's
//! pace, never waiting. [`MAX_CLIPBOARD_WRITES`] run at once on a seat, each ended once
//! [`CLIPBOARD_TIMEOUT`] passes without progress.

use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::time::{Duration, Instant};

use calloop::generic::Generic;
use calloop::timer::{TimeoutAction, Timer};
use calloop::{Interest, LoopHandle, Mode, PostAction, RegistrationToken};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use rustix::io::Errno;
use yuna_types::SeatId;

use crate::rest::{Source, Wake, insert_source};
use crate::state::State;

/// How long one of Yuna's own transfers of a selection may wait on its peer. MCP's `clipboard
/// get` waits this long in all for the program that copied, then answers with what came: an
/// agent waits for that answer. Yuna's write of an agent's text into one reader's pipe ends once
/// this long passes with no byte taken, as an X11 transfer does
/// ([`X11_TRANSFER_TIMEOUT`](crate::X11_TRANSFER_TIMEOUT), ADR-0091): a reader that drains a long
/// text slowly is never cut. A program answers a paste in milliseconds.
pub const CLIPBOARD_TIMEOUT: Duration = Duration::from_secs(5);

/// How many of Yuna's writes of an agent's text run at once on a seat, one per read: a paste asks
/// for a type or two, a clipboard manager for a few more. A read past them is refused, its pipe
/// closed at once: the reader sees it end, empty.
pub const MAX_CLIPBOARD_WRITES: usize = 8;
/// Yuna's writes of agents' texts, of every seat.
#[derive(Default)]
pub(super) struct Writes {
    running: HashMap<u64, ClipboardWrite>,
    /// The last write's key: keys increase and are never reused.
    last_key: u64,
    /// The writes asked during the round, each with its seat, its reader's pipe, non-blocking,
    /// and the text: started at the round's end, where the loop's handle is.
    unstarted: Vec<(SeatId, OwnedFd, Arc<[u8]>)>,
    /// The writes whose pipe may take more, and those whose time is up or whose seat went, by
    /// key: their sources only note them.
    writable: Vec<u64>,
    ended: Vec<u64>,
}

/// Yuna writing an agent's text into one reader's pipe, at the reader's pace.
#[derive(Debug)]
struct ClipboardWrite {
    seat: SeatId,
    /// The reader's pipe, non-blocking.
    pipe: OwnedFd,
    text: Arc<[u8]>,
    written: usize,
    /// When it last wrote a byte.
    progress: Instant,
    /// The source that wakes the loop when the pipe may take more, on a copy of the pipe.
    source: RegistrationToken,
    /// The timer that ends it once [`CLIPBOARD_TIMEOUT`] passes without progress.
    timer: RegistrationToken,
}

/// How far a write into a pipe went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Written {
    /// The whole text.
    All,
    /// Until the pipe was full.
    Partly,
    /// The pipe failed: its reader closed it, most often.
    Failed(Errno),
}

/// Writes what is left of `text` past `written` into `pipe`, non-blocking, until it is all
/// written or the pipe is full.
fn write_some(pipe: &OwnedFd, text: &[u8], written: &mut usize) -> Written {
    while *written < text.len() {
        match rustix::io::write(pipe, &text[*written..]) {
            // A pipe never takes nothing while writable; were it to, the timer ends the write.
            Ok(0) => return Written::Partly,
            Ok(count) => *written += count,
            Err(Errno::AGAIN) => return Written::Partly,
            Err(Errno::INTR) => {}
            // EPIPE most often, not SIGPIPE: Rust's runtime ignores that signal.
            Err(error) => return Written::Failed(error),
        }
    }
    Written::All
}
impl Writes {
    /// Ends the writes of `seat`, removed, at the round's end.
    pub(super) fn forget_seat(&mut self, seat: SeatId) {
        self.unstarted.retain(|(of, _, _)| *of != seat);
        let of_seat = self
            .running
            .iter()
            .filter(|(_, write)| write.seat == seat)
            .map(|(&key, _)| key);
        self.ended.extend(of_seat);
    }

    /// How many writes of `seat` run or are about to start.
    fn writes_of(&self, seat: SeatId) -> usize {
        let running = self.running.values().filter(|write| write.seat == seat);
        let unstarted = self.unstarted.iter().filter(|(of, _, _)| *of == seat);
        running.count() + unstarted.count()
    }

    /// Starts writing `text` into `pipe`, a reader's of an agent's selection of `seat`: as much
    /// as the pipe takes now, then, while some is left, as it takes more. The pipe closes once
    /// the text is written, [`CLIPBOARD_TIMEOUT`] passes without progress, or it fails.
    fn start_write(
        &mut self,
        seat: SeatId,
        pipe: OwnedFd,
        text: Arc<[u8]>,
        handle: &LoopHandle<'static, State>,
    ) {
        let mut written = 0;
        match write_some(&pipe, &text, &mut written) {
            Written::All => return,
            Written::Failed(error) => {
                tracing::debug!(%error, seat = seat.0, "a reader of an agent's selection left");
                return;
            }
            Written::Partly => {}
        }
        self.last_key += 1;
        let key = self.last_key;
        let watched = match pipe.try_clone() {
            Ok(watched) => watched,
            Err(error) => {
                tracing::warn!(%error, "an agent's selection is not written: no descriptor");
                return;
            }
        };
        let source = insert_source(
            handle,
            Wake::of_seat(Source::SelectionWrite, seat),
            Generic::new(watched, Interest::WRITE, Mode::Level),
            move |_, _, state| {
                if !state.selections.writes.writable.contains(&key) {
                    state.selections.writes.writable.push(key);
                }
                Ok(PostAction::Continue)
            },
        );
        let timer = insert_source(
            handle,
            Wake::of_seat(Source::SelectionWriteTimeout, seat),
            Timer::from_duration(CLIPBOARD_TIMEOUT),
            move |_, _, state| {
                let writes = &state.selections.writes.running;
                match writes.get(&key).map(|write| write.progress.elapsed()) {
                    // It wrote since: its limit runs from then.
                    Some(idle) if idle < CLIPBOARD_TIMEOUT => {
                        TimeoutAction::ToDuration(CLIPBOARD_TIMEOUT - idle)
                    }
                    Some(_) => {
                        state.selections.writes.ended.push(key);
                        TimeoutAction::Drop
                    }
                    None => TimeoutAction::Drop,
                }
            },
        );
        match (source, timer) {
            (Ok(source), Ok(timer)) => {
                self.running.insert(
                    key,
                    ClipboardWrite {
                        seat,
                        pipe,
                        text,
                        written,
                        progress: Instant::now(),
                        source,
                        timer,
                    },
                );
            }
            (source, timer) => {
                if let Ok(source) = source {
                    handle.remove(source);
                }
                if let Ok(timer) = timer {
                    handle.remove(timer);
                }
                tracing::warn!("an agent's selection is not written whole: the loop refused it");
            }
        }
    }

    /// Ends write `key`, if it runs: its pipe closes, and its reader sees it end.
    fn end_write(&mut self, key: u64, handle: &LoopHandle<'static, State>) -> Option<usize> {
        let write = self.running.remove(&key)?;
        handle.remove(write.source);
        // A timer that fired has dropped itself: its token is then stale, and nothing happens.
        handle.remove(write.timer);
        Some(write.written)
    }
}

impl State {
    /// Writes an agent's `text` into `pipe`, a reader's of `seat`, from the round's end;
    /// refused, the pipe closed, past [`MAX_CLIPBOARD_WRITES`] or when it cannot be made
    /// non-blocking.
    pub(super) fn write_agent_selection(
        &mut self,
        seat: SeatId,
        pipe: OwnedFd,
        text: Arc<[u8]>,
    ) -> bool {
        if self.selections.writes.writes_of(seat) >= MAX_CLIPBOARD_WRITES {
            tracing::debug!(
                seat = seat.0,
                "a read of an agent's selection is refused: too many writes run"
            );
            return false;
        }
        let non_blocking =
            fcntl_getfl(&pipe).and_then(|flags| fcntl_setfl(&pipe, flags | OFlags::NONBLOCK));
        if let Err(error) = non_blocking {
            tracing::debug!(%error, "a read of an agent's selection is refused: its pipe");
            return false;
        }
        self.selections.writes.unstarted.push((seat, pipe, text));
        true
    }

    /// Yuna's writes of agents' selections, at a round's end: ends those that made no progress
    /// for [`CLIPBOARD_TIMEOUT`] or whose seat went, goes on with those whose pipe takes more,
    /// and starts those asked. Each writes until its pipe is full, and never waits.
    pub(crate) fn run_clipboard_writes(&mut self, handle: &LoopHandle<'static, State>) {
        let writes = &mut self.selections.writes;
        for key in std::mem::take(&mut writes.ended) {
            if let Some(written) = writes.end_write(key, handle) {
                tracing::debug!(
                    written,
                    "a reader of an agent's selection stopped reading, or its seat went: its pipe \
                     closes"
                );
            }
        }
        for key in std::mem::take(&mut writes.writable) {
            let Some(write) = writes.running.get_mut(&key) else {
                continue;
            };
            let before = write.written;
            let written = write_some(&write.pipe, &write.text, &mut write.written);
            if write.written > before {
                write.progress = Instant::now();
            }
            match written {
                Written::Partly => {}
                Written::All => {
                    writes.end_write(key, handle);
                }
                Written::Failed(error) => {
                    tracing::debug!(%error, "a reader of an agent's selection left");
                    writes.end_write(key, handle);
                }
            }
        }
        for (seat, pipe, text) in std::mem::take(&mut writes.unstarted) {
            writes.start_write(seat, pipe, text, handle);
        }
    }
}
