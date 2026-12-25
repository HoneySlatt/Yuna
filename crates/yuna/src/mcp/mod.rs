//! Yuna's MCP server ([ADR-0120](../../../../docs/adr/0120-the-mcp-server-a-private-yuna-on-stdio.md)),
//! in two parts
//! ([ADR-0222](../../../../docs/adr/0222-yuna-mcp-a-small-front-that-starts-a-yuna-for-each-seat.md)):
//!
//! - `front/`, what `yuna mcp` runs: a small process without a compositor, which speaks with the
//!   agent's client, starts a Yuna for each seat, and passes it that seat's calls;
//! - the rest, what each of those Yunas runs: [`Server`], a headless compositor that reads and
//!   answers MCP's lines on the socket the front gave it. The tests of one server and the parity
//!   script run it alone, by `yuna mcp --seat-server`, on their own pipes: it then serves several
//!   seats, and MCP's whole protocol, itself.
//!
//! What follows is of [`Server`]. Everything runs in the compositor's event loop, on its thread:
//! the client's input and output, the programs' output and exits, the calls that wait. Their
//! sources only note what came; after each round, [`Server::dispatch`] reads the requests, answers
//! them, and writes the replies. A call that waits is answered from a later round, or when its time
//! is up, on the real clock whatever the compositor's: [`tools::MAX_WAIT`] at most, under the time
//! a client gives a call. `notifications/cancelled` drops a waiting call unanswered.
//!
//! Everything an agent does is on a seat of its own, which `seat create` makes
//! ([ADR-0078](../../../../docs/adr/0078-agents-seats-in-one-yuna-frozen-until-stage-2s-core.md),
//! [ADR-0095](../../../../docs/adr/0095-an-agents-seat-through-mcp-its-tools-input-keyboard-layouts-and-closing.md)):
//! every tool names it, `clock` and `rest` unless one seat alone is live, and an id of another
//! seat's output, window or program is unknown there.
//!
//! Bounds ([ADR-0179](../../../../docs/adr/0179-replies-bounded-in-bytes-reserved-at-a-calls-start.md)):
//!
//! - A line over [`MAX_LINE`] ends the connection.
//! - A reply line takes [`MAX_REPLY`] at most, each tool's bounded by construction: every reply
//!   is written once, as its line, through one of three places that replace one past it by a
//!   failure that says so: `Server::queue_reply` for a reply that is not a tool's result,
//!   `Server::queue_tool_reply` for a call answered at once, and `Server::answer_waited` for a
//!   call that waited, whose line `tools::reserved_line` checks against its reservation too.
//! - While more than [`MAX_QUEUED_OUTPUT`] of replies wait, because the client does not read
//!   them, no further request is answered and its input is not read, and the answer of a call
//!   that waited is held, as its line, until the client has read enough
//!   (`Server::answer_waited`). The replies waiting pass the bound by one answer of a call that
//!   waited and one request's own reply at most: a request that closes a seat answers that
//!   seat's calls that waited, failed, before its own reply.
//! - A call that may wait reserves its answer's worst line when it starts, and the calls waiting
//!   and the answers held take [`MAX_PROMISED`] at most; a call that would pass it is refused at
//!   once, a seat's closing apart (`waits.rs`, `tools/reservations.rs`). An answer past its
//!   reservation, a `windows` wait with `colour` whose one window passes 1 MiB, is replaced by a
//!   failure that says how to ask less.
//! - The calls that wait are [`MAX_WAITING_CALLS`] at most (`waits.rs`), and the captures in
//!   flight one more than the encoders that run at once (`captures.rs`).
//!
//! The client's identity, its name and version as the first request that carries them gives
//! them, is logged once.
//!
//! With `--rest-audit`, each round's end logs the rest audit's second that ended, each client's
//! program named.
//!
//! A panic of the server's thread is fatal: the program's panic hook ends the programs and
//! removes their folder ([`Server::programs_folder`], [`end_after_panic`]), then stops Yuna. In a
//! debug build, `PANIC_ON_TOOL` makes a tool's call panic, for the tests of that path,
//! `PANIC_IN_ENCODERS` the first captures' encoders, whose panic fails their capture alone, and
//! `SEATS_IN_TREE_MODE` starts every seat's init in tree mode, for the tests of a kernel that
//! refuses the namespaces.
//!
//! This module holds [`Server`]: its state, its life in the loop, the client's lines read and
//! its replies written, and each request routed to its tool. Each group of tools adds its own
//! `impl Server` in a module of its own, so that a tool is read and changed alone:
//!
//! - `seats.rs`: `seat`, and a seat's closing;
//! - `outputs.rs`: `outputs` and `workspaces`;
//! - `input.rs`: `pointer` and `keyboard`, each call numbered for the inputs it sends;
//! - `frames.rs`: `frames`;
//! - `spawn.rs`: `spawn` and `accessibility`, and the programs' throttle and end;
//! - `waits.rs`: `windows`, `events` and `rest`, the seats' events recorded, and what every call
//!   that waits shares: its bound, its timer, its time up, its cancellation, its seat closed;
//! - `clipboard.rs`: `clipboard`;
//! - `captures.rs`: `capture`, and the encoders of its images;
//! - `clock.rs`: `clock`.
//!
//! What they share: the protocol in `protocol.rs`, the framing in `crate::ipc::lines`, which the
//! IPC socket shares, the tools' schemas, arguments and results in `tools/`, the programs in
//! `programs/`, the seats' events in `events.rs`, a capture's PNG in `image.rs`, each seat's
//! accessibility bus and session bus in `accessibility/`.

