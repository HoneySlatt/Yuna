//! A seat's log of events
//! ([ADR-0153](../../../../docs/adr/0153-one-event-stream-marks-at-the-change-mcps-log-per-seat-the-bound.md),
//! [ADR-0182](../../../../docs/adr/0182-the-ipcs-events-the-seats-log-read-by-a-cursor-the-state-first.md)):
//! its last [`MAX_EVENTS`] events, what MCP's `events` tool and the IPC socket's subscribers read,
//! each with a cursor of its own. Who holds one: MCP's server, a log for each agent's seat
//! (`mcp/waits.rs`); in `yuna --headless`, the IPC socket's server, a log for its seat
//! (`server.rs`).
//!
//! **Numbers.** Each seat's log numbers its own events from 1, and never reuses a number while
//! the seat lives: a reader keeps one cursor for each seat. Past its bound a seat's log drops its
//! oldest event and counts it; its numbers having no gap, the count of those dropped after a
//! cursor, `missed`, is exact. The bound is the resync ADR-0082 asks for: a reader told it missed
//! events reads the state again.
//!
//! **Written once.** An event is kept as it was recorded, and written to JSON the first time a
//! reader reads it ([`LoggedEvent::json`]), then kept: once for every reader, never for each. Its
//! line holds its `seq`, `time_ns`, `kind` and fields, the compositor's in the shapes of
//! `shapes.rs`, in compact JSON: a socket's subscriber is sent it as it is; MCP's `events` reads it
//! back ([`LoggedEvent::value`]). An event no reader reads costs no JSON: MCP keeps a log for each
//! agent's seat, whether or not its agent calls `events`. A program's exit, MCP's own, comes as
//! JSON and is written as it is logged ([`EventLog::record`]). An `output_added` or
//! `output_changed` keeps the output as described when it is logged.
//!
//! **Bounds.** An event holds, on 64-bit Linux:
//! - its place in the log's ring, 192 bytes ([`LoggedEvent`]), the compositor's event within it;
//! - the event's texts, as they came: a title, an application id or a workspace's name, each cut
//!   to [`MAX_EVENT_TEXT`](yuna_ipc::MAX_EVENT_TEXT), 512 bytes; a `client_left`'s protocol error,
//!   Yuna's own sentence or wayland-server's, not cut; an output's description, 168 bytes and its
//!   name;
//! - once read, its line, its texts escaped there, a byte six at most (`\u0001`).
//!
//! Counted with a counting allocator, glibc's chunks included
//! ([measurements](../../../../docs/measurements.md)), beyond an event's place in the ring:
//! unread, a `focus`, a `window_closed` or a `client_refused` holds nothing, a `window_placed` its
//! workspace's name, 32 bytes for a short one, an `output_added` 208 bytes; read, a `focus` adds a
//! line of 64 bytes, a `window_placed` 144 to 176, a `window_opened` with short texts 160, an
//! `output_added` 288; a workspace's event, not counted, its name, as a `window_placed`. A
//! `window_opened` with both texts at the cut holds 1 KB, and 2.2 KB read;
//! 7.3 KB read at the very worst, its texts all control characters. A seat's log of
//! [`MAX_EVENTS`] holds 192 KiB of ring from its first event, some 7.7 MB at the very worst, every
//! event read, about 0.4 MB in practice, 0.2 MB unread. A subscriber holds one message beyond its socket's
//! buffer.

use std::cell::OnceCell;
use std::collections::VecDeque;

use rustc_hash::FxHashMap;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use yuna_types::{SeatId, WindowId};

use super::shapes;
use crate::compositor::{Compositor, OutputDescription};

/// How many events a seat's log keeps: its newest. Past it, the oldest is dropped and counted.
pub const MAX_EVENTS: usize = 1024;

/// An event's kind, as `events` and `subscribe` name it and filter on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A window opened: `yuna_ipc::Event::WindowOpened`.
    WindowOpened,
    /// A window closed.
    WindowClosed,
    /// A window's title or application id changed.
    WindowChanged,
    /// Where a window rests changed: its output, its workspace or its place.
    WindowPlaced,
    /// Whether a window floats, is fullscreen or is minimised changed.
    WindowStateChanged,
    /// A window left a ping unanswered.
    WindowUnresponsive,
    /// A window told unresponsive answered a ping again.
    WindowResponsive,
    /// The seat's focus moved.
    Focus,
    /// MCP's own: one of a seat's programs exited. The socket tells it never: `yuna --headless`
    /// starts no programs.
    ProgramExited,
    /// A client of the seat left, or was ended.
    ClientLeft,
    /// The seat's socket refused connections past its bound.
    ClientRefused,
    /// An output was added to the seat.
    OutputAdded,
    /// An output of the seat was removed.
    OutputRemoved,
    /// An output of the seat changed: its mode, or its place.
    OutputChanged,
    /// A workspace came to be listed on an output of the seat.
    WorkspaceAdded,
    /// A workspace's name, its output or whether its output shows it changed.
    WorkspaceChanged,
    /// A workspace is listed no more.
    WorkspaceRemoved,
}

