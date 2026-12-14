//! An X11 window's frame, in logical units, from its surface and its frame extents.

use super::x11_window_frame;
use yuna_types::WindowId;

/// A GTK 3 window with client-side decorations at XWayland's scale 1.5: a surface of 984 × 1092
/// X11 pixels whose frame extents, 30 left and right, 20 top and 40 bottom, hold its shadow. Its
/// window geometry starts 20 × 13.33 units in, 616 × 688 units.
#[test]
fn an_x11_windows_frame_leaves_its_frame_extents_out() {
    let frame = x11_window_frame(WindowId(7), (984, 1092), [30, 30, 20, 40], 1.5).expect("a frame");
    assert_eq!(frame.id, WindowId(7));
    assert_eq!(frame.geometry_offset, (20.0, 20.0 / 1.5));
    assert_eq!(frame.geometry_size, (616.0, 688.0));
    assert_eq!(frame.surface_size, Some((656.0, 728.0)));
    assert_eq!(frame.client_scale, 1.5);
}

/// Without frame extents, the frame is the surface; extents that leave no area give none.
#[test]
fn an_x11_windows_frame_without_extents_is_its_surface_and_none_without_area() {
    let frame = x11_window_frame(WindowId(1), (924, 1032), [0; 4], 1.5).expect("a frame");
    assert_eq!(frame.geometry_offset, (0.0, 0.0));
    assert_eq!(frame.geometry_size, (616.0, 688.0));
    assert_eq!(frame.surface_size, Some((616.0, 688.0)));
    assert!(x11_window_frame(WindowId(1), (100, 100), [60, 40, 0, 0], 1.0).is_none());
    assert!(x11_window_frame(WindowId(1), (100, 100), [0, 0, u32::MAX, 0], 1.0).is_none());
}