mod accessibility;
mod captures;
mod clipboard;
mod clock;
mod events;
mod frames;
mod front;
mod image;
mod input;
mod outputs;
mod programs;
mod protocol;
mod seats;
mod spawn;
mod tools;
mod waits;

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use calloop::channel::{self, SyncSender};
use calloop::generic::Generic;
use calloop::{Interest, Mode, PostAction, RegistrationToken};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::OFlags;
use serde_json::{Value, json};
use yuna_types::SeatId;

use crate::compositor::Compositor;
use crate::ipc::lines::{LineReader, LineTooLong, OutputQueue};
use crate::output::OutputMode;
use crate::rest::{Source, Wake, insert_source};
use crate::state::OWNER_SEAT;
use crate::tasks::{Task, TaskThread};
use crate::{CaptureMapping, CapturedFrame, Error};
use accessibility::Accessibility;
use captures::CaptureWait;
use clipboard::ClipboardRead;
use events::EventLog;
use image::Encoded;
use programs::Programs;
use protocol::{Call, ClientLog, Message, Revision, RpcError, Session};
use seats::SeatClosing;
use spawn::SpawnWait;
use tools::ToolResult;
use waits::{EventWait, RestWait, WindowWait};

pub use crate::ipc::MAX_LINE;
pub use accessibility::{
    APP_DEADLINE, MAX_IN_FLIGHT, MAX_NODES, MAX_TEXT, REWALK_AFTER, REWALK_INTERVAL,
};
pub use captures::{MAX_ENCODERS, RECENT_CAPTURES};
pub use events::{MAX_EVENTS, MAX_EVENTS_PER_REPLY};
pub use front::{IDS_APART, MAX_SEATS, run_front};
pub use image::{MAX_IMAGE_BYTES, MAX_IMAGE_SIDE};
#[cfg(debug_assertions)]
pub use programs::SEATS_IN_TREE_MODE;
pub use programs::{
    ACCESSIBILITY_VARIABLES, BUS_VARIABLE, END_GRACE, HOMES_LINK, KILL_WAIT, LOCK_FILE, LOG_HEAD,
    LOG_TAIL, LOGS_SHARE, MAX_KEPT, MAX_RUNNING, NO_ACCESSIBILITY_VARIABLES, PACE_PERIOD,
    SEAT_VARIABLE, end_after_panic, sweep_folders,
};
pub use protocol::{LEGACY_REVISION, MODERN_REVISION};
pub use tools::{
    DEFAULT_CLIPBOARD_BYTES, DEFAULT_LOG_READ, MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_TEXT_BYTES,
    MAX_CLOSING_PIDS, MAX_LOG_READ, MAX_PROMISED, MAX_REPLY, MAX_TEXT_REPLY, MAX_WAIT,
    MAX_WAITING_CALLS, MAX_WINDOWS_PER_PAGE,
};
// The bounds on what an agent's seat asks are the dispatch's, whoever asks (ADR-0183); MCP's
// schemas state them.
pub use crate::command::{MAX_OUTPUT_PIXELS, MAX_OUTPUT_SIDE, MAX_WORKSPACE_NAME};

/// How many bytes of replies may wait for the client before its input stops being read: 16 MiB,
/// room for a few captures (M1.5's C4) beside the replies to a burst of calls.
pub const MAX_QUEUED_OUTPUT: usize = 16 << 20;

/// The variable that, in a debug build, names a tool whose every call makes the server's thread,
/// Yuna's state thread, panic: what the tests of Yuna's fatal path use
/// ([ADR-0080](../../../../docs/adr/0080-what-survives-a-failure-and-yunas-own-panics.md)). It is
/// read when the server starts. A release build has neither the variable nor the panic.
#[cfg(debug_assertions)]
pub const PANIC_ON_TOOL: &str = "YUNA_PANIC_ON_TOOL";

/// The variable that, in a debug build, gives how many captures' encoders panic, the first ones:
/// what the test of an encoder's contained panic uses
/// ([ADR-0080](../../../../docs/adr/0080-what-survives-a-failure-and-yunas-own-panics.md)). It
/// is read when the server starts; a value that is not a number is none. A release build has
/// neither the variable nor the panic.
#[cfg(debug_assertions)]
pub const PANIC_IN_ENCODERS: &str = "YUNA_PANIC_IN_ENCODERS";

/// How much of the client's input is read at a time.
const READ_SIZE: usize = 64 * 1024;

/// How long Yuna, stopping, still tries to write the replies the client has not read.
const LAST_WRITE_WAIT: Duration = Duration::from_secs(1);

