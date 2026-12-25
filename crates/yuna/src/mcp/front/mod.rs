//! The front: what `yuna mcp` runs, an MCP server with no compositor, which starts a Yuna for each
//! seat and passes the client's calls to it
//! ([ADR-0222](../../../../../docs/adr/0222-yuna-mcp-a-small-front-that-starts-a-yuna-for-each-seat.md)).
//! It loads no Mesa: an agent session that never uses Yuna costs a small process.
//!
//! - It alone answers `initialize`, `server/discover`, `ping` and `tools/list`, and chooses each
//!   request's revision.
//! - `seat create` starts a Yuna, `yuna mcp --seat-server=HANDLE`: today's MCP server
//!   ([`Server`](super::Server)) with one seat, which reads and answers MCP's lines on a socket
//!   pair. Nothing starts before.
//! - Every other tool's call goes to its seat's Yuna, with its parameters, under a number of the
//!   front's, and the reply's line comes back as it is, the client's id in that number's place.
//!   `clock` and `rest` without a `seat` go to the only live one.
//! - `seat list` asks every seat's Yuna, and gives one that is stuck as not answering.
//!
//! It is one thread and one `poll`, over the client's streams, the stop signals' pipe and, for
//! each Yuna, its socket, its pidfd and the pipe on which it says why it cannot go on. With no
//! call in flight, nothing wakes it.
//!
//! A module each: `model.rs` decides, alone and tested without a process; `yuna.rs` is a Yuna's
//! process and its socket; this one runs the two, and holds the bounds.
//!
//! What a Yuna's trouble does:
//!
//! - Killed, crashed or panicked: its socket is read to its end, then its calls in flight fail
//!   with the cause. Its handle stays dead, and every later call says so. The other seats go on.
//! - Stopped or stuck: a call unanswered after [`ANSWER_BOUND`] is answered that no answer came
//!   and that what it asked may still happen. `seat close` always works: past [`CLOSE_BOUND`],
//!   the Yuna is killed, and the call answered once it has ended, or [`KILL_BOUND`] later. This
//!   time stands still while the client's unread replies keep the front from reading the Yunas.
//! - The front ends: each Yuna's input is closed once it has read its calls, and it ends its
//!   programs and itself. One that has not within [`END_BOUND`] of the front's stop is killed,
//!   whatever it left unread; one that the kernel does not end is left [`KILL_BOUND`] later. A
//!   front killed takes its Yunas with it, by their parent-death signal, which follows the thread
//!   that started them: the front runs on its process's first thread.
//!
//! Bounds, for the front and its [`MAX_SEATS`] seats together. Those that name one server
//! (`mod.rs`) are each seat's Yuna's:
//!
//! - The replies the client has not read: past [`MAX_QUEUED_OUTPUT`], neither the client nor any
//!   Yuna is read. They pass it by one read of each Yuna at most, and by the reply each completes;
//!   at the front's stop, by what each Yuna's socket holds as it ends.
//! - For each Yuna: [`MAX_QUEUED_PER_SEAT`] of calls it has not read and [`MAX_CALLS_PER_SEAT`] it
//!   has not answered, past which a call to that seat is refused, `seat close` apart; and one
//!   reply being read, [`MAX_REPLY`](super::MAX_REPLY) at most: 32 and 112 MiB for 16 seats, were
//!   every one of their Yunas stopped in the middle of its largest reply.
//! - The captures in flight, every seat's together: one more than this machine encodes at once
//!   (`captures.rs`). One cancelled is no longer counted, though its image may still be encoded.
//! - The logs of the seats' programs: `programs/log.rs`.
//!
//! What each Yuna bounds for its own seat comes, for 16 seats, to:
//!
//! - outputs of [`MAX_OUTPUT_PIXELS`](super::MAX_OUTPUT_PIXELS): 8.5 GB of buffers, at 530 MB a
//!   seat, were each seat to have sixteen 4K outputs;
//! - [`MAX_PROMISED`](super::MAX_PROMISED) of answers promised, 512 MiB, and
//!   [`MAX_QUEUED_OUTPUT`] of replies queued, 256 MiB;
//! - [`MAX_RUNNING`](super::MAX_RUNNING) programs' trees, 1,024.
//!
//! The front also sweeps, on a thread of its own at its start and after a Yuna was killed, the
//! folders that killed servers left ([`sweep_folders`]), rather than have each Yuna do it within
//! `seat create`'s 100 ms.

