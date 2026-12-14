//! The scenes of the held captures, and the patterns their windows draw.
//!
//! Each output is [`LOGICAL_SIZE`] at 60 Hz: 320 × 180 pixels at scale 1, 400 × 225 at 1.25 and
//! 480 × 270 at 1.5. A new column is (320 − 3 × 16) / 2 = 136 units wide and 180 − 2 × 16 = 148
//! tall, at (16, 16); a second at (168, 16). Each of these rectangles lies on whole pixels at the
//! three scales. Yuna draws no borders: what lies between windows is the gap, the background. The
//! background is (20, 20, 26) in 8 bits, whole levels that every driver stores alike
//! (`render.rs`). Each scene checks where its windows are drawn, and its regions
//! ([`Scene::regions`], [`Captured::regions`]) give the classes of its pixels (`compare.rs`).
//!
//! The pixels are patterns made here: ramps, and checkers with sharp edges.
//!
//! A Wayland scene is a manual-clock compositor with animations off and one output, on the
//! owner's seat, with a test client's windows on it.
//!
//! The scenes at 1.25 and 1.5 pin how today's GLES path places what does not fall on whole
//! pixels, so that a new scene or renderer must place it the same way
//! ([ADR-0187](../../../../../docs/adr/0187-coordinate-spaces-a-windows-corner-snapped-once-the-scale-in-120ths.md)):
//!
//! - [`subsurfaces_side_by_side`]: subsurfaces of 37 × 29 units at odd offsets, two side by side
//!   and one below, touching. Each edge is rounded to the nearest pixel, halves up, from the
//!   window's corner: neighbours share their edge, with no seam and no overlap.
//! - [`a_wayland_window_with_a_geometry_offset`]: a window's geometry 13 and 7 units into its
//!   surface, a toolkit's shadow around it. The surface is placed at the column's corner less
//!   that offset rounded up, then cut to the column: the near edges show no margin, the far
//!   edges up to a pixel of it.
//! - [`an_x11_window_with_a_geometry_offset`]: an X11 window whose client sets
//!   `_GTK_FRAME_EXTENTS`, on an agent's seat with outputs at 1.5 and 1.25. XWayland's scale is
//!   the larger, 1.5: on the output at 1.5 the window is copied texel for texel; on the one at
//!   1.25 it is drawn through the area filter (ADR-0068), its offset rounded up and its far edges
//!   rounded once (`render/x11_surface.rs`). Xwayland, a process of its own, runs on the real
//!   clock: the scene captures its output as an agent does, once the window shows what its
//!   client drew, and checks the window's pixels against the drawing and the background around
//!   it before the image is compared.
//!
//! Not captured: the cursor, which Yuna does not draw and its captures do not hold
//! (`screencopy.rs`); X11 windows drawn above XWayland's scale, through the renderer's bilinear
//! filter; X11 menus.

use x11rb::protocol::xproto::Window;
use yuna::{CaptureSize, CaptureTarget, CapturedFrame, ClockMode, Compositor, Config, OutputMode};
use yuna_types::Rect;

use super::compare::{Class, Image, LogicalRect, Region, whole_pixels};
use crate::client::{Client, Parent, Placement, State};
use crate::run_armed_deadlines;
use crate::x11_client::{Geometry, Image as X11Image, WindowSpec, X11Client, step};
use crate::x11_windows::{
    X11Seat, area_reference, capture_until, geometry_becomes, largest_difference, off,
    window_titled,
};

/// The logical size of every scene's output.
const LOGICAL_SIZE: (u32, u32) = (320, 180);

/// The first column's rectangle, and the second's.
const LEFT_COLUMN: LogicalRect = (16.0, 16.0, 136.0, 148.0);
const RIGHT_COLUMN: LogicalRect = (168.0, 16.0, 136.0, 148.0);

/// A scene: a compositor with one output on the owner's seat, a client whose windows it shows,
/// and the classes of the output's pixels.
pub struct Scene {
    pub compositor: Compositor,
    client: Client,
    scale: f64,
    pub regions: Vec<Region>,
}

