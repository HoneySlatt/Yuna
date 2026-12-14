//! Accessibility in `yuna mcp`: each agent's seat has two buses of its own, on which Yuna is the
//! AT-SPI registry and the one reader, so that an agent reads the accessibility tree of the
//! programs it started with `accessibility: true`, through MCP alone
//! ([ADR-0190](../../../../../docs/adr/0190-accessibility-a-session-bus-beside-each-seats-chromium-woken-nothing-awake-at-rest.md)).
//!
//! - `bus.rs`: the seat's two `dbus-daemon`s, the accessibility bus and the session bus, started
//!   by the seat's first `spawn start` with accessibility, never before; their stages up to Yuna
//!   owning its name on each; their bounds.
//! - `registry.rs`: Yuna's answers, on the accessibility bus, to what toolkits ask of the
//!   registry, every call listed.
//! - `session.rs`: Yuna's answers, on the session bus, as `org.a11y.Bus`: accessibility is on,
//!   and where the accessibility bus is. AccessKit turns on only once it is told so.
//! - `reader.rs`: a walk of the applications' trees for one call.
//! - `flights.rs`: the walks' calls waiting on the accessibility bus, and what an application that
//!   does not answer owes.
//! - `names.rs`: AT-SPI's names of roles and states.
//!
//! Everything runs on Yuna's loop, through Yuna's own D-Bus connection to each bus
//! (`crate::dbus`): the sources of each bus (its daemon's pidfd, its address's pipe, its
//! connection's socket) and the calls' timers only note what came; after each round,
//! [`Accessibility::service`] reads the buses, answers the toolkits, sends the walks' calls and
//! answers the calls that are done.
//!
//! **The buses' lives.** A seat's two buses start together, each when absent, with the seat's
//! first program started with accessibility; the program waits until Yuna owns both names, then
//! gets both addresses. Each is watched on its own: an accessibility bus that ends is forgotten,
//! its calls failed, and started again on demand while the session bus stays, whose
//! `GetAddress` names the same address; a session bus that ends takes its GLib programs with it
//! and is started again on demand. Both end with their seat, among its processes, and with Yuna.
//!
//! **A call**, `accessibility {seat, window?, pid?, name?, role?, states?, max_nodes?,
//! wait_ms?}`, walks the trees of the applications embedded on the seat's accessibility bus, only
//! those whose process is the `pid` or `window`'s given, each application's process being its
//! connection's, as the bus gives it (`GetConnectionUnixProcessID`). A node is given when its role
//! is `role`, its name holds `name`, compared lowercased, and its states hold every one of
//! `states`. Its window is the seat's window of its application's process; when that process has
//! several, the one whose title is the name of the node's window node, the root's child above it.
//! Its rectangle is in its output's logical units from the output's corner, the units `pointer`
//! takes: where Yuna draws the window, plus where its toolkit puts the node in it, in units and
//! from an origin found for each window from its window node's extents, and for each web
//! document from its parent's (`placement.rs`,
//! [ADR-0195](../../../../../docs/adr/0195-accessibilitys-rectangles-units-found-from-the-window-node-none-without-its-extents.md)).
//! A rectangle is right or null: a node without one says why in `no_rect` ([`NoRect`]). A call
//! that waits goes on until a match is placed, or has a reason no later walk changes: a program
//! has its tree before its window, and a window just opened or resized gives its nodes' extents
//! before its tree follows its size. When its wait ends, it gives what its last whole walk
//! found, `timed_out` true
//! ([ADR-0197](../../../../../docs/adr/0197-accessibilitys-waits-a-node-placed-or-never-placeable.md)).
//!
//! **Chromium's web content** is off until an assistive program asks: each application's root is
//! asked its attributes once, when it embeds, as Orca does, which turns Chromium's on for the
//! whole program about a second later ([`wake`],
//! [ADR-0196](../../../../../docs/adr/0196-accessibility-chromium-woken-once-at-its-embedding.md));
//! for 2 s after, a walk of it says so in `apps`.
//!
//! Bounds: at most [`MAX_NODES`] nodes visited by a call, fewer with `max_nodes`;
//! [`reader::MAX_DEPTH`] levels; [`reader::IN_FLIGHT_PER_APP`] calls waiting on one application,
//! every walk's and the stuck calls together, [`MAX_IN_FLIGHT`] in flight on one bus;
//! [`reader::MAX_MATCHES`] nodes given; the applications, then the nodes, fewer when they would
//! take the call's text block past [`MAX_TEXT_REPLY`](super::tools::MAX_TEXT_REPLY), `more` true
//! then (`call_result`); [`MAX_TEXT`] characters of a name or a description given; a reply is the
//! bus's message size at most (`crate::dbus::MAX_MESSAGE`). Each application of a walk has
//! [`APP_DEADLINE`]: one that does not answer by then costs that deadline, is told as such, and
//! never holds the others. The buses have no reply timeout: the calls a walk still waits on when
//! it ends become stuck calls of their application, which take their part of its room; once they
//! are overdue and nothing came from it since, a later walk asks it nothing and says it is not
//! answering (`flights.rs`). A reply is taken only from the connection its call went to, or from
//! the bus, which answers for a callee that left. A call with `wait_ms`, at most [`MAX_WAIT`] on
//! real time, walks again while no match is placed or never placeable (ADR-0197): once an
//! application embeds, a client of its
//! seat commits or a process is known, no sooner than [`REWALK_AFTER`] after the last walk, and
//! at least every [`REWALK_INTERVAL`]. Its first walk always ends; a later one is cut by the
//! wait's end. Calls count against [`MAX_WAITING_CALLS`](super::tools::MAX_WAITING_CALLS) while
//! in flight, fail when their seat closes or its accessibility bus ends, and are dropped by
//! `notifications/cancelled`. At rest, once every call is answered, nothing runs: no timer, no
//! poll, in Yuna or in either daemon.

mod bus;
mod flights;
mod names;
mod placement;
mod reader;
mod registry;
mod session;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use calloop::generic::Generic;
use calloop::timer::{TimeoutAction, Timer};
use calloop::{Interest, LoopHandle, Mode, PostAction, RegistrationToken};
use rustix::process::{Pid, WaitStatus};
use serde_json::{Value, json};
use yuna_process::{End, kill, reap};
use yuna_types::{OutputId, SeatId, WindowId};

use super::protocol::Revision;
use super::tools::{AccessibilityCall, MAX_WAIT, TextBudget, ToolResult, text_block_cost};
use crate::compositor::{Compositor, OutputDescription, WindowDescription, WindowFrame};
use crate::dbus::{
    BUS_INTERFACE, BUS_NAME, BUS_PATH, Body, Connection, Kind, Message, unix_address,
};
use crate::events::cut;
use crate::rest::{Source, Wake, insert_source};
use crate::state::State;
use bus::{BusFiles, BusKind, START_LIMIT};
use flights::Flights;
use reader::{AppWalk, Filter, Query, Room, Walk};
use registry::{ACCESSIBLE, Registry};

pub(super) use bus::DAEMON;

/// The most nodes a call visits, all applications together, and its default.
pub const MAX_NODES: usize = 10_000;

/// How long each application of a walk has to answer all its calls: a walk of 10,000 nodes of
/// GTK 4's demo takes far less. An application that does not answer by then is told as such.
pub const APP_DEADLINE: Duration = Duration::from_secs(3);

/// The most calls of walks in flight on one seat's bus, all applications and calls together.
pub const MAX_IN_FLIGHT: usize = 512;

/// The most characters of a node's name or description given.
pub const MAX_TEXT: usize = 1000;

/// The least time between two walks of a waiting call.
pub const REWALK_AFTER: Duration = Duration::from_millis(100);

/// The most time between two walks of a waiting call, when nothing says a tree changed: a state
/// that changes without a commit is found then.
pub const REWALK_INTERVAL: Duration = Duration::from_secs(1);

/// What a bus's sources and the calls' timers noted during a round.
#[derive(Debug, Default)]
struct Notes {
    /// The buses, by number, whose daemon, address or connection has something.
    buses: Vec<u64>,
    /// The calls, by key, whose timer came.
    calls: Vec<u64>,
    /// The buses, by number, whose start's limit came: each is ended unless ready.
    late_starts: Vec<u64>,
}

/// A seat's bus, where it is.
#[derive(Debug)]
enum Stage {
    /// The daemon runs; its address is awaited on its pipe.
    Starting {
        address: OwnedFd,
        source: RegistrationToken,
        read: Vec<u8>,
    },
    /// Yuna's connection authenticates and asks for its name.
    Connecting(Link),
    /// Yuna owns its name.
    Ready(Link),
    /// The daemon is killed, for the reason recorded; its end is awaited.
    Ending,
}

/// Yuna's connection to a seat's bus, and its two sources: readable always, writable while
/// bytes wait.
#[derive(Debug)]
struct Link {
    connection: Connection,
    readable: RegistrationToken,
    writable: RegistrationToken,
    writable_on: bool,
}

