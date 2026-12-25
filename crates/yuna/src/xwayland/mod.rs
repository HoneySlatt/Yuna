//! XWayland: X11 programs on Yuna, one Xwayland per seat, started on demand, behind a cookie
//! ([ADR-0066](../../../../docs/adr/0066-yunas-own-x11-window-manager-on-x11rb.md),
//! [ADR-0067](../../../../docs/adr/0067-one-xwayland-per-seat-on-demand-behind-a-cookie.md),
//! [ADR-0068](../../../../docs/adr/0068-x11-windows-drawn-by-yuna-through-an-area-filter.md)).
//!
//! When XWayland is on ([`XwaylandConfig`]), each seat that gets a Wayland socket gets an X
//! display of its own: a number, two listening sockets, a lock and a cookie (`display.rs`). Yuna
//! watches the sockets; nothing runs until an X11 program connects. Each seat's display then goes
//! through three phases, all on Yuna's loop, none of them waiting:
//!
//! - **Watching**: the first connection starts Xwayland (`server.rs`) on the display's sockets,
//!   with a Wayland connection Yuna records as a client of the seat, at the client scale S, the
//!   largest of the seat's outputs then, fixed for that Xwayland's life. Yuna stops watching: the
//!   waiting program stays in the socket's backlog until Xwayland accepts it.
//! - **Serving**: once `-displayfd` gives the number, the manager's thread connects and takes
//!   charge (`manager/mod.rs`); once it owns `WM_S0`, Xwayland accepts the waiting program. A start
//!   that has not reached that point within [`START_TIMEOUT`] is ended. Xwayland ends itself
//!   [`XwaylandConfig::idle_seconds`] after its last X11 client leaves; it may also crash, be
//!   killed, or be ended by Yuna when its manager fails or stalls: when it has taken none of the
//!   commands Yuna owes it for [`MANAGER_STALL`], and still none [`STALL_RECHECK`] later, or when
//!   they pass their bound (`manager/owed.rs`). Its pidfd reaps it, or, in `yuna mcp`,
//!   the reaping of every child gives its status ([`Xwayland::child_reaped`]); its Wayland
//!   client goes, and the display is watched again.
//! - **Paused**: after starts that fail in a row, the display waits before it is watched again
//!   ([`pause_after`]); programs that connect meanwhile wait in the backlog.
//!
//! While it serves, its manager posts what X11 windows do, handled in a slice of each round
//! ([`MANAGER_SLICE`]), and Yuna's state makes windows of the layout of them (`windows.rs`),
//! menus of its override-redirect windows (`menus.rs`), each paired with its Wayland surface
//! through xwayland-shell-v1 (`shell.rs`), and waits on their sync requests and pings
//! (`answers.rs`); what the state decides goes back to the manager as commands, at the round's
//! end ([`Xwayland::send_commands`]). A manager that owes commands from an earlier round, checked
//! at each round, has its watchdog armed, and only until it takes them: it then pings Yuna's
//! loop, which disarms it, so that no watchdog stays armed at rest. A manager that takes them at
//! once, as one served does, most often never has one. The manager also carries the seat's
//! clipboard and primary selection between X11 and Wayland, both ways: on its thread
//! (`bridge.rs`), Yuna's state deciding what the seat's Wayland selections are
//! (`selections.rs`). And it carries drags between them, both ways: XDND on its thread
//! (`xdnd.rs`), each seat's drags decided on Yuna's side (`drag_session.rs`, carried out by
//! `drags.rs`).
//!
//! A seat removed ends its Xwayland and removes its display's files; so does the compositor when
//! it drops, which reaps each Xwayland within `REAP_BOUND` and joins its manager within its
//! bound (`tasks.rs`). At rest, before the first connection and
//! after Xwayland exits, Yuna holds two sockets per seat and nothing else: no process, no timer.

mod answers;
mod bridge;
mod display;
mod drag_session;
mod drags;
mod latin1;
mod manager;
mod menus;
mod properties;
mod selections;
mod server;
mod shell;
mod windows;
mod xdnd;

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use calloop::channel::{self, Channel};
use calloop::generic::Generic;
use calloop::ping::{self, Ping};
use calloop::timer::{TimeoutAction, Timer};
use calloop::{Interest, LoopHandle, Mode, PostAction, RegistrationToken};
use rustix::io::Errno;
use rustix::process::{Pid, WaitStatus};
use yuna_process::{End, find_program, kill, kill_and_reap, reap};
use yuna_types::SeatId;

use crate::ClockMode;
use crate::clock::Deadline;
use crate::render::Device;
use crate::rest::{Source, Wake, insert_source};
use crate::state::State;
use crate::tasks::{Task, TaskThread};
pub use answers::{X11_PING_TIMEOUT, X11_SYNC_TIMEOUT};
pub(crate) use bridge::{
    MAX_MIME_TYPE_BYTES, MAX_MIME_TYPES, Selection, TransferEnd, WaylandReader,
};
pub use bridge::{
    MAX_X11_MIME_ATOMS, MAX_X11_TRANSFER_BYTES, MAX_X11_TRANSFERS, X11_TRANSFER_TIMEOUT,
};
use display::Display;
pub use display::{MAX_DISPLAYS, remove_displays_after_panic};
pub(crate) use drags::{WaylandDragSource, X11DragSource};
pub use manager::MAX_PROPERTIES_PER_CLIENT;
use manager::{Commands, ManagerEvent, OverBound, Stop};
#[cfg(debug_assertions)]
pub use manager::{PANIC_ON_X11_CLOSE, X11_OWED_BOUND};
pub(crate) use menus::ShownMenus;
pub use menus::{DrawnX11Menu, MAX_MENUS_PER_CLIENT, MAX_MENUS_PER_XWAYLAND};
pub(crate) use shell::{SURFACE_ROLE, shell_global};
pub(crate) use windows::{X11Client, X11Toplevel, X11Windows};

/// How long Xwayland waits, by default, once its last X11 client has left, before it ends:
/// `-terminate`'s delay, as KWin has it. A program started again within it finds Xwayland
/// running.
pub const IDLE_SECONDS: u32 = 10;

/// How long a start may take, from the spawn to the manager owning `WM_S0`, before Yuna ends it
/// as failed: a start takes a fraction of a second, a few seconds on a loaded machine.
pub const START_TIMEOUT: Duration = Duration::from_secs(30);

/// How long an Xwayland that closed its manager's connection has to exit before Yuna ends it.
/// It closes it when it exits, its teardown taking milliseconds; an Xwayland still there after
/// it lost its manager otherwise, to another client's `KillClient`.
pub const MANAGER_GRACE: Duration = Duration::from_secs(5);