impl Scene {
    /// An empty scene on an output of [`LOGICAL_SIZE`] at `scale`.
    fn new(scale: f64) -> Scene {
        let mut compositor = Compositor::new(Config {
            outputs: vec![held_mode(scale)],
            clock: ClockMode::Manual,
            listen: false,
            ..Config::default()
        })
        .expect("the compositor starts");
        let client = Client::connect(&mut compositor);
        Scene {
            compositor,
            client,
            scale,
            regions: Vec::new(),
        }
    }

    /// Opens a window, `prepare`d before its initial commit, and acknowledges its first
    /// configure; returns it and the logical size it was asked.
    fn open(&mut self, prepare: impl FnOnce(&mut Client, usize)) -> (usize, (i32, i32)) {
        let window = self.client.create_window();
        prepare(&mut self.client, window);
        self.client.commit(window);
        self.client.roundtrip(&mut self.compositor);
        self.client.ack(window);
        let asked = self
            .client
            .window(window)
            .configures
            .last()
            .expect("a configure")
            .clone();
        (window, (asked.width, asked.height))
    }

    /// Opens a window, `prepare`d before its initial commit, drawn in `channels` one buffer pixel
    /// to one physical pixel, as a client following its output's scale draws it: a buffer of
    /// its size × the scale, rounded as `wp_fractional_scale_v1` says, half away from zero, and a
    /// viewport to its size.
    fn open_sharp(
        &mut self,
        channels: Channels,
        prepare: impl FnOnce(&mut Client, usize),
    ) -> usize {
        let (window, (width, height)) = self.open(|client, window| {
            client.get_viewport(window);
            prepare(client, window);
        });
        let (buffer_width, buffer_height) = self.buffer_size((width, height));
        self.client.attach_pixels(
            window,
            buffer_width,
            buffer_height,
            &pattern((buffer_width, buffer_height), channels),
        );
        self.client.set_viewport_destination(window, width, height);
        self.client.commit(window);
        self.settle();
        window
    }

    /// Opens a window drawn in `channels` into a buffer of `buffer_scale`: its size × that
    /// scale, which the renderer resamples to the output's scale.
    fn open_scaled(&mut self, channels: Channels, buffer_scale: i32) -> usize {
        let (window, (width, height)) = self.open(|_, _| {});
        let size = (width * buffer_scale, height * buffer_scale);
        self.client
            .window(window)
            .surface
            .set_buffer_scale(buffer_scale);
        self.client
            .attach_pixels(window, size.0, size.1, &pattern(size, channels));
        self.client.commit(window);
        self.settle();
        window
    }

    /// Lets the compositor read what the client sent, and draw it.
    fn settle(&mut self) {
        self.client.roundtrip(&mut self.compositor);
        run_armed_deadlines(&mut self.compositor);
        self.client.roundtrip(&mut self.compositor);
    }

    /// Where each window is drawn, in logical units, by the order they opened; none for one not
    /// drawn.
    fn drawn(&self) -> Vec<Option<LogicalRect>> {
        let mut windows = self.compositor.windows();
        windows.sort_by_key(|window| window.id);
        windows
            .iter()
            .map(|window| window.rect.map(|rect| (rect.x, rect.y, rect.w, rect.h)))
            .collect()
    }

    /// Marks the pixels of the logical rectangle `rect` as `class`.
    fn mark(&mut self, rect: LogicalRect, class: Class) {
        self.regions.push(Region::of(rect, self.scale, class));
    }

    /// The buffer a client following its output's scale draws for a surface of `size` units:
    /// its size × the scale, rounded as `wp_fractional_scale_v1` says, half away from zero.
    fn buffer_size(&self, (width, height): (i32, i32)) -> (i32, i32) {
        (
            (f64::from(width) * self.scale).round() as i32,
            (f64::from(height) * self.scale).round() as i32,
        )
    }

    /// Where today's GLES path draws a surface `at` units from the top-left corner of the
    /// window at `window`, and `size` units large, in the output's pixels: x, y, width, height.
    /// Smithay's surface element puts each edge at the window's corner, a whole pixel, plus its
    /// distance from it × the scale, rounded to the nearest, halves up (ADR-0187).
    fn surface_pixels(
        &self,
        window: LogicalRect,
        at: (i32, i32),
        size: (i32, i32),
    ) -> (u32, u32, u32, u32) {
        let edges = |corner: f64, from: i32, length: i32| {
            let corner = f64::from(whole_pixels(corner, self.scale));
            let edge = |units: i32| (corner + f64::from(units) * self.scale).round() as u32;
            (edge(from), edge(from + length) - edge(from))
        };
        let (x, width) = edges(window.0, at.0, size.0);
        let (y, height) = edges(window.1, at.1, size.1);
        (x, y, width, height)
    }
}

