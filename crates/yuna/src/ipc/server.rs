//! The IPC socket's server: `yuna-N`, beside its seat's Wayland socket `wayland-N` in
//! `XDG_RUNTIME_DIR`, and the connections of the programs that ask
//! ([ADR-0184](../../../../docs/adr/0184-the-ipcs-socket-one-per-seat-the-users-alone-its-bounds-mcps.md)).
//!
//! **Where it runs.** On the state thread, in the compositor's event loop. The socket and each
//! connection are sources, inserted through the rest auditor as `ipc_socket`, that only note
//! what came; between the loop's rounds, [`Server::serve`] accepts, reads, answers through the
//! [`Compositor`]'s interface, as MCP's server does, and writes. A request is answered in the
//! round that reads it; a command's changes reach the clients at the end of that round. At rest
//! nothing wakes: a connection that sends nothing has no timer, and is never polled.
//!
//! **Who may connect.** The socket file is the user's alone, mode 0600. Each connection's peer is
//! checked by its credentials (`SO_PEERCRED`): another user's, root's included, is closed at once
//! ([`accepts_peer`]). Its pid is recorded and logged at debug, the start of a client's identity
//! (ADR-0082 item 15): none for a program outside Yuna's PID namespace, which is served all the
//! same. Each connection is a caller of the socket's seat: on an agent's seat, it reaches that
//! seat alone.
//!
//! **Bounds**, MCP's framing and backpressure
//! ([`lines`](super::lines)):
//! - a line is [`MAX_LINE`](super::MAX_LINE), 1 MiB, at most: past it, an `error` line, then the
//!   connection is closed;
//! - a connection holds at most one reply beyond what its socket takes: while it waits, nothing
//!   more of the connection is read, and the lines it sent already wait their turn. A reply is a
//!   page of 1,024 windows at most, about 460 KB, 10 MB at the very worst
//!   ([`MAX_WINDOWS_PER_PAGE`](super::MAX_WINDOWS_PER_PAGE));
//! - [`MAX_CONNECTIONS`] connections at once: one more is told `too_many_connections`, then
//!   closed. A connection holds a line being read, up to 1 MiB, the lines of one read, 64 KiB at
//!   most, and one reply: some 11 MB at the very worst, 700 MB for all of them; a few KiB in
//!   practice.
//!
//! A client that sends what cannot be read is told why and served on; one whose input ends inside
//! a line is told so, `malformed`, after the lines before it, then closed; one that breaks its
//! connection is closed alone. Nothing a client sends ends another connection or Yuna
//! ([ADR-0080](../../../../docs/adr/0080-what-survives-a-failure-and-yunas-own-panics.md)).
//!
//! **Its file.** [`Server::listen`] is called once the seat's Wayland socket is bound, so that
//! this Yuna holds `wayland-N.lock`: a socket file a killed Yuna left at `yuna-N` is then its to
//! remove. Any other file there is left, and the socket refused: `yuna --headless` stops, saying
//! why. The file is removed when the server is dropped; a Yuna that panics leaves it, as it
//! leaves its Wayland socket, for the next one.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use calloop::generic::Generic;
use calloop::timer::{TimeoutAction, Timer};
use calloop::{Interest, LoopHandle, Mode, PostAction, RegistrationToken};
use rustix::io::Errno;
use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType};
use serde_json::Value;
use yuna_ipc::{Caller, Command, Done, Refusal};
use yuna_types::{OutputId, SeatId, WindowId};

use super::lines::{LineReader, LineTooLong, OutputQueue};
use super::shapes::{self, Asked, ErrorReason, Read, Unreadable};
use crate::Error;
use crate::compositor::{Compositor, SOCKET_PAUSE};
use crate::rest::{Source, Wake, insert_source};
use crate::state::State;

/// How many connections the socket serves at once: 64, as many as MCP's calls that may wait. A
/// script asks one request at a time; a few tools watching beside it stay far under it. Past it,
/// a connection is told `too_many_connections` and closed.
pub const MAX_CONNECTIONS: usize = 64;

