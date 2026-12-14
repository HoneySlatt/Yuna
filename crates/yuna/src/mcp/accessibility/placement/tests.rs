//! The figures real programs gave on 2026-12-14, in a headless Yuna, an output of 1920 × 1080
//! at scale 1 or 1.5 and a tiled window: each window's frame as Yuna knew it, its window node's
//! extents and a button's, as the toolkit gave them over AT-SPI. Each button's place is checked
//! against where its program lays it out: Qt's QML scene and Chromium's page put it at (200, 180),
//! 240 × 80, in the window or the page.

use super::{Extents, Placed, WindowUnits, document_scale, place, window_units};
use crate::compositor::WindowFrame;
use yuna_types::WindowId;

fn frame(offset: (f64, f64), size: (f64, f64), surface: (f64, f64), scale: f64) -> WindowFrame {
    WindowFrame {
        id: WindowId(1),
        geometry_offset: offset,
        geometry_size: size,
        surface_size: Some(surface),
        client_scale: scale,
    }
}

/// A node placed in its window: its window's units, and its documents' scales.
fn placed(frame: &WindowFrame, window_node: Extents, documents: f64, node: Extents) -> Placed {
    let units = window_units(Some(window_node), frame).expect("the window's units");
    place(node, documents, units)
}

/// Whether `placed` is `expected` within half a logical unit: a document's position is rounded
/// to its own pixels.
fn assert_near(placed: Placed, expected: (f64, f64, f64, f64)) {
    let got = (placed.x, placed.y, placed.width, placed.height);
    let close = |a: f64, b: f64| (a - b).abs() <= 0.5;
    assert!(
        close(got.0, expected.0)
            && close(got.1, expected.1)
            && close(got.2, expected.2)
            && close(got.3, expected.3),
        "{got:?} is not {expected:?}"
    );
}

#[test]
fn gtk_4_counts_logical_units_from_its_window_geometry() {
    // gtk4-demo's Dialogs window, floating, its 20-unit shadow around it, at both scales.
    for scale in [1.0, 1.5] {
        let window = frame((20.0, 20.0), (403.0, 178.0), (443.0, 218.0), scale);
        let units = window_units(Some((0, 0, 403, 178)), &window).expect("units");
        assert_eq!(
            units,
            WindowUnits {
                unit: 1.0,
                corner: (0.0, 0.0)
            }
        );
        assert_near(
            place((8, 47, 142, 34), 1.0, units),
            (8.0, 47.0, 142.0, 34.0),
        );
    }
}

#[test]
fn gtk_3_on_wayland_counts_from_its_surface_past_its_shadow() {
    // gtk3-demo tiled keeps its 20-unit shadow; it draws at buffer scale 2 at 1.5.
    let at_one = frame((20.0, 20.0), (936.0, 1048.0), (976.0, 1088.0), 1.0);
    let at_one_and_a_half = frame((20.0, 20.0), (616.0, 688.0), (656.0, 728.0), 2.0);
    assert_near(
        placed(&at_one, (0, 0, 976, 1088), 1.0, (37, 90, 155, 34)),
        (17.0, 70.0, 155.0, 34.0),
    );
    let units = window_units(Some((0, 0, 656, 728)), &at_one_and_a_half).expect("units");
    assert_eq!(
        units,
        WindowUnits {
            unit: 1.0,
            corner: (-20.0, -20.0)
        }
    );
    assert_near(
        place((37, 90, 155, 34), 1.0, units),
        (17.0, 70.0, 155.0, 34.0),
    );
}