mod model;
mod yuna;

use std::ffi::OsString;
use std::io;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::OFlags;
use rustix::pipe::{PipeFlags, pipe_with};
use yuna_types::SeatId;

use super::{
    MAX_QUEUED_OUTPUT, MAX_WAIT, Stop, captures, runtime_folder, sweep_folders, write_last,
};
use crate::Error;
use crate::ipc::MAX_LINE;
use crate::ipc::lines::{LineReader, LineTooLong};
use crate::tasks::{self, Task, TaskThread};
use model::{Action, Model};
use yuna::{SeatYuna, SocketRead};

/// The most seats live at once on one `yuna mcp`.
pub const MAX_SEATS: usize = 16;

/// How far apart the ids of two seats' outputs, windows, programs and captures start: an id given
/// with another seat than its own is refused, not taken for another window.
pub const IDS_APART: u64 = 1_000_000;

/// The first seat's handle: 1 is the owner's, in every Yuna.
const FIRST_SEAT: u64 = 2;

/// How long a Yuna has to answer a call before the front answers in its place: the longest a call
/// may wait, and a margin for a loaded machine.
const ANSWER_BOUND: Duration = MAX_WAIT.saturating_add(Duration::from_secs(5));

/// How long a Yuna has to close its seat before it is killed: 3 s are its own bound, `END_GRACE`
/// and `KILL_WAIT`.
const CLOSE_BOUND: Duration = Duration::from_secs(5);

/// How long a Yuna has to describe its seat for a `seat list`.
const LIST_BOUND: Duration = Duration::from_secs(2);

/// How long a Yuna whose input was closed has to end its programs and itself before it is killed.
const END_BOUND: Duration = Duration::from_secs(10);

/// How long a Yuna killed has to end: the kernel ends it at once, unless a driver holds it.
const KILL_BOUND: Duration = Duration::from_secs(2);

/// The most bytes of calls a Yuna may leave unread, one line of [`MAX_LINE`] and as much again.
const MAX_QUEUED_PER_SEAT: usize = 2 * MAX_LINE;

/// The most calls a Yuna may owe an answer to.
const MAX_CALLS_PER_SEAT: usize = 1024;

/// How many ended seats the front remembers the end of; an older handle is unknown.
const KEPT_ENDED_SEATS: usize = 64;

/// How much is read at a time, from the client or a Yuna.
const READ_SIZE: usize = 64 * 1024;

/// This program's own file, even once replaced by a newer build.
const OWN_PROGRAM: &str = "/proc/self/exe";

/// The first id of `seat`'s outputs, windows, programs and captures: 1 for the first seat, as in
/// a server alone.
pub(super) fn first_id(seat: SeatId) -> u64 {
    seat.0
        .saturating_sub(FIRST_SEAT)
        .saturating_mul(IDS_APART)
        .saturating_add(1)
}