/// The mode of every scene's outputs at `scale`: [`LOGICAL_SIZE`] at 60 Hz.
fn held_mode(scale: f64) -> OutputMode {
    OutputMode::new(
        whole_pixels(f64::from(LOGICAL_SIZE.0), scale),
        whole_pixels(f64::from(LOGICAL_SIZE.1), scale),
        60.0,
        scale,
    )
    .expect("a mode")
}

/// Two opaque windows side by side, each drawn pixel for pixel, with the gaps around them.
pub fn opaque_columns(scale: f64) -> Scene {
    let mut scene = Scene::new(scale);
    scene.open_sharp(WARM, |_, _| {});
    scene.open_sharp(COOL, |_, _| {});
    assert_eq!(scene.drawn(), [Some(LEFT_COLUMN), Some(RIGHT_COLUMN)]);
    scene
}

/// A translucent window floating over an opaque column and the background, at scale 1: a window
/// of a fixed size floats, centred on the output.
pub fn a_translucent_window_over_another() -> Scene {
    let mut scene = Scene::new(1.0);
    scene.open_sharp(WARM, |_, _| {});
    let size = (120, 80);
    let (window, asked) = scene.open(|client, window| {
        client.set_min_size(window, size.0, size.1);
        client.set_max_size(window, size.0, size.1);
    });
    assert_eq!(asked, size);
    scene
        .client
        .attach_pixels(window, size.0, size.1, &translucent_pattern(size, COOL));
    scene.client.commit(window);
    scene.settle();
    let floating = (100.0, 50.0, 120.0, 80.0);
    assert_eq!(scene.drawn(), [Some(LEFT_COLUMN), Some(floating)]);
    scene.mark(floating, Class::Blended);
    scene
}

/// At scale 1.5, two windows whose buffers the renderer resamples: one of buffer scale 1, drawn
/// 1.5 times its size, and one of buffer scale 2, drawn at three quarters of its size.
pub fn buffers_resampled_at_1_5() -> Scene {
    let mut scene = Scene::new(1.5);
    scene.open_scaled(WARM, 1);
    scene.open_scaled(COOL, 2);
    assert_eq!(scene.drawn(), [Some(LEFT_COLUMN), Some(RIGHT_COLUMN)]);
    scene.mark(LEFT_COLUMN, Class::Filtered);
    scene.mark(RIGHT_COLUMN, Class::Filtered);
    scene
}

/// A window with two subsurfaces, at scale 1, the second above the first and partly outside its
/// parent, which its window's rectangle cuts.
pub fn subsurfaces_stacked_and_cut_to_their_window() -> Scene {
    let mut scene = Scene::new(1.0);
    let window = scene.open_sharp(WARM, |_, _| {});
    for (at, size, channels) in [((16, 24), (96, 100), COOL), ((72, 96), (88, 72), GRASS)] {
        // A desynchronised subsurface, its own commit applied at once; its place waits for its
        // parent's commit.
        let subsurface = scene.client.add_subsurface_at(window, at);
        let surface = scene.client.subsurface(subsurface).surface.clone();
        scene
            .client
            .attach_pixels_to(&surface, size.0, size.1, &pattern(size, channels));
        surface.commit();
    }
    // The window's geometry is its own surface, so that the subsurface past it is cut.
    scene.client.set_window_geometry(window, (0, 0), (136, 148));
    scene.client.commit(window);
    scene.settle();
    assert_eq!(scene.drawn(), [Some(LEFT_COLUMN)]);
    scene
}

