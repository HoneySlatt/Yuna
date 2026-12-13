//! The private protocol between Yuna and a seat's `yuna-init`, and between the init and its
//! guardians ([ADR-0175](../../../docs/adr/0175-yuna-process-and-its-second-executable-yuna-init.md)).
//!
//! Each message is one record of a `SOCK_SEQPACKET` socket pair, its descriptors passed beside
//! it with `SCM_RIGHTS`: a record arrives whole or not at all, so no message needs a length or a
//! frame. It is no public contract: Yuna and `yuna-init` are built and installed together, and
//! the init's first message, its hello, names its build ([`HELLO`]), which Yuna compares with its
//! own before it reads anything else.
//!
//! # The messages
//!
//! The hello is plain text, `yuna-init <version>, protocol <number>`, so that any build reads any
//! other's and can name it. Every other message is a tag byte and its fields, little-endian:
//! integers of fixed width, and byte strings as a `u32` length then the bytes.
//!
//! - From Yuna to the init, and from the init to a guardian: [`Message::Spawn`] (with the
//!   program's standard output and error), [`Message::SignalProgram`],
//!   [`Message::SignalProgramUnanswered`], [`Message::SignalSeat`] and
//!   [`Message::Acknowledged`].
//! - From the init to Yuna, and from a guardian to the init, which passes them on:
//!   [`Message::Ready`] or [`Message::Refused`] at the start, [`Message::Started`] (with the
//!   guardian's and the program's pidfds) or [`Message::Failed`] for a spawn,
//!   [`Message::Signalled`] for a signal, then [`Message::ProgramEnded`] and
//!   [`Message::TreeEnded`] as the program and its tree end.
//!
//! # Its bounds
//!
//! - A request is at most [`REQUEST_MAX`] bytes, 128 KiB: a spawn's arguments, environment and
//!   folder together. A longer one is refused before it is sent.
//! - A report or a hello is at most [`REPORT_MAX`] bytes, 4 KiB; a reason in one is cut to
//!   [`REASON_MAX`] bytes.
//! - A message carries at most [`MAX_DESCRIPTORS`] descriptors, 2, and exactly as many as its kind
//!   has.
//!
//! A message over its bound, cut short by the kernel, with descriptors it should not have, or
//! that does not decode whole is malformed: [`receive`] and [`decode`] return an error, and never
//! panic on what they read.

use std::ffi::OsString;
use std::io::{self, IoSlice, IoSliceMut};
use std::mem::MaybeUninit;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStringExt;

use rustix::io::Errno;
use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags, recvmsg, sendmsg,
};
use rustix::process::Signal;

use crate::End;
use crate::seat::Containment;

/// The init's hello: the first message it sends, which names its build. The protocol's number
/// is raised with any change of the messages' layout, so that two builds of one version that
/// differ there refuse each other too.
pub(crate) const HELLO: &str = concat!("yuna-init ", env!("CARGO_PKG_VERSION"), ", protocol 3");

/// What every hello starts with, of any build.
pub(crate) const HELLO_PREFIX: &str = "yuna-init ";

/// The longest request: a spawn's arguments, environment and folder, encoded. Under the kernel's
/// default bound on one record of a Unix socket, about 208 KiB (`net.core.wmem_default`).
pub(crate) const REQUEST_MAX: usize = 128 * 1024;

/// The longest report or hello.
pub(crate) const REPORT_MAX: usize = 4 * 1024;

/// The longest reason a report carries: a longer one is cut, at a character's boundary.
pub(crate) const REASON_MAX: usize = 1024;

/// The most descriptors one message carries: a spawn's standard output and error, or a started
/// program's guardian and program pidfds.
pub(crate) const MAX_DESCRIPTORS: usize = 2;