/// How long a manager may go without taking any of the commands Yuna owes it before Yuna takes it
/// as stalled and, after one more look [`STALL_RECHECK`] later, ends its Xwayland, as when it
/// fails: its X11 programs then start a new one. A manager takes them at each wake-up and between
/// X11's events, within milliseconds, within a second on a machine loaded far past its cores;
/// one that waits on an Xwayland stopped or hung never does. Its time counts while Yuna reads the
/// managers' events, never while Yuna's own backlog keeps a manager waiting to post.
pub const MANAGER_STALL: Duration = Duration::from_secs(10);

/// How long after a manager's watchdog first finds it stalled Yuna looks once more before it
/// ends its Xwayland. When Yuna's whole process was stopped (a debugger, `SIGSTOP`, a machine
/// swapping hard), the watchdog fires as soon as Yuna runs again, while the manager's thread,
/// which runs again at the same moment, has not yet taken what it owes: it takes it within
/// milliseconds, within a second on a machine loaded far past its cores, as [`MANAGER_STALL`]
/// counts. A manager that is stalled takes nothing in either.
pub const STALL_RECHECK: Duration = Duration::from_secs(1);

/// How long Yuna handles its managers' events in one round of its loop, at most: a burst of
/// thousands, a program opening its windows, never keeps its loop from its clients for long.
/// Within it, the slice ends sooner, 1 ms before the earliest deadline armed when the round
/// began, a frame most often, on the real clock.
pub const MANAGER_SLICE: Duration = Duration::from_millis(8);

/// How long before the clock's next deadline a slice of the managers' events ends: the round
/// then reaches that deadline on time.
const SLICE_MARGIN: Duration = Duration::from_millis(1);

/// When this round's slice of the managers' events ends: [`MANAGER_SLICE`] from now, or
/// [`SLICE_MARGIN`] before the earliest deadline armed now, a frame most often, if that comes
/// first. A deadline the events arm meanwhile, an idle output's refresh at once after a window
/// opens, does not end it: a burst would otherwise go one event a frame. On the manual clock,
/// whose deadlines are not real time, the slice is [`MANAGER_SLICE`].
fn manager_slice_end(state: &State) -> Instant {
    let started = Instant::now();
    let longest = started + MANAGER_SLICE;
    if state.clock.mode() != crate::ClockMode::Real {
        return longest;
    }
    let Some(deadline) = state.clock.next_deadline() else {
        return longest;
    };
    let until = deadline
        .saturating_sub(state.clock.now())
        .saturating_sub(SLICE_MARGIN);
    longest.min(started + until)
}

/// Hands `notes` to `handle_note`, in order, until this round's slice of the managers' events
/// ends at `slice_end`, and returns those left, in order, for the next rounds: from the first
/// manager's note met once the slice is over. One manager's note is handled at least, so that a
/// backlog always moves; the other notes, a few per Xwayland, do not count against the slice.
fn handle_within_slice(
    notes: Vec<Note>,
    slice_end: Instant,
    mut handle_note: impl FnMut(Note),
) -> Vec<Note> {
    let mut handled_one = false;
    let mut notes = notes.into_iter();
    while let Some(note) = notes.next() {
        if matches!(note, Note::Manager { .. }) {
            if handled_one && Instant::now() >= slice_end {
                return std::iter::once(note).chain(notes).collect();
            }
            handled_one = true;
        }
        handle_note(note);
    }
    Vec::new()
}

/// How long a failed start is remembered: the next failure within it is one more in a row.
pub const FAILURE_MEMORY: Duration = Duration::from_secs(60);

/// The pause after the second failure in a row, doubled at each further one up to
/// [`LONGEST_PAUSE`].
pub const FIRST_PAUSE: Duration = Duration::from_secs(1);

/// The longest pause between starts that fail.
pub const LONGEST_PAUSE: Duration = Duration::from_secs(30);

/// XWayland's settings in the compositor's [`Config`](crate::Config).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XwaylandConfig {
    /// How long Xwayland stays once its last X11 client has gone, in whole seconds
    /// (`-terminate`); [`IDLE_SECONDS`] by default.
    pub idle_seconds: u32,
    /// The folders Xwayland is looked for in, as `PATH` lists them; Yuna's own `PATH` when none.
    pub search_path: Option<OsString>,
    /// The folder of the owner's seat's Xauthority file, made by Yuna, when the compositor does
    /// not listen: the owner's seat then gets a display without a Wayland socket. For tests.
    /// When it listens, the folder is beside its socket.
    pub owner_display_folder: Option<PathBuf>,
}

impl Default for XwaylandConfig {
    fn default() -> XwaylandConfig {
        XwaylandConfig {
            idle_seconds: IDLE_SECONDS,
            search_path: None,
            owner_display_folder: None,
        }
    }
}

/// A seat's X display, as [`Compositor::x11_display`](crate::Compositor::x11_display) gives
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct X11Display {
    /// Its number.
    pub number: u32,
    /// Its Xauthority file, the cookie X11 programs give: `XAUTHORITY`.
    pub xauthority: PathBuf,
    /// The process id of its Xwayland, from its start until it is reaped; none at rest.
    pub server: Option<i32>,
}

impl X11Display {
    /// Its name, as `DISPLAY` gives it: `:<number>`.
    pub fn name(&self) -> String {
        format!(":{}", self.number)
    }
}

/// The folder of the Xauthority file of the seat whose Wayland socket is at `socket`: beside it,
/// named after it, `<socket>.x11`.
pub(crate) fn folder_beside(socket: &Path) -> PathBuf {
    let mut folder = socket.as_os_str().to_owned();
    folder.push(".x11");
    PathBuf::from(folder)
}

/// What the event loop's sources noted during a round, for [`Xwayland::handle_notes`].
#[derive(Debug)]
pub(crate) enum Note {
    /// A seat's socket has a connection waiting.
    Connection(SeatId),
    /// An Xwayland wrote its display number on `-displayfd`, or closed it without one.
    Displayed { server: u64, number: Option<u32> },
    /// An Xwayland's manager posted this.
    Manager { server: u64, event: ManagerEvent },
    /// An Xwayland's manager's thread has ended.
    ManagerGone { server: u64 },
    /// An Xwayland has not started, or not exited, in time.
    Overdue { server: u64 },
    /// An Xwayland's manager's watchdog came due: it may have taken no command for
    /// [`MANAGER_STALL`].
    Stalled { server: u64 },
    /// An Xwayland's manager took commands its watchdog waited on.
    CommandsTaken { server: u64 },
    /// An Xwayland's manager was owed more than its bound, at the last round's end, and let go.
    OverBound { server: u64 },
    /// An Xwayland has ended, and was reaped.
    Exited { server: u64, end: End },
    /// A seat's pause after failed starts has ended.
    PauseEnded(SeatId),
}