/// A popup over its window, at scale 1, past the window's edge, over the gap and the background.
pub fn a_popup_over_its_window() -> Scene {
    let mut scene = Scene::new(1.0);
    let window = scene.open_sharp(WARM, |_, _| {});
    let size = (120, 40);
    let popup = scene.client.open_popup(
        &mut scene.compositor,
        Parent::Window(window),
        Placement::below_right(size, (96, 100, 8, 8)),
    );
    let placed = scene.client.popup(popup).configures[0];
    assert_eq!(
        (placed.x, placed.y, placed.width, placed.height),
        (104, 108, 120, 40)
    );
    scene.client.ack_popup(popup);
    let surface = scene.client.popup(popup).surface.clone();
    scene
        .client
        .attach_pixels_to(&surface, size.0, size.1, &pattern(size, COOL));
    scene.client.commit_popup(popup);
    scene.settle();
    assert_eq!(scene.drawn(), [Some(LEFT_COLUMN)]);
    scene
}

/// A fullscreen window drawn pixel for pixel over the whole output, a column behind it, which is
/// not drawn.
pub fn fullscreen(scale: f64) -> Scene {
    let mut scene = Scene::new(scale);
    scene.open_sharp(GRASS, |_, _| {});
    let window = scene.open_sharp(WARM, |client, window| client.set_fullscreen(window, true));
    assert!(
        scene
            .client
            .window(window)
            .configures
            .last()
            .expect("a configure")
            .states
            .contains(&State::Fullscreen)
    );
    assert_eq!(scene.drawn(), [None, Some((0.0, 0.0, 320.0, 180.0))]);
    scene
}

/// The size of each subsurface of [`subsurfaces_side_by_side`], in logical units: 46.25 × 36.25
/// pixels at 1.25, 55.5 × 43.5 at 1.5.
const SUBSURFACE_SIZE: (i32, i32) = (37, 29);

/// A window in the first column with three subsurfaces of [`SUBSURFACE_SIZE`] at odd offsets in
/// it: two side by side and touching, at (13, 11) and (50, 11), and a third below the first and
/// touching it, at (13, 40). Each is drawn as a client following its output's scale draws it: a
/// buffer of its size × the scale, rounded, and a viewport to its size.
///
/// Today's GLES path puts each edge at the window's corner plus its offset × the scale, rounded
/// ([`Scene::surface_pixels`]): two neighbours share the edge between them, with no seam and no
/// overlap, and a subsurface whose edges do not lie its buffer's size apart is resampled, its
/// pixels filtered. At 1.25 the window's corner is (20, 20): the first subsurface spans x 36 to
/// 83 (36.25 and 82.5 rounded) and y 34 to 70, the second x 83 to 129, the third y 70 to 106;
/// their buffers are 46 × 36, the first and the third resampled to 47 pixels across. At 1.5 the
/// corner is (24, 24): the first spans x 44 to 99 (43.5 and 99) and y 41 to 84 (40.5 and 84),
/// the second x 99 to 155, the third y 84 to 128; their buffers are 56 × 44, each resampled on
/// one axis or both.
pub fn subsurfaces_side_by_side(scale: f64) -> Scene {
    let mut scene = Scene::new(scale);
    let window = scene.open_sharp(WARM, |_, _| {});
    let buffer = scene.buffer_size(SUBSURFACE_SIZE);
    for (at, channels) in [((13, 11), COOL), ((50, 11), GRASS), ((13, 40), DUSK)] {
        // A desynchronised subsurface, its own commit applied at once; its place waits for its
        // parent's commit.
        let subsurface = scene.client.add_subsurface_at(window, at);
        let surface = scene.client.subsurface(subsurface).surface.clone();
        scene
            .client
            .viewport_of(&surface)
            .set_destination(SUBSURFACE_SIZE.0, SUBSURFACE_SIZE.1);
        scene
            .client
            .attach_pixels_to(&surface, buffer.0, buffer.1, &pattern(buffer, channels));
        surface.commit();
        let drawn = scene.surface_pixels(LEFT_COLUMN, at, SUBSURFACE_SIZE);
        if (drawn.2, drawn.3) != (buffer.0 as u32, buffer.1 as u32) {
            scene.regions.push(Region::pixels(drawn, Class::Filtered));
        }
    }
    scene.client.set_window_geometry(window, (0, 0), (136, 148));
    scene.client.commit(window);
    scene.settle();
    assert_eq!(scene.drawn(), [Some(LEFT_COLUMN)]);
    scene
}

