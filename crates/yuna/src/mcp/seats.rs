//! The `seat` tool: an agent's seats created, listed and closed
//! ([ADR-0095](../../../../docs/adr/0095-an-agents-seat-through-mcp-its-tools-input-keyboard-layouts-and-closing.md),
//! [ADR-0117](../../../../docs/adr/0117-an-agents-seat-through-mcp-tools-input-keyboard-text-and-closing.md),
//! [ADR-0174](../../../../docs/adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md)).
//!
//! `seat close` releases what the seat holds, removes its socket, ends its clients, its outputs
//! and its place in the layout at once, then ends its processes: every process of the seat's
//! init, its programs' trees and what they left, gets SIGTERM and SIGCONT through the init, and
//! each of the seat's two `dbus-daemon`s, its accessibility bus's and its session bus's, through
//! its pidfd; [`END_GRACE`] later, the init is killed, which in namespace mode ends the whole
//! namespace, and the daemons get SIGKILL. It is answered once they are gone, [`KILL_WAIT`]
//! after SIGKILL at most, with the processes it found, as Yuna sees them, ended or left running.
//!
//! Apart because a closing outlives its call: its stages run in later rounds, on timers of their
//! own, and Yuna's stop answers those still running (`mod.rs`). Its neighbours: `mod.rs` checks
//! the seat every other tool names; `outputs.rs` reads the mode of a new seat's output;
//! `waits.rs` fails the calls waiting on a seat that closes.

use std::os::fd::{AsFd, OwnedFd};
use std::time::Duration;

use calloop::RegistrationToken;
use calloop::timer::{TimeoutAction, Timer};
use rustix::process::{Pid, Signal};
use serde_json::{Map, Value, json};
use yuna_process::{Process, has_exited};
use yuna_types::SeatId;

use super::Server;
use super::programs::{END_GRACE, KILL_WAIT};
use super::protocol::Revision;
use super::tools::{self, SeatCall, ToolResult};
use crate::ClockMode;
use crate::output::OutputMode;
use crate::rest::{Source, Wake, insert_source};
use crate::state::OWNER_SEAT;

/// A `seat close` waiting for the seat's processes to end.
#[derive(Debug)]
pub(super) struct SeatClosing {
    key: u64,
    /// The reply it owes, unless cancelled: then the seat still closes, unanswered.
    pub(super) reply: Option<ClosingReply>,
    seat: SeatId,
    /// The seat's processes found as it closed, its init's and its guardians apart, in the order
    /// they were found: what its result names.
    found: Vec<Process>,
    /// The seat's buses' daemons, outside its init: each one's pid, and a pidfd that names it.
    daemons: Vec<(Pid, OwnedFd)>,
    /// Whether SIGKILL was sent: the last stage.
    killed: bool,
    /// The timer of its stage, once armed.
    pub(super) timer: Option<RegistrationToken>,
}

/// The reply a seat's closing owes.
#[derive(Debug)]
pub(super) struct ClosingReply {
    /// The request.
    pub(super) id: Value,
    revision: Revision,
    /// The bytes reserved for its answer's line ([`tools::closing_reservation`]): never refused,
    /// it counts in what Yuna holds for its client while the closing waits.
    reserved: usize,
}

impl SeatClosing {
    /// The bytes reserved for its answer, while it owes one.
    pub(super) fn reserved(&self) -> Option<usize> {
        self.reply.as_ref().map(|reply| reply.reserved)
    }

    /// Whether every one of its daemons has ended, or it had none.
    fn daemons_ended(&self) -> bool {
        self.daemons
            .iter()
            .all(|(_, pidfd)| has_exited(pidfd.as_fd()).unwrap_or(true))
    }
}

/// Sends `signal` to the process `pidfd` names, never another that took its pid; after SIGTERM,
/// SIGCONT too, so that a stopped process acts on it at once.
fn send_through_pidfd(pidfd: &OwnedFd, signal: Signal) {
    if rustix::process::pidfd_send_signal(pidfd, signal).is_ok() && signal == Signal::TERM {
        let _ = rustix::process::pidfd_send_signal(pidfd, Signal::CONT);
    }
}

impl Server {
    /// `seat`: the result now, or none when a closing waits for the seat's processes.
    pub(super) fn seat(
        &mut self,
        id: &Value,
        revision: Revision,
        arguments: Map<String, Value>,
    ) -> Option<ToolResult> {
        let call = match tools::arguments(arguments) {
            Ok(call) => call,
            Err(reason) => return Some(ToolResult::failed(reason)),
        };
        Some(match call {
            SeatCall::Create {
                width,
                height,
                rate,
                scale,
                vrr_min,
                hdr,
            } => match self.mode_of(width, height, rate, scale, vrr_min, hdr) {
                Ok(mode) => match self.check_output_size(&mode) {
                    Ok(()) => self.create_seat(mode),
                    Err(failed) => failed,
                },
                Err(failed) => failed,
            },
            SeatCall::List {} => {
                let seats: Vec<Value> = self
                    .compositor
                    .seats()
                    .into_iter()
                    .filter(|&seat| seat != OWNER_SEAT)
                    .map(|seat| self.seat_json(seat))
                    .collect();
                ToolResult::done(json!({ "seats": seats }))
            }
            SeatCall::Close { seat } => match self.agent_seat(seat) {
                Ok(seat) => return self.close_seat(id, revision, seat),
                Err(failed) => failed,
            },
        })
    }

