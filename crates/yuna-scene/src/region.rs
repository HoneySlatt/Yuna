//! Rectangles of a view's pixels as the latch works on them, and the two bounded sets it builds:
//! a damage, whose pair adding least area merges past its bound, and the region hidden by opaque
//! nodes, which keeps its largest rectangles. A coalescer before the damage joins, without loss,
//! the rectangles whose union is a rectangle, so that the damage merges fewer.

use yuna_types::{DeviceRect, PixelRect};

/// A rectangle of pixels by its four edges, the far ones one past the last pixel, in 64 bits so
/// that no sum of a node's place overflows. Empty when an edge does not pass its opposite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Edges {
    pub(crate) x0: i64,
    pub(crate) y0: i64,
    pub(crate) x1: i64,
    pub(crate) y1: i64,
}

impl Edges {
    /// The rectangle from (0, 0) of `width` by `height`.
    pub(crate) fn of_size(width: u32, height: u32) -> Edges {
        Edges {
            x0: 0,
            y0: 0,
            x1: i64::from(width),
            y1: i64::from(height),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }

    pub(crate) fn intersection(&self, other: &Edges) -> Edges {
        Edges {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        }
    }

    /// The smallest rectangle holding both.
    pub(crate) fn bounding(&self, other: &Edges) -> Edges {
        if self.is_empty() {
            return *other;
        }
        if other.is_empty() {
            return *self;
        }
        Edges {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    /// Whether `other` lies inside it; an empty rectangle lies inside any.
    pub(crate) fn contains(&self, other: &Edges) -> bool {
        other.is_empty()
            || (self.x0 <= other.x0
                && self.y0 <= other.y0
                && self.x1 >= other.x1
                && self.y1 >= other.y1)
    }

    /// Its area, 0 when empty. In 128 bits: the edges are 64 bits wide.
    pub(crate) fn area(&self) -> u128 {
        if self.is_empty() {
            return 0;
        }
        let width = (i128::from(self.x1) - i128::from(self.x0)).unsigned_abs();
        let height = (i128::from(self.y1) - i128::from(self.y0)).unsigned_abs();
        width.saturating_mul(height)
    }

    /// The parts of it outside `cut`: up to four, pushed to `out`.
    pub(crate) fn subtract_into(&self, cut: &Edges, out: &mut Vec<Edges>) {
        let inside = self.intersection(cut);
        if inside.is_empty() {
            out.push(*self);
            return;
        }
        // Above and below the cut, the full width; beside it, the cut's height.
        let pieces = [
            Edges {
                y1: inside.y0,
                ..*self
            },
            Edges {
                y0: inside.y1,
                ..*self
            },
            Edges {
                x1: inside.x0,
                y0: inside.y0,
                y1: inside.y1,
                ..*self
            },
            Edges {
                x0: inside.x1,
                y0: inside.y0,
                y1: inside.y1,
                ..*self
            },
        ];
        out.extend(pieces.into_iter().filter(|piece| !piece.is_empty()));
    }

    /// As a rectangle of the view's pixels. The caller passes a rectangle inside the view, whose
    /// edges are from 0 to the view's size; anything else is cut to what 32 bits hold.
    pub(crate) fn to_pixel_rect(self) -> PixelRect {
        if self.is_empty() {
            return PixelRect {
                x: 0,
                y: 0,
                width: 0,
                height: 0,
            };
        }
        let clamp = |value: i64| u32::try_from(value.max(0)).unwrap_or(u32::MAX);
        let (x0, y0, x1, y1) = (
            clamp(self.x0),
            clamp(self.y0),
            clamp(self.x1),
            clamp(self.y1),
        );
        PixelRect {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        }
    }

    /// Whether every side lies within [`DEVICE_LIMIT`] of the view's corner, and none past its
    /// opposite.
    #[inline(always)]
    pub(crate) fn is_within_device_limit(self) -> bool {
        let inside =
            |low: i64, high: i64| -DEVICE_LIMIT <= low && low <= high && high <= DEVICE_LIMIT;
        inside(self.x0, self.x1) && inside(self.y0, self.y1)
    }

    /// Cut to [`DEVICE_LIMIT`] on every side: a node's place as a render list gives it, where the
    /// renderer draws it. Its sides are then at most 2^31, so that subtracting its edges never
    /// overflows.
    pub(crate) fn cut_to_device_limit(self) -> Edges {
        // Most places lie inside the limit, in order: the cut leaves them as they are.
        if self.is_within_device_limit() {
            return self;
        }
        let clamp = |value: i64| value.clamp(-DEVICE_LIMIT, DEVICE_LIMIT);
        let (x0, y0) = (clamp(self.x0), clamp(self.y0));
        Edges {
            x0,
            y0,
            x1: clamp(self.x1).max(x0),
            y1: clamp(self.y1).max(y0),
        }
    }

    /// As a node's place in device pixels, cut to [`DEVICE_LIMIT`] so that it fits 32 bits.
    pub(crate) fn to_device_rect(self) -> DeviceRect {
        let Edges { x0, y0, x1, y1 } = self.cut_to_device_limit();
        // Within ±2^30 each, the corner fits an i32 and each side, at most 2^31 and not negative,
        // a u32: the casts are exact.
        DeviceRect {
            x: x0 as i32,
            y: y0 as i32,
            width: (x1 - x0) as u32,
            height: (y1 - y0) as u32,
        }
    }
}

/// How far from the view's top-left pixel a node's place in a render list reaches at most, in
/// device pixels: 2^30, so that its corner fits an `i32` and its sides a `u32`. Only a node larger
/// than a billion pixels is cut there, and the source of its content with it.
pub(crate) const DEVICE_LIMIT: i64 = 1 << 30;

/// The pieces a subtraction keeps at most. Past it the subtraction stops, keeping what it has:
/// more damage than needed, never less.
const PIECES: usize = 128;

/// Takes every rectangle of `cuts` away from the rectangles of `pieces`, using `scratch`, which it
/// leaves empty. Stops early, keeping more than needed, if the pieces would pass [`PIECES`]. A cut
/// that misses the pieces' box is skipped: it would leave them as they are.
pub(crate) fn subtract_all(pieces: &mut Vec<Edges>, cuts: &[Edges], scratch: &mut Vec<Edges>) {
    scratch.clear();
    let reach = bounding_all(pieces);
    for cut in cuts {
        if pieces.is_empty() {
            return;
        }
        if cut.intersection(&reach).is_empty() {
            continue;
        }
        scratch.clear();
        for piece in pieces.iter() {
            piece.subtract_into(cut, scratch);
        }
        if scratch.len() > PIECES {
            scratch.clear();
            return;
        }
        std::mem::swap(pieces, scratch);
    }
    scratch.clear();
}

/// The smallest rectangle holding every one of `rects`; empty if they are.
pub(crate) fn bounding_all(rects: &[Edges]) -> Edges {
    rects
        .iter()
        .fold(Edges::default(), |held, rect| held.bounding(rect))
}

/// Whether the union of `a` and `b`, neither empty, is a rectangle without their being nested:
/// the same rows, their columns overlapping or touching, or the same columns, their rows
/// overlapping or touching.
fn unite_exactly(a: &Edges, b: &Edges) -> bool {
    (a.y0 == b.y0 && a.y1 == b.y1 && a.x0 <= b.x1 && b.x0 <= a.x1)
        || (a.x0 == b.x0 && a.x1 == b.x1 && a.y0 <= b.y1 && b.y0 <= a.y1)
}

/// The rectangles a [`Coalescer`] holds back at most.
const COALESCED: usize = 8;

/// A few rectangles held back on their way to a [`DamageSet`], each merged with the next ones
/// whose union with it is a rectangle: what a moving row of windows damages arrives at the set as
/// one strip, rather than as a rectangle a window that the set would then merge by area. The
/// pixels held are exactly those given; what the set merges past its bound is fewer rectangles,
/// and larger ones. Past [`COALESCED`], the oldest goes to the set.
#[derive(Debug)]
pub(crate) struct Coalescer {
    rects: [Edges; COALESCED],
    len: usize,
}

impl Coalescer {
    pub(crate) fn new() -> Coalescer {
        Coalescer {
            rects: [Edges::default(); COALESCED],
            len: 0,
        }
    }

    /// Takes `rect`, merged with every rectangle held that it holds, that holds it, or whose union
    /// with it is a rectangle; the oldest held goes to `damage` if no room is left.
    pub(crate) fn push(&mut self, rect: Edges, damage: &mut DamageSet) {
        if rect.is_empty() {
            return;
        }
        let mut rect = rect;
        // Newest first: the strip a row is growing is most often the last held. Once grown, the
        // rectangle is checked again against all, until none joins it.
        while let Some(index) = (0..self.len).rev().find(|&index| {
            let held = &self.rects[index];
            rect.contains(held) || held.contains(&rect) || unite_exactly(held, &rect)
        }) {
            rect = rect.bounding(&self.rects[index]);
            self.remove(index);
        }
        if self.len == COALESCED {
            damage.add(self.rects[0]);
            self.remove(0);
        }
        self.rects[self.len] = rect;
        self.len += 1;
    }

    /// Gives every rectangle held to `damage`, oldest first.
    pub(crate) fn flush(&mut self, damage: &mut DamageSet) {
        for rect in &self.rects[..self.len] {
            damage.add(*rect);
        }
        self.len = 0;
    }

    fn remove(&mut self, index: usize) {
        self.rects.copy_within(index + 1..self.len, index);
        self.len -= 1;
    }
}

/// A damage of a view, bounded at `capacity` rectangles: past it, the pair whose union adds least
/// area is merged. It knows when it covers the whole view, and then holds the view alone; it also
/// takes the whole view once its rectangles' areas add up to the view's, since drawing them would
/// draw as many pixels.
///
/// Each rectangle keeps its best partner, the one whose union with it adds least area, so that a
/// merge finds the best pair in one pass, and an addition costs one pass over the rectangles
/// rather than a comparison of every pair.
#[derive(Debug, Clone)]
pub(crate) struct DamageSet {
    rects: Vec<Edges>,
    /// For each rectangle, its best partner's index and the area their union adds.
    best: Vec<(usize, u128)>,
    capacity: usize,
    view: Edges,
    whole: bool,
}

/// The area the union of `a` and `b` as one box adds to what they cover.
fn added_area(a: &Edges, b: &Edges) -> u128 {
    let covered = a.area() + b.area() - a.intersection(b).area();
    a.bounding(b).area().saturating_sub(covered)
}

impl DamageSet {
    /// An empty damage of a view of `view`'s size, holding at most `capacity` rectangles (at least
    /// one). It allocates once, here.
    pub(crate) fn new(view: Edges, capacity: usize) -> DamageSet {
        let capacity = capacity.max(1);
        DamageSet {
            rects: Vec::with_capacity(capacity + 1),
            best: Vec::with_capacity(capacity + 1),
            capacity,
            view,
            whole: false,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.rects.clear();
        self.best.clear();
        self.whole = false;
    }

    /// Forgets everything and takes the size of the view it damages.
    pub(crate) fn reset(&mut self, view: Edges) {
        self.clear();
        self.view = view;
    }

    pub(crate) fn rects(&self) -> &[Edges] {
        &self.rects
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }

    /// Whether it covers the whole view.
    pub(crate) fn is_whole(&self) -> bool {
        self.whole
    }

    /// Damages the whole view.
    pub(crate) fn set_whole(&mut self) {
        self.rects.clear();
        self.best.clear();
        if !self.view.is_empty() {
            self.rects.push(self.view);
            self.best.push((usize::MAX, u128::MAX));
        }
        self.whole = true;
    }

    /// Becomes a copy of `other`, without allocating: both hold at most their capacity.
    pub(crate) fn copy_from(&mut self, other: &DamageSet) {
        self.rects.clear();
        self.best.clear();
        let room = self.capacity + 1;
        self.rects.extend(other.rects.iter().take(room).copied());
        self.best.extend(other.best.iter().take(room).copied());
        self.view = other.view;
        self.whole = other.whole;
    }

    /// Adds `rect`, cut to the view.
    pub(crate) fn add(&mut self, rect: Edges) {
        let rect = rect.intersection(&self.view);
        if rect.is_empty() || self.whole {
            return;
        }
        if rect.contains(&self.view) {
            self.set_whole();
            return;
        }
        if self.rects.iter().any(|held| held.contains(&rect)) {
            return;
        }
        let new = self.rects.len();
        let mut best_new = (usize::MAX, u128::MAX);
        for (index, held) in self.rects.iter().enumerate() {
            let added = added_area(held, &rect);
            if let Some(best) = self.best.get_mut(index)
                && added < best.1
            {
                *best = (new, added);
            }
            if added < best_new.1 {
                best_new = (index, added);
            }
        }
        self.rects.push(rect);
        self.best.push(best_new);
        if self.rects.len() > self.capacity {
            self.merge_least();
        }
        let held: u128 = self.rects.iter().map(Edges::area).sum();
        if !self.whole && held >= self.view.area() {
            self.set_whole();
        }
    }

    /// Adds every rectangle of `other`.
    pub(crate) fn add_all(&mut self, other: &DamageSet) {
        if other.whole {
            self.set_whole();
            return;
        }
        for rect in &other.rects {
            self.add(*rect);
        }
    }

    /// Merges the pair whose union adds least area. Ties go to the first rectangle's pair.
    fn merge_least(&mut self) {
        let Some((first, &(partner, _))) = self
            .best
            .iter()
            .enumerate()
            .min_by_key(|(_, (_, added))| *added)
        else {
            return;
        };
        let (keep, gone) = (first.min(partner), first.max(partner));
        let (Some(a), Some(b)) = (self.rects.get(keep), self.rects.get(gone)) else {
            return;
        };
        let merged = a.bounding(b);
        if merged.contains(&self.view) {
            self.set_whole();
            return;
        }
        let last = self.rects.len() - 1;
        self.rects[keep] = merged;
        self.rects.swap_remove(gone);
        self.best.swap_remove(gone);
        // A best partner that changed or went is found again; one that moved is renamed.
        for index in 0..self.rects.len() {
            let partner = self.best[index].0;
            if index == keep || partner == keep || partner == gone {
                self.best[index] = self.best_partner(index);
            } else if partner == last {
                self.best[index].0 = gone;
            }
        }
        // The merged rectangle may now be another's best partner.
        for index in 0..self.rects.len() {
            if index != keep {
                let added = added_area(&self.rects[index], &merged);
                if added < self.best[index].1 {
                    self.best[index] = (keep, added);
                }
            }
        }
    }

    /// The best partner of the rectangle at `index`, by one pass over the others.
    fn best_partner(&self, index: usize) -> (usize, u128) {
        let Some(rect) = self.rects.get(index) else {
            return (usize::MAX, u128::MAX);
        };
        let mut best = (usize::MAX, u128::MAX);
        for (other, held) in self.rects.iter().enumerate() {
            if other != index {
                let added = added_area(rect, held);
                if added < best.1 {
                    best = (other, added);
                }
            }
        }
        best
    }
}

/// The region opaque nodes hide, built front to back at a latch, bounded at
/// [`HIDDEN_RECTS`](crate::HIDDEN_RECTS): past it, the largest rectangles are kept, so that less is
/// hidden, never more.
#[derive(Debug)]
pub(crate) struct Hidden {
    rects: Vec<Edges>,
    /// A box holding every rectangle held: what lies outside it hides behind none.
    reach: Edges,
    /// Once full, the first of the smallest rectangles held, by its index and area: what a larger
    /// one takes the place of.
    smallest: (usize, u128),
}

impl Hidden {
    pub(crate) fn new() -> Hidden {
        Hidden {
            rects: Vec::with_capacity(crate::HIDDEN_RECTS),
            reach: Edges::default(),
            smallest: (0, 0),
        }
    }

    pub(crate) fn clear(&mut self) {
        self.rects.clear();
        self.reach = Edges::default();
    }

    pub(crate) fn rects(&self) -> &[Edges] {
        &self.rects
    }

    /// Whether some of `rect` may be hidden.
    pub(crate) fn may_hide(&self, rect: &Edges) -> bool {
        !self.reach.intersection(rect).is_empty()
    }

    /// Adds `rect`, or, when full, puts it in place of the smallest rectangle if it is larger.
    pub(crate) fn add(&mut self, rect: Edges) {
        if rect.is_empty() {
            return;
        }
        let full = self.rects.len() >= crate::HIDDEN_RECTS;
        // Full, a rectangle no larger than the smallest held changes nothing.
        if full && rect.area() <= self.smallest.1 {
            return;
        }
        if self.rects.iter().any(|held| held.contains(&rect)) {
            return;
        }
        self.reach = self.reach.bounding(&rect);
        if full {
            if let Some(held) = self.rects.get_mut(self.smallest.0) {
                *held = rect;
            }
        } else {
            self.rects.push(rect);
        }
        if self.rects.len() >= crate::HIDDEN_RECTS {
            self.smallest = self
                .rects
                .iter()
                .enumerate()
                .min_by_key(|(_, held)| held.area())
                .map_or((0, 0), |(index, held)| (index, held.area()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edges(x0: i64, y0: i64, x1: i64, y1: i64) -> Edges {
        Edges { x0, y0, x1, y1 }
    }

    #[test]
    fn a_subtraction_keeps_exactly_the_pixels_outside_the_cut() {
        let rect = edges(0, 0, 10, 10);
        let cut = edges(3, 4, 6, 20);
        let mut pieces = Vec::new();
        rect.subtract_into(&cut, &mut pieces);
        for x in -2..12 {
            for y in -2..12 {
                let pixel = edges(x, y, x + 1, y + 1);
                let in_pieces = pieces.iter().filter(|piece| piece.contains(&pixel)).count();
                let expected = rect.contains(&pixel) && !cut.contains(&pixel);
                assert_eq!(in_pieces, usize::from(expected), "pixel ({x}, {y})");
            }
        }
    }

    #[test]
    fn past_its_bound_a_damage_merges_the_pair_that_adds_least_area() {
        let view = edges(0, 0, 1000, 1000);
        let mut damage = DamageSet::new(view, 2);
        damage.add(edges(0, 0, 10, 10));
        damage.add(edges(500, 500, 510, 510));
        // Next to the first: merging these two adds nothing.
        damage.add(edges(10, 0, 20, 10));
        assert_eq!(damage.rects().len(), 2);
        assert!(damage.rects().contains(&edges(0, 0, 20, 10)));
        assert!(damage.rects().contains(&edges(500, 500, 510, 510)));
    }

    #[test]
    fn the_kept_partners_merge_the_same_pair_as_comparing_every_pair() {
        // A plain damage set that compares every pair at each merge, against the real one, over
        // rectangles from a small generator.
        let view = edges(0, 0, 4000, 4000);
        let mut seed = 12345u64;
        let mut next = move |bound: i64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % bound as u64) as i64
        };
        let mut real = DamageSet::new(view, 8);
        let mut plain: Vec<Edges> = Vec::new();
        for _ in 0..400 {
            let (x, y) = (next(3900), next(3900));
            let rect = edges(x, y, x + 1 + next(60), y + 1 + next(60));
            real.add(rect);
            if plain.iter().any(|held| held.contains(&rect)) {
                continue;
            }
            plain.push(rect);
            if plain.len() > 8 {
                let mut best = (0, 1, u128::MAX);
                for i in 0..plain.len() {
                    for j in i + 1..plain.len() {
                        let added = added_area(&plain[i], &plain[j]);
                        if added < best.2 {
                            best = (i, j, added);
                        }
                    }
                }
                let merged = plain[best.0].bounding(&plain[best.1]);
                let mut kept = plain.clone();
                kept.retain(|held| *held != plain[best.0] && *held != plain[best.1]);
                kept.push(merged);
                plain = kept;
            }
            let mut sorted_real = real.rects().to_vec();
            let mut sorted_plain = plain.clone();
            let key = |rect: &Edges| (rect.x0, rect.y0, rect.x1, rect.y1);
            sorted_real.sort_by_key(key);
            sorted_plain.sort_by_key(key);
            let real_area: u128 = sorted_real.iter().map(Edges::area).sum();
            let plain_area: u128 = sorted_plain.iter().map(Edges::area).sum();
            assert_eq!(real_area, plain_area, "the same area held");
            assert_eq!(sorted_real.len(), sorted_plain.len());
        }
    }

    #[test]
    fn the_coalescer_keeps_exactly_the_pixels_it_is_given() {
        // A view far larger than the rectangles, whose areas never add up to its own: the set
        // never takes it whole.
        let view = edges(0, 0, 200, 200);
        let covered = |rects: &[Edges]| -> Vec<bool> {
            (0..60 * 60)
                .map(|at| {
                    let pixel = edges(at % 60, at / 60, at % 60 + 1, at / 60 + 1);
                    rects.iter().any(|rect| rect.contains(&pixel))
                })
                .collect()
        };
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move |bound: i64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % bound as u64) as i64
        };
        for _ in 0..200 {
            // Rectangles on a coarse grid, so that many share rows or columns and join.
            let given: Vec<Edges> = (0..1 + next(20))
                .map(|_| {
                    let (x, y) = (next(6) * 10, next(6) * 10);
                    edges(x, y, x + 10 * (1 + next(2)), y + 10 * (1 + next(2)))
                })
                .collect();
            // A capacity the rectangles never pass: the set merges nothing by area.
            let mut damage = DamageSet::new(view, 64);
            let mut coalescer = Coalescer::new();
            for rect in &given {
                coalescer.push(*rect, &mut damage);
            }
            coalescer.flush(&mut damage);
            assert_eq!(covered(damage.rects()), covered(&given), "{given:?}");
        }
        // A row of rectangles side by side, as a moving row of windows damages, is one strip.
        let mut damage = DamageSet::new(view, 64);
        let mut coalescer = Coalescer::new();
        for column in (0..5).rev() {
            let x = column * 10;
            coalescer.push(edges(x, 5, x + 10, 9), &mut damage);
        }
        coalescer.flush(&mut damage);
        assert_eq!(damage.rects(), &[edges(0, 5, 50, 9)]);
    }

    #[test]
    fn a_damage_that_covers_the_view_holds_the_view_alone() {
        let view = edges(0, 0, 100, 100);
        let mut damage = DamageSet::new(view, 4);
        damage.add(edges(10, 10, 60, 60));
        assert!(!damage.is_whole());
        damage.add(edges(-10, -10, 50, 200));
        damage.add(edges(50, -10, 200, 200));
        assert!(
            damage.is_whole(),
            "rectangles whose areas add up to the view's draw it whole"
        );
        assert_eq!(damage.rects(), &[view]);
        let mut one = DamageSet::new(view, 1);
        one.add(edges(0, 0, 50, 100));
        one.add(edges(50, 0, 100, 100));
        assert!(one.is_whole());
        assert_eq!(one.rects(), &[view]);
    }

    #[test]
    fn the_hidden_region_keeps_its_largest_rectangles() {
        let mut hidden = Hidden::new();
        for index in 0..crate::HIDDEN_RECTS as i64 {
            hidden.add(edges(index * 10, 0, index * 10 + 2, 2));
        }
        hidden.add(edges(0, 100, 50, 150));
        hidden.add(edges(0, 200, 1, 201));
        assert_eq!(hidden.rects().len(), crate::HIDDEN_RECTS);
        assert!(hidden.rects().contains(&edges(0, 100, 50, 150)));
        assert!(!hidden.rects().contains(&edges(0, 200, 1, 201)));
    }

    #[test]
    fn a_place_far_off_the_view_is_cut_to_32_bits() {
        let far = edges(-(1 << 40), 5, 1 << 40, 7).to_device_rect();
        assert_eq!(far.x, -(1 << 30));
        assert_eq!(far.width, 1 << 31);
        assert_eq!((far.y, far.height), (5, 2));
    }
}
