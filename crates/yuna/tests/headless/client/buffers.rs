//! The test client's side of how buffers are sized and shared beyond plain shared memory:
//! viewports (`wp_viewporter`), fractional scale (`wp_fractional_scale_v1`) and dmabufs
//! (`linux-dmabuf`); the buffers a misbehaving client attaches (of any size, at an offset, in a
//! pool it shrinks); and the protocol errors it gets.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::time::Duration;

use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create};
use wayland_client::protocol::{wl_buffer, wl_shm, wl_surface};
use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop, event_created_child};
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1, wp_fractional_scale_v1,
};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_buffer_params_v1, zwp_linux_dmabuf_feedback_v1, zwp_linux_dmabuf_v1,
};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use yuna::Compositor;

use super::{Client, ClientState};

/// A protocol error the compositor sent: the client's connection ends with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolError {
    /// The interface of the object the error is about.
    pub interface: String,
    /// The error's code, in that interface's `error` enum.
    pub code: u32,
}

impl Client {
    /// Creates the window's `wp_fractional_scale_v1`; its preferred scales are recorded.
    pub fn get_fractional_scale(&mut self, window: usize) {
        let qh = self.queue.handle();
        let manager = self
            .state
            .fractional_scale_manager
            .as_ref()
            .expect("wp_fractional_scale_manager_v1");
        let window_state = &mut self.state.windows[window];
        window_state.fractional_scale =
            Some(manager.get_fractional_scale(&window_state.surface, &qh, window));
    }

    /// Creates the window's `wp_viewport`.
    pub fn get_viewport(&mut self, window: usize) {
        let qh = self.queue.handle();
        let viewporter = self.state.viewporter.as_ref().expect("wp_viewporter");
        let window_state = &mut self.state.windows[window];
        window_state.viewport = Some(viewporter.get_viewport(&window_state.surface, &qh, ()));
    }

    /// Creates a `wp_viewport` for `surface`, a subsurface's, and returns it.
    pub fn viewport_of(&mut self, surface: &wl_surface::WlSurface) -> wp_viewport::WpViewport {
        let qh = self.queue.handle();
        let viewporter = self.state.viewporter.as_ref().expect("wp_viewporter");
        viewporter.get_viewport(surface, &qh, ())
    }

    /// Sets the destination of the window's viewport, for the next commit.
    pub fn set_viewport_destination(&mut self, window: usize, width: i32, height: i32) {
        self.viewport(window).set_destination(width, height);
    }

    /// Sets the source of the window's viewport, in buffer pixels, for the next commit.
    pub fn set_viewport_source(&mut self, window: usize, (x, y): (f64, f64), (w, h): (f64, f64)) {
        self.viewport(window).set_source(x, y, w, h);
    }

    /// Destroys the window's `wp_viewport`, if it has one.
    pub fn destroy_viewport(&mut self, window: usize) {
        if let Some(viewport) = self.state.windows[window].viewport.take() {
            viewport.destroy();
        }
    }

    /// Destroys the window's `wp_fractional_scale_v1`, if it has one.
    pub fn destroy_fractional_scale(&mut self, window: usize) {
        if let Some(fractional_scale) = self.state.windows[window].fractional_scale.take() {
            fractional_scale.destroy();
        }
    }

    fn viewport(&self, window: usize) -> &wp_viewport::WpViewport {
        self.state.windows[window]
            .viewport
            .as_ref()
            .expect("the window's viewport")
    }

    /// The version of the `zwp_linux_dmabuf_v1` global the compositor offers; none without one.
    pub fn dmabuf_version(&self) -> Option<u32> {
        self.state.dmabuf.as_ref().map(|(_, version)| *version)
    }