impl Kind {
    /// Every kind, in the order MCP's `events` describes them.
    pub const ALL: [Kind; 17] = [
        Kind::WindowOpened,
        Kind::WindowClosed,
        Kind::WindowChanged,
        Kind::WindowPlaced,
        Kind::WindowStateChanged,
        Kind::WindowUnresponsive,
        Kind::WindowResponsive,
        Kind::Focus,
        Kind::ProgramExited,
        Kind::ClientLeft,
        Kind::ClientRefused,
        Kind::OutputAdded,
        Kind::OutputRemoved,
        Kind::OutputChanged,
        Kind::WorkspaceAdded,
        Kind::WorkspaceChanged,
        Kind::WorkspaceRemoved,
    ];

    /// Its name, in snake case, as serde reads it.
    pub fn name(self) -> &'static str {
        match self {
            Kind::WindowOpened => "window_opened",
            Kind::WindowClosed => "window_closed",
            Kind::WindowChanged => "window_changed",
            Kind::WindowPlaced => "window_placed",
            Kind::WindowStateChanged => "window_state_changed",
            Kind::WindowUnresponsive => "window_unresponsive",
            Kind::WindowResponsive => "window_responsive",
            Kind::Focus => "focus",
            Kind::ProgramExited => "program_exited",
            Kind::ClientLeft => "client_left",
            Kind::ClientRefused => "client_refused",
            Kind::OutputAdded => "output_added",
            Kind::OutputRemoved => "output_removed",
            Kind::OutputChanged => "output_changed",
            Kind::WorkspaceAdded => "workspace_added",
            Kind::WorkspaceChanged => "workspace_changed",
            Kind::WorkspaceRemoved => "workspace_removed",
        }
    }

    /// The kind of a compositor's event; none for a kind this revision does not know, which
    /// `yuna_ipc::Event`, `#[non_exhaustive]`, may add: such an event is not logged.
    pub fn of(event: &yuna_ipc::Event) -> Option<Kind> {
        use yuna_ipc::Event;
        Some(match event {
            Event::WindowOpened { .. } => Kind::WindowOpened,
            Event::WindowChanged { .. } => Kind::WindowChanged,
            Event::WindowPlaced { .. } => Kind::WindowPlaced,
            Event::WindowStateChanged { .. } => Kind::WindowStateChanged,
            Event::WindowUnresponsive { .. } => Kind::WindowUnresponsive,
            Event::WindowResponsive { .. } => Kind::WindowResponsive,
            Event::WindowClosed { .. } => Kind::WindowClosed,
            Event::Focus { .. } => Kind::Focus,
            Event::OutputAdded { .. } => Kind::OutputAdded,
            Event::OutputChanged { .. } => Kind::OutputChanged,
            Event::OutputRemoved { .. } => Kind::OutputRemoved,
            Event::WorkspaceAdded { .. } => Kind::WorkspaceAdded,
            Event::WorkspaceChanged { .. } => Kind::WorkspaceChanged,
            Event::WorkspaceRemoved { .. } => Kind::WorkspaceRemoved,
            Event::ClientLeft { .. } => Kind::ClientLeft,
            Event::ClientRefused { .. } => Kind::ClientRefused,
            _ => return None,
        })
    }
}

/// The window whose own fact `event` tells: its opening, texts, place, state, answers or close.
/// None for the focus, which is its seat's, and for the other kinds.
fn window_told(event: &yuna_ipc::Event) -> Option<WindowId> {
    use yuna_ipc::Event;
    match *event {
        Event::WindowOpened { window, .. }
        | Event::WindowChanged { window, .. }
        | Event::WindowPlaced { window, .. }
        | Event::WindowStateChanged { window, .. }
        | Event::WindowUnresponsive { window, .. }
        | Event::WindowResponsive { window, .. }
        | Event::WindowClosed { window, .. } => Some(window),
        _ => None,
    }
}

/// An event of a seat's log: what it tells, kept as it was recorded, and its JSON, written once,
/// when a reader first reads it.
#[derive(Debug)]
pub struct LoggedEvent {
    /// Its number in its seat's log, from 1, never reused while the seat lives.
    pub seq: u64,
    /// When it was recorded, on the clock's scale, in nanoseconds.
    pub time_ns: u64,
    /// Its kind, read when it was recorded.
    pub kind: Kind,
    /// The window whose own fact it tells, for the kinds `window_…`, none for `focus` and the
    /// others: what a subscriber's pages of windows may have told already.
    pub window: Option<WindowId>,
    content: Content,
}