    /// Creates a seat, its output and, with programs, its socket; nothing is left of it when a
    /// step fails.
    fn create_seat(&mut self, mode: OutputMode) -> ToolResult {
        let has_agent_seat = self
            .compositor
            .seats()
            .iter()
            .any(|&seat| seat != OWNER_SEAT);
        if self.compositor.clock_mode() == ClockMode::Manual && has_agent_seat {
            return ToolResult::failed(
                "a Yuna on a manual clock holds one seat, whose agent steps its clock: close \
                 it, or start another `yuna mcp`",
            );
        }
        let seat = match self.compositor.add_seat() {
            Ok(seat) => seat,
            Err(error) => return ToolResult::failed(error.to_string()),
        };
        let made = self
            .compositor
            .add_output(seat, mode)
            .and_then(|_| match &self.programs {
                Some((programs, _)) => {
                    let path = programs.socket_path(seat);
                    self.compositor.listen_for_seat(seat, path.clone())?;
                    Ok(Some(path))
                }
                None => Ok(None),
            });
        match made {
            Ok(_) => ToolResult::done(self.seat_json(seat)),
            Err(error) => {
                if let Err(undo) = self.compositor.remove_seat(seat) {
                    tracing::error!(%undo, seat = seat.0, "a seat half made is left");
                }
                ToolResult::failed(error.to_string())
            }
        }
    }

    /// A seat, as the tools give it: its handle, the pid of its Yuna, which measures read, its
    /// outputs, its socket, its windows' and running programs' counts, and how its programs are
    /// contained once its first program has started its init, null before
    /// ([ADR-0174](../../../../docs/adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md)).
    fn seat_json(&self, seat: SeatId) -> Value {
        let outputs: Vec<Value> = self
            .compositor
            .output_descriptions()
            .iter()
            .filter(|output| output.seat == seat)
            .map(tools::output_json)
            .collect();
        let windows = self
            .compositor
            .windows()
            .iter()
            .filter(|window| window.seat == seat)
            .count();
        let (socket, running, containment) = match &self.programs {
            Some((programs, _)) => (
                Some(programs.socket_path(seat)),
                programs
                    .list(seat)
                    .iter()
                    .filter(|program| program.end.is_none())
                    .count(),
                programs.seat_containment(seat),
            ),
            None => (None, 0, None),
        };
        json!({
            "seat": seat.0,
            "pid": std::process::id(),
            "outputs": outputs,
            "socket": socket,
            "windows": windows,
            "programs_running": running,
            "containment": containment.map(tools::containment_name),
        })
    }

    /// Closes `seat`: what the compositor holds of it at once, then its processes, SIGTERM
    /// first, through its init. Answered now when none is left, else once they end
    /// (`answer_closings_done`).
    fn close_seat(&mut self, id: &Value, revision: Revision, seat: SeatId) -> Option<ToolResult> {
        let daemons = self.accessibility.daemons(seat);
        if let Err(error) = self.compositor.remove_seat(seat) {
            return Some(ToolResult::failed(error.to_string()));
        }
        self.fail_waits_of(seat);
        let handle = self.compositor.loop_handle();
        let mut found = Vec::new();
        if let Some((programs, _)) = &mut self.programs {
            programs.unpace_seat(&handle, seat);
            found = programs.seat_processes(seat);
            programs.terminate_seat(&handle, seat);
        }
        for (_, pidfd) in &daemons {
            send_through_pidfd(pidfd, Signal::TERM);
        }
        tracing::info!(
            seat = seat.0,
            processes = found.len() + daemons.len(),
            "ending a seat's processes"
        );
        // Never refused: the seat is gone already, and its processes are being ended.
        let mut closing = SeatClosing {
            key: self.next_wait,
            reply: Some(ClosingReply {
                id: id.clone(),
                revision,
                reserved: tools::closing_reservation(id),
            }),
            seat,
            found,
            daemons,
            killed: false,
            timer: None,
        };
        if self.closing_done(&closing) {
            return Some(self.closing_answer(closing));
        }
        match self.arm_closing_stage(closing.key, seat, END_GRACE) {
            Ok(timer) => closing.timer = Some(timer),
            Err(error) => {
                // Without a timer, nothing would send SIGKILL: the seat ends now.
                tracing::warn!(%error, "a seat's processes are killed at once");
                for (_, pidfd) in &closing.daemons {
                    send_through_pidfd(pidfd, Signal::KILL);
                }
                return Some(self.closing_answer(closing));
            }
        }
        self.next_wait += 1;
        self.closings.push(closing);
        None
    }