    /// Binds `zwp_linux_dmabuf_v1` again, at `version`, 4 or later, asks its default feedback,
    /// and returns what that feedback sent until its `done`.
    pub fn default_dmabuf_feedback(
        &mut self,
        compositor: &mut Compositor,
        version: u32,
    ) -> DmabufFeedback {
        let qh = self.queue.handle();
        let name = self
            .state
            .announced_globals
            .iter()
            .find(|(_, interface)| interface == "zwp_linux_dmabuf_v1")
            .map(|&(name, _)| name)
            .expect("zwp_linux_dmabuf_v1");
        let dmabuf: zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1 =
            self.registry.bind(name, version, &qh, ());
        let feedback = dmabuf.get_default_feedback(&qh, ());
        self.state.dmabuf_feedback = Some(DmabufFeedback::default());
        self.roundtrip(compositor);
        feedback.destroy();
        dmabuf.destroy();
        let received = self
            .state
            .dmabuf_feedback
            .take()
            .expect("the feedback read");
        assert!(received.done, "the feedback ends with done");
        received
    }

    /// Creates a `zwp_linux_buffer_params_v1`; what its `create` comes to is recorded in
    /// `dmabuf_results`.
    pub fn create_dmabuf_params(&mut self) -> zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1 {
        let qh = self.queue.handle();
        let (dmabuf, _) = self.state.dmabuf.as_ref().expect("zwp_linux_dmabuf_v1");
        dmabuf.create_params(&qh, ())
    }

    /// Creates the `wl_buffer` of `params` at once (`create_immed`), `width` × `height` pixels of
    /// `format`: a compositor that cannot use it ends the client with a protocol error.
    pub fn create_dmabuf_buffer_at_once(
        &mut self,
        params: &zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1,
        (width, height): (i32, i32),
        format: u32,
    ) -> wl_buffer::WlBuffer {
        let qh = self.queue.handle();
        params.create_immed(
            width,
            height,
            format,
            zwp_linux_buffer_params_v1::Flags::empty(),
            &qh,
            (),
        )
    }

    /// Attaches `buffer`, made elsewhere than `wl_shm` (a dmabuf's), of `width` × `height`
    /// pixels, damaged whole.
    pub fn attach_buffer(
        &mut self,
        window: usize,
        buffer: &wl_buffer::WlBuffer,
        width: i32,
        height: i32,
    ) {
        let surface = &self.state.windows[window].surface;
        surface.attach(Some(buffer), 0, 0);
        surface.damage_buffer(0, 0, width, height);
    }

    /// Attaches a new buffer of `width` × `height` opaque black pixels to `surface`, a window's or
    /// a popup's, damaged whole: `Xrgb8888` zeros, in a file never written, so that its cost does
    /// not grow with its size on the client's side.
    pub fn attach_black(&mut self, surface: &wl_surface::WlSurface, width: i32, height: i32) {
        let file = memory_file(byte_count(width, height));
        let buffer = self.shm_buffer(&file, (width, height), wl_shm::Format::Xrgb8888);
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, width, height);
    }

    /// Attaches a new buffer of `width` × `height` pixels of `argb` to `surface` at `offset`, as
    /// `wl_surface.attach` takes one: from `wl_surface` version 5 on, any offset but (0, 0) is
    /// the client's protocol error.
    pub fn attach_at_offset(
        &mut self,
        surface: &wl_surface::WlSurface,
        (width, height): (i32, i32),
        argb: u32,
        (dx, dy): (i32, i32),
    ) {
        let pixels = vec![argb; super::pixel_count(width, height)];
        let buffer = self.buffer(width, height, &pixels);
        surface.attach(Some(&buffer), dx, dy);
        surface.damage_buffer(0, 0, width, height);
    }

    /// Attaches a new buffer of `width` × `height` pixels of `argb` to `surface`, damaged whole,
    /// and returns the file its pool maps, which the client can then shrink under the
    /// compositor's reads.
    pub fn attach_shrinkable(
        &mut self,
        surface: &wl_surface::WlSurface,
        (width, height): (i32, i32),
        argb: u32,
    ) -> File {
        let file = super::pixel_file(&vec![argb; super::pixel_count(width, height)]);
        let buffer = self.shm_buffer(&file, (width, height), wl_shm::Format::Argb8888);
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, width, height);
        file
    }

    /// Lets the compositor handle what the client sent until it answers with a protocol error,
    /// and returns it. Panics if none comes.
    pub fn protocol_error(&mut self, compositor: &mut Compositor) -> ProtocolError {
        for _ in 0..100 {
            // Once the error has come, sending and reading fail: the connection is over, and the
            // error itself says why.
            let _ = self.queue.flush();
            compositor
                .dispatch(Some(Duration::ZERO))
                .expect("the compositor dispatches");
            if let Some(guard) = self.queue.prepare_read() {
                let _ = guard.read();
            }
            let _ = self.queue.dispatch_pending(&mut self.state);
            if let Some(error) = self.connection.protocol_error() {
                return ProtocolError {
                    interface: error.object_interface,
                    code: error.code,
                };
            }
        }
        panic!("the compositor sent no protocol error");
    }
}