/// What an event tells.
#[derive(Debug)]
enum Content {
    /// The compositor's event, with what its JSON names beside it: a `client_left`'s client's
    /// program, MCP's, and an output added or changed's description, as it was when the event
    /// was logged. Its line is written the first time a reader reads it.
    Compositor {
        event: yuna_ipc::Event,
        program: Option<u64>,
        description: Option<Box<OutputDescription>>,
        line: OnceCell<Box<str>>,
    },
    /// Its line, written as it was logged from fields given as JSON ([`EventLog::record`]).
    Written(Box<str>),
}

impl LoggedEvent {
    /// Its JSON, one line in compact form, without its newline: `seq`, `time_ns`, `kind` and its
    /// fields, the compositor's in the shapes of `shapes.rs`. What a subscriber is sent as it is,
    /// and MCP's `events` reads back ([`LoggedEvent::value`]). Written the first time it is
    /// asked, and kept: once for every reader.
    pub fn json(&self) -> &str {
        match &self.content {
            Content::Compositor {
                event,
                program,
                description,
                line,
            } => line.get_or_init(|| {
                let fields = shapes::event_fields(event, *program, description.as_deref());
                write_line(self.seq, self.time_ns, self.kind, fields)
            }),
            Content::Written(line) => line,
        }
    }

    /// Its JSON ([`LoggedEvent::json`]) read back, as MCP's `events` gives it: every number as
    /// it was written, serde_json's `float_roundtrip` on (the workspace's `Cargo.toml`). Null,
    /// and logged as an error, if serde_json could not read what it wrote, which it always can.
    pub fn value(&self) -> Value {
        serde_json::from_str(self.json()).unwrap_or_else(|error| {
            tracing::error!(%error, seq = self.seq, "an event's JSON does not read back");
            Value::Null
        })
    }

    /// An event whose JSON names `window`, for a test of the readers.
    #[cfg(test)]
    pub(super) fn for_test(seq: u64, kind: Kind, window: Option<WindowId>) -> LoggedEvent {
        LoggedEvent {
            seq,
            time_ns: 0,
            kind,
            window,
            content: Content::Written(write_line(
                seq,
                0,
                kind,
                json!({ "window": window.map(|window| window.0) }),
            )),
        }
    }
}

/// An event's line: `fields`, an object, with its `seq`, `time_ns` and `kind`, in compact JSON,
/// its keys in order.
fn write_line(seq: u64, time_ns: u64, kind: Kind, fields: Value) -> Box<str> {
    // Every caller gives an object; anything else would lose its fields, never the event.
    let mut object = match fields {
        Value::Object(object) => object,
        _ => Map::new(),
    };
    object.insert("seq".to_owned(), json!(seq));
    object.insert("time_ns".to_owned(), json!(time_ns));
    object.insert("kind".to_owned(), json!(kind.name()));
    Value::Object(object).to_string().into_boxed_str()
}

/// A seat's events: the newest kept, the older dropped and counted.
#[derive(Debug, Default)]
struct SeatEvents {
    /// Its newest event's number, 0 before its first.
    last_seq: u64,
    kept: VecDeque<LoggedEvent>,
    /// How many of its oldest events were dropped: those numbered 1 to `dropped`.
    dropped: u64,
}

impl SeatEvents {
    /// The number its next event takes.
    fn next_seq(&self) -> u64 {
        self.last_seq + 1
    }

    /// Keeps `event`, numbered [`SeatEvents::next_seq`], and drops the oldest past
    /// [`MAX_EVENTS`]. The ring takes its whole size at its first event, so that it never grows
    /// while Yuna serves: grown by doubling as it filled, it held 12 KB more every few rounds of
    /// parity's `motion`, a growth a frame that no frame costs.
    fn keep(&mut self, event: LoggedEvent) {
        self.last_seq = event.seq;
        if self.kept.capacity() < MAX_EVENTS {
            self.kept.reserve_exact(MAX_EVENTS - self.kept.len());
        }
        // The oldest goes first, so that the ring never grows past its bound.
        if self.kept.len() >= MAX_EVENTS && self.kept.pop_front().is_some() {
            self.dropped += 1;
        }
        self.kept.push_back(event);
    }

    /// How many events with a number above `after` were dropped: exact, since the numbers
    /// dropped are the first ones, with no gap.
    fn missed(&self, after: u64) -> u64 {
        self.dropped.saturating_sub(after)
    }

    /// Its events kept numbered above `after`, oldest first.
    fn after(&self, after: u64) -> impl Iterator<Item = &LoggedEvent> {
        let start = self.kept.partition_point(|event| event.seq <= after);
        self.kept.range(start..)
    }
}

/// What a read of a seat's log gives ([`EventLog::read`]).
#[derive(Debug)]
pub struct Reading<'a> {
    /// The events after the cursor that match, oldest first, at most the read's limit.
    pub events: Vec<&'a LoggedEvent>,
    /// The cursor to give next: the last event given when more wait, else the seat's newest
    /// number.
    pub next: u64,
    /// How many events of the seat after the cursor the log dropped, of any kind.
    pub missed: u64,
}

