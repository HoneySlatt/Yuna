//! What the front decides, without a process, a descriptor or a clock: lines from the client and
//! from the seats' Yunas in, lines to each out, and what to do with each Yuna ([`Action`]). The
//! runner (`mod.rs`) carries it out, and the property test (`model/tests.rs`) drives it alone.
//!
//! Its one promise: **each request gets one reply, or none once cancelled**, whatever a Yuna does.
//! [`Model::calls`] holds every request a Yuna owes a reply to, by the number the front gave it. A
//! reply leaves only with its call, taken from there: a Yuna's own line, or, when it can give none,
//! a failure the model writes; a line that answers no call there is dropped.
//!
//! The number stands for the client's id on the Yuna's side, and is never used again. A client may
//! use an id again once it was answered, or cancelled: a late reply to the first request then has a
//! number of its own, and cannot be taken for the second's.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use yuna_types::SeatId;

use super::{
    ANSWER_BOUND, CLOSE_BOUND, KEPT_ENDED_SEATS, KILL_BOUND, LIST_BOUND, MAX_CALLS_PER_SEAT,
    MAX_QUEUED_PER_SEAT, MAX_SEATS,
};
use crate::ipc::MAX_LINE;
use crate::ipc::lines::OutputQueue;
use crate::mcp::MAX_REPLY;
use crate::mcp::protocol::{
    self, Call, ClientLog, INVALID_PARAMS, INVALID_REQUEST, Message, Revision, RpcError, Session,
};
use crate::mcp::tools::{self, ClockCall, RestCall, SeatCall, ToolResult};

/// What a call's line takes beside its number and its parameters.
const CALL_START: &str = "{\"id\":";
const CALL_MIDDLE: &str = ",\"jsonrpc\":\"2.0\",\"method\":\"tools/call\",\"params\":";

/// The most bytes of a call's parameters, written for its seat's Yuna: that Yuna takes a line of
/// [`MAX_LINE`], the longest number included.
const MAX_PARAMS: usize = MAX_LINE - CALL_START.len() - 20 - CALL_MIDDLE.len() - "}".len();

/// What the runner does with a seat's Yuna.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    /// Start it.
    Start(SeatId),
    /// Close its input: it ends by itself, and is killed past a bound.
    Finish(SeatId),
    /// Kill it now.
    Kill(SeatId),
}

/// A request that a seat's Yuna owes a reply to.
#[derive(Debug)]
struct InFlight {
    /// The client's id; null for the front's own request.
    id: Value,
    revision: Revision,
    seat: u64,
    /// When the front answers in the Yuna's place.
    deadline: Instant,
    kind: Kind,
}

/// What a request in flight is, for the front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A tool's call, whose reply goes to the client as it is.
    Call,
    /// A `capture`, counted in the captures in flight.
    Capture,
    /// The `seat create` that started its Yuna.
    Create,
    /// A `seat close`.
    Close {
        /// False once cancelled: the seat still closes, unanswered.
        answered: bool,
        waits_for: CloseWait,
    },
    /// The front's own request, for the `seat list` of this number.
    ListPart(u64),
}

/// What a `seat close` waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CloseWait {
    /// Its Yuna's reply. Past its bound, the Yuna is killed.
    Reply,
    /// The end of its Yuna, which cannot go on or has no seat. Past its bound, it is killed.
    End,
    /// The end of its Yuna, killed. Past its bound, it is told as left running.
    KilledEnd,
}

/// How far a Yuna is from its end when its seat is lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum YunaEnd {
    /// It ends by itself from now on.
    Begins(Instant),
    /// It was killed now.
    Killed(Instant),
    /// Its process has ended, or is waited for no more.
    Over,
}

/// A seat whose Yuna runs, or starts.
#[derive(Debug)]
struct Seat {
    /// Its Yuna's pid, once started.
    pid: Option<i32>,
    /// Whether `seat create` was answered.
    created: bool,
    closing: bool,
    last_call: Instant,
    /// The lines its Yuna has not taken yet.
    to_yuna: OutputQueue,
}