/// What a spawn asks for: the program, its arguments, its whole environment and its folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SpawnRequest {
    /// The request, which its answer names.
    pub request: u64,
    /// The program's id in its seat, which its reports name.
    pub program: u64,
    /// The program, then its arguments: never empty.
    pub argv: Vec<OsString>,
    /// Its environment, exactly: nothing else is added.
    pub environment: Vec<(OsString, OsString)>,
    /// Its folder; none to keep the init's.
    pub cwd: Option<OsString>,
}

/// One message of the protocol, the hello apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Message {
    /// Start a program under a guardian of its own, its standard output and error the two
    /// descriptors beside the message.
    Spawn(SpawnRequest),
    /// Signal every process of a program's tree, its guardian apart.
    SignalProgram {
        request: u64,
        program: u64,
        signal: Signal,
    },
    /// The same, with no answer: a slowed program's stops and continues, which must not wake
    /// Yuna a second time each.
    SignalProgramUnanswered { program: u64, signal: Signal },
    /// Signal every process of the seat, its init apart: SIGTERM (then SIGCONT) or SIGKILL; the
    /// init refuses any other.
    SignalSeat { request: u64, signal: Signal },
    /// Yuna has read the started program's pids: its guardian may reap it now.
    Acknowledged { program: u64 },
    /// The init runs, contained as said; in namespace mode, the pidfd of its pid 1 beside it.
    Ready { containment: Containment },
    /// The namespaces were refused, for this reason: the init has ended. `lasting` when the
    /// kernel's policy refused them (EPERM, EACCES, EINVAL, ENOSYS), which the next seats would
    /// meet again; not when a limit or a resource ran short for a moment (ENOSPC, EAGAIN, …).
    Refused { reason: String, lasting: bool },
    /// The program runs: its guardian's and its own pidfds beside the message, in that order.
    Started { request: u64, program: u64 },
    /// A request failed, for this reason.
    Failed { request: u64, reason: String },
    /// A signal was sent; `missed` processes could not be signalled, or were not stopped or
    /// ended within the bound.
    Signalled { request: u64, missed: u32 },
    /// The program's own process ended.
    ProgramEnded { program: u64, end: End },
    /// No process is left under the program's guardian, which has ended.
    TreeEnded { program: u64 },
}

const SPAWN: u8 = 1;
const SIGNAL_PROGRAM: u8 = 2;
const SIGNAL_SEAT: u8 = 3;
const ACKNOWLEDGED: u8 = 4;
const SIGNAL_PROGRAM_UNANSWERED: u8 = 5;
const READY: u8 = 10;
const REFUSED: u8 = 11;
const STARTED: u8 = 12;
const FAILED: u8 = 13;
const SIGNALLED: u8 = 14;
const PROGRAM_ENDED: u8 = 15;
const TREE_ENDED: u8 = 16;

impl Message {
    /// How many descriptors travel beside the message.
    pub(crate) fn descriptors(&self) -> usize {
        match self {
            Message::Spawn(_) | Message::Started { .. } => 2,
            Message::Ready {
                containment: Containment::Namespace,
            } => 1,
            _ => 0,
        }
    }

    /// Whether it is a request, which [`REQUEST_MAX`] bounds, rather than a report, which
    /// [`REPORT_MAX`] does.
    fn is_request(&self) -> bool {
        matches!(
            self,
            Message::Spawn(_)
                | Message::SignalProgram { .. }
                | Message::SignalProgramUnanswered { .. }
                | Message::SignalSeat { .. }
                | Message::Acknowledged { .. }
        )
    }

    /// The request it answers, for an answer.
    pub(crate) fn answers(&self) -> Option<u64> {
        match self {
            Message::Started { request, .. }
            | Message::Failed { request, .. }
            | Message::Signalled { request, .. } => Some(*request),
            _ => None,
        }
    }
}

/// `reason`, cut to [`REASON_MAX`] bytes at a character's boundary.
pub(crate) fn reason(reason: impl Into<String>) -> String {
    let mut reason = reason.into();
    if reason.len() > REASON_MAX {
        let mut end = REASON_MAX;
        while !reason.is_char_boundary(end) {
            end -= 1;
        }
        reason.truncate(end);
    }
    reason
}

