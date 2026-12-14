//! An output's scale, as a count of 120ths, and the snapping of logical values to its pixel grid.
//!
//! Clients hear a scale in 120ths (`wp_fractional_scale_v1`); holding it the same way means a
//! client and Yuna agree on the size of every window in pixels, and the image is never resampled
//! ([ADR-0187](../../../docs/adr/0187-coordinate-spaces-a-windows-corner-snapped-once-the-scale-in-120ths.md)).
//! One bound holds for the layout, the outputs and the scene.

use crate::Rect;

/// An output's scale: how many physical pixels one logical unit spans, in 120ths of a pixel.
///
/// Always between [`Scale::MIN_120THS`] and [`Scale::MAX_120THS`]: its constructors refuse
/// anything else. Scales 1, 1.25, 1.5 and 2 are exact (120, 150, 180 and 240).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Scale(u16);

impl Scale {
    /// The smallest scale, 0.25. Below it, a 4K output would be more than 16,000 logical units
    /// wide, which no configuration means.
    pub const MIN_120THS: u16 = 30;
    /// The largest scale, 8: no monitor's density asks for more.
    pub const MAX_120THS: u16 = 960;
    /// Scale 1: one physical pixel per logical unit.
    pub const ONE: Scale = Scale(120);

    /// A scale of `count` 120ths, if it lies within the bounds.
    pub const fn from_120ths(count: u16) -> Option<Scale> {
        if count >= Self::MIN_120THS && count <= Self::MAX_120THS {
            Some(Scale(count))
        } else {
            None
        }
    }

    /// The scale nearest to `value` in 120ths, halves going up, if `value` is finite and that
    /// scale lies within the bounds. A command that asks for a scale gives a number; this is the
    /// scale Yuna takes and reports: 1.33 is taken as 160/120.
    pub fn nearest(value: f64) -> Option<Scale> {
        if !value.is_finite() {
            return None;
        }
        let count = (value * 120.0 + 0.5).floor();
        if count < f64::from(Self::MIN_120THS) || count > f64::from(Self::MAX_120THS) {
            return None;
        }
        // Within the bounds just checked, the count is a whole number that fits a u16.
        Self::from_120ths(count as u16)
    }

    /// Its count of 120ths, as `wp_fractional_scale_v1` tells it.
    pub fn in_120ths(self) -> u16 {
        self.0
    }

    /// The scale as a number: physical pixels per logical unit.
    #[inline]
    pub fn get(self) -> f64 {
        f64::from(self.0) / 120.0
    }

    /// `value` moved to the nearest edge of a physical pixel; a value half way between two goes
    /// to the higher one, so that a value moved by whole pixels snaps by as many
    /// ([ADR-0052](../../../docs/adr/0052-motion-in-a-pure-crate.md)).
    #[inline]
    pub fn snap(self, value: f64) -> f64 {
        let scale = self.get();
        (value * scale + 0.5).floor() / scale
    }

    /// Whether `value` lies on an edge of a physical pixel, to a ten-thousandth of a pixel: far
    /// above the rounding error of the few operations a snapped value goes through.
    #[inline]
    pub fn is_on_grid(self, value: f64) -> bool {
        let physical = value * self.get();
        (physical - physical.round()).abs() < 1e-4
    }

    /// The rectangle with each of its four edges snapped to the physical grid. Two rectangles that
    /// share an edge before snapping still share it after, since the edge snaps to one value.
    #[inline]
    pub fn snap_rect(self, rect: Rect) -> Rect {
        let x = self.snap(rect.x);
        let y = self.snap(rect.y);
        Rect {
            x,
            y,
            w: (self.snap(rect.right()) - x).max(0.0),
            h: (self.snap(rect.bottom()) - y).max(0.0),
        }
    }

    /// Whether the four edges of `rect` lie on the physical grid.
    #[inline]
    pub fn is_rect_on_grid(self, rect: &Rect) -> bool {
        self.is_on_grid(rect.x)
            && self.is_on_grid(rect.y)
            && self.is_on_grid(rect.right())
            && self.is_on_grid(rect.bottom())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EPSILON;

    #[test]
    fn a_scale_outside_its_bounds_or_not_a_number_is_refused() {
        assert!(Scale::nearest(0.0).is_none());
        assert!(Scale::nearest(-1.0).is_none());
        assert!(Scale::nearest(f64::NAN).is_none());
        assert!(Scale::nearest(f64::INFINITY).is_none());
        assert!(Scale::nearest(0.1).is_none());
        assert!(Scale::nearest(9.0).is_none());
        assert!(Scale::nearest(1e9).is_none());
        assert!(Scale::from_120ths(29).is_none());
        assert!(Scale::from_120ths(961).is_none());
        assert_eq!(Scale::nearest(0.25).map(Scale::in_120ths), Some(30));
        assert_eq!(Scale::nearest(8.0).map(Scale::in_120ths), Some(960));
    }

    #[test]
    fn a_scale_is_taken_at_the_nearest_120th() {
        // 1.33 × 120 = 159.6: the client hears 160/120, and so does Yuna.
        let scale = Scale::nearest(1.33).unwrap();
        assert_eq!(scale.in_120ths(), 160);
        assert!((scale.get() - 4.0 / 3.0).abs() < EPSILON);
        // A half goes up: 1.2541666… is 150.5 120ths.
        assert_eq!(
            Scale::nearest(150.5 / 120.0).map(Scale::in_120ths),
            Some(151)
        );
        // Just past the largest bound, the nearest 120th is still 960.
        assert_eq!(Scale::nearest(8.004).map(Scale::in_120ths), Some(960));
    }

    #[test]
    fn the_usual_scales_are_exact() {
        for (value, count) in [(1.0, 120), (1.25, 150), (1.5, 180), (2.0, 240)] {
            let scale = Scale::nearest(value).unwrap();
            assert_eq!(scale.in_120ths(), count);
            assert_eq!(scale.get(), value);
        }
        assert_eq!(Scale::ONE.get(), 1.0);
    }

    #[test]
    fn snapping_at_one_and_a_half_lands_on_whole_physical_pixels() {
        let scale = Scale::nearest(1.5).unwrap();
        // 1 logical unit is 1.5 physical pixels: snapped to 1 physical pixel, 0.667 logical.
        assert!((scale.snap(0.9) - 2.0 / 3.0).abs() < EPSILON);
        assert!(scale.is_on_grid(scale.snap(123.456)));
        assert!(!scale.is_on_grid(1.0));
    }

    #[test]
    fn neighbours_stay_neighbours_after_snapping() {
        let scale = Scale::nearest(1.25).unwrap();
        let left = Rect::new(0.3, 0.0, 100.37, 50.0);
        let right = Rect::new(left.right(), 0.0, 77.1, 50.0);
        let (left, right) = (scale.snap_rect(left), scale.snap_rect(right));
        assert!((left.right() - right.x).abs() < EPSILON);
        assert!(scale.is_rect_on_grid(&left) && scale.is_rect_on_grid(&right));
    }
}