/// Runs the front until the client closes `input`, `stop` (the read end of a pipe that SIGTERM and
/// SIGINT write to) can be read, or the connection breaks; then ends every seat's Yuna and returns
/// why. Replies go to `output`. Each seat's Yuna is started with `arguments`, the options `yuna
/// mcp` was given. Called on the process's first thread, with which the Yunas it starts die.
pub fn run_front(
    arguments: Vec<OsString>,
    input: OwnedFd,
    output: OwnedFd,
    stop: OwnedFd,
) -> Result<Stop, Error> {
    let failed =
        |what: &str, error: io::Error| Error::EventLoop(format!("the front's {what}: {error}"));
    let runtime_folder = runtime_folder()?;
    let encoders = captures::encoder_limit(std::thread::available_parallelism().ok());
    let output_flags = rustix::fs::fcntl_getfl(&output).map_err(|e| failed("output", e.into()))?;
    rustix::fs::fcntl_setfl(&output, output_flags | OFlags::NONBLOCK)
        .map_err(|e| failed("output", e.into()))?;
    let front = Front {
        arguments,
        model: Model::new(encoders + 1),
        yunas: Vec::new(),
        input: Some(input),
        output,
        stop: Some(stop),
        reader: LineReader::default(),
        lines: Vec::new(),
        buffer: vec![0; READ_SIZE],
        held_since: None,
        stopping: None,
        sweeper: Sweeper::new(runtime_folder),
    };
    let (output, result) = front.run();
    let _ = rustix::fs::fcntl_setfl(&output, output_flags);
    result.map_err(|e| failed("wait", e))
}

/// The front's descriptors and its Yunas, around its [`Model`].
struct Front {
    arguments: Vec<OsString>,
    model: Model,
    /// The seats' Yunas whose process has not been reaped.
    yunas: Vec<SeatYuna>,
    /// None once it is read no more.
    input: Option<OwnedFd>,
    output: OwnedFd,
    /// None once it was read.
    stop: Option<OwnedFd>,
    reader: LineReader,
    /// Lines read and not yet taken, newest first, while too many replies wait: one read's, since
    /// nothing more is read while some are left.
    lines: Vec<Vec<u8>>,
    buffer: Vec<u8>,
    /// Since when too many replies wait for the client, and no Yuna is read.
    held_since: Option<Instant>,
    stopping: Option<Stop>,
    sweeper: Sweeper,
}

/// What [`Front::wait`] found ready.
#[derive(Debug, Default)]
struct Ready {
    input: bool,
    stop: bool,
    /// The Yunas, by their place in [`Front::yunas`], whose socket or pipe may be read, or whose
    /// process ended.
    yunas: Vec<ReadyYuna>,
    /// The sweep of the old folders ended.
    swept: bool,
}

#[derive(Debug, Clone, Copy)]
struct ReadyYuna {
    index: usize,
    socket: bool,
    why: bool,
    ended: bool,
}

impl Front {
    /// Runs it to its end; gives its output back with why it stopped, or the wait's error.
    fn run(mut self) -> (OwnedFd, io::Result<Stop>) {
        self.sweeper.sweep();
        let result = loop {
            self.act();
            self.write();
            if self.stopping.is_some() {
                let now = Instant::now();
                self.finish_yunas(now);
                // None left, or those that the kernel does not end.
                let given_up = |yuna: &SeatYuna| yuna.given_up_at.is_some_and(|at| at <= now);
                if self.yunas.iter().all(given_up) {
                    break Ok(());
                }
            }
            let ready = match self.wait() {
                Ok(ready) => ready,
                Err(error) => break Err(error),
            };
            if ready.stop {
                self.stop = None;
                self.stop_for(Stop::Signal);
            }
            if ready.swept {
                self.sweeper.ended();
            }
            self.serve_yunas(&ready.yunas);
            if ready.input {
                self.read_input();
            }
            self.take_lines();
            let now = Instant::now();
            if self.held_since.is_none() {
                self.model.time_is(now);
            }
            for yuna in &mut self.yunas {
                if !yuna.killed && yuna.kill_at.is_some_and(|at| at <= now) {
                    tracing::warn!(seat = yuna.seat.0, "a Yuna does not end by itself: killed");
                    yuna.kill();
                }
            }
        };
        // Those that the kernel did not end still owe their calls' replies.
        self.model.leave_yunas();
        write_last(self.model.lines_for_client(), &self.output);
        self.sweeper.finish();
        let stop = self.stopping.take().unwrap_or(Stop::Signal);
        tracing::info!(reason = ?stop, "the MCP front stops");
        // A Yuna still held, after a wait that failed, dies with this process.
        (self.output, result.map(|()| stop))
    }