/// What Yuna waits for, by the serial of its call on a bus: each removed with its reply, which
/// the callee sends, or the bus at once when the callee leaves. A walk's call to a program that
/// never answers stays, a stuck call ([`Flights`]).
#[derive(Debug, Clone)]
enum Pending {
    /// The name Yuna owns on the bus ([`BusKind::name`]).
    Name,
    Match,
    /// The process of the application on this connection.
    Process(String),
    /// The attributes of the root of the application on this connection, asked once at its
    /// embedding to turn a Chromium program's web content on; the reply is not kept.
    Wake(String),
    /// A walk's call: its call's key, its walk's serial, its application, by index in the walk
    /// and by bus name, its node, what it asks, and when it was sent.
    Walk {
        call: u64,
        walk: u64,
        app: usize,
        bus_name: String,
        node: usize,
        query: Query,
        sent: Instant,
    },
    /// A walk's call its walk no longer waits for: a stuck call of the application of this bus
    /// name.
    Stuck(String),
}

impl Pending {
    /// Whether a reply from `sender` answers this call: one from the connection the call went
    /// to, or from the bus, which answers Yuna's calls to itself and a call whose callee left.
    /// The bus sets every sender, and refuses a reply nobody asked for, but Yuna's count of the
    /// calls waiting does not lean on the bus's policy: a reply from another connection with the
    /// right serial is not taken.
    fn answered_by(&self, sender: Option<&str>) -> bool {
        let Some(sender) = sender else {
            return false;
        };
        sender == BUS_NAME
            || match self {
                Pending::Walk { bus_name, .. }
                | Pending::Stuck(bus_name)
                | Pending::Wake(bus_name) => sender == bus_name,
                Pending::Name | Pending::Match | Pending::Process(_) => false,
            }
    }
}

/// Takes from `pending` the call that `reply` answers, if any: its serial and what it was, only
/// when `reply` comes from the connection that may answer it ([`Pending::answered_by`]).
fn answered_call(pending: &mut HashMap<u32, Pending>, reply: &Message) -> Option<(u32, Pending)> {
    let serial = reply.reply_serial?;
    let call = pending.get(&serial)?;
    if !call.answered_by(reply.sender.as_deref()) {
        tracing::debug!(
            serial,
            sender = reply.sender.as_deref(),
            "a reply from a connection the call did not go to is dropped"
        );
        return None;
    }
    pending.remove(&serial).map(|call| (serial, call))
}

/// One of a seat's `dbus-daemon`s and Yuna's connection to it: what both buses share.
#[derive(Debug)]
struct Daemon {
    number: u64,
    seat: SeatId,
    kind: BusKind,
    files: BusFiles,
    address: String,
    pid: Pid,
    pidfd: OwnedFd,
    pidfd_source: RegistrationToken,
    /// The timer of its start's limit, until it is ready or the limit comes.
    start_timer: Option<RegistrationToken>,
    /// How its daemon ended, when `yuna mcp`'s reaping of every child took it first.
    reaped: Option<End>,
    stage: Stage,
    pending: HashMap<u32, Pending>,
    /// Why it is ending, once it is.
    failure: Option<String>,
}

/// A seat's accessibility bus: its daemon, Yuna's registry there, and its walks' calls.
#[derive(Debug)]
struct AccessibilityBus {
    daemon: Daemon,
    registry: Registry,
    flights: Flights,
}

/// A seat's session bus: its daemon, and the address `GetAddress` names, the seat's accessibility
/// bus's, which stays the same while that bus starts again or is absent.
#[derive(Debug)]
struct SessionBus {
    daemon: Daemon,
    accessibility_address: String,
}

/// The seats' buses, each kind by seat.
#[derive(Debug, Default)]
struct Buses {
    accessibility: HashMap<SeatId, AccessibilityBus>,
    session: HashMap<SeatId, SessionBus>,
}

impl Buses {
    fn get(&self, seat: SeatId, kind: BusKind) -> Option<&Daemon> {
        match kind {
            BusKind::Accessibility => self.accessibility.get(&seat).map(|bus| &bus.daemon),
            BusKind::Session => self.session.get(&seat).map(|bus| &bus.daemon),
        }
    }

    fn get_mut(&mut self, seat: SeatId, kind: BusKind) -> Option<&mut Daemon> {
        match kind {
            BusKind::Accessibility => self.accessibility.get_mut(&seat).map(|bus| &mut bus.daemon),
            BusKind::Session => self.session.get_mut(&seat).map(|bus| &mut bus.daemon),
        }
    }

    /// Forgets `seat`'s bus of `kind`, and gives its daemon.
    fn remove(&mut self, seat: SeatId, kind: BusKind) -> Option<Daemon> {
        match kind {
            BusKind::Accessibility => self.accessibility.remove(&seat).map(|bus| bus.daemon),
            BusKind::Session => self.session.remove(&seat).map(|bus| bus.daemon),
        }
    }

    /// Every daemon, both kinds.
    fn daemons(&self) -> impl Iterator<Item = &Daemon> {
        self.accessibility
            .values()
            .map(|bus| &bus.daemon)
            .chain(self.session.values().map(|bus| &bus.daemon))
    }

    fn daemons_mut(&mut self) -> impl Iterator<Item = &mut Daemon> {
        self.accessibility
            .values_mut()
            .map(|bus| &mut bus.daemon)
            .chain(self.session.values_mut().map(|bus| &mut bus.daemon))
    }

    /// The seat and kind of the bus numbered `number`.
    fn key_of(&self, number: u64) -> Option<(SeatId, BusKind)> {
        self.daemons()
            .find(|daemon| daemon.number == number)
            .map(|daemon| (daemon.seat, daemon.kind))
    }
}

/// Where a seat's buses are, for `spawn start`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum BusState {
    /// One bus or both are absent, and none is being ended: the next program with accessibility
    /// starts what is missing ([`Accessibility::start_buses`]).
    Absent,
    /// Both are there, one at least still starting: a program waits.
    Starting,
    /// Both are ready, at these addresses.
    Ready {
        accessibility: String,
        session: String,
    },
    /// One is being ended, its daemon killed and not yet reaped, for this reason.
    Ending(String),
}

/// The folders of a seat's two buses, in the programs' folder.
#[derive(Debug, Clone)]
pub(super) struct BusFolders {
    pub accessibility: PathBuf,
    pub session: PathBuf,
}

/// What a round of [`Accessibility::service`] did that the server answers.
#[derive(Debug, Default)]
pub(super) struct Outcome {
    /// The seats one of whose buses became ready.
    pub ready: Vec<SeatId>,
    /// The seats one of whose buses ended or could not start, and why.
    pub ended: Vec<(SeatId, String)>,
    /// The calls answered.
    pub answers: Vec<Answer>,
}

/// A call of `accessibility` answered: its request, the revision it speaks, the bytes it
/// reserved for its answer's line, and its result.
#[derive(Debug)]
pub(super) struct Answer {
    pub id: Value,
    pub revision: Revision,
    pub reserved: usize,
    pub result: ToolResult,
}

/// A call of `accessibility` until it is answered.
#[derive(Debug)]
struct TreeCall {
    key: u64,
    id: Value,
    revision: Revision,
    /// The bytes reserved for its answer's line (`tools::listing_reservation`).
    reserved: usize,
    seat: SeatId,
    window: Option<WindowId>,
    pid: Option<i32>,
    filter: Filter,
    max_nodes: usize,
    /// When a wait ends; none without one.
    wait_until: Option<Instant>,
    /// Its walk under way.
    walk: Option<UnderWay>,
    /// When its last walk ended: none before the first ends.
    last_end: Option<Instant>,
    /// What its last walk found, when it found nothing to end the wait with: its answer when the
    /// wait ends, so that a node not yet placed is still told, with its reason. Its text is
    /// within the bytes reserved for its answer, 1 MiB; held as JSON, some five times that at
    /// worst, for up to [`MAX_WAIT`], on each of the calls waiting, whose number is bounded.
    last_found: Option<Value>,
    /// What its last walk saw when it started: the compositor's commits and the registry's
    /// generation. Either moving says a tree may have changed.
    seen: (u64, u64),
    timer: Option<(RegistrationToken, Instant)>,
}

/// A call's walk under way: its serial, which its calls carry, so that a late reply of an earlier
/// walk of the same call, cut at its deadline or its wait, never reaches it.
#[derive(Debug)]
struct UnderWay {
    serial: u64,
    walk: Walk,
    started: Instant,
}

/// The buses of the seats and the calls in flight.
pub(super) struct Accessibility {
    handle: LoopHandle<'static, State>,
    notes: Rc<RefCell<Notes>>,
    buses: Buses,
    next_bus: u64,
    calls: Vec<TreeCall>,
    next_call: u64,
    /// The serial of the next walk, never reused.
    next_walk: u64,
    /// In tests, how many more sources [`Accessibility::watch`] makes before one fails, as one
    /// fails when its descriptor cannot be copied past the process's limit: at 0, the next.
    #[cfg(test)]
    watches_before_failure: std::cell::Cell<Option<usize>>,
}

impl Accessibility {
    pub(super) fn new(handle: LoopHandle<'static, State>) -> Accessibility {
        Accessibility {
            handle,
            notes: Rc::default(),
            buses: Buses::default(),
            next_bus: 1,
            calls: Vec::new(),
            next_call: 1,
            next_walk: 1,
            #[cfg(test)]
            watches_before_failure: std::cell::Cell::new(None),
        }
    }

    /// Where `seat`'s buses are.
    pub(super) fn bus_state(&self, seat: SeatId) -> BusState {
        let accessibility = self.buses.get(seat, BusKind::Accessibility);
        let session = self.buses.get(seat, BusKind::Session);
        if let Some(ending) = [accessibility, session]
            .into_iter()
            .flatten()
            .find(|daemon| matches!(daemon.stage, Stage::Ending))
        {
            return BusState::Ending(ending.failure.clone().unwrap_or_default());
        }
        match (accessibility, session) {
            (Some(accessibility), Some(session)) => match (&accessibility.stage, &session.stage) {
                (Stage::Ready(_), Stage::Ready(_)) => BusState::Ready {
                    accessibility: accessibility.address.clone(),
                    session: session.address.clone(),
                },
                _ => BusState::Starting,
            },
            _ => BusState::Absent,
        }
    }

