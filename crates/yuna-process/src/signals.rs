//! The signals Yuna's processes handle, `yuna`'s own and `yuna-init`'s, through one handler: it
//! notes which signal came, then writes a byte to the pipe its caller watches ([`wake_on`]), so
//! that a loop wakes without a race between a signal and its wait.
//!
//! - **Yuna** watches SIGTERM and SIGINT, which stop it, and SIGCHLD, which tells it a child
//!   ended, each on a pipe of its own. A call the handler interrupts is restarted
//!   ([`Interruption::Restarted`]), as `signal` does on Linux.
//! - **Each process of `yuna-init`** ignores every catchable signal it does not need, so that a
//!   program's `kill -1`, a terminal's or a process group's signal never ends it, and its programs
//!   get every one back at their default ([`set_all_dispositions_but`]). It handles SIGCHLD, and,
//!   the tree-mode init and the guardians alone, its parent-death signal. A call the handler
//!   interrupts fails with EINTR ([`Interruption::Reported`]), so that a process blocked on a
//!   full socket notices its parent's death. A namespace's pid 1 handles SIGCHLD alone: the
//!   kernel gives a namespace's init no signal from inside it that it does not handle, so no
//!   program of the seat can end it.
//!
//! SIGCHLD comes only when a child ends, never when one is stopped or continued (`SA_NOCLDSTOP`),
//! so that a program frozen or slowed wakes nothing.
//!
//! The handlers are set with the C library's `sigaction`, which the standard library links:
//! calloop's own signal source needs the `nix` crate, a dependency the owner has not accepted.
//! Its structure is declared here as glibc and musl lay it out on x86-64 and AArch64, and another
//! target refuses to build rather than pass a wrong layout.
//!
//! Its globals, listed in `crates/map.toml`, are the pipe and the mark of each signal, which the
//! handler reads and writes: it runs where no state is passed.

#![expect(
    unsafe_code,
    reason = "`sigaction`, declared and called, and the handler's borrow of its pipe"
)]

use std::ffi::c_int;
use std::io;
use std::os::fd::{BorrowedFd, IntoRawFd, OwnedFd, RawFd};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use rustix::io::Errno;
use rustix::pipe::{PipeFlags, pipe_with};
use rustix::process::Signal;

/// The highest signal number, the real-time ones included: Linux's `SIGRTMAX` on x86_64 and
/// aarch64.
const LAST_SIGNAL: c_int = 64;

/// How many entries a table by signal number has: from 0, unused, to [`LAST_SIGNAL`].
const SIGNAL_SLOTS: usize = LAST_SIGNAL as usize + 1;

/// The write end of the pipe each signal's handler writes to, by signal number, -1 for none:
/// each set once, before its handler is installed, and never closed while the process runs.
static WAKE_PIPES: [AtomicI32; SIGNAL_SLOTS] = [const { AtomicI32::new(-1) }; SIGNAL_SLOTS];

/// Whether each signal came since its caller last looked, by signal number. The parent-death
/// signal's anyone of the user's may send too: the tree-mode init trusts it, as it would SIGKILL
/// from the same senders; a guardian checks its init's pidfd.
static CAME: [AtomicBool; SIGNAL_SLOTS] = [const { AtomicBool::new(false) }; SIGNAL_SLOTS];

/// The signal a process of the init gets when its parent ends, where it must end its tree before
/// it goes: a guardian's, and the init's in tree mode. SIGKILL for the namespace mode's two
/// processes, where the kernel ends the tree.
pub(crate) const PARENT_DEATH_SIGNAL: Signal = Signal::USR1;

#[cfg(not(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
)))]
compile_error!(
    "signals.rs declares `struct sigaction` as Linux's C libraries lay it out on x86-64 and \
     AArch64: check its layout on this target before adding it"
);

/// Restarts a system call the handler interrupted, as `signal` does on Linux.
const SA_RESTART: c_int = 0x1000_0000;

/// No SIGCHLD when a child stops or continues: only when it ends.
const SA_NOCLDSTOP: c_int = 1;

/// The default action, as the C library's `SIG_DFL`.
const SIG_DFL: usize = 0;

