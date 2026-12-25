//! What the tests share: Vulkan on lavapipe, a scene with one view, the clients' buffers it shows,
//! and a plain model of what a list's pixels are, in 64-bit floats.

#![expect(
    unsafe_code,
    reason = "Vulkan's loader reads its driver and its layers from the environment alone, set once; \
              and the kernel makes a dma-buf by a call rustix has no function for"
)]

use std::collections::HashMap;
use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::ops::Range;
use std::os::fd::{AsFd, BorrowedFd, FromRawFd, OwnedFd};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use drm_fourcc::{DrmFormat, DrmFourcc, DrmModifier};
use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create};
use rustix::ioctl::{Ioctl, IoctlOutput, Opcode, ioctl, opcode};
use yuna_colour::steps::{BlendFormat, BlendTarget, FinalSteps};
use yuna_render::{
    BufferInfo, BufferPixels, Canvas, ClientBuffers, DeviceInfo, Dmabuf, DmabufPlane, Frame,
    QueuePriority, Renderer, Vulkan,
};
use yuna_scene::{
    Batch, BufferSize, Colour, Content, Effects, Entry, Filter, JoinedGroup, Latch, NewBuffer,
    NodeId, Owner, RenderList, Scene, SceneId, ViewConfig, ViewId, ZOrder,
};
use yuna_types::{
    BufferId, BufferRect, ClientId, DeviceId, DeviceRect, FrameId, PixelRect, Point, Rect, Scale,
    Size, Transform,
};

/// Long enough for lavapipe on a loaded machine.
pub const PATIENCE: Duration = Duration::from_secs(20);

/// The render node of the GPU to draw on rather than lavapipe, such as `renderD128`: named by
/// `YUNA_DRAW_ON`, which `scripts/compare-devices.py` sets and `scripts/check.sh` never does.
fn asked_gpu() -> Option<u32> {
    let node = std::env::var("YUNA_DRAW_ON").ok()?;
    let minor = node.strip_prefix("renderD").and_then(|n| n.parse().ok());
    Some(minor.unwrap_or_else(|| panic!("YUNA_DRAW_ON={node}: expected renderD128 or the like")))
}

/// Vulkan with its validation layer, seeing lavapipe alone, or Mesa's drivers for a GPU asked.
pub fn vulkan() -> &'static Vulkan {
    static VULKAN: OnceLock<Vulkan> = OnceLock::new();
    VULKAN.get_or_init(|| {
        let shell = |name: &str| {
            std::env::var(name).unwrap_or_else(|_| panic!("{name}: run inside `nix develop`"))
        };
        for (name, value) in [
            (
                "VK_DRIVER_FILES",
                shell(match asked_gpu() {
                    Some(_) => "YUNA_VULKAN_DRIVERS",
                    None => "YUNA_LAVAPIPE_ICD",
                }),
            ),
            ("VK_LAYER_PATH", shell("YUNA_VULKAN_LAYERS")),
            ("VK_LOADER_LAYERS_DISABLE", "~implicit~".to_owned()),
        ] {
            // SAFETY: only C code reads the environment without Rust's lock, and here that is
            // Vulkan's loader and drivers, which no thread calls before this returns.
            unsafe { std::env::set_var(name, value) };
        }
        Vulkan::load(true).expect("the shell's loader and validation layer")
    })
}

/// A renderer on lavapipe, or on the GPU asked.
pub fn renderer(formats: &[BlendFormat]) -> Renderer {
    renderer_of(formats, QueuePriority::Normal)
}

/// The same, its queue of `priority` if the driver grants it.
pub fn renderer_of(formats: &[BlendFormat], priority: QueuePriority) -> Renderer {
    let devices = vulkan().devices().expect("the devices");
    let wanted = |device: &&DeviceInfo| match asked_gpu() {
        Some(asked) => matches!(device.id, DeviceId::Gpu { minor, .. } if minor == asked),
        None => device.id == DeviceId::Processor,
    };
    let device = devices.iter().find(wanted).expect("the device");
    Renderer::open(vulkan(), device, formats, priority).expect("a renderer")
}

/// Fails if the validation layer found a fault in anything the tests asked of Vulkan so far.
pub fn assert_valid() {
    let messages = vulkan().validation_messages();
    assert!(messages.is_empty(), "{}", messages.join("\n\n"));
}