    /// The processes of `seat`'s daemons, which belong to the seat's processes.
    #[cfg(test)]
    pub(super) fn daemon_pids(&self, seat: SeatId) -> Vec<Pid> {
        [BusKind::Accessibility, BusKind::Session]
            .into_iter()
            .filter_map(|kind| self.buses.get(seat, kind).map(|daemon| daemon.pid))
            .collect()
    }

    /// The processes of `seat`'s daemons, which its seat's closing ends: each one's pid, and a
    /// pidfd that names it, a copy of the bus's own, which stays once the bus is forgotten. A
    /// daemon whose copy cannot be made, out of descriptors, is left out: it then ends with Yuna.
    pub(super) fn daemons(&self, seat: SeatId) -> Vec<(Pid, OwnedFd)> {
        [BusKind::Accessibility, BusKind::Session]
            .into_iter()
            .filter_map(|kind| self.buses.get(seat, kind))
            .filter_map(|daemon| match daemon.pidfd.try_clone() {
                Ok(pidfd) => Some((daemon.pid, pidfd)),
                Err(error) => {
                    tracing::warn!(
                        %error,
                        seat = seat.0,
                        "a closing seat's {} daemon cannot be named: it ends with Yuna",
                        daemon.kind.words()
                    );
                    None
                }
            })
            .collect()
    }

    /// How many calls are in flight: they count among the waiting calls.
    pub(super) fn calls_in_flight(&self) -> usize {
        self.calls.len()
    }