/// XWayland in a compositor: Xwayland's program, each seat's display, and each Xwayland that
/// runs or ends.
#[derive(Debug)]
pub(crate) struct Xwayland {
    program: PathBuf,
    idle_seconds: u32,
    /// Whether Xwayland draws on the CPU alone, without GLX: when Yuna draws on llvmpipe
    /// (`server.rs`).
    software: bool,
    seats: HashMap<SeatId, SeatDisplay>,
    /// Every Xwayland from its start until it is reaped, by its id; ids are never reused.
    servers: HashMap<u64, XServer>,
    next_server: u64,
    /// Whether `/tmp`'s refusal of a lock or a file socket was said: once.
    tmp_logged: bool,
    /// Whether the managers' channels are read: not while their events wait in a backlog.
    reading_managers: bool,
    /// Since when they are read: a manager's time to take its commands counts from then.
    reading_since: Instant,
}

/// A seat's display and where it stands.
#[derive(Debug)]
struct SeatDisplay {
    display: Display,
    /// The sources that watch its sockets.
    watchers: Vec<RegistrationToken>,
    phase: Phase,
    /// The starts that failed in a row, and when the last one did.
    failures: u32,
    last_failure: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Its sockets are watched for a first connection.
    Watching,
    /// Its sockets wait, after failed starts, until this timer fires.
    Paused(RegistrationToken),
    /// This Xwayland serves it.
    Serving(u64),
}

/// An Xwayland, from its start until it is reaped.
#[derive(Debug)]
struct XServer {
    seat: SeatId,
    pid: Pid,
    /// Signals it; the event loop watches another descriptor of it, which reaps it.
    pidfd: OwnedFd,
    /// The client scale its Wayland connection got, S, fixed for its life (ADR-0068).
    scale: f64,
    started: Instant,
    /// Whether its manager owns `WM_S0`: X11 clients are let in.
    ready: bool,
    /// Its `-wm` connection, until `-displayfd` says it is ready and the manager takes it.
    wm: Option<UnixStream>,
    manager: Option<Commands>,
    /// Its manager's thread, from its start: joined, within its bound, only when Yuna stops.
    /// While Yuna serves it never waits on it (M2.17 brings a join that does not block): the
    /// thread ends once its commands are let go, and its handle goes when its Xwayland is reaped.
    manager_thread: Option<TaskThread>,
    /// Whether its manager said why it stopped: an end without it is a panic.
    manager_stopped: bool,
    /// Its `-displayfd` and manager's sources.
    sources: Vec<RegistrationToken>,
    /// Its manager's channel, among `sources`: paused while a backlog waits.
    manager_events: Option<RegistrationToken>,
    /// The timer that ends it if it does not start, or exit, in time.
    overdue: Option<RegistrationToken>,
    /// The timer that checks, while its manager owes commands from an earlier round, that it
    /// takes them within [`MANAGER_STALL`].
    watchdog: Option<RegistrationToken>,
    /// When the oldest command its manager owed was sent, once its watchdog found it stalled:
    /// it is ended if it still owes that one [`STALL_RECHECK`] later.
    stall_suspected: Option<Instant>,
}

impl XServer {
    /// Ends it: SIGKILL, its sources but its pidfd's removed, its manager let go. Its pidfd's
    /// source reaps it, and its exit is handled then.
    fn end(&mut self, handle: &LoopHandle<'static, State>) {
        kill(&self.pidfd);
        self.release(handle);
    }

    /// Removes its sources but its pidfd's, and lets its manager's thread go.
    fn release(&mut self, handle: &LoopHandle<'static, State>) {
        self.manager_events = None;
        let timers = self.overdue.take().into_iter().chain(self.watchdog.take());
        for token in self.sources.drain(..).chain(timers) {
            handle.remove(token);
        }
        self.manager = None;
        self.wm = None;
    }

    /// Arms its watchdog at `due`, replacing the one armed.
    fn arm_watchdog(&mut self, id: u64, due: Instant, handle: &LoopHandle<'static, State>) {
        if let Some(token) = self.watchdog.take() {
            handle.remove(token);
        }
        let armed = insert_source(
            handle,
            Wake::of_seat(Source::XwaylandTimeout, self.seat),
            Timer::from_deadline(due),
            move |_, _, state| {
                state.xwayland_notes.push(Note::Stalled { server: id });
                TimeoutAction::Drop
            },
        );
        match armed {
            Ok(token) => self.watchdog = Some(token),
            Err(error) => {
                tracing::warn!(error = %error.error, "a manager's watchdog cannot be armed");
            }
        }
    }

    /// Disarms its watchdog, and forgets a stall it suspected: its manager owes nothing it
    /// waited on.
    fn disarm_watchdog(&mut self, handle: &LoopHandle<'static, State>) {
        self.stall_suspected = None;
        if let Some(token) = self.watchdog.take() {
            handle.remove(token);
        }
    }

    /// Arms the timer that ends it after `delay`, replacing the one armed.
    fn arm_overdue(&mut self, id: u64, delay: Duration, handle: &LoopHandle<'static, State>) {
        if let Some(token) = self.overdue.take() {
            handle.remove(token);
        }
        let armed = insert_source(
            handle,
            Wake::of_seat(Source::XwaylandTimeout, self.seat),
            Timer::from_duration(delay),
            move |_, _, state| {
                state.xwayland_notes.push(Note::Overdue { server: id });
                TimeoutAction::Drop
            },
        );
        match armed {
            Ok(token) => self.overdue = Some(token),
            Err(error) => tracing::warn!(error = %error.error, "Xwayland's timer cannot be armed"),
        }
    }
}

impl Xwayland {
    /// XWayland as `config` asks, for a compositor drawing on `device`, Xwayland found on its
    /// search path; none when it is not there, which is said: X11 programs then get no display.
    pub(crate) fn new(config: &XwaylandConfig, device: &Device) -> Option<Xwayland> {
        let search_path = config
            .search_path
            .clone()
            .or_else(|| std::env::var_os("PATH"))
            .unwrap_or_default();
        let Some(program) = find_program("Xwayland", &search_path) else {
            tracing::warn!("Xwayland is not on PATH: X11 programs get no display");
            return None;
        };
        Some(Xwayland {
            program,
            idle_seconds: config.idle_seconds,
            software: *device == Device::Software,
            seats: HashMap::new(),
            servers: HashMap::new(),
            next_server: 1,
            tmp_logged: false,
            reading_managers: true,
            reading_since: Instant::now(),
        })
    }

