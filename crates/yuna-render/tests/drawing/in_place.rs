//! Clients' dmabufs, read where they lie, on lavapipe, which reads any file as one.

use std::os::fd::AsFd;

use drm_fourcc::{DrmFormat, DrmFourcc, DrmModifier};
use yuna_colour::steps::BlendFormat;
use yuna_render::{Dmabuf, RenderError};
use yuna_types::{BufferRect, DeviceId, Rect, Transform};

use crate::common::{
    Buffer, Shared, Stage, all, assert_valid, draw, imports, noise, renderer, unnamed_file,
};

const SIZE: (u32, u32) = (40, 30);
const PLACE: Rect = Rect {
    x: 4.0,
    y: 3.0,
    w: 40.0,
    h: 30.0,
};

/// A stage that shows `buffer` as 1, at `PLACE`.
fn stage(buffer: Buffer) -> Stage {
    let mut stage = Stage::new((64, 48), 120);
    stage.surface(PLACE, 1, buffer);
    stage
}

fn noisy(seed: u32) -> Buffer {
    noise(
        SIZE,
        seed,
        BufferRect {
            x: 5,
            y: 5,
            width: 10,
            height: 10,
        },
    )
}

/// In each format of 32 bits a pixel, wherever its rows lie in its file.
#[test]
fn a_dmabuf_is_drawn_as_a_copy_of_it_is() {
    let mut renderer = renderer(&[BlendFormat::Unorm8, BlendFormat::Unorm10]);
    if !imports(&renderer) {
        return;
    }
    for (index, format) in [
        DrmFourcc::Argb8888,
        DrmFourcc::Xrgb8888,
        DrmFourcc::Abgr8888,
        DrmFourcc::Xbgr8888,
        DrmFourcc::Argb2101010,
        DrmFourcc::Xrgb2101010,
        DrmFourcc::Abgr2101010,
        DrmFourcc::Xbgr2101010,
    ]
    .into_iter()
    .enumerate()
    {
        let mut buffer = noisy(index as u32);
        buffer.format = format;
        if index >= 4 {
            for pixel in &mut buffer.pixels {
                *pixel = [pixel[0] * 4, pixel[1] * 4, pixel[2] * 4, 3];
            }
        }
        for (offset, padding) in [(0, 0), (256, 64)] {
            for blend in [BlendFormat::Unorm8, BlendFormat::Unorm10] {
                let images = [false, true].map(|shared| {
                    let mut stage = Stage::with((64, 48), 120, Transform::Normal, blend);
                    stage.surface(PLACE, 1, buffer.clone());
                    if shared {
                        stage.share(1, offset, padding);
                    }
                    stage.draw(&mut renderer)
                });
                let differs = images[0].differs(&images[1]);
                assert_eq!(
                    differs, None,
                    "{format:?} at {offset}, blended in {blend:?}"
                );
            }
        }
    }
}

/// 16-bit floats hold more than any copy: each colour is checked by its value.
#[test]
fn a_dmabuf_of_floats_is_drawn() {
    let mut renderer = renderer(&[BlendFormat::Unorm8]);
    if !imports(&renderer) {
        return;
    }
    // 1, 0.5, 0.25 and 1 as 16-bit floats.
    let pixel = [0x3C00u16, 0x3800, 0x3400, 0x3C00];
    let bytes: Vec<u8> = pixel.iter().flat_map(|half| half.to_le_bytes()).collect();
    let mut file = unnamed_file();
    std::io::Write::write_all(&mut file, &bytes.repeat(40 * 30)).expect("the pixels");
    for format in [DrmFourcc::Abgr16161616f, DrmFourcc::Xbgr16161616f] {
        let mut stage = stage(Buffer::of(SIZE, |_, _| [255, 128, 64, 255]));
        let shared = Shared {
            file: file.try_clone().expect("the file"),
            size: SIZE,
            format,
            offset: 0,
            stride: 40 * 8,
        };
        stage.buffers.shared.insert(stage.name(1), shared);
        let image = stage.draw(&mut renderer);
        let [red, green, blue, alpha] = image.at(20, 20);
        assert_eq!((red, blue, alpha), (255, 64, 255), "{format:?}");
        assert!((127..=128).contains(&green), "{format:?}: {green}");
    }
}

