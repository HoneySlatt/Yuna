//! What a canvas and its frames remember: which image comes next, what a frame that lacked a buffer
//! or was never drawn leaves to the next, whose lists and whose frames they are.

use yuna_colour::steps::{BlendFormat, Gain};
use yuna_render::{Canvas, RenderError, Renderer};
use yuna_scene::{Owner, RenderList, ZOrder};
use yuna_types::{BufferRect, ClientId, Rect};

use crate::common::{PATIENCE, RED, Stage, all, assert_valid, draw, noise, renderer};

const SIZE: (u32, u32) = (64, 48);
const FORMAT: BlendFormat = BlendFormat::Unorm8;

/// `list` drawn into `canvas`, against the same list drawn whole into a canvas of its own.
fn against_the_whole(
    renderer: &mut Renderer,
    canvas: &mut Canvas,
    list: &RenderList,
    stage: &mut Stage,
) -> Option<String> {
    let (_, shown) = draw(renderer, canvas, list, &mut stage.buffers);
    let mut fresh = renderer.canvas(list.size(), FORMAT, 1).expect("a canvas");
    let (_, whole) = draw(renderer, &mut fresh, list, &mut stage.buffers);
    shown.differs(&whole)
}

/// The image drawn the longest ago is the next, though the canvas forgot what each holds: the last
/// one may be on screen.
#[test]
fn an_invalidated_canvas_still_draws_into_its_images_in_turn() {
    let mut renderer = renderer(&[FORMAT]);
    let mut stage = Stage::new(SIZE, 120);
    stage.fill(Rect::new(4.0, 4.0, 8.0, 8.0), RED);
    let mut canvas = renderer.canvas(SIZE, FORMAT, 3).expect("a canvas");
    let list = stage.latch().expect("a list");
    let mut images = Vec::new();
    for _ in 0..6 {
        canvas.invalidate();
        let (frame, _) = draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
        images.push(frame.image);
    }
    assert_eq!(images, [0, 1, 2, 0, 1, 2]);
    assert_valid();
}

#[test]
fn the_times_of_a_canvas_of_another_renderer_are_refused() {
    let mut stage = Stage::new(SIZE, 120);
    stage.fill(Rect::new(4.0, 4.0, 8.0, 8.0), RED);
    let (mut one, mut other) = (renderer(&[FORMAT]), renderer(&[FORMAT]));
    let mut canvas = one.canvas(SIZE, FORMAT, 1).expect("a canvas");
    let mut others = other.canvas(SIZE, FORMAT, 1).expect("a canvas");
    let list = stage.latch().expect("a list");
    let (frame, _) = draw(&mut one, &mut canvas, &list, &mut stage.buffers);
    draw(&mut other, &mut others, &list, &mut stage.buffers);
    assert_eq!(other.gpu_times(&canvas, &frame), Err(RenderError::Foreign));
    assert_valid();
}

/// A frame that lacked a client's pixels leaves nothing stale, though the next one changes
/// something else alone.
#[test]
fn a_frame_after_one_that_lacked_a_buffer_is_the_frame_drawn_whole() {
    let mut renderer = renderer(&[FORMAT]);
    let mut stage = Stage::new(SIZE, 120);
    let half = (32, 48);
    let window = stage.surface(
        Rect::new(0.0, 0.0, 32.0, 48.0),
        1,
        noise(half, 1, all(half)),
    );
    let other = stage.fill(Rect::new(40.0, 4.0, 8.0, 8.0), RED);
    let mut canvas = renderer.canvas(SIZE, FORMAT, 1).expect("a canvas");
    let list = stage.latch().expect("a list");
    draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
    stage.give_back(list);

    stage.attach(window, 2, noise(half, 2, all(half)), &[all(half)]);
    let name = stage.name(2);
    stage.buffers.unreadable.push(name);
    let list = stage.latch().expect("a list");
    let (frame, _) = draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
    assert!(frame.missing > 0);
    stage.give_back(list);

    stage.buffers.unreadable.clear();
    stage.place(other, Rect::new(40.0, 30.0, 8.0, 8.0));
    let list = stage.latch().expect("a list");
    let differs = against_the_whole(&mut renderer, &mut canvas, &list, &mut stage);
    assert_eq!(differs, None);
    assert_valid();
}

/// Each canvas, so each output drawn into one, names the device it is on.
#[test]
fn a_canvas_is_on_its_renderers_device() {
    let renderer = renderer(&[FORMAT]);
    let canvas = renderer.canvas(SIZE, FORMAT, 1).expect("a canvas");
    assert_eq!(canvas.device(), renderer.device());
}