/// The most bytes of the cause that a Yuna that cannot go on gives the front that started it: 4
/// KiB, which a pipe takes whole or not at all (`PIPE_BUF`), and an empty one always.
pub const MAX_WHY: usize = 4 << 10;

/// Writes the replies the client has not read, for [`LAST_WRITE_WAIT`] at most: the last thing a
/// server that stops writes.
fn write_last(replies: &mut OutputQueue, output: &OwnedFd) {
    let until = Instant::now() + LAST_WRITE_WAIT;
    while !replies.is_empty() && replies.write_to(output).is_ok() && !replies.is_empty() {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let mut fds = [PollFd::new(output, PollFlags::OUT)];
        let timeout = Timespec {
            tv_sec: left.as_secs() as i64,
            tv_nsec: i64::from(left.subsec_nanos()),
        };
        if !matches!(poll(&mut fds, Some(&timeout)), Ok(1..)) {
            break;
        }
    }
}

/// What the event loop's sources noted during a round, read after it.
#[derive(Debug, Default)]
struct Events {
    input_readable: bool,
    children_ended: bool,
    /// The programs' throttle ended: their output is read again.
    throttle_ended: bool,
    stop: bool,
    /// The waiting calls whose time is up, by key.
    timed_out: Vec<u64>,
    /// The `clipboard get` calls whose pipe may be read, by key.
    clipboards_readable: Vec<u64>,
    /// The seat closings whose stage is up, by key.
    closings_due: Vec<u64>,
    /// The captures' images encoded, by key.
    encoded: Vec<(u64, Result<Encoded, String>)>,
}

/// The MCP server around its compositor.
pub struct Server {
    compositor: Compositor,
    session: Session,
    input: OwnedFd,
    input_source: RegistrationToken,
    input_paused: bool,
    output: OwnedFd,
    /// The flags of `output` before Yuna made it non-blocking, given back when it stops.
    output_flags: OFlags,
    /// The source that wakes the loop when `output` can take more; none for a file.
    output_source: Option<RegistrationToken>,
    output_watched: bool,
    reader: LineReader,
    /// Lines read and not yet answered, while too many replies wait.
    lines: VecDeque<Vec<u8>>,
    read_buffer: Vec<u8>,
    queue: OutputQueue,
    /// The answers of calls that waited, held as their lines, their newlines apart, oldest
    /// first, while too many replies wait. No request is answered while one is held, so that no
    /// call starts meanwhile. Each fits what its call reserved, takes no more memory than its
    /// length ([`tools::reserved_line`]), and they count with the calls waiting against
    /// [`MAX_PROMISED`] (`Server::promised`).
    held: VecDeque<String>,
    events: Rc<RefCell<Events>>,
    waits: Vec<WindowWait>,
    event_waits: Vec<EventWait>,
    rest_waits: Vec<RestWait>,
    /// The agents' seats' events.
    event_log: EventLog,
    /// The keys of waiting calls and of closings, never reused.
    next_wait: u64,
    closings: Vec<SeatClosing>,
    captures: Vec<CaptureWait>,
    clipboard_reads: Vec<ClipboardRead>,
    /// Where the encoders send the captures' images, by key: bounded by [`MAX_ENCODERS`], since
    /// each encoder sends one and no more run.
    encoder_results: SyncSender<(u64, Result<Encoded, String>)>,
    /// Each seat's last captures, newest last, by id, which `pointer` takes.
    recent_captures: HashMap<SeatId, VecDeque<(u64, CaptureMapping)>>,
    /// The next capture's id: ids increase and are never reused.
    next_capture: u64,
    /// The encoders' threads running, those of captures cancelled included: counted when each
    /// starts, until its image comes back.
    encoders_running: usize,
    /// How many encoders may run at once on this machine ([`captures::encoder_limit`]).
    encoder_limit: usize,
    /// The encoders' threads not yet seen ended, joined within a bound when the server finishes.
    encoders: Vec<TaskThread>,
    /// The frames of captures copied while the limit of encoders ran, by capture key, oldest
    /// first: each starts its encoder when one ends. One a seat at most, as its capture.
    waiting_encoders: VecDeque<(u64, CapturedFrame)>,
    /// The programs, when the server may start some, with SIGCHLD's pipe.
    programs: Option<(Programs, OwnedFd)>,
    /// The program each connected client belongs to, by the client's number
    /// ([`RestCounts::clients`](crate::rest::RestCounts::clients)), resolved once from the record
    /// made when Yuna accepted it ([`Server::resolve_arrivals`], ADR-0156): what `client_left`,
    /// `rest` and the rest audit's log name it by, even once the program is forgotten. A client
    /// of no program has no entry. Bound: the clients connected, each entry dropped when its
    /// client's departure is recorded.
    client_programs: HashMap<u64, u64>,
    /// How many `pointer` and `keyboard` calls were made: the last one's number, which its inputs
    /// name (`input.rs`).
    input_calls: u64,
    /// Whether the timer that ends the programs' throttle is armed.
    throttle_armed: bool,
    /// The seats' two buses, the accessibility bus and the session bus, and the `accessibility`
    /// calls in flight.
    accessibility: Accessibility,
    /// The programs waiting for their seat's two buses, in the order they were asked.
    spawn_waits: Vec<SpawnWait>,
    /// Why the server stops, once it does.
    stopping: Option<Stop>,
    client_log: ClientLog,
    /// The tool whose calls panic, from [`PANIC_ON_TOOL`].
    #[cfg(debug_assertions)]
    panic_on_tool: Option<String>,
    /// How many of the next captures' encoders panic, from [`PANIC_IN_ENCODERS`].
    #[cfg(debug_assertions)]
    encoder_panics: u32,
}