    /// What each call in flight reserved for its answer: they count among what Yuna holds for
    /// its client.
    pub(super) fn reservations(&self) -> impl Iterator<Item = usize> + '_ {
        self.calls.iter().map(|call| call.reserved)
    }

    /// Starts `seat`'s buses that are absent, in `folders`, their daemons with `environment`,
    /// their output to what `log` makes of each log's path; dbus-daemon is the one
    /// `crate::dbus::find_daemon` finds. Refused, with the reason, when the daemon is not there,
    /// a socket's path is too long, or a daemon cannot start. What can be checked is checked for
    /// both buses before either starts; a bus this call started when the other then fails is
    /// ended, so that a start that fails leaves nothing of its own running. On the state thread,
    /// as every process Yuna starts
    /// ([ADR-0174](../../../../../docs/adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md)):
    /// a daemon's parent-death signal follows the thread that starts it, which lives as long as
    /// Yuna.
    pub(super) fn start_buses(
        &mut self,
        seat: SeatId,
        folders: BusFolders,
        environment: BTreeMap<OsString, OsString>,
        mut log: impl FnMut(&Path) -> std::io::Result<OwnedFd>,
    ) -> Result<(), String> {
        let accessibility_address =
            unix_address(&BusFiles::in_folder(folders.accessibility.clone()).socket);
        let absent: Vec<(BusKind, BusFiles)> = [
            (BusKind::Accessibility, folders.accessibility),
            (BusKind::Session, folders.session),
        ]
        .into_iter()
        .filter(|(kind, _)| self.buses.get(seat, *kind).is_none())
        .map(|(kind, folder)| (kind, BusFiles::in_folder(folder)))
        .collect();
        for (kind, files) in &absent {
            bus::check_socket_path(*kind, &files.socket)?;
        }
        let program = crate::dbus::find_daemon()?;
        let mut started = Vec::new();
        for (kind, files) in absent {
            match self.start_daemon(seat, kind, &program, files, environment.clone(), &mut log) {
                Ok(daemon) => self.add_bus(daemon, &accessibility_address),
                Err(reason) => {
                    for other in started {
                        let why = format!("the seat's {} could not start: {reason}", kind.words());
                        self.end_bus(seat, other, why);
                    }
                    return Err(reason);
                }
            }
            started.push(kind);
        }
        Ok(())
    }

    /// Starts `seat`'s daemon of `kind`, whose files are `files`, with `program`, as
    /// [`Accessibility::start_buses`] does once its socket's path is checked, and watches it:
    /// the bus starting, to be recorded ([`Accessibility::add_bus`]).
    fn start_daemon(
        &mut self,
        seat: SeatId,
        kind: BusKind,
        program: &Path,
        files: BusFiles,
        environment: BTreeMap<OsString, OsString>,
        log: impl FnOnce(&Path) -> std::io::Result<OwnedFd>,
    ) -> Result<Daemon, String> {
        let address = unix_address(&files.socket);
        let started = bus::start(program, kind, &files, &address, environment, log)
            .map_err(|error| format!("{DAEMON} could not start: {error}"))?;
        let number = self.next_bus;
        self.next_bus += 1;
        let fail_start = |error: String| {
            kill(&started.pidfd);
            format!("the {} could not be watched: {error}", kind.words())
        };
        let pidfd_source = self
            .watch(
                &started.pidfd,
                Interest::READ,
                number,
                Wake::of_seat(Source::AccessibilityDaemon, seat),
            )
            .map_err(fail_start)?;
        let address_source = match self.watch(
            &started.address,
            Interest::READ,
            number,
            Wake::of_seat(Source::AccessibilityAddress, seat),
        ) {
            Ok(source) => source,
            Err(error) => {
                self.handle.remove(pidfd_source);
                return Err(fail_start(error));
            }
        };
        // The limit's own timer says it came, whatever a clock read later would say.
        let notes = self.notes.clone();
        let start_timer = insert_source(
            &self.handle,
            Wake::of_seat(Source::AccessibilityStart, seat),
            Timer::from_duration(START_LIMIT),
            move |_, _, _| {
                notes.borrow_mut().late_starts.push(number);
                TimeoutAction::Drop
            },
        )
        .ok();
        tracing::info!(
            seat = seat.0,
            pid = started.pid.as_raw_nonzero().get(),
            "a seat's {} starts",
            kind.words()
        );
        Ok(Daemon {
            number,
            seat,
            kind,
            files,
            address,
            pid: started.pid,
            pidfd: started.pidfd,
            pidfd_source,
            start_timer,
            reaped: None,
            stage: Stage::Starting {
                address: started.address,
                source: address_source,
                read: Vec::new(),
            },
            pending: HashMap::new(),
            failure: None,
        })
    }

    /// Records `daemon`, one of its seat's buses, starting; a session bus's `GetAddress` names
    /// `accessibility_address`.
    fn add_bus(&mut self, daemon: Daemon, accessibility_address: &str) {
        let seat = daemon.seat;
        match daemon.kind {
            BusKind::Accessibility => {
                let bus = AccessibilityBus {
                    daemon,
                    registry: Registry::default(),
                    flights: Flights::default(),
                };
                self.buses.accessibility.insert(seat, bus);
            }
            BusKind::Session => {
                let bus = SessionBus {
                    daemon,
                    accessibility_address: accessibility_address.to_owned(),
                };
                self.buses.session.insert(seat, bus);
            }
        }
    }

    /// A source on a copy of `fd` that notes bus `number`, named `wake`.
    fn watch(
        &self,
        fd: &impl AsFd,
        interest: Interest,
        number: u64,
        wake: Wake,
    ) -> Result<RegistrationToken, String> {
        #[cfg(test)]
        if let Some(left) = self.watches_before_failure.get() {
            self.watches_before_failure.set(left.checked_sub(1));
            if left == 0 {
                return Err("a source the test refused".to_owned());
            }
        }
        let fd = fd
            .as_fd()
            .try_clone_to_owned()
            .map_err(|error| error.to_string())?;
        let notes = self.notes.clone();
        insert_source(
            &self.handle,
            wake,
            Generic::new(fd, interest, Mode::Level),
            move |_, _, _| {
                notes.borrow_mut().buses.push(number);
                Ok(PostAction::Continue)
            },
        )
        .map_err(|error| error.error.to_string())
    }

    /// Starts a call of `accessibility`, which reserved `reserved` bytes for its answer: a
    /// failure now, or none while it walks or waits.
    pub(super) fn call(
        &mut self,
        id: &Value,
        revision: Revision,
        reserved: usize,
        call: AccessibilityCall,
        compositor: &Compositor,
    ) -> Option<ToolResult> {
        let seat = SeatId(call.seat);
        let wait = Duration::from_millis(call.wait_ms);
        if wait > MAX_WAIT {
            return Some(ToolResult::failed(format!(
                "wait_ms is at most {}",
                MAX_WAIT.as_millis()
            )));
        }
        if call.name.as_deref() == Some("") {
            return Some(ToolResult::failed(
                "name is empty: give a part of the name to find, or leave name out",
            ));
        }
        if let Some(role) = call.role.as_deref().filter(|role| !names::is_role(role)) {
            return Some(ToolResult::failed(format!(
                "{role:?} is no role AT-SPI names: give one as AT-SPI writes it, such as \
                 \"button\", \"check box\", \"text\" or \"frame\""
            )));
        }
        if let Some(state) = call.states.iter().find(|state| !names::is_state(state)) {
            return Some(ToolResult::failed(format!(
                "{state:?} is no state AT-SPI names: give them as AT-SPI writes them, such as \
                 \"focused\", \"checked\", \"sensitive\" or \"showing\""
            )));
        }
        let max_nodes = match call.max_nodes {
            None => MAX_NODES,
            Some(nodes) if (1..=MAX_NODES as u64).contains(&nodes) => nodes as usize,
            Some(_) => {
                return Some(ToolResult::failed(format!(
                    "max_nodes is from 1 to {MAX_NODES}"
                )));
            }
        };
        let window = call.window.map(WindowId);
        let pid = match window {
            None => call.pid,
            Some(window_id) => {
                let windows = compositor.windows();
                let Some(described) = windows
                    .iter()
                    .find(|described| described.id == window_id && described.seat == seat)
                else {
                    return Some(ToolResult::failed(format!(
                        "no window {} on seat {}",
                        window_id.0, seat.0
                    )));
                };
                if call.pid.is_some_and(|pid| described.pid != Some(pid)) {
                    return Some(ToolResult::failed(format!(
                        "window {} is not process {}'s",
                        window_id.0,
                        call.pid.unwrap_or_default()
                    )));
                }
                described.pid
            }
        };
        let ready = matches!(
            self.buses
                .get(seat, BusKind::Accessibility)
                .map(|bus| &bus.stage),
            Some(Stage::Ready(_))
        );
        if !ready && wait.is_zero() {
            return Some(ToolResult::failed(no_bus_message(
                seat,
                self.buses.accessibility.contains_key(&seat),
            )));
        }
        if let Some(pid) = pid
            && wait.is_zero()
            && !self.buses.accessibility[&seat]
                .registry
                .apps()
                .iter()
                .any(|app| app.pid == Some(pid))
        {
            return Some(ToolResult::failed(not_on_bus_message(seat, pid, window)));
        }
        let key = self.next_call;
        self.next_call += 1;
        self.calls.push(TreeCall {
            key,
            id: id.clone(),
            revision,
            reserved,
            seat,
            window,
            pid,
            filter: Filter {
                name: call.name,
                role: call.role,
                states: call.states,
            },
            max_nodes,
            wait_until: (!wait.is_zero()).then(|| Instant::now() + wait),
            walk: None,
            last_end: None,
            last_found: None,
            seen: (0, 0),
            timer: None,
        });
        None
    }

    /// Records how a child that `yuna mcp`'s reaping took ended, when it is one of the seats'
    /// daemons: its pidfd then finds it reaped, its end unknown.
    pub(super) fn child_reaped(&mut self, pid: Pid, status: WaitStatus) {
        if let Some(daemon) = self.buses.daemons_mut().find(|daemon| daemon.pid == pid) {
            daemon.reaped = End::of(status);
        }
    }

    /// Drops the calls of request `id`, unanswered.
    pub(super) fn cancel(&mut self, id: &Value) {
        let mut index = 0;
        while index < self.calls.len() {
            if &self.calls[index].id != id {
                index += 1;
                continue;
            }
            let call = self.calls.remove(index);
            self.drop_call(call);
        }
    }

    /// Forgets `call`: its timer removed, the calls its walk still waits on left to their
    /// applications as stuck calls.
    fn drop_call(&mut self, call: TreeCall) {
        if let Some((token, _)) = call.timer {
            self.handle.remove(token);
        }
        if let Some(under_way) = call.walk
            && let Some(bus) = self.buses.accessibility.get_mut(&call.seat)
        {
            leave_behind(bus, call.key, under_way.serial, Instant::now());
        }
    }

    /// Forgets `seat`'s buses and fails its calls, the seat closing: their daemons are ended
    /// among the seat's processes, their folders removed.
    pub(super) fn remove_seat(&mut self, seat: SeatId) -> Vec<Answer> {
        for kind in [BusKind::Accessibility, BusKind::Session] {
            if let Some(daemon) = self.buses.remove(seat, kind) {
                self.drop_sources(&daemon);
                bus::remove_folder(&daemon.files);
            }
        }
        self.fail_calls(seat, &format!("seat {} was closed", seat.0))
    }

    /// Drops every bus's connection and source, Yuna stopping: its daemons end among every
    /// process under Yuna.
    pub(super) fn stop(&mut self) {
        let buses = std::mem::take(&mut self.buses);
        for daemon in buses.daemons() {
            self.drop_sources(daemon);
        }
        for call in std::mem::take(&mut self.calls) {
            if let Some((token, _)) = call.timer {
                self.handle.remove(token);
            }
        }
    }

    fn drop_sources(&self, daemon: &Daemon) {
        self.handle.remove(daemon.pidfd_source);
        if let Some(timer) = daemon.start_timer {
            self.handle.remove(timer);
        }
        match &daemon.stage {
            Stage::Starting { source, .. } => self.handle.remove(*source),
            Stage::Connecting(link) | Stage::Ready(link) => {
                self.handle.remove(link.readable);
                self.handle.remove(link.writable);
            }
            Stage::Ending => {}
        }
    }

    /// Answers the calls of `seat` with `reason`, failed.
    fn fail_calls(&mut self, seat: SeatId, reason: &str) -> Vec<Answer> {
        let mut answers = Vec::new();
        let mut index = 0;
        while index < self.calls.len() {
            if self.calls[index].seat != seat {
                index += 1;
                continue;
            }
            let call = self.calls.remove(index);
            answers.push(Answer {
                id: call.id.clone(),
                revision: call.revision,
                reserved: call.reserved,
                result: ToolResult::failed(reason),
            });
            self.drop_call(call);
        }
        answers
    }

    /// Whether a round has something for it: a note, or a call whose trees may have changed.
    pub(super) fn has_work(&self) -> bool {
        !self.calls.is_empty() || {
            let notes = self.notes.borrow();
            !notes.buses.is_empty() || !notes.calls.is_empty() || !notes.late_starts.is_empty()
        }
    }

    /// Serves what came: each bus noted, then each call, against `compositor`'s windows.
    pub(super) fn service(&mut self, compositor: &Compositor) -> Outcome {
        let mut outcome = Outcome::default();
        let notes = std::mem::take(&mut *self.notes.borrow_mut());
        // A timer that came has dropped itself.
        for key in notes.calls {
            if let Some(call) = self.calls.iter_mut().find(|call| call.key == key) {
                call.timer = None;
            }
        }
        for number in notes.late_starts {
            let Some((seat, kind)) = self.buses.key_of(number) else {
                continue;
            };
            let Some(daemon) = self.buses.get_mut(seat, kind) else {
                continue;
            };
            // It dropped itself.
            daemon.start_timer = None;
            if !matches!(daemon.stage, Stage::Ready(_) | Stage::Ending) {
                let reason = format!(
                    "the {} was not ready in {} s",
                    kind.words(),
                    START_LIMIT.as_secs()
                );
                self.end_bus(seat, kind, reason);
            }
        }
        let mut noted = notes.buses;
        noted.sort_unstable();
        noted.dedup();
        for number in noted {
            let Some((seat, kind)) = self.buses.key_of(number) else {
                continue;
            };
            self.service_bus(seat, kind, &mut outcome);
        }
        if !self.calls.is_empty() {
            self.advance_calls(compositor, &mut outcome);
            let seats: Vec<SeatId> = self.buses.accessibility.keys().copied().collect();
            for seat in seats {
                self.send_walks(seat);
                self.flush(seat, BusKind::Accessibility);
            }
        }
        outcome
    }

    /// Serves `seat`'s bus of `kind`: its daemon's end, its start's limit, its address, its
    /// messages.
    fn service_bus(&mut self, seat: SeatId, kind: BusKind, outcome: &mut Outcome) {
        let Some(daemon) = self.buses.get_mut(seat, kind) else {
            return;
        };
        if let Some(end) = reap(daemon.pidfd.as_fd()) {
            self.bus_ended(seat, kind, end, outcome);
            return;
        }
        if let Stage::Starting { address, read, .. } = &mut daemon.stage {
            match bus::read_address(address, read) {
                Ok(None) => return,
                Ok(Some(printed)) if bus::is_address(&printed, &daemon.address) => {
                    if let Err(error) = self.connect(seat, kind) {
                        self.end_bus(seat, kind, error);
                    }
                }
                Ok(Some(printed)) => {
                    let reason =
                        format!("{DAEMON} listens at {printed}, not at {}", daemon.address);
                    self.end_bus(seat, kind, reason);
                    return;
                }
                Err(error) => {
                    self.end_bus(seat, kind, error);
                    return;
                }
            }
        }
        self.read_bus(seat, kind, outcome);
        self.flush(seat, kind);
    }

    /// Connects to `seat`'s bus of `kind` once its daemon listens, and asks for Yuna's name
    /// there; on the accessibility bus, for the bus's signals of names lost too.
    fn connect(&mut self, seat: SeatId, kind: BusKind) -> Result<(), String> {
        let daemon = self.buses.get_mut(seat, kind).ok_or("the bus is gone")?;
        let mut connection =
            Connection::connect(&daemon.files.socket).map_err(|e| e.to_string())?;
        // DBUS_NAME_FLAG_DO_NOT_QUEUE: the name is Yuna's at once, or refused.
        let request = Body::new("su", &(kind.name(), 4_u32)).map_err(|e| e.to_string())?;
        let name = connection
            .send(Message::method_call(
                BUS_NAME,
                BUS_PATH,
                BUS_INTERFACE,
                "RequestName",
                request,
            ))
            .map_err(|e| e.to_string())?;
        let matched = match kind {
            BusKind::Accessibility => {
                let rule = Body::new(
                    "s",
                    "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',\
                     member='NameOwnerChanged'",
                )
                .map_err(|e| e.to_string())?;
                let call =
                    Message::method_call(BUS_NAME, BUS_PATH, BUS_INTERFACE, "AddMatch", rule);
                Some(connection.send(call).map_err(|e| e.to_string())?)
            }
            // Nothing on the session bus changes what Yuna answers there.
            BusKind::Session => None,
        };
        let number = daemon.number;
        let wake = Wake::of_seat(Source::AccessibilityBus, seat);
        let readable = self.watch(&connection.fd(), Interest::READ, number, wake)?;
        // Left alone, the first source would watch its copy of the socket after the daemon is
        // ended: readable for ever, level-triggered, a loop that never rests.
        let writable = match self.watch(&connection.fd(), Interest::WRITE, number, wake) {
            Ok(source) => source,
            Err(error) => {
                self.handle.remove(readable);
                return Err(error);
            }
        };
        let _ = self.handle.disable(&writable);
        let Some(daemon) = self.buses.get_mut(seat, kind) else {
            self.handle.remove(readable);
            self.handle.remove(writable);
            return Err("the bus is gone".to_owned());
        };
        if let Stage::Starting { source, .. } = &daemon.stage {
            self.handle.remove(*source);
        }
        daemon.pending.insert(name, Pending::Name);
        if let Some(matched) = matched {
            daemon.pending.insert(matched, Pending::Match);
        }
        daemon.stage = Stage::Connecting(Link {
            connection,
            readable,
            writable,
            writable_on: false,
        });
        Ok(())
    }

    /// Reads `seat`'s connection to its bus of `kind`, and handles each message.
    fn read_bus(&mut self, seat: SeatId, kind: BusKind, outcome: &mut Outcome) {
        let Some(daemon) = self.buses.get_mut(seat, kind) else {
            return;
        };
        let messages = match &mut daemon.stage {
            Stage::Connecting(link) | Stage::Ready(link) => link.connection.read(),
            _ => return,
        };
        let messages = match messages {
            Ok(messages) => messages,
            Err(error) => {
                let reason = format!("Yuna's connection to the {} ended: {error}", kind.words());
                self.end_bus(seat, kind, reason);
                return;
            }
        };
        for message in messages {
            match kind {
                BusKind::Accessibility => self.handle_accessibility_message(seat, message, outcome),
                BusKind::Session => self.handle_session_message(seat, message, outcome),
            }
        }
    }

    /// One message from `seat`'s accessibility bus: a call to the registry, a reply to Yuna, or
    /// a signal. Whatever it is, its sender is heard from, which an application with stuck calls
    /// needs to be walked again.
    fn handle_accessibility_message(
        &mut self,
        seat: SeatId,
        message: Message,
        outcome: &mut Outcome,
    ) {
        let Some(bus) = self.buses.accessibility.get_mut(&seat) else {
            return;
        };
        if let Some(sender) = message.sender.as_deref() {
            bus.flights.heard_from(sender, Instant::now());
        }
        match message.kind {
            Kind::MethodCall => {
                let own_name = match &bus.daemon.stage {
                    Stage::Connecting(link) | Stage::Ready(link) => {
                        link.connection.unique_name().unwrap_or_default().to_owned()
                    }
                    _ => return,
                };
                let answer = bus.registry.answer(&message, &own_name);
                if let Some(reply) = answer.reply {
                    send(&mut bus.daemon, reply);
                }
                if let Some(name) = answer.embedded {
                    tracing::debug!(seat = seat.0, %name, "an application is embedded");
                    let body = Body::new("s", &name).unwrap_or_default();
                    let call = Message::method_call(
                        BUS_NAME,
                        BUS_PATH,
                        BUS_INTERFACE,
                        "GetConnectionUnixProcessID",
                        body,
                    );
                    match send(&mut bus.daemon, call) {
                        Some(serial) => {
                            bus.daemon
                                .pending
                                .insert(serial, Pending::Process(name.clone()));
                        }
                        // Not asked, its process stays unknown: walked, its nodes without a
                        // window, rather than never walked.
                        None => bus.registry.set_pid(&name, None),
                    }
                    wake(bus, &name);
                }
            }
            Kind::Signal => {
                if let Some(name) = name_left(&message) {
                    bus.registry.name_lost(&name);
                    // Its stuck calls are never answered by it now: forgotten, and the daemon's
                    // late errors for them, if any, find nothing.
                    bus.flights.name_lost(&name);
                    bus.daemon.pending.retain(
                        |_, pending| !matches!(pending, Pending::Stuck(app) if *app == name),
                    );
                }
            }
            Kind::MethodReturn | Kind::Error => {
                let Some((serial, pending)) = answered_call(&mut bus.daemon.pending, &message)
                else {
                    return;
                };
                self.take_reply(
                    seat,
                    BusKind::Accessibility,
                    serial,
                    pending,
                    &message,
                    outcome,
                );
            }
        }
    }

    /// One message from `seat`'s session bus: a call to `org.a11y.Bus`, answered at once, or the
    /// reply to Yuna's asking for that name.
    fn handle_session_message(&mut self, seat: SeatId, message: Message, outcome: &mut Outcome) {
        let Some(bus) = self.buses.session.get_mut(&seat) else {
            return;
        };
        match message.kind {
            Kind::MethodCall => {
                if let Some(reply) = session::answer(&message, &bus.accessibility_address) {
                    send(&mut bus.daemon, reply);
                }
            }
            Kind::MethodReturn | Kind::Error => {
                let Some((serial, pending)) = answered_call(&mut bus.daemon.pending, &message)
                else {
                    return;
                };
                self.take_reply(seat, BusKind::Session, serial, pending, &message, outcome);
            }
            Kind::Signal => {}
        }
    }

    /// A reply to Yuna's call `serial` on `seat`'s bus of `kind`.
    fn take_reply(
        &mut self,
        seat: SeatId,
        kind: BusKind,
        serial: u32,
        pending: Pending,
        reply: &Message,
        outcome: &mut Outcome,
    ) {
        match pending {
            Pending::Name => self.take_name(seat, kind, reply, outcome),
            Pending::Match => {
                if reply.kind == Kind::Error {
                    tracing::warn!(error = %reply.error_text(), "the bus refused Yuna's match rule");
                }
            }
            Pending::Process(name) => {
                let Some(bus) = self.buses.accessibility.get_mut(&seat) else {
                    return;
                };
                let pid = reply
                    .body::<u32>("u")
                    .ok()
                    .and_then(|pid| i32::try_from(pid).ok());
                if pid.is_none() {
                    tracing::warn!(%name, error = %reply.error_text(), "an application's process is unknown");
                }
                bus.registry.set_pid(&name, pid);
            }
            Pending::Walk {
                call,
                walk,
                app,
                bus_name,
                node,
                query,
                ..
            } => {
                if let Some(bus) = self.buses.accessibility.get_mut(&seat) {
                    bus.flights.answered(&bus_name);
                }
                deliver(&mut self.calls, (call, walk), app, node, query, reply);
            }
            // Its reply says nothing Yuna keeps; the bus answers for a program that left. An
            // error, the program's or the bus's, woke nothing: no note says it did.
            Pending::Wake(name) => {
                if reply.kind == Kind::Error
                    && let Some(bus) = self.buses.accessibility.get_mut(&seat)
                {
                    bus.registry.not_woken(&name);
                }
            }
            Pending::Stuck(app) => {
                if let Some(bus) = self.buses.accessibility.get_mut(&seat) {
                    bus.flights.stuck_answered(&app, serial);
                }
            }
        }
    }

    /// The reply to Yuna's asking for its name on `seat`'s bus of `kind`: the bus is ready once
    /// the name is Yuna's, else ended.
    fn take_name(&mut self, seat: SeatId, kind: BusKind, reply: &Message, outcome: &mut Outcome) {
        let Some(daemon) = self.buses.get_mut(seat, kind) else {
            return;
        };
        match reply.body::<u32>("u") {
            // DBUS_REQUEST_NAME_REPLY_PRIMARY_OWNER.
            Ok(1) => {
                if let Stage::Connecting(_) = daemon.stage {
                    let Stage::Connecting(link) =
                        std::mem::replace(&mut daemon.stage, Stage::Ending)
                    else {
                        return;
                    };
                    daemon.stage = Stage::Ready(link);
                    if let Some(timer) = daemon.start_timer.take() {
                        self.handle.remove(timer);
                    }
                    tracing::info!(seat = seat.0, "the seat's {} is ready", kind.words());
                    outcome.ready.push(seat);
                }
            }
            _ => {
                let reason = format!(
                    "Yuna could not own {} on the seat's {}: {}",
                    kind.name(),
                    kind.words(),
                    if reply.kind == Kind::Error {
                        reply.error_text()
                    } else {
                        "another process owns it".to_owned()
                    }
                );
                self.end_bus(seat, kind, reason);
            }
        }
    }

    /// Kills `seat`'s daemon of `kind` for `reason`: its end, through its pidfd, forgets the bus.
    fn end_bus(&mut self, seat: SeatId, kind: BusKind, reason: String) {
        let Some(daemon) = self.buses.get_mut(seat, kind) else {
            return;
        };
        tracing::warn!(seat = seat.0, %reason, "the seat's {} is ended", kind.words());
        kill(&daemon.pidfd);
        if daemon.failure.is_none() {
            daemon.failure = Some(reason);
        }
        let stage = std::mem::replace(&mut daemon.stage, Stage::Ending);
        match stage {
            Stage::Starting { source, .. } => self.handle.remove(source),
            Stage::Connecting(link) | Stage::Ready(link) => {
                self.handle.remove(link.readable);
                self.handle.remove(link.writable);
            }
            Stage::Ending => {}
        }
    }

    /// `seat`'s daemon of `kind` ended: its bus is forgotten, its socket removed, and, for the
    /// accessibility bus, its calls failed. The other bus stays.
    fn bus_ended(&mut self, seat: SeatId, kind: BusKind, end: End, outcome: &mut Outcome) {
        let Some(daemon) = self.buses.remove(seat, kind) else {
            return;
        };
        self.drop_sources(&daemon);
        bus::remove_socket(&daemon.files);
        let end = match (end, daemon.reaped) {
            (End::Unknown, Some(reaped)) => reaped,
            (end, _) => end,
        };
        let how = match end {
            End::Exited(code) => format!("{DAEMON} exited with status {code}"),
            End::Killed(signal) => format!("{DAEMON} was killed by signal {signal}"),
            End::Unknown => format!("{DAEMON} ended"),
        };
        let reason = match &daemon.failure {
            Some(failure) => format!(
                "{failure} ({how}); its log is {}",
                daemon.files.log.display()
            ),
            None => format!(
                "the seat's {} ended: {how}; its log is {}. The next program started with \
                 `accessibility: true` starts another",
                kind.words(),
                daemon.files.log.display()
            ),
        };
        tracing::warn!(seat = seat.0, %reason, "the seat's {} is gone", kind.words());
        if kind == BusKind::Accessibility {
            outcome.answers.extend(self.fail_calls(seat, &reason));
        }
        outcome.ended.push((seat, reason));
    }

    /// Writes what waits on `seat`'s connection to its bus of `kind`, and watches it for writing
    /// while some is left.
    fn flush(&mut self, seat: SeatId, kind: BusKind) {
        let Some(daemon) = self.buses.get_mut(seat, kind) else {
            return;
        };
        let (Stage::Connecting(link) | Stage::Ready(link)) = &mut daemon.stage else {
            return;
        };
        if let Err(error) = link.connection.flush() {
            let reason = format!("Yuna's connection to the {} ended: {error}", kind.words());
            self.end_bus(seat, kind, reason);
            return;
        }
        let wants = link.connection.wants_write();
        if wants != link.writable_on {
            let changed = if wants {
                self.handle.enable(&link.writable)
            } else {
                self.handle.disable(&link.writable)
            };
            if changed.is_ok() {
                link.writable_on = wants;
            }
        }
    }

    /// Moves each call on: its walk started, ended at its deadline, or ended and answered or
    /// followed by a wait; a wait ended.
    fn advance_calls(&mut self, compositor: &Compositor, outcome: &mut Outcome) {
        let now = Instant::now();
        let mut windows: Option<(Vec<WindowDescription>, Vec<OutputDescription>)> = None;
        let mut index = 0;
        while index < self.calls.len() {
            let seat = self.calls[index].seat;
            // Its own seat's drawing alone says its trees may have changed.
            let commits = compositor.seat_commits(seat);
            let bus = self.buses.accessibility.get(&seat);
            let has_bus = bus.is_some();
            let ready = matches!(bus.map(|bus| &bus.daemon.stage), Some(Stage::Ready(_)));
            let generation = bus.map_or(0, |bus| bus.registry.generation());
            let call = &mut self.calls[index];
            let wait_over = call.wait_until.is_some_and(|until| now >= until);
            let answer = if let Some(under_way) = &mut call.walk {
                if !under_way.walk.is_done() && now >= under_way.started + APP_DEADLINE {
                    under_way.walk.cut_at_deadline();
                }
                // A first walk always ends; a later one is cut by the wait's end.
                if wait_over && call.last_end.is_some() {
                    under_way.walk.cut_at_wait();
                }
                let ended = under_way.walk.is_done();
                if ended && let Some(under_way) = call.walk.take() {
                    if let Some(bus) = self.buses.accessibility.get_mut(&seat) {
                        leave_behind(bus, call.key, under_way.serial, now);
                    }
                    let walk = under_way.walk;
                    call.last_end = Some(now);
                    let (described, outputs) = windows.get_or_insert_with(|| {
                        (compositor.windows(), compositor.output_descriptions())
                    });
                    let frames = compositor.window_frames(seat);
                    // An arrangement waits for an output, with none: it shows nothing then.
                    let arranging = compositor.arrangement_pending() && !outputs.is_empty();
                    let found = call_result(call, &walk, described, outputs, &frames, arranging);
                    if found.matched || call.wait_until.is_none() {
                        Some(ToolResult::done(found.value))
                    } else if wait_over {
                        // A walk the wait's end cut holds part of a tree: the last whole walk's
                        // answer, when there was one, says more.
                        let cut = walk.apps.iter().any(|app| app.waited_out);
                        let mut value = match call.last_found.take() {
                            Some(last) if cut => last,
                            _ => found.value,
                        };
                        value["timed_out"] = json!(true);
                        Some(ToolResult::done(value))
                    } else {
                        call.last_found = Some(found.value);
                        None
                    }
                } else {
                    None
                }
            } else if !ready {
                wait_over.then(|| ToolResult::failed(no_bus_message(seat, has_bus)))
            } else if wait_over && call.last_end.is_some() {
                let registry = &self.buses.accessibility[&seat].registry;
                Some(timed_out_result(call, registry))
            } else {
                let due = match call.last_end {
                    None => true,
                    Some(ended) => {
                        let changed = call.seen != (commits, generation);
                        (changed && now >= ended + REWALK_AFTER) || now >= ended + REWALK_INTERVAL
                    }
                };
                if due {
                    // An application not answering is asked nothing; the others share their
                    // room with the calls earlier walks left waiting on them (`flights.rs`).
                    let bus = &self.buses.accessibility[&seat];
                    let apps: Vec<(registry::App, Room)> = bus
                        .registry
                        .apps()
                        .iter()
                        .filter(|app| !app.pid_asked)
                        .filter(|app| call.pid.is_none_or(|pid| app.pid == Some(pid)))
                        .map(|app| (app.clone(), bus.flights.room(&app.bus_name, now)))
                        .collect();
                    let walk = Walk::new(apps, call.filter.clone(), call.max_nodes);
                    let done = walk.is_done();
                    call.walk = Some(UnderWay {
                        serial: self.next_walk,
                        walk,
                        started: now,
                    });
                    self.next_walk += 1;
                    call.seen = (commits, generation);
                    if done {
                        // Nothing to walk, no application on the bus or none answering: it ends
                        // in this round, looked at again now rather than at its deadline.
                        continue;
                    }
                }
                None
            };
            match answer {
                Some(result) => {
                    let call = self.calls.remove(index);
                    if let Some((token, _)) = call.timer {
                        self.handle.remove(token);
                    }
                    outcome.answers.push(Answer {
                        id: call.id,
                        revision: call.revision,
                        reserved: call.reserved,
                        result,
                    });
                }
                None => {
                    let changed = self.calls[index].seen != (commits, generation);
                    self.arm_timer(index, now, changed);
                    index += 1;
                }
            }
        }
    }

    /// Arms call `index`'s one timer at the next time it has to act: its walk's deadline while
    /// it walks; else its next walk, sooner when its trees may have `changed`; its wait's end.
    fn arm_timer(&mut self, index: usize, now: Instant, changed: bool) {
        let call = &self.calls[index];
        // A first walk always ends, its wait's end aside; every time here is still to come, or
        // this round would have acted on it.
        let wait = call
            .wait_until
            .filter(|_| call.last_end.is_some() || call.walk.is_none());
        let next = match (&call.walk, call.last_end) {
            (Some(under_way), _) => Some(under_way.started + APP_DEADLINE),
            (None, Some(ended)) if changed => Some((ended + REWALK_AFTER).max(now)),
            (None, Some(ended)) => Some(ended + REWALK_INTERVAL),
            (None, None) => None,
        };
        let next = match (next, wait) {
            (Some(next), Some(wait)) => Some(next.min(wait)),
            (next, wait) => next.or(wait),
        };
        if call.timer.map(|(_, at)| at) == next {
            return;
        }
        if let Some((token, _)) = call.timer {
            self.handle.remove(token);
        }
        let (key, seat) = (call.key, call.seat);
        let timer = next.and_then(|at| {
            let notes = self.notes.clone();
            insert_source(
                &self.handle,
                Wake::of_seat(Source::AccessibilityCall, seat),
                Timer::from_deadline(at),
                move |_, _, _| {
                    notes.borrow_mut().calls.push(key);
                    TimeoutAction::Drop
                },
            )
            .ok()
            .map(|token| (token, at))
        });
        self.calls[index].timer = timer;
    }

    /// Sends the walks' calls of `seat`, while the bus and each application have room: one call
    /// of each walk's each application in turn, so that walks of one application share its room
    /// rather than the first taking it all.
    fn send_walks(&mut self, seat: SeatId) {
        let Some(bus) = self.buses.accessibility.get_mut(&seat) else {
            return;
        };
        if !matches!(bus.daemon.stage, Stage::Ready(_)) {
            return;
        }
        let mut progress = true;
        while progress {
            progress = false;
            for call in self.calls.iter_mut().filter(|call| call.seat == seat) {
                let Some(UnderWay {
                    serial: walk_serial,
                    walk,
                    ..
                }) = &mut call.walk
                else {
                    continue;
                };
                for app in 0..walk.apps.len() {
                    if !bus.flights.has_room(&walk.apps[app].app.bus_name) {
                        continue;
                    }
                    let Some((node, query, message)) = walk.next_call(app) else {
                        continue;
                    };
                    progress = true;
                    let bus_name = walk.apps[app].app.bus_name.clone();
                    match send(&mut bus.daemon, message) {
                        Some(serial) => {
                            bus.flights.sent(&bus_name);
                            bus.daemon.pending.insert(
                                serial,
                                Pending::Walk {
                                    call: call.key,
                                    walk: *walk_serial,
                                    app,
                                    bus_name,
                                    node,
                                    query,
                                    sent: Instant::now(),
                                },
                            );
                        }
                        None => walk.take_unsent(app, node, query),
                    }
                }
            }
        }
    }
}

