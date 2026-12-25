//! A program's log, and how its output reaches it: [`ProgramLog`], a file that keeps the first
//! [`LOG_HEAD`] bytes of the output and a ring of its newest [`LOG_TAIL`], or less of each once the
//! seat's logs fill their share ([`LogSize`]), read by offsets since the program started
//! ([`LogRead`]); and the source that reads the output into it, throttled
//! once the program has written more than its log keeps ([`THROTTLE`]).
//!
//! Its neighbours: `mod.rs` gives each program a log, and a seat's `dbus-daemon` one
//! (`Programs::bounded_log`); the server lets the throttled sources read again (`../spawn.rs`).

use std::cell::{Cell, RefCell};
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::rc::Rc;
use std::time::Duration;

use calloop::generic::Generic;
use calloop::{Interest, LoopHandle, Mode, PostAction, RegistrationToken};

use crate::mcp::tools::{char_cost, string_cost};
use crate::rest::{Wake, insert_source};
use crate::state::State;

/// How much of the start of a program's output its log keeps: 256 KiB, where a failure to start
/// shows.
pub const LOG_HEAD: u64 = 256 << 10;

/// How much of the newest of a program's output its log keeps, after its first [`LOG_HEAD`]:
/// 1 MiB. What comes between is counted and dropped, so that a program that never stops writing
/// fills neither the disk nor memory: the logs are in `XDG_RUNTIME_DIR`, most often in memory.
pub const LOG_TAIL: u64 = 1 << 20;

/// What the logs of a server's programs may take together before a new program's keeps less
/// (`LogSize::Small`): 32 MiB, 25 whole logs.
///
/// Counted when a program starts, each log that may still grow at its whole size, one whose
/// output ended at what it holds. Past it, the oldest programs that ended are forgotten first,
/// those whose log holds more than a small one would, when that makes room for a whole one; a
/// forgotten program's log takes nothing more, though a tree it left still writes. So the logs of
/// [`MAX_KEPT`](super::MAX_KEPT) programs take 45 MiB at worst, 32 and 103 small ones, where 128
/// whole ones would take 160; and those of the front's 16 seats, with their two buses' daemons'
/// logs, 760 MiB, within the 10 % of memory systemd gives a runtime folder on a machine of 8 GiB
/// (ADR-0222).
pub const LOGS_SHARE: u64 = 32 << 20;

/// How much a log keeps, of its output's start and of its newest: chosen when its program starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LogSize {
    /// [`LOG_HEAD`] and [`LOG_TAIL`].
    Whole,
    /// 64 KiB of each, once the logs fill [`LOGS_SHARE`].
    Small,
}

impl LogSize {
    fn head(self) -> u64 {
        match self {
            LogSize::Whole => LOG_HEAD,
            LogSize::Small => 64 << 10,
        }
    }

    fn tail(self) -> u64 {
        match self {
            LogSize::Whole => LOG_TAIL,
            LogSize::Small => 64 << 10,
        }
    }

    /// The most its file takes.
    pub(super) fn most(self) -> u64 {
        self.head() + self.tail()
    }
}

/// How much of a program's output is read at a time.
const READ_SIZE: usize = 64 * 1024;

/// How often a program's output is read once it has written more than its log keeps.
pub const THROTTLE: Duration = Duration::from_millis(100);

/// A read of a program's log, as `spawn log` gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogRead {
    /// Bytes `from` to `to` of its output, as UTF-8, each invalid sequence replaced by U+FFFD.
    pub text: String,
    /// Where the bytes start and end, in bytes since the program started: a read from `to`
    /// gives the next byte, whatever the text cut; a read of the newest bytes that its text cut
    /// starts later than `max_bytes` asked, at `from`.
    pub from: u64,
    pub to: u64,
    /// Every byte it wrote.
    pub size: u64,
    /// The bytes its log did not keep.
    pub dropped: u64,
    /// Whether its output has ended: every process that held its pipe has closed it.
    pub ended: bool,
}

/// A program's log: its file, which holds its first bytes, the head, then its newest in a ring,
/// the tail, byte `n` past the head at `head + (n - head) % tail`.
#[derive(Debug)]
pub(super) struct ProgramLog {
    file: File,
    keeps: LogSize,
    /// Every byte the program wrote.
    pub(super) size: u64,
    /// The bytes put in the file: `size`, unless a write failed, after which none is.
    written: u64,
    failed: bool,
    pub(super) ended: bool,
    /// Rounds in which its output woke Yuna.
    pub(super) wakes: u64,
}

impl ProgramLog {
    pub(super) fn new(file: File, keeps: LogSize) -> ProgramLog {
        ProgramLog {
            file,
            keeps,
            size: 0,
            written: 0,
            failed: false,
            ended: false,
            wakes: 0,
        }
    }

    /// Where byte `offset` of the output is in the file.
    fn position(&self, offset: u64) -> u64 {
        let head = self.keeps.head();
        if offset < head {
            offset
        } else {
            head + (offset - head) % self.keeps.tail()
        }
    }

