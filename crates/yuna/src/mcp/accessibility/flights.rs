//! The walks' calls waiting for a reply on one seat's accessibility bus, and what each
//! application owes
//! ([ADR-0190](../../../../../docs/adr/0190-accessibility-a-session-bus-beside-each-seats-chromium-woken-nothing-awake-at-rest.md)).
//!
//! The bus has no reply timeout (`bus.rs`): a call to a program that never answers, frozen by
//! SIGSTOP or hung, waits as long as the program lives. Yuna bounds what such a program costs:
//!
//! - A walk's calls are **in flight** while their walk is under way.
//! - When a walk ends, cut at its deadline or its wait's end, or dropped with its call, the calls
//!   it still waits on become **stuck calls** of their application, keyed by its bus name: they
//!   leave the bus's calls in flight, so that a frozen program never holds the other programs'
//!   walks. A stuck call is **overdue** from its walk's end or from its own deadline, its send
//!   plus [`APP_DEADLINE`], whichever is later. A reply, from the application or the bus's error
//!   once it left, releases one; the application's end, which the bus tells, releases them all.
//! - An application is **not answering** when one of its stuck calls is overdue and nothing came
//!   from it since the first became so, or when it owes [`IN_FLIGHT_PER_APP`] stuck calls: a
//!   later walk sends it no call, tells it so, and does not wait its deadline for it
//!   ([`Room::NotAnswering`]).
//!
//! What came from an application is any message from its connection, read while it has calls
//! waiting: from its first call sent, before any of them can be overdue.
//!
//! Bounds, checked before each call a walk sends ([`Flights::has_room`]): one application's calls
//! waiting, every walk's in flight and its stuck calls together, [`IN_FLIGHT_PER_APP`] at most,
//! however many walks run at once; the bus's calls in flight, [`super::MAX_IN_FLIGHT`]; the bus's
//! calls waiting, in flight and stuck, [`MAX_WALK_CALLS`], which the bus's
//! `max_replies_per_connection` covers ([`super::bus::MAX_REPLIES`]). Everything here is counted
//! on Yuna's loop, by its owner, the seat's accessibility bus (`mod.rs`): no timer, nothing that
//! runs at rest.

use std::collections::HashMap;
use std::time::Instant;

use super::reader::{IN_FLIGHT_PER_APP, Room};
use super::registry::MAX_APPS;
use super::{APP_DEADLINE, MAX_IN_FLIGHT};

/// The most walks' calls waiting for a reply on one bus: those in flight, and the stuck calls of
/// every application, [`IN_FLIGHT_PER_APP`] each at most.
pub(super) const MAX_WALK_CALLS: usize = MAX_IN_FLIGHT + MAX_APPS * IN_FLIGHT_PER_APP;

/// The walks' calls waiting for a reply on one accessibility bus.
#[derive(Debug, Default)]
pub(super) struct Flights {
    /// Calls of walks under way, every application's together.
    in_flight: usize,
    /// Stuck calls, every application's together.
    stuck: usize,
    /// The applications with calls waiting, in flight or stuck, by bus name.
    apps: HashMap<String, Waiting>,
}

/// One application's calls waiting for a reply.
#[derive(Debug, Default)]
struct Waiting {
    /// Its calls of walks under way, every walk's together.
    in_flight: usize,
    /// Its stuck calls, by serial on Yuna's connection: when each became overdue.
    stuck: HashMap<u32, Instant>,
    /// When a message last came from its connection while it had calls waiting.
    heard: Option<Instant>,
}

impl Waiting {
    /// Its calls waiting, in flight and stuck.
    fn count(&self) -> usize {
        self.in_flight + self.stuck.len()
    }
}

impl Flights {
    /// Calls of walks under way, every application's together.
    #[cfg(test)]
    pub(super) fn in_flight(&self) -> usize {
        self.in_flight
    }

    /// Stuck calls, every application's together.
    #[cfg(test)]
    pub(super) fn stuck(&self) -> usize {
        self.stuck
    }

