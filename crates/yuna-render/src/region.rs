//! Regions of a view's pixels: rectangles that never overlap, so that a pixel is blended once.

use yuna_types::PixelRect;

/// The most rectangles a region is cut into. Past it a rectangle is no longer taken away: more is
/// drawn, never less, since what lies in front is drawn after.
pub(crate) const REGION_RECTS: usize = 128;

/// A region of the view's pixels, as rectangles that do not overlap.
#[derive(Debug, Default)]
pub(crate) struct Region {
    rects: Vec<PixelRect>,
    spare: Vec<PixelRect>,
}

/// The part `a` and `b` share, if any.
pub(crate) fn intersection(a: PixelRect, b: PixelRect) -> Option<PixelRect> {
    let end = |start: u32, length: u32| u64::from(start) + u64::from(length);
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let right = end(a.x, a.width).min(end(b.x, b.width));
    let bottom = end(a.y, a.height).min(end(b.y, b.height));
    let width = right.checked_sub(u64::from(x)).filter(|&width| width > 0)?;
    let height = bottom
        .checked_sub(u64::from(y))
        .filter(|&height| height > 0)?;
    // Each is at most a side of `a`, so it fits.
    Some(PixelRect {
        x,
        y,
        width: u32::try_from(width).ok()?,
        height: u32::try_from(height).ok()?,
    })
}

/// The box of `a` and `b`, neither empty, both within a view.
pub(crate) fn bounding(a: PixelRect, b: PixelRect) -> PixelRect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    let right = (a.x + a.width).max(b.x + b.width);
    let bottom = (a.y + a.height).max(b.y + b.height);
    PixelRect {
        x,
        y,
        width: right - x,
        height: bottom - y,
    }
}

/// Pushes to `out` what of `rect` lies outside `hole`: four rectangles at most, none overlapping.
fn push_outside(rect: PixelRect, hole: PixelRect, out: &mut Vec<PixelRect>) {
    let Some(shared) = intersection(rect, hole) else {
        out.push(rect);
        return;
    };
    let above = shared.y - rect.y;
    let below = rect.height - above - shared.height;
    let left = shared.x - rect.x;
    let right = rect.width - left - shared.width;
    let pieces = [
        PixelRect {
            height: above,
            ..rect
        },
        PixelRect {
            y: shared.y.saturating_add(shared.height),
            height: below,
            ..rect
        },
        PixelRect {
            x: rect.x,
            width: left,
            ..shared
        },
        PixelRect {
            x: shared.x.saturating_add(shared.width),
            width: right,
            ..shared
        },
    ];
    out.extend(
        pieces
            .into_iter()
            .filter(|piece| piece.width > 0 && piece.height > 0),
    );
}

impl Region {
    /// The region's rectangles.
    pub(crate) fn rects(&self) -> &[PixelRect] {
        &self.rects
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }

    pub(crate) fn clear(&mut self) {
        self.rects.clear();
    }

    /// Adds `rect`, but for what the region holds of it already.
    pub(crate) fn add(&mut self, rect: PixelRect) {
        if rect.width == 0 || rect.height == 0 {
            return;
        }
        self.spare.clear();
        self.spare.push(rect);
        let held = self.rects.len();
        let mut from = 0;
        // Each held rectangle cuts the pieces left by those before it, written after them.
        for index in 0..held {
            let hole = self.rects[index];
            let end = self.spare.len();
            for at in from..end {
                push_outside(self.spare[at], hole, &mut self.spare);
            }
            from = end;
        }
        self.rects.extend_from_slice(&self.spare[from..]);
    }

    /// Takes `rect` away, unless that would cut the region into more than [`REGION_RECTS`].
    pub(crate) fn subtract(&mut self, rect: PixelRect) {
        self.cut(rect);
        if self.spare.len() <= REGION_RECTS.max(self.rects.len()) {
            std::mem::swap(&mut self.rects, &mut self.spare);
        }
    }

    /// Takes `rect` away, into however many rectangles that cuts the region.
    pub(crate) fn subtract_exactly(&mut self, rect: PixelRect) {
        self.cut(rect);
        std::mem::swap(&mut self.rects, &mut self.spare);
    }