/// A canvas given a list of another view of the scene draws it whole.
#[test]
fn a_list_of_another_view_is_drawn_whole() {
    let mut renderer = renderer(&[FORMAT]);
    let mut stage = Stage::new(SIZE, 120);
    stage.fill(Rect::new(4.0, 4.0, 8.0, 8.0), RED);
    let moved = stage.fill(Rect::new(40.0, 4.0, 8.0, 8.0), RED);
    let mut canvas = renderer.canvas(SIZE, FORMAT, 1).expect("a canvas");
    // The other view, 20 units to the right, latched once ahead: its next list is damaged in part.
    let here = stage.view;
    let mut config = stage.config;
    config.origin.x = 20.0;
    let there = stage.scene.add_view(config).expect("a view");
    stage.view = there;
    let ahead = stage.latch().expect("a list");
    stage.give_back(ahead);
    stage.view = here;
    let list = stage.latch().expect("a list");
    draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
    stage.give_back(list);

    stage.place(moved, Rect::new(40.0, 30.0, 8.0, 8.0));
    stage.view = there;
    let list = stage.latch().expect("a list");
    let differs = against_the_whole(&mut renderer, &mut canvas, &list, &mut stage);
    assert_eq!(differs, None);
    assert_valid();
}

/// A list refused because every image is being drawn leaves nothing stale: the next one draws what
/// it changed.
#[test]
fn what_a_list_refused_as_busy_changed_is_drawn_by_the_next() {
    let mut renderer = renderer(&[FORMAT]);
    let (size, large) = ((640, 400), (1_280, 800));
    let mut stage = Stage::new(size, 120);
    stage.configure(|config| config.frames_in_flight = 2);
    stage.surface(
        Rect::new(0.0, 0.0, 640.0, 400.0),
        1,
        noise(large, 1, all(large)),
    );
    let left = stage.fill(Rect::new(4.0, 4.0, 8.0, 8.0), RED);
    let right = stage.fill(Rect::new(340.0, 4.0, 8.0, 8.0), RED);
    let mut canvas = renderer.canvas(size, FORMAT, 1).expect("a canvas");
    let mut refused = 0;
    for turn in 0..20 {
        let y = 14.0 + f64::from(turn) * 10.0;
        // Drawn whole, so that the next list finds it still being drawn.
        canvas.invalidate();
        stage.place(left, Rect::new(4.0, y, 8.0, 8.0));
        let first = stage.latch().expect("a list");
        let frame = renderer
            .draw(&first, &mut canvas, &mut stage.buffers)
            .expect("a frame");
        stage.place(left, Rect::new(200.0, y, 8.0, 8.0));
        let second = stage.latch().expect("a list");
        let busy = match renderer.draw(&second, &mut canvas, &mut stage.buffers) {
            Ok(frame) => {
                renderer.wait(&frame, PATIENCE).expect("the frame done");
                false
            }
            Err(error) => {
                assert_eq!(error, RenderError::Busy);
                true
            }
        };
        stage.give_back(second);
        renderer.wait(&frame, PATIENCE).expect("the frame done");
        stage.give_back(first);
        if busy {
            refused += 1;
            stage.place(right, Rect::new(340.0, y, 8.0, 8.0));
            let third = stage.latch().expect("a list");
            let differs = against_the_whole(&mut renderer, &mut canvas, &third, &mut stage);
            assert_eq!(differs, None, "turn {turn}");
            stage.give_back(third);
        }
    }
    assert!(refused > 0, "no list found every image being drawn");
    assert_valid();
}

