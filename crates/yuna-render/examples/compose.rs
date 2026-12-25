//! What a frame costs: scenes of windows composed at an output's size, in 8 bits and in 10, timed
//! on the processor (`Renderer::draw`) and on the GPU (its own timestamps), with no compositor.
//!
//! ```sh
//! nix develop -c cargo build --release -p yuna-render --example compose
//! nix develop -c target/release/examples/compose --list
//! nix develop -c target/release/examples/compose [--device N] [--size 3840x2160] [--frames 500]
//! ```
//!
//! It opens a render node, never a display. Which devices it sees is the Vulkan loader's: outside
//! the shell's own drivers, name the system's (`VK_DRIVER_FILES`, docs/owner-runs.md).
//!
//! The cases, each window a surface of its own buffer, whole opaque unless said, in a grid 24
//! pixels apart over a background, its corners rounded at 12:
//!
//! - `1`, `6`, `15 windows`: their buffers shown pixel for pixel, the whole output drawn;
//! - `15 translucent`: the same at opacity 0.9;
//! - `15 smaller`: buffers of 1.5 times their windows' sides, through the area filter;
//! - `15 larger`: buffers of 2/3 of them, through the bilinear filter;
//! - `15 stepped`: with night light, so through the intermediate image and the last pass;
//! - `a small commit`: 15 windows, 256 by 256 pixels of one changed, copied and drawn alone;
//! - `a whole upload`: one window, every pixel of its buffer changed and copied.
//!
//! Frames are drawn one at a time, each waited for, the two formats and the cases in turn, so that
//! a burst of load falls on all alike. Before them it times what a start costs: the device opened,
//! the pipelines compiled, each case's first frame against its second. After them it prints the
//! memory held and what the machine's other programs used meanwhile, of the processor and of the
//! GPU, read by `yuna_bench::machine`, and whether that disturbed the run.

use std::error::Error;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use drm_fourcc::DrmFourcc;
use yuna_bench::machine::{MachineState, MachineWatch};
use yuna_colour::description::NamedPrimaries;
use yuna_colour::steps::{BlendFormat, BlendTarget, ChannelGains, FinalSteps};
use yuna_render::{BufferInfo, BufferPixels, Canvas, ClientBuffers, Renderer, Vulkan};
use yuna_scene::{
    Batch, BufferSize, Colour, Effects, Filter, Latch, NewBuffer, NodeId, Owner, Scene, SceneId,
    ViewConfig, ViewId, ZOrder,
};
use yuna_types::{
    BufferId, BufferRect, ClientId, DeviceId, FrameId, Point, Rect, Scale, Transform,
};

const FORMATS: [BlendFormat; 2] = [BlendFormat::Unorm8, BlendFormat::Unorm10];
const CASES: [&str; 9] = [
    "1 window",
    "6 windows",
    "15 windows",
    "15 translucent",
    "15 smaller",
    "15 larger",
    "15 stepped",
    "a small commit",
    "a whole upload",
];
/// The frames drawn of each case before any is timed.
const WARM_UP: usize = 20;
/// Between two windows, and around them all, in pixels.
const GAP: u32 = 24;
const RADIUS: f64 = 12.0;
const PATIENCE: Duration = Duration::from_secs(10);
/// The side of a small commit's square.
const COMMIT: u32 = 256;

/// Every client's memory: the same pixels, as large as the largest buffer.
struct Pixels(Vec<u8>);

impl ClientBuffers for Pixels {
    fn info(&mut self, _: BufferId) -> Option<BufferInfo<'_>> {
        Some(BufferInfo {
            pixels: BufferPixels::Copied(DrmFourcc::Xrgb8888),
            owner: Owner::Client(ClientId(1)),
        })
    }

    fn copy(&mut self, _: BufferId, rect: BufferRect, into: &mut [u8]) -> bool {
        // Row by row, as from a buffer wider than the part copied.
        let row = 4 * rect.width as usize;
        for (at, into) in into.chunks_exact_mut(row).enumerate() {
            let Some(from) = self.0.get(at * row..(at + 1) * row) else {
                return false;
            };
            into.copy_from_slice(from);
        }
        true
    }
}

