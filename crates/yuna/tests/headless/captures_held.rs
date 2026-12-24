//! Reference captures held beside the tests, for Stage 2a's parity
//! ([ADR-0139](../../../../docs/adr/0139-stage-2-in-three-gated-parts-2as-path-revised.md)): each
//! scene (`captures_held/scenes.rs`) is captured by a client of its seat through
//! `ext-image-copy-capture-v1`, and its pixels read from that client's own `wl_shm` buffer, which
//! Yuna fills from its readback (`SessionRenderer::read_pixels`, then `screencopy::copy_into_shm`). An X11
//! window's scene, on an agent's seat, captures its output itself, as an agent does, from the
//! same readback. The image is compared with a PNG held in `crates/yuna/tests/captures/`, class
//! by class (`captures_held/compare.rs`), so that a new scene or renderer must draw what today's
//! GLES path draws.
//!
//! A mismatch fails with one line per class: how many pixels changed, by how much on average and
//! at most, and how many are beyond the class's tolerance, the first named. So a change made on
//! purpose, a driver's new filter or a new way of blending, shows as the class it meant to move,
//! and a regression as one it did not. The image captured and a difference image go to a
//! temporary folder the failure names. A deliberate change rewrites the held images with
//! `YUNA_WRITE_CAPTURES=1`.
//!
//! The Vulkan renderer is held to the same images, but for the scenes it draws otherwise on
//! purpose, whose images are in `captures/vulkan/`.

mod compare;
mod scenes;

use std::path::{Path, PathBuf};
use std::time::Instant;

use compare::{Differences, Image, Region};
use scenes::{Captured, Scene};
use yuna::{OWNER_SEAT, RendererKind};

use crate::capture_client::{CaptureClient, Format};
use crate::renderer::test_renderer;
use crate::run_armed_deadlines;

/// Captures `scene`'s output as a client of its seat does, into a `wl_shm` buffer of ARGB8888,
/// and reads that buffer.
fn capture(scene: &mut Scene) -> Image {
    let compositor = &mut scene.compositor;
    let mode = compositor.output_descriptions()[0].mode;
    let (width, height) = (mode.width(), mode.height());
    let mut capture = CaptureClient::connect(compositor, OWNER_SEAT);
    let session = capture.start_session("HEADLESS-1");
    let frame = capture.capture(session, Format::Argb8888, width, height);
    capture.roundtrip(compositor);
    run_armed_deadlines(compositor);
    capture.roundtrip(compositor);
    assert_eq!(capture.session(session).buffer_size, Some((width, height)));
    assert!(
        capture.frame(frame).ready,
        "the capture failed: {:?}",
        capture.frame(frame)
    );
    // ARGB8888 is B, G, R, A in memory.
    let mut rgba = capture.image(frame, width, height);
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Image {
        width,
        height,
        rgba,
    }
}

/// Builds a scene with `build`, captures it, and compares the capture with the image held as
/// `name`; or rewrites that image when `YUNA_WRITE_CAPTURES` is set.
fn assert_held(name: &str, build: impl FnOnce() -> Scene) {
    let started = Instant::now();
    let mut scene = build();
    let image = capture(&mut scene);
    compare_with_held(name, started, &image, &scene.regions);
}

/// As [`assert_held`], for a scene that captures itself: an X11 window's, which waits on
/// Xwayland's own time.
fn assert_captured_held(name: &str, build: impl FnOnce() -> Captured) {
    let started = Instant::now();
    let captured = build();
    compare_with_held(name, started, &captured.image, &captured.regions);
}

/// Compares `image`, a capture of scene `name` whose pixels' classes are `regions`, with the
/// image held as `name`; or rewrites that image when `YUNA_WRITE_CAPTURES` is set. `started` is
/// when the scene began to be built.
fn compare_with_held(name: &str, started: Instant, image: &Image, regions: &[Region]) {
    let path = held_path(name);
    if std::env::var_os("YUNA_WRITE_CAPTURES").is_some() {
        write_held(name, image, regions);
        return;
    }
    let held = Image::read_png(&path).unwrap_or_else(|| {
        panic!(
            "no image is held for scene `{name}` at {}: write it with \
             `YUNA_WRITE_CAPTURES=1 cargo test -p yuna --test headless captures_held`",
            path.display()
        )
    });
    if (held.width, held.height) != (image.width, image.height) {
        let folder = write_failure(name, image, None);
        panic!(
            "the capture of scene `{name}` is {} × {} pixels, its held image {} × {} ({}); \
             the capture is in {}",
            image.width,
            image.height,
            held.width,
            held.height,
            path.display(),
            folder.display()
        );
    }
    let differences = Differences::of(&held, image, regions);
    if differences.hold() {
        // Each run's figures, seen with `--nocapture`: the spread of the renderer itself.
        print!(
            "{name}: {} ms\n{differences}",
            started.elapsed().as_millis()
        );
        return;
    }
    let difference = compare::difference_image(&held, image, regions);
    let folder = write_failure(name, image, Some(&difference));
    panic!(
        "the capture of scene `{name}` differs from its held image {} beyond a class's \
         tolerance:\n{differences}The image captured and the difference (magenta: beyond the \
         tolerance; yellow: within it) are in {}.\nIf the change is meant, rewrite the held \
         images with `YUNA_WRITE_CAPTURES=1 cargo test -p yuna --test headless captures_held`.",
        path.display(),
        folder.display()
    );
}

