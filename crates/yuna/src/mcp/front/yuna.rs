//! A seat's Yuna as the front holds it: `yuna mcp --seat-server=HANDLE`, run from this program's
//! own file, its standard input and output on a socket pair whose other end the front keeps, and a
//! pipe on which it says why it cannot go on.
//!
//! It leaves the front as everything Yuna starts does ([`yuna_process::spawn_own_process`]): in a
//! session of its own, so that a terminal's Ctrl-C reaches the front alone, which stops it in
//! order; with SIGKILL as its parent-death signal, so that it ends with the front however the
//! front ends, and its programs with it (ADR-0174).

use std::ffi::OsString;
use std::io::{self, Read};
use std::net::Shutdown;
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use rustix::pipe::{PipeFlags, pipe_with};
use rustix::process::Signal;
use yuna_process::{End, OwnProcess};
use yuna_types::SeatId;

use super::{END_BOUND, KILL_BOUND};
use crate::ipc::lines::{LineReader, LineTooLong, OutputQueue};
use crate::mcp::{MAX_REPLY, MAX_WHY};

/// A seat's Yuna, from its start to its end reaped.
#[derive(Debug)]
pub(super) struct SeatYuna {
    pub(super) seat: SeatId,
    process: OwnProcess,
    /// Non-blocking; none once it broke or ended.
    pub(super) socket: Option<UnixStream>,
    reader: LineReader,
    /// Where it says why it cannot go on; none once read.
    pub(super) why: Option<OwnedFd>,
    /// Whether its input was closed: it takes no more lines.
    pub(super) finished: bool,
    /// When it is killed: set once it must end.
    pub(super) kill_at: Option<Instant>,
    /// Whether it was killed: it could not remove its folders.
    pub(super) killed: bool,
    /// Once the front killed it, when its end is waited for no more.
    pub(super) given_up_at: Option<Instant>,
    /// Why the front killed it, when its own signal would not say.
    killed_for: Option<String>,
}

/// What reading a Yuna's socket gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SocketRead {
    /// Some bytes.
    Some,
    /// Nothing now.
    Empty,
    /// Nothing ever again.
    Ended,
}

impl SeatYuna {
    /// Starts `program` as `seat`'s Yuna, with `arguments`, the front's own.
    pub(super) fn start(
        program: &Path,
        arguments: &[OsString],
        seat: SeatId,
    ) -> io::Result<SeatYuna> {
        let (socket, theirs) = UnixStream::pair()?;
        socket.set_nonblocking(true)?;
        let (why, their_why) = pipe_with(PipeFlags::CLOEXEC | PipeFlags::NONBLOCK)?;
        let mut command = Command::new(program);
        command
            .arg0("yuna")
            .arg("mcp")
            .args(arguments)
            .arg(format!("--seat-server={}", seat.0))
            .arg(format!(
                "--say-why-to=/proc/self/fd/{}",
                their_why.as_raw_fd()
            ))
            .stdin(OwnedFd::from(theirs.try_clone()?))
            .stdout(OwnedFd::from(theirs));
        let process = yuna_process::spawn_own_process(command, &[their_why.as_fd()])?;
        Ok(SeatYuna {
            seat,
            process,
            socket: Some(socket),
            reader: LineReader::with_longest(MAX_REPLY),
            why: Some(why),
            finished: false,
            kill_at: None,
            killed: false,
            given_up_at: None,
            killed_for: None,
        })
    }

    /// Its pid.
    pub(super) fn pid(&self) -> i32 {
        self.process.pid.as_raw_nonzero().get()
    }

    /// Readable once it has ended.
    pub(super) fn pidfd(&self) -> &OwnedFd {
        &self.process.pidfd
    }

    /// Writes what it takes of `lines` now. A Yuna that has gone takes none: its pidfd tells.
    pub(super) fn write(&mut self, lines: &mut OutputQueue) {
        if !self.finished
            && let Some(socket) = &self.socket
            && let Err(error) = lines.write_to(socket)
        {
            tracing::debug!(seat = self.seat.0, %error, "a seat's Yuna takes no more lines");
            // Kept, they would have the front wait for room in a socket that hung up, which ends
            // every wait at once.
            *lines = OutputQueue::default();
        }
    }