/// A client's buffer: 4 bytes a pixel.
#[derive(Debug, Clone)]
pub struct Buffer {
    pub format: DrmFourcc,
    pub client: u64,
    pub width: u32,
    pub height: u32,
    /// Red, green, blue and alpha of each pixel, premultiplied, as whole levels: from 0 to 255, or
    /// in the formats of 10 bits from 0 to 1,023, their alpha from 0 to 3.
    pub pixels: Vec<[u16; 4]>,
}

impl Buffer {
    /// A buffer of 8 bits, whose pixels `at` gives.
    pub fn of((width, height): (u32, u32), at: impl Fn(u32, u32) -> [u16; 4]) -> Buffer {
        Buffer {
            format: DrmFourcc::Argb8888,
            client: 1,
            width,
            height,
            pixels: (0..height)
                .flat_map(|y| (0..width).map(move |x| (x, y)))
                .map(|(x, y)| at(x, y))
                .collect(),
        }
    }

    pub fn at(&self, x: u32, y: u32) -> [u16; 4] {
        self.pixels[(y * self.width + x) as usize]
    }

    /// A pixel from 0 to 1, as the format says: opaque without alpha.
    fn value(&self, x: u32, y: u32) -> [f64; 4] {
        let [red, green, blue, alpha] = self.at(x, y).map(f64::from);
        let (highest, highest_alpha) = if self.deep() {
            (1023.0, 3.0)
        } else {
            (255.0, 255.0)
        };
        let opaque = matches!(
            self.format,
            DrmFourcc::Xrgb8888
                | DrmFourcc::Xbgr8888
                | DrmFourcc::Xrgb2101010
                | DrmFourcc::Xbgr2101010
        );
        let alpha = if opaque { 1.0 } else { alpha / highest_alpha };
        [red / highest, green / highest, blue / highest, alpha]
    }

    fn deep(&self) -> bool {
        matches!(
            self.format,
            DrmFourcc::Argb2101010
                | DrmFourcc::Xrgb2101010
                | DrmFourcc::Abgr2101010
                | DrmFourcc::Xbgr2101010
        )
    }

    /// A pixel's bytes in its format, a little-endian 32-bit number.
    fn bytes(&self, x: u32, y: u32) -> [u8; 4] {
        let [red, green, blue, alpha] = self.at(x, y).map(u32::from);
        let (high, low) = match self.format {
            DrmFourcc::Argb8888
            | DrmFourcc::Xrgb8888
            | DrmFourcc::Argb2101010
            | DrmFourcc::Xrgb2101010 => (red, blue),
            _ => (blue, red),
        };
        let bits = if self.deep() { 10 } else { 8 };
        (alpha << (3 * bits) | high << (2 * bits) | green << bits | low).to_le_bytes()
    }
}

/// A buffer the device reads where it lies: rows of pixels one after the other, the linear modifier.
#[derive(Debug)]
pub struct Shared {
    pub memory: SharedMemory,
    pub size: (u32, u32),
    pub format: DrmFourcc,
    pub offset: u32,
    pub stride: u32,
}

impl Shared {
    /// `buffer`'s pixels, `offset` bytes into its memory, at least `padding` bytes after each row.
    pub fn of(buffer: &Buffer, offset: u32, padding: u32) -> Shared {
        let stride = stride(buffer.width * 4 + padding);
        let length = u64::from(offset) + u64::from(stride) * u64::from(buffer.height);
        let mut shared = Shared {
            memory: SharedMemory::of(length),
            size: (buffer.width, buffer.height),
            format: buffer.format,
            offset,
            stride,
        };
        shared.write(buffer);
        shared
    }

    /// Draws `buffer` in it, of its own size, as its client does.
    pub fn write(&mut self, buffer: &Buffer) {
        assert_eq!(self.size, (buffer.width, buffer.height));
        let mut bytes = vec![0xA5; self.offset as usize];
        for y in 0..buffer.height {
            bytes.extend((0..buffer.width).flat_map(|x| buffer.bytes(x, y)));
            bytes.resize(
                bytes.len() + (self.stride - buffer.width * 4) as usize,
                0xA5,
            );
        }
        self.memory.write(&bytes);
    }