/// The connection that `signal` says left the bus: `NameOwnerChanged` with no new owner, from the
/// bus itself alone, whose name the bus sets as its sender. Any program may send Yuna a signal of
/// that name; one from a program would make Yuna forget another program's application.
fn name_left(signal: &Message) -> Option<String> {
    let from_bus = signal.sender.as_deref() == Some(BUS_NAME)
        && signal.interface.as_deref() == Some(BUS_INTERFACE)
        && signal.member.as_deref() == Some("NameOwnerChanged");
    if !from_bus {
        return None;
    }
    let (name, _old, new) = signal.body::<(String, String, String)>("sss").ok()?;
    new.is_empty().then_some(name)
}

/// Sends `message` on `daemon`'s connection; none when it cannot be, which the caller treats as
/// the call's failure.
fn send(daemon: &mut Daemon, message: Message) -> Option<u32> {
    let (Stage::Connecting(link) | Stage::Ready(link)) = &mut daemon.stage else {
        return None;
    };
    match link.connection.send(message) {
        Ok(serial) => Some(serial),
        Err(error) => {
            tracing::warn!(%error, "a message to the seat's {} is dropped", daemon.kind.words());
            None
        }
    }
}

/// Asks the root of the application `name` just embedded on `bus` its attributes, once, as Orca
/// does: Chromium turns its web content on for the whole program at an AT-SPI client's first
/// `GetAttributes`, its windows opened later included
/// (`ax_platform_node_auralinux.cc`, ADR-0196). Every toolkit is asked, its toolkit not yet
/// known: the others answer and change nothing. A program that never answers keeps the call
/// waiting until it leaves the bus, which then answers; it is asked no second one meanwhile, so
/// that the calls Yuna waits on stay within the bus's bound ([`bus::MAX_REPLIES`]).
fn wake(bus: &mut AccessibilityBus, name: &str) {
    let waiting = bus
        .daemon
        .pending
        .values()
        .any(|pending| matches!(pending, Pending::Wake(woken) if woken == name));
    if waiting {
        return;
    }
    let Some(root) = bus
        .registry
        .apps()
        .iter()
        .find(|app| app.bus_name == name)
        .map(|app| app.root.clone())
    else {
        return;
    };
    let call = Message::method_call(name, &root, ACCESSIBLE, "GetAttributes", Body::empty());
    if let Some(serial) = send(&mut bus.daemon, call) {
        bus.daemon
            .pending
            .insert(serial, Pending::Wake(name.to_owned()));
        bus.registry.woken(name, Instant::now());
    }
}

