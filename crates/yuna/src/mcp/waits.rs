//! The `windows`, `events` and `rest` tools, which may wait, and what every call that waits
//! shares: the bound on them, their timers, and what ends one: its time up, its cancellation,
//! its seat closed.
//!
//! A `windows` or `events` call that waits is answered once the layout has placed the window, or
//! the round that recorded the event has ended. On a manual clock, the window is placed only once
//! the clock moves to its output's refresh. A `rest` call with `wait_ms` counts what wakes Yuna
//! until its time is up, its own timer left out (`crate::rest`). At most [`MAX_WAITING_CALLS`]
//! calls wait at once: `windows`, `events`, `rest`, `clipboard get`, `spawn` waiting for its
//! seat's accessibility bus and `accessibility` together.
//!
//! Each call that may wait, those and `capture`, and a seat's closing that answers, reserves its
//! answer's worst line when it starts, and keeps it in its own record until it is answered or
//! dropped (`tools/reservations.rs`,
//! [ADR-0179](../../../../docs/adr/0179-replies-bounded-in-bytes-reserved-at-a-calls-start.md)).
//! When a call starts, the reservations are summed over the records, with the answers held
//! (`Server::promised_now`): a call whose own would take the sum past [`MAX_PROMISED`] is refused
//! at once, saying what is reserved (`Server::reserve`). No count is kept apart, so that a call
//! ended by any path, answered, timed out, cancelled, failed with its seat or dropped as Yuna
//! stops, gives its reservation back with its record. A seat's closing is never refused: once its
//! seat is gone, a refusal would leave its programs without their last SIGKILL.
//!
//! What happens on agents' seats is recorded once a round in each seat's log, `events.rs`: the
//! compositor's events, built from what changed since the last round
//! (`Compositor::take_events`), a client that left with the program it belongs to and the
//! protocol error it was ended for, which the program keeps for `spawn list`; and the programs
//! reaped. An `events` call reads it from the agent's cursor, or waits, as `windows` does, for a
//! first event that matches, answered at the end of the round that recorded it.
//!
//! The other calls that wait belong to their tools' modules: `clipboard get` to `clipboard.rs`,
//! `capture` to `captures.rs`, `accessibility` and `spawn start` with accessibility to
//! `spawn.rs`; this module ends them too when their time is up, they are cancelled or their seat
//! closes.

use std::time::Duration;

use calloop::RegistrationToken;
use calloop::timer::{TimeoutAction, Timer};
use serde_json::{Map, Value, json};
use yuna_ipc::Event;
use yuna_types::{SeatId, WindowId};

use super::Server;
use super::captures::CaptureStage;
use super::clipboard::ReadEnd;
use super::events::{Kind, MAX_EVENTS_PER_REPLY};
use super::programs::ProgramWakes;
use super::protocol::Revision;
use super::tools::{
    self, EventsCall, MAX_PROMISED, MAX_WAIT, MAX_WAITING_CALLS, MAX_WINDOWS_PER_PAGE, RestCall,
    TextBudget, ToolResult, WindowsCall, text_block_cost,
};
use crate::compositor::{Compositor, PageAsk, WindowDescription, WindowPage};
use crate::rest::{RestCounts, Source, Wake, insert_source};
use crate::state::OWNER_SEAT;

/// A `windows` call waiting for a window.
#[derive(Debug)]
pub(super) struct WindowWait {
    key: u64,
    id: Value,
    revision: Revision,
    /// The bytes reserved for its answer's line ([`tools::listing_reservation`]).
    reserved: usize,
    call: WindowsCall,
    timer: RegistrationToken,
}

/// An `events` call waiting for a first event of `seat` after `after` that `kinds` take.
#[derive(Debug)]
pub(super) struct EventWait {
    key: u64,
    id: Value,
    revision: Revision,
    /// The bytes reserved for its answer's line ([`tools::listing_reservation`]).
    reserved: usize,
    seat: SeatId,
    after: u64,
    kinds: Option<Vec<Kind>>,
    timer: RegistrationToken,
}

/// A `rest` call counting what wakes Yuna until its time is up: what was counted when it came,
/// its seat's or every seat's.
#[derive(Debug)]
pub(super) struct RestWait {
    key: u64,
    id: Value,
    revision: Revision,
    /// The bytes reserved for its answer's line ([`tools::listing_reservation`]).
    reserved: usize,
    seat: Option<SeatId>,
    wait_ms: u64,
    since: RestCounts,
    programs: Vec<ProgramWakes>,
    timer: RegistrationToken,
}