    /// Gives `seat` an X display, its Xauthority file in `folder`, and watches its sockets. A
    /// display that cannot be made is logged, and the seat goes without: X11 programs never stop
    /// a seat
    /// ([ADR-0080](../../../../docs/adr/0080-what-survives-a-failure-and-yunas-own-panics.md)).
    pub(crate) fn add_seat(
        &mut self,
        seat: SeatId,
        folder: &Path,
        handle: &LoopHandle<'static, State>,
    ) {
        let (display, shortfall) = match Display::reserve(folder) {
            Ok(reserved) => reserved,
            Err(error) => {
                tracing::warn!(%error, seat = seat.0, "no X display for a seat");
                return;
            }
        };
        if let Some(error) = shortfall.tmp
            && !std::mem::replace(&mut self.tmp_logged, true)
        {
            tracing::warn!(
                %error,
                "/tmp holds no X11 lock or file socket: X11 programs reach Yuna's displays \
                 through their abstract sockets alone"
            );
        }
        let mut watchers = Vec::new();
        for socket in display.sockets() {
            match watch(socket, seat, handle) {
                Ok(token) => watchers.push(token),
                Err(error) => {
                    tracing::warn!(%error, seat = seat.0, "no X display for a seat");
                    for token in watchers {
                        handle.remove(token);
                    }
                    return;
                }
            }
        }
        let number = display.number;
        tracing::info!(seat = seat.0, display = number, "X display reserved");
        self.seats.insert(
            seat,
            SeatDisplay {
                display,
                watchers,
                phase: Phase::Watching,
                failures: 0,
                last_failure: None,
            },
        );
    }

    /// Takes `seat`'s display away: ends its Xwayland, stops watching its sockets, and removes
    /// its files.
    pub(crate) fn remove_seat(&mut self, seat: SeatId, handle: &LoopHandle<'static, State>) {
        let Some(removed) = self.seats.remove(&seat) else {
            return;
        };
        for &token in &removed.watchers {
            handle.remove(token);
        }
        match removed.phase {
            Phase::Watching => {}
            Phase::Paused(timer) => handle.remove(timer),
            Phase::Serving(id) => {
                if let Some(server) = self.servers.get_mut(&id) {
                    server.end(handle);
                }
            }
        }
        tracing::info!(
            seat = seat.0,
            display = removed.display.number,
            "X display removed"
        );
    }

    /// `seat`'s display, while it has one.
    pub(crate) fn display(&self, seat: SeatId) -> Option<X11Display> {
        let seat_display = self.seats.get(&seat)?;
        let server = match seat_display.phase {
            Phase::Serving(id) => self
                .servers
                .get(&id)
                .map(|server| server.pid.as_raw_nonzero().get()),
            Phase::Watching | Phase::Paused(_) => None,
        };
        Some(X11Display {
            number: seat_display.display.number,
            xauthority: seat_display.display.xauthority.path.clone(),
            server,
        })
    }

    /// Acts on what the event loop's sources noted, in order: starts, readiness, the managers'
    /// events, ends. The managers' events take a slice of the round ([`manager_slice_end`]): the
    /// notes past it wait, in order, for the next rounds, which come at once
    /// ([`Xwayland::has_backlog`]), so that the deadlines due between, the frames first, run on
    /// time. Meanwhile the managers' channels are not read: once one is full, its manager waits,
    /// and X11's own buffers hold what comes.
    pub(crate) fn handle_notes(&mut self, state: &mut State, handle: &LoopHandle<'static, State>) {
        let slice_end = manager_slice_end(state);
        let notes = std::mem::take(&mut state.xwayland_notes);
        let mut backlog = handle_within_slice(notes, slice_end, |note| match note {
            Note::Connection(seat) => self.start(seat, state, handle),
            Note::Displayed { server, number } => self.displayed(server, number, state, handle),
            Note::Manager { server, event } => self.manager_event(server, event, state, handle),
            Note::ManagerGone { server } => self.manager_gone(server, handle),
            Note::Overdue { server } => self.overdue(server, handle),
            Note::Stalled { server } => self.stalled(server, handle),
            Note::CommandsTaken { server } => self.commands_taken(server, handle),
            Note::OverBound { server } => self.over_bound(server, handle),
            Note::Exited { server, end } => self.exited(server, end, state, handle),
            Note::PauseEnded(seat) => self.watch(seat, handle),
        });
        // Those its sources noted meanwhile come after.
        backlog.append(&mut state.xwayland_notes);
        state.xwayland_notes = backlog;
        self.read_managers(state.xwayland_notes.is_empty(), handle);
        self.watch_managers(handle);
    }

    /// Arms the watchdog of each manager that owes commands sent at an earlier round's end, and
    /// disarms the others': done before this round's commands are sent, so that a manager that
    /// takes them at once, as one served does, most often has none armed; one armed is disarmed
    /// when the manager says it took them ([`Note::CommandsTaken`]), so that none stays armed at
    /// rest. None is armed while the managers' events wait in Yuna's backlog: a manager may be
    /// waiting to post then.
    fn watch_managers(&mut self, handle: &LoopHandle<'static, State>) {
        for (&id, xserver) in &mut self.servers {
            let owed_since = xserver
                .manager
                .as_ref()
                .filter(|_| self.reading_managers)
                .and_then(Commands::watch);
            match owed_since {
                Some(since) => {
                    if xserver.watchdog.is_none() {
                        let due = since.max(self.reading_since) + MANAGER_STALL;
                        xserver.arm_watchdog(id, due, handle);
                    }
                }
                None => xserver.disarm_watchdog(handle),
            }
        }
    }

    /// Manager `id`'s watchdog came due: if it has taken none of Yuna's commands for
    /// [`MANAGER_STALL`] while Yuna read its events, it is stalled; it is looked at once more
    /// [`STALL_RECHECK`] later, and if it still owes the same oldest command, its Xwayland ends
    /// as when it fails. If it took some since, its watchdog counts from the oldest it owes now.
    fn stalled(&mut self, id: u64, handle: &LoopHandle<'static, State>) {
        let Some(xserver) = self.servers.get_mut(&id) else {
            return;
        };
        xserver.watchdog = None;
        // While Yuna's backlog waits, the next round's check arms it again from its end.
        if !self.reading_managers {
            return;
        }
        let Some(since) = xserver.manager.as_ref().and_then(Commands::watch) else {
            return;
        };
        let now = Instant::now();
        let due = since.max(self.reading_since) + MANAGER_STALL;
        if now < due {
            xserver.arm_watchdog(id, due, handle);
            return;
        }
        if xserver.stall_suspected != Some(since) {
            xserver.stall_suspected = Some(since);
            xserver.arm_watchdog(id, now + STALL_RECHECK, handle);
            return;
        }
        tracing::warn!(
            seat = xserver.seat.0,
            owed_for = ?since.elapsed(),
            "Xwayland's manager takes none of Yuna's commands: it is stalled, and Xwayland ends"
        );
        xserver.end(handle);
    }

