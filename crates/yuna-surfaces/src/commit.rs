//! What a commit carries beside the record: its number, its constraints and its transaction.

/// A content update's number in its surface's own order: 1 for the surface's first update, then
/// one more for each new update. [`Surfaces`](crate::Surfaces) gives it; a batch applies a surface
/// through a number, and a protocol module's [`Buffered`](crate::Buffered) copies are numbered by
/// it. A commit merged at the bound joins the newest waiting update and takes its number, without
/// using a new one: every number names one update, which holds the state of every commit given
/// that number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct UpdateNumber(pub u64);

/// A constraint's token: an opaque value the core gives with a commit and keeps the meaning of
/// (a fence, a syncobj's point, a FIFO barrier, a commit-timing target). The core gives each
/// token once, never reused, and tells the crate when it clears or fails
/// ([`Surfaces::cleared`](crate::Surfaces::cleared)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Token(pub u64);

/// A constraint on a content update, by class: what happens to it when the update merges at the
/// bound ([ADR-0166](../../../docs/adr/0166-yuna-surfaces-interface-effects-in-the-callers-buffer-three-classes-of-constraints.md)).
/// The update waits while it holds any token not cleared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Constraint {
    /// Waits on the update's content: its buffer's fence or acquire point. At a merge it follows
    /// the buffer: replaced by the newer's when the newer brings new content, kept otherwise.
    Content(Token),
    /// Waits on what came before: a FIFO barrier. At a merge the older's stays and the newer's is
    /// dropped.
    Order(Token),
    /// Belongs to this update alone: a commit-timing target. At a merge the newer's replaces the
    /// older's.
    Own(Token),
}

impl Constraint {
    /// Its token.
    pub fn token(self) -> Token {
        match self {
            Constraint::Content(token) | Constraint::Order(token) | Constraint::Own(token) => token,
        }
    }
}

/// A transaction across windows, named by [`Surfaces::open_transaction`](crate::Surfaces::open_transaction):
/// from 1, never reused within a [`Surfaces`](crate::Surfaces).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TransactionId(pub u64);

/// What a commit carries beside the pending record.
#[derive(Debug, Clone, Copy, Default)]
pub struct Commit<'a> {
    /// The update's constraints, each with a token the core gives once. A token the crate already
    /// holds is ignored, so that each is held by one update.
    pub constraints: &'a [Constraint],
    /// The transaction this commit answers: the one whose configure it acks (xdg-shell), or whose
    /// sync counter value it follows (X11). Ignored on an effectively synchronised surface.
    pub transaction: Option<TransactionId>,
}