/// A page of `windows`' reply: its windows, and the cursor of the next page while more wait.
#[derive(Debug, Default)]
struct WindowsPage {
    windows: Vec<Value>,
    next: Option<u64>,
    /// Whether it stopped before a window that would take its text block past
    /// [`MAX_TEXT_REPLY`](tools::MAX_TEXT_REPLY): it then gives `next`, whether the call pages or
    /// not.
    cut: bool,
}

impl WindowsPage {
    /// The reply to `call`: its windows, with `next` when the call pages or the page was cut.
    fn json(self, call: &WindowsCall) -> Value {
        let mut reply = json!({ "windows": self.windows });
        if call.pages() || self.cut {
            reply["next"] = json!(self.next);
        }
        reply
    }
}

/// What `call` asks of the compositor's walk of windows (`Compositor::windows_pages`): its seat's
/// windows after its cursor, in id order, that its filters take, [`WindowsCall::page_size`] at
/// most.
fn page_ask(call: &WindowsCall) -> PageAsk<'_> {
    PageAsk {
        seat: SeatId(call.seat),
        after: call.after.map(WindowId),
        limit: call.page_size(),
        app_id: call.app_id.as_deref(),
        pid: call.pid,
    }
}

/// `page`, the compositor's answer to `call`, as `call`'s reply gives it: its windows, and the
/// last one's id as the next page's cursor when more windows match after it. It stops before the
/// window that would take the reply's text block past [`MAX_TEXT_REPLY`](tools::MAX_TEXT_REPLY),
/// its first window apart ([`TextBudget`]), and gives the last window's id as the cursor then:
/// titles of control characters cost 7 bytes each in the line, so that a page of 128 windows
/// may pass it, and a call without a page lists every window of its seat.
fn page_reply(compositor: &Compositor, call: &WindowsCall, page: &WindowPage) -> WindowsPage {
    // The reply with no window, `next` at its widest: what each window adds to.
    let mut budget = TextBudget::new(text_block_cost(&json!({ "windows": [], "next": u64::MAX })));
    let mut windows = Vec::new();
    let mut last_given = None;
    let mut cut = false;
    for window in &page.windows {
        let described = window_json(compositor, call, window);
        let comma = usize::from(!windows.is_empty());
        if !budget.take(text_block_cost(&described) + comma) {
            cut = true;
            break;
        }
        windows.push(described);
        last_given = Some(window.id.0);
    }
    let next = if cut || page.more { last_given } else { None };
    WindowsPage { windows, next, cut }
}

/// `window` as `call` asks for it: with its surfaces' colours when it asks for them.
fn window_json(compositor: &Compositor, call: &WindowsCall, window: &WindowDescription) -> Value {
    let colours = call.colour.then(|| compositor.window_colours(window.id));
    tools::window_json(window, colours.as_deref())
}

impl Server {
    /// `windows`: the result now, or none when the call waits.
    pub(super) fn windows(
        &mut self,
        id: &Value,
        revision: Revision,
        arguments: Map<String, Value>,
    ) -> Option<ToolResult> {
        let call: WindowsCall = match tools::arguments(arguments) {
            Ok(call) => call,
            Err(reason) => return Some(ToolResult::failed(reason)),
        };
        if let Err(failed) = self.agent_seat(call.seat) {
            return Some(failed);
        }
        let wait = Duration::from_millis(call.wait_ms);
        if wait > MAX_WAIT {
            return Some(ToolResult::failed(format!(
                "wait_ms is at most {}",
                MAX_WAIT.as_millis()
            )));
        }
        if call
            .limit
            .is_some_and(|limit| !(1..=MAX_WINDOWS_PER_PAGE).contains(&limit))
        {
            return Some(ToolResult::failed(format!(
                "limit is 1 to {MAX_WINDOWS_PER_PAGE}"
            )));
        }
        let found = self.compositor.windows_pages(&[page_ask(&call)]);
        let found = found.into_iter().next().unwrap_or_default();
        let page = page_reply(&self.compositor, &call, &found);
        // A window that matches but waits for its place is answered once placed, as one that
        // opens later is.
        let placed = !self.compositor.arrangement_pending();
        if wait.is_zero() || (!page.windows.is_empty() && placed) {
            return Some(ToolResult::done(page.json(&call)));
        }
        let reserved = match self.reserve_waiting(tools::listing_reservation(id)) {
            Ok(reserved) => reserved,
            Err(refused) => return Some(refused),
        };
        let key = self.next_wait;
        let timer = match self.arm_wait_timer(key, wait, Source::WaitingCall) {
            Ok(timer) => timer,
            Err(error) => return Some(ToolResult::failed(error.to_string())),
        };
        self.next_wait += 1;
        self.waits.push(WindowWait {
            key,
            id: id.clone(),
            revision,
            reserved,
            call,
            timer,
        });
        None
    }