#[test]
fn gtk_3_on_x11_counts_x11_pixels() {
    // At 1.5, XWayland's scale: its window node is 924 × 1032, its window 616 × 688.
    let at_one = frame((0.0, 0.0), (936.0, 1048.0), (936.0, 1048.0), 1.0);
    assert_near(
        placed(&at_one, (0, 0, 936, 1048), 1.0, (17, 31, 143, 34)),
        (17.0, 31.0, 143.0, 34.0),
    );
    let at_one_and_a_half = frame((0.0, 0.0), (616.0, 688.0), (616.0, 688.0), 1.5);
    let units = window_units(Some((0, 0, 924, 1032)), &at_one_and_a_half).expect("units");
    assert_eq!(
        units,
        WindowUnits {
            unit: 1.5,
            corner: (0.0, 0.0)
        }
    );
    assert_near(
        place((17, 31, 143, 34), 1.0, units),
        (11.33, 20.67, 95.33, 22.67),
    );
}

#[test]
fn qt_counts_logical_units_on_wayland_and_on_x11() {
    // The QML scene at 1.5 on both, XWayland's scale 1.5 on X11.
    let window = frame((0.0, 0.0), (616.0, 688.0), (616.0, 688.0), 1.5);
    assert_near(
        placed(&window, (0, 0, 616, 688), 1.0, (200, 180, 240, 80)),
        (200.0, 180.0, 240.0, 80.0),
    );
}

#[test]
fn chromiums_web_document_counts_device_pixels_on_wayland() {
    // A browser window keeps a 10-unit resize border while tiled; its page starts 143 units
    // down its window geometry, under its tabs and its address bar.
    let at_one = frame((10.0, 10.0), (936.0, 1048.0), (956.0, 1068.0), 1.0);
    let scale = document_scale(Some((10, 153, 936, 905)), Some((10, 153, 936, 905)), 1.0);
    assert_eq!(scale, Ok(1.0));
    assert_near(
        placed(&at_one, (0, 0, 956, 1068), 1.0, (210, 333, 240, 80)),
        (200.0, 323.0, 240.0, 80.0),
    );

    let at_one_and_a_half = frame((10.0, 10.0), (616.0, 688.0), (636.0, 708.0), 1.5);
    let units = window_units(Some((0, 0, 636, 708)), &at_one_and_a_half).expect("units");
    assert_eq!(
        units,
        WindowUnits {
            unit: 1.0,
            corner: (-10.0, -10.0)
        }
    );
    // The document's extents, 1.5 times its holder's, its position too.
    let scale = document_scale(Some((15, 229, 924, 818)), Some((10, 153, 616, 545)), 1.5);
    assert_eq!(scale, Ok(1.5));
    assert_near(
        place((315, 499, 360, 120), 1.5, units),
        (200.0, 323.0, 240.0, 80.0),
    );
}

#[test]
fn chromiums_app_window_has_no_border() {
    // `--app`: no tabs, no border; the page starts 56 units down, under its title bar.
    let window = frame((0.0, 0.0), (616.0, 688.0), (616.0, 688.0), 1.5);
    let units = window_units(Some((0, 0, 616, 688)), &window).expect("units");
    let scale = document_scale(Some((0, 84, 924, 948)), Some((0, 56, 616, 632)), 1.5);
    assert_eq!(scale, Ok(1.5));
    assert_near(
        place((300, 354, 360, 120), 1.5, units),
        (200.0, 236.0, 240.0, 80.0),
    );
}

#[test]
fn chromium_on_x11_counts_x11_pixels_its_page_too() {
    // Chromium on X11 does not scale itself here: its window, its page and its button are in
    // X11 pixels, 1.5 times Yuna's units, its button 160 × 53 units on screen.
    let window = frame((0.0, 0.0), (616.0, 688.0), (616.0, 688.0), 1.5);
    let units = window_units(Some((0, 0, 924, 1032)), &window).expect("units");
    assert_eq!(units.unit, 1.5);
    let scale = document_scale(Some((0, 143, 924, 889)), Some((0, 143, 924, 889)), 1.5);
    assert_eq!(scale, Ok(1.0));
    assert_near(
        place((200, 323, 240, 80), 1.0, units),
        (133.33, 215.33, 160.0, 53.33),
    );
}