    pub fn dmabuf(&self) -> Dmabuf<'_> {
        Dmabuf {
            device: asked_gpu().map_or(DeviceId::Processor, |minor| DeviceId::Gpu {
                major: DRM_MAJOR,
                minor,
            }),
            size: self.size,
            format: DrmFormat {
                code: self.format,
                modifier: DrmModifier::Linear,
            },
            planes: vec![DmabufPlane {
                file: self.memory.shared(),
                offset: self.offset,
                stride: self.stride,
            }],
        }
    }
}

/// The device number every GPU's nodes share.
const DRM_MAJOR: u32 = 226;

/// `bytes`, or as many more as a GPU asks between the rows of a linear image.
pub fn stride(bytes: u32) -> u32 {
    match asked_gpu() {
        Some(_) => bytes.next_multiple_of(256),
        None => bytes,
    }
}

/// Memory a client draws in and shares: a plain file for lavapipe, which reads any as a dma-buf; a
/// dma-buf of the kernel's for a GPU, whose driver takes nothing else, in whole pages.
#[derive(Debug)]
pub struct SharedMemory {
    file: File,
    dmabuf: Option<OwnedFd>,
}

impl SharedMemory {
    /// `length` bytes, or on a GPU the pages that hold them.
    pub fn of(length: u64) -> SharedMemory {
        const PAGE: u64 = 4096;
        if asked_gpu().is_none() {
            let file = unnamed_file();
            file.set_len(length).expect("the file's length");
            return SharedMemory { file, dmabuf: None };
        }
        let length = length.next_multiple_of(PAGE);
        let file = memfd_create(
            "yuna-render",
            MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
        )
        .expect("a memfd");
        let file = File::from(file);
        file.set_len(length).expect("the file's length");
        // The kernel keeps its pages for the dma-buf: it asks that they never go.
        fcntl_add_seals(&file, SealFlags::SHRINK).expect("a seal");
        let maker = File::options()
            .read(true)
            .write(true)
            .open("/dev/udmabuf")
            .expect("/dev/udmabuf, which makes dma-bufs, opens");
        let ask = MakeDmabuf {
            memfd: file.as_fd(),
            flags: MakeDmabuf::CLOEXEC,
            offset: 0,
            length,
        };
        // SAFETY: `/dev/udmabuf` defines this call, which reads the structure and writes nothing.
        let dmabuf = unsafe { ioctl(&maker, ask) }.expect("a dma-buf");
        SharedMemory {
            file,
            dmabuf: Some(dmabuf),
        }
    }

    /// Writes `bytes` at its start.
    pub fn write(&mut self, bytes: &[u8]) {
        self.file
            .seek(SeekFrom::Start(0))
            .expect("the file's start");
        self.file.write_all(bytes).expect("the bytes written");
    }

    /// What its client gives of it.
    pub fn shared(&self) -> BorrowedFd<'_> {
        match &self.dmabuf {
            Some(dmabuf) => dmabuf.as_fd(),
            None => self.file.as_fd(),
        }
    }
}

/// `UDMABUF_CREATE` and its `struct udmabuf_create` (`linux/udmabuf.h`): makes a dma-buf of the
/// pages of a memfd.
#[repr(C)]
struct MakeDmabuf<'a> {
    memfd: BorrowedFd<'a>,
    flags: u32,
    offset: u64,
    length: u64,
}

impl MakeDmabuf<'_> {
    /// `UDMABUF_FLAGS_CLOEXEC`.
    const CLOEXEC: u32 = 1;
}

// SAFETY: the structure is the kernel's own, a descriptor being its number; the call reads it, and
// returns a descriptor made for its caller.
unsafe impl Ioctl for MakeDmabuf<'_> {
    type Output = OwnedFd;

    const IS_MUTATING: bool = false;

    fn opcode(&self) -> Opcode {
        opcode::write::<MakeDmabuf<'_>>(b'u', 0x42)
    }

    fn as_ptr(&mut self) -> *mut std::ffi::c_void {
        std::ptr::from_mut(self).cast()
    }

    unsafe fn output_from_ptr(
        made: IoctlOutput,
        _: *mut std::ffi::c_void,
    ) -> rustix::io::Result<OwnedFd> {
        // SAFETY: the call succeeded, and what it returns is a descriptor no one else owns.
        Ok(unsafe { OwnedFd::from_raw_fd(made) })
    }
}