    /// Answers each waiting call a window now matches, in the order they came. One walk of the
    /// windows finds every call's page (`Compositor::windows_pages`): a round reads each
    /// window's state once, and its application id and process once at most, however many calls
    /// wait.
    pub(super) fn answer_waits(&mut self) {
        let asks: Vec<PageAsk<'_>> = self.waits.iter().map(|wait| page_ask(&wait.call)).collect();
        let pages = self.compositor.windows_pages(&asks);
        let mut answered = Vec::new();
        let mut waiting = Vec::with_capacity(self.waits.len());
        for (wait, page) in std::mem::take(&mut self.waits).into_iter().zip(pages) {
            if page.windows.is_empty() {
                waiting.push(wait);
            } else {
                answered.push((wait, page));
            }
        }
        self.waits = waiting;
        for (wait, page) in answered {
            let result =
                ToolResult::done(page_reply(&self.compositor, &wait.call, &page).json(&wait.call));
            self.compositor.loop_handle().remove(wait.timer);
            self.answer_waited(wait.id, wait.revision, wait.reserved, result);
        }
    }

    /// `events`: the result now, or none when the call waits. What happened before it is
    /// recorded first, so that a call without `after` waits only for what comes after it.
    pub(super) fn events(
        &mut self,
        id: &Value,
        revision: Revision,
        arguments: Map<String, Value>,
    ) -> Option<ToolResult> {
        let call: EventsCall = match tools::arguments(arguments) {
            Ok(call) => call,
            Err(reason) => return Some(ToolResult::failed(reason)),
        };
        let seat = match self.agent_seat(call.seat) {
            Ok(seat) => seat,
            Err(failed) => return Some(failed),
        };
        let wait = Duration::from_millis(call.wait_ms);
        if wait > MAX_WAIT {
            return Some(ToolResult::failed(format!(
                "wait_ms is at most {}",
                MAX_WAIT.as_millis()
            )));
        }
        if call.kinds.as_ref().is_some_and(Vec::is_empty) {
            return Some(ToolResult::failed(
                "kinds names one kind at least: leave it out for every kind",
            ));
        }
        self.record_events();
        let newest = self.event_log.last_seq(seat);
        let after = match call.after {
            Some(after) if after > newest => {
                return Some(ToolResult::failed(format!(
                    "after {after} is past seat {}'s newest event, {newest}: give a reply's \
                     next, from this seat",
                    seat.0
                )));
            }
            Some(after) => after,
            None => newest,
        };
        let reading = self
            .event_log
            .read(seat, after, call.kinds.as_deref(), MAX_EVENTS_PER_REPLY);
        // A cursor whose events the log dropped is told at once: what it waits for may be
        // among them.
        if wait.is_zero() || !reading.events.is_empty() || reading.missed > 0 {
            return Some(ToolResult::done(tools::events_json(&reading, false)));
        }
        let reserved = match self.reserve_waiting(tools::listing_reservation(id)) {
            Ok(reserved) => reserved,
            Err(refused) => return Some(refused),
        };
        let key = self.next_wait;
        let timer = match self.arm_wait_timer(key, wait, Source::WaitingCall) {
            Ok(timer) => timer,
            Err(error) => return Some(ToolResult::failed(error.to_string())),
        };
        self.next_wait += 1;
        self.event_waits.push(EventWait {
            key,
            id: id.clone(),
            revision,
            reserved,
            seat,
            after,
            kinds: call.kinds,
            timer,
        });
        None
    }