    /// How many bytes from byte `offset` lie in the file before its head's end or the ring's
    /// end, whichever comes first.
    fn contiguous_from(&self, offset: u64) -> u64 {
        let head = self.keeps.head();
        if offset < head {
            head - offset
        } else {
            self.keeps.most() - self.position(offset)
        }
    }

    /// The end of the head kept, and the start of the tail kept: equal when nothing was
    /// dropped between.
    fn kept_bounds(&self) -> (u64, u64) {
        let head_end = self.written.min(self.keeps.head());
        let tail_start = head_end.max(self.written.saturating_sub(self.keeps.tail()));
        (head_end, tail_start)
    }

    pub(super) fn kept(&self) -> u64 {
        let (head_end, tail_start) = self.kept_bounds();
        head_end + (self.written - tail_start)
    }

    /// What its file takes, or may yet take while its output goes on.
    pub(super) fn may_take(&self) -> u64 {
        if self.ended {
            self.kept()
        } else {
            self.keeps.most()
        }
    }

    /// Empties its file, which is removed: its program is forgotten. What its output still brings is
    /// counted and dropped.
    pub(super) fn abandon(&mut self) {
        if let Err(error) = self.file.set_len(0) {
            tracing::warn!(%error, "a forgotten program's log keeps its place");
        }
        self.written = 0;
        self.failed = true;
    }

    /// Whether its output goes on past what it keeps: it is read slowly from then on.
    fn is_full(&self) -> bool {
        self.size >= self.keeps.most()
    }

    pub(super) fn dropped(&self) -> u64 {
        self.size - self.kept()
    }

    /// Adds `bytes` the program wrote. A write that fails, the disk full most often, is said
    /// once, and nothing more goes into the file: what came after is dropped.
    pub(super) fn append(&mut self, bytes: &[u8]) {
        self.size += bytes.len() as u64;
        let mut rest = bytes;
        while !rest.is_empty() && !self.failed {
            let room = usize::try_from(self.contiguous_from(self.written)).unwrap_or(usize::MAX);
            let length = room.min(rest.len());
            match self
                .file
                .write_all_at(&rest[..length], self.position(self.written))
            {
                Ok(()) => {
                    self.written += length as u64;
                    rest = &rest[length..];
                }
                Err(error) => {
                    tracing::warn!(%error, "a program's log cannot be written: the rest is dropped");
                    self.failed = true;
                }
            }
        }
    }

    /// Up to `max_bytes` of the bytes kept from byte `from`, or the newest without, as text
    /// that costs `text_budget` at most in a reply's line ([`string_cost`]). Where the text would
    /// pass it, a read from `from` stops earlier, at a character's edge, `to` saying where
    /// ([`decode_within`]); a read of the newest starts later instead, at a character's edge,
    /// `from` saying where, so that it still ends at the newest byte ([`decode_newest_within`]).
    /// A start in the bytes dropped moves to the first kept after; the bytes given never cross
    /// what was dropped, so that they are whole: the next read starts at their end.
    pub(super) fn read(
        &self,
        from: Option<u64>,
        max_bytes: u64,
        text_budget: usize,
    ) -> Result<LogRead, String> {
        let (head_end, tail_start) = self.kept_bounds();
        let mut start = from
            .unwrap_or_else(|| self.written.saturating_sub(max_bytes))
            .min(self.written);
        if (head_end..tail_start).contains(&start) {
            start = tail_start;
        }
        let limit = if start < head_end && head_end < tail_start {
            head_end
        } else {
            self.written
        };
        let end = start.saturating_add(max_bytes).min(limit);
        let mut bytes = vec![0; usize::try_from(end - start).unwrap_or(0)];
        let mut offset = start;
        let mut filled = 0;
        while offset < end {
            let length = self.contiguous_from(offset).min(end - offset) as usize;
            self.file
                .read_exact_at(&mut bytes[filled..filled + length], self.position(offset))
                .map_err(|error| format!("its log cannot be read: {error}"))?;
            filled += length;
            offset += length as u64;
        }
        let (text, text_from, text_to) = match from {
            Some(_) => {
                let (text, taken) = decode_within(&bytes, text_budget);
                (text, start, start + taken as u64)
            }
            None => {
                let (text, skipped) = decode_newest_within(&bytes, text_budget);
                (text, start + skipped as u64, end)
            }
        };
        Ok(LogRead {
            text,
            from: text_from,
            to: text_to,
            size: self.size,
            dropped: self.dropped(),
            ended: self.ended,
        })
    }
}