/// An empty file, on no path once this returns.
pub fn unnamed_file() -> File {
    static FILES: AtomicU64 = AtomicU64::new(0);
    let number = FILES.fetch_add(1, Ordering::Relaxed);
    let name = format!("yuna-render-{}-{number}", std::process::id());
    let path = std::env::temp_dir().join(name);
    let file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .expect("a file");
    std::fs::remove_file(path).expect("its name taken off");
    file
}

/// Whether `renderer` imports [`Shared`] buffers. A GPU asked always does, or the test fails.
/// lavapipe does where the user may open `/dev/udmabuf`; CI sees to it
/// (`.github/workflows/ci.yml`), so that these tests are never skipped there unseen.
pub fn imports(renderer: &Renderer) -> bool {
    let imports = !renderer.dmabuf_formats().is_empty();
    if renderer.device() != DeviceId::Processor {
        assert!(imports, "the GPU imports no dmabuf");
        return true;
    }
    assert!(
        imports || std::env::var_os("CI").is_none(),
        "lavapipe imports no dmabuf in CI: is /dev/udmabuf open to its user?"
    );
    if !imports {
        eprintln!("NOT CHECKED: lavapipe imports no dmabuf, for want of /dev/udmabuf");
    }
    imports
}

/// The clients' buffers, and what the renderer copied of them.
#[derive(Debug, Default)]
pub struct Buffers {
    pub held: HashMap<BufferId, Buffer>,
    /// Those of `held` read where they lie, by what holds their pixels.
    pub shared: HashMap<BufferId, Shared>,
    /// The buffers the renderer asked about, each time it did.
    pub asked: Vec<BufferId>,
    /// The parts copied since last cleared.
    pub copied: Vec<(BufferId, BufferRect)>,
    /// Buffers whose pixels cannot be read.
    pub unreadable: Vec<BufferId>,
}

impl ClientBuffers for Buffers {
    fn info(&mut self, buffer: BufferId) -> Option<BufferInfo<'_>> {
        self.asked.push(buffer);
        let held = self.held.get(&buffer)?;
        Some(BufferInfo {
            pixels: match self.shared.get(&buffer) {
                Some(shared) => BufferPixels::Dmabuf(shared.dmabuf()),
                None => BufferPixels::Copied(held.format),
            },
            owner: Owner::Client(ClientId(held.client)),
        })
    }

    fn copy(&mut self, buffer: BufferId, rect: BufferRect, into: &mut [u8]) -> bool {
        assert!(!self.shared.contains_key(&buffer), "a dmabuf is not copied");
        if self.unreadable.contains(&buffer) {
            return false;
        }
        let Some(held) = self.held.get(&buffer) else {
            return false;
        };
        self.copied.push((buffer, rect));
        let places = (rect.y..rect.y + rect.height)
            .flat_map(|y| (rect.x..rect.x + rect.width).map(move |x| (x, y)));
        let (pixels, rest) = into.as_chunks_mut::<4>();
        assert!(rest.is_empty(), "4 bytes a pixel");
        assert_eq!(pixels.len(), (rect.width * rect.height) as usize);
        for (into, (x, y)) in pixels.iter_mut().zip(places) {
            *into = held.bytes(x, y);
        }
        true
    }
}

/// A scene with a root and one view, a batch being written, and the clients' buffers.
pub struct Stage {
    pub scene: Scene,
    pub batch: Batch,
    pub effects: Effects,
    pub root: NodeId,
    pub view: ViewId,
    pub config: ViewConfig,
    pub buffers: Buffers,
    frame: u64,
    /// What its buffers' names start from: a renderer that draws several stages never sees a name
    /// again for another buffer.
    names: u64,
}

/// What no two contents share, as the renderer asks, nor two stages' buffers, nor two scenes.
static NEXT: AtomicU64 = AtomicU64::new(1);

impl Stage {
    /// A view of `size` pixels at `scale` 120ths, blended in 8 bits.
    pub fn new(size: (u32, u32), scale: u16) -> Stage {
        Stage::with(size, scale, Transform::Normal, BlendFormat::Unorm8)
    }