    /// Manager `id` took the commands its watchdog waited on: the watchdog is disarmed, and the
    /// round's check arms it again if the manager owes newer ones.
    fn commands_taken(&mut self, id: u64, handle: &LoopHandle<'static, State>) {
        if let Some(xserver) = self.servers.get_mut(&id) {
            xserver.disarm_watchdog(handle);
        }
    }

    /// Manager `id` was owed more than its bound at the last round's end, which let it go with
    /// what it was owed ([`Xwayland::send_commands`]): it is stalled, and its Xwayland ends as
    /// when its manager fails.
    fn over_bound(&mut self, id: u64, handle: &LoopHandle<'static, State>) {
        if let Some(xserver) = self.servers.get_mut(&id) {
            xserver.end(handle);
        }
    }

    /// Whether notes wait from an earlier round: the loop must not sleep.
    pub(crate) fn has_backlog(state: &State) -> bool {
        !state.xwayland_notes.is_empty()
    }

    /// The process Yuna runs in reaped its child `pid`, which ended with `status`: if it was
    /// an Xwayland, its end is noted, before the end its pidfd, finding it reaped, will note
    /// unknown, and that second note finds it gone already.
    pub(crate) fn child_reaped(&self, pid: Pid, status: WaitStatus, state: &mut State) {
        let Some(end) = End::of(status) else {
            return;
        };
        if let Some((&id, _)) = self.servers.iter().find(|(_, xserver)| xserver.pid == pid) {
            state.xwayland_notes.push(Note::Exited { server: id, end });
        }
    }

    /// Reads the managers' channels, or stops reading them while a backlog waits.
    fn read_managers(&mut self, read: bool, handle: &LoopHandle<'static, State>) {
        if self.reading_managers == read {
            return;
        }
        self.reading_managers = read;
        if read {
            self.reading_since = Instant::now();
        }
        for xserver in self.servers.values() {
            let Some(token) = xserver.manager_events else {
                continue;
            };
            let changed = if read {
                handle.enable(&token)
            } else {
                handle.disable(&token)
            };
            if let Err(error) = changed {
                tracing::warn!(%error, "a manager's channel cannot be paused or resumed");
            }
        }
    }

    /// Starts Xwayland for `seat`, whose socket has a connection waiting, if it is watched. On the
    /// state thread, as every process Yuna starts
    /// ([ADR-0174](../../../../docs/adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md)):
    /// Xwayland's parent-death signal follows the thread that starts it, which lives as long as
    /// Yuna.
    fn start(&mut self, seat: SeatId, state: &mut State, handle: &LoopHandle<'static, State>) {
        let Some(seat_display) = self.seats.get_mut(&seat) else {
            return;
        };
        if seat_display.phase != Phase::Watching {
            return;
        }
        // Xwayland accepts on them from now on; Yuna would only wake for nothing.
        for token in &seat_display.watchers {
            if let Err(error) = handle.disable(token) {
                tracing::warn!(%error, "an X11 socket cannot stop being watched");
            }
        }
        let scale = largest_scale(state, seat);
        let spawned = match server::spawn(
            &self.program,
            &seat_display.display,
            self.idle_seconds,
            self.software,
        ) {
            Ok(spawned) => spawned,
            Err(error) => {
                tracing::warn!(%error, seat = seat.0, "Xwayland cannot start");
                self.after_server(seat, true, handle);
                return;
            }
        };
        let id = self.next_server;
        self.next_server += 1;
        if let Err(error) = reap_on_exit(&spawned.pidfd, id, seat, handle) {
            tracing::warn!(%error, seat = seat.0, "Xwayland cannot be watched: it ends");
            kill_and_reap(&spawned.pidfd);
            self.after_server(seat, true, handle);
            return;
        }
        seat_display.phase = Phase::Serving(id);
        let number = seat_display.display.number;
        let mut xserver = XServer {
            seat,
            pid: spawned.pid,
            pidfd: spawned.pidfd,
            scale,
            started: Instant::now(),
            ready: false,
            wm: Some(spawned.wm),
            manager: None,
            manager_thread: None,
            manager_stopped: false,
            sources: Vec::new(),
            manager_events: None,
            overdue: None,
            watchdog: None,
            stall_suspected: None,
        };
        tracing::info!(
            seat = seat.0,
            display = number,
            pid = spawned.pid.as_raw_nonzero().get(),
            scale,
            "Xwayland started"
        );
        xserver.arm_overdue(id, START_TIMEOUT, handle);
        state.x11_server_started(id, seat, scale);
        let connected = state
            .insert_xwayland_client(
                seat,
                spawned.wayland,
                scale,
                id,
                spawned.pid.as_raw_nonzero().get(),
            )
            .map_err(|error| error.to_string())
            .and_then(|()| watch_displayfd(spawned.displayfd, id, seat, handle));
        if let Err(reason) = connected {
            tracing::warn!(%reason, seat = seat.0, "Xwayland cannot start: it ends");
            xserver.end(handle);
        }
        self.servers.insert(id, xserver);
    }

    /// Xwayland `id` wrote its display number, or closed `-displayfd` without one: its manager
    /// starts, on Yuna's clock, or it ends.
    fn displayed(
        &mut self,
        id: u64,
        number: Option<u32>,
        state: &State,
        handle: &LoopHandle<'static, State>,
    ) {
        let Some(xserver) = self.servers.get_mut(&id) else {
            return;
        };
        let Some(number) = number else {
            tracing::warn!(
                seat = xserver.seat.0,
                "Xwayland closed -displayfd without a display number: it ends"
            );
            xserver.end(handle);
            return;
        };
        let Some(wm) = xserver.wm.take() else {
            return;
        };
        tracing::debug!(
            seat = xserver.seat.0,
            display = number,
            "Xwayland is ready for its manager"
        );
        let (events, channel) = channel::sync_channel(manager::EVENT_QUEUE);
        let reading = self.reading_managers;
        let seat = xserver.seat;
        let started = listen_to_manager(channel, id, seat, handle).and_then(|token| {
            xserver.sources.push(token);
            xserver.manager_events = Some(token);
            if !reading && let Err(error) = handle.disable(&token) {
                tracing::warn!(%error, "a manager's channel cannot be paused");
            }
            let (taken, taken_source) = listen_for_taken(id, seat, handle)?;
            xserver.sources.push(taken_source);
            manager::start(seat, wm, xserver.scale, &state.clock, events, taken)
                .map_err(|error| format!("its manager's thread cannot start: {error}"))
        });
        match started {
            Ok((commands, thread)) => {
                xserver.manager = Some(commands);
                xserver.manager_thread = Some(thread);
            }
            Err(reason) => {
                tracing::warn!(%reason, seat = xserver.seat.0, "Xwayland cannot start: it ends");
                xserver.end(handle);
            }
        }
    }