    /// Leaves in `spare` what of the region lies outside `rect`.
    fn cut(&mut self, rect: PixelRect) {
        self.spare.clear();
        for &held in &self.rects {
            push_outside(held, rect, &mut self.spare);
        }
    }

    /// Makes it what of `other` lies in `rect`.
    pub(crate) fn set_inside(&mut self, other: &Region, rect: PixelRect) {
        self.rects.clear();
        let parts = other.rects.iter();
        self.rects
            .extend(parts.filter_map(|&held| intersection(held, rect)));
    }

    /// Adds the rectangles of `other`, which shares no pixel with it.
    pub(crate) fn append(&mut self, other: &Region) {
        self.rects.extend_from_slice(&other.rects);
    }

    /// The pixels it holds.
    pub(crate) fn area(&self) -> u64 {
        let areas = self.rects.iter();
        areas
            .map(|rect| u64::from(rect.width) * u64::from(rect.height))
            .sum()
    }

    /// The box of its rectangles, if it holds any.
    pub(crate) fn bounds(&self) -> Option<PixelRect> {
        self.rects.iter().copied().reduce(bounding)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn rect() -> impl Strategy<Value = PixelRect> {
        (0u32..24, 0u32..24, 0u32..12, 0u32..12).prop_map(|(x, y, width, height)| PixelRect {
            x,
            y,
            width,
            height,
        })
    }

    fn holds(rect: &PixelRect, x: u32, y: u32) -> bool {
        (rect.x..rect.x + rect.width).contains(&x) && (rect.y..rect.y + rect.height).contains(&y)
    }

    proptest! {
        #[test]
        fn a_region_holds_each_pixel_added_and_not_taken_away_once(
            steps in proptest::collection::vec((any::<bool>(), rect()), 1..12),
        ) {
            let mut region = Region::default();
            for (add, rect) in &steps {
                if *add {
                    region.add(*rect);
                } else {
                    region.subtract(*rect);
                }
            }
            for y in 0..36 {
                for x in 0..36 {
                    let expected = steps
                        .iter()
                        .rev()
                        .find(|(_, rect)| holds(rect, x, y))
                        .is_some_and(|(add, _)| *add);
                    let times = region.rects().iter().filter(|rect| holds(rect, x, y)).count();
                    prop_assert_eq!(times, usize::from(expected), "at ({}, {})", x, y);
                }
            }
        }
    }

    #[test]
    fn past_its_bound_a_region_keeps_what_was_to_be_taken_away() {
        let whole = PixelRect {
            x: 0,
            y: 0,
            width: 1_000,
            height: 1_000,
        };
        let mut region = Region::default();
        region.add(whole);
        for step in 0..200 {
            region.subtract(PixelRect {
                x: step * 5,
                y: step * 5,
                width: 2,
                height: 2,
            });
        }
        assert!(region.rects().len() <= REGION_RECTS);
        // The last hole was not taken: its pixel is still held, once.
        let held = region.rects().iter().filter(|rect| holds(rect, 995, 995));
        assert_eq!(held.count(), 1);
    }

    #[test]
    fn past_its_bound_a_region_still_loses_what_must_be_taken_away() {
        let mut region = Region::default();
        region.add(PixelRect {
            x: 0,
            y: 0,
            width: 1_000,
            height: 1,
        });
        for step in 0..200 {
            region.subtract_exactly(PixelRect {
                x: step * 5,
                y: 0,
                width: 2,
                height: 1,
            });
        }
        assert_eq!((region.rects().len(), region.area()), (200, 600));
        assert!(!region.rects().iter().any(|rect| holds(rect, 995, 0)));
    }

    #[test]
    fn rectangles_at_the_far_end_of_32_bits_do_not_overflow() {
        let far = PixelRect {
            x: u32::MAX,
            y: u32::MAX,
            width: u32::MAX,
            height: u32::MAX,
        };
        assert_eq!(intersection(far, far), Some(far));
        let mut region = Region::default();
        region.add(far);
        region.subtract(far);
        assert!(region.is_empty());
    }
}