    /// Records in the seats' logs what happened since the last time: the compositor's events,
    /// built from what changed alone (`Compositor::take_events`), so that a round in which only
    /// buffers changed, a game drawing, builds nothing, an output added or changed described as
    /// it is now; with each client that left, the program it belonged to, as resolved when Yuna
    /// accepted it (`Server::resolve_arrivals`), which keeps the protocol error it was ended for
    /// while it is remembered; and the programs that ended, as their seats' inits told. Each
    /// event is written to JSON once, a program's exit here, the compositor's when `events`
    /// first reads it (`ipc/log.rs`). Each agent seat has a log from the first call after it was
    /// made; a closed seat's went with it, and its events are not told.
    pub(super) fn record_events(&mut self) {
        for seat in self.compositor.seats() {
            if seat != OWNER_SEAT {
                self.event_log.add_seat(seat);
            }
        }
        let time_ns = self.compositor.now().as_nanos() as u64;
        // Before the departures, so that each finds its arrival resolved.
        self.resolve_arrivals();
        let events = self.compositor.take_events();
        let outputs = crate::ipc::outputs_described_for(&events, &self.compositor);
        for event in events {
            let program = match &event {
                Event::ClientLeft {
                    seat,
                    client,
                    error,
                    ..
                } => {
                    // Dropped for every client, those of seats without a log too.
                    let program = self.client_programs.remove(client);
                    if self.event_log.has_seat(*seat)
                        && let (Some(program), Some(error), Some((programs, _))) =
                            (program, error, &mut self.programs)
                    {
                        programs.note_protocol_error(program, error.clone());
                    }
                    program
                }
                _ => None,
            };
            self.event_log
                .record_compositor_event(time_ns, event, program, &outputs);
        }
        let exits = match &mut self.programs {
            Some((programs, _)) => programs.take_exits(),
            None => Vec::new(),
        };
        for (seat, program, end) in exits {
            self.event_log.record(
                seat,
                time_ns,
                Kind::ProgramExited,
                None,
                tools::program_exited_json(program, end),
            );
        }
    }

    /// Answers each `events` call waiting whose seat now has an event it takes, or whose
    /// cursor's events the log has begun to drop.
    pub(super) fn answer_event_waits(&mut self) {
        let mut index = 0;
        while index < self.event_waits.len() {
            let wait = &self.event_waits[index];
            let reading = self.event_log.read(
                wait.seat,
                wait.after,
                wait.kinds.as_deref(),
                MAX_EVENTS_PER_REPLY,
            );
            if reading.events.is_empty() && reading.missed == 0 {
                index += 1;
                continue;
            }
            let result = ToolResult::done(tools::events_json(&reading, false));
            let wait = self.event_waits.remove(index);
            self.compositor.loop_handle().remove(wait.timer);
            self.answer_waited(wait.id, wait.revision, wait.reserved, result);
        }
    }

    /// `rest`: what woke Yuna and what it drew, since it started, or, with `wait_ms`, none now:
    /// the call counts until its time is up.
    pub(super) fn rest(
        &mut self,
        id: &Value,
        revision: Revision,
        arguments: Map<String, Value>,
    ) -> Option<ToolResult> {
        let call: RestCall = match tools::arguments(arguments) {
            Ok(call) => call,
            Err(reason) => return Some(ToolResult::failed(reason)),
        };
        let seat = match call.seat.map(|seat| self.agent_seat(seat)).transpose() {
            Ok(seat) => seat,
            Err(failed) => return Some(failed),
        };
        let counts = self.compositor.rest_counts();
        let programs = self.program_wakes();
        let Some(wait_ms) = call.wait_ms else {
            return Some(ToolResult::done(
                self.rest_json(&counts, seat, None, &programs),
            ));
        };
        let wait = Duration::from_millis(wait_ms);
        if wait.is_zero() || wait > MAX_WAIT {
            return Some(ToolResult::failed(format!(
                "wait_ms is from 1 to {}: leave it out for what was counted since Yuna started",
                MAX_WAIT.as_millis()
            )));
        }
        let reserved = match self.reserve_waiting(tools::listing_reservation(id)) {
            Ok(reserved) => reserved,
            Err(refused) => return Some(refused),
        };
        let key = self.next_wait;
        let timer = match self.arm_wait_timer(key, wait, Source::WaitingCall) {
            Ok(timer) => timer,
            Err(error) => return Some(ToolResult::failed(error.to_string())),
        };
        self.next_wait += 1;
        self.rest_waits.push(RestWait {
            key,
            id: id.clone(),
            revision,
            reserved,
            seat,
            wait_ms,
            since: counts,
            programs,
            timer,
        });
        None
    }