    /// Whether a walk may send another call to the application `app`: it has fewer than
    /// [`IN_FLIGHT_PER_APP`] calls waiting, every walk's and its stuck calls together, and the bus
    /// has room.
    pub(super) fn has_room(&self, app: &str) -> bool {
        let waiting = self.apps.get(app).map_or(0, Waiting::count);
        waiting < IN_FLIGHT_PER_APP
            && self.in_flight < MAX_IN_FLIGHT
            && self.in_flight + self.stuck < MAX_WALK_CALLS
    }

    /// A walk's call to the application `app` was sent.
    pub(super) fn sent(&mut self, app: &str) {
        self.in_flight += 1;
        match self.apps.get_mut(app) {
            Some(waiting) => waiting.in_flight += 1,
            None => {
                let waiting = Waiting {
                    in_flight: 1,
                    ..Waiting::default()
                };
                self.apps.insert(app.to_owned(), waiting);
            }
        }
    }

    /// A walk under way took the reply to one of its calls to the application `app`.
    pub(super) fn answered(&mut self, app: &str) {
        if self.take_in_flight(app) {
            self.forget_if_done(app);
        }
    }

    /// The call `serial` to the application `app`, sent at `sent`, still waits when its walk ends
    /// at `ended`: it becomes one of the application's stuck calls, overdue from `ended` or its own
    /// deadline, its send plus [`APP_DEADLINE`], whichever is later.
    pub(super) fn leave_behind(&mut self, app: &str, serial: u32, sent: Instant, ended: Instant) {
        if !self.take_in_flight(app) {
            return;
        }
        let overdue = ended.max(sent + APP_DEADLINE);
        if let Some(waiting) = self.apps.get_mut(app)
            && waiting.stuck.insert(serial, overdue).is_none()
        {
            self.stuck += 1;
        }
    }

    /// Takes one call off the application `app`'s calls in flight and the bus's: false when it
    /// has none.
    fn take_in_flight(&mut self, app: &str) -> bool {
        let Some(waiting) = self
            .apps
            .get_mut(app)
            .filter(|waiting| waiting.in_flight > 0)
        else {
            return false;
        };
        waiting.in_flight -= 1;
        self.in_flight -= 1;
        true
    }

    /// The stuck call `serial` of the application `app` was answered, by it or by the bus.
    pub(super) fn stuck_answered(&mut self, app: &str, serial: u32) {
        let Some(waiting) = self.apps.get_mut(app) else {
            return;
        };
        if waiting.stuck.remove(&serial).is_some() {
            self.stuck -= 1;
        }
        self.forget_if_done(app);
    }

    /// A message came from the connection `sender` at `now`.
    pub(super) fn heard_from(&mut self, sender: &str, now: Instant) {
        if let Some(waiting) = self.apps.get_mut(sender) {
            waiting.heard = Some(now);
        }
    }

    /// The connection `name` left the bus: its stuck calls will never be answered by it, and are
    /// forgotten. Its calls in flight stay counted until their walks take the bus's errors for
    /// them, or end.
    pub(super) fn name_lost(&mut self, name: &str) {
        let Some(waiting) = self.apps.get_mut(name) else {
            return;
        };
        self.stuck -= waiting.stuck.len();
        waiting.stuck.clear();
        self.forget_if_done(name);
    }

    /// Forgets the application `app` once it has no call waiting.
    fn forget_if_done(&mut self, app: &str) {
        if self
            .apps
            .get(app)
            .is_some_and(|waiting| waiting.count() == 0)
        {
            self.apps.remove(app);
        }
    }