/// An error for a malformed message, saying what was wrong.
pub(crate) fn malformed(what: impl Into<String>) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("a malformed message: {}", what.into()),
    )
}

/// `message`'s bytes, or an error when they are longer than its bound.
pub(crate) fn encode(message: &Message) -> io::Result<Vec<u8>> {
    let mut out = Writer(Vec::new());
    match message {
        Message::Spawn(spawn) => {
            out.u8(SPAWN);
            out.u64(spawn.request);
            out.u64(spawn.program);
            out.length(spawn.argv.len())?;
            for argument in &spawn.argv {
                out.bytes(argument.as_encoded_bytes())?;
            }
            out.length(spawn.environment.len())?;
            for (name, value) in &spawn.environment {
                out.bytes(name.as_encoded_bytes())?;
                out.bytes(value.as_encoded_bytes())?;
            }
            match &spawn.cwd {
                Some(cwd) => {
                    out.u8(1);
                    out.bytes(cwd.as_encoded_bytes())?;
                }
                None => out.u8(0),
            }
        }
        Message::SignalProgram {
            request,
            program,
            signal,
        } => {
            out.u8(SIGNAL_PROGRAM);
            out.u64(*request);
            out.u64(*program);
            out.i32(signal.as_raw());
        }
        Message::SignalProgramUnanswered { program, signal } => {
            out.u8(SIGNAL_PROGRAM_UNANSWERED);
            out.u64(*program);
            out.i32(signal.as_raw());
        }
        Message::SignalSeat { request, signal } => {
            out.u8(SIGNAL_SEAT);
            out.u64(*request);
            out.i32(signal.as_raw());
        }
        Message::Acknowledged { program } => {
            out.u8(ACKNOWLEDGED);
            out.u64(*program);
        }
        Message::Ready { containment } => {
            out.u8(READY);
            out.u8(match containment {
                Containment::Namespace => 0,
                Containment::Tree => 1,
            });
        }
        Message::Refused { reason, lasting } => {
            out.u8(REFUSED);
            out.u8(u8::from(*lasting));
            out.bytes(reason.as_bytes())?;
        }
        Message::Started { request, program } => {
            out.u8(STARTED);
            out.u64(*request);
            out.u64(*program);
        }
        Message::Failed { request, reason } => {
            out.u8(FAILED);
            out.u64(*request);
            out.bytes(reason.as_bytes())?;
        }
        Message::Signalled { request, missed } => {
            out.u8(SIGNALLED);
            out.u64(*request);
            out.u32(*missed);
        }
        Message::ProgramEnded { program, end } => {
            out.u8(PROGRAM_ENDED);
            out.u64(*program);
            let (kind, value) = match end {
                End::Exited(code) => (0, *code),
                End::Killed(signal) => (1, *signal),
                End::Unknown => (2, 0),
            };
            out.u8(kind);
            out.i32(value);
        }
        Message::TreeEnded { program } => {
            out.u8(TREE_ENDED);
            out.u64(*program);
        }
    }
    let bound = if message.is_request() {
        REQUEST_MAX
    } else {
        REPORT_MAX
    };
    if out.0.len() > bound {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "a message of {} bytes, over its bound of {bound}: a program's arguments, \
                 environment and folder are too long",
                out.0.len()
            ),
        ));
    }
    Ok(out.0)
}