/// The held image of scene `name`: with Vulkan, its own where it draws the scene otherwise than
/// GLES, by the area filter (ADR-0206).
fn held_path(name: &str) -> PathBuf {
    let own = vulkans_own(name);
    if test_renderer() == RendererKind::Vulkan && own.exists() {
        own
    } else {
        shared(name)
    }
}

/// The held image of scene `name` that GLES draws, and Vulkan too unless it has its own.
fn shared(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/captures")
        .join(format!("{name}.png"))
}

/// Where Vulkan's own image of scene `name` is held.
fn vulkans_own(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/captures/vulkan")
        .join(format!("{name}.png"))
}

/// Holds `image` for scene `name`: GLES's as the shared one, Vulkan's as its own, and only where
/// it differs from the shared one beyond a class's tolerance.
fn write_held(name: &str, image: &Image, regions: &[Region]) {
    if test_renderer() == RendererKind::Gles {
        image.write_png(&shared(name));
        return;
    }
    let same = Image::read_png(&shared(name)).is_some_and(|shared| {
        (shared.width, shared.height) == (image.width, image.height)
            && Differences::of(&shared, image, regions).hold()
    });
    let own = vulkans_own(name);
    if !same {
        let folder = own.parent().expect("a folder of images");
        std::fs::create_dir_all(folder).expect("the folder of Vulkan's own images");
        image.write_png(&own);
    } else if own.exists() {
        std::fs::remove_file(&own).expect("an image no longer Vulkan's own is removed");
    }
}

/// Writes scene `name`'s capture, and its difference image if any, to a temporary folder of
/// this run's own, and returns the folder.
fn write_failure(name: &str, actual: &Image, difference: Option<&Image>) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("yuna-captures-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder for the failed captures");
    actual.write_png(&folder.join(format!("{name}.actual.png")));
    if let Some(difference) = difference {
        difference.write_png(&folder.join(format!("{name}.difference.png")));
    }
    folder
}

#[test]
fn opaque_columns_at_1() {
    assert_held("opaque_columns_at_1", || scenes::opaque_columns(1.0));
}

#[test]
fn opaque_columns_at_1_5() {
    assert_held("opaque_columns_at_1_5", || scenes::opaque_columns(1.5));
}

#[test]
fn a_translucent_window_over_another() {
    assert_held(
        "a_translucent_window_over_another",
        scenes::a_translucent_window_over_another,
    );
}

#[test]
fn buffers_resampled_at_1_5() {
    assert_held("buffers_resampled_at_1_5", scenes::buffers_resampled_at_1_5);
}

#[test]
fn subsurfaces_stacked_and_cut_to_their_window() {
    assert_held(
        "subsurfaces_stacked_and_cut_to_their_window",
        scenes::subsurfaces_stacked_and_cut_to_their_window,
    );
}

#[test]
fn a_popup_over_its_window() {
    assert_held("a_popup_over_its_window", scenes::a_popup_over_its_window);
}

#[test]
fn fullscreen_at_1() {
    assert_held("fullscreen_at_1", || scenes::fullscreen(1.0));
}

#[test]
fn fullscreen_at_1_5() {
    assert_held("fullscreen_at_1_5", || scenes::fullscreen(1.5));
}

#[test]
fn subsurfaces_side_by_side_at_1_25() {
    assert_held("subsurfaces_side_by_side_at_1_25", || {
        scenes::subsurfaces_side_by_side(1.25)
    });
}

#[test]
fn subsurfaces_side_by_side_at_1_5() {
    assert_held("subsurfaces_side_by_side_at_1_5", || {
        scenes::subsurfaces_side_by_side(1.5)
    });
}

#[test]
fn a_wayland_window_with_a_geometry_offset_at_1_25() {
    assert_held("a_wayland_window_with_a_geometry_offset_at_1_25", || {
        scenes::a_wayland_window_with_a_geometry_offset(1.25)
    });
}

#[test]
fn a_wayland_window_with_a_geometry_offset_at_1_5() {
    assert_held("a_wayland_window_with_a_geometry_offset_at_1_5", || {
        scenes::a_wayland_window_with_a_geometry_offset(1.5)
    });
}

#[test]
fn an_x11_window_with_a_geometry_offset_at_1_25() {
    assert_captured_held("an_x11_window_with_a_geometry_offset_at_1_25", || {
        scenes::an_x11_window_with_a_geometry_offset(1.25)
    });
}

#[test]
fn an_x11_window_with_a_geometry_offset_at_1_5() {
    assert_captured_held("an_x11_window_with_a_geometry_offset_at_1_5", || {
        scenes::an_x11_window_with_a_geometry_offset(1.5)
    });
}