    /// Whether a walk that starts at `now` asks the application `app` anything: not when it is
    /// not answering. One that is asked has [`IN_FLIGHT_PER_APP`] calls waiting at most, its
    /// stuck calls among them ([`Flights::has_room`]).
    pub(super) fn room(&self, app: &str, now: Instant) -> Room {
        let Some(waiting) = self.apps.get(app) else {
            return Room::Open;
        };
        let Some(&overdue_since) = waiting.stuck.values().min() else {
            return Room::Open;
        };
        let owed = waiting.stuck.len();
        let silent_since_overdue =
            overdue_since <= now && waiting.heard.is_none_or(|heard| heard < overdue_since);
        if silent_since_overdue || owed >= IN_FLIGHT_PER_APP {
            Room::NotAnswering { owed }
        } else {
            Room::Open
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// `count` walks' calls sent to `app`.
    fn sent(flights: &mut Flights, app: &str, count: usize) {
        for _ in 0..count {
            flights.sent(app);
        }
    }

    /// A walk cut at its deadline leaves its calls still waiting to their application: they leave
    /// the bus's calls in flight, which another application's walk needs, and count against the
    /// application alone. Nothing came from it since: it is not answering.
    #[test]
    fn calls_cut_at_the_deadline_move_to_their_application() {
        let mut flights = Flights::default();
        let walked = Instant::now();
        let cut = walked + APP_DEADLINE;
        sent(&mut flights, ":1.4", 5);
        // Two answered within the walk.
        flights.answered(":1.4");
        flights.answered(":1.4");
        assert_eq!(flights.in_flight(), 3);
        for serial in [3, 4, 5] {
            flights.leave_behind(":1.4", serial, walked, cut);
        }
        assert_eq!((flights.in_flight(), flights.stuck()), (0, 3));
        assert_eq!(flights.room(":1.4", cut), Room::NotAnswering { owed: 3 });
        // Another application owes nothing.
        assert_eq!(flights.room(":1.9", cut), Room::Open);
        assert!(flights.has_room(":1.9"));
    }

    /// A reply to a stuck call releases it alone; the last one released, the application owes
    /// nothing. The bus's error for an application that left releases the same way.
    #[test]
    fn a_reply_releases_one_stuck_call() {
        let mut flights = Flights::default();
        let walked = Instant::now();
        let cut = walked + APP_DEADLINE;
        sent(&mut flights, ":1.4", 2);
        flights.leave_behind(":1.4", 1, walked, cut);
        flights.leave_behind(":1.4", 2, walked, cut);
        flights.stuck_answered(":1.4", 1);
        assert_eq!(flights.stuck(), 1);
        // A serial it does not owe, or another application's, releases nothing.
        flights.stuck_answered(":1.4", 1);
        flights.stuck_answered(":1.9", 2);
        assert_eq!(flights.stuck(), 1);
        assert_eq!(flights.room(":1.4", cut), Room::NotAnswering { owed: 1 });
        flights.stuck_answered(":1.4", 2);
        assert_eq!(flights.stuck(), 0);
        assert_eq!(flights.room(":1.4", cut), Room::Open);
    }

    /// An application with ten calls in flight answers four, then freezes: its walk is cut at its
    /// deadline, six calls still waiting. Its last reply came after those six were sent, but
    /// before they were overdue: nothing came from it since, and the next walk finds it not
    /// answering. A message from it once they are overdue says it answers again.
    #[test]
    fn an_application_that_freezes_part_way_through_a_walk_is_not_answering() {
        let mut flights = Flights::default();
        let walked = Instant::now();
        sent(&mut flights, ":1.4", 10);
        for _ in 0..4 {
            flights.answered(":1.4");
        }
        flights.heard_from(":1.4", walked + Duration::from_millis(50));
        let cut = walked + APP_DEADLINE;
        for serial in 5..=10 {
            flights.leave_behind(":1.4", serial, walked, cut);
        }
        let next_walk = cut + Duration::from_millis(10);
        assert_eq!(
            flights.room(":1.4", next_walk),
            Room::NotAnswering { owed: 6 }
        );
        flights.heard_from(":1.4", next_walk + Duration::from_millis(10));
        assert_eq!(
            flights.room(":1.4", next_walk + Duration::from_millis(20)),
            Room::Open
        );
    }

    /// An application with stuck calls and no message since the first was overdue is not
    /// answering: a message from another connection, or one from it before they were overdue,
    /// changes nothing. A message from a connection with no call waiting is not kept.
    #[test]
    fn an_application_silent_since_its_oldest_stuck_call_is_not_answering() {
        let mut flights = Flights::default();
        let walked = Instant::now();
        sent(&mut flights, ":1.4", 2);
        flights.heard_from(":1.4", walked + Duration::from_millis(5));
        let cut = walked + APP_DEADLINE;
        flights.leave_behind(":1.4", 1, walked, cut);
        flights.leave_behind(":1.4", 2, walked + Duration::from_millis(5), cut);
        let later = cut + Duration::from_secs(1);
        assert_eq!(flights.room(":1.4", later), Room::NotAnswering { owed: 2 });
        flights.heard_from(":1.9", later);
        assert_eq!(flights.room(":1.4", later), Room::NotAnswering { owed: 2 });
        assert_eq!(flights.room(":1.9", later), Room::Open);
    }

    /// Calls left behind before their own deadline, their walk cut at its call's wait's end, are
    /// not overdue yet: a walk then still asks their application, which may answer them in time.
    /// Once they are overdue with nothing heard, it is not answering.
    #[test]
    fn calls_left_before_their_deadline_are_not_overdue_yet() {
        let mut flights = Flights::default();
        let walked = Instant::now();
        sent(&mut flights, ":1.4", 2);
        let waited_out = walked + Duration::from_millis(500);
        flights.leave_behind(":1.4", 1, walked, waited_out);
        flights.leave_behind(":1.4", 2, walked + Duration::from_millis(100), waited_out);
        assert_eq!(flights.room(":1.4", waited_out), Room::Open);
        let deadline = walked + APP_DEADLINE;
        assert_eq!(
            flights.room(":1.4", deadline - Duration::from_millis(1)),
            Room::Open
        );
        assert_eq!(
            flights.room(":1.4", deadline),
            Room::NotAnswering { owed: 2 }
        );
    }

    /// An application that answered since its first stuck call was overdue is walked, its stuck
    /// calls taking their part of its room; one that owes a whole window is not answering,
    /// whatever it sent, so that a walk never waits its deadline for an application it may send
    /// nothing.
    #[test]
    fn an_application_that_answered_is_walked_with_fewer_calls() {
        let mut flights = Flights::default();
        let walked = Instant::now();
        let cut = walked + APP_DEADLINE;
        sent(&mut flights, ":1.4", 2);
        flights.leave_behind(":1.4", 1, walked, cut);
        flights.leave_behind(":1.4", 2, walked, cut);
        flights.heard_from(":1.4", cut + Duration::from_millis(1));
        assert_eq!(
            flights.room(":1.4", cut + Duration::from_millis(2)),
            Room::Open
        );
        sent(&mut flights, ":1.4", IN_FLIGHT_PER_APP - 2);
        assert!(!flights.has_room(":1.4"));

        let mut full = Flights::default();
        sent(&mut full, ":1.4", IN_FLIGHT_PER_APP);
        for serial in 0..IN_FLIGHT_PER_APP {
            full.leave_behind(":1.4", serial as u32, walked, cut);
        }
        full.heard_from(":1.4", cut + Duration::from_millis(1));
        assert_eq!(
            full.room(":1.4", cut + Duration::from_millis(2)),
            Room::NotAnswering {
                owed: IN_FLIGHT_PER_APP
            }
        );
    }

    /// Two walks of one application at once share its room: its calls in flight, both walks'
    /// together, and its stuck calls never pass [`IN_FLIGHT_PER_APP`]. A reply makes room for
    /// one more; calls left behind keep theirs until answered.
    #[test]
    fn two_walks_of_one_application_share_its_room() {
        let mut flights = Flights::default();
        let walked = Instant::now();
        // The first walk sends 20, the second the 12 left.
        sent(&mut flights, ":1.4", 20);
        assert!(flights.has_room(":1.4"));
        sent(&mut flights, ":1.4", IN_FLIGHT_PER_APP - 20);
        assert!(!flights.has_room(":1.4"));
        assert!(flights.has_room(":1.9"));
        flights.answered(":1.4");
        assert!(flights.has_room(":1.4"));
        // The first walk is cut: its 19 calls left are stuck, and still count.
        for serial in 0..19 {
            flights.leave_behind(":1.4", serial, walked, walked + APP_DEADLINE);
        }
        assert_eq!((flights.in_flight(), flights.stuck()), (12, 19));
        flights.sent(":1.4");
        assert!(!flights.has_room(":1.4"));
    }

    /// An application that leaves the bus owes nothing more: its stuck calls are forgotten, and
    /// their late errors release nothing twice. Its calls in flight stay counted until their
    /// walk takes the bus's errors for them.
    #[test]
    fn a_name_lost_clears_its_stuck_calls() {
        let mut flights = Flights::default();
        let walked = Instant::now();
        let cut = walked + APP_DEADLINE;
        sent(&mut flights, ":1.4", 3);
        flights.leave_behind(":1.4", 1, walked, cut);
        flights.leave_behind(":1.4", 2, walked, cut);
        sent(&mut flights, ":1.5", 1);
        flights.leave_behind(":1.5", 3, walked, cut);
        flights.name_lost(":1.4");
        assert_eq!((flights.in_flight(), flights.stuck()), (1, 1));
        assert_eq!(flights.room(":1.4", cut), Room::Open);
        flights.stuck_answered(":1.4", 1);
        assert_eq!(flights.stuck(), 1);
        flights.answered(":1.4");
        assert_eq!(flights.in_flight(), 0);
        assert_eq!(flights.room(":1.5", cut), Room::NotAnswering { owed: 1 });
    }

    /// The bus's walks' calls are bounded twice: [`MAX_IN_FLIGHT`] in flight, and
    /// [`MAX_WALK_CALLS`] in flight and stuck together, what the bus's
    /// `max_replies_per_connection` covers. The second holds when more applications than
    /// [`MAX_APPS`] owe calls, those that left the registry but not the bus among them.
    #[test]
    fn the_walks_calls_on_a_bus_are_bounded() {
        let mut flights = Flights::default();
        for app in 0..MAX_IN_FLIGHT {
            flights.sent(&format!(":2.{app}"));
        }
        assert!(!flights.has_room(":1.0"));
        for app in 0..MAX_IN_FLIGHT {
            flights.answered(&format!(":2.{app}"));
        }
        let walked = Instant::now();
        let cut = walked + APP_DEADLINE;
        let mut serial = 0_u32;
        let mut leave = |flights: &mut Flights, name: &str, count: usize| {
            sent(flights, name, count);
            for _ in 0..count {
                serial += 1;
                flights.leave_behind(name, serial, walked, cut);
            }
        };
        // Every application's window of stuck calls, and ten of one more.
        for app in 0..MAX_APPS {
            let name = format!(":1.{app}");
            leave(&mut flights, &name, IN_FLIGHT_PER_APP);
            assert!(!flights.has_room(&name));
        }
        leave(&mut flights, ":1.999", 10);
        assert_eq!(flights.stuck(), MAX_APPS * IN_FLIGHT_PER_APP + 10);
        assert_eq!(flights.in_flight(), 0);
        // The bus then takes 10 fewer calls in flight than MAX_IN_FLIGHT.
        for app in 0..MAX_IN_FLIGHT - 11 {
            flights.sent(&format!(":2.{app}"));
        }
        assert!(flights.has_room(":3.0"));
        flights.sent(":3.0");
        assert!(!flights.has_room(":3.1"));
        assert_eq!(flights.in_flight(), MAX_IN_FLIGHT - 10);
        assert_eq!(flights.in_flight() + flights.stuck(), MAX_WALK_CALLS);
    }
}