    pub fn with(
        (width, height): (u32, u32),
        scale: u16,
        transform: Transform,
        format: BlendFormat,
    ) -> Stage {
        let mut scene = Scene::new(SceneId(NEXT.fetch_add(1, Ordering::Relaxed)));
        let mut effects = Effects::new();
        let mut batch = Batch::new();
        let root = scene.new_node_id(Owner::Yuna);
        batch.create_group(root, None, ZOrder::Top);
        batch.set_size(root, Size { w: 1e4, h: 1e4 });
        scene.apply(&batch, &mut effects).expect("a root");
        batch.clear();
        let config = ViewConfig {
            root,
            origin: Point { x: 0.0, y: 0.0 },
            scale: Scale::from_120ths(scale).expect("a scale"),
            transform,
            width,
            height,
            frames_in_flight: 1,
            steps: FinalSteps::NONE,
            target: BlendTarget::sdr(format),
            filter: Filter::OUTPUT,
            copies: None,
        };
        let view = scene.add_view(config).expect("a view");
        Stage {
            scene,
            batch,
            effects,
            root,
            view,
            config,
            buffers: Buffers::default(),
            frame: 0,
            names: NEXT.fetch_add(1, Ordering::Relaxed) << 32,
        }
    }

    pub fn configure(&mut self, change: impl FnOnce(&mut ViewConfig)) {
        change(&mut self.config);
        self.scene
            .configure_view(self.view, self.config)
            .expect("a view to configure");
    }

    /// The name of this stage's buffer `id`.
    pub fn name(&self, id: u64) -> BufferId {
        BufferId(self.names + id)
    }

    pub fn place(&mut self, node: NodeId, place: Rect) {
        self.batch.set_position(
            node,
            Point {
                x: place.x,
                y: place.y,
            },
        );
        self.batch.set_size(node, place.size());
    }

    /// A fill at `place`, in front; it hides what lies behind where its colour is opaque.
    pub fn fill(&mut self, place: Rect, colour: Colour) -> NodeId {
        let node = self.scene.new_node_id(Owner::Yuna);
        self.batch.create_fill(node, Some(self.root), ZOrder::Top);
        self.place(node, place);
        self.batch.set_colour(node, colour);
        if colour.alpha >= 1.0 {
            self.batch
                .set_opaque_region(node, &[Rect::new(0.0, 0.0, place.w, place.h)]);
        }
        node
    }

    /// A surface at `place`, in front, showing `buffer` under the name `id`.
    pub fn surface(&mut self, place: Rect, id: u64, buffer: Buffer) -> NodeId {
        let node = self.scene.new_node_id(Owner::Client(ClientId(1)));
        self.batch
            .create_surface(node, Some(self.root), ZOrder::Top);
        self.place(node, place);
        self.attach(node, id, buffer, &[]);
        node
    }

    /// Commits `buffer` as `id` to `node`, `damage` of it changed.
    pub fn attach(&mut self, node: NodeId, id: u64, buffer: Buffer, damage: &[BufferRect]) {
        let (width, height) = (buffer.width, buffer.height);
        let new = NewBuffer {
            id: self.name(id),
            size: BufferSize { width, height },
            bytes: 4 * u64::from(width) * u64::from(height),
        };
        let generation = NEXT.fetch_add(1, Ordering::Relaxed);
        self.batch.set_buffer(node, Some(new), generation, damage);
        self.buffers.held.insert(self.name(id), buffer);
    }

    /// Has the buffer `id` read where it lies, `offset` bytes into its file, `padding` bytes after
    /// each row.
    pub fn share(&mut self, id: u64, offset: u32, padding: u32) {
        let name = self.name(id);
        let shared = Shared::of(&self.buffers.held[&name], offset, padding);
        self.buffers.shared.insert(name, shared);
    }

    /// Applies the batch and latches the view, if it has something to draw.
    pub fn latch(&mut self) -> Option<RenderList> {
        self.scene
            .apply(&self.batch, &mut self.effects)
            .expect("a valid batch");
        self.batch.clear();
        self.frame += 1;
        let frame = FrameId(self.frame);
        match self.scene.latch(self.view, frame, &mut self.effects) {
            Ok(Latch::List(list)) => Some(list),
            Ok(Latch::Unchanged) => None,
            other => panic!("expected a list, got {other:?}"),
        }
    }

