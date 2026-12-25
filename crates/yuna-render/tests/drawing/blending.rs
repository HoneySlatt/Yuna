//! How entries join what is behind them: opacity, rounded corners, opaque pieces and black, in 8
//! bits and in 10, what a ramp keeps of its codes (ADR-0213), and the targets refused.

use drm_fourcc::DrmFourcc;
use yuna_colour::description::{NamedPrimaries, TransferFunction};
use yuna_colour::steps::{BlendFormat, BlendTarget, FinalSteps, Gain};
use yuna_render::RenderError;
use yuna_scene::Colour;
use yuna_types::{BufferRect, Rect, Transform};

use crate::common::{Buffer, Image, RED, Stage, assert_valid, draw, noise, renderer};

#[test]
fn a_fill_keeps_its_colour_and_the_rest_is_black() {
    let mut renderer = renderer(&[BlendFormat::Unorm8]);
    let mut stage = Stage::new((20, 10), 120);
    let colour = |level: u8| f32::from(level) / 255.0;
    stage.fill(
        Rect::new(5.0, 2.0, 10.0, 5.0),
        Colour {
            red: colour(10),
            green: colour(130),
            blue: colour(251),
            alpha: 1.0,
        },
    );
    let image = stage.draw(&mut renderer);
    for y in 0..10 {
        for x in 0..20 {
            let inside = (5..15).contains(&x) && (2..7).contains(&y);
            let expected = if inside {
                [10, 130, 251, 255]
            } else {
                [0, 0, 0, 255]
            };
            assert_eq!(image.at(x, y), expected, "at ({x}, {y})");
        }
    }
}

#[test]
fn translucent_entries_and_rounded_corners_are_blended_as_the_list_says() {
    for format in [BlendFormat::Unorm8, BlendFormat::Unorm10] {
        let mut renderer = renderer(&[format]);
        let mut stage = Stage::with((80, 60), 120, Transform::Normal, format);
        stage.fill(Rect::new(0.0, 0.0, 80.0, 30.0), RED);
        let translucent = Colour {
            red: 0.2,
            green: 0.9,
            blue: 0.4,
            alpha: 0.35,
        };
        let fill = stage.fill(Rect::new(10.0, 10.0, 50.0, 40.0), translucent);
        stage.batch.set_corner_radius(fill, 12.5);
        let nothing = BufferRect {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        };
        let surface = stage.surface(
            Rect::new(30.0, 5.0, 40.0, 50.0),
            1,
            noise((40, 50), 5, nothing),
        );
        stage.batch.set_corner_radius(surface, 9.0);
        stage.batch.set_opacity(surface, 0.6);
        // Rounded by about a pixel: the corner's own pixel alone is seen through.
        for (at, radius) in [(2.0, 0.6), (6.0, 1.0), (10.0, 1.4)] {
            let small = stage.fill(Rect::new(2.0, 50.0 - at, 5.0, 3.0), RED);
            stage.batch.set_corner_radius(small, radius);
        }
        let list = stage.latch().expect("a list");
        let mut canvas = renderer.canvas((80, 60), format, 1).expect("a canvas");
        let (_, image) = draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
        assert_eq!(image.departs_from(&list, &stage.buffers), None);
        // The very corner of a rounded entry shows none of it.
        assert_eq!(
            image.at(69, 54),
            [
                0,
                0,
                0,
                if format == BlendFormat::Unorm8 {
                    255
                } else {
                    3
                }
            ]
        );
    }
    assert_valid();
}

