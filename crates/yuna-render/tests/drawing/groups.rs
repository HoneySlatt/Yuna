//! A group faded or rounded, joined as one picture (ADR-0217): what a window hides of itself never
//! shows, drawn straight into the view or apart, and what the images of the second cost.

use std::collections::VecDeque;

use yuna_colour::steps::BlendFormat;
use yuna_scene::{JoinedGroup, NodeId, Owner, RenderList, ZOrder};
use yuna_types::{BufferRect, Rect, Transform};

use crate::common::{Buffer, Image, PATIENCE, RED, Stage, assert_valid, draw, noise, renderer};

const GREEN: [u16; 4] = [0, 255, 0, 255];
const BLUE: [u16; 4] = [0, 0, 255, 255];

/// A window of a surface, green, and its subsurface, blue, over a red background.
struct Window {
    group: NodeId,
    surface: NodeId,
    subsurface: NodeId,
}

/// Writes a window whose box is `place`, its subsurface over the left half of it, whose client says
/// it is opaque or not: its pixels are either way.
fn window(stage: &mut Stage, under: NodeId, place: Rect, name: u64, told: bool) -> Window {
    let group = stage.scene.new_node_id(Owner::Yuna);
    stage.batch.create_group(group, Some(under), ZOrder::Top);
    stage.place(group, place);
    let mut show = |id: u64, width: f64, pixel: [u16; 4], told: bool| {
        let within = Rect::new(0.0, 0.0, width, place.h);
        let buffer = Buffer::of((width as u32, place.h as u32), |_, _| pixel);
        let node = stage.surface(within, id, buffer);
        stage.batch.move_node(node, Some(group), ZOrder::Top);
        if told {
            stage.batch.set_opaque_region(node, &[within]);
        }
        node
    };
    Window {
        group,
        surface: show(name, place.w, GREEN, true),
        subsurface: show(name + 1, place.w / 2.0, BLUE, told),
    }
}

/// The one group `list` names.
fn only(list: &RenderList) -> &JoinedGroup {
    let [group] = list.groups() else {
        panic!("one group: {:?}", list.groups());
    };
    group
}

/// Draws `stage` anew and gives its image, near its model, and whether its groups are apart.
fn drawn(stage: &mut Stage, format: BlendFormat) -> (Image, Vec<bool>) {
    let mut renderer = renderer(&[format]);
    let list = stage.latch().expect("a list");
    let mut canvas = renderer.canvas(list.size(), format, 1).expect("a canvas");
    let (_, image) = draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
    assert_eq!(image.departs_from(&list, &stage.buffers), None);
    let apart = list.groups().iter().map(|group| group.apart).collect();
    stage.give_back(list);
    assert_valid();
    (image, apart)
}

#[test]
fn a_half_opaque_window_over_its_subsurface_shows_nothing_it_hides() {
    for format in [BlendFormat::Unorm8, BlendFormat::Unorm10] {
        for told in [true, false] {
            let mut stage = Stage::with((40, 20), 120, Transform::Normal, format);
            stage.fill(Rect::new(0.0, 0.0, 40.0, 20.0), RED);
            let root = stage.root;
            let window = window(&mut stage, root, Rect::new(4.0, 4.0, 32.0, 12.0), 1, told);
            stage.batch.set_opacity(window.group, 0.5);
            let (image, apart) = drawn(&mut stage, format);
            // Only a client that does not say what hides needs an image.
            assert_eq!(apart, [!told]);
            let half = (image.highest / 2.0).round();
            for (x, shown, hidden) in [(8, 2, 1), (28, 1, 2)] {
                let pixel = image.at(x, 10);
                assert!((f64::from(pixel[0]) - half).abs() <= 1.0, "{pixel:?}");
                assert!((f64::from(pixel[shown]) - half).abs() <= 1.0, "{pixel:?}");
                assert_eq!(pixel[hidden], 0, "at {x}, told {told}: {pixel:?}");
            }
        }
    }
}

#[test]
fn a_rounded_window_shows_one_of_its_surfaces_at_each_pixel_of_its_corners() {
    for told in [true, false] {
        let mut stage = Stage::new((40, 40), 120);
        stage.fill(Rect::new(0.0, 0.0, 40.0, 40.0), RED);
        let root = stage.root;
        let window = window(&mut stage, root, Rect::new(4.0, 4.0, 32.0, 32.0), 1, told);
        stage.batch.set_corner_radius(window.group, 9.5);
        let (image, apart) = drawn(&mut stage, BlendFormat::Unorm8);
        assert_eq!(apart, [!told]);
        let mut cut = 0;
        for y in 4..36 {
            for x in 4..20 {
                let [red, green, blue, _] = image.at(x, y);
                assert_eq!(green, 0, "at ({x}, {y}): the surface behind the subsurface");
                assert!((254..=256).contains(&(red + blue)), "at ({x}, {y})");
                cut += u32::from(red > 0 && blue > 0);
            }
        }
        assert!(cut > 8, "{cut} pixels cut by the corners' edges");
    }
}

