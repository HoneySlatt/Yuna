//! The coordinate spaces besides the logical one, each a type of its own
//! ([ADR-0187](../../../docs/adr/0187-coordinate-spaces-a-windows-corner-snapped-once-the-scale-in-120ths.md)):
//! a surface's buffer, in fractional pixels for a viewport's source and in whole pixels for its
//! damage; a view's device pixels, signed for a node's place; and the eight transforms of
//! `wl_output.transform` that map one to another.
//!
//! No generic rectangle over a space marker: the spaces' units differ (fractional, signed,
//! unsigned), and a signature names the one it means. Culling is done in logical `f64` before
//! converting, so that no zoom or position overflows these 32-bit rectangles.

/// A rectangle of a surface's buffer, in fractional buffer pixels, before the buffer's transform:
/// what a viewport's source selects (`wl_fixed`, a 24.8 fixed-point number, which `f64` holds
/// exactly).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct BufferSourceRect {
    /// The left edge.
    pub x: f64,
    /// The top edge.
    pub y: f64,
    /// The width, never negative.
    pub w: f64,
    /// The height, never negative.
    pub h: f64,
}

/// A region of a surface's buffer, in whole buffer pixels from its top-left corner, before the
/// buffer's transform: a client's damage (`wl_surface.damage_buffer`), cut to the buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct BufferRect {
    /// The left edge.
    pub x: u32,
    /// The top edge.
    pub y: u32,
    /// The width.
    pub width: u32,
    /// The height.
    pub height: u32,
}

/// A rectangle in a view's device pixels, from the view's top-left corner: a node's place, which
/// may start left of or above the view, so its corner is signed. A region of the view's own
/// buffer, which never starts before it, is a [`PixelRect`](crate::PixelRect).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct DeviceRect {
    /// The left edge; negative left of the view.
    pub x: i32,
    /// The top edge; negative above the view.
    pub y: i32,
    /// The width.
    pub width: u32,
    /// The height.
    pub height: u32,
}

impl DeviceRect {
    /// The right edge, one past the last column, in 64 bits so that it never overflows.
    #[inline]
    pub fn right(&self) -> i64 {
        i64::from(self.x) + i64::from(self.width)
    }

    /// The bottom edge, one past the last row, in 64 bits so that it never overflows.
    #[inline]
    pub fn bottom(&self) -> i64 {
        i64::from(self.y) + i64::from(self.height)
    }

    /// Whether it covers no pixel.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }
}

/// How an image is flipped, then turned, as `wl_output.transform` names it: for the flipped ones a
/// flip around the vertical axis first, then a rotation counter-clockwise. An output's transform
/// and a buffer's (`wl_surface.set_buffer_transform`) are both one of these eight; which way a
/// user of the type applies it (the transform, or its inverse) is that user's to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Transform {
    /// As it is.
    #[default]
    Normal,
    /// Turned 90° counter-clockwise.
    Rotate90,
    /// Turned 180°.
    Rotate180,
    /// Turned 270° counter-clockwise.
    Rotate270,
    /// Flipped around the vertical axis.
    Flipped,
    /// Flipped, then turned 90° counter-clockwise.
    Flipped90,
    /// Flipped, then turned 180°.
    Flipped180,
    /// Flipped, then turned 270° counter-clockwise.
    Flipped270,
}

impl Transform {
    /// Every one, in the protocol's order: its value in `wl_output.transform` is its index.
    pub const ALL: [Transform; 8] = [
        Transform::Normal,
        Transform::Rotate90,
        Transform::Rotate180,
        Transform::Rotate270,
        Transform::Flipped,
        Transform::Flipped90,
        Transform::Flipped180,
        Transform::Flipped270,
    ];

    /// Whether it swaps width and height: a quarter turn either way.
    #[inline]
    pub fn swaps_axes(self) -> bool {
        matches!(
            self,
            Transform::Rotate90
                | Transform::Rotate270
                | Transform::Flipped90
                | Transform::Flipped270
        )
    }

    /// Its value in `wl_output.transform`.
    pub fn wire(self) -> u32 {
        self as u32
    }

    /// The transform of value `value` in `wl_output.transform`, if it names one.
    pub fn from_wire(value: u32) -> Option<Transform> {
        usize::try_from(value)
            .ok()
            .and_then(|index| Transform::ALL.get(index).copied())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_transform_reads_back_from_its_wire_value_and_nothing_else_does() {
        for (index, transform) in Transform::ALL.into_iter().enumerate() {
            assert_eq!(transform.wire(), index as u32);
            assert_eq!(Transform::from_wire(transform.wire()), Some(transform));
        }
        assert_eq!(Transform::from_wire(8), None);
        assert_eq!(Transform::from_wire(u32::MAX), None);
    }

    #[test]
    fn a_quarter_turn_swaps_the_axes_and_a_half_turn_or_a_flip_does_not() {
        let swapping: Vec<Transform> = Transform::ALL
            .into_iter()
            .filter(|transform| transform.swaps_axes())
            .collect();
        assert_eq!(
            swapping,
            [
                Transform::Rotate90,
                Transform::Rotate270,
                Transform::Flipped90,
                Transform::Flipped270
            ]
        );
    }

    #[test]
    fn a_device_rectangles_far_edges_never_overflow() {
        let far = DeviceRect {
            x: i32::MAX,
            y: i32::MIN,
            width: u32::MAX,
            height: u32::MAX,
        };
        assert_eq!(far.right(), i64::from(i32::MAX) + i64::from(u32::MAX));
        assert_eq!(far.bottom(), i64::from(i32::MIN) + i64::from(u32::MAX));
        assert!(!far.is_empty());
        assert!(DeviceRect::default().is_empty());
    }
}
