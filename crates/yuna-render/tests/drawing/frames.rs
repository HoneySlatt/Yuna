//! A frame's life: what is copied for it, the images it takes, the memory it holds, and what it is
//! refused for.

use std::time::Duration;

use yuna_colour::steps::BlendFormat;
use yuna_render::{CANVAS_IMAGES, QueuePriority, RenderError, Renderer};
use yuna_scene::Owner;
use yuna_types::{BufferRect, ClientId, DeviceId, PixelRect, Rect};

use crate::common::{
    Buffers, PATIENCE, RED, Stage, all, assert_valid, draw, noise, read, renderer, renderer_of,
};

const SIZE: (u32, u32) = (64, 48);
const FORMAT: BlendFormat = BlendFormat::Unorm8;

fn place() -> Rect {
    Rect::new(0.0, 0.0, f64::from(SIZE.0), f64::from(SIZE.1))
}

/// A renderer in 8 bits, and a stage whose view a surface covers, its buffer named 1.
fn covered() -> (Renderer, Stage, yuna_scene::NodeId) {
    let mut stage = Stage::new(SIZE, 120);
    let node = stage.surface(place(), 1, noise(SIZE, 1, all(SIZE)));
    (renderer(&[FORMAT]), stage, node)
}

#[test]
fn only_what_changed_of_a_buffer_is_copied() {
    let (mut renderer, mut stage, node) = covered();
    let mut canvas = renderer.canvas(SIZE, FORMAT, 2).expect("a canvas");
    let list = stage.latch().expect("a list");
    draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
    assert_eq!(stage.buffers.copied, [(stage.name(1), all(SIZE))]);
    stage.give_back(list);
    // A part changes, twice: each frame copies its own part once, for both images.
    for (seed, x) in [(2, 10), (3, 30)] {
        let changed = BufferRect {
            x,
            y: 5,
            width: 7,
            height: 9,
        };
        let mut buffer = stage.buffers.held[&stage.name(1)].clone();
        let new = noise(SIZE, seed, all(SIZE));
        for y in 5..14 {
            for x in x..x + 7 {
                buffer.pixels[(y * SIZE.0 + x) as usize] = new.at(x, y);
            }
        }
        stage.buffers.copied.clear();
        stage.attach(node, 1, buffer.clone(), &[changed]);
        let list = stage.latch().expect("a list");
        let (_, image) = draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
        assert_eq!(stage.buffers.copied, [(stage.name(1), changed)]);
        assert_eq!(image.pixels, buffer.pixels);
        stage.give_back(list);
    }
    // Nothing of a buffer changed: nothing is copied.
    stage.buffers.copied.clear();
    stage.batch.set_opacity(node, 0.5);
    let list = stage.latch().expect("a list");
    draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
    assert_eq!(stage.buffers.copied, []);
    assert_valid();
}

/// What an opaque entry hides costs nothing: it is not drawn, nor its buffer copied, until it
/// shows.
#[test]
fn a_hidden_buffer_is_not_copied_before_it_shows() {
    let (mut renderer, mut stage, _) = covered();
    let front = stage.fill(place(), RED);
    let mut canvas = renderer.canvas(SIZE, FORMAT, 1).expect("a canvas");
    let list = stage.latch().expect("a list");
    draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
    assert_eq!(stage.buffers.copied, []);
    assert_eq!(renderer.memory().textures, 0);
    stage.give_back(list);
    stage.place(front, Rect::new(0.0, 0.0, 64.0, 20.0));
    let list = stage.latch().expect("a list");
    let (_, image) = draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
    assert_eq!(stage.buffers.copied, [(stage.name(1), all(SIZE))]);
    assert_eq!(image.departs_from(&list, &stage.buffers), None);
    assert_valid();
}

