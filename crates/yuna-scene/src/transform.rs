//! What the eight transforms do to a rectangle, as the scene defines them.
//!
//! A transform acts on a rectangle's normalised coordinates `(a, b)`, each from 0 to 1, `a`
//! across and `b` down. Turned 90° counter-clockwise, the top-left corner goes to the bottom-left:
//!
//! | Transform | `(a, b)` goes to |
//! |---|---|
//! | `Normal` | `(a, b)` |
//! | `Rotate90` | `(b, 1 − a)` |
//! | `Rotate180` | `(1 − a, 1 − b)` |
//! | `Rotate270` | `(1 − b, a)` |
//! | `Flipped` | `(1 − a, b)` |
//! | `Flipped90` | `(b, a)` |
//! | `Flipped180` | `(a, 1 − b)` |
//! | `Flipped270` | `(1 − b, 1 − a)` |
//!
//! An entry's transform takes its buffer's source rectangle to its destination; a view's takes the
//! view's image, as its logical space shows it, to the view's pixels.

use yuna_types::Transform;

use crate::region::Edges;

/// A transform as three choices: whether the first coordinate comes from `b` (the axes swap),
/// and whether each resulting coordinate is mirrored (`1 − x`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Parts {
    swap: bool,
    mirror_first: bool,
    mirror_second: bool,
}

fn parts(transform: Transform) -> Parts {
    let (swap, mirror_first, mirror_second) = match transform {
        Transform::Normal => (false, false, false),
        Transform::Rotate90 => (true, false, true),
        Transform::Rotate180 => (false, true, true),
        Transform::Rotate270 => (true, true, false),
        Transform::Flipped => (false, true, false),
        Transform::Flipped90 => (true, false, false),
        Transform::Flipped180 => (false, false, true),
        Transform::Flipped270 => (true, true, true),
    };
    Parts {
        swap,
        mirror_first,
        mirror_second,
    }
}

/// Where `transform` takes the normalised point `(a, b)`.
pub(crate) fn apply(transform: Transform, a: f64, b: f64) -> (f64, f64) {
    let Parts {
        swap,
        mirror_first,
        mirror_second,
    } = parts(transform);
    let (first, second) = if swap { (b, a) } else { (a, b) };
    (
        if mirror_first { 1.0 - first } else { first },
        if mirror_second { 1.0 - second } else { second },
    )
}

/// The transform that does `inner`, then `outer`.
// Inlined, the turns apart: the usual case at each entry the latch emits, a buffer shown as it
// is or an output as it is, is two comparisons there, whatever codegen unit the turns land in.
#[inline]
pub(crate) fn compose(outer: Transform, inner: Transform) -> Transform {
    if inner == Transform::Normal {
        return outer;
    }
    if outer == Transform::Normal {
        return inner;
    }
    compose_turns(outer, inner)
}

/// The transform that does `inner`, then `outer`, neither the identity. Found by where the two
/// take three corners, which tell the eight apart.
fn compose_turns(outer: Transform, inner: Transform) -> Transform {
    let corners = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0)];
    let both = corners.map(|(a, b)| {
        let (a, b) = apply(inner, a, b);
        apply(outer, a, b)
    });
    Transform::ALL
        .into_iter()
        .find(|candidate| corners.map(|(a, b)| apply(*candidate, a, b)) == both)
        .unwrap_or(Transform::Normal)
}

/// The transform that undoes `transform`: a quarter turn turned back; every other is its own.
pub(crate) fn inverse(transform: Transform) -> Transform {
    match transform {
        Transform::Rotate90 => Transform::Rotate270,
        Transform::Rotate270 => Transform::Rotate90,
        other => other,
    }
}

/// Where `transform` takes the interval of normalised coordinates `[a0, a1] × [b0, b1]`, as
/// `(first0, first1, second0, second1)`.
pub(crate) fn apply_to_box(
    transform: Transform,
    (a0, a1, b0, b1): (f64, f64, f64, f64),
) -> (f64, f64, f64, f64) {
    let Parts {
        swap,
        mirror_first,
        mirror_second,
    } = parts(transform);
    let (first, second) = if swap {
        ((b0, b1), (a0, a1))
    } else {
        ((a0, a1), (b0, b1))
    };
    let mirror = |(low, high): (f64, f64), mirrored: bool| {
        if mirrored {
            (1.0 - high, 1.0 - low)
        } else {
            (low, high)
        }
    };
    let (first0, first1) = mirror(first, mirror_first);
    let (second0, second1) = mirror(second, mirror_second);
    (first0, first1, second0, second1)
}

