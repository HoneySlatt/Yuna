//! The processes under Yuna outside its seats, found through `/proc`, and their ends: Xwayland,
//! the seats' accessibility buses' daemons, and what they start, which Yuna, subreaper, adopts.
//! The seats' programs are their inits' (`inits.rs`); a seat's init is Yuna's child, so its tree
//! is left apart here while Yuna stops on purpose (`../spawn.rs`).
//!
//! A process is signalled through a pidfd checked to name the very process `/proc` showed, never
//! one that took its pid since; SIGTERM is followed at once by SIGCONT, as systemd does, so that
//! a stopped process ends at once rather than at SIGKILL. The processes are read through their
//! `children` files, and read again from the whole of `/proc` when those show none
//! ([`yuna_process::living_under_confirmed`]): a file may skip a process as its siblings end, and
//! Yuna's stop decides from an empty reading that none is left. Every child is reaped once SIGCHLD
//! has come, never polled; the status of one that is not a seat's init, an Xwayland's or a
//! daemon's, goes back to its owner, whose own wait on it then finds it reaped.
//!
//! The fatal path ([`end_after_panic`]) has no state: a panic of Yuna's state stops it at once
//! ([ADR-0080](../../../../../docs/adr/0080-what-survives-a-failure-and-yunas-own-panics.md)),
//! and the hook ends every process under Yuna, the seats' included, with the same signals and the
//! same walk through `/proc`, its waits slept; SIGKILL to a seat's init ends its seat whatever it
//! held. It then removes the folder and the seats' homes.

use std::path::Path;
use std::time::{Duration, Instant};

use rustix::process::{Signal, WaitOptions, WaitStatus};
use yuna_process::living_under_confirmed;

use super::folder::remove_folder;
use super::homes::remove_linked_homes;

/// How long the programs have, once Yuna stops, between SIGTERM and SIGKILL.
pub const END_GRACE: Duration = Duration::from_secs(2);

/// How long Yuna waits, after SIGKILL, for the killed to be reaped.
pub const KILL_WAIT: Duration = Duration::from_secs(1);

/// How often the fatal path, which has no event loop to wake it, looks again whether the
/// processes it signalled have ended: each look reads `/proc`.
const ENDING_POLL: Duration = Duration::from_millis(10);

/// The pid of Yuna's own process, as its `/proc` shows it.
fn yuna() -> i32 {
    rustix::process::getpid().as_raw_nonzero().get()
}

/// Sends `signal` to every living process under Yuna but those under `apart`, the seats' inits,
/// found through `/proc`, as [`send_ending_signal`] does; returns how many there were, none only
/// once the whole of `/proc` confirms it.
pub fn signal_all(signal: Signal, apart: &[i32]) -> usize {
    let living = living_under_confirmed(yuna(), apart);
    if !living.is_empty() {
        tracing::info!(
            processes = living.len(),
            ?signal,
            "ending the processes under Yuna"
        );
    }
    for process in &living {
        send_ending_signal(process, signal);
    }
    living.len()
}

/// Sends `signal` to `process`, checked to be that very process; after SIGTERM, SIGCONT too, as
/// systemd does: a stopped process acts on SIGTERM only once continued, and would otherwise wait
/// for SIGKILL.
fn send_ending_signal(process: &yuna_process::Process, signal: Signal) {
    if process.signal(signal) && signal == Signal::TERM {
        process.signal(Signal::CONT);
    }
}

/// Whether a process still runs under Yuna, those under `apart` left out: none only once the
/// whole of `/proc` confirms it.
pub fn any_alive(apart: &[i32]) -> bool {
    !living_under_confirmed(yuna(), apart).is_empty()
}

/// Reaps every child of Yuna's that has ended, without waiting, and gives `ended` each one's pid
/// and status.
pub(super) fn reap_children(mut ended: impl FnMut(rustix::process::Pid, WaitStatus)) {
    loop {
        // `wait`, POSIX's `waitpid(-1)`: any child. rustix's `waitpid(None)` is `waitpid(0)`, the
        // children of Yuna's own process group alone, and the seats' inits lead their own.
        match rustix::process::wait(WaitOptions::NOHANG) {
            Ok(Some((pid, status))) => ended(pid, status),
            Ok(None) => return,
            Err(rustix::io::Errno::INTR) => continue,
            // ECHILD: no child left.
            Err(_) => return,
        }
    }
}

/// Ends every process under Yuna, then removes the seats' homes, through the link `folder`
/// holds, and `folder`, the programs' folder: what `yuna mcp` does for its fatal path, on the
/// thread whose panic stops Yuna
/// ([ADR-0080](../../../../../docs/adr/0080-what-survives-a-failure-and-yunas-own-panics.md),
/// [ADR-0105](../../../../../docs/adr/0105-an-agents-programs-on-a-throwaway-home.md)).
/// It touches neither the compositor nor the server, which the panic may have left half
/// changed: with no event loop to serve the programs' clients or to wake it, it sleeps 10 ms
/// (`ENDING_POLL`) between looks. SIGTERM first, then SIGKILL [`END_GRACE`] later to those left,
/// sent again at each look, each reaped as it ends; it returns once none is left, [`KILL_WAIT`]
/// after SIGKILL at most, at once when none ran. A seat's init ignores SIGTERM: a seat that
/// started a program waits for SIGKILL, [`END_GRACE`] after.
pub fn end_after_panic(folder: &Path) {
    'stages: for (signal, wait) in [(Signal::TERM, END_GRACE), (Signal::KILL, KILL_WAIT)] {
        if signal_all(signal, &[]) == 0 {
            break;
        }
        let until = Instant::now() + wait;
        loop {
            // A process may fork between the walk and its own SIGKILL: each look kills again.
            if signal == Signal::KILL {
                signal_all(Signal::KILL, &[]);
            }
            reap_children(|_, _| {});
            if !any_alive(&[]) {
                break 'stages;
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            std::thread::sleep(left.min(ENDING_POLL));
        }
    }
    remove_linked_homes(folder);
    remove_folder(folder);
}