/// Leaves the calls of walk `serial` of call `key` that still wait for a reply on `bus` to their
/// applications, as stuck calls: the walk ended at `ended`, cut at its deadline or its wait's end,
/// or dropped with its call, and no longer waits for them ([`Flights::leave_behind`]).
fn leave_behind(bus: &mut AccessibilityBus, key: u64, serial: u64, ended: Instant) {
    for (&message, pending) in bus.daemon.pending.iter_mut() {
        let Pending::Walk {
            call,
            walk: walk_serial,
            bus_name,
            sent,
            ..
        } = pending
        else {
            continue;
        };
        if *call != key || *walk_serial != serial {
            continue;
        }
        bus.flights.leave_behind(bus_name, message, *sent, ended);
        *pending = Pending::Stuck(std::mem::take(bus_name));
    }
}

/// Gives `reply`, to a call of walk `walk` of call `key` (`(key, walk)`), to that walk: a reply
/// of a walk that ended, cut at its deadline or at its wait's end, is dropped, its call gone or a
/// later walk under way. Returns whether the walk took it.
fn deliver(
    calls: &mut [TreeCall],
    (key, walk): (u64, u64),
    app: usize,
    node: usize,
    query: Query,
    reply: &Message,
) -> bool {
    let Some(under_way) = calls
        .iter_mut()
        .find(|call| call.key == key)
        .and_then(|call| call.walk.as_mut())
        .filter(|under_way| under_way.serial == walk)
    else {
        return false;
    };
    under_way.walk.take_reply(app, node, query, reply);
    true
}