    /// Reads nothing more from the client, and has every Yuna end.
    fn stop_for(&mut self, reason: Stop) {
        if self.stopping.is_none() {
            self.stopping = Some(reason);
            self.input = None;
            self.lines.clear();
            self.model.stop();
        }
    }

    /// Has every Yuna end within [`END_BOUND`] of the front's stop, and closes the input of each
    /// that has taken all its lines.
    fn finish_yunas(&mut self, now: Instant) {
        for yuna in &mut self.yunas {
            yuna.must_end(now);
            let taken = self
                .model
                .lines_for_yuna(yuna.seat)
                .is_none_or(|lines| lines.is_empty());
            if taken {
                yuna.finish(now);
            }
        }
    }

    /// Does what the model asked of the Yunas.
    fn act(&mut self) {
        while let Some(action) = self.model.next_action() {
            match action {
                Action::Start(seat) => {
                    match SeatYuna::start(Path::new(OWN_PROGRAM), &self.arguments, seat) {
                        Ok(yuna) => {
                            tracing::info!(seat = seat.0, pid = yuna.pid(), "a seat's Yuna starts");
                            self.model.yuna_started(seat, yuna.pid());
                            self.yunas.push(yuna);
                        }
                        Err(error) => {
                            self.model
                                .yuna_ended(seat, &format!("was refused by the system: {error}"));
                        }
                    }
                }
                Action::Finish(seat) => {
                    if let Some(yuna) = self.yuna(seat) {
                        yuna.finish(Instant::now());
                    }
                }
                Action::Kill(seat) => {
                    if let Some(yuna) = self.yuna(seat) {
                        yuna.kill();
                    }
                }
            }
        }
    }

    fn yuna(&mut self, seat: SeatId) -> Option<&mut SeatYuna> {
        self.yunas.iter_mut().find(|yuna| yuna.seat == seat)
    }

    /// Writes what each side takes now.
    fn write(&mut self) {
        for yuna in &mut self.yunas {
            if let Some(lines) = self.model.lines_for_yuna(yuna.seat) {
                yuna.write(lines);
            }
        }
        if let Err(error) = self.model.lines_for_client().write_to(&self.output) {
            // No one reads: what waits would never go.
            *self.model.lines_for_client() = Default::default();
            self.stop_for(Stop::Broken(format!("its output failed: {error}")));
        }
    }

    /// Whether replies may still be queued for the client.
    fn has_room(&mut self) -> bool {
        self.model.lines_for_client().len() < MAX_QUEUED_OUTPUT
    }

    /// When the wait must end though nothing came: at once while lines read can be answered.
    fn deadline(&mut self, room: bool, now: Instant) -> Option<Instant> {
        if room && !self.lines.is_empty() {
            return Some(now);
        }
        let stopping = self.stopping.is_some();
        let of_yunas = self.yunas.iter().filter_map(|yuna| {
            if yuna.killed {
                // Past it, the others are waited for.
                yuna.given_up_at.filter(|&at| stopping && at > now)
            } else {
                yuna.kill_at
            }
        });
        let of_calls = self.model.next_deadline().filter(|_| room);
        of_yunas.chain(of_calls).min()
    }

    /// Has the calls' time stand still while there is no `room` for a Yuna's answer: a Yuna is
    /// not late for an answer that the front does not read.
    fn hold_time(&mut self, room: bool, now: Instant) {
        if !room {
            self.held_since.get_or_insert(now);
        } else if let Some(since) = self.held_since.take() {
            self.model.postpone(now.saturating_duration_since(since));
        }
    }