    /// What woke Yuna for each program remembered; none without programs.
    fn program_wakes(&self) -> Vec<ProgramWakes> {
        self.programs
            .as_ref()
            .map(|(programs, _)| programs.wakes())
            .unwrap_or_default()
    }

    /// `counts` as `rest` answers, with `programs` and each client's program named.
    fn rest_json(
        &self,
        counts: &RestCounts,
        seat: Option<SeatId>,
        wait_ms: Option<u64>,
        programs: &[ProgramWakes],
    ) -> Value {
        let program_of = |number: u64| self.client_programs.get(&number).copied();
        tools::rest_json(counts, seat, wait_ms, programs, &program_of)
    }

    /// The calls waiting, `windows`', `events`', `clipboard get`'s, the `spawn` starts waiting
    /// for their seat's accessibility bus, `accessibility`'s and `rest`'s together, which
    /// [`MAX_WAITING_CALLS`] bounds.
    pub(super) fn waiting_calls(&self) -> usize {
        self.waits.len()
            + self.event_waits.len()
            + self.clipboard_reads.len()
            + self.spawn_waits.len()
            + self.accessibility.calls_in_flight()
            + self.rest_waits.len()
    }

    /// What Yuna holds for its client's calls now, summed over their records: each waiting
    /// call's reservation, the captures' and the closings that answer included, and each answer
    /// held, by the bytes of its line.
    pub(super) fn promised_now(&self) -> Promised {
        let reservations = self
            .waits
            .iter()
            .map(|wait| wait.reserved)
            .chain(self.event_waits.iter().map(|wait| wait.reserved))
            .chain(self.rest_waits.iter().map(|wait| wait.reserved))
            .chain(self.clipboard_reads.iter().map(|read| read.reserved))
            .chain(self.spawn_waits.iter().map(|wait| wait.reserved))
            .chain(self.captures.iter().map(|capture| capture.reserved))
            .chain(self.accessibility.reservations())
            .chain(
                self.closings
                    .iter()
                    .filter_map(|closing| closing.reserved()),
            );
        let (calls, reserved) = reservations.fold((0, 0), |(calls, bytes), reserved| {
            (calls + 1, bytes + reserved)
        });
        Promised {
            calls,
            reserved,
            answers: self.held.len(),
            held: self.held.iter().map(|line| line.len() + 1).sum(),
        }
    }

    /// Reserves `reservation` bytes for the answer of a call that would wait, refused with the
    /// reason when [`MAX_WAITING_CALLS`] wait already, or when it would take what Yuna holds
    /// for its client past [`MAX_PROMISED`] ([`Server::reserve`]).
    pub(super) fn reserve_waiting(&self, reservation: usize) -> Result<usize, ToolResult> {
        if self.waiting_calls() >= MAX_WAITING_CALLS {
            return Err(ToolResult::failed(format!(
                "{MAX_WAITING_CALLS} calls wait already"
            )));
        }
        self.reserve(reservation)
    }

    /// Reserves `reservation` bytes for a call's answer: the reservation to keep in its record,
    /// or, when it would take what Yuna holds for its client past [`MAX_PROMISED`], the failure
    /// that refuses the call, with what is reserved and why.
    pub(super) fn reserve(&self, reservation: usize) -> Result<usize, ToolResult> {
        let promised = self.promised_now();
        if promised.total().saturating_add(reservation) <= MAX_PROMISED {
            return Ok(reservation);
        }
        Err(ToolResult::failed(format!(
            "this call's answer would need up to {reservation} bytes, past the {MAX_PROMISED} \
             Yuna holds for its client's calls: {} are taken, {} by {} calls that wait and {} by \
             {} answers not read yet; read the answers, or wait for calls to end, then call \
             again",
            promised.total(),
            promised.reserved,
            promised.calls,
            promised.held,
            promised.answers
        )))
    }

    /// Arms the timer that ends waiting call `key`'s time `after` from now, on real time:
    /// `source`, [`Source::WaitingCall`] or a capture's [`Source::CaptureTimeout`], names its
    /// wake.
    pub(super) fn arm_wait_timer(
        &self,
        key: u64,
        after: Duration,
        source: Source,
    ) -> Result<RegistrationToken, calloop::Error> {
        let events = self.events.clone();
        insert_source(
            &self.compositor.loop_handle(),
            Wake::of(source),
            Timer::from_duration(after),
            move |_, _, _| {
                events.borrow_mut().timed_out.push(key);
                TimeoutAction::Drop
            },
        )
        .map_err(|e| e.error)
    }