/// The signal ignored, as the C library's `SIG_IGN`.
const SIG_IGN: usize = 1;

/// POSIX's `struct sigaction`, as glibc and musl lay it out on x86-64 and AArch64: the handler,
/// a union whose other member is not used, as a pointer-sized integer; the signals blocked while
/// it runs, a set of 1,024 bits; the flags; and the restorer, which the C library sets itself.
#[repr(C)]
struct SigAction {
    handler: usize,
    mask: [u64; 16],
    flags: c_int,
    restorer: usize,
}

// SAFETY: this declaration matches the C library's own, which the standard library links on
// Linux, with `SigAction` laid out as its `struct sigaction` on the targets allowed above; the
// one call to it is `unsafe`, with its reason.
unsafe extern "C" {
    /// POSIX `sigaction`: `int sigaction(int, const struct sigaction *, struct sigaction *)`.
    /// Async-signal-safe: it may be called between a fork and an exec.
    fn sigaction(signum: c_int, action: *const SigAction, previous: *mut SigAction) -> c_int;
}

/// What a system call a handler of [`wake_on`] interrupts does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interruption {
    /// It is restarted (`SA_RESTART`): Yuna's loop, which looks at its pipes when it wakes.
    Restarted,
    /// It fails with EINTR: a process of `yuna-init`, whose blocking send must notice its
    /// parent's death.
    Reported,
}

/// Installs the handler of each of `signals`: it notes the signal and writes a byte to a new
/// pipe, whose read end is returned, readable once one of them came. SIGCHLD, when it is among
/// them, comes only when a child ends. Once per signal for the process's life: a second call
/// for a signal leaves the first pipe without its writes. A number past 64, Linux's
/// `SIGRTMAX`, or SIGKILL or SIGSTOP, which no handler can catch, is refused.
pub fn wake_on(signals: &[Signal], interruption: Interruption) -> io::Result<OwnedFd> {
    let (read, write) = pipe_with(PipeFlags::CLOEXEC | PipeFlags::NONBLOCK)?;
    // Kept open for the life of the process: a handler may run at any time.
    let write = write.into_raw_fd();
    let mut flags = match interruption {
        Interruption::Restarted => SA_RESTART,
        Interruption::Reported => 0,
    };
    if signals.contains(&Signal::CHILD) {
        flags |= SA_NOCLDSTOP;
    }
    let handler: extern "C" fn(c_int) = on_signal;
    for &signal in signals {
        let slot = slot_of(signal.as_raw()).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("signal {signal:?} has no handler's slot"),
            )
        })?;
        WAKE_PIPES[slot].store(write, Ordering::Relaxed);
        set_action(signal.as_raw(), handler as usize, flags)?;
    }
    Ok(read)
}

/// Reads every byte waiting in a pipe [`wake_on`] made, which never blocks.
pub fn drain(pipe: BorrowedFd<'_>) {
    let mut bytes = [0; 64];
    while let Ok(read) = rustix::io::read(pipe, &mut bytes) {
        if read < bytes.len() {
            return;
        }
    }
}

/// The slot of signal `number` in the tables: none for a number no handler can take.
fn slot_of(number: c_int) -> Option<usize> {
    let catchable = number != Signal::KILL.as_raw() && number != Signal::STOP.as_raw();
    usize::try_from(number)
        .ok()
        .filter(|&slot| catchable && (1..SIGNAL_SLOTS).contains(&slot))
}

/// What a signal does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Disposition {
    /// Its default action.
    Default,
    /// Nothing: it is dropped.
    Ignored,
}