    /// What manager `id` posted: its start and its end are this module's; what its windows do
    /// goes to the state (`windows.rs`).
    fn manager_event(
        &mut self,
        id: u64,
        event: ManagerEvent,
        state: &mut State,
        handle: &LoopHandle<'static, State>,
    ) {
        let Some(xserver) = self.servers.get_mut(&id) else {
            return;
        };
        match event {
            ManagerEvent::Ready => {
                xserver.ready = true;
                if let Some(token) = xserver.overdue.take() {
                    handle.remove(token);
                }
                tracing::info!(
                    seat = xserver.seat.0,
                    took_ms = xserver.started.elapsed().as_millis(),
                    "Xwayland ready"
                );
                state.x11_selections_ready(id);
            }
            ManagerEvent::NextLimit(at) => {
                let deadline = Deadline::X11Manager(xserver.seat);
                state.clock.disarm(deadline);
                if let Some(at) = at.filter(|_| xserver.manager.is_some()) {
                    state.clock.arm(deadline, at);
                }
            }
            ManagerEvent::Stopped(stop) => {
                xserver.manager_stopped = true;
                match stop {
                    Stop::Closed => xserver.arm_overdue(id, MANAGER_GRACE, handle),
                    Stop::Released => {}
                    Stop::Failed(reason) => {
                        tracing::warn!(
                            %reason,
                            seat = xserver.seat.0,
                            "Xwayland's manager failed: Xwayland ends"
                        );
                        xserver.end(handle);
                    }
                }
            }
            event => state.x11_event(id, event),
        }
    }

    /// Passes the commands the state left for the managers to each, in order, then wakes each
    /// manager that got some: at the round's end, so that the state never holds a manager, whose
    /// life is its Xwayland's. A command for an Xwayland whose manager is gone is dropped. A
    /// manager owed more than its bound is taken as stalled: it is let go at once, with what it
    /// was owed, and its Xwayland ends as when its manager fails once the notes are handled
    /// again, the next round, which comes at once ([`Note::OverBound`]): ending it takes the
    /// loop's handle, which a round's end has not.
    ///
    /// On the manual clock, each manager that runs is sent Yuna's time first, when it is later
    /// than the last sent, and woken for it too: the round's commands go after it, so that the
    /// manager carries them out at that time; and an advance ends with this call, so that the
    /// manager is sent the time it reaches, past every limit of the manager's it passed
    /// (`manager/`). The time limit of a manager let go or stopped is disarmed.
    pub(crate) fn send_commands(&mut self, state: &mut State) {
        state.x11_selection_commands();
        state.x11_drag_commands();
        let manual = state.clock.mode() == ClockMode::Manual;
        let mut woken = if manual {
            self.send_time(state.clock.now())
        } else {
            Vec::new()
        };
        for (id, command) in state.x11.take_outbox() {
            let Some(xserver) = self.servers.get_mut(&id) else {
                continue;
            };
            let Some(manager) = &xserver.manager else {
                continue;
            };
            match manager.send(command) {
                Ok(()) if !woken.contains(&id) => woken.push(id),
                Ok(()) => {}
                Err(OverBound { bound }) => {
                    tracing::warn!(
                        seat = xserver.seat.0,
                        bound,
                        "Xwayland's manager is owed more commands than its bound: it is \
                         stalled, and Xwayland ends"
                    );
                    xserver.manager = None;
                    state.xwayland_notes.push(Note::OverBound { server: id });
                }
            }
        }
        if manual {
            self.disarm_limits_of_stopped(state);
        }
        for id in woken {
            if let Some(manager) = self
                .servers
                .get(&id)
                .and_then(|xserver| xserver.manager.as_ref())
            {
                manager.wake();
            }
        }
    }

    /// On the manual clock, sends Yuna's time `now` to each manager that runs whose last time
    /// sent is older; returns those sent it, to be woken.
    fn send_time(&mut self, now: Duration) -> Vec<u64> {
        let mut sent = Vec::new();
        for (&id, xserver) in &mut self.servers {
            let running = !xserver.manager_stopped;
            if let Some(manager) = xserver.manager.as_mut().filter(|_| running)
                && manager.send_time(now)
            {
                sent.push(id);
            }
        }
        sent
    }

    /// Disarms the time limit of each seat whose manager no longer runs: let go, its Xwayland
    /// ended or stalled, or its thread stopped.
    fn disarm_limits_of_stopped(&self, state: &mut State) {
        for xserver in self.servers.values() {
            if xserver.manager.is_none() || xserver.manager_stopped {
                state.clock.disarm(Deadline::X11Manager(xserver.seat));
            }
        }
    }

    /// Manager `id`'s thread has ended: without saying why, it panicked, and its Xwayland ends.
    fn manager_gone(&mut self, id: u64, handle: &LoopHandle<'static, State>) {
        let Some(xserver) = self.servers.get_mut(&id) else {
            return;
        };
        xserver.manager = None;
        if !xserver.manager_stopped {
            tracing::error!(
                seat = xserver.seat.0,
                "Xwayland's manager panicked: Xwayland ends"
            );
            xserver.end(handle);
        }
    }

    fn overdue(&mut self, id: u64, handle: &LoopHandle<'static, State>) {
        let Some(xserver) = self.servers.get_mut(&id) else {
            return;
        };
        xserver.overdue = None;
        if xserver.ready {
            tracing::warn!(
                seat = xserver.seat.0,
                "Xwayland outlived its manager: it ends"
            );
        } else {
            tracing::warn!(
                seat = xserver.seat.0,
                timeout = ?START_TIMEOUT,
                "Xwayland did not start in time: it ends"
            );
        }
        xserver.end(handle);
    }

    /// Xwayland `id` has ended and been reaped: its seat's display is watched again, or pauses
    /// after starts that failed in a row.
    fn exited(
        &mut self,
        id: u64,
        end: End,
        state: &mut State,
        handle: &LoopHandle<'static, State>,
    ) {
        let Some(mut xserver) = self.servers.remove(&id) else {
            return;
        };
        xserver.release(handle);
        state.clock.disarm(Deadline::X11Manager(xserver.seat));
        state.x11_server_gone(id);
        // `-terminate` exits with 0. An end unknown comes from a pidfd that found its process
        // reaped by another, which gave its status first (`child_reaped`): it is known only to be
        // after its start.
        let failed = !xserver.ready || !matches!(end, End::Exited(0) | End::Unknown);
        let seat = xserver.seat;
        if failed {
            tracing::warn!(seat = seat.0, ?end, ready = xserver.ready, "Xwayland ended");
        } else {
            tracing::info!(seat = seat.0, ?end, "Xwayland stopped");
        }
        let serving = self
            .seats
            .get(&seat)
            .is_some_and(|seat_display| seat_display.phase == Phase::Serving(id));
        if serving {
            self.after_server(seat, failed, handle);
        }
    }