    pub fn give_back(&mut self, list: RenderList) {
        self.scene.return_list(list, &mut self.effects);
    }

    /// Draws the scene as it is now into a new canvas, and gives its pixels and its list's model.
    pub fn draw(&mut self, renderer: &mut Renderer) -> Image {
        let list = self.latch().expect("something to draw");
        let mut canvas = renderer
            .canvas(list.size(), self.config.target.format(), 1)
            .expect("a canvas");
        let image = draw(renderer, &mut canvas, &list, &mut self.buffers).1;
        self.give_back(list);
        assert_valid();
        image
    }
}

/// Draws `list` into `canvas` and reads the whole image back.
pub fn draw(
    renderer: &mut Renderer,
    canvas: &mut Canvas,
    list: &RenderList,
    buffers: &mut Buffers,
) -> (Frame, Image) {
    let frame = renderer.draw(list, canvas, buffers).expect("a frame");
    renderer.wait(&frame, PATIENCE).expect("the frame done");
    let image = read(renderer, canvas, &frame);
    (frame, image)
}

pub fn read(renderer: &mut Renderer, canvas: &mut Canvas, frame: &Frame) -> Image {
    let (width, height) = canvas.size();
    let whole = PixelRect {
        x: 0,
        y: 0,
        width,
        height,
    };
    let bytes = renderer.read(canvas, frame, whole).expect("its pixels");
    let deep = canvas.format() == BlendFormat::Unorm10;
    let pixels = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&bytes| {
            if deep {
                let bits = u32::from_le_bytes(bytes);
                let level = |shift: u32| (bits >> shift & 0x3FF) as u16;
                [level(0), level(10), level(20), (bits >> 30) as u16]
            } else {
                bytes.map(u16::from)
            }
        })
        .collect();
    Image {
        width,
        highest: if deep { 1023.0 } else { 255.0 },
        opaque: if deep { 3 } else { 255 },
        pixels,
    }
}

/// An image read back: red, green, blue and alpha of each pixel, in levels.
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    pub width: u32,
    /// The highest level of a colour.
    pub highest: f64,
    /// Alpha's.
    opaque: u16,
    pub pixels: Vec<[u16; 4]>,
}

impl Image {
    pub fn at(&self, x: u32, y: u32) -> [u16; 4] {
        self.pixels[(y * self.width + x) as usize]
    }

    /// The first pixel where the two differ, and what each holds there.
    pub fn differs(&self, other: &Image) -> Option<String> {
        let at = (0..self.pixels.len()).find(|&at| self.pixels[at] != other.pixels[at])?;
        let (x, y) = (at as u32 % self.width, at as u32 / self.width);
        Some(format!(
            "at ({x}, {y}): {:?} and {:?}",
            self.pixels[at], other.pixels[at]
        ))
    }

    /// The first pixel that is see-through, or farther from the model of `list` than its
    /// tolerance.
    pub fn departs_from(&self, list: &RenderList, buffers: &Buffers) -> Option<String> {
        (0..self.pixels.len()).find_map(|at| {
            let (x, y) = (at as u32 % self.width, at as u32 / self.width);
            let drawn = self.pixels[at];
            let (expected, layers) = model(list, buffers, x, y);
            // For each layer, the level that a blend in few bits loses at most; for each scaled, what
            // the bilinear filter's weights lose too, cut to 8 bits on each of the two axes as
            // hardware may.
            let filtered = f64::from(layers.scaled) * 2.0 / 256.0 * self.highest;
            let tolerance = f64::from(layers.all) + filtered;
            let near = (0..3).all(|channel| {
                (f64::from(drawn[channel]) - expected[channel] * self.highest).abs() <= tolerance
            });
            (!near || drawn[3] != self.opaque).then(|| {
                format!(
                    "at ({x}, {y}): {drawn:?}, expected {:?} within {tolerance}",
                    expected.map(|value| value * self.highest)
                )
            })
        })
    }
}

fn contains(rect: &PixelRect, x: u32, y: u32) -> bool {
    (rect.x..rect.x + rect.width).contains(&x) && (rect.y..rect.y + rect.height).contains(&y)
}

