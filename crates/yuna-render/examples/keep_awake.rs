//! Keeps a GPU awake: draws a small image, waits for it, pauses [`PAUSE`], and again, until its
//! standard input closes. Between two frames of a light game the GPU has a pause, and the kernel's
//! count of a program's GPU time grows after one; the rivals' bench runs this beside every
//! compositor it measures in a game, so that none has that pause
//! ([ADR-0209](../../../docs/adr/0209-the-budgets-of-a-frame-and-memory-on-the-new-high-tier-a-game-measured-with-the-gpu-kept-awake.md)).
//!
//! ```sh
//! nix develop -c cargo build --release -p yuna-render --example keep_awake
//! nix develop -c target/release/examples/keep_awake /dev/dri/renderD128
//! ```
//!
//! It opens the render node named, never a display. It prints `ready` once the GPU has drawn its
//! first image. Its standard input closed, it ends: whoever started it cannot leave it behind.

#![allow(
    clippy::disallowed_methods,
    reason = "a program of the bench's, apart from Yuna: its thread is not one of Yuna's tasks (ADR-0152)"
)]

use std::error::Error;
use std::io::Read;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use yuna_colour::description::NamedPrimaries;
use yuna_colour::steps::{BlendFormat, BlendTarget, FinalSteps};
use yuna_render::{BufferInfo, ClientBuffers, Renderer, Vulkan};
use yuna_scene::{
    Batch, Colour, Effects, Filter, Latch, Owner, Scene, SceneId, ViewConfig, ZOrder,
};
use yuna_types::{BufferId, BufferRect, DeviceId, FrameId, Point, Rect, Scale, Transform};

/// Between an image drawn and the next. On an RX 9070 XT, beside a like load, the kernel's count
/// grew again from 1.5 ms (docs/measurements.md).
const PAUSE: Duration = Duration::from_micros(600);
/// The image's side, in pixels.
const SIDE: u32 = 256;
const FORMAT: BlendFormat = BlendFormat::Unorm8;
const PATIENCE: Duration = Duration::from_secs(10);

/// The scene is one plain colour: no client, no buffer.
struct NoBuffers;

impl ClientBuffers for NoBuffers {
    fn info(&mut self, _: BufferId) -> Option<BufferInfo<'_>> {
        None
    }

    fn copy(&mut self, _: BufferId, _: BufferRect, _: &mut [u8]) -> bool {
        false
    }
}

fn keep_awake(node: &str) -> Result<(), Box<dyn Error>> {
    let vulkan = Vulkan::load(false)?;
    let devices = vulkan.devices()?;
    let info = devices
        .iter()
        .find(|info| {
            matches!(info.id, DeviceId::Gpu { minor, .. }
                if node == format!("/dev/dri/renderD{minor}"))
        })
        .ok_or_else(|| format!("no Vulkan device draws on {node}"))?;
    let mut renderer = Renderer::open(&vulkan, info, &[FORMAT])?;
    if let Some(compiler) = renderer.compiler() {
        compiler.run()?;
    }
    let mut canvas = renderer.canvas((SIDE, SIDE), FORMAT, 1)?;

    let mut scene = Scene::new(SceneId(1));
    let mut effects = Effects::new();
    let mut batch = Batch::new();
    let whole = Rect::new(0.0, 0.0, f64::from(SIDE), f64::from(SIDE));
    let root = scene.new_node_id(Owner::Yuna);
    batch.create_group(root, None, ZOrder::Top);
    batch.set_size(root, whole.size());
    let fill = scene.new_node_id(Owner::Yuna);
    batch.create_fill(fill, Some(root), ZOrder::Top);
    batch.set_size(fill, whole.size());
    scene
        .apply(&batch, &mut effects)
        .map_err(|refusal| format!("the scene refuses its batch: {refusal:?}"))?;
    let view = scene
        .add_view(ViewConfig {
            root,
            origin: Point { x: 0.0, y: 0.0 },
            scale: Scale::ONE,
            transform: Transform::Normal,
            width: SIDE,
            height: SIDE,
            frames_in_flight: 1,
            steps: FinalSteps::NONE,
            target: BlendTarget::new(NamedPrimaries::Srgb.chromaticities(), FORMAT, 8)
                .ok_or("a blend target")?,
            filter: Filter::OUTPUT,
            copies: None,
        })
        .map_err(|refusal| format!("the scene refuses its view: {refusal:?}"))?;

    let ended = Arc::new(AtomicBool::new(false));
    let input_closed = Arc::clone(&ended);
    std::thread::spawn(move || {
        // Whatever is written is ignored; an error ends it as a close does.
        let _ = std::io::stdin().read_to_end(&mut Vec::new());
        input_closed.store(true, Ordering::Relaxed);
    });

    let mut frame = 0;
    while !ended.load(Ordering::Relaxed) {
        frame += 1;
        // Another colour each time: a scene left as it was gives nothing to draw.
        batch.clear();
        batch.set_colour(
            fill,
            Colour {
                red: if frame % 2 == 0 { 0.25 } else { 0.75 },
                green: 0.5,
                blue: 0.5,
                alpha: 1.0,
            },
        );
        scene
            .apply(&batch, &mut effects)
            .map_err(|refusal| format!("the scene refuses a colour: {refusal:?}"))?;
        let Ok(Latch::List(list)) = scene.latch(view, FrameId(frame), &mut effects) else {
            return Err("the view gave no list".into());
        };
        let drawn = renderer.draw(&list, &mut canvas, &mut NoBuffers)?;
        renderer.wait(&drawn, PATIENCE)?;
        scene.return_list(list, &mut effects);
        if frame == 1 {
            println!("ready");
        }
        std::thread::sleep(PAUSE);
    }
    Ok(())
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [node] = arguments.as_slice() else {
        eprintln!("usage: keep_awake /dev/dri/renderD<minor>");
        return ExitCode::FAILURE;
    };
    match keep_awake(node) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("keep_awake: {error}");
            ExitCode::FAILURE
        }
    }
}