/// A `seat list` waiting for its seats' Yunas.
#[derive(Debug)]
struct Listing {
    id: Value,
    revision: Revision,
    /// Each seat, as its Yuna gives it; none until it answers.
    seats: BTreeMap<u64, Option<Value>>,
}

/// The front's state. See the module's documentation.
pub(super) struct Model {
    session: Session,
    client_log: ClientLog,
    tool_names: Vec<String>,
    /// The most captures in flight at once, every seat's.
    max_captures: usize,
    /// The seats whose Yuna runs, by handle, the closing ones included: [`MAX_SEATS`] at most.
    seats: BTreeMap<u64, Seat>,
    /// The last seats that ended, oldest first, each with what became of it.
    ended: VecDeque<(u64, String)>,
    /// The Yunas of ended seats whose process has not ended.
    leaving: usize,
    next_seat: u64,
    /// The requests in flight, by the number each has on its Yuna's side.
    calls: HashMap<u64, InFlight>,
    next_number: u64,
    listings: BTreeMap<u64, Listing>,
    next_listing: u64,
    to_client: OutputQueue,
    actions: VecDeque<Action>,
    /// Whether the front stops: nothing more comes from the client.
    stopping: bool,
}

impl Model {
    /// A front with no seat, that lets `max_captures` captures be in flight at once.
    pub(super) fn new(max_captures: usize) -> Model {
        let tool_names = tools::definitions()
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
            .collect();
        Model {
            session: Session::default(),
            client_log: ClientLog::default(),
            tool_names,
            max_captures,
            seats: BTreeMap::new(),
            ended: VecDeque::new(),
            leaving: 0,
            next_seat: super::FIRST_SEAT,
            calls: HashMap::new(),
            next_number: 1,
            listings: BTreeMap::new(),
            next_listing: 1,
            to_client: OutputQueue::default(),
            actions: VecDeque::new(),
            stopping: false,
        }
    }

    /// The next thing to do with a Yuna, in order.
    pub(super) fn next_action(&mut self) -> Option<Action> {
        self.actions.pop_front()
    }

    /// The replies the client has not read.
    pub(super) fn lines_for_client(&mut self) -> &mut OutputQueue {
        &mut self.to_client
    }

    /// The lines `seat`'s Yuna has not taken; none once the seat has ended.
    pub(super) fn lines_for_yuna(&mut self, seat: SeatId) -> Option<&mut OutputQueue> {
        self.seats.get_mut(&seat.0).map(|seat| &mut seat.to_yuna)
    }

    /// When the front next answers in a Yuna's place, if a call is in flight.
    pub(super) fn next_deadline(&self) -> Option<Instant> {
        self.calls.values().map(|call| call.deadline).min()
    }

    /// Gives every call in flight `more` time: the front read no Yuna's answer meanwhile.
    pub(super) fn postpone(&mut self, more: Duration) {
        for call in self.calls.values_mut() {
            call.deadline += more;
        }
    }

    /// Takes a line from the client.
    pub(super) fn client_line(&mut self, line: &[u8], now: Instant) {
        match protocol::read_message(line) {
            Err(response) => self.reply(response),
            Ok(Message::Response) => {}
            Ok(Message::Notification { method, params }) => {
                if method == "notifications/cancelled"
                    && let Some(id) = protocol::cancelled_request(&params)
                {
                    self.cancel(id, now);
                }
            }
            Ok(Message::Request { id, method, params }) => {
                self.client_log.note(&method, &params);
                if self.is_in_flight(&id) {
                    let error = RpcError::new(
                        INVALID_REQUEST,
                        format!("request {id} is still in flight: give each request its own id"),
                    );
                    self.reply(protocol::error_response(id, &error));
                    return;
                }
                match self.session.route(&method, &params) {
                    Ok((revision, call)) => self.answer(id, revision, call, params, now),
                    Err(error) => self.reply(protocol::error_response(id, &error)),
                }
            }
        }
    }

    /// Whether a request of this id waits for its reply.
    fn is_in_flight(&self, id: &Value) -> bool {
        self.calls.values().any(|call| call.id == *id)
            || self.listings.values().any(|listing| listing.id == *id)
    }