/// Inside the outer group's corner, the inner one cuts nothing: its corners lie elsewhere.
#[test]
fn a_faded_window_in_a_rounded_group_keeps_the_groups_corners() {
    let mut stage = Stage::new((60, 60), 120);
    let outer = stage.scene.new_node_id(Owner::Yuna);
    stage
        .batch
        .create_group(outer, Some(stage.root), ZOrder::Top);
    stage.place(outer, Rect::new(0.0, 0.0, 60.0, 60.0));
    stage.batch.set_corner_radius(outer, 8.0);
    // It covers the outer group's right corners, its own out of the view or away from them.
    let inner = window(
        &mut stage,
        outer,
        Rect::new(20.0, -30.0, 64.0, 120.0),
        1,
        true,
    );
    stage.batch.set_opacity(inner.group, 0.5);
    stage.batch.set_corner_radius(inner.group, 6.0);
    let (image, apart) = drawn(&mut stage, BlendFormat::Unorm8);
    assert_eq!(apart, [false, false]);
    assert_eq!(image.at(59, 0), [0, 0, 0, 255], "outside the outer corner");
    assert_eq!(image.at(59, 59), [0, 0, 0, 255], "outside the outer corner");
    assert_eq!(image.at(40, 30)[2], 128, "inside both");
}

#[test]
fn windows_drawn_apart_in_one_frame_share_an_image_and_each_keeps_its_own_picture() {
    let mut stage = Stage::new((120, 60), 120);
    stage.fill(Rect::new(0.0, 0.0, 120.0, 60.0), RED);
    let workspace = stage.scene.new_node_id(Owner::Yuna);
    stage
        .batch
        .create_group(workspace, Some(stage.root), ZOrder::Top);
    stage.place(workspace, Rect::new(0.0, 0.0, 120.0, 60.0));
    stage.batch.set_opacity(workspace, 0.75);
    for at in 0..5_u32 {
        let place = Rect::new(f64::from(at) * 21.0 + 1.0, f64::from(at) * 6.0, 30.0, 24.0);
        let window = window(&mut stage, workspace, place, u64::from(at) * 2 + 1, false);
        stage
            .batch
            .set_opacity(window.group, 0.4 + at as f32 / 10.0);
        stage.batch.set_corner_radius(window.group, 5.0);
    }
    // Near the model, which knows nothing of images.
    let (_, apart) = drawn(&mut stage, BlendFormat::Unorm8);
    assert_eq!(apart, [true; 6]);
}

#[test]
fn a_picture_holds_an_image_of_its_groups_size_while_one_is_drawn_apart() {
    let mut renderer = renderer(&[BlendFormat::Unorm8]);
    let mut stage = Stage::new((1_000, 600), 120);
    let root = stage.root;
    let window = window(
        &mut stage,
        root,
        Rect::new(0.0, 0.0, 700.0, 500.0),
        1,
        false,
    );
    let mut canvas = renderer
        .canvas((1_000, 600), BlendFormat::Unorm8, 1)
        .expect("a canvas");
    let bare = renderer.memory().targets;
    let mut held = |stage: &mut Stage| {
        let list = stage.latch().expect("a list");
        draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
        stage.give_back(list);
        renderer.memory().targets - bare
    };
    assert_eq!(held(&mut stage), 0, "a window neither faded nor rounded");
    // Rounded: its corners alone, a grain of 256 by 256 pixels.
    stage.batch.set_corner_radius(window.group, 20.0);
    let corners = held(&mut stage);
    assert!((262_144..400_000).contains(&corners), "{corners} bytes");
    // Faded: the window, its sides rounded up to 768 by 512.
    stage.batch.set_opacity(window.group, 0.5);
    let whole = held(&mut stage);
    assert!((1_572_864..1_800_000).contains(&whole), "{whole} bytes");
    // Rounded alone again: an image six times too large is not kept.
    stage.batch.set_opacity(window.group, 1.0);
    assert_eq!(held(&mut stage), corners);
    // Hidden whole: no larger one is made for what is not drawn.
    stage.batch.set_opacity(window.group, 0.5);
    let cover = stage.fill(Rect::new(0.0, 0.0, 1_000.0, 600.0), RED);
    assert_eq!(held(&mut stage), corners);
    stage.batch.destroy(cover);
    assert_eq!(held(&mut stage), whole);
    // Its client says what it hides: nothing to draw apart any more.
    let all = Rect::new(0.0, 0.0, 350.0, 500.0);
    stage.batch.set_opaque_region(window.subsurface, &[all]);
    assert_eq!(held(&mut stage), 0, "the image is let go");
    assert_valid();
}