/// One case in one format: a scene, its view and its canvas, and its frames' times.
struct Bench {
    case: &'static str,
    format: BlendFormat,
    scene: Scene,
    batch: Batch,
    effects: Effects,
    view: ViewId,
    windows: Vec<(NodeId, NewBuffer)>,
    canvas: Canvas,
    frame: u64,
    processor: Vec<Duration>,
    copies: Vec<Duration>,
    drawing: Vec<Duration>,
}

/// The windows' places, in a grid of `columns` by `rows` that fills an output of `size`.
fn grid(size: (u32, u32), columns: u32, rows: u32) -> Vec<Rect> {
    let side = |length: u32, count: u32| (length.saturating_sub((count + 1) * GAP) / count).max(1);
    let (width, height) = (side(size.0, columns), side(size.1, rows));
    (0..rows)
        .flat_map(|row| (0..columns).map(move |column| (column, row)))
        .map(|(column, row)| {
            Rect::new(
                f64::from(GAP + column * (width + GAP)),
                f64::from(GAP + row * (height + GAP)),
                f64::from(width),
                f64::from(height),
            )
        })
        .collect()
}

impl Bench {
    fn new(
        case: &'static str,
        format: BlendFormat,
        size: (u32, u32),
        renderer: &Renderer,
        buffers: &mut u64,
    ) -> Result<Bench, Box<dyn Error>> {
        // Each case takes one buffer's name at least: no two scenes have the same.
        let mut scene = Scene::new(SceneId(*buffers));
        let mut effects = Effects::new();
        let mut batch = Batch::new();
        let root = scene.new_node_id(Owner::Yuna);
        batch.create_group(root, None, ZOrder::Top);
        let whole = Rect::new(0.0, 0.0, f64::from(size.0), f64::from(size.1));
        batch.set_size(root, whole.size());
        let background = scene.new_node_id(Owner::Yuna);
        batch.create_fill(background, Some(root), ZOrder::Top);
        batch.set_size(background, whole.size());
        batch.set_colour(
            background,
            Colour {
                red: 0.1,
                green: 0.11,
                blue: 0.13,
                alpha: 1.0,
            },
        );
        batch.set_opaque_region(background, &[whole]);
        let (columns, rows) = match case {
            "1 window" | "a whole upload" => (1, 1),
            "6 windows" => (3, 2),
            _ => (5, 3),
        };
        let ratio = match case {
            "15 smaller" => 1.5,
            "15 larger" => 2.0 / 3.0,
            _ => 1.0,
        };
        let mut windows = Vec::new();
        for place in grid(size, columns, rows) {
            let node = scene.new_node_id(Owner::Client(ClientId(1)));
            batch.create_surface(node, Some(root), ZOrder::Top);
            batch.set_position(
                node,
                Point {
                    x: place.x,
                    y: place.y,
                },
            );
            batch.set_size(node, place.size());
            batch.set_corner_radius(node, RADIUS);
            batch.set_opaque_region(node, &[Rect::new(0.0, 0.0, place.w, place.h)]);
            if case == "15 translucent" {
                batch.set_opacity(node, 0.9);
            }
            let side = |length: f64| (length * ratio).round() as u32;
            let (width, height) = (side(place.w), side(place.h));
            *buffers += 1;
            let buffer = NewBuffer {
                id: BufferId(*buffers),
                size: BufferSize { width, height },
                bytes: 4 * u64::from(width) * u64::from(height),
            };
            batch.set_buffer(node, Some(buffer), 1, &[]);
            windows.push((node, buffer));
        }
        scene
            .apply(&batch, &mut effects)
            .map_err(|refusal| format!("the scene refuses its batch: {refusal:?}"))?;
        batch.clear();
        let mut steps = FinalSteps::NONE;
        if case == "15 stepped" {
            steps.night_light = ChannelGains::new([1.0, 0.8, 0.6]);
        }
        let alpha = if format == BlendFormat::Unorm8 { 8 } else { 2 };
        let config = ViewConfig {
            root,
            origin: Point { x: 0.0, y: 0.0 },
            scale: Scale::ONE,
            transform: Transform::Normal,
            width: size.0,
            height: size.1,
            frames_in_flight: 1,
            steps,
            target: BlendTarget::new(NamedPrimaries::Srgb.chromaticities(), format, alpha)
                .ok_or("a blend target")?,
            filter: Filter::OUTPUT,
            copies: None,
        };
        let view = scene
            .add_view(config)
            .map_err(|refusal| format!("the scene refuses its view: {refusal:?}"))?;
        Ok(Bench {
            case,
            format,
            scene,
            batch,
            effects,
            view,
            windows,
            canvas: renderer.canvas(size, format, 1)?,
            frame: 0,
            processor: Vec::new(),
            copies: Vec::new(),
            drawing: Vec::new(),
        })
    }