/// Where `transform` takes `rect`, a rectangle of an image `width` by `height` pixels, in the
/// turned image's pixels (`height` by `width` when the axes swap). Exact: the eight transforms take
/// whole pixels to whole pixels.
pub(crate) fn map_rect(transform: Transform, rect: Edges, width: i64, height: i64) -> Edges {
    if transform == Transform::Normal {
        return rect;
    }
    let Parts {
        swap,
        mirror_first,
        mirror_second,
    } = parts(transform);
    let ((first0, first1, first_size), (second0, second1, second_size)) = if swap {
        ((rect.y0, rect.y1, height), (rect.x0, rect.x1, width))
    } else {
        ((rect.x0, rect.x1, width), (rect.y0, rect.y1, height))
    };
    let mirror = |low: i64, high: i64, size: i64, mirrored: bool| {
        if mirrored {
            (size.saturating_sub(high), size.saturating_sub(low))
        } else {
            (low, high)
        }
    };
    let (x0, x1) = mirror(first0, first1, first_size, mirror_first);
    let (y0, y1) = mirror(second0, second1, second_size, mirror_second);
    Edges { x0, y0, x1, y1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composing_a_transform_with_its_inverse_gives_normal() {
        for transform in Transform::ALL {
            assert_eq!(compose(inverse(transform), transform), Transform::Normal);
            assert_eq!(compose(transform, inverse(transform)), Transform::Normal);
            assert_eq!(compose(Transform::Normal, transform), transform);
        }
    }

    #[test]
    fn a_rectangle_mapped_then_mapped_back_by_the_inverse_is_itself() {
        let (width, height) = (7, 4);
        let rect = Edges {
            x0: -3,
            y0: 2,
            x1: 9,
            y1: 3,
        };
        for transform in Transform::ALL {
            let (out_width, out_height) = if transform.swaps_axes() {
                (height, width)
            } else {
                (width, height)
            };
            let there = map_rect(transform, rect, width, height);
            assert_eq!(
                map_rect(inverse(transform), there, out_width, out_height),
                rect,
                "{transform:?}"
            );
        }
    }

    #[test]
    fn a_quarter_turn_counter_clockwise_takes_the_top_left_to_the_bottom_left() {
        assert_eq!(apply(Transform::Rotate90, 0.0, 0.0), (0.0, 1.0));
        assert_eq!(apply(Transform::Rotate90, 1.0, 0.0), (0.0, 0.0));
        assert_eq!(
            compose(Transform::Rotate90, Transform::Rotate90),
            Transform::Rotate180
        );
        assert_eq!(
            compose(Transform::Rotate90, Transform::Flipped),
            Transform::Flipped90
        );
    }

    #[test]
    fn a_mapped_rectangle_keeps_the_pixels_the_point_map_sends_into_it() {
        let (width, height) = (7, 4);
        let rect = Edges {
            x0: 1,
            y0: 2,
            x1: 4,
            y1: 3,
        };
        for transform in Transform::ALL {
            let mapped = map_rect(transform, rect, width, height);
            let (out_width, out_height) = if transform.swaps_axes() {
                (height, width)
            } else {
                (width, height)
            };
            for x in 0..width {
                for y in 0..height {
                    let (a, b) = apply(
                        transform,
                        (x as f64 + 0.5) / width as f64,
                        (y as f64 + 0.5) / height as f64,
                    );
                    let (px, py) = (
                        (a * out_width as f64).floor() as i64,
                        (b * out_height as f64).floor() as i64,
                    );
                    let inside = x >= rect.x0 && x < rect.x1 && y >= rect.y0 && y < rect.y1;
                    let mapped_inside =
                        px >= mapped.x0 && px < mapped.x1 && py >= mapped.y0 && py < mapped.y1;
                    assert_eq!(inside, mapped_inside, "{transform:?} at ({x}, {y})");
                }
            }
        }
    }
}