    /// Once `seat`'s Xwayland has ended, or failed to start: counts a failure in a row, then
    /// watches the display again, at once or after a pause.
    fn after_server(&mut self, seat: SeatId, failed: bool, handle: &LoopHandle<'static, State>) {
        let Some(seat_display) = self.seats.get_mut(&seat) else {
            return;
        };
        let now = Instant::now();
        if failed {
            let in_a_row = seat_display
                .last_failure
                .is_some_and(|at| now.duration_since(at) < FAILURE_MEMORY);
            seat_display.failures = if in_a_row {
                seat_display.failures + 1
            } else {
                1
            };
            seat_display.last_failure = Some(now);
        } else {
            seat_display.failures = 0;
        }
        let Some(pause) = pause_after(seat_display.failures) else {
            self.watch(seat, handle);
            return;
        };
        if pause >= LONGEST_PAUSE {
            // Xwayland fails before it can serve anyone: the connections waiting since would
            // start it again at each pause's end, for ever. Their programs gave up long ago.
            seat_display.display.refuse_waiting();
        }
        tracing::warn!(
            seat = seat.0,
            failures = seat_display.failures,
            ?pause,
            "Xwayland failed in a row: its X11 programs wait"
        );
        let armed = insert_source(
            handle,
            Wake::of_seat(Source::XwaylandPause, seat),
            Timer::from_duration(pause),
            move |_, _, state| {
                state.xwayland_notes.push(Note::PauseEnded(seat));
                TimeoutAction::Drop
            },
        );
        match armed {
            Ok(timer) => seat_display.phase = Phase::Paused(timer),
            // Without a timer, at once rather than never.
            Err(_) => self.watch(seat, handle),
        }
    }

    /// Watches `seat`'s sockets again for a connection.
    fn watch(&mut self, seat: SeatId, handle: &LoopHandle<'static, State>) {
        let Some(seat_display) = self.seats.get_mut(&seat) else {
            return;
        };
        seat_display.phase = Phase::Watching;
        for token in &seat_display.watchers {
            if let Err(error) = handle.enable(token) {
                tracing::warn!(%error, seat = seat.0, "an X11 socket cannot be watched again");
            }
        }
    }
}

impl Drop for Xwayland {
    /// The stop order at exit (`tasks.rs`): lets every manager go, ends every Xwayland and
    /// reaps each, waiting at most `REAP_BOUND` for each, with no loop left to watch them; then
    /// joins the managers' threads within their bound. The displays' files go after.
    fn drop(&mut self) {
        for xserver in self.servers.values_mut() {
            xserver.manager = None;
            kill_and_reap(&xserver.pidfd);
        }
        // One deadline for them all, from when the first is waited on.
        let mut managers_by = None;
        for xserver in self.servers.values_mut() {
            if let Some(thread) = xserver.manager_thread.take() {
                let task = Task::X11Manager(xserver.seat);
                thread.join_by(
                    *managers_by.get_or_insert_with(|| Instant::now() + task.join_bound()),
                );
            }
        }
    }
}

/// How long `seat`'s display pauses after `failures` starts failed in a row: none after one, so
/// that a crash costs a program nothing; then [`FIRST_PAUSE`], doubled at each further failure,
/// up to [`LONGEST_PAUSE`]. A start costs Xwayland a fraction of a second of a core: a crash
/// loop takes at most about a quarter of one, and once its cause is gone, X11 programs wait at
/// most [`LONGEST_PAUSE`].
pub(crate) fn pause_after(failures: u32) -> Option<Duration> {
    let doublings = failures.checked_sub(2)?;
    let pause = FIRST_PAUSE.saturating_mul(1 << doublings.min(16));
    Some(pause.min(LONGEST_PAUSE))
}

/// The largest scale among `seat`'s outputs; 1 for a seat without one.
fn largest_scale(state: &State, seat: SeatId) -> f64 {
    state
        .outputs
        .iter()
        .filter(|output| output.seat == seat)
        .map(|output| output.mode.scale().get())
        .reduce(f64::max)
        .unwrap_or(1.0)
}

/// Watches a display's listening socket for a connection, for `seat`.
fn watch(
    socket: &OwnedFd,
    seat: SeatId,
    handle: &LoopHandle<'static, State>,
) -> Result<RegistrationToken, String> {
    let socket = socket.try_clone().map_err(|error| error.to_string())?;
    insert_source(
        handle,
        Wake::of_seat(Source::X11Connection, seat),
        Generic::new(socket, Interest::READ, Mode::Level),
        move |_, _, state| {
            state.xwayland_notes.push(Note::Connection(seat));
            Ok(PostAction::Continue)
        },
    )
    .map_err(|error| error.error.to_string())
}

/// Watches Xwayland `id`'s process, `seat`'s, through a copy of `pidfd`, until it ends, then
/// reaps it.
fn reap_on_exit(
    pidfd: &OwnedFd,
    id: u64,
    seat: SeatId,
    handle: &LoopHandle<'static, State>,
) -> Result<RegistrationToken, String> {
    let pidfd = pidfd.try_clone().map_err(|error| error.to_string())?;
    insert_source(
        handle,
        Wake::of_seat(Source::XwaylandExited, seat),
        Generic::new(pidfd, Interest::READ, Mode::Level),
        move |_, pidfd, state| {
            let Some(end) = reap(pidfd.as_fd()) else {
                return Ok(PostAction::Continue);
            };
            state.xwayland_notes.push(Note::Exited { server: id, end });
            Ok(PostAction::Remove)
        },
    )
    .map_err(|error| error.error.to_string())
}

