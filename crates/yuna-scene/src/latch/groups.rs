//! What the walk does at a group faded or rounded: it names it in the list, tells whether it changed
//! since the last one, and whether its entries are to be drawn apart
//! ([ADR-0217](../../../../docs/adr/0217-a-group-faded-or-rounded-one-picture-an-image-only-where-its-layers-overlap.md)).

use crate::groups::{GroupRecord, JoinedGroup, Weight, bounding_of, corners, push_unweighed};
use crate::region::{Edges, subtract_all};
use crate::transform::map_rect;
use crate::view::COVERED;
use crate::{ENTRIES_COMPARED, JOINED_DEPTH, NodeId};

use super::{Frame, Walk};

/// The groups named around where the walk stands, outermost first.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct OpenGroups {
    weights: [Weight; JOINED_DEPTH],
    depth: usize,
    /// The innermost's revision ([`GroupRecord::revision`]), 0 outside every one.
    pub(super) revision: u32,
}

impl Default for Weight {
    fn default() -> Self {
        Weight::of(Edges::default(), 0.0, 1.0)
    }
}

impl OpenGroups {
    /// Whether one of them weighs on a pixel of `rect`.
    fn weigh_on(&self, rect: &Edges) -> bool {
        self.weights[..self.depth]
            .iter()
            .any(|weight| weight.meets(rect))
    }
}

/// A named group the walk is in.
pub(super) struct Entered {
    /// Its record in the walk's.
    at: usize,
    weight: Weight,
    /// The entries before its own.
    first: usize,
    /// The named groups around it.
    around: OpenGroups,
    /// Whether the last list had it drawn apart; none if it changed since, which damages its
    /// entries whole.
    was_apart: Option<bool>,
}