    /// Answers the call `key` whose time is up, if it still waits: no window matched, no event
    /// came, no frame came for a capture, a clipboard read's program did not close its pipe, or
    /// a `rest` call's time to count is over. Its timer woke Yuna alone when the round had
    /// `round_sources` 1.
    pub(super) fn answer_timed_out(&mut self, key: u64, round_sources: u32) {
        if let Some(index) = self.rest_waits.iter().position(|wait| wait.key == key) {
            // Its timer removed itself.
            let wait = self.rest_waits.remove(index);
            let mut window = self.compositor.rest_counts().since(&wait.since);
            window.leave_out_wake(Source::WaitingCall, round_sources == 1);
            let programs = programs_since(&self.program_wakes(), &wait.programs);
            let result =
                ToolResult::done(self.rest_json(&window, wait.seat, Some(wait.wait_ms), &programs));
            self.answer_waited(wait.id, wait.revision, wait.reserved, result);
            return;
        }
        if let Some(index) = self.event_waits.iter().position(|wait| wait.key == key) {
            // Its timer removed itself.
            let wait = self.event_waits.remove(index);
            let reading = self.event_log.read(
                wait.seat,
                wait.after,
                wait.kinds.as_deref(),
                MAX_EVENTS_PER_REPLY,
            );
            // An event recorded in this round, not yet told, comes with it.
            let timed_out = reading.events.is_empty();
            let result = ToolResult::done(tools::events_json(&reading, timed_out));
            self.answer_waited(wait.id, wait.revision, wait.reserved, result);
            return;
        }
        if let Some(index) = self.clipboard_reads.iter().position(|read| read.key == key) {
            // What came last is read first: a program that closed its pipe meanwhile is
            // answered whole.
            let end = self
                .drain_clipboard_read(index)
                .unwrap_or(ReadEnd::TimedOut);
            self.answer_clipboard_read(index, end);
            return;
        }
        if let Some(index) = self.captures.iter().position(|capture| {
            capture.key == key && matches!(capture.stage, CaptureStage::Copying(_))
        }) {
            // Its timer removed itself.
            let capture = self.captures.remove(index);
            self.compositor.cancel_capture(capture.ticket);
            let result = ToolResult::failed(format!(
                "no frame came in {} s: nothing changed on the output since a refresh was armed; \
                 on a manual clock, advance it",
                MAX_WAIT.as_secs()
            ));
            self.answer_waited(capture.id, capture.revision, capture.reserved, result);
            return;
        }
        let Some(index) = self.waits.iter().position(|wait| wait.key == key) else {
            return;
        };
        // Its timer removed itself.
        let wait = self.waits.remove(index);
        let mut reply = WindowsPage::default().json(&wait.call);
        reply["timed_out"] = json!(true);
        self.answer_waited(
            wait.id,
            wait.revision,
            wait.reserved,
            ToolResult::done(reply),
        );
    }

    /// Drops the waiting calls of request `id`, unanswered, as MCP asks. A seat closing goes on,
    /// unanswered.
    pub(super) fn cancel(&mut self, id: &Value) {
        self.accessibility.cancel(id);
        self.spawn_waits.retain(|wait| &wait.id != id);
        for closing in &mut self.closings {
            if closing.reply.as_ref().is_some_and(|reply| &reply.id == id) {
                closing.reply = None;
            }
        }
        while let Some(index) = self.captures.iter().position(|capture| &capture.id == id) {
            self.drop_capture(index);
            tracing::debug!(request = %id, "a capture is cancelled");
        }
        while let Some(index) = self.clipboard_reads.iter().position(|read| &read.id == id) {
            self.drop_clipboard_read(index);
            tracing::debug!(request = %id, "a clipboard read is cancelled");
        }
        let handle = self.compositor.loop_handle();
        self.waits.retain(|wait| {
            let cancelled = &wait.id == id;
            if cancelled {
                handle.remove(wait.timer);
                tracing::debug!(request = %id, "a waiting call is cancelled");
            }
            !cancelled
        });
        self.event_waits.retain(|wait| {
            let cancelled = &wait.id == id;
            if cancelled {
                handle.remove(wait.timer);
                tracing::debug!(request = %id, "a waiting `events` call is cancelled");
            }
            !cancelled
        });
        self.rest_waits.retain(|wait| {
            let cancelled = &wait.id == id;
            if cancelled {
                handle.remove(wait.timer);
                tracing::debug!(request = %id, "a counting `rest` call is cancelled");
            }
            !cancelled
        });
    }