/// What a call's walk found, as the tool tells it.
struct Found {
    value: Value,
    matched: bool,
}

/// The result of `call`'s `walk`: the nodes that match, each with its window, its rectangle on
/// its output, and its application; and each application walked. Its text block stays within
/// [`MAX_TEXT_REPLY`](super::tools::MAX_TEXT_REPLY) ([`TextBudget`]): the applications are given
/// first, then the nodes in the room left, each list stopping before the record that would pass
/// it, with `more` true then and `left_out_apps` the applications left out, when some are. At
/// their worst, 256 nodes whose name and description are 1,000 control characters each cost some
/// 3.6 MB in the line, and 128 applications, each with a name, a toolkit and a failure of 1,000
/// control characters and its process's 10,000 windows, some 29.6 MB (`tests.rs`). `matched`
/// says whether a node matched, given or not, placed or never placeable ([`NoRect::Lasting`]),
/// so that a call that waits ends once one does (ADR-0197). `arranging` says that an arrangement
/// is pending, which shows a window just mapped at the next refresh.
fn call_result(
    call: &TreeCall,
    walk: &Walk,
    windows: &[WindowDescription],
    outputs: &[OutputDescription],
    frames: &[WindowFrame],
    arranging: bool,
) -> Found {
    let seat_windows: Vec<&WindowDescription> = windows
        .iter()
        .filter(|window| window.seat == call.seat)
        .collect();
    let windows_of = |pid: Option<i32>| -> Vec<&WindowDescription> {
        seat_windows
            .iter()
            .copied()
            .filter(|window| pid.is_some() && window.pid == pid)
            .collect()
    };
    let describe_app = |app: &AppWalk| {
        let status = if let Some(failure) = &app.failed {
            format!("failed: {failure}")
        } else if let Some(owed) = app.not_answering {
            not_answering_status(owed)
        } else if app.timed_out {
            format!("no answer within {} s", APP_DEADLINE.as_secs())
        } else if app.waited_out || !app.is_done() {
            // Not done when its result is made: only the wait's end cuts a walk so.
            "cut at the wait's end".to_owned()
        } else if app.cut {
            "cut at max_nodes".to_owned()
        } else {
            "complete".to_owned()
        };
        let mut described = json!({
            "pid": app.app.pid,
            "name": app.nodes.first().and_then(|root| root.name.as_deref()).map(clipped),
            "toolkit": app.toolkit,
            "windows": windows_of(app.app.pid).iter().map(|window| window.id.0).collect::<Vec<u64>>(),
            "nodes_visited": app.nodes.len(),
            "status": status,
        });
        if let Some(note) = wake_note(app) {
            described["note"] = json!(note);
        }
        described
    };
    // The result with no application and no node, `more` and the count left out at their
    // widest: what each record adds to. The applications go first: each says how its walk went,
    // which tells whether its nodes are all there.
    let mut budget = TextBudget::new(text_block_cost(&json!({
        "nodes": [], "more": false, "apps": [], "left_out_apps": u64::MAX, "timed_out": true
    })));
    let (apps, left_out_apps) = budget.take_list(walk.apps.iter().map(describe_app));
    let mut nodes = Vec::new();
    let mut matched = false;
    let mut nodes_cut = false;
    for (app_index, node_index) in walk.matches() {
        let app = &walk.apps[app_index];
        let node = &app.nodes[node_index];
        let candidates = windows_of(app.app.pid);
        let found_window = match candidates.as_slice() {
            [only] => Ok(*only),
            [] => Err(NoRect::Passing(NO_WINDOW.to_owned())),
            several => {
                // A window without a title is one whose node has no name; a title several
                // windows share names none of them. Cut as a description cuts its title.
                let name = walk
                    .window_node(app_index, node_index)
                    .and_then(|window_node| window_node.name.as_deref())
                    .unwrap_or_default();
                let title = cut(name);
                let titled: Vec<&WindowDescription> = several
                    .iter()
                    .copied()
                    .filter(|window| window.title.as_deref().unwrap_or_default() == title)
                    .collect();
                match titled.as_slice() {
                    [only] => Ok(*only),
                    _ => Err(NoRect::Passing(format!(
                        "no window: its program has {} windows on the seat, and not one alone is \
                         titled as its window's node is named",
                        several.len()
                    ))),
                }
            }
        };
        let window = found_window.as_ref().ok().copied();
        if call.window.is_some() && window.map(|window| window.id) != call.window {
            continue;
        }
        let rect = if node.depth == 0 {
            Err(NoRect::Lasting(APPLICATION_ROOT.to_owned()))
        } else {
            found_window.and_then(|window| {
                let place = Place {
                    outputs,
                    frames,
                    arranging,
                };
                window_rect(walk, (app_index, node_index), window, &place)
            })
        };
        matched |= !matches!(rect, Err(NoRect::Passing(_)));
        // Past the cut, the matches are still weighed for `matched`, and not given.
        if nodes_cut {
            continue;
        }
        let mut described = json!({
            "window": window.map(|window| window.id.0),
            "app": app.app.pid,
            "role": node.role.map(names::role_name),
            "name": node.name.as_deref().map(clipped),
            "description": node.description.as_deref().map(clipped),
            "states": node.states.as_deref().map(names::state_names).unwrap_or_default(),
            "rect": rect.as_ref().ok(),
            "output": window.and_then(|window| window.output).map(|output: OutputId| output.0),
        });
        if let Err(NoRect::Lasting(why) | NoRect::Passing(why)) = rect {
            described["no_rect"] = json!(why);
        }
        let comma = usize::from(!nodes.is_empty());
        if !budget.take(text_block_cost(&described) + comma) {
            nodes_cut = true;
            continue;
        }
        nodes.push(described);
    }
    let more = walk.has_more() || nodes_cut || left_out_apps > 0;
    let mut value = json!({ "nodes": nodes, "more": more, "apps": apps });
    if left_out_apps > 0 {
        value["left_out_apps"] = json!(left_out_apps);
    }
    Found { value, matched }
}