/// The margin around the window geometry of [`a_wayland_window_with_a_geometry_offset`], a
/// toolkit's shadow, in logical units: left, top, right, bottom.
const SHADOW: (i32, i32, i32, i32) = (13, 7, 11, 9);

/// A window in the first column whose surface is larger than its window geometry: [`SHADOW`]
/// around a geometry of the column's size, which starts 13 and 7 units into the surface. It is
/// drawn as a client following its output's scale draws it, a buffer of its 160 × 164 units ×
/// the scale and a viewport, which today's path copies pixel for pixel: the margin, in
/// [`MARGIN`], on every buffer pixel not wholly inside the geometry, the pattern on the others.
///
/// Today's GLES path puts the surface at the column's corner less the geometry's offset rounded
/// up, then cuts it to the column (`render::window_elements`). At 1.25 the offset is 16.25 by
/// 8.75 pixels, rounded up to 17 by 9, and the surface's corner is at (3, 11): the column starts
/// at the buffer's first column and row wholly inside the geometry, and shows no margin on its
/// left and top edges; it ends at the buffer's column 187 and row 194, and shows on its right
/// and bottom edges the column 186 and the row 193 of margin that the geometry's far edges,
/// 186.25 and 193.75, leave. At 1.5 the offset is 19.5 by 10.5, rounded up to 20 by 11, the
/// corner at (4, 13): the same, the far edges at 223.5 and 232.5 leaving the column 223 and the
/// row 232 of margin.
pub fn a_wayland_window_with_a_geometry_offset(scale: f64) -> Scene {
    let mut scene = Scene::new(scale);
    let (window, asked) = scene.open(|client, window| client.get_viewport(window));
    assert_eq!(asked, (136, 148));
    let (left, top, right, bottom) = SHADOW;
    let surface = (left + asked.0 + right, top + asked.1 + bottom);
    let buffer = scene.buffer_size(surface);
    // The geometry's edges in the buffer, in its pixels.
    let across = (f64::from(left) * scale, f64::from(left + asked.0) * scale);
    let down = (f64::from(top) * scale, f64::from(top + asked.1) * scale);
    let inside = |pixel: i32, (start, end): (f64, f64)| {
        f64::from(pixel) >= start && f64::from(pixel + 1) <= end
    };
    let content = pattern(buffer, WARM);
    let pixels: Vec<u32> = (0..buffer.1)
        .flat_map(|y| (0..buffer.0).map(move |x| (x, y)))
        .zip(content)
        .map(|((x, y), pixel)| {
            if inside(x, across) && inside(y, down) {
                pixel
            } else {
                MARGIN
            }
        })
        .collect();
    scene
        .client
        .attach_pixels(window, buffer.0, buffer.1, &pixels);
    scene
        .client
        .set_viewport_destination(window, surface.0, surface.1);
    scene.client.set_window_geometry(window, (left, top), asked);
    scene.client.commit(window);
    scene.settle();
    assert_eq!(scene.drawn(), [Some(LEFT_COLUMN)]);
    scene
}

/// What a scene captured itself: its output's image, and the classes of its pixels.
pub struct Captured {
    pub image: Image,
    pub regions: Vec<Region>,
}

/// The scales of the outputs of [`an_x11_window_with_a_geometry_offset`]'s seat, left to right.
/// XWayland's scale is the largest, [`X11_SCALE`].
const X11_SEAT_SCALES: [f64; 2] = [1.5, 1.25];

/// XWayland's scale in [`an_x11_window_with_a_geometry_offset`]: X11 pixels per logical unit.
const X11_SCALE: f64 = 1.5;

/// The `_GTK_FRAME_EXTENTS` of [`an_x11_window_with_a_geometry_offset`]'s window, in X11 pixels:
/// left, right, top and bottom.
const FRAME_EXTENTS: [u32; 4] = [13, 11, 7, 9];

/// The background, R, G, B (`render.rs`).
const BACKGROUND: [u8; 3] = [20, 20, 26];