    /// Arms the timer that ends `seat`'s closing's stage `after` from now.
    fn arm_closing_stage(
        &self,
        key: u64,
        seat: SeatId,
        after: Duration,
    ) -> Result<RegistrationToken, calloop::Error> {
        let events = self.events.clone();
        insert_source(
            &self.compositor.loop_handle(),
            Wake::of_seat(Source::SeatClosing, seat),
            Timer::from_duration(after),
            move |_, _, _| {
                events.borrow_mut().closings_due.push(key);
                TimeoutAction::Drop
            },
        )
        .map_err(|e| e.error)
    }

    /// A closing's stage is up: after SIGTERM, the seat's init is killed, every process of the
    /// seat with it, those started meanwhile included, and the daemons get SIGKILL; after
    /// SIGKILL, the closing is answered with what is left.
    pub(super) fn closing_stage_up(&mut self, key: u64) {
        let Some(index) = self.closings.iter().position(|closing| closing.key == key) else {
            return;
        };
        // The timer that came has dropped itself.
        self.closings[index].timer = None;
        if self.closings[index].killed {
            let closing = self.closings.remove(index);
            self.answer_closing(closing);
            return;
        }
        let handle = self.compositor.loop_handle();
        let closing = &mut self.closings[index];
        if let Some((programs, _)) = &mut self.programs {
            // Those started since the closing began are named too.
            for process in programs.seat_processes(closing.seat) {
                let named =
                    |known: &Process| known.pid == process.pid && known.started == process.started;
                if !closing.found.iter().any(named) {
                    closing.found.push(process);
                }
            }
            programs.end_seat(&handle, closing.seat);
        }
        for (_, pidfd) in &closing.daemons {
            send_through_pidfd(pidfd, Signal::KILL);
        }
        closing.killed = true;
        if closing.daemons_ended() {
            let closing = self.closings.remove(index);
            self.answer_closing(closing);
            return;
        }
        let seat = closing.seat;
        match self.arm_closing_stage(key, seat, KILL_WAIT) {
            Ok(timer) => self.closings[index].timer = Some(timer),
            Err(_) => {
                let closing = self.closings.remove(index);
                self.answer_closing(closing);
            }
        }
    }

    /// Whether every process `closing` waits for has ended: its daemons, its seat's programs'
    /// trees, as the seat's init told, and the processes left under no program, read in `/proc`
    /// only once the others have ended, since this runs at each round's end while the seat
    /// closes.
    fn closing_done(&self, closing: &SeatClosing) -> bool {
        closing.daemons_ended()
            && !self
                .programs
                .as_ref()
                .is_some_and(|(programs, _)| programs.seat_runs(closing.seat))
    }

    /// Answers each closing whose processes have all ended.
    pub(super) fn answer_closings_done(&mut self) {
        let mut index = 0;
        while index < self.closings.len() {
            if !self.closing_done(&self.closings[index]) {
                index += 1;
                continue;
            }
            let closing = self.closings.remove(index);
            if let Some(timer) = closing.timer {
                self.compositor.loop_handle().remove(timer);
            }
            self.answer_closing(closing);
        }
    }

    /// Answers `closing`, unless it was cancelled: its seat's init is ended first, every process
    /// of the seat with it, when it was not yet.
    pub(super) fn answer_closing(&mut self, mut closing: SeatClosing) {
        let reply = closing.reply.take();
        let result = self.closing_answer(closing);
        if let Some(reply) = reply {
            self.answer_waited(reply.id, reply.revision, reply.reserved, result);
        }
    }

    /// Ends `closing`'s seat's init, when it was not yet, and gives the closed seat's result.
    fn closing_answer(&mut self, closing: SeatClosing) -> ToolResult {
        if let Some((programs, _)) = &mut self.programs {
            programs.end_seat(&self.compositor.loop_handle(), closing.seat);
        }
        self.seat_closed(closing.seat, &closing.found, &closing.daemons)
    }

    /// A closed seat's result: the pids of the processes `found` and of its `daemons`, as Yuna
    /// sees them, ended or left running, [`MAX_CLOSING_PIDS`](tools::MAX_CLOSING_PIDS) of each
    /// at most, with their counts; its programs are forgotten, their logs deleted, and its home
    /// removed.
    fn seat_closed(
        &mut self,
        seat: SeatId,
        found: &[Process],
        daemons: &[(Pid, OwnedFd)],
    ) -> ToolResult {
        self.resolve_arrivals();
        if let Some((programs, _)) = &mut self.programs {
            programs.forget_seat(seat);
        }
        let mut ended = Vec::new();
        let mut left = Vec::new();
        for process in found {
            if process.still_runs() {
                left.push(process.pid);
            } else {
                ended.push(process.pid);
            }
        }
        for (pid, pidfd) in daemons {
            let pid = pid.as_raw_nonzero().get();
            if has_exited(pidfd.as_fd()).unwrap_or(true) {
                ended.push(pid);
            } else {
                left.push(pid);
            }
        }
        tracing::info!(seat = seat.0, left = left.len(), "seat closed");
        ToolResult::done(tools::seat_closed_json(seat, &ended, &left))
    }
}