/// The variable that, in a debug build, gives the protocol revision `version` answers in place of
/// [`PROTOCOL`](super::PROTOCOL): what the test of a `yuna msg` newer than its Yuna uses. It is
/// read when the socket listens; a value that is not a number is none. A release build has
/// neither the variable nor the change.
#[cfg(debug_assertions)]
pub const PROTOCOL_VARIABLE: &str = "YUNA_IPC_PROTOCOL";

/// How much of a connection is read at a time.
const READ_SIZE: usize = 64 * 1024;

/// What the sources noted during a round, read after it.
#[derive(Debug, Default)]
struct Noted {
    /// The socket has a connection to accept.
    listener: bool,
    /// The socket's pause after a failed `accept` ended.
    resumed: bool,
    /// The connections, by key, that can be read or written.
    ready: Vec<u64>,
}

/// What a source notes when its descriptor is ready.
#[derive(Debug, Clone, Copy)]
enum Ready {
    /// The socket has a connection to accept.
    Listener,
    /// The connection of this key can be read or written.
    Connection(u64),
}

/// One program's connection.
#[derive(Debug)]
struct Connection {
    /// Its number, never reused, which its sources note.
    key: u64,
    stream: OwnedFd,
    /// Its peer's process, as the kernel gave it when it connected: none outside Yuna's PID
    /// namespace.
    pid: Option<i32>,
    /// The source that wakes the loop when it can be read: there while its requests are read.
    read_source: Option<RegistrationToken>,
    /// The source that wakes the loop when it can take more: there while a reply waits.
    write_source: Option<RegistrationToken>,
    reader: LineReader,
    /// Its lines read and not yet answered, while a reply waits.
    lines: VecDeque<Vec<u8>>,
    /// Its reply waiting, one at most beyond what its socket took.
    queue: OutputQueue,
    /// Its peer closed its side, or it failed: what was read is answered, then it closes.
    input_ended: bool,
    /// Its input ended inside a line: told so once its lines are answered.
    input_cut: bool,
}

/// Whether a connection stays open after it was served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Served {
    Open,
    Close,
}

/// The IPC socket of one seat, and its connections.
///
/// Each source is in the loop only while it is needed, inserted and removed rather than
/// disabled: calloop unregisters a disabled source a second time when it is removed, and warns.
pub struct Server {
    seat: SeatId,
    path: PathBuf,
    handle: LoopHandle<'static, State>,
    listener: OwnedFd,
    /// The socket's source: none while it pauses after a failed `accept`.
    listener_source: Option<RegistrationToken>,
    connections: Vec<Connection>,
    next_key: u64,
    noted: Rc<RefCell<Noted>>,
    /// The user Yuna runs as, whose connections alone are served.
    uid: u32,
    /// The revision `version` answers: [`PROTOCOL`](super::PROTOCOL), or in a debug build
    /// [`PROTOCOL_VARIABLE`]'s.
    protocol: u32,
    read_buffer: Vec<u8>,
}

