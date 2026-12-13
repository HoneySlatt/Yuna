//! The merge at the bound, as ADR-0167 restates it whole: a surface's commit past
//! `QUEUE_PER_SURFACE` merges into the newest update waiting.
//!
//! Why each part of the rule:
//!
//! - **Its number.** The merged update keeps the older's number, and `Surfaces::commit` returns
//!   it: the commit joins an update that already waits, and uses no number of its own. A module's
//!   copy of that commit's state (`Buffered`) then replaces the copy of the update it joined, which
//!   the update applies with; a new number would leave that older copy unnamed, and a module that
//!   dropped it would show a state the update replaced.
//! - **The children's dependencies.** The merged update depends on the newer's, and keeps the
//!   older's: the text makes a child's sync update depend on the one parent update that took it,
//!   and gives it no other way to apply with its parent. Dropping the older's edges would leave
//!   those child updates reached by nothing until the child's next detach. Where both took an
//!   update of the same child, the newer's is kept alone: it is later in the child's queue, so it
//!   reaches the older's through the queue's order, and the edges stay one per child.
//! - **Sync or desync.** The merged update keeps the older's kind, its place in the graph. An
//!   older sync update that waits in a parent's graph stays there, so that its content never shows
//!   before its parent's; an unmerged desync newer would have waited behind it anyway. A newer
//!   sync update merged into an older desync one applies with it, without waiting for its
//!   parent's next commit: it loses its synchronisation, as a merge loses frames. Making it sync
//!   instead could hold the queue for good: after a surface is re-parented under its former
//!   child, the older desync update may be all that reaches the child's sync update, which the
//!   parent's next commit waits behind.
//! - **Its transaction.** It takes the newer's tag, unless it stays sync: a sync update waits for
//!   its parent's commit, and a hold on it would keep the parent's graph waiting too, until the
//!   deadline. When no update of the surface holds a tag of the transaction in flight any more,
//!   the surface leaves that transaction, superseded: its acknowledged state is now part of an
//!   update the transaction does not hold, and waiting for a tagged commit already made would
//!   cost the whole column the timeout.

use std::mem;

use yuna_types::SurfaceId;

use super::graph::Up;
use super::transaction::Membership;
use super::{Surfaces, Update, UpdateRef};
use crate::{Constraint, Effects, SurfaceState};

/// Whether a constraint stays with the merged update (ADR-0167): `Content` follows the content,
/// the newer's when it brings new content and the older's otherwise; `Order` stays the older's;
/// `Own` becomes the newer's.
fn stays_at_merge(constraint: Constraint, from_newer: bool, new_content: bool) -> bool {
    match constraint {
        Constraint::Content(_) => {
            if from_newer {
                new_content
            } else {
                !new_content
            }
        }
        Constraint::Order(_) => !from_newer,
        Constraint::Own(_) => from_newer,
    }
}

impl<R: SurfaceState> Surfaces<R> {
    /// Merges `newer` into the newest update waiting in the surface's queue, whose number it
    /// already has: its tokens and its children's dependencies already name the merged update.
    pub(super) fn merge(
        &mut self,
        surface: SurfaceId,
        newer: Update<R>,
        effects: &mut Effects<R::Displaced>,
    ) {
        let Some(mut older) = self
            .surfaces
            .get_mut(&surface)
            .and_then(|s| s.queue.pop_back())
        else {
            return;
        };
        let in_flight = self.in_flight();
        let merged_at = UpdateRef {
            surface,
            number: older.number,
        };
        let Update {
            record,
            lists: mut newer_lists,
            held_by,
            ..
        } = newer;
        let new_content = record.has_new_content();
        effects.displaced.push(older.record.lay_over(record));
        let older_held_by = mem::replace(&mut older.held_by, held_by);
        if older.sync {
            older.held_by = None;
        }

        // Constraints: each class as ADR-0167 says.
        let tokens = &mut self.tokens;
        let dropped = &mut effects.tokens_dropped;
        older.lists.constraints.retain(|&constraint| {
            let stays = stays_at_merge(constraint, false, new_content);
            if !stays {
                tokens.remove(&constraint.token());
                dropped.push(constraint.token());
            }
            stays
        });
        for constraint in newer_lists.constraints.drain(..) {
            if stays_at_merge(constraint, true, new_content) {
                older.lists.constraints.push(constraint);
            } else {
                tokens.remove(&constraint.token());
                dropped.push(constraint.token());
            }
        }

        // Children's dependencies: the newer's, and the older's of children the newer took none of.
        let epoch = self.next_epoch();
        for edge in &newer_lists.children {
            if let Some(child) = self.surfaces.get_mut(&edge.surface) {
                child.mark.epoch = epoch;
            }
        }
        let mut older_children = mem::take(&mut older.lists.children);
        older_children.retain(|edge| {
            let superseded = self
                .surfaces
                .get(&edge.surface)
                .is_some_and(|child| child.mark.epoch == epoch);
            // An edge whose target applied or was dropped is a dependency satisfied.
            let Some(child_update) = self.update_mut(*edge) else {
                return false;
            };
            if superseded && child_update.dependent == Some(merged_at) {
                child_update.dependent = None;
            }
            !superseded
        });
        older_children.append(&mut newer_lists.children);
        older.lists.children = older_children;
        Self::recycle(&mut self.spare_lists, newer_lists);

        let Some(s) = self.surfaces.get_mut(&surface) else {
            return;
        };
        s.queue.push_back(older);
        if let Some(id) = in_flight
            && (older_held_by == Some(id) || held_by == Some(id))
            && s.membership.is_waited_for()
            && !s.queue.iter().any(|u| u.held_by == Some(id))
        {
            let membership = mem::replace(&mut s.membership, Membership::Superseded);
            self.stop_waiting_for(membership);
        }
        // A token dropped may free the merged update's graph, or a parent's graph that reaches it.
        let epoch = self.next_epoch();
        self.walk_up(merged_at, epoch, Up::Collect);
    }
}