    /// Draws the case's next frame and waits for it.
    fn run(&mut self, renderer: &mut Renderer, pixels: &mut Pixels) -> Result<(), Box<dyn Error>> {
        self.frame += 1;
        let (node, buffer) = self.windows[0];
        let BufferSize { width, height } = buffer.size;
        let changed = match self.case {
            "a small commit" => BufferRect {
                x: 64,
                y: 64,
                width: COMMIT,
                height: COMMIT,
            },
            "a whole upload" => BufferRect {
                x: 0,
                y: 0,
                width,
                height,
            },
            _ => {
                // Any change that gives a list: the canvas is drawn whole below.
                BufferRect {
                    x: 0,
                    y: 0,
                    width: 1,
                    height: 1,
                }
            }
        };
        self.batch.damage_surface(node, self.frame + 1, &[changed]);
        self.scene
            .apply(&self.batch, &mut self.effects)
            .map_err(|refusal| format!("the scene refuses a commit: {refusal:?}"))?;
        self.batch.clear();
        if self.case != "a small commit" {
            self.canvas.invalidate();
        }
        let latch = self
            .scene
            .latch(self.view, FrameId(self.frame), &mut self.effects);
        let Ok(Latch::List(list)) = latch else {
            return Err("the view gave no list".into());
        };
        let start = Instant::now();
        let frame = renderer.draw(&list, &mut self.canvas, pixels)?;
        let took = start.elapsed();
        renderer.wait(&frame, PATIENCE)?;
        let times = renderer.gpu_times(&self.canvas, &frame)?;
        self.scene.return_list(list, &mut self.effects);
        self.processor.push(took);
        if let Some(times) = times {
            self.copies.push(times.copies);
            self.drawing.push(times.drawing);
        }
        Ok(())
    }

    fn forget_times(&mut self) {
        self.processor.clear();
        self.copies.clear();
        self.drawing.clear();
    }
}

/// The median, the 99th percentile and the longest of `times`, in microseconds.
fn spread(times: &mut [Duration]) -> String {
    times.sort_unstable();
    let at = |share: usize| {
        times
            .get((times.len() * share / 100).min(times.len().saturating_sub(1)))
            .map_or("?".to_owned(), |time| {
                format!("{:.1}", time.as_secs_f64() * 1e6)
            })
    };
    format!("{} / {} / {}", at(50), at(99), at(100))
}

fn bits(format: BlendFormat) -> &'static str {
    match format {
        BlendFormat::Unorm8 => "8 bits",
        BlendFormat::Unorm10 => "10 bits",
        BlendFormat::Float16 => "floats",
    }
}

fn milliseconds(time: Duration) -> f64 {
    time.as_secs_f64() * 1e3
}