/// Why the server stops.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// The client closed its input: the end MCP's stdio asks for.
    InputClosed,
    /// SIGTERM or SIGINT came.
    Signal,
    /// The client broke the connection: a line too long, its input or output failing.
    Broken(String),
}

/// `XDG_RUNTIME_DIR`, where the seats' sockets and the programs' logs go; an error when it is not
/// set, or not an absolute path.
pub fn runtime_folder() -> Result<PathBuf, Error> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|folder| folder.is_absolute())
        .ok_or_else(|| {
            Error::Socket(
                "XDG_RUNTIME_DIR is not set, or not an absolute path; the seats' sockets and the \
                 programs' logs go there"
                    .to_owned(),
            )
        })
}

/// Whether epoll refused a descriptor because it cannot be watched: a regular file, or a device
/// such as `/dev/null`.
fn is_not_pollable(error: &calloop::Error) -> bool {
    matches!(error, calloop::Error::IoError(io)
        if io.raw_os_error() == Some(rustix::io::Errno::PERM.raw_os_error()))
}

impl Server {
    /// A server for `compositor`, reading the client's requests from `input` and writing replies
    /// to `output`, which it makes non-blocking until it stops. With `children`, the read end of
    /// a pipe that SIGCHLD writes to, in a process that is its children's subreaper, each seat
    /// gets a Wayland socket and `spawn` starts programs, under each seat's init; their folder is
    /// made in `XDG_RUNTIME_DIR`. Without, a seat's clients connect only through
    /// [`Compositor::connect_client_to`], and `spawn` is refused. The server is made, and run, on
    /// the thread that lives as long as the process, Yuna's state thread: a seat's init dies
    /// with the thread that started it.
    pub fn new(
        mut compositor: Compositor,
        input: OwnedFd,
        output: OwnedFd,
        children: Option<OwnedFd>,
    ) -> Result<Server, Error> {
        compositor.watch_client_arrivals();
        compositor.watch_events();
        let failed = |what: &str, error: &dyn std::fmt::Display| {
            Error::EventLoop(format!("the MCP server's {what}: {error}"))
        };
        let output_flags = rustix::fs::fcntl_getfl(&output).map_err(|e| failed("output", &e))?;
        let events = Rc::new(RefCell::new(Events::default()));
        let handle = compositor.loop_handle();
        // A descriptor that cannot be watched, a regular file or `/dev/null`, is `None`.
        let watch = |fd: &OwnedFd, interest: Interest, source: Source, note: fn(&mut Events)| {
            let fd = fd.try_clone().map_err(|e| failed("descriptors", &e))?;
            let events = events.clone();
            let inserted = insert_source(
                &handle,
                Wake::of(source),
                Generic::new(fd, interest, Mode::Level),
                move |_, _, _| {
                    note(&mut events.borrow_mut());
                    Ok(PostAction::Continue)
                },
            );
            match inserted {
                Ok(token) => Ok(Some(token)),
                Err(error) if is_not_pollable(&error.error) => Ok(None),
                Err(error) => Err(failed("event loop", &error.error)),
            }
        };
        let input_source = watch(&input, Interest::READ, Source::McpInput, |events| {
            events.input_readable = true
        })?
        .ok_or_else(|| {
            Error::EventLoop(
                "the MCP server reads a pipe or a socket, an MCP client's, not a file".to_owned(),
            )
        })?;
        // Writable only wakes the loop: each round writes what waits. A file is never watched:
        // a write to it does not wait.
        let output_source = watch(&output, Interest::WRITE, Source::McpOutput, |_| {})?;
        if let Some(source) = &output_source {
            handle
                .disable(source)
                .map_err(|e| failed("event loop", &e))?;
        }
        let programs = match children {
            None => None,
            Some(children) => {
                rustix::io::ioctl_fionbio(&children, true).map_err(|e| failed("SIGCHLD", &e))?;
                watch(&children, Interest::READ, Source::ChildEnded, |events| {
                    events.children_ended = true
                })?
                .ok_or_else(|| Error::EventLoop("SIGCHLD's pipe cannot be watched".to_owned()))?;
                let programs = Programs::new(&runtime_folder()?)
                    .map_err(|e| failed("programs' folder", &e))?;
                Some((programs, children))
            }
        };
        let (encoder_results, encoded) = channel::sync_channel(MAX_ENCODERS);
        let noted = events.clone();
        insert_source(
            &handle,
            Wake::of(Source::Encoders),
            encoded,
            move |event, _, _| {
                if let channel::Event::Msg(message) = event {
                    noted.borrow_mut().encoded.push(message);
                }
            },
        )
        .map_err(|e| failed("event loop", &e.error))?;
        // Last, so that a server that fails to start leaves its caller's output as it was.
        rustix::fs::fcntl_setfl(&output, output_flags | OFlags::NONBLOCK)
            .map_err(|e| failed("output", &e))?;
        Ok(Server {
            compositor,
            session: Session::default(),
            input,
            input_source,
            input_paused: false,
            output,
            output_flags,
            output_source,
            output_watched: false,
            reader: LineReader::default(),
            lines: VecDeque::new(),
            read_buffer: vec![0; READ_SIZE],
            queue: OutputQueue::default(),
            held: VecDeque::new(),
            events,
            waits: Vec::new(),
            event_waits: Vec::new(),
            rest_waits: Vec::new(),
            event_log: EventLog::default(),
            next_wait: 1,
            closings: Vec::new(),
            captures: Vec::new(),
            clipboard_reads: Vec::new(),
            encoder_results,
            recent_captures: HashMap::new(),
            next_capture: 1,
            encoders_running: 0,
            encoder_limit: captures::encoder_limit(std::thread::available_parallelism().ok()),
            encoders: Vec::new(),
            waiting_encoders: VecDeque::new(),
            programs,
            client_programs: HashMap::new(),
            input_calls: 0,
            throttle_armed: false,
            accessibility: Accessibility::new(handle.clone()),
            spawn_waits: Vec::new(),
            stopping: None,
            client_log: ClientLog::default(),
            #[cfg(debug_assertions)]
            panic_on_tool: std::env::var(PANIC_ON_TOOL).ok(),
            #[cfg(debug_assertions)]
            encoder_panics: std::env::var(PANIC_IN_ENCODERS)
                .ok()
                .and_then(|count| count.parse().ok())
                .unwrap_or(0),
        })
    }