    /// Waits until something can be read, or written that waits, or a deadline comes. While too
    /// many replies wait, only the client's reading them, a stop and a deadline end it, and, once
    /// stopping, a Yuna's end: a client that reads nothing must not hold the stop.
    fn wait(&mut self) -> io::Result<Ready> {
        let room = self.has_room();
        let now = Instant::now();
        self.hold_time(room, now);
        let timeout = self.deadline(room, now).map(|deadline| {
            let left = deadline.saturating_duration_since(now);
            Timespec {
                tv_sec: i64::try_from(left.as_secs()).unwrap_or(i64::MAX),
                tv_nsec: i64::from(left.subsec_nanos()),
            }
        });
        let writing: Vec<bool> = self
            .yunas
            .iter()
            .map(|yuna| {
                !yuna.finished
                    && self
                        .model
                        .lines_for_yuna(yuna.seat)
                        .is_some_and(|lines| !lines.is_empty())
            })
            .collect();
        let mut fds = Vec::with_capacity(4 + 3 * self.yunas.len());
        let mut whose = Vec::with_capacity(fds.capacity());
        if let Some(stop) = &self.stop {
            fds.push(PollFd::new(stop, PollFlags::IN));
            whose.push(Watched::Stop);
        }
        if let Some(ended) = &self.sweeper.running {
            fds.push(PollFd::new(ended, PollFlags::IN));
            whose.push(Watched::Swept);
        }
        // Not while lines are left: the input's end would drop them, and they would pile up.
        if room
            && self.lines.is_empty()
            && let Some(input) = &self.input
        {
            fds.push(PollFd::new(input, PollFlags::IN));
            whose.push(Watched::Input);
        }
        if !self.model.lines_for_client().is_empty() {
            fds.push(PollFd::new(&self.output, PollFlags::OUT));
            whose.push(Watched::Written);
        }
        for (index, yuna) in self.yunas.iter().enumerate() {
            if let Some(socket) = &yuna.socket {
                let mut flags = PollFlags::empty();
                flags.set(PollFlags::IN, room);
                flags.set(PollFlags::OUT, writing[index]);
                // Without either, its hang-up alone would end every wait at once.
                if !flags.is_empty() {
                    fds.push(PollFd::new(socket, flags));
                    whose.push(Watched::Socket(index));
                }
            }
            if room || self.stopping.is_some() {
                if let Some(why) = &yuna.why {
                    fds.push(PollFd::new(why, PollFlags::IN));
                    whose.push(Watched::Why(index));
                }
                fds.push(PollFd::new(yuna.pidfd(), PollFlags::IN));
                whose.push(Watched::End(index));
            }
        }
        match poll(&mut fds, timeout.as_ref()) {
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => return Ok(Ready::default()),
            Err(error) => return Err(error.into()),
        }
        let mut ready = Ready::default();
        let mut yunas: Vec<ReadyYuna> = (0..self.yunas.len())
            .map(|index| ReadyYuna {
                index,
                socket: false,
                why: false,
                ended: false,
            })
            .collect();
        for (fd, watched) in fds.iter().zip(whose) {
            // Anything but room to write: bytes, an end, an error, which the read then gives.
            let readable = !(fd.revents() - PollFlags::OUT).is_empty();
            match watched {
                Watched::Stop => ready.stop = readable,
                Watched::Swept => ready.swept = readable,
                Watched::Input => ready.input = readable,
                Watched::Written => {}
                Watched::Socket(index) => yunas[index].socket = readable && room,
                Watched::Why(index) => yunas[index].why = readable,
                Watched::End(index) => yunas[index].ended = readable,
            }
        }
        yunas.retain(|yuna| yuna.socket || yuna.why || yuna.ended);
        ready.yunas = yunas;
        Ok(ready)
    }

    /// Takes what each Yuna wrote: one read, so that none holds the others back; its last lines
    /// first when it cannot go on, or has ended.
    fn serve_yunas(&mut self, ready: &[ReadyYuna]) {
        let now = Instant::now();
        let mut ended = Vec::new();
        for &ReadyYuna {
            index,
            socket,
            why,
            ended: has_ended,
        } in ready
        {
            let yuna = &mut self.yunas[index];
            let mut lines = Vec::new();
            if why || has_ended {
                while yuna.read(&mut self.buffer, &mut lines) == SocketRead::Some {}
            } else if socket {
                yuna.read(&mut self.buffer, &mut lines);
            }
            for line in &lines {
                self.model.yuna_line(yuna.seat, line, now);
            }
            if (why || has_ended)
                && let Some(why) = yuna.read_why()
            {
                self.model.yuna_failed(yuna.seat, &why, now);
            }
            if has_ended && let Some(how) = yuna.reap() {
                self.model.yuna_ended(yuna.seat, &how);
                if yuna.killed {
                    self.sweeper.wanted = true;
                }
                ended.push(index);
            }
        }
        for index in ended.into_iter().rev() {
            self.yunas.remove(index);
        }
        if self.sweeper.wanted {
            self.sweeper.sweep();
        }
    }