/// The message `bytes` hold, with the descriptors that came beside it, or an error when it is
/// malformed: an unknown tag, a field cut short, bytes left over, an unknown signal, or another
/// count of descriptors than its kind has.
pub(crate) fn decode(bytes: &[u8], descriptors: &[OwnedFd]) -> io::Result<Message> {
    let mut input = Reader(bytes);
    let message = match input.u8()? {
        SPAWN => {
            let request = input.u64()?;
            let program = input.u64()?;
            let count = input.count(4)?;
            let mut argv = Vec::with_capacity(count);
            for _ in 0..count {
                argv.push(input.os_string()?);
            }
            if argv.is_empty() {
                return Err(malformed("a spawn without a program"));
            }
            let count = input.count(8)?;
            let mut environment = Vec::with_capacity(count);
            for _ in 0..count {
                environment.push((input.os_string()?, input.os_string()?));
            }
            let cwd = match input.u8()? {
                0 => None,
                1 => Some(input.os_string()?),
                other => return Err(malformed(format!("a folder's mark {other}"))),
            };
            Message::Spawn(SpawnRequest {
                request,
                program,
                argv,
                environment,
                cwd,
            })
        }
        SIGNAL_PROGRAM => Message::SignalProgram {
            request: input.u64()?,
            program: input.u64()?,
            signal: input.signal()?,
        },
        SIGNAL_PROGRAM_UNANSWERED => Message::SignalProgramUnanswered {
            program: input.u64()?,
            signal: input.signal()?,
        },
        SIGNAL_SEAT => Message::SignalSeat {
            request: input.u64()?,
            signal: input.signal()?,
        },
        ACKNOWLEDGED => Message::Acknowledged {
            program: input.u64()?,
        },
        READY => Message::Ready {
            containment: match input.u8()? {
                0 => Containment::Namespace,
                1 => Containment::Tree,
                other => return Err(malformed(format!("a containment {other}"))),
            },
        },
        REFUSED => Message::Refused {
            lasting: match input.u8()? {
                0 => false,
                1 => true,
                other => return Err(malformed(format!("a refusal's lasting {other}"))),
            },
            reason: input.string()?,
        },
        STARTED => Message::Started {
            request: input.u64()?,
            program: input.u64()?,
        },
        FAILED => Message::Failed {
            request: input.u64()?,
            reason: input.string()?,
        },
        SIGNALLED => Message::Signalled {
            request: input.u64()?,
            missed: input.u32()?,
        },
        PROGRAM_ENDED => {
            let program = input.u64()?;
            let kind = input.u8()?;
            let value = input.i32()?;
            let end = match kind {
                0 => End::Exited(value),
                1 => End::Killed(value),
                2 => End::Unknown,
                other => return Err(malformed(format!("an end's kind {other}"))),
            };
            Message::ProgramEnded { program, end }
        }
        TREE_ENDED => Message::TreeEnded {
            program: input.u64()?,
        },
        other => return Err(malformed(format!("an unknown tag {other}"))),
    };
    if !input.0.is_empty() {
        return Err(malformed(format!("{} bytes left over", input.0.len())));
    }
    if descriptors.len() != message.descriptors() {
        return Err(malformed(format!(
            "{} descriptors where its kind has {}",
            descriptors.len(),
            message.descriptors()
        )));
    }
    Ok(message)
}

/// Sends `bytes` as one record on `socket`, `descriptors` beside them. With `wait`, it blocks
/// while the socket's buffer is full; without, it fails with `WouldBlock`. A signal that
/// interrupts it fails it with `Interrupted`, which the caller may try again. A peer that has
/// closed its end fails it with `BrokenPipe`, never with SIGPIPE.
pub(crate) fn send_bytes(
    socket: BorrowedFd<'_>,
    bytes: &[u8],
    descriptors: &[BorrowedFd<'_>],
    wait: bool,
) -> io::Result<()> {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(MAX_DESCRIPTORS))];
    let mut control = SendAncillaryBuffer::new(&mut space);
    if !descriptors.is_empty()
        && (descriptors.len() > MAX_DESCRIPTORS
            || !control.push(SendAncillaryMessage::ScmRights(descriptors)))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} descriptors in one message", descriptors.len()),
        ));
    }
    let mut flags = SendFlags::NOSIGNAL;
    if !wait {
        flags |= SendFlags::DONTWAIT;
    }
    let sent = sendmsg(socket, &[IoSlice::new(bytes)], &mut control, flags)?;
    if sent != bytes.len() {
        // Never seen: a record is sent whole or not at all.
        return Err(io::Error::new(
            io::ErrorKind::WriteZero,
            format!("{sent} of a message's {} bytes sent", bytes.len()),
        ));
    }
    Ok(())
}