    /// Answers request `id`, or sends it on; `params` are the request's, whole.
    fn answer(
        &mut self,
        id: Value,
        revision: Revision,
        call: Call,
        params: Map<String, Value>,
        now: Instant,
    ) {
        let result = match call {
            Call::Discover => protocol::discover_result(),
            Call::Initialize => protocol::initialize_result(),
            Call::Ping => json!({}),
            Call::ListTools => protocol::tools_list_result(revision, tools::definitions()),
            Call::Tool { name, arguments } => {
                if !self.tool_names.contains(&name) {
                    let error = RpcError::new(INVALID_PARAMS, format!("Unknown tool: {name}"));
                    self.reply(protocol::error_response(id, &error));
                    return;
                }
                let call = InFlight {
                    id,
                    revision,
                    // Set once the call's seat is known.
                    seat: 0,
                    deadline: now + ANSWER_BOUND,
                    kind: Kind::Call,
                };
                self.tool(call, &name, arguments, params, now);
                return;
            }
        };
        self.reply(protocol::response(id, result));
    }

    /// Routes a tool's call to its seat's Yuna, with its `params`; `seat` is the front's own.
    fn tool(
        &mut self,
        call: InFlight,
        name: &str,
        arguments: Map<String, Value>,
        params: Map<String, Value>,
        now: Instant,
    ) {
        let params = Value::Object(params).to_string();
        // Written again, they may be longer than they came: a number `1e15` is.
        if params.len() > MAX_PARAMS {
            let reason = format!(
                "the call's parameters take {} bytes, past the {MAX_PARAMS} its seat's Yuna reads",
                params.len()
            );
            return self.fail(call, reason);
        }
        let seat = match name {
            "seat" => {
                match tools::arguments(arguments) {
                    Ok(SeatCall::Create { .. }) => self.create(call, &params, now),
                    Ok(SeatCall::List {}) => self.list(call, now),
                    Ok(SeatCall::Close { seat }) => self.close(call, seat, &params, now),
                    Err(reason) => self.fail(call, reason),
                }
                return;
            }
            "clock" => tools::arguments(arguments)
                .and_then(|clock: ClockCall| self.seat_or_only(clock.seat(), name)),
            "rest" => tools::arguments(arguments)
                .and_then(|rest: RestCall| self.seat_or_only(rest.seat, name)),
            _ => arguments
                .get("seat")
                .and_then(Value::as_u64)
                .ok_or_else(|| {
                    "invalid arguments: `seat` must be a seat's handle, from `seat create`"
                        .to_owned()
                }),
        };
        let seat = match seat.and_then(|seat| self.live(seat).map(|_| seat)) {
            Ok(seat) => seat,
            Err(reason) => return self.fail(call, reason),
        };
        let mut call = InFlight { seat, ..call };
        if name == "capture" {
            let in_flight = self.count(|other| other.kind == Kind::Capture);
            if in_flight >= self.max_captures {
                let reason = format!(
                    "{in_flight} captures are in flight, every seat's together, one more than \
                     this machine encodes at once: wait for one to be answered"
                );
                return self.fail(call, reason);
            }
            call.kind = Kind::Capture;
        }
        if let Some(seat) = self.seats.get_mut(&seat) {
            seat.last_call = now;
        }
        self.send(call, &params);
    }

    /// `seat` when given, else the only live one: whose clock, or whose counts, a call without a
    /// seat means.
    fn seat_or_only(&self, seat: Option<u64>, tool: &str) -> Result<u64, String> {
        if let Some(seat) = seat {
            return Ok(seat);
        }
        let live: Vec<u64> = self
            .seats
            .iter()
            .filter(|(_, seat)| !seat.closing)
            .map(|(&handle, _)| handle)
            .collect();
        match live.as_slice() {
            [] => Err("no seat: create one with `seat create`".to_owned()),
            [only] => Ok(*only),
            several => {
                let named: Vec<String> = several.iter().map(u64::to_string).collect();
                Err(format!(
                    "seats {} are live, each with its own Yuna: give `{tool}` the `seat` it is for",
                    named.join(", ")
                ))
            }
        }
    }