/// What a `zwp_linux_dmabuf_feedback_v1` sent.
#[derive(Debug, Default)]
pub struct DmabufFeedback {
    /// Its main device, a `dev_t`.
    pub main_device: Option<u64>,
    /// Its format table: each format and modifier, in the table's order.
    pub table: Vec<(u32, u64)>,
    /// Its tranches, in their order of preference.
    pub tranches: Vec<DmabufTranche>,
    /// The tranche being read.
    pending: DmabufTranche,
    /// Whether its `done` came.
    pub done: bool,
}

/// One tranche of a `zwp_linux_dmabuf_feedback_v1`.
#[derive(Debug, Default, Clone)]
pub struct DmabufTranche {
    /// Its target device, a `dev_t`.
    pub target_device: Option<u64>,
    /// Its flags: 1 scanout, 2 sampling.
    pub flags: u32,
    /// The indices of its formats in the format table.
    pub formats: Vec<u16>,
}

/// A `dev_t` in an event's array.
fn device_number(bytes: &[u8]) -> u64 {
    u64::from_ne_bytes(bytes.try_into().expect("a dev_t of 8 bytes"))
}

/// Reads a feedback's format table, `size` bytes in `file`: entries of 16 bytes, a format, 4
/// bytes of padding and a modifier, in the machine's byte order.
fn read_format_table(file: &File, size: u32) -> Vec<(u32, u64)> {
    let mut bytes = vec![0; size as usize];
    file.read_exact_at(&mut bytes, 0)
        .expect("the format table reads");
    bytes
        .as_chunks::<16>()
        .0
        .iter()
        .map(|entry| {
            let format = u32::from_ne_bytes(entry[..4].try_into().expect("4 bytes"));
            let modifier = u64::from_ne_bytes(entry[8..].try_into().expect("8 bytes"));
            (format, modifier)
        })
        .collect()
}

impl Dispatch<zwp_linux_dmabuf_feedback_v1::ZwpLinuxDmabufFeedbackV1, ()> for ClientState {
    fn event(
        state: &mut Self,
        _: &zwp_linux_dmabuf_feedback_v1::ZwpLinuxDmabufFeedbackV1,
        event: zwp_linux_dmabuf_feedback_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let feedback = state
            .dmabuf_feedback
            .as_mut()
            .expect("a feedback being read");
        match event {
            zwp_linux_dmabuf_feedback_v1::Event::MainDevice { device } => {
                feedback.main_device = Some(device_number(&device));
            }
            zwp_linux_dmabuf_feedback_v1::Event::FormatTable { fd, size } => {
                feedback.table = read_format_table(&File::from(fd), size);
            }
            zwp_linux_dmabuf_feedback_v1::Event::TrancheTargetDevice { device } => {
                feedback.pending.target_device = Some(device_number(&device));
            }
            zwp_linux_dmabuf_feedback_v1::Event::TrancheFlags { flags } => {
                feedback.pending.flags = u32::from(flags);
            }
            zwp_linux_dmabuf_feedback_v1::Event::TrancheFormats { indices } => {
                feedback.pending.formats.extend(
                    indices
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|index| u16::from_ne_bytes(*index)),
                );
            }
            zwp_linux_dmabuf_feedback_v1::Event::TrancheDone => {
                let tranche = std::mem::take(&mut feedback.pending);
                feedback.tranches.push(tranche);
            }
            zwp_linux_dmabuf_feedback_v1::Event::Done => feedback.done = true,
            _ => {}
        }
    }
}