    /// Answers the `windows`, `events`, `rest`, `capture`, `clipboard`, `accessibility` calls and
    /// the `spawn` starts waiting for its bus that wait on `seat`, which closed, and forgets its
    /// captures, its events and its accessibility bus: a stale handle fails plainly
    /// ([ADR-0078](../../../../docs/adr/0078-agents-seats-in-one-yuna-frozen-until-stage-2s-core.md)).
    pub(super) fn fail_waits_of(&mut self, seat: SeatId) {
        self.recent_captures.remove(&seat);
        self.event_log.remove_seat(seat);
        let handle = self.compositor.loop_handle();
        let (closed, counting): (Vec<RestWait>, Vec<RestWait>) =
            std::mem::take(&mut self.rest_waits)
                .into_iter()
                .partition(|wait| wait.seat == Some(seat));
        self.rest_waits = counting;
        for wait in closed {
            handle.remove(wait.timer);
            let result = ToolResult::failed(format!("seat {} was closed", seat.0));
            self.answer_waited(wait.id, wait.revision, wait.reserved, result);
        }
        let (closed, waiting): (Vec<EventWait>, Vec<EventWait>) =
            std::mem::take(&mut self.event_waits)
                .into_iter()
                .partition(|wait| wait.seat == seat);
        self.event_waits = waiting;
        for wait in closed {
            handle.remove(wait.timer);
            let result = ToolResult::failed(format!("seat {} was closed", seat.0));
            self.answer_waited(wait.id, wait.revision, wait.reserved, result);
        }
        while let Some(index) = self
            .clipboard_reads
            .iter()
            .position(|read| read.seat == seat)
        {
            let read = self.drop_clipboard_read(index);
            let result = ToolResult::failed(format!("seat {} was closed", seat.0));
            self.answer_waited(read.id, read.revision, read.reserved, result);
        }
        for answer in self.accessibility.remove_seat(seat) {
            self.answer_waited(answer.id, answer.revision, answer.reserved, answer.result);
        }
        self.fail_spawn_waits(seat, &format!("seat {} was closed", seat.0));
        while let Some(index) = self
            .captures
            .iter()
            .position(|capture| capture.seat == seat)
        {
            let capture = self.drop_capture(index);
            let result = ToolResult::failed(format!("seat {} was closed", seat.0));
            self.answer_waited(capture.id, capture.revision, capture.reserved, result);
        }
        let mut index = 0;
        while index < self.waits.len() {
            if self.waits[index].call.seat != seat.0 {
                index += 1;
                continue;
            }
            let wait = self.waits.remove(index);
            handle.remove(wait.timer);
            let result = ToolResult::failed(format!("seat {} was closed", seat.0));
            self.answer_waited(wait.id, wait.revision, wait.reserved, result);
        }
    }
}

/// What Yuna holds for its client's calls at a moment ([`Server::promised_now`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Promised {
    /// The calls that reserved bytes for their answers and wait: the closings that answer
    /// included.
    pub calls: usize,
    /// The bytes they reserved.
    pub reserved: usize,
    /// The answers held, which the client has not read.
    pub answers: usize,
    /// The bytes of their lines.
    pub held: usize,
}

impl Promised {
    /// The bytes held for the client's calls: reserved, and held as answers.
    pub fn total(self) -> usize {
        self.reserved + self.held
    }
}

/// What woke Yuna for each program of `now` since `earlier`: a program started since counts
/// whole.
fn programs_since(now: &[ProgramWakes], earlier: &[ProgramWakes]) -> Vec<ProgramWakes> {
    now.iter()
        .map(|program| {
            let before = earlier
                .iter()
                .find(|before| before.seat == program.seat && before.program == program.program);
            match before {
                Some(before) => ProgramWakes {
                    output: program.output.saturating_sub(before.output),
                    pace: program.pace.saturating_sub(before.pace),
                    ..*program
                },
                None => *program,
            }
        })
        .collect()
}
