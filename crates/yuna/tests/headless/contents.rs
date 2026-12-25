//! What a surface shows from one commit to the next, to the pixel, and what the Vulkan renderer
//! keeps of it: one copy of a surface's shared memory, whichever of its buffers holds it
//! ([ADR-0208](../../../../docs/adr/0208-vulkan-in-yuna-behind-a-switch-one-copy-a-surface-the-loop-waiting-for-each-frame.md)).

use std::time::Duration;

use wayland_client::protocol::wl_shm::Format;
use yuna::{
    CaptureSize, CaptureTarget, ClockMode, Compositor, Config, HeldFrames, OutputMode, RendererKind,
};
use yuna_types::{OutputId, PixelRect};

use crate::client::{Client, pixel_file};
use crate::renderer::test_renderer;
use crate::{BLUE, RED, assert_rests, run_armed_deadlines};

const OUTPUT: OutputId = OutputId(1);
/// The window's corner on the output: the layout's gap, at scale 1.
const CORNER: u32 = 16;
/// A window's side.
const SIDE: u32 = 100;

fn mode(width: u32, height: u32) -> OutputMode {
    OutputMode::new(width, height, 60.0, 1.0).expect("a mode")
}

/// A Yuna with one output of 320 × 240, and its client with a window configured, not drawn yet.
fn window_on_a_small_output() -> (Compositor, Client, usize) {
    let mut compositor = Compositor::new(Config {
        outputs: vec![mode(320, 240)],
        clock: ClockMode::Manual,
        listen: false,
        ..crate::checked()
    })
    .expect("the compositor starts");
    let mut client = Client::connect(&mut compositor);
    let window = client.open_window(&mut compositor);
    client.ack(window);
    (compositor, client, window)
}

/// Commits `window`, and runs the frame that shows it.
fn commit_and_draw(compositor: &mut Compositor, client: &mut Client, window: usize) {
    client.commit(window);
    client.roundtrip(compositor);
    run_armed_deadlines(compositor);
    client.roundtrip(compositor);
}

/// The first three bytes of the output's pixel inside the window: red, green, blue.
fn shown_in_window(compositor: &mut Compositor) -> Vec<u8> {
    let pixel = PixelRect::pixel(CORNER + 40, CORNER + 40);
    let mut read = compositor.read_pixels(OUTPUT, pixel).expect("drawn");
    read.truncate(3);
    read
}

/// A client that draws in another buffer at each frame paints a part of the next one and tells that
/// part alone: it is what changes on the output, to the pixel.
#[test]
fn the_part_told_changed_is_the_part_drawn() {
    let (mut compositor, mut client, window) = window_on_a_small_output();
    let surface = client.window(window).surface.clone();
    let mut content = vec![RED; (SIDE * SIDE) as usize];
    client.attach_pixels_to(&surface, SIDE as i32, SIDE as i32, &content);
    commit_and_draw(&mut compositor, &mut client, window);

    for y in 40..50 {
        for x in 30..50 {
            content[(y * SIDE + x) as usize] = BLUE;
        }
    }
    let file = pixel_file(&content);
    let buffer = client.shm_buffer(&file, (SIDE as i32, SIDE as i32), Format::Argb8888);
    surface.attach(Some(&buffer), 0, 0);
    surface.damage_buffer(30, 40, 20, 10);
    commit_and_draw(&mut compositor, &mut client, window);

    let window_on_output = PixelRect {
        x: CORNER,
        y: CORNER,
        width: SIDE,
        height: SIDE,
    };
    let shown = compositor
        .read_pixels(OUTPUT, window_on_output)
        .expect("drawn");
    let wrong = shown
        .as_chunks::<4>()
        .0
        .iter()
        .zip(&content)
        .filter(|(shown, argb)| {
            let [blue, green, red, _] = argb.to_le_bytes();
            shown[..3] != [red, green, blue]
        })
        .count();
    assert_eq!(wrong, 0, "pixels that are not the client's");
}

/// An output takes another size, then its own back, between two frames: what it shows has not
/// changed, but what it is drawn into is new, and must be drawn whole.
#[test]
fn an_output_configured_there_and_back_shows_its_window_again() {
    let (mut compositor, mut client, window) = window_on_a_small_output();
    client.attach(window, SIDE as i32, SIDE as i32, RED);
    commit_and_draw(&mut compositor, &mut client, window);
    let whole = PixelRect {
        x: 0,
        y: 0,
        width: 320,
        height: 240,
    };
    let before = compositor.read_pixels(OUTPUT, whole).expect("drawn");

    for mode in [mode(256, 200), mode(320, 240)] {
        compositor
            .configure_output(OUTPUT, mode)
            .expect("the output takes it");
    }
    run_armed_deadlines(&mut compositor);
    let after = compositor.read_pixels(OUTPUT, whole).expect("drawn again");
    assert!(after == before, "the output shows something else");
}