/// Seats' logs of events, each numbered on its own.
#[derive(Debug, Default)]
pub struct EventLog {
    seats: FxHashMap<SeatId, SeatEvents>,
}

impl EventLog {
    /// `seat`'s newest event's number, 0 before its first and for a seat without a log.
    pub fn last_seq(&self, seat: SeatId) -> u64 {
        self.seats.get(&seat).map_or(0, |log| log.last_seq)
    }

    /// Gives `seat` a log, if it has none.
    pub fn add_seat(&mut self, seat: SeatId) {
        self.seats.entry(seat).or_default();
    }

    /// Forgets `seat`'s log: its seat closed.
    pub fn remove_seat(&mut self, seat: SeatId) {
        self.seats.remove(&seat);
    }

    /// Whether `seat` has a log.
    pub fn has_seat(&self, seat: SeatId) -> bool {
        self.seats.contains_key(&seat)
    }

    /// Records an event of `kind`, of `window`'s own facts when given, with `fields`, an object,
    /// on `seat`'s log at `time_ns`, with the seat's next number: its JSON written now, and
    /// `fields` dropped. Drops the seat's oldest past [`MAX_EVENTS`]. Nothing for a seat without
    /// a log.
    pub fn record(
        &mut self,
        seat: SeatId,
        time_ns: u64,
        kind: Kind,
        window: Option<WindowId>,
        fields: Value,
    ) {
        let Some(log) = self.seats.get_mut(&seat) else {
            return;
        };
        let seq = log.next_seq();
        log.keep(LoggedEvent {
            seq,
            time_ns,
            kind,
            window,
            content: Content::Written(write_line(seq, time_ns, kind, fields)),
        });
    }

    /// Forgets `seat`'s events kept, counted as dropped, when no reader will read them: its
    /// numbering goes on from its newest, and `missed` stays exact for any cursor, every number up
    /// to the newest being dropped. Nothing for a seat without a log.
    pub fn forget_kept(&mut self, seat: SeatId) {
        if let Some(log) = self.seats.get_mut(&seat) {
            log.kept = VecDeque::new();
            log.dropped = log.last_seq;
        }
    }

    /// Records the compositor's `event` on its seat's log, with the seat's next number, as it is:
    /// its JSON, its fields in the socket's shapes (`shapes::event_fields`), is written when a
    /// reader first reads it ([`LoggedEvent::json`]). `program` is a `client_left`'s client's
    /// program, MCP's; `outputs`, the outputs described now ([`outputs_described_for`]), from
    /// which an output added or changed keeps its description. Drops the seat's oldest past
    /// [`MAX_EVENTS`]. An event of a kind this revision does not know is not recorded, and logged
    /// at debug; nothing is kept for a seat without a log.
    pub fn record_compositor_event(
        &mut self,
        time_ns: u64,
        event: yuna_ipc::Event,
        program: Option<u64>,
        outputs: &[OutputDescription],
    ) {
        let Some(log) = self.seats.get_mut(&event.seat()) else {
            return;
        };
        let Some(kind) = Kind::of(&event) else {
            tracing::debug!(
                ?event,
                "an event of a kind the log does not know is not told"
            );
            return;
        };
        let description = match event {
            yuna_ipc::Event::OutputAdded { output, .. }
            | yuna_ipc::Event::OutputChanged { output, .. } => outputs
                .iter()
                .find(|described| described.id == output)
                .map(|described| Box::new(described.clone())),
            _ => None,
        };
        log.keep(LoggedEvent {
            seq: log.next_seq(),
            time_ns,
            kind,
            window: window_told(&event),
            content: Content::Compositor {
                event,
                program,
                description,
                line: OnceCell::new(),
            },
        });
    }

    /// `seat`'s events numbered above `after` whose kind is among `kinds`, any kind without,
    /// `limit` at most.
    pub fn read(
        &self,
        seat: SeatId,
        after: u64,
        kinds: Option<&[Kind]>,
        limit: usize,
    ) -> Reading<'_> {
        let Some(log) = self.seats.get(&seat) else {
            return Reading {
                events: Vec::new(),
                next: 0,
                missed: 0,
            };
        };
        let mut matching = log
            .after(after)
            .filter(|event| kinds.is_none_or(|kinds| kinds.contains(&event.kind)));
        let events: Vec<&LoggedEvent> = matching.by_ref().take(limit).collect();
        let next = match (matching.next(), events.last()) {
            (Some(_), Some(last)) => last.seq,
            _ => log.last_seq,
        };
        Reading {
            events,
            next,
            missed: log.missed(after),
        }
    }

    /// `seat`'s events kept numbered above `after`, oldest first: none for a seat without a log.
    pub fn after(&self, seat: SeatId, after: u64) -> impl Iterator<Item = &LoggedEvent> {
        self.seats
            .get(&seat)
            .into_iter()
            .flat_map(move |log| log.after(after))
    }

    /// How many of `seat`'s events numbered above `after` its log dropped: exact.
    pub fn missed(&self, seat: SeatId, after: u64) -> u64 {
        self.seats.get(&seat).map_or(0, |log| log.missed(after))
    }
}