    /// Sets the mode of a new seat's output when `seat create` gives none: `yuna mcp --output`.
    /// The compositor keeps it, as the values an output added takes when a command leaves them
    /// out.
    pub fn set_seat_output(&mut self, mode: OutputMode) {
        self.compositor.set_default_output(mode);
    }

    /// Has it serve seat `seat` alone, behind the front that started this Yuna
    /// ([ADR-0222](../../../../docs/adr/0222-yuna-mcp-a-small-front-that-starts-a-yuna-for-each-seat.md)):
    /// its first seat takes that handle; its outputs, windows, programs and captures are counted
    /// from the seat's own start, so that an id given with another seat is refused; and the front
    /// has chosen each request's revision, and logged the client. Before any call is answered.
    pub fn serve_front(&mut self, seat: SeatId) -> Result<(), Error> {
        let first = front::first_id(seat);
        self.compositor.start_ids_at(seat, first)?;
        if let Some((programs, _)) = &mut self.programs {
            programs.start_ids_at(first);
        }
        self.next_capture = first;
        self.session = Session::behind_front();
        self.client_log = ClientLog::silent();
        Ok(())
    }

    /// The compositor it serves.
    pub fn compositor(&mut self) -> &mut Compositor {
        &mut self.compositor
    }

    /// Bytes of replies waiting for the client. For tests.
    #[doc(hidden)]
    pub fn queued_output(&self) -> usize {
        self.queue.len()
    }

    /// Whether the client's input is not read, while its replies wait. For tests.
    #[doc(hidden)]
    pub fn input_paused(&self) -> bool {
        self.input_paused
    }

    /// The bytes Yuna holds for its client's calls that wait: their reservations, the seats'
    /// closings' included, and the answers held. Within [`MAX_PROMISED`] but for the closings,
    /// which are never refused. For tests.
    #[doc(hidden)]
    pub fn promised(&self) -> usize {
        self.promised_now().total()
    }

    /// How many encoders' threads run, as the server counts them. For tests.
    #[doc(hidden)]
    pub fn encoders_running(&self) -> usize {
        self.encoders_running
    }

    /// How many encoders may run at once on this machine: [`MAX_ENCODERS`], or fewer on a
    /// machine of fewer than five cores. For tests.
    #[doc(hidden)]
    pub fn encoder_limit(&self) -> usize {
        self.encoder_limit
    }

    /// Records the seats' events now, as the end of each round does. For measures.
    #[doc(hidden)]
    pub fn record_events_now(&mut self) {
        self.record_events();
    }

    /// The folder of its seats' sockets and its programs' logs, `yuna-mcp-<pid>` in
    /// `XDG_RUNTIME_DIR`, when it may start programs: what the fatal path removes.
    pub fn programs_folder(&self) -> Option<&Path> {
        self.programs
            .as_ref()
            .map(|(programs, _)| programs.folder())
    }

    /// Why it stops, once it does: nothing more is read, and [`Server::finish`] ends it.
    pub fn stopping(&self) -> Option<&Stop> {
        self.stopping.as_ref()
    }

