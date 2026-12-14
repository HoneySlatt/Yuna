//! Where a node is in its window, in logical units, from the extents its toolkit gives
//! ([ADR-0195](../../../../../docs/adr/0195-accessibilitys-rectangles-units-found-from-the-window-node-none-without-its-extents.md)).
//!
//! A toolkit gives a node's extents in its window's coordinates, but in units and from an origin
//! of its own: logical units or device pixels, from its window geometry's corner or from its
//! surface's, past a shadow or a resize border. Nothing in AT-SPI says which. So Yuna finds them
//! for each window, rather than keeping a rule per toolkit: it compares the extents of the
//! window's own node, a child of the application's root, with what the compositor knows of the
//! window ([`WindowFrame`]). The window node spans either the window geometry or the surface; of
//! the units 1 and the client's scale, and of the two corners, the one pair that puts the window
//! node exactly on one of them, within a pixel, is the window's [`WindowUnits`]. None, or two
//! that differ, leave the window's nodes without a rectangle, and the reason is told.
//!
//! A web document counts in units of its own: Chromium's in device pixels on Wayland, its
//! position too, while its interface is in logical units. Its units are found against the node
//! that holds it, its parent, which spans the same rectangle in the window's units: their ratio
//! must be 1, the client's scale or its inverse ([`document_scale`]).
//!
//! Figures read from real programs (GTK 3, GTK 4, Qt, Chromium, egui) are this module's tests.
//! Every function is pure: no Wayland object, no D-Bus.

use crate::compositor::WindowFrame;

/// A node's extents as a toolkit gives them: `(x, y, width, height)`, in its window's
/// coordinates.
pub(super) type Extents = (i32, i32, i32, i32);

/// How far, in toolkit units, a window node's extents may be from where a candidate puts them:
/// a pixel, for the rounding of a logical size times a fractional scale (616 × 1.5 is 924, but
/// 545 × 1.5 is 817.5, given as 818).
const TOLERANCE: f64 = 1.0;

/// How a window's toolkit counts its nodes' extents: a node at `x` in toolkit units is at
/// `x / unit + corner.0` from the window geometry's corner, in logical units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct WindowUnits {
    /// Toolkit units per logical unit: 1, or the client's scale.
    pub unit: f64,
    /// Where the toolkit's origin is, in logical units from the window geometry's corner: the
    /// corner itself, or the surface's, up and left of it past a shadow or a border.
    pub corner: (f64, f64),
}

/// A node's rectangle in its window, in logical units from the window geometry's corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Placed {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// The units of the window whose frame is `frame`, from its window node's extents; why they are
/// unknown otherwise, as an agent is told it.
pub(super) fn window_units(
    window_node: Option<Extents>,
    frame: &WindowFrame,
) -> Result<WindowUnits, String> {
    let Some((x, y, width, height)) = window_node.filter(|&(_, _, w, h)| w > 0 && h > 0) else {
        return Err("units unknown: its window's node has no extents".to_owned());
    };
    let (offset_x, offset_y) = frame.geometry_offset;
    let (geometry_w, geometry_h) = frame.geometry_size;
    // What the window node may span, in logical units from the window geometry's corner.
    let mut spans = vec![(0.0, 0.0, geometry_w, geometry_h)];
    if let Some((surface_w, surface_h)) = frame.surface_size {
        spans.push((-offset_x, -offset_y, surface_w, surface_h));
    }
    let mut found: Vec<WindowUnits> = Vec::new();
    for unit in distinct(&[1.0, frame.client_scale]) {
        for corner in [(0.0, 0.0), (-offset_x, -offset_y)] {
            let candidate = WindowUnits { unit, corner };
            let spans_one = spans.iter().any(|&(span_x, span_y, span_w, span_h)| {
                near(f64::from(x), (span_x - corner.0) * unit)
                    && near(f64::from(y), (span_y - corner.1) * unit)
                    && near(f64::from(width), span_w * unit)
                    && near(f64::from(height), span_h * unit)
            });
            if spans_one && !found.contains(&candidate) {
                found.push(candidate);
            }
        }
    }
    match found.as_slice() {
        [only] => Ok(*only),
        [] => Err(format!(
            "units unknown: its window's node, {width} × {height} at ({x}, {y}), spans neither \
             its window, {} × {}, nor its surface{}, in logical units or at scale {}",
            figure(geometry_w),
            figure(geometry_h),
            frame
                .surface_size
                .map(|(w, h)| format!(", {} × {}", figure(w), figure(h)))
                .unwrap_or_default(),
            figure(frame.client_scale),
        )),
        several => Err(format!(
            "units unknown: its window's node, {width} × {height} at ({x}, {y}), fits its \
             window in {} ways",
            several.len()
        )),
    }
}