/// The bytes of `width` × `height` pixels of four bytes.
fn byte_count(width: i32, height: i32) -> u64 {
    u64::try_from(super::pixel_count(width, height)).expect("a size in memory") * 4
}

/// A file of `size` bytes in memory, as a client hands it to the compositor. Not sealed: its
/// client may shrink it at any time.
pub fn memory_file(size: u64) -> File {
    let fd = memfd_create("yuna-test-dmabuf", MemfdFlags::CLOEXEC).expect("a memfd");
    let file = File::from(fd);
    file.set_len(size).expect("the memfd takes its size");
    file
}

/// A file in memory that holds `pixels`, `0xAARRGGBB` row by row, sealed so that it can never
/// shrink (`F_SEAL_SHRINK`) nor take or lose a seal (`F_SEAL_SEAL`), as a client that shares
/// memory safely seals it. Its content may still change.
pub fn sealed_memory_file(pixels: &[u32]) -> File {
    memory_file_sealed_with(pixels, SealFlags::SHRINK | SealFlags::SEAL)
}

/// A file in memory that holds `pixels`, `0xAARRGGBB` row by row, then sealed with `seals`.
pub fn memory_file_sealed_with(pixels: &[u32], seals: SealFlags) -> File {
    let fd = memfd_create(
        "yuna-test-dmabuf",
        MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
    )
    .expect("a memfd");
    let mut file = File::from(fd);
    let bytes: Vec<u8> = pixels
        .iter()
        .flat_map(|pixel| pixel.to_le_bytes())
        .collect();
    file.write_all(&bytes).expect("the pixels are written");
    fcntl_add_seals(&file, seals).expect("the memfd is sealed");
    file
}

/// The same file as `file`, opened again for writing alone, through `/proc/self/fd`: its seals
/// and its size are `file`'s, but no one can map it through this descriptor, as no one can map a
/// GPU's buffer that lies in video memory the processor cannot reach.
pub fn write_only(file: &File) -> File {
    let path = format!("/proc/self/fd/{}", file.as_raw_fd());
    OpenOptions::new()
        .write(true)
        .open(path)
        .expect("a memfd opens again for writing")
}

impl Dispatch<wp_fractional_scale_v1::WpFractionalScaleV1, usize> for ClientState {
    fn event(
        state: &mut Self,
        _: &wp_fractional_scale_v1::WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            state.windows[*index].preferred_scales.push(scale);
        }
    }
}

impl Dispatch<zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1, ()> for ClientState {
    fn event(
        state: &mut Self,
        _: &zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
        event: zwp_linux_dmabuf_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // Version 3 offers each format with its modifiers through `modifier` alone; `format` is
        // for versions 1 and 2.
        if let zwp_linux_dmabuf_v1::Event::Modifier {
            format,
            modifier_hi,
            modifier_lo,
        } = event
        {
            let modifier = (u64::from(modifier_hi) << 32) | u64::from(modifier_lo);
            state.dmabuf_formats.push((format, modifier));
        }
    }
}

impl Dispatch<zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1, ()> for ClientState {
    fn event(
        state: &mut Self,
        _: &zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1,
        event: zwp_linux_buffer_params_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_linux_buffer_params_v1::Event::Created { .. } => state.dmabuf_results.push(true),
            zwp_linux_buffer_params_v1::Event::Failed => state.dmabuf_results.push(false),
            _ => {}
        }
    }

    event_created_child!(ClientState, zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1, [
        zwp_linux_buffer_params_v1::EVT_CREATED_OPCODE => (wl_buffer::WlBuffer, ()),
    ]);
}

delegate_noop!(ClientState: ignore wp_viewporter::WpViewporter);
delegate_noop!(ClientState: ignore wp_viewport::WpViewport);
delegate_noop!(ClientState: ignore wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1);