impl Walk<'_> {
    /// Names the group `id`, of box `place` and corners of `radius` logical units, whose opacity
    /// `frame` holds, if it weighs on anything; what it holds is then walked from the frame
    /// returned, and [`leave`](Walk::leave) follows.
    #[inline(never)]
    pub(super) fn name(
        &mut self,
        id: NodeId,
        radius: f64,
        place: Edges,
        frame: &Frame,
    ) -> Option<(Entered, Frame)> {
        let corner_radius = (radius * self.radius_scale) as f32;
        if self.open.depth >= JOINED_DEPTH || (frame.opacity >= 1.0 && corner_radius <= 0.5) {
            return None;
        }
        let (width, height) = self.image;
        let destination = map_rect(self.transform, place, width, height).cut_to_device_limit();
        let around = self.open;
        let key = (self.through.map_or(id, |through| through.node), id);
        let group = JoinedGroup {
            node: id,
            entries: 0..0,
            opacity: frame.opacity,
            corner_radius,
            destination: destination.to_device_rect(),
            visible: Edges::default().to_pixel_rect(),
            apart: false,
        };
        let unchanged = self.last_group(key).filter(|last| {
            last.outer == around.revision
                && last.group.opacity.to_bits() == group.opacity.to_bits()
                && last.group.corner_radius.to_bits() == group.corner_radius.to_bits()
                && last.group.destination == group.destination
        });
        let was_apart = unchanged.map(|last| last.group.apart);
        let revision = match unchanged {
            Some(last) => last.revision,
            None => {
                // Never 0, which says no group.
                *self.group_revisions = self.group_revisions.checked_add(1).unwrap_or(1);
                *self.group_revisions
            }
        };
        let weight = Weight::of(destination, corner_radius, frame.opacity);
        self.open.weights[around.depth] = weight;
        self.open.depth += 1;
        self.open.revision = revision;
        let entered = Entered {
            at: self.groups.len(),
            weight,
            first: self.next.len(),
            around,
            was_apart,
        };
        self.groups.push(GroupRecord {
            key,
            group,
            outer: around.revision,
            revision,
        });
        let inside = Frame {
            opacity: 1.0,
            ..*frame
        };
        Some((entered, inside))
    }

    /// Has the last entry, whose visible region is `visible`, follow the named groups it is in: a
    /// change of them is a change of it, and it is not opaque where one weighs on it.
    // Apart: inlined, it cost the entries in no such group a few instructions.
    #[cold]
    #[inline(never)]
    pub(super) fn weigh_last(&mut self, visible: &Edges) {
        let Some(record) = self.next.last_mut() else {
            return;
        };
        record.group = self.open.revision;
        if record.entry.opaque && self.open.weigh_on(visible) {
            record.entry.opaque = false;
            record.opaque_revision = COVERED;
        }
    }

    /// Ends a group [named](Walk::name) once what it holds was walked: tells what it shows, whether
    /// it must be drawn apart, and what of its entries still hides what lies behind it.
    #[inline(never)]
    pub(super) fn leave(&mut self, entered: Entered) {
        let Entered {
            at,
            weight,
            first,
            around,
            was_apart,
        } = entered;
        self.open = around;
        let entries = first..self.next.len();
        if entries.is_empty() {
            // Nor does any group below it hold one.
            self.groups.truncate(at);
            return;
        }
        let visible = bounding_of(self.next[entries.clone()].iter().map(|r| r.visible()));
        let first_run = self
            .opaque_runs
            .partition_point(|run| (run.entry as usize) < first);
        let apart = self.nests_corners(at)
            || weight
                .within(&visible)
                .any(|zone| self.shows_layers(first, first_run, &zone));
        self.weigh_down(first_run, weight, &visible);
        let Some(record) = self.groups.get_mut(at) else {
            return;
        };
        record.group.entries = entries;
        record.group.visible = visible.to_pixel_rect();
        record.group.apart = apart;
        // Drawn the other way, a pixel may round to another level.
        if was_apart.is_some_and(|was| was != apart) {
            self.reweighed.extend(weight.within(&visible));
        }
    }

    /// The record of the group of `key` in the view's last list.
    fn last_group(&self, key: (NodeId, NodeId)) -> Option<&GroupRecord> {
        let at = *self.group_of.get(&key)? as usize;
        self.last_groups.get(at)
    }

    /// Whether the named group at `at` is rounded where a group below it is: a pixel is then cut
    /// twice, and the renderer cuts it once.
    fn nests_corners(&self, at: usize) -> bool {
        let squares = |record: &GroupRecord| {
            let place = record.group.destination;
            let place = Edges {
                x0: i64::from(place.x),
                y0: i64::from(place.y),
                x1: place.right(),
                y1: place.bottom(),
            };
            corners(&place, record.group.corner_radius)
        };
        let Some((outer, below)) = self.groups.get(at..).and_then(<[_]>::split_first) else {
            return false;
        };
        let outer = squares(outer);
        if below.is_empty() || outer.iter().all(Edges::is_empty) {
            return false;
        }
        below.iter().map(squares).any(|inner| {
            inner.iter().any(|inner| {
                outer
                    .iter()
                    .any(|outer| !outer.intersection(inner).is_empty())
            })
        })
    }

    /// Whether some pixel of `zone` shows two of the entries from `first`, whose opaque pieces start
    /// at the run `first_run`: one lies there behind another that does not hide it, nor does any
    /// in front. Past [`ENTRIES_COMPARED`] entries there, taken as so.
    fn shows_layers(&mut self, first: usize, first_run: usize, zone: &Edges) -> bool {
        /// An entry that shows there, and what of its own hides what lies behind it.
        #[derive(Clone, Copy, Default)]
        struct Ahead {
            shown: Edges,
            run: Option<usize>,
        }
        let mut there = [Ahead::default(); ENTRIES_COMPARED];
        let mut count = 0;
        let mut run = first_run;
        for (entry, record) in self.next.iter().enumerate().skip(first) {
            let own_run = (self.opaque_runs.get(run))
                .is_some_and(|run| run.entry as usize == entry)
                .then_some(run);
            run += usize::from(own_run.is_some());
            let shown = record.visible().intersection(zone);
            if shown.is_empty() {
                continue;
            }
            // Front to back: what it shares with each in front, less what they all hide.
            for ahead in &there[..count] {
                self.pieces.clear();
                self.pieces.push(shown.intersection(&ahead.shown));
                self.pieces.retain(|piece| !piece.is_empty());
                for run in there[..count].iter().filter_map(|ahead| ahead.run) {
                    if self.pieces.is_empty() {
                        break;
                    }
                    let hiding = (self.opaque_runs.get(run))
                        .and_then(|run| self.opaque.get(run.hiding.clone()));
                    subtract_all(self.pieces, hiding.unwrap_or(&[]), self.spare);
                }
                if !self.pieces.is_empty() {
                    return true;
                }
            }
            let Some(place) = there.get_mut(count) else {
                return true;
            };
            *place = Ahead {
                shown,
                run: own_run,
            };
            count += 1;
        }
        false
    }

    /// Takes away, from what the entries of the runs from `first_run` hide, the pixels of `visible`
    /// their group weighs on: past it, they no longer hide anything there.
    fn weigh_down(&mut self, first_run: usize, weight: Weight, visible: &Edges) {
        for run in self.opaque_runs.iter_mut().skip(first_run) {
            let start = self.opaque.len();
            for at in run.hiding.clone() {
                let Some(&piece) = self.opaque.get(at) else {
                    break;
                };
                push_unweighed(piece, weight, visible, self.opaque, self.spare);
            }
            run.hiding = start..self.opaque.len();
        }
    }
}