/// A window whose buffer holds its translucent shadow, its content told opaque: at a fractional
/// scale, the content's outermost pixels mix in the shadow's texels. What lies behind the opaque
/// pieces is no part of the damage: it must not show there, or it would stay when it changed.
#[test]
fn nothing_behind_an_opaque_content_shows_at_its_edges() {
    let mut renderer = renderer(&[BlendFormat::Unorm8]);
    for scale in [150, 180] {
        let mut images = Vec::new();
        for behind in [
            RED,
            Colour {
                red: 0.0,
                blue: 1.0,
                ..RED
            },
        ] {
            let mut stage = Stage::new((90, 90), scale);
            stage.fill(Rect::new(0.0, 0.0, 80.0, 80.0), behind);
            // 41 units of content within 7 of a shadow of alpha 40, shown at the scale the client
            // did not draw for.
            let size = (55, 55);
            let content = 7..48;
            let shadowed = Buffer::of(size, |x, y| {
                if content.contains(&x) && content.contains(&y) {
                    [90, 200, 60, 255]
                } else {
                    [0, 0, 0, 40]
                }
            });
            let node = stage.surface(Rect::new(3.3, 2.7, 55.0, 55.0), 1, shadowed);
            let said = Rect::new(7.0, 7.0, 41.0, 41.0);
            stage.batch.set_opaque_region(node, &[said]);
            let list = stage.latch().expect("a list");
            let mut canvas = renderer
                .canvas((90, 90), BlendFormat::Unorm8, 1)
                .expect("a canvas");
            let (_, image) = draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
            assert_eq!(image.departs_from(&list, &stage.buffers), None);
            images.push((list, image));
        }
        let [(list, one), (_, other)] = &images[..] else {
            panic!("two images");
        };
        let mut opaque = 0;
        for piece in list.opaque_pieces(1) {
            for y in piece.y..piece.y + piece.height {
                for x in piece.x..piece.x + piece.width {
                    assert_eq!(one.at(x, y), other.at(x, y), "at ({x}, {y})");
                    opaque += 1;
                }
            }
        }
        assert!(opaque > 1_000, "{opaque} opaque pixels");
    }
    assert_valid();
}

/// The bands of luminance the codes are counted in, by the highest of each, from black to white:
/// deep shadows, shadows, midtones, highlights.
const BANDS: [f64; 4] = [0.001, 0.02, 0.3, 1.0];

/// How many distinct reds `image` holds in each of [`BANDS`], a code `code` high being light
/// (`code` / highest)^2.2.
fn codes_by_band(codes: impl IntoIterator<Item = u16>, highest: f64) -> [usize; 4] {
    let mut held: Vec<u16> = codes.into_iter().collect();
    held.sort_unstable();
    held.dedup();
    let mut counts = [0; 4];
    for code in held {
        let light = (f64::from(code) / highest).powf(2.2);
        let band = BANDS.iter().position(|&most| light <= most).unwrap_or(3);
        counts[band] += 1;
    }
    counts
}

/// A grey ramp of every level of `format`, 8 or 10 bits, a level a column, `height` rows.
fn ramp(format: DrmFourcc, levels: u16, height: u32) -> Buffer {
    let opaque = if levels == 256 { 255 } else { 3 };
    let mut ramp = Buffer::of((u32::from(levels), height), |x, _| {
        [x as u16, x as u16, x as u16, opaque]
    });
    ramp.format = format;
    ramp
}

fn draw_ramp(source: Buffer, format: BlendFormat, output: BlendFormat, steps: FinalSteps) -> Image {
    let mut renderer = renderer(&[BlendFormat::Unorm8, BlendFormat::Unorm10]);
    let size = (source.width, source.height);
    let mut stage = Stage::with(size, 120, Transform::Normal, format);
    stage.configure(|config| config.steps = steps);
    let place = Rect::new(0.0, 0.0, f64::from(size.0), f64::from(size.1));
    stage.surface(place, 1, source);
    let list = stage.latch().expect("a list");
    let mut canvas = renderer.canvas(size, output, 1).expect("a canvas");
    let image = draw(&mut renderer, &mut canvas, &list, &mut stage.buffers).1;
    assert_valid();
    image
}