impl Server {
    /// Listens for `seat` on `yuna-N` in `runtime_dir`, `XDG_RUNTIME_DIR`, beside
    /// `wayland_socket`, its Wayland socket's name, `wayland-N`, which the compositor has bound
    /// there: so this Yuna holds its lock, and removes a socket file a killed Yuna left at
    /// `yuna-N`. Refused for another name, a folder that is not an absolute path, and when the
    /// socket cannot be made, a file that is not a socket there included, which is left as it is.
    pub fn listen(
        compositor: &Compositor,
        seat: SeatId,
        runtime_dir: &Path,
        wayland_socket: &OsStr,
    ) -> Result<Server, Error> {
        if !runtime_dir.is_absolute() {
            return Err(Error::IpcSocket(format!(
                "the runtime folder {runtime_dir:?} is not an absolute path; set XDG_RUNTIME_DIR"
            )));
        }
        let name = socket_name_beside(wayland_socket).ok_or_else(|| {
            Error::IpcSocket(format!(
                "the Wayland socket {wayland_socket:?} is not named wayland-N, so no yuna-N goes \
                 beside it"
            ))
        })?;
        let path = runtime_dir.join(name);
        remove_left_socket(&path)?;
        let listener = bind(&path)?;
        let handle = compositor.loop_handle();
        let noted = Rc::new(RefCell::new(Noted::default()));
        let listener_source = watch(
            &handle,
            seat,
            &listener,
            Interest::READ,
            &noted,
            Ready::Listener,
        )
        .inspect_err(|_| {
            let _ = fs::remove_file(&path);
        })?;
        #[cfg(debug_assertions)]
        let protocol = std::env::var(PROTOCOL_VARIABLE)
            .ok()
            .and_then(|revision| revision.parse().ok())
            .unwrap_or(super::PROTOCOL);
        #[cfg(not(debug_assertions))]
        let protocol = super::PROTOCOL;
        tracing::info!(socket = %path.display(), seat = seat.0, "the IPC socket listens");
        Ok(Server {
            seat,
            path,
            handle,
            listener,
            listener_source: Some(listener_source),
            connections: Vec::new(),
            next_key: 1,
            noted,
            uid: rustix::process::getuid().as_raw(),
            protocol,
            read_buffer: vec![0; READ_SIZE],
        })
    }

    /// The socket's path, for `YUNA_SOCKET`.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Serves what came in the round that ended, through `compositor`: accepts the connections
    /// waiting, reads each connection that can be read, answers its requests in order while its
    /// replies are taken, and writes them. Nothing is done when nothing came. A failure of one
    /// connection closes it alone; none stops Yuna.
    pub fn serve(&mut self, compositor: &mut Compositor) {
        let noted = std::mem::take(&mut *self.noted.borrow_mut());
        if noted.resumed {
            self.resume();
        }
        if noted.listener {
            self.accept();
        }
        let mut ready = noted.ready;
        ready.sort_unstable();
        ready.dedup();
        let mut commanded = false;
        for key in ready {
            let Some(index) = self.connections.iter().position(|open| open.key == key) else {
                continue;
            };
            if self.serve_connection(index, compositor, &mut commanded) == Served::Close {
                let connection = self.connections.swap_remove(index);
                tracing::debug!(
                    pid = connection.pid,
                    connection = connection.key,
                    "a connection to the IPC socket closes"
                );
                connection.remove_sources(&self.handle);
            }
        }
        // What the commands changed reaches the clients in this round.
        if commanded {
            compositor.flush();
        }
    }

    /// Accepts the connections waiting, [`MAX_CONNECTIONS`] and one at most in a round, so that
    /// a flood of them never holds the loop; the socket stays ready, and the next round takes the
    /// next. A failure other than a connection gone pauses the socket for [`SOCKET_PAUSE`]:
    /// most often out of descriptors, which a pause rather than a spin lets free.
    fn accept(&mut self) {
        for _ in 0..=MAX_CONNECTIONS {
            match rustix::net::accept_with(
                &self.listener,
                SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
            ) {
                Ok(stream) => self.admit(stream),
                Err(Errno::AGAIN) => return,
                Err(Errno::INTR | Errno::CONNABORTED) => {}
                Err(error) => {
                    tracing::warn!(%error, seat = self.seat.0, "the IPC socket pauses");
                    self.pause();
                    return;
                }
            }
        }
    }

    /// Stops listening for [`SOCKET_PAUSE`]. Without a timer, it listens again at once: better
    /// than never.
    fn pause(&mut self) {
        let noted = self.noted.clone();
        let armed = insert_source(
            &self.handle,
            Wake::of_seat(Source::SocketPause, self.seat),
            Timer::from_duration(SOCKET_PAUSE),
            move |_, _, _| {
                noted.borrow_mut().resumed = true;
                TimeoutAction::Drop
            },
        );
        if armed.is_ok()
            && let Some(source) = self.listener_source.take()
        {
            self.handle.remove(source);
        }
    }

