//! What the crate asks of the core's record of a surface
//! ([ADR-0162](../../../docs/adr/0162-yuna-surfaces-stores-the-cores-record-the-modules-keep-their-copies.md),
//! [ADR-0166](../../../docs/adr/0166-yuna-surfaces-interface-effects-in-the-callers-buffer-three-classes-of-constraints.md)).

/// The core's record of a surface's state: the buffer and what must follow it (damage, frame
/// callbacks, presentation feedback, a syncobj release point, regions, the children's positions
/// and order). [`Surfaces`](crate::Surfaces) keeps one pending, one per waiting content update, and
/// one current, and moves them by these calls alone; it never looks inside.
///
/// [`Default`] is the record of a surface just made: its pending and its current record start as
/// it.
pub trait SurfaceState: Default {
    /// What laying a newer record over an older one displaced, for the core to release as if the
    /// client had replaced it before committing: a buffer through its reference count, never while
    /// shown; a presentation feedback `discarded`; a syncobj release point signalled; frame
    /// callbacks past what a record keeps, answered at once.
    ///
    /// A whole record the crate drops, a destroyed surface's waiting updates, pending and current
    /// records, is converted into it, so that the core releases what it holds the same way.
    type Displaced: From<Self>;

    /// Makes a content update from the pending record at a commit, and leaves `pending` as the
    /// protocols say after one: what a commit consumes cleared (the buffer attached, damage, frame
    /// callbacks), what persists kept.
    fn commit(pending: &mut Self) -> Self;

    /// Lays `newer` over `self`: an older waiting update, at a merge at the bound, or the current
    /// record, when an update applies. What `newer` sets replaces what `self` had, which is
    /// returned; what `newer` leaves unset stays (with no new buffer, `self`'s buffer stays).
    fn lay_over(&mut self, newer: Self) -> Self::Displaced;

    /// Whether this update brings new content, a buffer attached: at a merge, its `Content`
    /// tokens then replace the older's, whose buffer it displaces.
    fn has_new_content(&self) -> bool;
}