    /// `handle`'s seat, while its Yuna takes calls; else what became of it.
    fn live(&self, handle: u64) -> Result<&Seat, String> {
        match self.seats.get(&handle) {
            Some(seat) if !seat.closing => Ok(seat),
            Some(_) => Err(format!("seat {handle} is closing")),
            None => Err(self
                .ended
                .iter()
                .find(|(ended, _)| *ended == handle)
                .map_or_else(
                    || format!("no seat {handle}: create one with `seat create`"),
                    |(_, became)| became.clone(),
                )),
        }
    }

    /// How many requests in flight are as `like` asks.
    fn count(&self, like: impl Fn(&InFlight) -> bool) -> usize {
        self.calls.values().filter(|call| like(call)).count()
    }

    /// Queues `call`, with its `params`, for its seat's Yuna, which owes its reply from now on;
    /// refused when that Yuna has left too much unread or unanswered, a `seat close` never.
    fn send(&mut self, call: InFlight, params: &str) {
        let number = self.next_number;
        let line = format!("{CALL_START}{number}{CALL_MIDDLE}{params}}}");
        let owed = self.count(|other| other.seat == call.seat);
        let Some(seat) = self.seats.get_mut(&call.seat) else {
            return;
        };
        let queued = seat.to_yuna.len();
        let full = owed >= MAX_CALLS_PER_SEAT || queued + line.len() > MAX_QUEUED_PER_SEAT;
        if full && !matches!(call.kind, Kind::Close { .. }) {
            let reason = format!(
                "seat {}'s Yuna is behind: {owed} calls wait for its answers, and {queued} bytes \
                 of them it has not read; this one was not sent",
                call.seat
            );
            return self.fail(call, reason);
        }
        seat.to_yuna.push_line(&line);
        self.next_number += 1;
        self.calls.insert(number, call);
    }

    /// `seat create`: starts a Yuna, whose first request it is.
    fn create(&mut self, call: InFlight, params: &str, now: Instant) {
        if self.seats.len() >= MAX_SEATS {
            let live: Vec<String> = self
                .seats
                .iter()
                .map(|(handle, seat)| {
                    let idle = now.saturating_duration_since(seat.last_call).as_secs();
                    format!("{handle}, last called {idle} s ago")
                })
                .collect();
            let reason = format!(
                "{MAX_SEATS} seats are live, the most one `yuna mcp` serves; close one first: {}",
                live.join("; ")
            );
            return self.fail(call, reason);
        }
        // So that closing and creating without end cannot pile processes up.
        if self.leaving >= MAX_SEATS {
            let reason = format!(
                "the Yunas of {} closed seats are still ending: create the seat again in a second",
                self.leaving
            );
            return self.fail(call, reason);
        }
        let handle = self.next_seat;
        self.next_seat += 1;
        self.seats.insert(
            handle,
            Seat {
                pid: None,
                created: false,
                closing: false,
                last_call: now,
                to_yuna: OutputQueue::default(),
            },
        );
        self.actions.push_back(Action::Start(SeatId(handle)));
        let call = InFlight {
            seat: handle,
            kind: Kind::Create,
            ..call
        };
        self.send(call, params);
    }

    /// `seat close`: its Yuna closes it, within [`CLOSE_BOUND`] once it has started; past it, the
    /// Yuna is killed.
    fn close(&mut self, call: InFlight, handle: u64, params: &str, now: Instant) {
        if let Err(reason) = self.live(handle) {
            return self.fail(call, reason);
        }
        let mut bound = CLOSE_BOUND;
        if let Some(seat) = self.seats.get_mut(&handle) {
            seat.closing = true;
            if !seat.created {
                // Counted from the reply to `seat create`, whose own bound ends sooner than this.
                bound += ANSWER_BOUND;
            }
        }
        let call = InFlight {
            seat: handle,
            deadline: now + bound,
            kind: Kind::Close {
                answered: true,
                waits_for: CloseWait::Reply,
            },
            ..call
        };
        self.send(call, params);
    }