fn measure(device: usize, size: (u32, u32), frames: usize) -> Result<(), Box<dyn Error>> {
    let start = Instant::now();
    let vulkan = Vulkan::load(false)?;
    let devices = vulkan.devices()?;
    let info = devices.get(device).ok_or("no such device: see --list")?;
    let mut renderer = Renderer::open(&vulkan, info, &FORMATS)?;
    let opened = start.elapsed();
    let start = Instant::now();
    if let Some(compiler) = renderer.compiler() {
        compiler.run()?;
    }
    let compiled = start.elapsed();

    let largest = 4 * size.0 as usize * size.1 as usize * 9 / 4;
    let mut pixels = Pixels((0..largest).map(|at| (at * 31 % 251) as u8).collect());
    let mut buffers = 0;
    let mut benches = Vec::new();
    for case in CASES {
        for format in FORMATS {
            benches.push(Bench::new(case, format, size, &renderer, &mut buffers)?);
        }
    }
    // Each case's first frame and second, until the GPU is done: a driver may still compile, for
    // its own ends, when a pipeline is first used.
    let mut starts = Vec::new();
    for bench in &mut benches {
        let start = Instant::now();
        bench.run(&mut renderer, &mut pixels)?;
        let first = start.elapsed();
        let start = Instant::now();
        bench.run(&mut renderer, &mut pixels)?;
        starts.push((first, start.elapsed()));
    }
    for bench in &mut benches {
        for _ in 0..WARM_UP {
            bench.run(&mut renderer, &mut pixels)?;
        }
        bench.forget_times();
    }

    let node = match info.id {
        DeviceId::Gpu { minor, .. } => format!("/dev/dri/renderD{minor}"),
        DeviceId::Processor => String::new(),
    };
    let watch = MachineWatch::start(&node);
    let start = Instant::now();
    let count = benches.len();
    let mut clocks = Vec::new();
    for round in 0..frames {
        for offset in 0..count {
            benches[(round + offset) % count].run(&mut renderer, &mut pixels)?;
        }
        if round % (frames / 10).max(1) == 0 {
            clocks.extend(MachineState::read(&node).sclk_mhz);
        }
    }
    let took = start.elapsed();
    let load = watch.finish();

    println!(
        "{}, {} by {}: {frames} rounds in {:.1} s",
        info.name,
        size.0,
        size.1,
        took.as_secs_f64()
    );
    println!(
        "Opened in {:.1} ms, pipelines compiled in {:.1} ms",
        milliseconds(opened),
        milliseconds(compiled),
    );
    println!("Each case's first frame until it is done, then its second, in milliseconds:");
    for (bench, (first, second)) in benches.iter().zip(&starts) {
        print!(
            " {} in {}: {:.1}, {:.1};",
            bench.case,
            bits(bench.format),
            milliseconds(*first),
            milliseconds(*second)
        );
    }
    println!();
    println!("Microseconds: median / 99th percentile / longest");
    println!();
    println!("| Case | Output | Processor | GPU, copies | GPU, drawing |");
    println!("|---|---|---:|---:|---:|");
    for bench in &mut benches {
        println!(
            "| {} | {} | {} | {} | {} |",
            bench.case,
            bits(bench.format),
            spread(&mut bench.processor),
            spread(&mut bench.copies),
            spread(&mut bench.drawing),
        );
    }
    println!();
    println!("Memory, every case at once: {:?}", renderer.memory());
    println!("The GPU's clock, read ten times over the run: {clocks:?} MHz");
    let known = |value: Option<f64>| value.map_or("?".to_owned(), |value| format!("{value:.2}"));
    println!(
        "Other programs: {} cores on average, {} at most; {} % of the GPU's time on average, {} % at \
         most: {}",
        known(load.others_cpu_cores_mean),
        known(load.others_cpu_cores_max),
        known(load.others_gpu_percent_mean),
        known(load.others_gpu_percent_max),
        match load.disturbed {
            Some(true) => "disturbed",
            Some(false) => "quiet",
            None => "unknown",
        }
    );
    Ok(())
}

fn list() -> Result<(), Box<dyn Error>> {
    for (index, device) in Vulkan::load(false)?.devices()?.iter().enumerate() {
        println!("{index}: {} ({:?})", device.name, device.kind);
    }
    Ok(())
}

fn run(arguments: &[String]) -> Result<(), Box<dyn Error>> {
    if arguments == ["--list"] {
        return list();
    }
    let (mut device, mut size, mut frames) = (0, (3_840, 2_160), 500);
    let (pairs, rest) = arguments.as_chunks::<2>();
    for [name, value] in pairs {
        match name.as_str() {
            "--device" => device = value.parse()?,
            "--frames" => frames = value.parse::<usize>()?.max(1),
            "--size" => {
                let (width, height) = value.split_once('x').ok_or("a size: 3840x2160")?;
                size = (width.parse()?, height.parse()?);
            }
            other => return Err(format!("unknown argument {other}").into()),
        }
    }
    if let [left] = rest {
        return Err(format!("{left} takes a value").into());
    }
    if size.0 < 640 || size.1 < 400 {
        return Err("a size of 640x400 at least, which holds the small commit".into());
    }
    measure(device, size, frames)
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match run(&arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("compose: {error}");
            ExitCode::FAILURE
        }
    }
}
