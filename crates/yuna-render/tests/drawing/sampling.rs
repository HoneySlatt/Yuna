//! How a buffer's texels become pixels: copied one for one, averaged when drawn smaller, filtered
//! when drawn larger, in each format and turned each way.

use drm_fourcc::DrmFourcc;
use yuna_colour::steps::BlendFormat;
use yuna_types::{BufferRect, BufferSourceRect, Rect, Transform};

use crate::common::{Buffer, Stage, all, noise, renderer};

#[test]
fn a_buffer_shown_pixel_for_pixel_is_copied_exactly_turned_each_way() {
    let mut renderer = renderer(&[BlendFormat::Unorm8]);
    for scale in [120, 150, 180] {
        for transform in Transform::ALL {
            let size = (40, 24);
            let mut stage = Stage::new((90, 90), scale);
            let (across, down) = if transform.swaps_axes() {
                (24.0, 40.0)
            } else {
                (40.0, 24.0)
            };
            let units = f64::from(scale) / 120.0;
            let place = Rect::new(12.0, 8.0, across / units, down / units);
            let node = stage.surface(place, 1, noise(size, 7, all(size)));
            stage.batch.set_buffer_transform(node, transform);
            let list = stage.latch().expect("a list");
            let mut canvas = renderer
                .canvas((90, 90), BlendFormat::Unorm8, 1)
                .expect("a canvas");
            let (_, image) =
                crate::common::draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
            let entry = &list.entries()[0];
            let buffer = stage.buffers.held.values().next().expect("the buffer");
            for y in 0..90 {
                for x in 0..90 {
                    let inside = (entry.visible.x..entry.visible.x + entry.visible.width)
                        .contains(&x)
                        && (entry.visible.y..entry.visible.y + entry.visible.height).contains(&y);
                    let expected = if inside {
                        let at = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                        let (u, v) = entry.buffer_point(at.0, at.1).expect("a point");
                        buffer.at(u as u32, v as u32)
                    } else {
                        [0, 0, 0, 255]
                    };
                    assert_eq!(
                        image.at(x, y),
                        expected,
                        "at ({x}, {y}), {transform:?}, scale {scale}"
                    );
                }
            }
        }
    }
    crate::common::assert_valid();
}

/// A checkerboard of texels averages to one grey at a half, and at any lesser size each pixel is
/// the average of what it covers; the 4-texel bound of a far smaller one is the model's too.
#[test]
fn a_buffer_drawn_smaller_is_averaged_over_what_each_pixel_covers() {
    let mut renderer = renderer(&[BlendFormat::Unorm8]);
    let size = (120, 80);
    let board = Buffer::of(size, |x, y| {
        let level = if (x + y) % 2 == 0 { 255 } else { 0 };
        [level, level, level, 255]
    });
    let mut stage = Stage::new((60, 40), 120);
    stage.surface(Rect::new(0.0, 0.0, 60.0, 40.0), 1, board);
    let image = stage.draw(&mut renderer);
    for pixel in &image.pixels {
        assert!((127..=128).contains(&pixel[0]), "{pixel:?}");
    }
    for (width, height) in [
        (80.0, 53.0),
        (100.0, 64.0),
        (119.0, 80.0),
        (31.0, 21.0),
        (7.0, 5.0),
    ] {
        for transform in [
            Transform::Normal,
            Transform::Flipped90,
            Transform::Rotate180,
        ] {
            let mut stage = Stage::new((130, 130), 120);
            let (width, height) = if transform.swaps_axes() {
                (height, width)
            } else {
                (width, height)
            };
            let opaque = BufferRect {
                x: 20,
                y: 20,
                width: 60,
                height: 40,
            };
            let node = stage.surface(
                Rect::new(3.0, 5.0, width, height),
                1,
                noise(size, 3, opaque),
            );
            stage.batch.set_buffer_transform(node, transform);
            assert_matches(
                &mut stage,
                &mut renderer,
                &format!("{width} by {height}, {transform:?}"),
            );
        }
    }
}