    /// `seat list`: asks each seat's Yuna for its own; one that does not answer within
    /// [`LIST_BOUND`] is listed as such. A seat being created or closed is left out.
    fn list(&mut self, call: InFlight, now: Instant) {
        let listed: Vec<u64> = self
            .seats
            .iter()
            .filter(|(_, seat)| seat.created && !seat.closing)
            .map(|(&handle, _)| handle)
            .collect();
        let number = self.next_listing;
        self.next_listing += 1;
        self.listings.insert(
            number,
            Listing {
                id: call.id,
                revision: call.revision,
                seats: listed.iter().map(|&handle| (handle, None)).collect(),
            },
        );
        for handle in listed {
            let part = InFlight {
                id: Value::Null,
                // The request names no revision: its reply is 2025-11-25's.
                revision: Revision::Legacy,
                seat: handle,
                deadline: now + LIST_BOUND,
                kind: Kind::ListPart(number),
            };
            let params = json!({ "name": "seat", "arguments": { "action": "list" } });
            self.send(part, &params.to_string());
        }
        self.answer_listing_done(number);
    }

    /// Drops the request a cancellation names, which is not answered from then on.
    fn cancel(&mut self, id: &Value, now: Instant) {
        if let Some((&number, _)) = self.listings.iter().find(|(_, listing)| listing.id == *id) {
            // Its parts come, and are dropped.
            self.listings.remove(&number);
            return;
        }
        let Some((&number, call)) = self.calls.iter_mut().find(|(_, call)| call.id == *id) else {
            return;
        };
        let handle = call.seat;
        match &mut call.kind {
            Kind::Close { answered, .. } => *answered = false,
            // Its id is null, which no cancellation names.
            Kind::ListPart(_) => {}
            // The agent will never know its handle: nothing would close it.
            Kind::Create => {
                self.calls.remove(&number);
                self.actions.push_back(Action::Kill(SeatId(handle)));
                let became = format!("seat {handle} was cancelled as it started");
                self.end_seat(handle, became, YunaEnd::Killed(now));
            }
            Kind::Call | Kind::Capture => {
                self.calls.remove(&number);
                let cancellation = json!({
                    "jsonrpc": "2.0",
                    "method": "notifications/cancelled",
                    "params": { "requestId": number },
                });
                if let Some(seat) = self.seats.get_mut(&handle) {
                    seat.to_yuna.push(&cancellation);
                }
            }
        }
    }

    /// The front stops: each Yuna answers what it can as it ends, and what is left then fails.
    pub(super) fn stop(&mut self) {
        self.stopping = true;
    }

    /// The Yunas left are waited for no more: their calls are answered without them.
    pub(super) fn leave_yunas(&mut self) {
        let left: Vec<u64> = self.seats.keys().copied().collect();
        for handle in left {
            self.leave_running(handle, stopped_before(handle));
        }
    }

    /// `seat`'s Yuna was started, with this pid.
    pub(super) fn yuna_started(&mut self, seat: SeatId, pid: i32) {
        if let Some(seat) = self.seats.get_mut(&seat.0) {
            seat.pid = Some(pid);
        }
    }

    /// Takes a whole line from `seat`'s Yuna: a reply, sent on when it answers a call in flight
    /// there, and dropped otherwise.
    pub(super) fn yuna_line(&mut self, seat: SeatId, line: &[u8], now: Instant) {
        let Some((number, rest)) = reply_number(line) else {
            tracing::warn!(
                seat = seat.0,
                "a line of a seat's Yuna is not a reply: dropped"
            );
            return;
        };
        let is_owed = |call: &InFlight| {
            let no_reply_waited = matches!(
                call.kind,
                Kind::Close { waits_for, .. } if waits_for != CloseWait::Reply
            );
            call.seat == seat.0 && !no_reply_waited
        };
        if !self.calls.get(&number).is_some_and(is_owed) {
            tracing::debug!(seat = seat.0, number, "a reply no call waits for: dropped");
            return;
        }
        let Some(call) = self.calls.remove(&number) else {
            return;
        };
        match call.kind {
            Kind::Call | Kind::Capture => self.pass_on(call, rest),
            Kind::ListPart(listing) => {
                let described = result_of(line).and_then(|mut result| {
                    let first = result.get_mut("seats")?.get_mut(0)?.take();
                    first.is_object().then_some(first)
                });
                self.take_list_part(listing, seat.0, described);
            }
            Kind::Create => {
                self.pass_on(call, rest);
                if result_of(line).is_some() {
                    if let Some(seat) = self.seats.get_mut(&seat.0) {
                        seat.created = true;
                    }
                    // The calls sent behind it had no Yuna to answer them until now.
                    for call in self.calls.values_mut().filter(|call| call.seat == seat.0) {
                        call.deadline = match call.kind {
                            Kind::Close { .. } => now + CLOSE_BOUND,
                            _ => now + ANSWER_BOUND,
                        };
                    }
                } else {
                    self.actions.push_back(Action::Finish(seat));
                    let became = format!("seat {} could not be created", seat.0);
                    self.end_seat(seat.0, became, YunaEnd::Begins(now));
                }
            }
            Kind::Close { answered, .. } => {
                if answered {
                    self.pass_on(call, rest);
                }
                self.actions.push_back(Action::Finish(seat));
                self.end_seat(seat.0, closed(seat.0), YunaEnd::Begins(now));
            }
        }
    }