    /// Reads once what it wrote, and appends each line completed to `lines`. A line cut short by
    /// its end is dropped.
    pub(super) fn read(&mut self, buffer: &mut [u8], lines: &mut Vec<Vec<u8>>) -> SocketRead {
        let Some(socket) = &mut self.socket else {
            return SocketRead::Ended;
        };
        match socket.read(buffer) {
            Ok(0) => {}
            Ok(read) => match self.reader.push(&buffer[..read], lines) {
                Ok(()) => return SocketRead::Some,
                Err(LineTooLong) => {
                    tracing::error!(seat = self.seat.0, "a line of a seat's Yuna is too long");
                    self.killed_for = Some(format!(
                        "wrote a line past {MAX_REPLY} bytes, a bug, and was killed"
                    ));
                    self.kill();
                }
            },
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return SocketRead::Empty,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => return SocketRead::Some,
            // Reset: it ended with lines unread.
            Err(_) => {}
        }
        self.socket = None;
        SocketRead::Ended
    }

    /// What it said of why it cannot go on; none when it said nothing.
    pub(super) fn read_why(&mut self) -> Option<String> {
        let pipe = std::fs::File::from(self.why.take()?);
        let mut said = Vec::new();
        // The pipe never blocks: what is there is read, up to its end or to nothing.
        let _ = pipe.take(MAX_WHY as u64).read_to_end(&mut said);
        let said = String::from_utf8_lossy(&said).trim().to_owned();
        (!said.is_empty()).then_some(said)
    }

    /// Has it killed [`END_BOUND`] from `now`, unless it ends sooner or was told so before.
    pub(super) fn must_end(&mut self, now: Instant) {
        self.kill_at.get_or_insert(now + END_BOUND);
    }

    /// Closes its input: it ends its programs, then itself, and is killed [`END_BOUND`] from `now`.
    pub(super) fn finish(&mut self, now: Instant) {
        self.must_end(now);
        if !self.finished {
            self.finished = true;
            if let Some(socket) = &self.socket {
                let _ = socket.shutdown(Shutdown::Write);
            }
        }
    }

    /// Kills it: every process under it dies with it.
    pub(super) fn kill(&mut self) {
        self.killed = true;
        self.given_up_at.get_or_insert(Instant::now() + KILL_BOUND);
        yuna_process::kill(&self.process.pidfd);
    }

    /// Reaps it once it has ended, and says how it did; none while it runs.
    pub(super) fn reap(&mut self) -> Option<String> {
        let end = yuna_process::reap(self.process.pidfd.as_fd())?;
        // Ended by a signal, whoever sent it, it removed nothing of its own.
        self.killed |= !matches!(end, End::Exited(_));
        if let Some(cause) = self.killed_for.take() {
            return Some(cause);
        }
        Some(match end {
            End::Exited(status) => format!("ended with status {status}"),
            End::Killed(signal) => format!("was killed by {}", signal_name(signal)),
            End::Unknown => "ended".to_owned(),
        })
    }
}

/// The name of a signal that may end a Yuna, or its number.
fn signal_name(signal: i32) -> String {
    [
        (Signal::KILL, "SIGKILL"),
        (Signal::TERM, "SIGTERM"),
        (Signal::SEGV, "SIGSEGV"),
        (Signal::ABORT, "SIGABRT"),
        (Signal::BUS, "SIGBUS"),
        (Signal::ILL, "SIGILL"),
        (Signal::FPE, "SIGFPE"),
        (Signal::TRAP, "SIGTRAP"),
    ]
    .iter()
    .find(|(named, _)| named.as_raw() == signal)
    .map_or_else(
        || format!("signal {signal}"),
        |(_, name)| (*name).to_owned(),
    )
}