    /// Runs one round of the compositor's loop, waiting up to `timeout` (`None`: as long as it
    /// takes), then answers what came: requests, cancellations, ended programs, clipboard reads
    /// whose data came, calls whose time is up or whose window opened; records the round's events
    /// and answers the calls waiting for them; then writes the replies, and logs the rest audit's
    /// second that ended, if it logs them.
    pub fn dispatch(&mut self, timeout: Option<Duration>) -> Result<(), Error> {
        let wakeups = self.compositor.counters().wakeups;
        self.compositor.dispatch(timeout)?;
        // In the round that accepted them, before a call may forget a program.
        self.resolve_arrivals();
        // Read now: a call answered below may run the clock's deadlines.
        let round_sources = self.compositor.rest_round_sources();
        let events = std::mem::take(&mut *self.events.borrow_mut());
        if events.stop {
            self.stop(Stop::Signal);
        }
        if events.children_ended
            && let Some((programs, children)) = &mut self.programs
        {
            yuna_process::drain(children.as_fd());
            let compositor = &mut self.compositor;
            let accessibility = &mut self.accessibility;
            programs.reap(|pid, status| {
                compositor.child_reaped(pid, status);
                accessibility.child_reaped(pid, status);
            });
        }
        // Before any call is answered: a slowed program's step due is sent before a call ends
        // its pace, and a tree that ended is known.
        if let Some((programs, _)) = &mut self.programs {
            programs.service(&self.compositor.loop_handle());
        }
        for key in events.closings_due {
            self.closing_stage_up(key);
        }
        self.answer_closings_done();
        self.throttle_programs(events.throttle_ended);
        if events.input_readable && self.stopping.is_none() && self.lines.is_empty() {
            self.read_input();
        }
        self.answer_lines();
        // Before the times up, so that a read whose data came is answered with it.
        self.read_clipboards(events.clipboards_readable);
        for key in events.timed_out {
            self.answer_timed_out(key, round_sources);
        }
        // The encoders that ended first, so that the captures copied take their places.
        self.note_encoded(events.encoded);
        self.encode_copied_captures();
        self.answer_captures_due();
        // A window is told once it is placed: after the arrangement that follows its mapping.
        if !self.waits.is_empty() && !self.compositor.arrangement_pending() {
            self.answer_waits();
        }
        if self.accessibility.has_work() {
            let outcome = self.accessibility.service(&self.compositor);
            self.take_accessibility(outcome);
        }
        // What the calls changed reaches the compositor's clients now.
        self.compositor.flush();
        // Once the round has ended, the clients it freed included.
        self.record_events();
        self.answer_event_waits();
        self.write_output();
        self.compositor.log_counters_after(wakeups);
        let client_programs = &self.client_programs;
        self.compositor
            .log_ended_rest_second(&|number| client_programs.get(&number).copied());
        Ok(())
    }

    /// Resolves the program of each client the compositor served since the last call, from the
    /// record made when Yuna accepted it, and keeps it by the client's number
    /// ([ADR-0156](../../../../docs/adr/0156-a-clients-pidfd-at-accept-its-life-read-by-poll.md)).
    /// [`Programs::program_of`] gives the same answer at any time until a program is forgotten:
    /// so this runs in the round that accepted the client, before any step that may forget a
    /// program, and before the departures are recorded, so that each finds its arrival resolved.
    fn resolve_arrivals(&mut self) {
        let arrivals = self.compositor.take_client_arrivals();
        let Some((programs, _)) = &self.programs else {
            return;
        };
        for arrival in arrivals {
            if let Some(program) = programs.program_of(arrival.seat, &arrival.process) {
                self.client_programs.insert(arrival.number, program);
            }
        }
    }

    /// Runs until the client closes its input, `stop` (the read end of a pipe SIGTERM and SIGINT
    /// write to) can be read, or the connection breaks; then ends the programs and returns why.
    pub fn run(mut self, stop: OwnedFd) -> Result<Stop, Error> {
        let events = self.events.clone();
        insert_source(
            &self.compositor.loop_handle(),
            Wake::of(Source::StopSignal),
            Generic::new(stop, Interest::READ, Mode::Level),
            move |_, _, _| {
                events.borrow_mut().stop = true;
                Ok(PostAction::Remove)
            },
        )
        .map_err(|e| Error::EventLoop(e.error.to_string()))?;
        let result = loop {
            if self.stopping.is_some() {
                break Ok(());
            }
            // Lines read and not answered, for want of room, are answered once the client read
            // enough, which nothing tells when its replies go to a file.
            let timeout = (self.has_room() && !self.lines.is_empty()).then_some(Duration::ZERO);
            if let Err(error) = self.dispatch(timeout) {
                self.stop(Stop::Broken(format!("the compositor failed: {error}")));
                break Err(error);
            }
        };
        // Even when the loop failed: the programs end, and their folder goes.
        let stop = self.finish();
        result.map(|()| stop)
    }