#[test]
fn a_buffer_drawn_larger_is_filtered_and_never_past_its_source() {
    let mut renderer = renderer(&[BlendFormat::Unorm8]);
    let size = (32, 20);
    for (source, width, height) in [
        (None, 48.0, 30.0),
        // Larger on one axis, smaller on the other.
        (None, 48.0, 15.0),
        (Some((4.0, 3.0, 16.0, 10.0)), 40.0, 25.0),
        (Some((4.25, 3.5, 7.75, 2.25)), 90.0, 60.0),
        // Less than a texel, inside one, then up to the edge of another.
        (Some((9.25, 9.5, 0.5, 0.25)), 20.0, 20.0),
        (Some((2.186, 0.0, 0.814, 1.0)), 21.0, 2.0),
        // As large, off the texels.
        (Some((4.5, 3.25, 16.0, 10.0)), 16.0, 10.0),
    ] {
        for transform in [Transform::Normal, Transform::Rotate90, Transform::Flipped] {
            let mut stage = Stage::new((100, 100), 120);
            let buffer = noise(size, 11, all(size));
            let node = stage.surface(Rect::new(2.0, 3.0, width, height), 1, buffer);
            let source = source.map(|(x, y, w, h)| BufferSourceRect { x, y, w, h });
            stage.batch.set_source(node, source);
            stage.batch.set_buffer_transform(node, transform);
            assert_matches(
                &mut stage,
                &mut renderer,
                &format!("{source:?}, {transform:?}"),
            );
        }
    }
    // A white source in a black buffer stays white to its edges: nothing past it is read.
    let mut stage = Stage::new((64, 64), 120);
    let white = |x: u32, y: u32| (4..12).contains(&x) && (4..12).contains(&y);
    let buffer = Buffer::of((16, 16), |x, y| {
        let level = if white(x, y) { 255 } else { 0 };
        [level, level, level, 255]
    });
    let node = stage.surface(Rect::new(0.0, 0.0, 64.0, 64.0), 1, buffer);
    let source = BufferSourceRect {
        x: 4.0,
        y: 4.0,
        w: 8.0,
        h: 8.0,
    };
    stage.batch.set_source(node, Some(source));
    let image = stage.draw(&mut renderer);
    assert!(image.pixels.iter().all(|&pixel| pixel == [255; 4]));
}

/// Drawn smaller, texels far along a wide buffer are weighted as near ones are: the shader reads
/// each by its number, where a sampler's place loses its fractions past 8,000 texels.
#[test]
fn a_buffer_of_12000_texels_is_averaged_exactly_at_its_far_end() {
    let mut renderer = renderer(&[BlendFormat::Unorm8]);
    let size = (12_000, 2);
    // Pairs of columns, white then black: at a half, each pixel is one or the other, whole.
    let buffer = Buffer::of(size, |x, _| {
        let level = if x / 2 % 2 == 0 { 255 } else { 0 };
        [level, level, level, 255]
    });
    let mut stage = Stage::new((6_000, 1), 120);
    stage.surface(Rect::new(0.0, 0.0, 6_000.0, 1.0), 1, buffer);
    let image = stage.draw(&mut renderer);
    for (x, pixel) in image.pixels.iter().enumerate() {
        let level = if x % 2 == 0 { 255 } else { 0 };
        assert_eq!(*pixel, [level, level, level, 255], "at {x}");
    }
}

#[test]
fn each_format_shows_its_own_colours_and_one_without_alpha_is_opaque() {
    let mut renderer = renderer(&[BlendFormat::Unorm8, BlendFormat::Unorm10]);
    for (format, opaque) in [
        (DrmFourcc::Argb8888, false),
        (DrmFourcc::Xrgb8888, true),
        (DrmFourcc::Abgr8888, false),
        (DrmFourcc::Xbgr8888, true),
    ] {
        let mut stage = Stage::new((8, 8), 120);
        let mut buffer = Buffer::of((8, 8), |x, _| [10, 20, 30, if x < 4 { 0 } else { 255 }]);
        buffer.format = format;
        stage.fill(Rect::new(0.0, 0.0, 8.0, 8.0), crate::common::RED);
        stage.surface(Rect::new(0.0, 0.0, 8.0, 8.0), 1, buffer);
        let image = stage.draw(&mut renderer);
        assert_eq!(image.at(5, 5), [10, 20, 30, 255], "{format:?}");
        let through = if opaque { 10 } else { 255 };
        assert_eq!(image.at(2, 2), [through, 20, 30, 255], "{format:?}");
    }
    for (format, alpha) in [
        (DrmFourcc::Argb2101010, 3),
        // Its two bits mean nothing.
        (DrmFourcc::Xrgb2101010, 0),
        (DrmFourcc::Abgr2101010, 3),
        (DrmFourcc::Xbgr2101010, 0),
    ] {
        let mut stage = Stage::with((8, 8), 120, Transform::Normal, BlendFormat::Unorm10);
        let mut buffer = Buffer::of((8, 8), |x, y| [1023 - x as u16, 513, y as u16, alpha]);
        buffer.format = format;
        stage.fill(Rect::new(0.0, 0.0, 8.0, 8.0), crate::common::RED);
        stage.surface(Rect::new(0.0, 0.0, 8.0, 8.0), 1, buffer);
        let image = stage.draw(&mut renderer);
        assert_eq!(image.at(5, 6), [1018, 513, 6, 3], "{format:?}");
    }
}

/// Draws the stage and compares it with the model of its list.
fn assert_matches(stage: &mut Stage, renderer: &mut yuna_render::Renderer, what: &str) {
    let list = stage.latch().expect("a list");
    let mut canvas = renderer
        .canvas(list.size(), BlendFormat::Unorm8, 1)
        .expect("a canvas");
    let (_, image) = crate::common::draw(renderer, &mut canvas, &list, &mut stage.buffers);
    if let Some(difference) = image.departs_from(&list, &stage.buffers) {
        panic!("{what}: {difference}");
    }
    crate::common::assert_valid();
}