/// Sets every signal that can be caught, the real-time ones included, to `disposition`, but those
/// of `kept`, which keep theirs. Only system calls through the C library, which allocate nothing:
/// it may run between a fork and an exec, in a child of a process with threads. The numbers the C
/// library keeps for itself (glibc's 32 and 33), which it refuses, are left as they are.
pub(crate) fn set_all_dispositions_but(
    kept: &[Signal],
    disposition: Disposition,
) -> io::Result<()> {
    let handler = match disposition {
        Disposition::Default => SIG_DFL,
        Disposition::Ignored => SIG_IGN,
    };
    for number in 1..=LAST_SIGNAL {
        let uncatchable = number == Signal::KILL.as_raw() || number == Signal::STOP.as_raw();
        if uncatchable || kept.iter().any(|signal| signal.as_raw() == number) {
            continue;
        }
        match set_action(number, handler, 0) {
            Ok(()) => {}
            Err(error) if error.raw_os_error() == Some(Errno::INVAL.raw_os_error()) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Installs, in a process of `yuna-init`, the handler of SIGCHLD, and with `parent_death` that of
/// [`PARENT_DEATH_SIGNAL`], and returns the read end of the pipe they write to, which becomes
/// readable when either comes. Once per process, at its start.
pub(crate) fn install_wake_handlers(parent_death: bool) -> io::Result<OwnedFd> {
    if parent_death {
        wake_on(
            &[Signal::CHILD, PARENT_DEATH_SIGNAL],
            Interruption::Reported,
        )
    } else {
        wake_on(&[Signal::CHILD], Interruption::Reported)
    }
}

/// Whether a child has ended since the last call: the mark is cleared.
pub(crate) fn take_child_ended() -> bool {
    slot_of(Signal::CHILD.as_raw()).is_some_and(|slot| CAME[slot].swap(false, Ordering::Relaxed))
}

/// Whether the parent-death signal has come: from the kernel, or from anyone of the user's.
pub(crate) fn parent_signalled() -> bool {
    slot_of(PARENT_DEATH_SIGNAL.as_raw()).is_some_and(|slot| CAME[slot].load(Ordering::Relaxed))
}

/// Notes which signal came, then writes one byte to its pipe. Only async-signal-safe work:
/// atomic loads and stores, and `write(2)`, which rustix makes as a raw system call, without
/// `errno` or a lock.
extern "C" fn on_signal(signal: c_int) {
    let Some(slot) = slot_of(signal) else {
        return;
    };
    CAME[slot].store(true, Ordering::Relaxed);
    let fd: RawFd = WAKE_PIPES[slot].load(Ordering::Relaxed);
    if fd < 0 {
        return;
    }
    // SAFETY: `fd` is a pipe's write end, stored by `wake_on` before this signal's handler was
    // installed, and never closed while the process lives, so it stays open for this borrow.
    let pipe = unsafe { BorrowedFd::borrow_raw(fd) };
    // The pipe never blocks; a full pipe already holds a byte that wakes the loop.
    let _ = rustix::io::write(pipe, &[1]);
}

/// Sets the action of signal `number`: `handler` is [`SIG_DFL`], [`SIG_IGN`] or [`on_signal`],
/// and `flags` the C library's own flags, `SA_SIGINFO` never among them.
fn set_action(number: c_int, handler: usize, flags: c_int) -> io::Result<()> {
    let action = SigAction {
        handler,
        // No other signal is blocked while the handler runs.
        mask: [0; 16],
        flags,
        restorer: 0,
    };
    // SAFETY: `sigaction` is declared with its C signature, and `action` is a valid `struct
    // sigaction` for the whole call, laid out as the C library's: its handler is `SIG_DFL`,
    // `SIG_IGN` or `on_signal`, an `extern "C" fn(c_int)` that does only async-signal-safe work,
    // as this function's callers alone pass; its mask is empty, its flags the C library's own
    // values without `SA_SIGINFO`, so that the handler is called with one argument. The previous
    // action is not asked for: a null pointer, which POSIX allows. Before `on_signal` is
    // installed for a signal, its pipe is stored. A number that is no signal, or one the C
    // library keeps, is refused with EINVAL, nothing changed.
    let failed = unsafe { sigaction(number, &action, std::ptr::null_mut()) };
    if failed != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_catchable_signals_have_a_slot() {
        assert_eq!(slot_of(Signal::TERM.as_raw()), Some(15));
        assert_eq!(slot_of(LAST_SIGNAL), Some(64));
        assert_eq!(slot_of(Signal::KILL.as_raw()), None);
        assert_eq!(slot_of(Signal::STOP.as_raw()), None);
        assert_eq!(slot_of(0), None);
        assert_eq!(slot_of(LAST_SIGNAL + 1), None);
        assert_eq!(slot_of(-1), None);
    }
}