/// The first of `bytes` as lossy UTF-8, each invalid sequence one U+FFFD as
/// `String::from_utf8_lossy` makes it, as far as the text costs `budget` at most in a reply's
/// line ([`string_cost`]); and how many of `bytes` it holds. It stops at a character's edge, and
/// takes an invalid sequence whole or not at all, so that a read from there neither skips nor
/// repeats a byte. It walks the bytes themselves, never the lossy text: a U+FFFD stands for one
/// to three bytes. A budget of 7 bytes or more always takes something: a character costs 7 at
/// most ([`char_cost`]).
pub(super) fn decode_within(bytes: &[u8], budget: usize) -> (String, usize) {
    let mut text = String::new();
    let mut cost = 0;
    let mut taken = 0;
    for chunk in bytes.utf8_chunks() {
        let valid = chunk.valid();
        let whole = string_cost(valid);
        if cost + whole <= budget {
            text.push_str(valid);
            cost += whole;
            taken += valid.len();
        } else {
            // The chunk passes the budget: its characters, one by one, up to the one that does.
            for character in valid.chars() {
                cost += char_cost(character);
                if cost > budget {
                    return (text, taken);
                }
                text.push(character);
                taken += character.len_utf8();
            }
        }
        let invalid = chunk.invalid();
        if !invalid.is_empty() {
            cost += char_cost(char::REPLACEMENT_CHARACTER);
            if cost > budget {
                return (text, taken);
            }
            text.push(char::REPLACEMENT_CHARACTER);
            taken += invalid.len();
        }
    }
    (text, taken)
}

/// The last of `bytes` as lossy UTF-8, as [`decode_within`] decodes them, as far back as the
/// text costs `budget` at most in a reply's line ([`string_cost`]); and how many of `bytes` it
/// leaves out at their start. It starts at a character's edge, an invalid sequence left out whole
/// or taken whole, so that a read of the bytes before it neither skips nor repeats one. It walks
/// the bytes twice: once for what the whole text would cost, then to leave out, from the start,
/// the characters that pay for what passes the budget, and take the rest.
pub(super) fn decode_newest_within(bytes: &[u8], budget: usize) -> (String, usize) {
    let replacement = char_cost(char::REPLACEMENT_CHARACTER);
    let whole: usize = bytes
        .utf8_chunks()
        .map(|chunk| {
            let replaced = if chunk.invalid().is_empty() {
                0
            } else {
                replacement
            };
            string_cost(chunk.valid()) + replaced
        })
        .sum();
    // What the characters left out must cost together, at least.
    let mut excess = whole.saturating_sub(budget);
    let mut text = String::new();
    let mut skipped = 0;
    for chunk in bytes.utf8_chunks() {
        let valid = chunk.valid();
        let mut kept_from = 0;
        for character in valid.chars() {
            if excess == 0 {
                break;
            }
            excess = excess.saturating_sub(char_cost(character));
            kept_from += character.len_utf8();
        }
        skipped += kept_from;
        text.push_str(&valid[kept_from..]);
        let invalid = chunk.invalid();
        if invalid.is_empty() {
            continue;
        }
        if excess == 0 {
            text.push(char::REPLACEMENT_CHARACTER);
        } else {
            excess = excess.saturating_sub(replacement);
            skipped += invalid.len();
        }
    }
    (text, skipped)
}

/// The tokens of the output sources waiting for the end of a [`THROTTLE`]. A source holds this
/// list, never the loop's handle: a source holding the handle would keep the loop, and Yuna's
/// socket with it, alive for ever.
pub(super) type Throttled = Rc<RefCell<Vec<Rc<Cell<Option<RegistrationToken>>>>>>;

/// Reads a program's output as it comes, into `log`, the source named `wake`; the source goes when
/// the output ends. Once the program has written more than its log keeps, it is read at most
/// [`READ_SIZE`] every [`THROTTLE`]: the source stops reading and joins `throttled`, which the
/// server lets read again at the end of the throttle. A program that writes faster waits on its
/// pipe, rather than keep Yuna reading for what it drops.
pub(super) fn watch_output(
    handle: &LoopHandle<'static, State>,
    wake: Wake,
    output: OwnedFd,
    log: Rc<RefCell<ProgramLog>>,
    throttled: Throttled,
) -> io::Result<()> {
    rustix::io::ioctl_fionbio(&output, true)?;
    let mut buffer = vec![0; READ_SIZE];
    let source: Rc<Cell<Option<RegistrationToken>>> = Rc::default();
    let own_source = source.clone();
    let token = insert_source(
        handle,
        wake,
        Generic::new(output, Interest::READ, Mode::Level),
        move |_, output, _| {
            log.borrow_mut().wakes += 1;
            match rustix::io::read(output.as_fd(), &mut buffer) {
                Ok(0) => {
                    log.borrow_mut().ended = true;
                    Ok(PostAction::Remove)
                }
                Ok(read) => {
                    let mut log = log.borrow_mut();
                    log.append(&buffer[..read]);
                    if !log.is_full() {
                        return Ok(PostAction::Continue);
                    }
                    throttled.borrow_mut().push(own_source.clone());
                    Ok(PostAction::Disable)
                }
                Err(rustix::io::Errno::AGAIN | rustix::io::Errno::INTR) => Ok(PostAction::Continue),
                Err(error) => {
                    tracing::warn!(%error, "a program's output cannot be read");
                    log.borrow_mut().ended = true;
                    Ok(PostAction::Remove)
                }
            }
        },
    )
    .map_err(|e| io::Error::other(e.error.to_string()))?;
    source.set(Some(token));
    Ok(())
}