/// Sends `message` on `socket`, as [`send_bytes`] does.
pub(crate) fn send(
    socket: BorrowedFd<'_>,
    message: &Message,
    descriptors: &[BorrowedFd<'_>],
    wait: bool,
) -> io::Result<()> {
    send_bytes(socket, &encode(message)?, descriptors, wait)
}

/// What a read of the socket found.
pub(crate) enum Received {
    /// A record of this many bytes, at the buffer's start, and the descriptors beside it.
    Record(usize, Vec<OwnedFd>),
    /// Nothing yet.
    Nothing,
    /// The peer has closed its end: nothing more will come.
    Closed,
}

/// Reads one record from `socket` into `buffer`, without waiting. A record longer than `limit`
/// or than the buffer, or with more than [`MAX_DESCRIPTORS`] descriptors, is an error: its
/// descriptors are closed. Every descriptor received is close-on-exec.
pub(crate) fn receive_record(
    socket: BorrowedFd<'_>,
    buffer: &mut [u8],
    limit: usize,
) -> io::Result<Received> {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(MAX_DESCRIPTORS))];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    let mut iov = [IoSliceMut::new(buffer)];
    let flags = RecvFlags::CMSG_CLOEXEC | RecvFlags::DONTWAIT;
    let received = match recvmsg(socket, &mut iov, &mut control, flags) {
        Ok(received) => received,
        Err(Errno::AGAIN | Errno::INTR) => return Ok(Received::Nothing),
        // The peer closed its end with records of this end's unread: it is gone all the same.
        Err(Errno::CONNRESET) => return Ok(Received::Closed),
        Err(error) => return Err(error.into()),
    };
    let mut descriptors = Vec::new();
    for message in control.drain() {
        if let RecvAncillaryMessage::ScmRights(rights) = message {
            descriptors.extend(rights);
        }
    }
    if received.flags.contains(ReturnFlags::CTRUNC) || descriptors.len() > MAX_DESCRIPTORS {
        return Err(malformed(format!(
            "more than {MAX_DESCRIPTORS} descriptors"
        )));
    }
    if received.flags.contains(ReturnFlags::TRUNC) || received.bytes > limit {
        return Err(malformed(format!("longer than its bound of {limit} bytes")));
    }
    if received.bytes == 0 && descriptors.is_empty() {
        // A record is never empty: a read of nothing is the end of the peer's writing.
        return Ok(Received::Closed);
    }
    Ok(Received::Record(received.bytes, descriptors))
}

/// What a read of a message found: [`Received`], decoded.
pub(crate) enum Incoming {
    /// A message and the descriptors beside it.
    Message(Message, Vec<OwnedFd>),
    /// Nothing yet.
    Nothing,
    /// The peer has closed its end.
    Closed,
}

/// Reads and decodes one message from `socket`, without waiting, as [`receive_record`] does.
pub(crate) fn receive(
    socket: BorrowedFd<'_>,
    buffer: &mut [u8],
    limit: usize,
) -> io::Result<Incoming> {
    Ok(match receive_record(socket, buffer, limit)? {
        Received::Record(length, descriptors) => {
            let message = decode(&buffer[..length], &descriptors)?;
            Incoming::Message(message, descriptors)
        }
        Received::Nothing => Incoming::Nothing,
        Received::Closed => Incoming::Closed,
    })
}

/// A message's bytes, as they are written.
struct Writer(Vec<u8>);

impl Writer {
    fn u8(&mut self, value: u8) {
        self.0.push(value);
    }

