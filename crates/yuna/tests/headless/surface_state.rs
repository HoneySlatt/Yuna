//! Stories of what a client says of its buffer beside its pixels: how it turned it, the part of it
//! shown, what of its surface is opaque. Each frame is checked against Yuna's scene, which must
//! follow each change.

use wayland_client::protocol::wl_output::Transform as Turn;
use yuna::Compositor;
use yuna_types::{OutputId, PixelRect};

use crate::client::Client;
use crate::{
    BLUE, RED, TILE, advance_to, boundary, manual_compositor, on_output, run_armed_deadlines,
};

/// Each turn, and what a surface shows of [`quarters`] when its client says it turned it so: its
/// top-left, top-right, bottom-left and bottom-right quarters. The client turned its content
/// counter-clockwise, flipped first or not; shown, it is turned back.
const TURNS: [(Turn, &str); 8] = [
    (Turn::Normal, "RGBW"),
    (Turn::_90, "BRWG"),
    (Turn::_180, "WBGR"),
    (Turn::_270, "GWRB"),
    (Turn::Flipped, "GRWB"),
    (Turn::Flipped90, "RBGW"),
    (Turn::Flipped180, "BWRG"),
    (Turn::Flipped270, "WGBR"),
];

const GREEN: u32 = 0xFF_00_FF_00;

/// The size of [`quarters`].
const SIZE: (i32, i32) = (40, 20);

/// A buffer of four quarters: red and green over blue and white.
fn quarters() -> Vec<u32> {
    (0..SIZE.1)
        .flat_map(|y| {
            (0..SIZE.0).map(move |x| match (x < SIZE.0 / 2, y < SIZE.1 / 2) {
                (true, true) => 0xFF_FF_00_00,
                (false, true) => 0xFF_00_FF_00,
                (true, false) => 0xFF_00_00_FF,
                (false, false) => 0xFF_FF_FF_FF,
            })
        })
        .collect()
}

/// Opens a window whose viewport shows [`quarters`], turned by `turn`, on `size` logical units,
/// without committing it.
fn open_turned(
    compositor: &mut Compositor,
    client: &mut Client,
    turn: Turn,
    size: (i32, i32),
) -> usize {
    let window = client.open_window(compositor);
    client.ack(window);
    client.get_viewport(window);
    client.set_viewport_destination(window, size.0, size.1);
    client.attach_pixels(window, SIZE.0, SIZE.1, &quarters());
    client.window(window).surface.set_buffer_transform(turn);
    window
}

/// The colours in the middle of the four quarters of the lone tile, named as in [`TURNS`].
fn quarters_shown(compositor: &mut Compositor) -> String {
    [(1, 1), (3, 1), (1, 3), (3, 3)]
        .into_iter()
        .map(|(x, y)| {
            // The tile starts at pixel 24, at scale 1.5.
            let middle = |side: i32, quarter: i32| on_output(24 + side * 3 / 2 * quarter / 4);
            let pixel = PixelRect {
                x: middle(TILE.0, x),
                y: middle(TILE.1, y),
                width: 1,
                height: 1,
            };
            let bytes = compositor
                .read_pixels(OutputId(1), pixel)
                .expect("a pixel of the tile");
            match (bytes[0] > 128, bytes[1] > 128, bytes[2] > 128) {
                (true, false, false) => 'R',
                (false, true, false) => 'G',
                (false, false, true) => 'B',
                (true, true, true) => 'W',
                _ => '?',
            }
        })
        .collect()
}

#[test]
fn a_buffer_turned_each_way_shows_turned_back() {
    for (turn, shown) in TURNS {
        let mut compositor = manual_compositor();
        let mut client = Client::connect(&mut compositor);
        let window = open_turned(&mut compositor, &mut client, turn, TILE);
        client.commit(window);
        client.roundtrip(&mut compositor);
        run_armed_deadlines(&mut compositor);
        assert_eq!(quarters_shown(&mut compositor), shown, "{turn:?}");
    }
}