/// Its client draws in it again and says what changed: that part alone is drawn again, from the
/// one import.
#[test]
fn a_dmabuf_drawn_in_again_shows_its_new_pixels() {
    let mut renderer = renderer(&[BlendFormat::Unorm8]);
    if !imports(&renderer) {
        return;
    }
    let mut stage = Stage::new((64, 48), 120);
    let node = stage.surface(PLACE, 1, noisy(1));
    stage.share(1, 0, 0);
    let mut canvas = renderer
        .canvas((64, 48), BlendFormat::Unorm8, 1)
        .expect("a canvas");
    let list = stage.latch().expect("a frame");
    draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
    stage.give_back(list);

    let again = noisy(2);
    stage.attach(node, 1, again.clone(), &[all(SIZE)]);
    let name = stage.name(1);
    let shared = stage.buffers.shared.get_mut(&name).expect("shared");
    shared.write(&again);
    let list = stage.latch().expect("a second frame");
    let (_, image) = draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
    assert_eq!(image.departs_from(&list, &stage.buffers), None);
    stage.give_back(list);
    assert_eq!(stage.buffers.asked.len(), 1, "imported once");
    assert_valid();
}

/// Two surfaces show one dmabuf, each at a generation of its own: one import, taken and given back
/// once a frame.
#[test]
fn a_dmabuf_shown_by_two_surfaces_is_imported_once() {
    let mut renderer = renderer(&[BlendFormat::Unorm8]);
    if !imports(&renderer) {
        return;
    }
    let buffer = noisy(3);
    let mut stage = Stage::new((96, 48), 120);
    stage.surface(PLACE, 1, buffer.clone());
    stage.surface(Rect { x: 50.0, ..PLACE }, 1, buffer);
    stage.share(1, 0, 0);
    let mut canvas = renderer
        .canvas((96, 48), BlendFormat::Unorm8, 1)
        .expect("a canvas");
    let list = stage.latch().expect("a frame");
    let (frame, image) = draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
    assert_eq!((frame.missing, frame.imported), (0, 1));
    assert_eq!(image.departs_from(&list, &stage.buffers), None);
    stage.give_back(list);
    assert_eq!(stage.buffers.asked.len(), 1);
    assert_valid();
}

/// A dmabuf let go is no longer imported, nor counted; shown again under its name, it is imported
/// again. It counts as its client's memory, never as the renderer's.
#[test]
fn a_dmabuf_let_go_is_imported_again_when_it_is_shown_again() {
    let mut renderer = renderer(&[BlendFormat::Unorm8]);
    if !imports(&renderer) {
        return;
    }
    let mut stage = stage(noisy(4));
    stage.share(1, 0, 0);
    let first = stage.draw(&mut renderer);
    let memory = renderer.memory();
    assert!(memory.imported >= 40 * 30 * 4, "{memory:?}");
    assert_eq!(memory.textures, 0);
    assert_eq!(memory.total(), memory.targets + memory.transfers);

    renderer.forget(stage.name(1));
    assert_eq!(renderer.memory().imported, 0);

    stage.scene.draw_whole(stage.view).expect("a whole frame");
    let second = stage.draw(&mut renderer);
    assert_eq!(first.differs(&second), None);
    assert_eq!(stage.buffers.asked.len(), 2);
    drop(renderer);
    assert_valid();
}

/// What a device imports is what it is asked, no more: linear memory alone on lavapipe.
#[test]
fn lavapipe_imports_linear_memory_in_the_formats_drawn() {
    let renderer = renderer(&[BlendFormat::Unorm8]);
    if !imports(&renderer) {
        return;
    }
    let formats = renderer.dmabuf_formats();
    assert_eq!(formats.len(), 10, "{formats:?}");
    assert!(
        formats
            .iter()
            .all(|format| format.modifier == DrmModifier::Linear)
    );
}