    /// Listens again once a pause ended; pauses again when the loop refuses.
    fn resume(&mut self) {
        if self.listener_source.is_some() {
            return;
        }
        let watched = watch(
            &self.handle,
            self.seat,
            &self.listener,
            Interest::READ,
            &self.noted,
            Ready::Listener,
        );
        match watched {
            Ok(source) => self.listener_source = Some(source),
            Err(error) => {
                tracing::warn!(%error, seat = self.seat.0, "the IPC socket cannot listen again");
                self.pause();
            }
        }
    }

    /// Serves `stream`, a connection just accepted, when its peer is Yuna's user and a place is
    /// free; closes it otherwise, told why when it is the user's.
    fn admit(&mut self, stream: OwnedFd) {
        let peer = match yuna_process::peer_credentials(stream.as_fd()) {
            Ok(peer) => peer,
            Err(error) => {
                tracing::debug!(%error, "a connection to the IPC socket gave no credentials");
                return;
            }
        };
        let (pid, uid) = (peer.pid, peer.uid);
        if !accepts_peer(uid, self.uid) {
            tracing::warn!(uid, pid, "the IPC socket refuses another user's connection");
            return;
        }
        if self.connections.len() >= MAX_CONNECTIONS {
            tracing::warn!(
                pid,
                bound = MAX_CONNECTIONS,
                "the IPC socket refuses a connection past its bound"
            );
            let mut queue = OutputQueue::default();
            queue.push(&shapes::error_reply(&Unreadable {
                reason: ErrorReason::TooManyConnections,
                message: format!(
                    "Yuna serves {MAX_CONNECTIONS} connections to this socket already: close one"
                ),
            }));
            // A new socket's buffer takes a line: what it does not take is lost with it.
            let _ = queue.write_to(&stream);
            return;
        }
        let key = self.next_key;
        self.next_key += 1;
        let mut connection = Connection {
            key,
            stream,
            pid,
            read_source: None,
            write_source: None,
            reader: LineReader::default(),
            lines: VecDeque::new(),
            queue: OutputQueue::default(),
            input_ended: false,
            input_cut: false,
        };
        match connection.watch(&self.handle, self.seat, &self.noted) {
            Ok(()) => {
                tracing::debug!(
                    pid,
                    connection = key,
                    "a program connected to the IPC socket"
                );
                self.connections.push(connection);
            }
            Err(error) => {
                tracing::warn!(%error, pid, "a connection to the IPC socket fails");
                connection.remove_sources(&self.handle);
            }
        }
    }

    /// Serves connection `index`: reads it once, when nothing of it waits; answers its lines in
    /// order, then a line its input cut, writing each reply before the next, until one waits;
    /// then watches it for what it waits for. Notes in `commanded` that a command ran.
    fn serve_connection(
        &mut self,
        index: usize,
        compositor: &mut Compositor,
        commanded: &mut bool,
    ) -> Served {
        let (seat, protocol) = (self.seat, self.protocol);
        let connection = &mut self.connections[index];
        if connection.may_read()
            && connection
                .read(&mut self.read_buffer, &self.handle)
                .is_err()
        {
            connection.tell_line_too_long();
            return Served::Close;
        }
        loop {
            if connection.queue.write_to(&connection.stream).is_err() {
                return Served::Close;
            }
            if !connection.queue.is_empty() {
                break;
            }
            let reply = if let Some(line) = connection.lines.pop_front() {
                let (reply, ran) = answer(&line, seat, protocol, connection.pid, compositor);
                *commanded |= ran;
                reply
            } else if std::mem::take(&mut connection.input_cut) {
                shapes::error_reply(&Unreadable {
                    reason: ErrorReason::Malformed,
                    message: "the input ended inside a line".to_owned(),
                })
            } else {
                break;
            };
            connection.queue.push(&reply);
        }
        if connection.input_ended && connection.lines.is_empty() && connection.queue.is_empty() {
            return Served::Close;
        }
        match connection.watch(&self.handle, seat, &self.noted) {
            Ok(()) => Served::Open,
            Err(error) => {
                tracing::warn!(%error, pid = connection.pid, "a connection to the IPC socket fails");
                Served::Close
            }
        }
    }
}