#[test]
fn a_faded_window_that_lacks_a_buffer_is_black_there_and_faded_still() {
    let mut renderer = renderer(&[BlendFormat::Unorm8]);
    let mut stage = Stage::new((40, 20), 120);
    stage.fill(Rect::new(0.0, 0.0, 40.0, 20.0), RED);
    let root = stage.root;
    let window = window(&mut stage, root, Rect::new(0.0, 0.0, 40.0, 20.0), 1, true);
    stage.batch.set_opacity(window.group, 0.5);
    let surface = stage.name(1);
    stage.buffers.unreadable.push(surface);
    let list = stage.latch().expect("a list");
    assert_eq!(only(&list).entries, 1..3);
    assert_eq!(list.entries()[1].node, window.surface);
    let mut canvas = renderer
        .canvas((40, 20), BlendFormat::Unorm8, 1)
        .expect("a canvas");
    let (frame, image) = draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
    assert_eq!(frame.missing, 1);
    let near = |pixel: [u16; 4], blue: u16| {
        pixel[0].abs_diff(128) <= 1 && pixel[1] == 0 && pixel[2].abs_diff(blue) <= 1
    };
    assert!(near(image.at(30, 10), 0), "{:?}", image.at(30, 10));
    assert!(near(image.at(10, 10), 128), "{:?}", image.at(10, 10));
    stage.give_back(list);
    assert_valid();
}

/// A round window the view cuts: its corners shown narrow on one side and wide on the other, or low
/// and high, take no more of an image than what it shows, which is all an image is made for.
#[test]
fn corners_the_view_cuts_unequally_fit_in_their_image() {
    for (view, place) in [
        ((100, 200), Rect::new(-50.0, 0.0, 120.0, 120.0)),
        ((200, 100), Rect::new(0.0, -50.0, 120.0, 120.0)),
    ] {
        let mut stage = Stage::new(view, 120);
        stage.fill(
            Rect::new(0.0, 0.0, f64::from(view.0), f64::from(view.1)),
            RED,
        );
        let root = stage.root;
        let window = window(&mut stage, root, place, 1, false);
        stage.batch.set_corner_radius(window.group, 60.0);
        assert_eq!(drawn(&mut stage, BlendFormat::Unorm8).1, [true]);
    }
}

/// Groups drawn apart in turn, unlike in size: images are made and let go while the frame before,
/// which reads them, may still be out.
#[test]
fn pictures_images_come_and_go_with_frames_in_flight() {
    let mut stage = Stage::new((700, 700), 120);
    stage.configure(|config| config.frames_in_flight = 2);
    stage.fill(Rect::new(0.0, 0.0, 700.0, 700.0), RED);
    let root = stage.root;
    let mut groups = Vec::new();
    for (name, (width, height)) in [(1, (680, 680)), (3, (60, 60)), (5, (680, 40))] {
        let within = Rect::new(0.0, 0.0, f64::from(width), f64::from(height));
        let group = stage.scene.new_node_id(Owner::Yuna);
        stage.batch.create_group(group, Some(root), ZOrder::Top);
        stage.place(group, within);
        for layer in 0..2 {
            let clear = BufferRect {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            };
            let buffer = noise((width, height), layer, clear);
            let node = stage.surface(within, name + u64::from(layer), buffer);
            stage.batch.move_node(node, Some(group), ZOrder::Top);
        }
        groups.push(group);
    }
    let mut renderer = renderer(&[BlendFormat::Unorm8]);
    let mut canvas = renderer
        .canvas((700, 700), BlendFormat::Unorm8, 3)
        .expect("a canvas");
    let mut out = VecDeque::new();
    for turn in 0..24 {
        for (index, &group) in groups.iter().enumerate() {
            // One at a time, then none.
            let opacity = if turn % 4 == index { 0.5 } else { 0.0 };
            stage.batch.set_opacity(group, opacity);
        }
        let list = stage.latch().expect("a list");
        let apart = list.groups().iter().filter(|group| group.apart).count();
        assert_eq!(apart, usize::from(turn % 4 < groups.len()));
        let frame = renderer
            .draw(&list, &mut canvas, &mut stage.buffers)
            .expect("a frame");
        assert!(!frame.layered && frame.missing == 0, "{frame:?}");
        out.push_back((frame, list));
        if out.len() == 2
            && let Some((frame, list)) = out.pop_front()
        {
            renderer.wait(&frame, PATIENCE).expect("in time");
            stage.give_back(list);
        }
    }
    for (frame, list) in out {
        renderer.wait(&frame, PATIENCE).expect("in time");
        stage.give_back(list);
    }
    assert_valid();
}