/// Whatever a client says of its buffer is refused before the driver relies on it, and nothing is
/// left of it.
#[test]
fn a_dmabuf_that_is_not_what_its_client_says_is_refused() {
    let renderer = renderer(&[BlendFormat::Unorm8]);
    if !imports(&renderer) {
        return;
    }
    let shared = Shared::of(&noisy(5), 0, 0);
    renderer
        .check_dmabuf(&shared.dmabuf())
        .expect("the buffer as it is");
    type Change<'a> = Box<dyn FnOnce(&mut Dmabuf<'_>) + 'a>;
    let changes: Vec<(&str, Change<'_>)> = vec![
        (
            "another device",
            Box::new(|it| {
                it.device = DeviceId::Gpu {
                    major: 226,
                    minor: 128,
                }
            }),
        ),
        (
            "a modifier the device does not have",
            Box::new(|it| it.format.modifier = DrmModifier::from(0x0200_0000_0000_0001)),
        ),
        (
            "no modifier",
            Box::new(|it| it.format.modifier = DrmModifier::Invalid),
        ),
        (
            "a format not drawn",
            Box::new(|it| {
                it.format = DrmFormat {
                    code: DrmFourcc::Nv12,
                    modifier: DrmModifier::Linear,
                }
            }),
        ),
        ("no plane", Box::new(|it| it.planes.clear())),
        (
            "a plane too many",
            Box::new(|it| it.planes.push(it.planes[0])),
        ),
        ("no width", Box::new(|it| it.size.0 = 0)),
        ("no height", Box::new(|it| it.size.1 = 0)),
        (
            "larger than any image",
            Box::new(|it| it.size = (u32::MAX, 1)),
        ),
        ("a row too many", Box::new(|it| it.size.1 += 1)),
        (
            "a plane that starts past the end",
            Box::new(|it| it.planes[0].offset = u32::MAX),
        ),
        (
            "a plane that ends past the end",
            Box::new(|it| it.planes[0].offset = 256),
        ),
        (
            "rows too far apart",
            Box::new(|it| it.planes[0].stride *= 2),
        ),
    ];
    // Its rows lie in its file but for the padding of the last one, which the driver's image has.
    let padded = Shared::of(&noisy(3), 0, 64);
    let end = u64::from(padded.stride) * 30 - 64;
    padded.file.set_len(end).expect("a shorter file");
    let answer = renderer.check_dmabuf(&padded.dmabuf());
    assert!(
        matches!(answer, Err(RenderError::Refused(_))),
        "smaller than its image: {answer:?}"
    );
    // One pixel wider than any the renderer reads, in a file that holds it.
    let mut wide = Shared::of(&noisy(3), 0, 0);
    wide.size = (renderer.longest_side() + 1, 1);
    wide.stride = wide.size.0.next_multiple_of(64) * 4;
    wide.file.set_len(u64::from(wide.stride)).expect("a file");
    let answer = renderer.check_dmabuf(&wide.dmabuf());
    assert!(
        matches!(answer, Err(RenderError::Refused(_))),
        "a side too long: {answer:?}"
    );
    for (what, change) in changes {
        let mut dmabuf = shared.dmabuf();
        change(&mut dmabuf);
        let answer = renderer.check_dmabuf(&dmabuf);
        assert!(
            matches!(answer, Err(RenderError::Refused(_))),
            "{what}: {answer:?}"
        );
    }
    let mut nothing = shared.dmabuf();
    let empty = unnamed_file();
    nothing.planes[0].file = empty.as_fd();
    renderer.check_dmabuf(&nothing).expect_err("an empty file");
    assert_eq!(renderer.memory().imported, 0);
    drop(renderer);
    assert_valid();
}

/// A buffer the renderer cannot import is missing, as one that cannot be read is: what lies there
/// is drawn without it, and nothing fails.
#[test]
fn a_dmabuf_that_cannot_be_imported_is_missing_from_its_frame() {
    let mut renderer = renderer(&[BlendFormat::Unorm8]);
    if !imports(&renderer) {
        return;
    }
    let mut stage = stage(noisy(7));
    stage.share(1, 0, 0);
    let name = stage.name(1);
    // The name's size is not the buffer's: a client's object that changed under it.
    let shared = Shared::of(&noise((8, 8), 1, all((8, 8))), 0, 0);
    stage.buffers.shared.insert(name, shared);
    let mut canvas = renderer
        .canvas((64, 48), BlendFormat::Unorm8, 1)
        .expect("a canvas");
    let list = stage.latch().expect("a frame");
    let (frame, image) = draw(&mut renderer, &mut canvas, &list, &mut stage.buffers);
    assert!(frame.missing > 0);
    assert_eq!(image.at(20, 20), [0, 0, 0, 255]);
    stage.give_back(list);
    assert_valid();
}