#[test]
fn egui_counts_device_pixels() {
    // AccessKit gives egui's window node the window's size in device pixels.
    let at_one = frame((0.0, 0.0), (936.0, 1048.0), (936.0, 1048.0), 1.0);
    assert_near(
        placed(&at_one, (0, 0, 936, 1048), 1.0, (435, 523, 66, 20)),
        (435.0, 523.0, 66.0, 20.0),
    );
    let at_one_and_a_half = frame((0.0, 0.0), (616.0, 688.0), (616.0, 688.0), 1.5);
    assert_near(
        placed(
            &at_one_and_a_half,
            (0, 0, 924, 1032),
            1.0,
            (412, 514, 99, 30),
        ),
        (274.67, 342.67, 66.0, 20.0),
    );
}

#[test]
fn a_window_node_without_extents_leaves_its_window_unplaced() {
    let window = frame((0.0, 0.0), (616.0, 688.0), (616.0, 688.0), 1.5);
    // AccessKit's root without bounds answers (-1, -1, -1, -1), `AtspiRect::INVALID`.
    for extents in [
        None,
        Some((0, 0, 0, 0)),
        Some((5, 5, 0, 688)),
        Some((-1, -1, -1, -1)),
    ] {
        let why = window_units(extents, &window).expect_err("no units");
        assert!(why.contains("has no extents"), "{why}");
    }
}

#[test]
fn a_window_node_that_spans_nothing_known_leaves_its_window_unplaced() {
    let window = frame((20.0, 20.0), (616.0, 688.0), (656.0, 728.0), 2.0);
    let why = window_units(Some((0, 0, 700, 700)), &window).expect_err("no units");
    assert_eq!(
        why,
        "units unknown: its window's node, 700 × 700 at (0, 0), spans neither its window, \
         616 × 688, nor its surface, 656 × 728, in logical units or at scale 2"
    );
    // Off by more than a pixel.
    assert!(window_units(Some((0, 0, 658, 728)), &window).is_err());
    assert!(window_units(Some((2, 0, 656, 728)), &window).is_err());
}

#[test]
fn two_ways_to_fit_leave_the_window_unplaced() {
    // A square of 80 units with a 20-unit shadow at 1.5: a node of 120 is its surface in
    // logical units, or its window in device pixels.
    let window = frame((20.0, 20.0), (80.0, 80.0), (120.0, 120.0), 1.5);
    let why = window_units(Some((0, 0, 120, 120)), &window).expect_err("ambiguous");
    assert!(why.contains("fits its window in 2 ways"), "{why}");
}

#[test]
fn a_window_without_a_surface_size_is_matched_on_its_geometry_alone() {
    let mut window = frame((0.0, 0.0), (616.0, 688.0), (616.0, 688.0), 1.5);
    window.surface_size = None;
    let units = window_units(Some((0, 0, 924, 1032)), &window).expect("units");
    assert_eq!(units.unit, 1.5);
}

#[test]
fn a_web_document_that_matches_no_ratio_is_not_placed() {
    let unmatched = document_scale(Some((15, 229, 924, 818)), Some((10, 153, 600, 545)), 1.5);
    assert!(unmatched.is_err_and(|why| why.contains("does not match")));
    let moved = document_scale(Some((40, 229, 924, 818)), Some((10, 153, 616, 545)), 1.5);
    assert!(moved.is_err());
    let empty = document_scale(Some((0, 0, 0, 0)), Some((10, 153, 616, 545)), 1.5);
    assert!(empty.is_err_and(|why| why.contains("has no extents")));
    assert!(document_scale(None, Some((10, 153, 616, 545)), 1.5).is_err());
    // A document at half its holder's units: the inverse of the scale.
    let inverse = document_scale(Some((5, 76, 308, 272)), Some((10, 153, 616, 545)), 2.0);
    assert_eq!(inverse, Ok(0.5));
}

#[test]
fn a_small_web_document_that_fits_several_ratios_is_not_placed() {
    let why = document_scale(Some((0, 0, 2, 2)), Some((0, 0, 2, 2)), 1.5).expect_err("ambiguous");
    assert!(
        why.contains("fits the node that holds it in 3 ways"),
        "{why}"
    );
}