    /// Reads what the client sent, once.
    fn read_input(&mut self) {
        let Some(input) = &self.input else {
            return;
        };
        let read = match rustix::io::read(input, &mut self.buffer) {
            Ok(0) => {
                if self.reader.has_partial_line() {
                    tracing::warn!("the client's input ends inside a line");
                }
                self.stop_for(Stop::InputClosed);
                return;
            }
            Ok(read) => read,
            Err(rustix::io::Errno::AGAIN | rustix::io::Errno::INTR) => return,
            Err(error) => {
                self.stop_for(Stop::Broken(format!("its input failed: {error}")));
                return;
            }
        };
        let mut lines = Vec::new();
        let pushed = self.reader.push(&self.buffer[..read], &mut lines);
        lines.reverse();
        self.lines = lines;
        if let Err(LineTooLong) = pushed {
            tracing::error!(limit = MAX_LINE, "a line from the client is too long");
            self.take_lines();
            self.stop_for(Stop::Broken(format!("a line passed {MAX_LINE} bytes")));
        }
    }

    /// Takes the client's lines read, in order, while there is room for their replies.
    fn take_lines(&mut self) {
        while self.has_room()
            && let Some(line) = self.lines.pop()
        {
            self.model.client_line(&line, Instant::now());
        }
    }
}

/// What a descriptor of [`Front::wait`] is.
#[derive(Debug, Clone, Copy)]
enum Watched {
    Stop,
    /// The pipe that the sweep's thread closes as it ends.
    Swept,
    Input,
    /// The client's output, which only wakes the wait: each round writes what waits.
    Written,
    Socket(usize),
    Why(usize),
    End(usize),
}

/// Sweeps the folders that killed Yunas left, one sweep at a time, on a thread of its own: a
/// killed Yuna's homes may hold thousands of files.
struct Sweeper {
    runtime_folder: PathBuf,
    /// Whether a Yuna was killed since the last sweep began.
    wanted: bool,
    /// The read end of a pipe whose other end the thread closes as it ends, while a sweep runs.
    running: Option<OwnedFd>,
    thread: Option<TaskThread>,
}

impl Sweeper {
    fn new(runtime_folder: PathBuf) -> Sweeper {
        Sweeper {
            runtime_folder,
            wanted: false,
            running: None,
            thread: None,
        }
    }

    /// Starts a sweep, unless one runs: its end starts the next, when a Yuna was killed meanwhile.
    fn sweep(&mut self) {
        if self.running.is_some() {
            return;
        }
        self.wanted = false;
        let folder = self.runtime_folder.clone();
        let started = pipe_with(PipeFlags::CLOEXEC)
            .map_err(io::Error::from)
            .and_then(|(ended, runs)| {
                let thread = tasks::spawn(Task::Sweep, move || {
                    sweep_folders(&folder);
                    drop(runs);
                })?;
                Ok((ended, thread))
            });
        match started {
            Ok((ended, thread)) => {
                self.running = Some(ended);
                self.thread = Some(thread);
            }
            Err(error) => tracing::warn!(%error, "the folders of killed Yunas are left"),
        }
    }

    /// The sweep that ran has ended.
    fn ended(&mut self) {
        self.running = None;
        if self.wanted {
            self.sweep();
        }
    }

    /// Sweeps what the Yunas killed last left, within the task's bound.
    fn finish(mut self) {
        let by = Instant::now() + Task::Sweep.join_bound();
        if let Some(thread) = self.thread.take() {
            thread.join_by(by);
        }
        self.ended();
        if let Some(thread) = self.thread.take() {
            thread.join_by(by);
        }
    }
}