    /// Sends the client a Yuna's reply to `call`: its line, the client's id in place of the number
    /// that came before `rest`.
    fn pass_on(&mut self, call: InFlight, rest: &[u8]) {
        let id = call.id.to_string();
        let start = b"{\"id\":";
        if start.len() + id.len() + rest.len() > MAX_REPLY {
            let reason = format!("its reply, with the request's id, would pass {MAX_REPLY} bytes");
            return self.fail(call, reason);
        }
        self.to_client.push_joined(&[start, id.as_bytes(), rest]);
    }

    /// `seat`'s Yuna said `why` it cannot go on, its last lines taken already: its calls fail now,
    /// while it ends its programs.
    pub(super) fn yuna_failed(&mut self, seat: SeatId, why: &str, now: Instant) {
        if self.seats.contains_key(&seat.0) {
            self.actions.push_back(Action::Finish(seat));
            self.lose_seat(seat.0, why, YunaEnd::Begins(now));
        }
    }

    /// `seat`'s Yuna has ended, its last lines taken already; `how` says how: "was killed by
    /// SIGKILL".
    pub(super) fn yuna_ended(&mut self, seat: SeatId, how: &str) {
        if self.seats.contains_key(&seat.0) {
            self.lose_seat(seat.0, &format!("it {how}"), YunaEnd::Over);
        }
        self.leaving = self.leaving.saturating_sub(1);
    }

    /// Fails the calls of a seat whose Yuna is lost, and remembers it as dead. A seat whose Yuna's
    /// end alone was waited for is closed by it, and the front's stop loses nothing.
    fn lose_seat(&mut self, handle: u64, why: &str, end: YunaEnd) {
        let Some(seat) = self.seats.get(&handle) else {
            return;
        };
        if self.stopping {
            return self.end_seat(handle, stopped_before(handle), end);
        }
        let ends_as_asked = |call: &InFlight| {
            let end_waited = matches!(
                call.kind,
                Kind::Close { waits_for, .. } if waits_for != CloseWait::Reply
            );
            call.seat == handle && end_waited
        };
        if self.calls.values().any(ends_as_asked) {
            return self.end_seat(handle, closed(handle), end);
        }
        let what = if seat.created {
            tracing::error!(seat = handle, why, "a seat's Yuna is lost");
            format!(
                "seat {handle} is dead, its windows and programs with it: its Yuna is gone: {why}"
            )
        } else {
            tracing::error!(seat = handle, why, "a seat's Yuna could not start");
            format!("seat {handle} could not be created: its Yuna could not start: {why}")
        };
        // The cause may end its own sentence.
        let stop = if what.ends_with(['.', '?', '!']) {
            ""
        } else {
            "."
        };
        self.end_seat(
            handle,
            format!("{what}{stop} Create another seat with `seat create`"),
            end,
        );
    }