/// Reads Xwayland `id`'s `-displayfd`, `seat`'s, until a whole line, its display number, or
/// its end.
fn watch_displayfd(
    displayfd: OwnedFd,
    id: u64,
    seat: SeatId,
    handle: &LoopHandle<'static, State>,
) -> Result<(), String> {
    let mut line = Vec::new();
    insert_source(
        handle,
        Wake::of_seat(Source::XwaylandDisplay, seat),
        Generic::new(displayfd, Interest::READ, Mode::Level),
        move |_, displayfd, state| {
            let mut bytes = [0; 16];
            let number = loop {
                match rustix::io::read(displayfd.as_fd(), &mut bytes) {
                    Ok(0) => break None,
                    Ok(read) => {
                        line.extend_from_slice(&bytes[..read]);
                        if let Some(end) = line.iter().position(|&byte| byte == b'\n') {
                            break std::str::from_utf8(&line[..end])
                                .ok()
                                .and_then(|text| text.trim().parse().ok());
                        }
                        // A number is a few digits: a longer line is no number.
                        if line.len() > 32 {
                            break None;
                        }
                    }
                    Err(Errno::AGAIN) => return Ok(PostAction::Continue),
                    Err(Errno::INTR) => {}
                    Err(_) => break None,
                }
            };
            state
                .xwayland_notes
                .push(Note::Displayed { server: id, number });
            Ok(PostAction::Remove)
        },
    )
    .map(|_| ())
    .map_err(|error| error.error.to_string())
}

/// The ping manager `id`'s thread, `seat`'s, gives when it takes commands its watchdog waited
/// on, and the token of its source in Yuna's loop, which notes it. Apart from the events'
/// channel, which Yuna stops reading while a backlog waits: a watchdog is then disarmed anyway.
fn listen_for_taken(
    id: u64,
    seat: SeatId,
    handle: &LoopHandle<'static, State>,
) -> Result<(Ping, RegistrationToken), String> {
    let (taken, source) = ping::make_ping().map_err(|error| error.to_string())?;
    let token = insert_source(
        handle,
        Wake::of_seat(Source::X11Manager, seat),
        source,
        move |(), (), state| {
            state
                .xwayland_notes
                .push(Note::CommandsTaken { server: id });
        },
    )
    .map_err(|error| error.error.to_string())?;
    Ok((taken, token))
}

/// Passes manager `id`'s events, `seat`'s, to Yuna's loop.
fn listen_to_manager(
    channel: Channel<ManagerEvent>,
    id: u64,
    seat: SeatId,
    handle: &LoopHandle<'static, State>,
) -> Result<RegistrationToken, String> {
    insert_source(
        handle,
        Wake::of_seat(Source::X11Manager, seat),
        channel,
        move |event, _, state| {
            state.xwayland_notes.push(match event {
                channel::Event::Msg(event) => Note::Manager { server: id, event },
                channel::Event::Closed => Note::ManagerGone { server: id },
            });
        },
    )
    .map_err(|error| error.error.to_string())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn one_failure_does_not_pause_and_more_pause_twice_as_long_up_to_a_bound() {
        let seconds = |failures| pause_after(failures).map(|pause| pause.as_secs());
        assert_eq!(seconds(0), None);
        assert_eq!(seconds(1), None);
        assert_eq!(seconds(2), Some(1));
        assert_eq!(seconds(3), Some(2));
        assert_eq!(seconds(6), Some(16));
        assert_eq!(seconds(7), Some(30));
        assert_eq!(seconds(u32::MAX), Some(30));
    }

    /// What a note is, for the slice's tests: a manager's event, by its server, or another note.
    fn named(note: &Note) -> String {
        match note {
            Note::Manager { server, .. } => format!("manager {server}"),
            other => format!("{other:?}"),
        }
    }

    fn manager_note(server: u64) -> Note {
        Note::Manager {
            server,
            event: ManagerEvent::Ready,
        }
    }

    #[test]
    fn a_slice_over_handles_one_managers_note_and_leaves_the_rest_in_order() {
        let notes = vec![
            Note::PauseEnded(SeatId(1)),
            manager_note(1),
            Note::Overdue { server: 7 },
            manager_note(2),
            Note::Stalled { server: 7 },
            manager_note(3),
        ];
        let mut handled = Vec::new();
        let left = handle_within_slice(notes, Instant::now(), |note| handled.push(named(&note)));
        assert_eq!(
            handled,
            [
                "PauseEnded(SeatId(1))",
                "manager 1",
                "Overdue { server: 7 }"
            ]
        );
        let left: Vec<String> = left.iter().map(named).collect();
        assert_eq!(left, ["manager 2", "Stalled { server: 7 }", "manager 3"]);
    }

    #[test]
    fn the_managers_notes_past_the_slices_end_wait() {
        // Each note takes a millisecond or more: a slice of 20 ms handles a few dozen at most,
        // however slow the machine, and one at least.
        let slice_end = Instant::now() + Duration::from_millis(20);
        let notes = (0..1_000).map(manager_note).collect();
        let mut handled = 0;
        let left = handle_within_slice(notes, slice_end, |_| {
            handled += 1;
            std::thread::sleep(Duration::from_millis(1));
        });
        assert!((1..=21).contains(&handled), "{handled} handled");
        assert_eq!(handled + left.len(), 1_000);
        assert_eq!(left.first().map(named), Some(format!("manager {handled}")));
    }

    #[test]
    fn a_slice_not_over_handles_every_note() {
        let slice_end = Instant::now() + Duration::from_secs(3600);
        let notes = (0..1_000).map(manager_note).collect();
        let mut handled = 0;
        let left = handle_within_slice(notes, slice_end, |_| handled += 1);
        assert_eq!(handled, 1_000);
        assert!(left.is_empty());
    }

    #[test]
    fn the_folder_of_a_seats_cookie_is_beside_its_socket() {
        assert_eq!(
            folder_beside(Path::new("/run/user/1000/yuna-mcp-7/seat-2")),
            Path::new("/run/user/1000/yuna-mcp-7/seat-2.x11")
        );
    }

    #[test]
    fn a_program_is_found_only_in_absolute_folders_and_executable() {
        let folder = std::env::temp_dir().join(format!("yuna-find-test-{}", std::process::id()));
        let (plain, executable) = (folder.join("plain"), folder.join("executable"));
        fs::create_dir_all(&plain).expect("a folder");
        fs::create_dir_all(&executable).expect("a folder");
        fs::write(plain.join("Xwayland"), "").expect("a file");
        fs::write(executable.join("Xwayland"), "").expect("a file");
        fs::set_permissions(
            executable.join("Xwayland"),
            fs::Permissions::from_mode(0o755),
        )
        .expect("its mode");
        let path = |folders: &[&Path]| std::env::join_paths(folders).expect("a PATH");
        assert_eq!(
            find_program("Xwayland", &path(&[&plain, &executable])),
            Some(executable.join("Xwayland"))
        );
        assert_eq!(find_program("Xwayland", &path(&[&plain])), None);
        assert_eq!(
            find_program("Xwayland", &path(&[Path::new("relative")])),
            None
        );
        assert_eq!(find_program("Xwayland", &OsString::new()), None);
        fs::remove_dir_all(&folder).expect("the folder goes");
    }
}