/// Cut by its window's geometry, by its window's corner, and by its viewport: the check compares
/// the part of the buffer each shows.
#[test]
fn a_part_of_a_buffer_turned_each_way_is_the_scenes() {
    for (turn, _) in TURNS {
        let mut compositor = manual_compositor();
        let mut client = Client::connect(&mut compositor);
        let twice = (2 * TILE.0, 2 * TILE.1);
        let window = open_turned(&mut compositor, &mut client, turn, twice);
        client.set_window_geometry(window, (30, 200), TILE);
        client.commit(window);
        client.roundtrip(&mut compositor);
        run_armed_deadlines(&mut compositor);

        let sub = client.add_subsurface_at(window, (20, 185));
        let surface = client.subsurface(sub).surface.clone();
        client.attach_pixels_to(&surface, SIZE.0, SIZE.1, &quarters());
        surface.set_buffer_transform(turn);
        surface.commit();
        client.commit(window);
        client.roundtrip(&mut compositor);
        run_armed_deadlines(&mut compositor);

        client.set_viewport_source(window, (3.0, 5.0), (11.0, 9.0));
        client.commit(window);
        client.roundtrip(&mut compositor);
        run_armed_deadlines(&mut compositor);
    }
}

/// A surface shown whose client turns its buffer another way, then shows other parts of it.
#[test]
fn a_shown_buffer_turned_again_and_shown_in_other_parts() {
    let mut compositor = manual_compositor();
    let mut client = Client::connect(&mut compositor);
    let start = compositor.now();
    let window = open_turned(&mut compositor, &mut client, Turn::Normal, TILE);
    client.commit(window);
    client.roundtrip(&mut compositor);
    let mut frame = 0;
    let mut next_frame = |compositor: &mut Compositor, client: &mut Client| {
        frame += 1;
        advance_to(compositor, client, boundary(start, frame));
    };
    for (turn, shown) in TURNS {
        client.window(window).surface.set_buffer_transform(turn);
        client.attach_pixels(window, SIZE.0, SIZE.1, &quarters());
        client.commit(window);
        client.roundtrip(&mut compositor);
        next_frame(&mut compositor, &mut client);
        assert_eq!(quarters_shown(&mut compositor), shown, "{turn:?}");
    }
    // A turn takes effect with a new buffer.
    client
        .window(window)
        .surface
        .set_buffer_transform(Turn::Normal);
    client.attach_pixels(window, SIZE.0, SIZE.1, &quarters());
    // The last one, of one colour, looks like the one before it.
    for (corner, shown) in [
        ((0.0, 0.0), "RRRR"),
        ((20.0, 0.0), "GGGG"),
        ((22.0, 1.0), "GGGG"),
    ] {
        client.set_viewport_source(window, corner, (10.0, 5.0));
        client.commit(window);
        client.roundtrip(&mut compositor);
        next_frame(&mut compositor, &mut client);
        assert_eq!(quarters_shown(&mut compositor), shown, "from {corner:?}");
    }
}

/// A shown window whose client commits a new buffer, turned as the last, and tells no damage.
#[test]
fn a_turned_buffer_replaced_without_damage() {
    for (turn, _) in TURNS {
        let mut compositor = manual_compositor();
        let mut client = Client::connect(&mut compositor);
        let window = open_turned(&mut compositor, &mut client, turn, TILE);
        client.attach(window, SIZE.0, SIZE.1, RED);
        client.commit(window);
        client.roundtrip(&mut compositor);
        run_armed_deadlines(&mut compositor);
        let drawn = compositor.counters().frames_drawn;

        let surface = client.window(window).surface.clone();
        client.attach_without_damage(&surface, SIZE, RED);
        client.commit(window);
        client.roundtrip(&mut compositor);
        run_armed_deadlines(&mut compositor);
        assert_eq!(compositor.counters().frames_drawn, drawn, "{turn:?}");
    }
}