/// Why a node has no rectangle, as the agent is told it in `no_rect`, and whether a later walk
/// may give it one: a call that waits goes on while its matches' reasons may pass
/// ([ADR-0197](../../../../../docs/adr/0197-accessibilitys-waits-a-node-placed-or-never-placeable.md)).
#[derive(Debug, Clone, PartialEq)]
enum NoRect {
    /// No later walk gives it one: an application's root, a node its toolkit gives no area or
    /// whose extents it refused, a window minimised or hidden.
    Lasting(String),
    /// A later walk may: no window yet, a window not yet shown, extents not yet answered, units
    /// unknown while a window settles, or other reasons that may or may not pass.
    Passing(String),
}

/// Why a node has no rectangle when its toolkit gives it no area: a container without bounds of
/// its own, egui's for one.
const NO_EXTENTS: &str = "no extents: its toolkit gives it no area";

/// Why a node has no rectangle while its extents were asked and not answered: its walk was cut.
const EXTENTS_UNANSWERED: &str = "no extents yet: its toolkit has not answered";

/// Why a node has no rectangle when its window is minimised.
const MINIMISED: &str = "its window is minimised";

/// Why a node has no rectangle when its window is on no output, none arranged anew.
const HIDDEN: &str = "its window is hidden: on no output";

/// Why a node has no rectangle when its window is about to be shown: arranged at the next
/// refresh, or told visible and not yet slid into view.
const NOT_SHOWN_YET: &str = "its window is not shown yet";

/// How long after Yuna woke a Chromium program a walk says so: its pages' nodes come about a
/// second after the wake.
const WAKE_NOTE_FOR: Duration = Duration::from_secs(2);

/// What a walk of `app` says of its wake, when it is a Chromium program Yuna woke less than
/// [`WAKE_NOTE_FOR`] ago: that its pages' nodes may not be there yet.
fn wake_note(app: &AppWalk) -> Option<String> {
    if app.toolkit.as_deref() != Some(reader::CHROMIUM) {
        return None;
    }
    let since = app.app.woken_at?.elapsed();
    (since < WAKE_NOTE_FOR).then(|| {
        format!(
            "Yuna turned its web content on {} ms ago: its pages' nodes come about a second \
             after; walk again, or give wait_ms",
            since.as_millis()
        )
    })
}

/// Why an application's root, which is in no window, has no rectangle.
const APPLICATION_ROOT: &str = "an application's root is in no window";

/// Why a node has no rectangle when its program has no window on the seat.
const NO_WINDOW: &str = "no window: its program has none on the seat";

/// What places a node on its output beside its walk: the outputs, the windows' frames, and
/// whether an arrangement is pending, which shows a window just mapped at the next refresh.
struct Place<'a> {
    outputs: &'a [OutputDescription],
    frames: &'a [WindowFrame],
    arranging: bool,
}

/// The rectangle of node `node`, `(application, node)` of `walk`, on the output of `window`, its
/// window, in the output's logical units from its corner: where `window` is drawn, plus where its
/// toolkit puts the node in it, in units found from its window's node and its frame in `frames`
/// (`placement.rs`). Why it has none otherwise, as the agent is told it.
fn window_rect(
    walk: &Walk,
    (app, node): (usize, usize),
    window: &WindowDescription,
    place: &Place<'_>,
) -> Result<Value, NoRect> {
    let output = place
        .outputs
        .iter()
        .find(|output| Some(output.id) == window.output);
    let (Some(drawn), Some(output)) = (window.rect, output) else {
        return Err(if window.minimised {
            NoRect::Lasting(MINIMISED.to_owned())
        } else if window.output.is_none() && !place.arranging {
            NoRect::Lasting(HIDDEN.to_owned())
        } else {
            NoRect::Passing(NOT_SHOWN_YET.to_owned())
        });
    };
    let frame = place
        .frames
        .iter()
        .find(|frame| frame.id == window.id)
        .ok_or_else(|| NoRect::Passing("its window has not drawn yet".to_owned()))?;
    let nodes = &walk.apps[app].nodes;
    let entry = &nodes[node];
    let extents = match (entry.extents, &entry.extents_refused) {
        // AccessKit answers (-1, -1, -1, -1) for a node without bounds.
        (Some((_, _, width, height)), _) if width <= 0 || height <= 0 => {
            return Err(NoRect::Lasting(NO_EXTENTS.to_owned()));
        }
        (Some(extents), _) => extents,
        (None, Some(why)) => {
            return Err(NoRect::Lasting(format!(
                "no extents: its toolkit refused them: {why}"
            )));
        }
        (None, None) => return Err(NoRect::Passing(EXTENTS_UNANSWERED.to_owned())),
    };
    let window_node = walk
        .window_node(app, node)
        .and_then(|window| window.extents);
    let units = placement::window_units(window_node, frame).map_err(NoRect::Passing)?;
    let documents = document_scales(nodes, node, frame.client_scale).map_err(NoRect::Passing)?;
    let placed = placement::place(extents, documents, units);
    Ok(json!({
        "x": drawn.x - output.rect.x + placed.x,
        "y": drawn.y - output.rect.y + placed.y,
        "width": placed.width,
        "height": placed.height,
    }))
}

/// The scale of the web documents node `node` of `nodes` is in, itself included, against the
/// units of its window: each document's against its parent's, multiplied; 1 outside any.
fn document_scales(nodes: &[reader::Node], node: usize, client_scale: f64) -> Result<f64, String> {
    let mut scale = 1.0;
    let mut at = Some(node);
    while let Some(index) = at {
        let entry = &nodes[index];
        if entry.role == Some(names::DOCUMENT_WEB) {
            let holder = entry.parent.and_then(|parent| nodes[parent].extents);
            scale *= placement::document_scale(entry.extents, holder, client_scale)?;
        }
        at = entry.parent;
    }
    Ok(scale)
}

/// The status of an application a walk did not ask, not answering: `owed` calls of earlier walks
/// still wait for its reply.
fn not_answering_status(owed: usize) -> String {
    format!(
        "not answering: {owed} calls of an earlier walk still wait for its reply, so it was not \
         asked again; it is walked once it answers"
    )
}

/// What a call whose wait ended between two walks answers: its plain failure when the process it
/// names never joined the bus, else what its last walk found, or nothing, timed out.
fn timed_out_result(call: &mut TreeCall, registry: &Registry) -> ToolResult {
    if let Some(pid) = call.pid
        && !registry.apps().iter().any(|app| app.pid == Some(pid))
    {
        return ToolResult::failed(not_on_bus_message(call.seat, pid, call.window));
    }
    let mut found = call
        .last_found
        .take()
        .unwrap_or_else(|| json!({ "nodes": [], "more": false, "apps": [] }));
    found["timed_out"] = json!(true);
    ToolResult::done(found)
}

/// `text` cut at [`MAX_TEXT`] characters.
fn clipped(text: &str) -> String {
    match text.char_indices().nth(MAX_TEXT) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// What a call on a seat without a bus ready is told.
fn no_bus_message(seat: SeatId, starting: bool) -> String {
    if starting {
        format!(
            "seat {}'s accessibility bus is starting: wait for the program started with \
             `accessibility: true`, or give wait_ms",
            seat.0
        )
    } else {
        format!(
            "seat {} has no accessibility bus: no program was started on it with `spawn start` \
             and `accessibility: true`",
            seat.0
        )
    }
}

/// What a call naming a process not on the seat's bus is told.
fn not_on_bus_message(seat: SeatId, pid: i32, window: Option<WindowId>) -> String {
    let what = match window {
        Some(window) => format!("window {}'s process, {pid},", window.0),
        None => format!("process {pid}"),
    };
    format!(
        "{what} is not on seat {}'s accessibility bus: only programs started with `spawn start` \
         and `accessibility: true` are, once their toolkit has joined it; start it so, or give \
         wait_ms while it starts. A program started so before the seat's accessibility bus ended \
         and started again stays off the new one: start it again",
        seat.0
    )
}

#[cfg(test)]
mod tests;