/// What pixel (`x`, `y`) of `list` should be, red, green and blue from 0 to 1, and how many times
/// something is blended there, and how many of these times a buffer is scaled: over black, each entry back to front, filtered by its own scale, the
/// entries of a group the list names over one another first, then as one picture.
fn model(list: &RenderList, buffers: &Buffers, x: u32, y: u32) -> ([f64; 3], Layers) {
    let all = 0..list.entries().len();
    let ([red, green, blue, _], layers) = layers(list, buffers, all, list.groups(), (x, y));
    ([red, green, blue], layers)
}

/// What is blended at a pixel.
#[derive(Debug, Clone, Copy, Default)]
struct Layers {
    all: u32,
    /// Those of a buffer drawn at another size than its own.
    scaled: u32,
}

/// The picture the entries `range` make at a pixel, premultiplied, and its layers; `groups` are those
/// that hold some of them.
fn layers(
    list: &RenderList,
    buffers: &Buffers,
    range: Range<usize>,
    groups: &[JoinedGroup],
    (x, y): (u32, u32),
) -> ([f64; 4], Layers) {
    let mut held = [0.0; 4];
    let mut count = Layers::default();
    let mut end = range.end;
    let mut next = JoinedGroup::split_first(groups);
    // Front to back.
    while end > range.start {
        let laid = if let Some((group, below, rest)) = next.filter(|(g, _, _)| g.entries.end == end)
        {
            end = group.entries.start;
            next = JoinedGroup::split_first(rest);
            if !contains(&group.visible, x, y) {
                continue;
            }
            let of = group.entries.clone();
            let (picture, layers) = layers(list, buffers, of, below, (x, y));
            count.all += layers.all + 1;
            count.scaled += layers.scaled;
            let weight =
                f64::from(group.opacity) * coverage(group.destination, group.corner_radius, (x, y));
            picture.map(|channel| channel * weight)
        } else {
            end -= 1;
            let entry = &list.entries()[end];
            if !contains(&entry.visible, x, y) {
                continue;
            }
            count.all += 1;
            count.scaled += u32::from(is_scaled(entry));
            let [red, green, blue, alpha] = shown(entry, buffers, x, y);
            let mut pieces = list.opaque_pieces(end);
            if pieces.any(|piece| contains(&piece, x, y)) {
                [red, green, blue, 1.0]
            } else {
                let weight = f64::from(entry.opacity)
                    * coverage(entry.destination, entry.corner_radius, (x, y));
                [red, green, blue, alpha].map(|channel| channel * weight)
            }
        };
        let left = 1.0 - held[3];
        for (held, laid) in held.iter_mut().zip(laid) {
            *held += laid * left;
        }
    }
    (held, count)
}

/// How much of the pixel lies inside the corners of `place` rounded by `radius`.
fn coverage(place: DeviceRect, radius: f32, (x, y): (u32, u32)) -> f64 {
    let (left, top) = (f64::from(place.x), f64::from(place.y));
    let (right, bottom) = (place.right() as f64, place.bottom() as f64);
    if radius <= 0.5 {
        return 1.0;
    }
    let radius = f64::from(radius)
        .min((right - left) / 2.0)
        .min((bottom - top) / 2.0);
    let (x, y) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
    let past = |low: f64, high: f64, at: f64| (low + radius - at).max(at - high + radius).max(0.0);
    let far = past(left, right, x).hypot(past(top, bottom, y));
    (radius + 0.5 - far).clamp(0.0, 1.0)
}

/// Whether a filter mixes the texels of `entry`'s buffer: one shown at another size, or not from a
/// whole texel.
fn is_scaled(entry: &Entry) -> bool {
    let Content::Buffer { source, .. } = entry.content else {
        return false;
    };
    let place = entry.destination;
    let (width, height) = (f64::from(place.width), f64::from(place.height));
    let shown = if entry.transform.swaps_axes() {
        (height, width)
    } else {
        (width, height)
    };
    (source.w, source.h) != shown || source.x.fract() != 0.0 || source.y.fract() != 0.0
}