#[test]
fn a_buffer_that_cannot_be_read_is_black_then_drawn_once_it_can() {
    let (mut renderer, mut stage, node) = covered();
    stage
        .batch
        .set_opaque_region(node, &[Rect::new(0.0, 0.0, 32.0, 48.0)]);
    let mut canvas = renderer.canvas(SIZE, FORMAT, 1).expect("a canvas");
    let id = stage.name(1);
    stage.buffers.unreadable.push(id);
    let list = stage.latch().expect("a list");
    let (frame, image) = draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
    // Its opaque part and the rest are two draws.
    assert_eq!(frame.missing, 2);
    assert!(image.pixels.iter().all(|&pixel| pixel == [0, 0, 0, 255]));
    // The same list once more: the canvas took nothing of the last for good.
    stage.buffers.unreadable.clear();
    let (frame, image) = draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
    assert_eq!(frame.missing, 0);
    assert_eq!(image.departs_from(&list, &stage.buffers), None);
    // A buffer its client destroyed, unknown to the caller.
    renderer.forget(id);
    canvas.invalidate();
    let (frame, _) = draw(&mut renderer, &mut canvas, &list, &mut Buffers::default());
    assert_eq!(frame.missing, 2);
    assert_valid();
}

#[test]
fn a_canvas_draws_into_its_images_in_turn_and_never_into_one_in_use() {
    let (mut renderer, mut stage, _) = covered();
    let mut canvas = renderer.canvas(SIZE, FORMAT, 3).expect("a canvas");
    let list = stage.latch().expect("a list");
    let mut images = Vec::new();
    for _ in 0..6 {
        let frame = draw(&mut renderer, &mut canvas, &list, &mut stage.buffers).0;
        images.push(frame.image);
    }
    assert_eq!(images[..3], images[3..]);
    images.truncate(3);
    images.sort_unstable();
    assert_eq!(images, [0, 1, 2]);
    // Frames asked for faster than they are drawn: refused, never drawn into an image in use, and
    // the next one asked for once the GPU is done is right.
    let mut last = None;
    for _ in 0..50 {
        match renderer.draw(&list, &mut canvas, &mut stage.buffers) {
            Ok(frame) => last = Some(frame),
            Err(error) => assert_eq!(error, RenderError::Busy),
        }
    }
    let last = last.expect("one frame at least");
    renderer.wait(&last, PATIENCE).expect("the last frame");
    assert_eq!(renderer.is_done(&last), Ok(true));
    let image = read(&mut renderer, &mut canvas, &last);
    assert_eq!(image.departs_from(&list, &stage.buffers), None);
    assert_valid();
}

#[test]
fn what_a_frame_is_refused_for() {
    let (mut one, mut stage, _) = covered();
    let mut other = renderer(&[FORMAT]);
    let list = stage.latch().expect("a list");
    let mut canvas = one.canvas(SIZE, FORMAT, 1).expect("a canvas");
    let buffers = &mut stage.buffers;
    assert_eq!(
        other.draw(&list, &mut canvas, buffers),
        Err(RenderError::Foreign)
    );
    let mut small = one.canvas((8, 8), FORMAT, 1).expect("a canvas");
    assert_eq!(
        one.draw(&list, &mut small, buffers),
        Err(RenderError::WrongSize {
            list: SIZE,
            canvas: (8, 8)
        })
    );
    let ten = one.canvas(SIZE, BlendFormat::Unorm10, 1);
    let mut ten = ten.expect("a canvas of a format it has no pipelines for");
    assert!(matches!(
        one.draw(&list, &mut ten, buffers),
        Err(RenderError::Unsupported(_))
    ));
    let first = draw(&mut one, &mut canvas, &list, buffers).0;
    draw(&mut one, &mut canvas, &list, buffers);
    let whole = |width, height| PixelRect {
        x: 0,
        y: 0,
        width,
        height,
    };
    assert_eq!(
        one.read(&mut canvas, &first, whole(8, 8)),
        Err(RenderError::Redrawn)
    );
    assert!(matches!(
        one.read(&mut canvas, &first, whole(SIZE.0 + 1, 8)),
        Err(RenderError::BadSize { .. })
    ));
    for size in [
        (0, 8),
        (8, 0),
        (one.longest_side() + 1, 8),
        (u32::MAX, u32::MAX),
    ] {
        let refused = one.canvas(size, FORMAT, 1);
        assert!(
            matches!(refused, Err(RenderError::BadSize { .. })),
            "{size:?}: {refused:?}"
        );
    }
    assert_valid();
}