/// An X11 window in the first column of the output at `scale`, 1.5 or 1.25, on a seat whose
/// outputs are at [`X11_SEAT_SCALES`], so that XWayland's scale is 1.5. Its client sets
/// [`FRAME_EXTENTS`] before it maps it, then draws [`framed`] at the size it is given: the
/// column × 1.5, 204 × 222 X11 pixels, widened by the extents to 228 × 238.
///
/// The window's corner is the column's, 1.5 or 1.25 × (16, 16), and it is cut to the column.
/// At 1.5 its surface is copied texel for texel, from (11, 17): its geometry fills the column and
/// no frame shows. At 1.25 an X11 pixel is 5/6 of a pixel, and the surface is drawn through the
/// area filter at its corner less the extents' left and top × 5/6, rounded up (10.83 and 5.83, to
/// 11 and 6): at (9, 14), on 11 + round(215 × 5/6) = 190 by 6 + round(231 × 5/6) = 199 pixels,
/// each far edge rounded once, 192.5 rounded up. Its geometry then ends 180.83 pixels from the
/// surface's left edge, in the column's last pixel, 189, which shows a sixth of the frame's
/// colour; the column's other edges show none.
///
/// Xwayland draws on the real clock: the scene captures the output once the window shows what
/// its client drew, the reference made with [`area_reference`] within 1 at 1.25, exactly at 1.5,
/// and the background around it, exactly; then that capture is the image compared.
pub fn an_x11_window_with_a_geometry_offset(scale: f64) -> Captured {
    let story = format!("held-x11-at-{scale}");
    let modes = X11_SEAT_SCALES.map(held_mode);
    let mut seat = X11Seat::new(&story, &modes, ClockMode::Real, off());
    let index = X11_SEAT_SCALES
        .iter()
        .position(|&seat_scale| seat_scale == scale)
        .expect("an output of the seat at that scale");
    let output = seat.outputs[index];
    seat.open_on(output);
    let client = seat.client();
    assert_eq!(client.scale(), X11_SCALE, "XWayland's scale is the largest");
    let spec = WindowSpec {
        frame_extents: Some(FRAME_EXTENTS),
        ..WindowSpec::named(&story)
    };
    let (client, window) = step(&mut seat.compositor, client, move |client| {
        let window = client.open(&spec)?;
        // Xwayland commits the window's surface once its client draws into it, and Yuna opens
        // the window at its first buffer.
        let mapped = client.geometry(window)?;
        client.draw(window, &framed(mapped.width, mapped.height))?;
        Ok(window)
    });
    let described = window_titled(&mut seat.compositor, &story);
    let output_rect = seat.output_rect(output);
    let column = Rect {
        x: output_rect.x + LEFT_COLUMN.0,
        y: output_rect.y + LEFT_COLUMN.1,
        w: LEFT_COLUMN.2,
        h: LEFT_COLUMN.3,
    };
    assert_eq!(
        (described.output, described.rect),
        (Some(output), Some(column))
    );
    let wanted = x11_rect(output_rect);
    let client = geometry_becomes(&mut seat.compositor, client, window, wanted);
    // Drawn again at that size, in case it was mapped at another.
    let _client = draw_framed(&mut seat, client, window, wanted);

    let reference = WindowReference::new(scale, wanted);
    let frame = capture_until(
        &mut seat.compositor,
        seat.seat,
        CaptureTarget::Output {
            output: Some(output),
            region: None,
        },
        CaptureSize::Physical,
        |frame| reference.shows(frame),
    );
    assert!(
        reference.shows(&frame),
        "the output shows the window's drawing in its column, the background around it"
    );
    let mut regions = Vec::new();
    if scale != X11_SCALE {
        regions.push(Region::of(LEFT_COLUMN, scale, Class::Filtered));
    }
    let rgba = frame
        .image()
        .as_chunks::<3>()
        .0
        .iter()
        .flat_map(|&[r, g, b]| [r, g, b, 255])
        .collect();
    Captured {
        image: Image {
            width: frame.mapping.width,
            height: frame.mapping.height,
            rgba,
        },
        regions,
    }
}

