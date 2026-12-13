//! The signals of `yuna-init`'s processes. Each ignores every catchable signal it does not need,
//! so that a program's `kill -1`, a terminal's or a process group's signal never ends it, and its
//! programs get every one back at their default. It handles SIGCHLD, and, the tree-mode init and
//! the guardians alone, its parent-death signal: each handler writes a byte to a pipe that the
//! loop watches, so that the loop wakes without a race between a signal and its wait. A
//! namespace's pid 1 handles SIGCHLD alone: the kernel gives a namespace's init no signal from
//! inside it that it does not handle, so no program of the seat can end it.
//!
//! The handlers are set with the C library's `sigaction`, which the standard library links, as
//! `yuna`'s `stop_signal.rs` does; its structure is declared here as glibc and musl lay it out on
//! x86-64 and AArch64, and another target refuses to build. Without `SA_RESTART`: a system call
//! a handler interrupts fails with EINTR, so that a process blocked on a full socket notices its
//! parent's death.
//!
//! Its globals, listed in `crates/map.toml`, are a process of the init's alone: Yuna's process
//! never installs the handlers.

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

/// The write end of the pipe the handlers wake the loop through: set once, before the handlers
/// are installed, and never closed while the process runs.
static WAKE_PIPE: AtomicI32 = AtomicI32::new(-1);

/// A child has ended since the loop last looked.
static CHILD_ENDED: AtomicBool = AtomicBool::new(false);

/// The parent-death signal came. Anyone of the user's may send that signal too: the tree-mode init
/// trusts it, as it would SIGKILL from the same senders; a guardian checks its init's pidfd.
static PARENT_SIGNALLED: AtomicBool = AtomicBool::new(false);

/// The signal a process of the init gets when its parent ends, where it must end its tree before
/// it goes: a guardian's, and the init's in tree mode. SIGKILL for the namespace mode's two
/// processes, where the kernel ends the tree.
pub(crate) const PARENT_DEATH_SIGNAL: Signal = Signal::USR1;

/// The highest signal number, the real-time ones included: Linux's `SIGRTMAX` on x86_64 and
/// aarch64.
const LAST_SIGNAL: c_int = 64;

#[cfg(not(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
)))]
compile_error!(
    "signals.rs declares `struct sigaction` as Linux's C libraries lay it out on x86-64 and \
     AArch64: check its layout on this target before adding it"
);

/// No SIGCHLD when a child stops or continues: only when it ends, so that freezing a program
/// wakes its guardian for nothing.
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

/// Installs the handler of SIGCHLD, and with `parent_death` that of [`PARENT_DEATH_SIGNAL`],
/// and returns the read end of the pipe they write to, which becomes readable when either comes.
/// Once per process, at its start.
pub(crate) fn install_wake_handlers(parent_death: bool) -> io::Result<OwnedFd> {
    let (read, write) = pipe_with(PipeFlags::CLOEXEC | PipeFlags::NONBLOCK)?;
    // Kept open for the life of the process: a handler may run at any time.
    WAKE_PIPE.store(write.into_raw_fd(), Ordering::Relaxed);
    let handler: extern "C" fn(c_int) = on_signal;
    set_action(Signal::CHILD.as_raw(), handler as usize, SA_NOCLDSTOP)?;
    if parent_death {
        set_action(PARENT_DEATH_SIGNAL.as_raw(), handler as usize, 0)?;
    }
    Ok(read)
}

/// Whether a child has ended since the last call: the flag is cleared.
pub(crate) fn take_child_ended() -> bool {
    CHILD_ENDED.swap(false, Ordering::Relaxed)
}

/// Whether the parent-death signal has come: from the kernel, or from anyone of the user's.
pub(crate) fn parent_signalled() -> bool {
    PARENT_SIGNALLED.load(Ordering::Relaxed)
}

/// Reads every byte waiting in the wake pipe, which never blocks.
pub(crate) fn drain_wake(pipe: BorrowedFd<'_>) {
    let mut bytes = [0; 64];
    while let Ok(read) = rustix::io::read(pipe, &mut bytes) {
        if read < bytes.len() {
            return;
        }
    }
}

/// Notes which signal came, then writes one byte to the wake pipe. Only async-signal-safe work:
/// atomic stores and `write(2)`, which rustix makes as a raw system call, without `errno` or a
/// lock.
extern "C" fn on_signal(signal: c_int) {
    if signal == Signal::CHILD.as_raw() {
        CHILD_ENDED.store(true, Ordering::Relaxed);
    } else {
        PARENT_SIGNALLED.store(true, Ordering::Relaxed);
    }
    let fd: RawFd = WAKE_PIPE.load(Ordering::Relaxed);
    if fd < 0 {
        return;
    }
    // SAFETY: `fd` is the pipe's write end, stored by `install_wake_handlers` before any handler
    // was installed, and never closed while the process lives, so it stays open for this borrow.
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
    // installed, its pipe is stored. A number that is no signal, or one the C library keeps, is
    // refused with EINVAL, nothing changed.
    let failed = unsafe { sigaction(number, &action, std::ptr::null_mut()) };
    if failed != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