/// A window and its snapshot show one buffer at two of its commits, neither copied yet: the one
/// copy holds what both changed.
#[test]
fn a_buffer_shown_at_two_generations_is_copied_for_both() {
    let mut renderer = renderer(&[FORMAT]);
    let mut stage = Stage::new(SIZE, 120);
    stage.scene.set_snapshot_budget(1 << 30);
    let client = Owner::Client(ClientId(1));
    let half = (32, 48);
    let window = stage.scene.new_node_id(client);
    let surface = stage.scene.new_node_id(client);
    stage
        .batch
        .create_group(window, Some(stage.root), ZOrder::Top);
    stage.place(window, Rect::new(0.0, 0.0, 32.0, 48.0));
    stage
        .batch
        .create_surface(surface, Some(window), ZOrder::Top);
    stage.place(surface, Rect::new(0.0, 0.0, 32.0, 48.0));
    stage.attach(surface, 1, noise(half, 1, all(half)), &[]);
    let mut canvas = renderer.canvas(SIZE, FORMAT, 1).expect("a canvas");
    let list = stage.latch().expect("a list");
    draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
    stage.give_back(list);

    let rows = |y| BufferRect {
        x: 0,
        y,
        width: 32,
        height: 24,
    };
    for (seed, z) in [(7, ZOrder::Top), (9, ZOrder::At(0))] {
        // The top half changes and a snapshot keeps it; then the bottom half changes.
        stage.attach(surface, 1, noise(half, seed, all(half)), &[rows(0)]);
        let snapshot = stage.scene.new_node_id(client);
        stage
            .batch
            .create_snapshot(snapshot, Some(stage.root), z, window);
        stage.place(snapshot, Rect::new(32.0, 0.0, 32.0, 48.0));
        // Never drawn, as a list the canvas refuses: the texture stays a commit behind.
        let refused = stage.latch().expect("a list");
        stage.give_back(refused);
        canvas.invalidate();
        stage.attach(surface, 1, noise(half, seed, all(half)), &[rows(24)]);
        let list = stage.latch().expect("a list");
        let (_, shown) = draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
        // Against a renderer that never held the buffer.
        let mut other = crate::common::renderer(&[FORMAT]);
        let mut fresh = other.canvas(SIZE, FORMAT, 1).expect("a canvas");
        let (_, whole) = draw(&mut other, &mut fresh, &list, &mut stage.buffers);
        assert_eq!(shown.differs(&whole), None, "the snapshot at {z:?}");
        stage.give_back(list);
        stage.batch.destroy(snapshot);
    }
    assert_valid();
}

/// A list never given to the canvas leaves nothing stale: the next one draws what it changed.
#[test]
fn what_a_list_never_drawn_changed_is_drawn_by_the_next() {
    let mut renderer = renderer(&[FORMAT]);
    let mut stage = Stage::new(SIZE, 120);
    let moved = stage.fill(Rect::new(4.0, 4.0, 8.0, 8.0), RED);
    let other = stage.fill(Rect::new(40.0, 4.0, 8.0, 8.0), RED);
    let mut canvas = renderer.canvas(SIZE, FORMAT, 1).expect("a canvas");
    let list = stage.latch().expect("a list");
    draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
    stage.give_back(list);

    stage.place(moved, Rect::new(4.0, 30.0, 8.0, 8.0));
    let skipped = stage.latch().expect("a list");
    stage.give_back(skipped);
    stage.place(other, Rect::new(40.0, 30.0, 8.0, 8.0));
    let list = stage.latch().expect("a list");
    let differs = against_the_whole(&mut renderer, &mut canvas, &list, &mut stage);
    assert_eq!(differs, None);
    assert_valid();
}

/// Two scenes name their views alike: a canvas given the other's list draws it whole.
#[test]
fn a_list_of_another_scene_is_drawn_whole() {
    let mut renderer = renderer(&[FORMAT]);
    let mut canvas = renderer.canvas(SIZE, FORMAT, 1).expect("a canvas");
    let stages = [4.0, 24.0].map(|x| {
        let mut stage = Stage::new(SIZE, 120);
        stage.fill(Rect::new(x, 4.0, 8.0, 8.0), RED);
        let moved = stage.fill(Rect::new(40.0, 4.0, 8.0, 8.0), RED);
        let first = stage.latch().expect("a list");
        (stage, moved, first)
    });
    let [(mut one, _, first), (mut other, moved, others)] = stages;
    assert_eq!(first.view(), others.view());
    draw(&mut renderer, &mut canvas, &first, &mut one.buffers);
    one.give_back(first);
    other.give_back(others);
    other.place(moved, Rect::new(40.0, 30.0, 8.0, 8.0));
    let second = other.latch().expect("a list");
    let differs = against_the_whole(&mut renderer, &mut canvas, &second, &mut other);
    assert_eq!(differs, None);
    assert_valid();
}

/// The intermediate image, as large as the canvas's, goes once no step needs it.
#[test]
fn the_intermediate_image_goes_with_the_final_steps() {
    let mut renderer = renderer(&[FORMAT]);
    let mut stage = Stage::new(SIZE, 120);
    stage.fill(Rect::new(4.0, 4.0, 8.0, 8.0), RED);
    let mut canvas = renderer.canvas(SIZE, FORMAT, 1).expect("a canvas");
    let plain = renderer.memory().targets;
    let mut held = Vec::new();
    for dimming in [Gain::new(0.5), None] {
        stage.configure(|config| config.steps.dimming = dimming);
        let list = stage.latch().expect("a list");
        draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
        stage.give_back(list);
        held.push(renderer.memory().targets);
    }
    assert!(held[0] > plain, "{held:?}");
    assert_eq!(held[1], plain);
    assert_valid();
}