impl Drop for Server {
    /// Takes its sources out of the loop, closes its connections and removes its file.
    fn drop(&mut self) {
        if let Some(source) = self.listener_source.take() {
            self.handle.remove(source);
        }
        for connection in self.connections.drain(..) {
            connection.remove_sources(&self.handle);
        }
        let _ = fs::remove_file(&self.path);
    }
}

impl Connection {
    /// Whether its requests may be read: its input open, and nothing of it waiting, neither a
    /// line read nor a reply.
    fn may_read(&self) -> bool {
        !self.input_ended && self.lines.is_empty() && self.queue.is_empty()
    }

    /// Reads what it sent, once, into its lines. At its end, or a failure, its read source goes:
    /// a socket at its end is always readable. Fails on a line past [`MAX_LINE`](super::MAX_LINE).
    fn read(
        &mut self,
        buffer: &mut [u8],
        handle: &LoopHandle<'static, State>,
    ) -> Result<(), LineTooLong> {
        match rustix::io::read(&self.stream, &mut *buffer) {
            Ok(0) => {
                if self.reader.has_partial_line() {
                    tracing::debug!(pid = self.pid, "a connection's input ends inside a line");
                    self.input_cut = true;
                }
                self.end_input(handle);
            }
            Ok(read) => {
                let mut lines = Vec::new();
                let pushed = self.reader.push(&buffer[..read], &mut lines);
                self.lines.extend(lines);
                if let Err(too_long) = pushed {
                    tracing::warn!(
                        pid = self.pid,
                        limit = super::MAX_LINE,
                        "a line to the IPC socket is too long"
                    );
                    return Err(too_long);
                }
            }
            Err(Errno::AGAIN | Errno::INTR) => {}
            Err(error) => {
                tracing::debug!(%error, pid = self.pid, "a connection to the IPC socket fails");
                self.end_input(handle);
            }
        }
        Ok(())
    }

    /// Stops reading it for good.
    fn end_input(&mut self, handle: &LoopHandle<'static, State>) {
        self.input_ended = true;
        if let Some(source) = self.read_source.take() {
            handle.remove(source);
        }
    }

    /// Tells it its line passed the bound, in one write without waiting: before closing it, the
    /// lines it sent with it left unanswered. Nothing of it waited, since it was read: its
    /// socket's buffer takes the line, unless it holds replies the peer never read.
    fn tell_line_too_long(&mut self) {
        self.lines.clear();
        self.queue.push(&shapes::error_reply(&Unreadable {
            reason: ErrorReason::LineTooLong,
            message: format!(
                "a line is {} bytes at most: the connection is closed",
                super::MAX_LINE
            ),
        }));
        let _ = self.queue.write_to(&self.stream);
    }

    /// Watches it for what it waits for, through a source of `seat`'s that notes it in `noted`:
    /// to be read while nothing of it waits, to be written while a reply waits. Fails when the
    /// loop refuses a source, and the connection is then closed.
    fn watch(
        &mut self,
        handle: &LoopHandle<'static, State>,
        seat: SeatId,
        noted: &Rc<RefCell<Noted>>,
    ) -> Result<(), Error> {
        let ready = Ready::Connection(self.key);
        let wanted = [
            (self.may_read(), Interest::READ, &mut self.read_source),
            (
                !self.queue.is_empty(),
                Interest::WRITE,
                &mut self.write_source,
            ),
        ];
        for (wanted, interest, source) in wanted {
            match (wanted, source.take()) {
                (true, None) => {
                    *source = Some(watch(handle, seat, &self.stream, interest, noted, ready)?);
                }
                (true, Some(kept)) => *source = Some(kept),
                (false, Some(gone)) => handle.remove(gone),
                (false, None) => {}
            }
        }
        Ok(())
    }

    /// Takes its sources out of the loop; dropped, it closes.
    fn remove_sources(self, handle: &LoopHandle<'static, State>) {
        for source in [self.read_source, self.write_source].into_iter().flatten() {
            handle.remove(source);
        }
    }
}

