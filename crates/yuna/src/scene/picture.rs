//! What one output shows at one frame, in plain values: what the reader (`read.rs`) writes from
//! Yuna's state, and the tree (`tree.rs`) compares with the last to change the scene. It names no
//! Wayland object and no Smithay type.

use std::ops::Range;

use yuna_scene::{BufferSize, NewBuffer, Owner, Placement};
use yuna_types::{
    BufferRect, BufferSourceRect, Point, Rect, Scale, Size, SurfaceId, Transform, WindowId,
};

/// What one output shows, back to front. Its lists keep their capacity from frame to frame.
#[derive(Debug, Default)]
pub(super) struct Picture {
    /// Its groups, back to front: each window, then what is drawn in front of it.
    pub groups: Vec<ShownGroup>,
    /// The groups' surfaces, one group's after another's, each group's back to front.
    pub surfaces: Vec<ShownSurface>,
    /// The surfaces' opaque regions, which [`ShownSurface::opaque`] cuts.
    pub opaque: Vec<Rect>,
    /// What changed in the surfaces' buffers, which [`ShownSurface::damage`] cuts.
    pub damage: Vec<BufferRect>,
}

/// What names a group from one frame to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum GroupKey {
    /// A window of the layout.
    Window(WindowId),
    /// A popup or an X11 menu, by its root surface.
    Popup(SurfaceId),
}

/// A window, a popup or an X11 menu: a group of the scene, whose box cuts what it holds.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ShownGroup {
    pub key: GroupKey,
    /// Its client, which its nodes count against.
    pub owner: Owner,
    /// Its box on the output, in logical units from the output's corner.
    pub place: Place,
    /// From 0 to 1.
    pub opacity: f32,
    /// Its surfaces, in [`Picture::surfaces`].
    pub surfaces: Range<usize>,
}

/// A box in logical units, from the corner of what holds it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Place {
    pub corner: Point,
    pub size: Size,
}

/// A surface with a buffer.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ShownSurface {
    pub id: SurfaceId,
    /// Its box in its group.
    pub place: Place,
    pub placement: Placement,
    /// The part of its buffer shown; none for the whole of it.
    pub source: Option<BufferSourceRect>,
    /// How its buffer is turned onto it, as the scene takes it.
    pub transform: Transform,
    /// Its opaque region, in [`Picture::opaque`].
    pub opaque: Range<usize>,
    pub buffer: NewBuffer,
    /// Its content's generation: it grows with each change of its buffer or of what is in it.
    pub generation: u64,
    /// The generation `damage` counts from: what changed since an older one is not known.
    pub damaged_since: u64,
    /// What changed in its buffer since, in [`Picture::damage`].
    pub damage: Range<usize>,
}

impl Picture {
    /// Forgets what it shows, keeping its lists' capacity.
    pub(super) fn clear(&mut self) {
        self.groups.clear();
        self.surfaces.clear();
        self.opaque.clear();
        self.damage.clear();
    }

    pub(super) fn opaque_of(&self, surface: &ShownSurface) -> &[Rect] {
        &self.opaque[surface.opaque.clone()]
    }

    /// What changed in `surface`'s buffer since its content of `generation`: none when that is
    /// not known, and all of it may have changed.
    pub(super) fn damage_since(
        &self,
        surface: &ShownSurface,
        generation: u64,
    ) -> Option<&[BufferRect]> {
        (surface.damaged_since == generation).then(|| &self.damage[surface.damage.clone()])
    }
}

/// The whole of a buffer of `size`.
pub(super) fn whole_of(size: BufferSize) -> BufferRect {
    BufferRect {
        x: 0,
        y: 0,
        width: size.width,
        height: size.height,
    }
}

/// How far a whole number of pixels may fall short once divided by the scale and multiplied back,
/// the scene's own tolerance: `floor(margin × scale)` below must be the pixel the scene finds.
const ROUNDING_SLACK: f64 = 1e-6;

/// The box of a popup's group whose root surface has its corner on the device pixel `corner`, and
/// where in that box the root surface lies.
///
/// A group's box cuts what it holds, and a popup is cut to its output alone: the box starts
/// `margin` logical units before the root surface, a whole number, which covers the subsurfaces
/// that start before it, and ends past the farthest one. `bounds` is the box of the popup's
/// surfaces, from the root surface's corner. The margin being whole, every offset inside the popup
/// stays a whole number of logical units, and rounds to the pixel it rounds to on its own.
///
/// The popup's corner is a whole number of pixels, rounded here from the window's place: the
/// output's scale is baked into the group's position ([debt](../../../../docs/debt.md)).
pub(super) fn popup_place(corner: (i32, i32), bounds: Bounds, scale: Scale) -> (Place, Point) {
    let scale = scale.get();
    let along = |corner: i32, start: i32, end: i32| {
        let margin = f64::from(start.min(0).unsigned_abs());
        let before = (margin * scale + ROUNDING_SLACK).floor();
        // A logical unit more, so that no rounding of the box cuts its last pixel.
        let length = margin + f64::from(end.max(0)) + 1.0;
        ((f64::from(corner) - before) / scale, length, margin)
    };
    let (x, w, margin_x) = along(corner.0, bounds.left, bounds.right);
    let (y, h, margin_y) = along(corner.1, bounds.top, bounds.bottom);
    let place = Place {
        corner: Point { x, y },
        size: Size { w, h },
    };
    (
        place,
        Point {
            x: margin_x,
            y: margin_y,
        },
    )
}

/// The box that holds a popup's surfaces, in whole logical units from its root surface's corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Bounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Bounds {
    /// Itself, grown to hold a surface of `size` at `offset`.
    pub(super) fn and(self, offset: (i32, i32), size: (i32, i32)) -> Bounds {
        Bounds {
            left: self.left.min(offset.0),
            top: self.top.min(offset.1),
            right: self.right.max(offset.0.saturating_add(size.0)),
            bottom: self.bottom.max(offset.1.saturating_add(size.1)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// At every scale an output takes, the box's corner and the root surface's in it land on the
    /// pixels they were taken from, as the scene rounds them.
    #[test]
    fn a_popups_root_surface_lands_on_its_pixel_at_every_scale() {
        for count in Scale::MIN_120THS..=Scale::MAX_120THS {
            let scale = Scale::from_120ths(count).expect("a scale");
            for (corner, start) in [(0, 0), (-7, -3), (1919, -13), (100_001, -250)] {
                let bounds = Bounds::default().and((start, start), (40, 30));
                let (place, root) = popup_place((corner, corner), bounds, scale);
                let group = (place.corner.x * scale.get() + 0.5).floor();
                let inside = (root.x * scale.get() + 1e-6).floor();
                assert_eq!(group + inside, f64::from(corner), "at {count} / 120");
                assert_eq!(root.x, f64::from(-start));
                assert!(place.size.w > root.x + 40.0 + f64::from(start));
            }
        }
    }

    #[test]
    fn a_popups_box_holds_every_surface_of_it() {
        let bounds = Bounds::default()
            .and((0, 0), (200, 100))
            .and((-10, 90), (30, 40))
            .and((190, -5), (20, 5));
        assert_eq!(
            bounds,
            Bounds {
                left: -10,
                top: -5,
                right: 210,
                bottom: 130
            }
        );
        let huge = Bounds::default().and((i32::MAX, i32::MIN), (i32::MAX, 1));
        assert_eq!((huge.right, huge.top), (i32::MAX, i32::MIN));
    }
}