/// ADR-0213's test: a ramp keeps every code of its source in each band of luminance, dark ones
/// above all.
#[test]
fn a_ramp_keeps_every_code_of_its_source_in_each_band_of_luminance() {
    let (eight, ten) = (BlendFormat::Unorm8, BlendFormat::Unorm10);
    for (source, levels, format) in [
        (DrmFourcc::Xrgb8888, 256, eight),
        (DrmFourcc::Xrgb8888, 256, ten),
        (DrmFourcc::Xrgb2101010, 1024, ten),
    ] {
        let given = codes_by_band(0..levels, f64::from(levels - 1));
        assert!(given.iter().all(|&codes| codes >= 10), "{given:?}");
        let image = draw_ramp(ramp(source, levels, 1), format, format, FinalSteps::NONE);
        let kept = codes_by_band(image.pixels.iter().map(|pixel| pixel[0]), image.highest);
        assert_eq!(kept, given, "{source:?} in {format:?}");
        // In order, each its own: no two levels meet.
        assert!(image.pixels.windows(2).all(|pair| pair[0][0] < pair[1][0]));
    }
}

/// A last pass that lowers the levels, dimming here, has fewer codes for them than there are
/// levels: its dither keeps each level's own mean over 8 by 8 pixels, in every band, where
/// rounding alone would make steps of several.
#[test]
fn a_dimmed_ramp_keeps_every_level_of_its_source_in_its_mean() {
    let (eight, ten) = (BlendFormat::Unorm8, BlendFormat::Unorm10);
    for (levels, source, format, output, gain) in [
        (256u16, DrmFourcc::Xrgb8888, eight, eight, 0.3f32),
        (1024, DrmFourcc::Xrgb2101010, ten, ten, 0.3),
        (1024, DrmFourcc::Xrgb2101010, ten, eight, 1.0),
    ] {
        // Each level 8 pixels wide, 8 rows.
        let narrow = ramp(source, levels, 1);
        let mut wide = Buffer::of((8 * u32::from(levels), 8), |x, _| narrow.at(x / 8, 0));
        wide.format = source;
        let steps = FinalSteps {
            dimming: Gain::new(gain),
            ..FinalSteps::NONE
        };
        let image = draw_ramp(wide, format, output, steps);
        let mean = |level: u32| {
            let sum: u32 = (0..8)
                .flat_map(|y| (0..8).map(move |x| (8 * level + x, y)))
                .map(|(x, y)| u32::from(image.at(x, y)[0]))
                .sum();
            f64::from(sum) / 64.0
        };
        let means: Vec<f64> = (0..u32::from(levels)).map(mean).collect();
        for (level, mean) in means.iter().enumerate() {
            let exact = level as f64 / f64::from(levels - 1) * f64::from(gain) * image.highest;
            assert!(
                (mean - exact).abs() <= 1.0 / 64.0 + 1e-3,
                "level {level} of {levels}: {mean}, not {exact}"
            );
        }
        assert!(
            means.windows(2).all(|pair| pair[0] < pair[1]),
            "{levels} levels at {gain}"
        );
    }
}

#[test]
fn a_view_blended_in_other_colours_than_srgbs_in_gamma_2_2_is_refused() {
    let mut renderer = renderer(&[BlendFormat::Unorm8]);
    let format = BlendFormat::Unorm8;
    let sdr = BlendTarget::sdr(format);
    let (primaries, curve, white) = (sdr.primaries(), sdr.curve(), sdr.white());
    let wide = NamedPrimaries::Bt2020.chromaticities();
    for (primaries, curve, white) in [
        (primaries, TransferFunction::St2084Pq, white),
        (wide, curve, white),
        (primaries, curve, 203),
    ] {
        let mut stage = Stage::new((8, 8), 120);
        let target = BlendTarget::new(primaries, curve, white, format, 8).expect("a target");
        stage.configure(|config| config.target = target);
        stage.fill(Rect::new(0.0, 0.0, 8.0, 8.0), Colour { green: 1.0, ..RED });
        let list = stage.latch().expect("a list");
        let mut canvas = renderer.canvas((8, 8), format, 1).expect("a canvas");
        let refused = renderer.draw(&list, &mut canvas, &mut stage.buffers);
        assert!(
            matches!(refused, Err(RenderError::Unsupported(_))),
            "{refused:?}"
        );
        stage.give_back(list);
    }
}
