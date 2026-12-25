//! The user's actions a seat's clients were sent, by serial: what lets a client without the
//! keyboard show that a request of its answers one, a copy from a panel's menu
//! ([ADR-0219](../../../docs/adr/0219-who-sets-a-selection-the-keyboard-or-a-later-action.md)).
//!
//! An action is a key or a button pressed or released. The pointer's and the keyboard's `enter`
//! are none: windows come and go under them without the user doing anything.

use std::collections::VecDeque;

use wayland_server::backend::ClientId;

/// How many actions a seat remembers, the latest: a client answers one at once, or after a
/// dialog's few clicks and words. One that names an older action is refused, as if it had never
/// been sent it.
const MAX_SENT_ACTIONS: usize = 128;

/// An action's place among those sent on its seat, from 1: a serial wraps, a place does not.
/// 0 is before them all.
pub(crate) type ActionNumber = u64;

/// The latest [`MAX_SENT_ACTIONS`] actions sent on a seat.
#[derive(Debug, Default)]
pub(crate) struct SentActions {
    /// The place of the last one.
    latest: ActionNumber,
    /// Each one's serial and the client it was sent to, in the order they were sent.
    sent: VecDeque<(u32, ClientId)>,
}

impl SentActions {
    /// Records that the action of `serial` was sent to `client`.
    pub(crate) fn add(&mut self, serial: u32, client: ClientId) {
        if self.sent.len() >= MAX_SENT_ACTIONS {
            self.sent.pop_front();
        }
        self.sent.push_back((serial, client));
        self.latest += 1;
    }

    /// The place of the last action sent on the seat, 0 before any.
    pub(crate) fn latest(&self) -> ActionNumber {
        self.latest
    }

    /// The place of the action of `serial`, if it was sent to `client` and is remembered.
    pub(crate) fn number_of(&self, serial: u32, client: &ClientId) -> Option<ActionNumber> {
        let since = self
            .sent
            .iter()
            .rev()
            .position(|(sent, to)| *sent == serial && to == client)?;
        Some(self.latest - since as ActionNumber)
    }
}