    /// Forgets a seat: `became` answers its calls in flight, and every later one that names it.
    /// Its Yuna's process may still be ending: a `seat close` in flight then waits for its `end`,
    /// and the seat is forgotten at that.
    fn end_seat(&mut self, handle: u64, became: String, end: YunaEnd) {
        let closing =
            |call: &InFlight| call.seat == handle && matches!(call.kind, Kind::Close { .. });
        let close = self.calls.values_mut().find(|call| closing(call));
        if let Some(call) = close
            && let Some((step, bound)) = match end {
                YunaEnd::Begins(now) => Some((CloseWait::End, now + CLOSE_BOUND)),
                YunaEnd::Killed(now) => Some((CloseWait::KilledEnd, now + KILL_BOUND)),
                YunaEnd::Over => None,
            }
        {
            if let Kind::Close { waits_for, .. } = &mut call.kind {
                *waits_for = step;
            }
            call.deadline = bound;
            if let Some(seat) = self.seats.get_mut(&handle) {
                // It reads nothing more.
                seat.to_yuna = OutputQueue::default();
            }
            let owed: Vec<InFlight> = self
                .calls
                .extract_if(|_, call| call.seat == handle && !closing(call))
                .map(|(_, call)| call)
                .collect();
            for call in owed {
                self.fail(call, became.clone());
            }
            return;
        }
        let Some(seat) = self.seats.remove(&handle) else {
            return;
        };
        self.leaving += 1;
        let owed: Vec<InFlight> = self
            .calls
            .extract_if(|_, call| call.seat == handle)
            .map(|(_, call)| call)
            .collect();
        for call in owed {
            match call.kind {
                Kind::ListPart(listing) => self.take_list_part(listing, handle, None),
                Kind::Close {
                    answered: false, ..
                } => {}
                // What was asked is done: the Yuna is over, and the seat with it.
                Kind::Close { answered: true, .. } => {
                    let ended: Vec<i32> = seat.pid.into_iter().collect();
                    let closed = tools::seat_closed_json(SeatId(handle), &ended, &[]);
                    self.finish_call(call, ToolResult::done(closed));
                }
                Kind::Call | Kind::Capture | Kind::Create => self.fail(call, became.clone()),
            }
        }
        if self.ended.len() == KEPT_ENDED_SEATS {
            self.ended.pop_front();
        }
        self.ended.push_back((handle, became));
    }

    /// Ends a seat whose Yuna the kernel does not end, held in a driver most likely: its `seat
    /// close` is answered that it is left.
    fn leave_running(&mut self, handle: u64, became: String) {
        let pid = self.seats.get(&handle).and_then(|seat| seat.pid);
        let left: Vec<i32> = pid.into_iter().collect();
        let closes: Vec<InFlight> = self
            .calls
            .extract_if(|_, call| call.seat == handle && matches!(call.kind, Kind::Close { .. }))
            .map(|(_, call)| call)
            .collect();
        for call in closes {
            if !matches!(
                call.kind,
                Kind::Close {
                    answered: false,
                    ..
                }
            ) {
                let closed = tools::seat_closed_json(SeatId(handle), &[], &left);
                self.finish_call(call, ToolResult::done(closed));
            }
        }
        self.end_seat(handle, became, YunaEnd::Over);
    }

    /// Answers the calls whose time is up at `now` in their Yuna's place.
    pub(super) fn time_is(&mut self, now: Instant) {
        let late: Vec<u64> = self
            .calls
            .iter()
            .filter(|(_, call)| call.deadline <= now)
            .map(|(&number, _)| number)
            .collect();
        for number in late {
            // An earlier one may have ended its seat, and answered it.
            let Some(call) = self.calls.get_mut(&number) else {
                continue;
            };
            let handle = call.seat;
            match &mut call.kind {
                &mut Kind::ListPart(listing) => {
                    self.calls.remove(&number);
                    self.take_list_part(listing, handle, None);
                }
                Kind::Call | Kind::Capture => {
                    if let Some(call) = self.calls.remove(&number) {
                        let reason = format!(
                            "no answer came from seat {handle}'s Yuna in {} s: what was asked may \
                             have happened, or may still happen. Look before asking again, or \
                             close the seat",
                            ANSWER_BOUND.as_secs()
                        );
                        self.fail(call, reason);
                    }
                }
                Kind::Create => {
                    self.actions.push_back(Action::Kill(SeatId(handle)));
                    let why = format!("no answer came from it in {} s", ANSWER_BOUND.as_secs());
                    self.lose_seat(handle, &why, YunaEnd::Killed(now));
                }
                &mut Kind::Close {
                    waits_for: CloseWait::KilledEnd,
                    ..
                } => self.leave_running(handle, closed(handle)),
                // Its end answers the call.
                Kind::Close { waits_for, .. } => {
                    tracing::warn!(seat = handle, "a closing seat's Yuna is stuck: killed");
                    *waits_for = CloseWait::KilledEnd;
                    call.deadline = now + KILL_BOUND;
                    self.actions.push_back(Action::Kill(SeatId(handle)));
                }
            }
        }
    }