/// The outputs as described now, when `events` tells an output added or changed, whose
/// description [`EventLog::record_compositor_event`] takes from them; none otherwise, so that a
/// round without such an event describes no output.
pub fn outputs_described_for(
    events: &[yuna_ipc::Event],
    compositor: &Compositor,
) -> Vec<OutputDescription> {
    let describes = events.iter().any(|event| {
        matches!(
            event,
            yuna_ipc::Event::OutputAdded { .. } | yuna_ipc::Event::OutputChanged { .. }
        )
    });
    if describes {
        compositor.output_descriptions()
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OutputMode;
    use yuna_types::{OutputId, Rect, WorkspaceId};

    const SEAT: SeatId = SeatId(2);

    fn record_focus(log: &mut EventLog, seat: SeatId, n: u64) {
        let focus = yuna_ipc::Event::Focus {
            seat,
            window: Some(WindowId(n)),
        };
        log.record_compositor_event(n, focus, None, &[]);
    }

    /// The JSON of the one event `event` makes, logged on its seat's empty log at time 40, read
    /// back from its line, which is that value written.
    fn logged(event: yuna_ipc::Event, program: Option<u64>) -> Value {
        let seat = event.seat();
        let mut log = EventLog::default();
        log.add_seat(seat);
        let output = OutputDescription {
            id: OutputId(2),
            seat: SEAT,
            name: "HEADLESS-2".to_owned(),
            mode: OutputMode::new(1280, 720, 120.0, 1.0).expect("a mode"),
            rect: Rect {
                x: 2560.0,
                y: 0.0,
                w: 1280.0,
                h: 720.0,
            },
        };
        log.record_compositor_event(40, event, program, &[output]);
        let event = log.after(seat, 0).last().expect("an event logged");
        let value = event.value();
        assert_eq!(
            event.json(),
            value.to_string(),
            "its line is its value written"
        );
        value
    }

    #[test]
    fn a_seats_log_keeps_its_newest_and_counts_what_it_dropped() {
        let mut log = EventLog::default();
        log.add_seat(SEAT);
        record_focus(&mut log, SeatId(9), 0);
        assert_eq!(
            log.last_seq(SeatId(9)),
            0,
            "a seat without a log records nothing"
        );
        for n in 0..(MAX_EVENTS as u64 + 10) {
            record_focus(&mut log, SEAT, n);
        }
        let newest = log.last_seq(SEAT);
        assert_eq!(newest, MAX_EVENTS as u64 + 10);
        let read = log.read(SEAT, 0, None, 256);
        assert_eq!(read.missed, 10);
        assert_eq!(read.events.len(), 256);
        assert_eq!(read.events[0].seq, 11);
        // More wait: the cursor is the last event given.
        assert_eq!(read.next, 11 + 256 - 1);
        assert_eq!(log.read(SEAT, 5, None, 256).missed, 5);
        assert_eq!(log.missed(SEAT, 5), 5);
        assert_eq!(log.read(SEAT, 10, None, 256).missed, 0);
        let last = log.read(SEAT, newest - 1, None, 256);
        assert_eq!(last.events.len(), 1);
        assert_eq!(last.next, newest);
        let filtered = log.read(SEAT, 0, Some(&[Kind::WindowClosed]), 256);
        assert_eq!((filtered.events.len(), filtered.next), (0, newest));
        assert_eq!(log.after(SEAT, newest - 3).count(), 3);
        assert_eq!(log.after(SeatId(9), 0).count(), 0);
        assert!(
            log.seats[&SEAT].kept.capacity() < 2 * MAX_EVENTS,
            "the ring drops its oldest before it grows past its bound"
        );
    }

    /// A seat's ring takes its whole size at its first event and never grows after it: parity's
    /// `motion` counts a ring that doubles as it fills as heap growth a frame.
    #[test]
    fn a_seats_ring_takes_its_size_at_its_first_event() {
        let mut log = EventLog::default();
        log.add_seat(SEAT);
        record_focus(&mut log, SEAT, 0);
        let first = log.seats[&SEAT].kept.capacity();
        assert!(first >= MAX_EVENTS, "{first}");
        for n in 0..3 * MAX_EVENTS {
            record_focus(&mut log, SEAT, n as u64);
        }
        assert_eq!(log.seats[&SEAT].kept.capacity(), first, "it never grew");
    }

    /// A log whose events are forgotten, its readers gone, numbers on from its newest, and tells
    /// any cursor exactly how many it missed: every event up to the newest.
    #[test]
    fn a_log_forgotten_numbers_on_and_misses_exactly() {
        let mut log = EventLog::default();
        log.add_seat(SEAT);
        for n in 1..=10 {
            record_focus(&mut log, SEAT, n);
        }
        log.forget_kept(SEAT);
        assert_eq!(log.last_seq(SEAT), 10, "its numbering is kept");
        assert_eq!(log.after(SEAT, 0).count(), 0, "nothing is kept");
        assert_eq!(log.missed(SEAT, 0), 10);
        assert_eq!(log.missed(SEAT, 4), 6);
        assert_eq!(log.missed(SEAT, 10), 0);
        record_focus(&mut log, SEAT, 11);
        let read = log.read(SEAT, 10, None, 256);
        assert_eq!(read.events.len(), 1);
        assert_eq!((read.events[0].seq, read.next, read.missed), (11, 11, 0));
        assert_eq!(log.read(SEAT, 3, None, 256).missed, 7);
        log.forget_kept(SeatId(9));
        assert!(!log.has_seat(SeatId(9)), "a seat without a log gets none");
    }

    /// Two seats' events interleaved, each seat past [`MAX_EVENTS`] and then past
    /// [`MAX_EVENTS`] times more: each numbers its own from 1, and a cursor anywhere in the part
    /// its log dropped is told exactly how many it missed.
    #[test]
    fn interleaved_seats_number_their_own_and_miss_exactly() {
        let mut log = EventLog::default();
        let other = SeatId(3);
        log.add_seat(SEAT);
        log.add_seat(other);
        // 1,124 events each, alternating.
        for n in 0..(2 * MAX_EVENTS as u64 + 200) {
            let seat = if n % 2 == 0 { SEAT } else { other };
            record_focus(&mut log, seat, n);
        }
        assert_eq!(log.last_seq(SEAT), MAX_EVENTS as u64 + 100);
        assert_eq!(log.last_seq(other), MAX_EVENTS as u64 + 100);
        // Each dropped its first 100.
        assert_eq!(log.missed(SEAT, 0), 100);
        assert_eq!(log.missed(SEAT, 37), 63);
        assert_eq!(log.missed(SEAT, 99), 1);
        assert_eq!(log.missed(SEAT, 100), 0);
        assert_eq!(log.missed(other, 50), 50);
        let read = log.read(SEAT, 37, None, 256);
        assert_eq!(
            read.events[0].seq, 101,
            "the oldest kept follows the dropped"
        );
        assert!(
            read.events
                .iter()
                .all(|event| event.value()["window"].as_u64().is_some_and(|n| n % 2 == 0)),
            "a seat's log holds its own events alone"
        );
        // Far past the bound, more than MAX_EVENTS times: still exact, at any cursor.
        for n in 0..(4 * MAX_EVENTS as u64 * MAX_EVENTS as u64 / 256) {
            let seat = if n % 3 == 0 { other } else { SEAT };
            record_focus(&mut log, seat, n);
        }
        let newest = log.last_seq(SEAT);
        let dropped = newest - MAX_EVENTS as u64;
        assert_eq!(log.missed(SEAT, 0), dropped);
        assert_eq!(log.missed(SEAT, 1), dropped - 1);
        assert_eq!(log.missed(SEAT, dropped / 2), dropped - dropped / 2);
        assert_eq!(log.missed(SEAT, dropped), 0);
        assert_eq!(
            log.after(SEAT, dropped).next().map(|event| event.seq),
            Some(dropped + 1)
        );
        let other_newest = log.last_seq(other);
        assert_eq!(log.missed(other, 0), other_newest - MAX_EVENTS as u64);
        log.remove_seat(SEAT);
        assert!(!log.has_seat(SEAT));
        assert!(log.read(SEAT, 0, None, 256).events.is_empty());
        assert_eq!(log.last_seq(SEAT), 0);
    }

    /// Each of the compositor's kinds is one the log knows: the list names every kind
    /// `yuna_ipc::Event` has, sixteen, MCP's own `program_exited` apart; and each tells its
    /// window when it tells a window's own fact, never for the focus nor a workspace.
    #[test]
    fn every_kind_of_the_compositors_is_known() {
        use yuna_ipc::Event;
        let seat = SEAT;
        let window = WindowId(1);
        let output = OutputId(1);
        let told = [
            (
                Event::WindowOpened {
                    seat,
                    window,
                    app_id: None,
                    title: None,
                    pid: None,
                    shell: yuna_types::WindowShell::Xdg,
                },
                Kind::WindowOpened,
            ),
            (
                Event::WindowChanged {
                    seat,
                    window,
                    title: None,
                    app_id: None,
                },
                Kind::WindowChanged,
            ),
            (
                Event::WindowPlaced {
                    seat,
                    window,
                    output: None,
                    workspace_id: None,
                    workspace: None,
                    place: None,
                },
                Kind::WindowPlaced,
            ),
            (
                Event::WindowStateChanged {
                    seat,
                    window,
                    floating: false,
                    fullscreen: true,
                    minimised: false,
                },
                Kind::WindowStateChanged,
            ),
            (
                Event::WindowUnresponsive { seat, window },
                Kind::WindowUnresponsive,
            ),
            (
                Event::WindowResponsive { seat, window },
                Kind::WindowResponsive,
            ),
            (Event::WindowClosed { seat, window }, Kind::WindowClosed),
            (
                Event::Focus {
                    seat,
                    window: Some(window),
                },
                Kind::Focus,
            ),
            (Event::OutputAdded { seat, output }, Kind::OutputAdded),
            (Event::OutputChanged { seat, output }, Kind::OutputChanged),
            (Event::OutputRemoved { seat, output }, Kind::OutputRemoved),
            (
                Event::WorkspaceAdded {
                    seat,
                    workspace_id: WorkspaceId(3),
                    name: None,
                    output,
                    shown: true,
                },
                Kind::WorkspaceAdded,
            ),
            (
                Event::WorkspaceChanged {
                    seat,
                    workspace_id: WorkspaceId(3),
                    name: Some("web".to_owned()),
                    output,
                    shown: false,
                },
                Kind::WorkspaceChanged,
            ),
            (
                Event::WorkspaceRemoved {
                    seat,
                    workspace_id: WorkspaceId(3),
                },
                Kind::WorkspaceRemoved,
            ),
            (
                Event::ClientLeft {
                    seat,
                    client: 1,
                    pid: None,
                    error: None,
                },
                Kind::ClientLeft,
            ),
            (
                Event::ClientRefused {
                    seat,
                    bound: 1,
                    refused: 1,
                },
                Kind::ClientRefused,
            ),
        ];
        assert_eq!(
            told.len() + 1,
            Kind::ALL.len(),
            "program_exited is MCP's own"
        );
        for (event, kind) in told {
            assert_eq!(Kind::of(&event), Some(kind));
            let names_its_window = kind.name().starts_with("window_");
            assert_eq!(window_told(&event).is_some(), names_its_window, "{kind:?}");
        }
    }

    #[test]
    fn an_event_gives_its_number_time_kind_and_fields() {
        let seat = SEAT;
        let left = logged(
            yuna_ipc::Event::ClientLeft {
                seat,
                client: 9,
                pid: Some(77),
                error: Some(yuna_ipc::ProtocolError::new(
                    "wl_subcompositor".to_owned(),
                    5,
                    0,
                    "role".to_owned(),
                )),
            },
            Some(2),
        );
        assert_eq!(
            left,
            json!({"seq": 1, "time_ns": 40, "kind": "client_left", "pid": 77, "program": 2,
                   "reason": "protocol_error", "error": {"interface": "wl_subcompositor",
                   "object": 5, "code": 0, "message": "role"}})
        );
        let closed = logged(
            yuna_ipc::Event::ClientLeft {
                seat,
                client: 10,
                pid: None,
                error: None,
            },
            None,
        );
        assert_eq!(closed["reason"], json!("closed"));
        assert_eq!(closed["error"], Value::Null);
        let placed = logged(
            yuna_ipc::Event::WindowPlaced {
                seat,
                window: WindowId(1),
                output: None,
                workspace_id: Some(WorkspaceId(6)),
                workspace: Some("web".to_owned()),
                place: None,
            },
            None,
        );
        assert_eq!(
            placed,
            json!({"seq": 1, "time_ns": 40, "kind": "window_placed", "window": 1,
                   "output": null, "workspace_id": 6, "workspace": "web", "place": null})
        );
        let state = logged(
            yuna_ipc::Event::WindowStateChanged {
                seat,
                window: WindowId(1),
                floating: true,
                fullscreen: false,
                minimised: true,
            },
            None,
        );
        assert_eq!(
            state,
            json!({"seq": 1, "time_ns": 40, "kind": "window_state_changed", "window": 1,
                   "floating": true, "fullscreen": false, "minimised": true})
        );
        let responsive = logged(
            yuna_ipc::Event::WindowResponsive {
                seat,
                window: WindowId(1),
            },
            None,
        );
        assert_eq!(
            responsive,
            json!({"seq": 1, "time_ns": 40, "kind": "window_responsive", "window": 1})
        );
        let added = logged(
            yuna_ipc::Event::WorkspaceAdded {
                seat,
                workspace_id: WorkspaceId(6),
                name: Some("web".to_owned()),
                output: OutputId(2),
                shown: false,
            },
            None,
        );
        assert_eq!(
            added,
            json!({"seq": 1, "time_ns": 40, "kind": "workspace_added", "workspace_id": 6,
                   "name": "web", "output": 2, "shown": false})
        );
        let changed = logged(
            yuna_ipc::Event::WorkspaceChanged {
                seat,
                workspace_id: WorkspaceId(6),
                name: None,
                output: OutputId(1),
                shown: true,
            },
            None,
        );
        assert_eq!(
            changed,
            json!({"seq": 1, "time_ns": 40, "kind": "workspace_changed", "workspace_id": 6,
                   "name": null, "output": 1, "shown": true})
        );
        let removed = logged(
            yuna_ipc::Event::WorkspaceRemoved {
                seat,
                workspace_id: WorkspaceId(6),
            },
            None,
        );
        assert_eq!(
            removed,
            json!({"seq": 1, "time_ns": 40, "kind": "workspace_removed", "workspace_id": 6})
        );
        let refused = logged(
            yuna_ipc::Event::ClientRefused {
                seat,
                bound: crate::MAX_CLIENTS_PER_SEAT,
                refused: 3,
            },
            None,
        );
        assert_eq!(
            refused,
            json!({"seq": 1, "time_ns": 40, "kind": "client_refused", "bound": 256,
                   "refused": 3})
        );
    }

    /// An output added or changed carries its description as `outputs` gives it, from the
    /// outputs described when it is logged; null for one no longer described. An output removed
    /// carries its id alone.
    #[test]
    fn an_output_added_or_changed_carries_its_description() {
        let added = logged(
            yuna_ipc::Event::OutputAdded {
                seat: SEAT,
                output: OutputId(2),
            },
            None,
        );
        assert_eq!(added["output"], json!(2));
        assert_eq!(
            added["description"],
            json!({
                "id": 2, "seat": 2, "name": "HEADLESS-2", "width": 1280, "height": 720,
                "refresh_mhz": 120_000, "scale": 1.0, "vrr": null, "hdr": null,
                "logical": {"x": 2560.0, "y": 0.0, "width": 1280.0, "height": 720.0},
            })
        );
        let unknown = logged(
            yuna_ipc::Event::OutputChanged {
                seat: SEAT,
                output: OutputId(9),
            },
            None,
        );
        assert_eq!(unknown["description"], Value::Null);
        let removed = logged(
            yuna_ipc::Event::OutputRemoved {
                seat: SEAT,
                output: OutputId(2),
            },
            None,
        );
        assert_eq!(
            removed,
            json!({"seq": 1, "time_ns": 40, "kind": "output_removed", "output": 2})
        );
    }

    /// The compositor's event is written to JSON when a reader first reads it, never before, and
    /// once: a log no reader reads holds no JSON. A record's fields are written as they are
    /// logged.
    #[test]
    fn an_event_is_written_when_first_read_and_once() {
        let mut log = EventLog::default();
        log.add_seat(SEAT);
        record_focus(&mut log, SEAT, 7);
        log.record(SEAT, 8, Kind::ProgramExited, None, json!({ "program": 3 }));
        let line_written = |event: &LoggedEvent| match &event.content {
            Content::Compositor { line, .. } => line.get().is_some(),
            Content::Written(_) => true,
        };
        let focus = log.after(SEAT, 0).next().expect("the focus logged");
        assert!(!line_written(focus), "unread, no JSON");
        let first = focus.json();
        assert!(line_written(focus));
        assert!(std::ptr::eq(first, focus.json()), "written once");
        assert_eq!(first, r#"{"kind":"focus","seq":1,"time_ns":7,"window":7}"#);
        let exited = log.after(SEAT, 1).next().expect("the exit logged");
        assert_eq!(
            exited.json(),
            r#"{"kind":"program_exited","program":3,"seq":2,"time_ns":8}"#
        );
    }

    /// An event's floats are read back from its line as they were written: a window's place at
    /// scales 2.25 and 1.1, whose coordinates serde_json reads a unit of the last place off
    /// without its `float_roundtrip`.
    #[test]
    fn an_events_floats_read_back_as_they_were() {
        let place = Rect {
            x: 22.0 / 2.25,
            y: 2.0 / 1.1,
            w: 1.0 / 1.1,
            h: 23.0 / 2.25,
        };
        let placed = logged(
            yuna_ipc::Event::WindowPlaced {
                seat: SEAT,
                window: WindowId(1),
                output: Some(OutputId(1)),
                workspace_id: Some(WorkspaceId(1)),
                workspace: None,
                place: Some(place),
            },
            None,
        );
        for (key, float) in [
            ("x", place.x),
            ("y", place.y),
            ("width", place.w),
            ("height", place.h),
        ] {
            assert_eq!(
                placed["place"][key].as_f64().map(f64::to_bits),
                Some(float.to_bits()),
                "{key}: {float} read back as {}",
                placed["place"][key]
            );
        }
    }
}