/// The X11 rectangle Yuna gives the window in the first column of an output whose logical
/// rectangle is `output`: the column's corner × [`X11_SCALE`], less the extents' left and top,
/// and its size × [`X11_SCALE`], plus the extents (`xwayland/windows.rs`).
fn x11_rect(output: Rect) -> Geometry {
    let [left, right, top, bottom] = FRAME_EXTENTS;
    let x11 = |logical: f64| (logical * X11_SCALE).round();
    Geometry {
        x: x11(output.x + LEFT_COLUMN.0) as i32 - left as i32,
        y: x11(output.y + LEFT_COLUMN.1) as i32 - top as i32,
        width: x11(LEFT_COLUMN.2) as u32 + left + right,
        height: x11(LEFT_COLUMN.3) as u32 + top + bottom,
    }
}

/// Draws [`framed`] into `window`, of `size`, and gives the client back: the window lives as
/// long as its client's connection.
fn draw_framed(seat: &mut X11Seat, client: X11Client, window: Window, size: Geometry) -> X11Client {
    let image = framed(size.width, size.height);
    step(&mut seat.compositor, client, move |client| {
        client.draw(window, &image)
    })
    .0
}

/// What the X11 window's client draws at `width` × `height` X11 pixels: [`MARGIN`]'s colour on
/// its frame extents, a toolkit's shadow, and [`pattern`] in its window geometry.
fn framed(width: u32, height: u32) -> X11Image {
    let [left, right, top, bottom] = FRAME_EXTENTS;
    let inside = (width - left - right, height - top - bottom);
    let content = pattern((inside.0 as i32, inside.1 as i32), COOL);
    let pixels = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .map(|(x, y)| {
            let in_geometry =
                (left..width - right).contains(&x) && (top..height - bottom).contains(&y);
            if in_geometry {
                rgb(content[((y - top) * inside.0 + x - left) as usize])
            } else {
                rgb(MARGIN)
            }
        })
        .collect();
    X11Image {
        width,
        height,
        pixels,
    }
}

/// What the output at `scale` must show of [`an_x11_window_with_a_geometry_offset`]'s window,
/// worked out from today's rule (`render/x11_surface.rs`).
struct WindowReference {
    /// The column, in the output's pixels: x, y, width, height.
    column: (u32, u32, u32, u32),
    /// The column's pixels, R, G, B, row by row.
    pixels: Vec<u8>,
    /// How far a channel may differ from them: 0 for a copy, 1 for the area filter, as its own
    /// stories check it (`x11_windows.rs`).
    tolerance: u8,
}

impl WindowReference {
    /// The reference on the output at `scale` for a window whose X11 rectangle is `x11`.
    fn new(scale: f64, x11: Geometry) -> WindowReference {
        let [left, _, top, _] = FRAME_EXTENTS;
        // X11 pixels in the output's pixels, computed as `x11_to_pixels` computes them.
        let in_pixels = |count: u32| f64::from(count) * scale / X11_SCALE;
        let offset = (in_pixels(left).ceil() as u32, in_pixels(top).ceil() as u32);
        let placed = (
            offset.0 + in_pixels(x11.width - left).round() as u32,
            offset.1 + in_pixels(x11.height - top).round() as u32,
        );
        let image = framed(x11.width, x11.height);
        let (surface, tolerance) = if scale == X11_SCALE {
            (image.pixels.concat(), 0)
        } else {
            (area_reference(&image, placed.0, placed.1), 1)
        };
        let column = (
            whole_pixels(LEFT_COLUMN.0, scale),
            whole_pixels(LEFT_COLUMN.1, scale),
            whole_pixels(LEFT_COLUMN.2, scale),
            whole_pixels(LEFT_COLUMN.3, scale),
        );
        let pixels = X11Image::crop(&surface, placed.0, (offset.0, offset.1, column.2, column.3));
        WindowReference {
            column,
            pixels,
            tolerance,
        }
    }

    /// Whether `frame`, a physical capture of the whole output, shows the reference in the
    /// column and the background everywhere else.
    fn shows(&self, frame: &CapturedFrame) -> bool {
        let (width, height) = (frame.mapping.width, frame.mapping.height);
        let image = frame.image();
        let (x, y, w, h) = self.column;
        let in_column = |px: u32, py: u32| (x..x + w).contains(&px) && (y..y + h).contains(&py);
        let background_around = (0..height)
            .flat_map(|py| (0..width).map(move |px| (px, py)))
            .filter(|&(px, py)| !in_column(px, py))
            .all(|(px, py)| {
                let start = ((py * width + px) * 3) as usize;
                image[start..start + 3] == BACKGROUND
            });
        background_around
            && largest_difference(&X11Image::crop(&image, width, self.column), &self.pixels)
                <= self.tolerance
    }
}