    /// Takes a seat's part of a `seat list`; none when its Yuna gave no answer.
    fn take_list_part(&mut self, number: u64, handle: u64, described: Option<Value>) {
        let pid = self.seats.get(&handle).and_then(|seat| seat.pid);
        if let Some(listing) = self.listings.get_mut(&number) {
            match (described, self.seats.contains_key(&handle)) {
                (None, false) => {
                    // It ended meanwhile.
                    listing.seats.remove(&handle);
                }
                (described, _) => {
                    let silent = || json!({ "seat": handle, "pid": pid, "answering": false });
                    let described = described.unwrap_or_else(silent);
                    listing.seats.insert(handle, Some(described));
                }
            }
            self.answer_listing_done(number);
        }
    }

    /// Answers `seat list` `number` once each of its seats is described.
    fn answer_listing_done(&mut self, number: u64) {
        let done = |listing: &Listing| listing.seats.values().all(Option::is_some);
        if !self.listings.get(&number).is_some_and(done) {
            return;
        }
        if let Some(listing) = self.listings.remove(&number) {
            let seats: Vec<Value> = listing.seats.into_values().flatten().collect();
            let result = ToolResult::done(json!({ "seats": seats }));
            self.to_client
                .push_line(result.into_line(listing.id, listing.revision));
        }
    }

    /// Answers `call`, in flight no more, with a tool's failure.
    fn fail(&mut self, call: InFlight, reason: String) {
        // The front's own request, which it could not send.
        if let Kind::ListPart(listing) = call.kind {
            return self.take_list_part(listing, call.seat, None);
        }
        self.finish_call(call, ToolResult::failed(reason));
    }

    fn finish_call(&mut self, call: InFlight, result: ToolResult) {
        self.to_client
            .push_line(result.into_line(call.id, call.revision));
    }

    /// Queues a reply that is not a tool's result.
    fn reply(&mut self, reply: Value) {
        self.to_client.push_line(tools::bounded_line(reply));
    }

    /// The requests that will get a reply. For the tests.
    #[cfg(test)]
    fn waiting(&self) -> usize {
        let unanswered = |kind| {
            matches!(
                kind,
                Kind::ListPart(_)
                    | Kind::Close {
                        answered: false,
                        ..
                    }
            )
        };
        self.count(|call| !unanswered(call.kind)) + self.listings.len()
    }
}

/// What became of a seat closed.
fn closed(handle: u64) -> String {
    format!("seat {handle} is closed")
}

/// What a call gets when the front stops before its seat's Yuna answered.
fn stopped_before(handle: u64) -> String {
    format!("`yuna mcp` stopped before seat {handle}'s Yuna answered")
}

/// The number a reply's line answers, and what follows it, read from the line's start alone: a
/// capture's line is megabytes. Yuna's lines start with their id, since serde_json writes an
/// object's keys in their order (`a_reply_starts_with_its_number`).
fn reply_number(line: &[u8]) -> Option<(u64, &[u8])> {
    let rest = line.strip_prefix(b"{\"id\":")?;
    let end = rest.iter().position(|byte| !byte.is_ascii_digit())?;
    let number = std::str::from_utf8(&rest[..end]).ok()?.parse().ok()?;
    Some((number, &rest[end..]))
}

/// A tool's result, read from its reply's line: the JSON in its first block; none for a failure.
fn result_of(line: &[u8]) -> Option<Value> {
    let reply: Value = serde_json::from_slice(line).ok()?;
    let result = reply.get("result")?;
    if result.get("isError")? != false {
        return None;
    }
    serde_json::from_str(result["content"][0]["text"].as_str()?).ok()
}

#[cfg(test)]
mod tests;