/// A surface goes from a format without alpha to one with alpha, at one size: what is behind shows
/// through. Vulkan alone: GLES keeps the window opaque (docs/debt.md, The scene).
#[test]
fn a_window_that_gains_alpha_shows_what_is_behind() {
    if test_renderer() == RendererKind::Gles {
        return;
    }
    let (mut compositor, mut client, window) = window_on_a_small_output();
    let surface = client.window(window).surface.clone();
    let size = (SIDE as i32, SIDE as i32);
    let mut present = |argb: u32, format| {
        let file = pixel_file(&vec![argb; (SIDE * SIDE) as usize]);
        let buffer = client.shm_buffer(&file, size, format);
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, size.0, size.1);
        commit_and_draw(&mut compositor, &mut client, window);
        shown_in_window(&mut compositor)
    };
    // Its alpha byte says nothing.
    assert_eq!(present(0x00_00_00_FF, Format::Xrgb8888), [0, 0, 255]);
    let seen_through = present(0x00_00_00_00, Format::Argb8888);
    let background = compositor
        .read_pixels(OUTPUT, PixelRect::pixel(300, 200))
        .expect("drawn");
    assert_eq!(seen_through, background[..3]);
}

/// The Vulkan renderer holds one copy of what each surface shows, and none of what nothing shows:
/// after each new size of a window, a subsurface emptied, one destroyed, and its client gone.
#[test]
fn copies_of_what_nothing_shows_are_let_go() {
    if test_renderer() == RendererKind::Gles {
        return;
    }
    let (mut compositor, mut client, window) = window_on_a_small_output();
    let held = |compositor: &Compositor| compositor.texture_bytes().expect("drawn with Vulkan");
    for width in 60..80 {
        client.attach(window, width, SIDE as i32, RED);
        commit_and_draw(&mut compositor, &mut client, window);
    }
    let alone = held(&compositor);
    // The driver rounds each row up: a tenth more than the pixels at most.
    let pixels = 79 * u64::from(SIDE) * 4;
    assert!(
        (pixels..=pixels * 11 / 10).contains(&alone),
        "{alone} bytes held for {pixels}"
    );

    for destroyed in [false, true] {
        let subsurface = client.add_subsurface_at(window, (5, 5));
        let surface = client.subsurface(subsurface).surface.clone();
        commit_and_draw(&mut compositor, &mut client, window);
        assert!(held(&compositor) > alone, "the subsurface shows");
        if destroyed {
            surface.destroy();
        } else {
            surface.attach(None, 0, 0);
            surface.commit();
        }
        commit_and_draw(&mut compositor, &mut client, window);
        assert_eq!(held(&compositor), alone, "destroyed: {destroyed}");
    }

    drop(client);
    for _ in 0..2 {
        compositor
            .dispatch(Some(Duration::ZERO))
            .expect("the compositor dispatches");
        run_armed_deadlines(&mut compositor);
    }
    assert_eq!(held(&compositor), 0, "its client left");
}

/// A frame the GPU takes too long to draw holds the picture alone: the windows are arranged and
/// called back meanwhile. Once it is done, the output is drawn again though no client asks for
/// anything, then rests; an agent's capture shows it.
#[test]
fn after_an_overdue_frame_the_output_is_drawn_again_by_itself() {
    if test_renderer() == RendererKind::Gles {
        return;
    }
    let mut compositor = Compositor::new(Config {
        outputs: Vec::new(),
        clock: ClockMode::Manual,
        listen: false,
        ..crate::checked()
    })
    .expect("the compositor starts");
    let seat = compositor.add_seat().expect("an agent's seat");
    let output = compositor
        .add_output(seat, mode(640, 480))
        .expect("the seat's output");
    let mut client = Client::connect_to(&mut compositor, seat);
    let window = client.open_window(&mut compositor);
    client.ack(window);
    compositor.hold_frames(HeldFrames::Overdue);
    let drawn = compositor.counters().frames_drawn;
    let colour = BLUE;
    client.attach(window, 600, 400, RED);
    client.request_frame(window);
    commit_and_draw(&mut compositor, &mut client, window);
    client.roundtrip(&mut compositor);
    assert_eq!(client.window(window).frames.len(), 1, "called back");

    // A second window changes the first one's place: both are told, and the first, which goes on
    // drawing, is called back again.
    let configures = client.window(window).configures.len();
    let second = client.open_window(&mut compositor);
    client.ack(second);
    client.attach(second, 300, 200, colour);
    client.commit(second);
    client.attach(window, 600, 400, colour);
    client.request_frame(window);
    client.commit(window);
    client.roundtrip(&mut compositor);
    run_armed_deadlines(&mut compositor);
    client.roundtrip(&mut compositor);
    assert!(client.window(window).configures.len() > configures);
    assert_eq!(client.window(window).frames.len(), 2, "called back again");
    assert_eq!(compositor.counters().frames_drawn, drawn);

    compositor.hold_frames(HeldFrames::Free);
    run_armed_deadlines(&mut compositor);
    assert_eq!(compositor.counters().frames_drawn, drawn + 1);
    client.roundtrip(&mut compositor);
    run_armed_deadlines(&mut compositor);
    assert_rests(&mut compositor);

    let whole = CaptureTarget::Output {
        output: Some(output),
        region: None,
    };
    compositor
        .capture(seat, whole, CaptureSize::Physical)
        .expect("a capture is taken");
    run_armed_deadlines(&mut compositor);
    let (_, captured) = compositor.take_captures().pop().expect("it is answered");
    let image = captured.expect("the image holds a frame").image();
    let at = ((100 * 640 + 100) * 3) as usize;
    let [blue, green, red, _] = colour.to_le_bytes();
    assert_eq!(image[at..at + 3], [red, green, blue]);
    assert_rests(&mut compositor);
}