#[test]
fn its_memory_is_counted_by_owner_and_all_given_back() {
    let (mut renderer, mut stage, _) = covered();
    assert_eq!(renderer.memory().total(), 0);
    let pixels = u64::from(SIZE.0) * u64::from(SIZE.1) * 4;
    let canvas = renderer.canvas(SIZE, FORMAT, CANVAS_IMAGES);
    let mut canvas = canvas.expect("a canvas");
    assert!(renderer.memory().targets >= CANVAS_IMAGES as u64 * pixels);
    let list = stage.latch().expect("a list");
    draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
    let memory = renderer.memory();
    assert!(memory.textures >= pixels, "{memory:?}");
    assert!(memory.transfers >= pixels, "{memory:?}");
    assert_eq!(
        memory.total(),
        memory.textures + memory.targets + memory.transfers
    );
    assert_eq!(
        renderer.memory_of(Owner::Client(ClientId(1))),
        memory.textures
    );
    assert_eq!(renderer.memory_of(Owner::Client(ClientId(2))), 0);
    renderer.forget(stage.name(1));
    assert_eq!(renderer.memory().textures, 0);
    drop(canvas);
    assert_eq!(renderer.memory().total(), 0, "{:?}", renderer.memory());
    assert_valid();
}

/// One large upload does not hold its memory for ever.
#[test]
fn the_memory_of_a_large_upload_goes_back_after_a_few_frames() {
    let size = (1_024, 512);
    let mut stage = Stage::new(size, 120);
    let node = stage.surface(
        Rect::new(0.0, 0.0, 1024.0, 512.0),
        1,
        noise(size, 1, all(size)),
    );
    let mut renderer = renderer(&[FORMAT]);
    let mut canvas = renderer.canvas(size, FORMAT, 1).expect("a canvas");
    let mut held = Vec::new();
    for frame in 0..20 {
        if frame > 0 {
            stage
                .batch
                .set_opacity(node, if frame % 2 == 0 { 0.5 } else { 0.6 });
        }
        let list = stage.latch().expect("a list");
        draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
        stage.give_back(list);
        held.push(renderer.memory().transfers);
    }
    assert!(held[0] >= 2 << 20 && held[19] <= 128 << 10, "{held:?}");
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "a test's threads are not Yuna's tasks (ADR-0152)"
)]
fn the_pipelines_are_compiled_on_the_callers_thread_before_a_frame() {
    let (mut renderer, mut stage, _) = covered();
    assert!(!renderer.is_ready());
    let compiler = renderer.compiler().expect("a compiler");
    std::thread::scope(|scope| {
        let compiled = scope.spawn(|| compiler.run());
        // A frame asked for meanwhile waits for them rather than fails.
        stage.draw(&mut renderer);
        assert_eq!(compiled.join().expect("no panic"), Ok(()));
    });
    assert!(renderer.is_ready());
}

/// A frame's times on the system's clock lie between its giving and its end as the processor sees
/// them, and a thread that does not draw can wait for it.
#[test]
fn a_frame_is_timed_on_the_systems_clock_and_waited_for_from_another_thread() {
    let (mut renderer, mut stage, _) = covered();
    let mut canvas = renderer.canvas(SIZE, FORMAT, 1).expect("a canvas");
    let list = stage.latch().expect("a list");
    let now = || {
        let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
        Duration::try_from(now).expect("a time since the machine started")
    };
    let given = now();
    let frame = renderer
        .draw(&list, &mut canvas, &mut stage.buffers)
        .expect("a frame");
    let waiter = renderer.waiter();
    std::thread::spawn(move || waiter.wait(&frame, PATIENCE))
        .join()
        .expect("the thread that waits")
        .expect("the frame done");
    let ended = now();
    let times = renderer
        .gpu_times(&canvas, &frame)
        .expect("the times")
        .expect("lavapipe tells the time");
    let span = times
        .span
        .expect("Mesa tells its clock against the system's");
    // What the two clocks may be apart, read one after the other on a busy machine.
    let apart = Duration::from_millis(1);
    assert!(given <= span.start + apart, "{given:?} {span:?}");
    assert!(span.start <= span.end, "{span:?}");
    assert!(span.end <= ended + apart, "{span:?} {ended:?}");
    assert_valid();
}

/// A queue ahead of the others' is given where the driver grants it, as lavapipe does to all; where
/// it refuses, the renderer opens all the same.
#[test]
fn a_renderer_opens_on_the_priority_the_driver_grants() {
    assert_eq!(renderer(&[FORMAT]).priority(), QueuePriority::Normal);
    let ahead = renderer_of(&[FORMAT], QueuePriority::High);
    if ahead.device() == DeviceId::Processor {
        assert_eq!(ahead.priority(), QueuePriority::High);
    }
    assert_valid();
}
