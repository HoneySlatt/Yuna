//! A protocol module's double-buffered state of a surface, its copies numbered as the queue
//! numbers commits
//! ([ADR-0162](../../../docs/adr/0162-yuna-surfaces-stores-the-cores-record-the-modules-keep-their-copies.md)).
//!
//! A module's copy follows the queue's update that holds its commit. A commit merged at the bound
//! joins the newest waiting update and takes its number
//! ([`Surfaces::commit`](crate::Surfaces::commit)), so its copy replaces that update's copy: the
//! update applies with the merged commit's state, and no copy is ever dropped while the queue
//! may still apply its update.

use std::collections::VecDeque;

use crate::UpdateNumber;

/// One module's state of one surface: pending while requests write it, a copy for each waiting
/// update whose commits changed it, and current once an apply reaches that copy.
///
/// The core tells the module of each commit ([`Buffered::commit`]), with the number
/// [`Surfaces::commit`](crate::Surfaces::commit) returned, before it tells the module of the
/// applies the same input caused ([`Buffered::apply_through`]). A commit that changed nothing since
/// the last copy makes none: a fence-blocked game's commit copies only the modules whose state it
/// changed. Pending stays as it was after a commit, as the protocols ask of double-buffered state.
///
/// Its copies are at most one for each waiting update of the surface, so at most
/// [`QUEUE_PER_SURFACE`](crate::QUEUE_PER_SURFACE): a copy's number names a waiting update, a
/// merged commit's copy replaces the copy of the update it joined, and an apply drops the copies
/// of the updates it applied.
#[derive(Debug, Clone, Default)]
pub struct Buffered<T> {
    pending: T,
    /// Whether `pending_mut` was called since the last copy.
    changed: bool,
    /// The copies of waiting updates, oldest first, by increasing number, one per number.
    copies: VecDeque<(UpdateNumber, T)>,
    current: T,
}

impl<T: Clone> Buffered<T> {
    /// The state requests write, for the next commit. Marks it changed.
    pub fn pending_mut(&mut self) -> &mut T {
        self.changed = true;
        &mut self.pending
    }

    /// The state applied last.
    pub fn current(&self) -> &T {
        &self.current
    }

    /// The surface committed, and its commit joined update `number`, the number
    /// [`Surfaces::commit`](crate::Surfaces::commit) returned. When pending changed since the last
    /// copy, the copy of update `number` takes it: made if there is none, replaced if a commit
    /// merged into the same update made one before. Numbers never decrease from one call to the
    /// next.
    pub fn commit(&mut self, number: UpdateNumber) {
        if !self.changed {
            return;
        }
        self.changed = false;
        match self.copies.back_mut() {
            Some((copied_at, state)) if *copied_at == number => state.clone_from(&self.pending),
            _ => self.copies.push_back((number, self.pending.clone())),
        }
    }

    /// The surface applied through update `number`: the newest copy at or below it becomes
    /// current, and every copy at or below it is dropped. With none, current stays: no commit up
    /// to `number` changed this state.
    pub fn apply_through(&mut self, number: UpdateNumber) {
        while let Some((copied_at, _)) = self.copies.front() {
            if *copied_at > number {
                break;
            }
            if let Some((_, state)) = self.copies.pop_front() {
                self.current = state;
            }
        }
    }
}