/// What the entry shows at a pixel, premultiplied, before its opacity.
fn shown(entry: &Entry, buffers: &Buffers, x: u32, y: u32) -> [f64; 4] {
    let (buffer, source) = match entry.content {
        Content::Fill(fill) => {
            let [red, green, blue, alpha] =
                [fill.red, fill.green, fill.blue, fill.alpha].map(f64::from);
            return [red * alpha, green * alpha, blue * alpha, alpha];
        }
        Content::Buffer { buffer, source, .. } => (&buffers.held[&buffer], source),
    };
    let (u, v) = entry
        .buffer_point(f64::from(x) + 0.5, f64::from(y) + 0.5)
        .expect("a buffer's point");
    let place = entry.destination;
    let (across, down) = if entry.transform.swaps_axes() {
        (f64::from(place.height), f64::from(place.width))
    } else {
        (f64::from(place.width), f64::from(place.height))
    };
    let ratio = (source.w / across, source.h / down);
    let shrinks = ratio.0 >= 1.0 && ratio.1 >= 1.0;
    let weights = |at: f64, ratio: f64, start: f64, length: f64| {
        let end = start + length;
        if shrinks {
            footprint(at, ratio, start, end)
        } else {
            neighbours(at, start, end)
        }
    };
    let columns = weights(u, ratio.0, source.x, source.w);
    let rows = weights(v, ratio.1, source.y, source.h);
    let mut sum = [0.0; 4];
    for &(row, weight_y) in &rows {
        for &(column, weight_x) in &columns {
            let value = buffer.value(column.min(buffer.width - 1), row.min(buffer.height - 1));
            for (sum, value) in sum.iter_mut().zip(value) {
                *sum += weight_x * weight_y * value;
            }
        }
    }
    sum
}

/// The texels a pixel centred on `at` covers, `ratio` wide, 4 at most, and the part of it each
/// takes: the area filter.
fn footprint(at: f64, ratio: f64, start: f64, end: f64) -> Vec<(u32, f64)> {
    let half = ratio.min(4.0) / 2.0;
    let (low, high) = ((at - half).max(start), (at + half).min(end));
    (low.floor() as u32..high.ceil() as u32)
        .map(|texel| {
            let (left, right) = (f64::from(texel).max(low), f64::from(texel + 1).min(high));
            (texel, (right - left).max(0.0) / (high - low))
        })
        .collect()
}

/// The two texels whose centres are around `at`, and their weights: the bilinear filter, which
/// reads no texel the source does not touch.
fn neighbours(at: f64, start: f64, end: f64) -> Vec<(u32, f64)> {
    let at = at.clamp(start.floor() + 0.5, end.ceil() - 0.5) - 0.5;
    let low = at.floor();
    let first = low.max(0.0) as u32;
    let second = (low + 1.0).max(0.0) as u32;
    vec![(first, 1.0 - (at - low)), (second, at - low)]
}

/// A buffer whose every pixel is its own, premultiplied: opaque inside `opaque`, whose edges are
/// texels, of any alpha elsewhere.
pub fn noise(size: (u32, u32), seed: u32, opaque: BufferRect) -> Buffer {
    Buffer::of(size, |x, y| noise_pixel(seed, opaque, x, y))
}

pub fn noise_pixel(seed: u32, opaque: BufferRect, x: u32, y: u32) -> [u16; 4] {
    let mut hash = (seed.wrapping_mul(0x9E37_79B9) ^ x.wrapping_mul(0x85EB_CA6B))
        .wrapping_add(y.wrapping_mul(0xC2B2_AE35));
    hash ^= hash >> 15;
    hash = hash.wrapping_mul(0x2C1B_3C6D);
    hash ^= hash >> 13;
    let inside = (opaque.x..opaque.x + opaque.width).contains(&x)
        && (opaque.y..opaque.y + opaque.height).contains(&y);
    let alpha = if inside { 255 } else { hash >> 24 };
    let level = |shift: u32| ((hash >> shift & 0xFF) * alpha / 255) as u16;
    [level(0), level(8), level(16), alpha as u16]
}

/// All of a buffer of `size`.
pub fn all((width, height): (u32, u32)) -> BufferRect {
    BufferRect {
        x: 0,
        y: 0,
        width,
        height,
    }
}

pub const RED: Colour = Colour {
    red: 1.0,
    green: 0.0,
    blue: 0.0,
    alpha: 1.0,
};
