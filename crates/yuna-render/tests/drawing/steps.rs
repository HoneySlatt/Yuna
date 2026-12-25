//! The view's final steps, in their fixed order, against a plain model of them, and those the
//! renderer does not have yet, refused.

use yuna_colour::description::TransferFunction;
use yuna_colour::steps::{AffineFilter, BlendFormat, ChannelGains, FinalSteps, Gain, ProfileId};
use yuna_render::RenderError;
use yuna_types::{Rect, Transform};

use crate::common::{Buffer, RED, Stage, all, assert_valid, draw, noise, renderer};

/// `steps` on a colour of the blended image, encoded in gamma 2.2: night light, the filter on
/// light, then dimming.
fn stepped(steps: &FinalSteps, colour: [f64; 3]) -> [f64; 3] {
    let gains = steps.night_light.map_or([1.0; 3], |gains| gains.get());
    let mut colour = [0, 1, 2].map(|channel| colour[channel] * f64::from(gains[channel]));
    if let Some(filter) = steps.filter {
        let light = colour.map(|value| value.powf(2.2));
        colour = filter.rows().map(|row| {
            let [red, green, blue, constant] = row.map(f64::from);
            let sum = red * light[0] + green * light[1] + blue * light[2] + constant;
            sum.clamp(0.0, 1.0).powf(1.0 / 2.2)
        });
    }
    colour.map(|value| value * steps.dimming.map_or(1.0, |gain| f64::from(gain.get())))
}

#[test]
fn the_final_steps_apply_in_their_order() {
    let mut renderer = renderer(&[BlendFormat::Unorm8, BlendFormat::Unorm10]);
    let night_light = ChannelGains::new([1.0, 0.75, 0.5]);
    let greys = AffineFilter::new([[0.2126, 0.7152, 0.0722, 0.0]; 3]);
    let dimming = Gain::new(0.6);
    let none = FinalSteps::NONE;
    for steps in [
        FinalSteps {
            night_light,
            ..none
        },
        FinalSteps { dimming, ..none },
        FinalSteps {
            filter: greys,
            ..none
        },
        FinalSteps {
            filter: Some(AffineFilter::INVERSION),
            ..none
        },
        // The encoding Yuna blends in: nothing more to do.
        FinalSteps {
            encoding: Some(TransferFunction::Gamma22),
            ..none
        },
        FinalSteps {
            night_light,
            filter: Some(AffineFilter::INVERSION),
            dimming,
            ..none
        },
    ] {
        for (format, output) in [
            (BlendFormat::Unorm8, BlendFormat::Unorm8),
            (BlendFormat::Unorm10, BlendFormat::Unorm10),
            (BlendFormat::Unorm10, BlendFormat::Unorm8),
        ] {
            let size = (48, 40);
            let mut stage = Stage::with(size, 120, Transform::Normal, format);
            let buffer: Buffer = noise(size, 21, all(size));
            stage.surface(Rect::new(0.0, 0.0, 48.0, 40.0), 1, buffer);
            stage.configure(|config| config.steps = steps);
            let list = stage.latch().expect("a list");
            let mut canvas = renderer.canvas(size, output, 1).expect("a canvas");
            let (_, image) = draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
            let buffer = &stage.buffers.held[&stage.name(1)];
            for y in 0..size.1 {
                for x in 0..size.0 {
                    let [red, green, blue, _] =
                        buffer.at(x, y).map(|level| f64::from(level) / 255.0);
                    let expected = stepped(&steps, [red, green, blue]);
                    let drawn = image.at(x, y);
                    for (drawn, expected) in drawn.iter().zip(expected) {
                        // The dither's half level each way and the half it rounds, and for 8 bits
                        // blended in 10 or the filter's steep start, a level more.
                        let far = (f64::from(*drawn) - expected * image.highest).abs();
                        assert!(
                            far <= 2.0,
                            "at ({x}, {y}): {drawn}, not {expected}, {steps:?}"
                        );
                    }
                }
            }
        }
    }
    assert_valid();
}

/// A step that changes nothing leaves every code as it was: the dither moves no value that is one.
#[test]
fn a_last_pass_with_nothing_to_change_keeps_each_code() {
    let mut renderer = renderer(&[BlendFormat::Unorm8]);
    let size = (64, 64);
    let mut stage = Stage::new(size, 120);
    let buffer = noise(size, 8, all(size));
    stage.surface(Rect::new(0.0, 0.0, 64.0, 64.0), 1, buffer.clone());
    stage.configure(|config| config.steps.dimming = Gain::new(1.0));
    let image = stage.draw(&mut renderer);
    assert_eq!(image.pixels, buffer.pixels);
}

#[test]
fn the_steps_of_stage_5_are_refused_and_the_next_frame_is_whole() {
    let mut renderer = renderer(&[BlendFormat::Unorm8]);
    assert_eq!(
        yuna_render::Renderer::open(
            crate::common::vulkan(),
            &crate::common::vulkan().devices().expect("devices")[0],
            &[BlendFormat::Float16],
            yuna_render::QueuePriority::Normal,
        )
        .err(),
        Some(RenderError::Unsupported("16-bit floats"))
    );
    let mut stage = Stage::new((20, 20), 120);
    let mut canvas = renderer
        .canvas((20, 20), BlendFormat::Unorm8, 1)
        .expect("a canvas");
    let fill = stage.fill(Rect::new(0.0, 0.0, 10.0, 10.0), RED);
    for steps in [
        FinalSteps {
            display_profile: Some(ProfileId(1)),
            ..FinalSteps::NONE
        },
        FinalSteps {
            encoding: Some(TransferFunction::St2084Pq),
            ..FinalSteps::NONE
        },
    ] {
        stage.configure(|config| config.steps = steps);
        let list = stage.latch().expect("a list");
        let refused = renderer.draw(&list, &mut canvas, &mut stage.buffers);
        assert!(
            matches!(refused, Err(RenderError::Unsupported(_))),
            "{refused:?}"
        );
        stage.give_back(list);
    }
    stage.configure(|config| config.steps = FinalSteps::NONE);
    stage.place(fill, Rect::new(5.0, 5.0, 10.0, 10.0));
    let list = stage.latch().expect("a list");
    let (_, image) = draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
    assert_eq!(image.departs_from(&list, &stage.buffers), None);
    assert_valid();
}