/// Watches `fd`, the socket's or a connection's, for `interest`, on a source of `seat`'s that
/// notes `ready` in `noted`.
fn watch(
    handle: &LoopHandle<'static, State>,
    seat: SeatId,
    fd: &OwnedFd,
    interest: Interest,
    noted: &Rc<RefCell<Noted>>,
    ready: Ready,
) -> Result<RegistrationToken, Error> {
    let watched = fd
        .try_clone()
        .map_err(|error| Error::IpcSocket(format!("a descriptor: {error}")))?;
    let noted = noted.clone();
    insert_source(
        handle,
        Wake::of_seat(Source::IpcSocket, seat),
        Generic::new(watched, interest, Mode::Level),
        move |_, _, _| {
            let mut noted = noted.borrow_mut();
            match ready {
                Ready::Listener => noted.listener = true,
                Ready::Connection(key) => noted.ready.push(key),
            }
            Ok(PostAction::Continue)
        },
    )
    .map_err(|error| Error::EventLoop(error.error.to_string()))
}

/// Answers one request of a connection to `seat`'s socket, whose peer is `pid`: its reply, and
/// whether it ran a command.
fn answer(
    line: &[u8],
    seat: SeatId,
    protocol: u32,
    pid: Option<i32>,
    compositor: &mut Compositor,
) -> (Value, bool) {
    match shapes::read_request(line) {
        Err(unreadable) => (shapes::error_reply(&unreadable), false),
        Ok(Asked::Unknown) => (shapes::refused_reply(&Refusal::UnknownCommand), false),
        Ok(Asked::Read(read)) => (read_reply(read, seat, protocol, compositor), false),
        Ok(Asked::Command(command)) => {
            tracing::debug!(
                kind = shapes::command_kind(&command),
                pid,
                seat = seat.0,
                "a command through the IPC socket"
            );
            (command_reply(command, seat, compositor), true)
        }
    }
}

/// The reply to `read`, of `seat`'s outputs, workspaces and windows alone.
fn read_reply(read: Read, seat: SeatId, protocol: u32, compositor: &mut Compositor) -> Value {
    let answer = match read {
        Read::Version => shapes::version_json(protocol),
        Read::Outputs => {
            let outputs = compositor.output_descriptions();
            shapes::outputs_json(outputs.iter().filter(|output| output.seat == seat))
        }
        Read::Workspaces => shapes::workspaces_json(&compositor.seat_workspaces(seat)),
        Read::Windows(ask) => {
            let limit = match ask.page_size() {
                Ok(limit) => limit,
                Err(unreadable) => return shapes::error_reply(&unreadable),
            };
            let (windows, more) =
                compositor.windows_page(seat, ask.after, limit, ask.app_id.as_deref(), ask.pid);
            let next = windows.last().map(|last| last.id).filter(|_| more);
            shapes::windows_json(&windows, next)
        }
        Read::Focused => {
            let focused = compositor.layout().focused(seat);
            let window = focused.and_then(|window| describe_window(compositor, seat, window));
            shapes::focused_json(window.as_ref())
        }
    };
    shapes::ok_reply(answer)
}

/// `window` of `seat`, described, from a page of one window that starts just before it: one
/// window described, never every window.
fn describe_window(
    compositor: &mut Compositor,
    seat: SeatId,
    window: WindowId,
) -> Option<crate::WindowDescription> {
    let before = window.0.checked_sub(1).map(WindowId);
    let (windows, _) = compositor.windows_page(seat, before, 1, None, None);
    windows.into_iter().find(|described| described.id == window)
}

/// The reply to `command`, run for `seat`: the output it added or configured, described, or
/// nothing; or its refusal.
fn command_reply(command: Command, seat: SeatId, compositor: &mut Compositor) -> Value {
    let configured = match &command {
        Command::ConfigureOutput { output, .. } => Some(*output),
        _ => None,
    };
    let output = match compositor.command(Caller::on_seat(seat), command) {
        Err(refusal) => return shapes::refused_reply(&refusal),
        Ok(Done::OutputAdded(added)) => Some(added),
        Ok(_) => configured,
    };
    let answer = match output {
        Some(output) => shapes::output_answer_json(describe_output(compositor, output).as_ref()),
        None => shapes::applied_json(),
    };
    shapes::ok_reply(answer)
}