/// Which channel of a pattern takes each of its parts, as the channel's shift in `0xAARRGGBB`.
#[derive(Debug, Clone, Copy)]
struct Channels {
    across: u32,
    down: u32,
    checker: u32,
}

const RED_SHIFT: u32 = 16;
const GREEN_SHIFT: u32 = 8;
const BLUE_SHIFT: u32 = 0;

/// Red ramps across, green down, the checker in blue.
const WARM: Channels = Channels {
    across: RED_SHIFT,
    down: GREEN_SHIFT,
    checker: BLUE_SHIFT,
};
/// Blue ramps across, red down, the checker in green.
const COOL: Channels = Channels {
    across: BLUE_SHIFT,
    down: RED_SHIFT,
    checker: GREEN_SHIFT,
};
/// Green ramps across, blue down, the checker in red.
const GRASS: Channels = Channels {
    across: GREEN_SHIFT,
    down: BLUE_SHIFT,
    checker: RED_SHIFT,
};
/// Blue ramps across, green down, the checker in red.
const DUSK: Channels = Channels {
    across: BLUE_SHIFT,
    down: GREEN_SHIFT,
    checker: RED_SHIFT,
};

/// A toolkit's shadow: opaque magenta, which no pattern's pixel is.
const MARGIN: u32 = 0xFFFF_00FF;

/// The rows along a pattern's top that hold squares of one pixel.
const FINE_ROWS: u32 = 6;
/// The side of a pattern's checker's squares, in pixels.
const CHECKER_CELL: u32 = 8;

/// `index` of `count`, from 0 to 255.
fn ramp(index: u32, count: u32) -> u32 {
    index * 255 / count.saturating_sub(1).max(1)
}

/// `width` × `height` opaque pixels, `0xAARRGGBB` row by row: a ramp across, a ramp down and a
/// checker of 8-pixel squares, each in its channel of `channels`, under 6 rows of black and white
/// squares of one pixel along the top; so that a pixel moved, resampled or blended otherwise
/// changes, at sharp edges as on smooth ramps.
fn pattern((width, height): (i32, i32), channels: Channels) -> Vec<u32> {
    let (width, height) = (width as u32, height as u32);
    let mut pixels = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        for x in 0..width {
            let pixel = if y < FINE_ROWS {
                if (x + y).is_multiple_of(2) {
                    0x00FF_FFFF
                } else {
                    0
                }
            } else {
                let checker = if (x / CHECKER_CELL + y / CHECKER_CELL).is_multiple_of(2) {
                    0x30
                } else {
                    0xD0
                };
                ramp(x, width) << channels.across
                    | ramp(y, height) << channels.down
                    | checker << channels.checker
            };
            pixels.push(0xFF00_0000 | pixel);
        }
    }
    pixels
}

/// [`pattern`] at an alpha that ramps across from 0x30 to 0xD0, premultiplied, as `wl_shm`'s
/// ARGB8888 is.
fn translucent_pattern(size: (i32, i32), channels: Channels) -> Vec<u32> {
    let width = size.0 as u32;
    pattern(size, channels)
        .into_iter()
        .enumerate()
        .map(|(index, pixel)| {
            let x = index as u32 % width;
            let alpha = 0x30 + ramp(x, width) * 0xA0 / 255;
            let premultiplied =
                |shift: u32| ((((pixel >> shift) & 0xFF) * alpha + 127) / 255) << shift;
            alpha << 24
                | premultiplied(RED_SHIFT)
                | premultiplied(GREEN_SHIFT)
                | premultiplied(BLUE_SHIFT)
        })
        .collect()
}

/// The R, G and B of `pixel`, `0xAARRGGBB`.
fn rgb(pixel: u32) -> [u8; 3] {
    let [_, r, g, b] = pixel.to_be_bytes();
    [r, g, b]
}