    /// Ends the server: writes, for up to a second, the replies the client has not read, gives
    /// its output back its flags, ends every program and removes their folder, and joins the
    /// encoders still running within their bound (`tasks.rs`). Returns why it stopped.
    pub fn finish(mut self) -> Stop {
        let handle = self.compositor.loop_handle();
        // Nothing more is read; what is left to write is written here.
        let _ = handle.disable(&self.input_source);
        if let Some(source) = &self.output_source {
            let _ = handle.disable(source);
        }
        // A closing still waiting is answered: Yuna's stopping ends what it waited for.
        for closing in std::mem::take(&mut self.closings) {
            if let Some(timer) = closing.timer {
                handle.remove(timer);
            }
            self.answer_closing(closing);
        }
        // Stopping, Yuna reads nothing more: what it holds is written with the rest, for a
        // second at most.
        for line in std::mem::take(&mut self.held) {
            self.queue.push_line(&line);
        }
        write_last(&mut self.queue, &self.output);
        let _ = rustix::fs::fcntl_setfl(&self.output, self.output_flags);
        // The buses' daemons end among every process under Yuna.
        self.accessibility.stop();
        if let Some((mut programs, children)) = self.programs.take() {
            self.end_programs(&mut programs, &children);
            programs.remove_folder();
        }
        let encoders_by = Instant::now() + Task::Encoder.join_bound();
        for encoder in std::mem::take(&mut self.encoders) {
            encoder.join_by(encoders_by);
        }
        let stop = self.stopping.take().unwrap_or(Stop::Signal);
        tracing::info!(reason = ?stop, "the MCP server stops");
        stop
    }

    fn stop(&mut self, reason: Stop) {
        if self.stopping.is_none() {
            self.stopping = Some(reason);
        }
    }

    /// Reads what the client sent, once, and answers each whole line.
    fn read_input(&mut self) {
        let read = match rustix::io::read(&self.input, &mut self.read_buffer) {
            Ok(0) => {
                if self.reader.has_partial_line() {
                    tracing::warn!("the client's input ends inside a line");
                }
                self.compositor.loop_handle().remove(self.input_source);
                self.stop(Stop::InputClosed);
                return;
            }
            Ok(read) => read,
            Err(rustix::io::Errno::AGAIN | rustix::io::Errno::INTR) => return,
            Err(error) => {
                self.stop(Stop::Broken(format!("its input failed: {error}")));
                return;
            }
        };
        let mut lines = Vec::new();
        let pushed = self.reader.push(&self.read_buffer[..read], &mut lines);
        self.lines.extend(lines);
        if let Err(LineTooLong) = pushed {
            tracing::error!(limit = MAX_LINE, "a line from the client is too long");
            self.stop(Stop::Broken(format!("a line passed {MAX_LINE} bytes")));
        }
    }

    /// Answers the lines read, in order, while fewer than [`MAX_QUEUED_OUTPUT`] bytes of
    /// replies wait and no answer is held; the rest wait for the client to read.
    fn answer_lines(&mut self) {
        while self.has_room()
            && let Some(line) = self.lines.pop_front()
        {
            self.answer_line(&line);
        }
    }

    /// Whether a reply may be queued now: fewer than [`MAX_QUEUED_OUTPUT`] bytes wait, and no
    /// answer held waits before it.
    fn has_room(&self) -> bool {
        self.held.is_empty() && self.queue.len() < MAX_QUEUED_OUTPUT
    }

    /// Answers request `id`, a call that waited and reserved `reserved` bytes, with `result`:
    /// its line is written once, checked against its reservation ([`tools::reserved_line`]), and
    /// queued now when there is room, else held until the client has read enough. A burst of
    /// answers, 64 waiting calls answered in one round, never passes the replies that may wait
    /// by more than one answer.
    pub(super) fn answer_waited(
        &mut self,
        id: Value,
        revision: Revision,
        reserved: usize,
        result: ToolResult,
    ) {
        let line = tools::reserved_line(result, id, revision, reserved);
        if self.has_room() {
            self.queue.push_line(&line);
        } else {
            self.held.push_back(line);
        }
    }

    /// Queues the answers held, oldest first, while fewer than [`MAX_QUEUED_OUTPUT`] bytes
    /// wait.
    fn release_held(&mut self) {
        while self.queue.len() < MAX_QUEUED_OUTPUT
            && let Some(line) = self.held.pop_front()
        {
            self.queue.push_line(&line);
        }
    }

    /// Queues the reply to request `id` that gives a tool's `result` now, shaped for `revision`:
    /// one of the two ways a reply that did not wait is queued, the other
    /// [`Server::queue_reply`]. Past [`MAX_REPLY`], it is replaced by a failure that says so
    /// ([`ToolResult::into_line`]).
    fn queue_tool_reply(&mut self, id: Value, revision: Revision, result: ToolResult) {
        self.queue.push_line(result.into_line(id, revision));
    }

    /// Queues `reply`, a reply that is not a tool's result: an error, the discovery, the list of
    /// tools, a ping's answer. Past [`MAX_REPLY`], it is replaced by an error that says so
    /// ([`tools::bounded_line`]).
    fn queue_reply(&mut self, reply: Value) {
        self.queue.push_line(tools::bounded_line(reply));
    }