/// How many of the units of the node that holds it a web document counts per unit:
/// `document`'s extents against its parent's, `holder`'s. 1, `client_scale` or its inverse,
/// the one whose size and position both agree within a pixel; why it is unknown otherwise.
pub(super) fn document_scale(
    document: Option<Extents>,
    holder: Option<Extents>,
    client_scale: f64,
) -> Result<f64, String> {
    let empty = |extents: Option<Extents>| extents.filter(|&(_, _, w, h)| w > 0 && h > 0);
    let (Some(document), Some(holder)) = (empty(document), empty(holder)) else {
        return Err(
            "units unknown: its web document, or the node that holds it, has no extents".to_owned(),
        );
    };
    let ratios = distinct(&[1.0, client_scale, 1.0 / client_scale]);
    let agree = |ratio: f64| {
        let pairs = [
            (document.0, holder.0),
            (document.1, holder.1),
            (document.2, holder.2),
            (document.3, holder.3),
        ];
        pairs
            .iter()
            .all(|&(own, held)| near(f64::from(own), f64::from(held) * ratio))
    };
    let found: Vec<f64> = ratios.into_iter().filter(|&ratio| agree(ratio)).collect();
    match found.as_slice() {
        [only] => Ok(*only),
        [_, _, ..] => Err(format!(
            "units unknown: its web document, {} × {} at ({}, {}), fits the node that holds \
             it in {} ways",
            document.2,
            document.3,
            document.0,
            document.1,
            found.len()
        )),
        [] => Err(format!(
            "units unknown: its web document, {} × {} at ({}, {}), does not match the node that \
             holds it, {} × {} at ({}, {}), in its units or at scale {}",
            document.2,
            document.3,
            document.0,
            document.1,
            holder.2,
            holder.3,
            holder.0,
            holder.1,
            figure(client_scale),
        )),
    }
}

/// Where a node of extents `extents` is in its window: its toolkit's units divided by
/// `document_scale`, its web documents' scales multiplied (1 outside a document), then placed
/// by its window's `units`.
pub(super) fn place(extents: Extents, document_scale: f64, units: WindowUnits) -> Placed {
    let (x, y, width, height) = extents;
    let per_logical = document_scale * units.unit;
    Placed {
        x: f64::from(x) / per_logical + units.corner.0,
        y: f64::from(y) / per_logical + units.corner.1,
        width: f64::from(width) / per_logical,
        height: f64::from(height) / per_logical,
    }
}

/// Whether `value` is within [`TOLERANCE`] of `expected`.
fn near(value: f64, expected: f64) -> bool {
    (value - expected).abs() <= TOLERANCE
}

/// `values` without repeats, in their order.
fn distinct(values: &[f64]) -> Vec<f64> {
    let mut kept: Vec<f64> = Vec::new();
    for &value in values {
        if !kept.contains(&value) {
            kept.push(value);
        }
    }
    kept
}

/// A figure as a reason gives it: whole when it is, else to two decimals.
fn figure(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        format!("{value:.2}")
    }
}

#[cfg(test)]
mod tests;