    fn u32(&mut self, value: u32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn i32(&mut self, value: i32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    /// A count or a length, as a `u32`.
    fn length(&mut self, length: usize) -> io::Result<()> {
        let length = u32::try_from(length)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a field over 4 GiB"))?;
        self.u32(length);
        Ok(())
    }

    fn bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.length(bytes.len())?;
        self.0.extend_from_slice(bytes);
        Ok(())
    }
}

/// A message's bytes not read yet.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> io::Result<&'a [u8]> {
        if self.0.len() < length {
            return Err(malformed("a field cut short"));
        }
        let (taken, rest) = self.0.split_at(length);
        self.0 = rest;
        Ok(taken)
    }

    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> io::Result<u32> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn i32(&mut self) -> io::Result<i32> {
        Ok(self.u32()?.cast_signed())
    }

    fn u64(&mut self) -> io::Result<u64> {
        let low = u64::from(self.u32()?);
        let high = u64::from(self.u32()?);
        Ok(low | high << 32)
    }

    /// A count of items, each at least `smallest` bytes long: refused when the bytes left cannot
    /// hold that many, so that a forged count never reserves more than the message's length.
    fn count(&mut self, smallest: usize) -> io::Result<usize> {
        let count = self.u32()? as usize;
        if count > self.0.len() / smallest {
            return Err(malformed(format!("a count of {count} items")));
        }
        Ok(count)
    }

    fn bytes(&mut self) -> io::Result<&'a [u8]> {
        let length = self.u32()? as usize;
        self.take(length)
    }

    fn os_string(&mut self) -> io::Result<OsString> {
        Ok(OsString::from_vec(self.bytes()?.to_vec()))
    }

    fn string(&mut self) -> io::Result<String> {
        String::from_utf8(self.bytes()?.to_vec()).map_err(|_| malformed("a reason not in UTF-8"))
    }

    fn signal(&mut self) -> io::Result<Signal> {
        let number = self.i32()?;
        Signal::from_named_raw(number).ok_or_else(|| malformed(format!("a signal {number}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn every_message() -> Vec<Message> {
        vec![
            Message::Spawn(SpawnRequest {
                request: 1,
                program: 2,
                argv: vec!["sh".into(), "-c".into(), "exit 7".into()],
                environment: vec![("PATH".into(), "/bin".into())],
                cwd: Some("/tmp".into()),
            }),
            Message::SignalProgram {
                request: 3,
                program: 2,
                signal: Signal::STOP,
            },
            Message::SignalProgramUnanswered {
                program: 2,
                signal: Signal::CONT,
            },
            Message::SignalSeat {
                request: 4,
                signal: Signal::TERM,
            },
            Message::Acknowledged { program: 2 },
            Message::Ready {
                containment: Containment::Tree,
            },
            Message::Refused {
                reason: "unshare: EPERM".into(),
                lasting: true,
            },
            Message::Refused {
                reason: "unshare: ENOSPC".into(),
                lasting: false,
            },
            Message::Started {
                request: 1,
                program: 2,
            },
            Message::Failed {
                request: 1,
                reason: "no such file".into(),
            },
            Message::Signalled {
                request: 3,
                missed: 1,
            },
            Message::ProgramEnded {
                program: 2,
                end: End::Killed(9),
            },
            Message::TreeEnded { program: u64::MAX },
        ]
    }

    /// As many descriptors as `count`: copies of standard error, closed when dropped.
    fn descriptors(count: usize) -> Vec<OwnedFd> {
        (0..count)
            .map(|_| rustix::io::fcntl_dupfd_cloexec(std::io::stderr(), 3).expect("a copy"))
            .collect()
    }

    #[test]
    fn every_message_decodes_to_itself() {
        for message in every_message() {
            let bytes = encode(&message).expect("encoded");
            let fds = descriptors(message.descriptors());
            assert_eq!(decode(&bytes, &fds).expect("decoded"), message);
        }
    }

    #[test]
    fn every_message_cut_short_or_lengthened_is_malformed_never_a_panic() {
        for message in every_message() {
            let bytes = encode(&message).expect("encoded");
            let fds = descriptors(message.descriptors());
            for length in 0..bytes.len() {
                assert!(
                    decode(&bytes[..length], &fds).is_err(),
                    "{message:?} at {length}"
                );
            }
            let mut longer = bytes.clone();
            longer.push(0);
            assert!(decode(&longer, &fds).is_err());
        }
    }

    #[test]
    fn a_message_with_another_count_of_descriptors_is_malformed() {
        let started = encode(&Message::Started {
            request: 1,
            program: 1,
        })
        .expect("encoded");
        assert!(decode(&started, &descriptors(1)).is_err());
        let ended = encode(&Message::TreeEnded { program: 1 }).expect("encoded");
        assert!(decode(&ended, &descriptors(1)).is_err());
    }

    #[test]
    fn a_forged_count_an_unknown_tag_and_an_unknown_signal_are_malformed() {
        // A spawn claiming four billion arguments in a few bytes reserves nothing.
        let mut forged = vec![SPAWN];
        forged.extend_from_slice(&[0; 16]);
        forged.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode(&forged, &descriptors(2)).is_err());
        assert!(decode(&[99], &[]).is_err());
        let mut signal = vec![SIGNAL_SEAT];
        signal.extend_from_slice(&[0; 8]);
        signal.extend_from_slice(&1000_i32.to_le_bytes());
        assert!(decode(&signal, &[]).is_err());
    }

    #[test]
    fn a_spawn_over_its_bound_is_refused_before_it_is_sent() {
        let spawn = Message::Spawn(SpawnRequest {
            request: 1,
            program: 1,
            argv: vec!["x".repeat(REQUEST_MAX).into()],
            environment: Vec::new(),
            cwd: None,
        });
        let error = encode(&spawn).expect_err("over the bound");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn a_long_reason_is_cut_at_a_characters_boundary() {
        let long = "é".repeat(REASON_MAX);
        let cut = reason(long);
        assert!(cut.len() <= REASON_MAX);
        assert!(cut.chars().all(|c| c == 'é'));
        let failed = Message::Failed {
            request: 1,
            reason: cut,
        };
        assert!(encode(&failed).expect("under its bound").len() <= REPORT_MAX);
    }

    #[test]
    fn records_and_their_descriptors_cross_a_socket_pair_and_an_oversized_one_is_refused() {
        use rustix::net::{AddressFamily, SocketFlags, SocketType, socketpair};
        use std::os::fd::AsFd;
        let (left, right) = socketpair(
            AddressFamily::UNIX,
            SocketType::SEQPACKET,
            SocketFlags::CLOEXEC,
            None,
        )
        .expect("a socket pair");
        let mut buffer = vec![0; REPORT_MAX];
        assert!(matches!(
            receive(right.as_fd(), &mut buffer, REPORT_MAX).expect("read"),
            Incoming::Nothing
        ));
        let fds = descriptors(2);
        let message = Message::Started {
            request: 5,
            program: 6,
        };
        send(
            left.as_fd(),
            &message,
            &[fds[0].as_fd(), fds[1].as_fd()],
            false,
        )
        .expect("sent");
        match receive(right.as_fd(), &mut buffer, REPORT_MAX).expect("read") {
            Incoming::Message(received, descriptors) => {
                assert_eq!(received, message);
                assert_eq!(descriptors.len(), 2);
            }
            _ => panic!("a message"),
        }
        send_bytes(left.as_fd(), &vec![0; REPORT_MAX + 1], &[], false).expect("sent");
        assert!(receive(right.as_fd(), &mut buffer, REPORT_MAX).is_err());
        drop(left);
        // Another test's child, between its fork and its exec, may hold a copy of `left` for a
        // moment: the end shows closed once it has executed.
        let mut hung_up = [rustix::event::PollFd::new(
            &right,
            rustix::event::PollFlags::IN,
        )];
        let bound = rustix::event::Timespec {
            tv_sec: 10,
            tv_nsec: 0,
        };
        rustix::event::poll(&mut hung_up, Some(&bound)).expect("polled");
        assert!(matches!(
            receive(right.as_fd(), &mut buffer, REPORT_MAX).expect("read"),
            Incoming::Closed
        ));
    }
}