    fn answer_line(&mut self, line: &[u8]) {
        match protocol::read_message(line) {
            Err(response) => self.queue_reply(response),
            Ok(Message::Response) => {}
            Ok(Message::Notification { method, params }) => {
                if method == "notifications/cancelled"
                    && let Some(id) = protocol::cancelled_request(&params)
                {
                    let id = id.clone();
                    self.cancel(&id);
                }
            }
            Ok(Message::Request { id, method, params }) => {
                self.client_log.note(&method, &params);
                match self.session.route(&method, &params) {
                    Ok((revision, call)) => self.answer(id, revision, call),
                    Err(error) => self.queue_reply(protocol::error_response(id, &error)),
                }
            }
        }
    }

    fn answer(&mut self, id: Value, revision: Revision, call: Call) {
        let result = match call {
            Call::Discover => protocol::discover_result(),
            Call::Initialize => protocol::initialize_result(),
            Call::Ping => json!({}),
            Call::ListTools => protocol::tools_list_result(revision, tools::definitions()),
            Call::Tool { name, arguments } => {
                #[cfg(debug_assertions)]
                self.panic_if_asked(&name);
                let result = match name.as_str() {
                    "seat" => match self.seat(&id, revision, arguments) {
                        Some(result) => result,
                        // It waits for the seat's processes, and is answered later.
                        None => return,
                    },
                    "outputs" => self.outputs(arguments),
                    "workspaces" => self.workspaces(arguments),
                    "pointer" => self.pointer(arguments),
                    "keyboard" => self.keyboard(arguments),
                    "spawn" => match self.spawn(&id, revision, arguments) {
                        Some(result) => result,
                        // It waits for its seat's two buses, and is answered later.
                        None => return,
                    },
                    "accessibility" => match self.accessibility_call(&id, revision, arguments) {
                        Some(result) => result,
                        // It walks or waits, and is answered later.
                        None => return,
                    },
                    "windows" => match self.windows(&id, revision, arguments) {
                        Some(result) => result,
                        // It waits, and is answered later.
                        None => return,
                    },
                    "events" => match self.events(&id, revision, arguments) {
                        Some(result) => result,
                        // It waits, and is answered later.
                        None => return,
                    },
                    "frames" => self.frames(arguments),
                    "rest" => match self.rest(&id, revision, arguments) {
                        Some(result) => result,
                        // It counts until its time is up, and is answered then.
                        None => return,
                    },
                    "capture" => match self.capture(&id, revision, arguments) {
                        Some(result) => result,
                        // It waits for its frame, and is answered later.
                        None => return,
                    },
                    "clipboard" => match self.clipboard(&id, revision, arguments) {
                        Some(result) => result,
                        // It waits for its selection's data, and is answered later.
                        None => return,
                    },
                    "clock" => self.clock(arguments),
                    _ => {
                        let error = RpcError {
                            code: protocol::INVALID_PARAMS,
                            message: format!("Unknown tool: {name}"),
                            data: None,
                        };
                        self.queue_reply(protocol::error_response(id, &error));
                        return;
                    }
                };
                self.queue_tool_reply(id, revision, result);
                return;
            }
        };
        self.queue_reply(protocol::response(id, result));
    }

    /// Panics when [`PANIC_ON_TOOL`] names `tool`: the state thread's panic that the tests of
    /// the fatal path ask for, in a debug build alone.
    #[cfg(debug_assertions)]
    fn panic_if_asked(&self, tool: &str) {
        if self.panic_on_tool.as_deref() == Some(tool) {
            panic!("{PANIC_ON_TOOL} asks Yuna's state thread to panic when `{tool}` is called");
        }
    }

    /// The agent seat `seat`, while it exists; a failure that says so otherwise.
    fn agent_seat(&self, seat: u64) -> Result<SeatId, ToolResult> {
        let id = SeatId(seat);
        if id != OWNER_SEAT && self.compositor.seats().contains(&id) {
            Ok(id)
        } else {
            Err(ToolResult::failed(format!(
                "no seat {seat}: create one with `seat create`"
            )))
        }
    }

    /// Writes what waits, the answers held as room comes, watches the output while some is
    /// left, and stops reading the input while too much is, or an answer is held.
    fn write_output(&mut self) {
        loop {
            self.release_held();
            if let Err(error) = self.queue.write_to(&self.output) {
                self.stop(Stop::Broken(format!("its output failed: {error}")));
                return;
            }
            // A file takes every byte at once and never wakes the loop: what is held goes now.
            if self.held.is_empty() || !self.queue.is_empty() {
                break;
            }
        }
        let handle = self.compositor.loop_handle();
        let watch = !self.queue.is_empty();
        if watch != self.output_watched
            && let Some(source) = &self.output_source
        {
            let changed = if watch {
                handle.enable(source)
            } else {
                handle.disable(source)
            };
            if changed.is_ok() {
                self.output_watched = watch;
            }
        }
        let pause = !self.has_room();
        if pause != self.input_paused && self.stopping.is_none() {
            let changed = if pause {
                handle.disable(&self.input_source)
            } else {
                handle.enable(&self.input_source)
            };
            if changed.is_ok() {
                self.input_paused = pause;
                tracing::debug!(paused = pause, "the client's input");
            }
        }
    }
}