/// A turned buffer whose sides are no multiple of its scale: a client's fault, which shows.
#[test]
fn a_turned_buffer_no_multiple_of_its_scale() {
    for (turn, _) in TURNS {
        let mut compositor = manual_compositor();
        let mut client = Client::connect(&mut compositor);
        let window = client.open_window(&mut compositor);
        client.ack(window);
        client.attach(window, 41, 21, RED);
        let surface = client.window(window).surface.clone();
        surface.set_buffer_transform(turn);
        surface.set_buffer_scale(2);
        client.commit(window);
        client.roundtrip(&mut compositor);
        run_armed_deadlines(&mut compositor);
    }
}

/// A shown surface whose client says it opaque, then in part, then not at all, with a new buffer
/// damaged whole each time.
#[test]
fn a_shown_surface_said_opaque_then_not() {
    let mut compositor = manual_compositor();
    let mut client = Client::connect(&mut compositor);
    let start = compositor.now();
    let window = client.open_window(&mut compositor);
    client.ack(window);
    let surface = client.window(window).surface.clone();
    let whole = (0, 0, TILE.0, TILE.1);
    let regions: [&[_]; 5] = [&[], &[whole], &[(10, 10, 100, 100)], &[whole], &[]];
    for (frame, region) in (1..).zip(regions) {
        client.attach(window, TILE.0, TILE.1, RED);
        client.set_opaque_region(&surface, region);
        client.commit(window);
        client.roundtrip(&mut compositor);
        advance_to(&mut compositor, &mut client, boundary(start, frame));
    }
}

/// The same of a subsurface over its parent, its new buffers of the same pixels, with no damage.
#[test]
fn an_opaque_region_changed_without_damage() {
    let mut compositor = manual_compositor();
    let mut client = Client::connect(&mut compositor);
    let start = compositor.now();
    let window = client.open_window(&mut compositor);
    client.ack(window);
    client.attach(window, TILE.0, TILE.1, BLUE);
    let sub = client.add_subsurface_at(window, (100, 100));
    let surface = client.subsurface(sub).surface.clone();
    client.commit(window);
    client.roundtrip(&mut compositor);
    advance_to(&mut compositor, &mut client, boundary(start, 1));
    let (part, whole) = ((0, 0, 25, 50), (0, 0, 50, 50));
    let regions: [&[_]; 6] = [&[part], &[], &[whole], &[part], &[whole], &[]];
    for (frame, region) in (2..).zip(regions) {
        client.set_opaque_region(&surface, region);
        client.attach_without_damage(&surface, (50, 50), GREEN);
        surface.commit();
        client.roundtrip(&mut compositor);
        advance_to(&mut compositor, &mut client, boundary(start, frame));
    }
}

/// Opaque regions whose edges fall between pixels at scale 1.5: rectangles that meet on half a
/// pixel, more of them than the scene keeps, and a content within its shadow.
#[test]
fn an_opaque_region_between_pixels() {
    let (width, height) = TILE;
    let columns = |edges: &[i32]| -> Vec<(i32, i32, i32, i32)> {
        edges
            .windows(2)
            .map(|pair| (pair[0], 0, pair[1] - pair[0], height))
            .collect()
    };
    let nine: Vec<i32> = (0..9).map(|n| 100 * n).chain([width]).collect();
    for (margin, region) in [
        (0, columns(&[0, 33, width])),
        (0, columns(&nine)),
        (30, vec![(30, 30, width, height)]),
        (31, vec![(31, 31, width, height)]),
    ] {
        let mut compositor = manual_compositor();
        let mut client = Client::connect(&mut compositor);
        let window = client.open_window(&mut compositor);
        client.ack(window);
        client.attach_with_margin(window, TILE, (margin, margin), RED, 0x40_00_00_00);
        let surface = client.window(window).surface.clone();
        client.set_opaque_region(&surface, &region);
        client.commit(window);
        client.roundtrip(&mut compositor);
        run_armed_deadlines(&mut compositor);
    }
}