/// `output`, described, if Yuna holds it.
fn describe_output(compositor: &Compositor, output: OutputId) -> Option<crate::OutputDescription> {
    compositor
        .output_descriptions()
        .into_iter()
        .find(|described| described.id == output)
}

/// Whether a peer of user `peer_uid` is served by a Yuna run as `own_uid`: its own user alone,
/// never another, root included
/// ([ADR-0184](../../../../docs/adr/0184-the-ipcs-socket-one-per-seat-the-users-alone-its-bounds-mcps.md)).
pub fn accepts_peer(peer_uid: u32, own_uid: u32) -> bool {
    peer_uid == own_uid
}

/// The IPC socket's name beside the Wayland socket `wayland`: `yuna-N` for `wayland-N`, `N` a
/// number in decimal digits; none for any other name. What `yuna msg` reads `WAYLAND_DISPLAY`
/// with too.
pub fn socket_name_beside(wayland: &OsStr) -> Option<OsString> {
    let number = wayland.as_bytes().strip_prefix(b"wayland-")?;
    if number.is_empty() || !number.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let mut name = OsString::from("yuna-");
    name.push(OsStr::from_bytes(number));
    Some(name)
}

/// Removes the socket file a killed Yuna left at `path`; refuses to remove anything else.
fn remove_left_socket(path: &Path) -> Result<(), Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_socket() => {
            tracing::info!(socket = %path.display(), "a socket a stopped Yuna left is removed");
            fs::remove_file(path).map_err(|error| {
                Error::IpcSocket(format!("{} cannot be removed: {error}", path.display()))
            })
        }
        Ok(_) => Err(Error::IpcSocket(format!(
            "{} exists and is not a socket: Yuna leaves it, and stops",
            path.display()
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Error::IpcSocket(format!("{}: {error}", path.display()))),
    }
}

/// Makes the listening socket at `path`, its file the user's alone, mode 0600: given that mode
/// before it listens, so that no other user could ever connect. Its file is removed if it
/// cannot listen.
fn bind(path: &Path) -> Result<OwnedFd, Error> {
    let failed = |error: Errno| Error::IpcSocket(format!("{}: {error}", path.display()));
    let socket = rustix::net::socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
        None,
    )
    .map_err(failed)?;
    let address = SocketAddrUnix::new(path).map_err(failed)?;
    rustix::net::bind(&socket, &address).map_err(failed)?;
    let listening = rustix::fs::chmod(path, rustix::fs::Mode::from_raw_mode(0o600))
        .and_then(|()| rustix::net::listen(&socket, MAX_CONNECTIONS as i32));
    if let Err(error) = listening {
        let _ = fs::remove_file(path);
        return Err(failed(error));
    }
    Ok(socket)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Another user, root included, is refused; Yuna's own user is served. A test cannot connect
    /// as another user: the check is this function's.
    #[test]
    fn only_yunas_own_user_is_served() {
        assert!(accepts_peer(1000, 1000));
        assert!(!accepts_peer(1001, 1000));
        assert!(!accepts_peer(0, 1000));
        assert!(accepts_peer(0, 0));
    }

    #[test]
    fn the_ipc_socket_is_named_after_its_wayland_socket() {
        let beside = |name: &str| socket_name_beside(OsStr::new(name));
        assert_eq!(beside("wayland-1"), Some(OsString::from("yuna-1")));
        assert_eq!(beside("wayland-32"), Some(OsString::from("yuna-32")));
        for other in [
            "wayland-",
            "wayland",
            "wayland-1a",
            "wayland--1",
            "/run/user/1000/wayland-1",
            "wayland-1/x",
            "wayland-١",
            "",
        ] {
            assert_eq!(beside(other), None, "{other}");
        }
    }
}
