//! The compositor's state, and the protocol handlers that are not the shell's: surfaces, shared
//! memory, the seats' handler and the cursors their clients ask, outputs and presentation time.
//! The seats themselves are in `seats.rs`, their input in `input.rs`, `linux-dmabuf` in
//! `dmabuf.rs`, the preferred scale in `scale.rs`, captures in `capture.rs` and
//! `screencopy.rs`; viewporter needs no handler.

use crate::colour::ColourState;
use crate::command::refusal;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use rustc_hash::FxHashMap;
use smithay::backend::renderer::Renderer;
use smithay::backend::renderer::utils::on_commit_buffer_handler;
use smithay::desktop::PopupManager;
use smithay::input::pointer::CursorImageStatus;
use smithay::input::{Seat, SeatHandler, SeatState};
use smithay::utils::ClockSource;
use smithay::utils::Monotonic;
use smithay::wayland::buffer::BufferHandler;
use smithay::wayland::compositor::{
    BufferAssignment, CompositorClientState, CompositorHandler, CompositorState, SurfaceAttributes,
    TraversalAction, add_pre_commit_hook, get_parent, get_role, is_sync_subsurface,
    with_surface_tree_downward,
};
use smithay::wayland::cursor_shape::CursorShapeManagerState;
use smithay::wayland::dmabuf::{DmabufState, get_dmabuf};
use smithay::wayland::fractional_scale::FractionalScaleManagerState;
use smithay::wayland::output::{OutputHandler, OutputManagerState};
use smithay::wayland::pointer_constraints::PointerConstraintsHandler;
use smithay::wayland::presentation::PresentationState;
use smithay::wayland::shell::xdg::decoration::XdgDecorationState;
use smithay::wayland::shell::xdg::dialog::XdgDialogState;
use smithay::wayland::shell::xdg::{XDG_POPUP_ROLE, XdgShellState};
use smithay::wayland::shm::{ShmHandler, ShmState};
use smithay::wayland::viewporter::ViewporterState;
use smithay::wayland::xdg_activation::XdgActivationState;
use wayland_protocols::xdg::shell::server::xdg_toplevel::WmCapabilities;
use wayland_server::backend::{ClientData, ClientId, DisconnectReason, GlobalId, ObjectId};
use wayland_server::protocol::wl_buffer::WlBuffer;
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{Client, DisplayHandle, Resource};
use yuna_layout::Layout;
use yuna_motion::{Change, Motion, Settings};
use yuna_types::{OutputId, SeatId, WindowId};

use crate::capture::{CaptureTicket, CapturedFrame, FailedCopies, PendingCapture};
use crate::clock::{Clock, ClockMode};
use crate::compositor::Counters;
use crate::output::{OutputMode, VirtualOutput};
use crate::render::{Device, RendererKind, SessionRenderer};
use crate::rest::DrawCause;
use crate::screencopy::ScreencopyState;
use crate::seats::{SeatData, seat_id};
use crate::security_context::{SandboxNumber, Sandboxes};
use crate::selection::Selections;
use crate::shell::Toplevel;
use crate::{ClientArrival, ClientProcess, Error};

/// The owner's seat, which always exists; agents' seats come after it, from 2
/// ([ADR-0078](../../../docs/adr/0078-agents-seats-in-one-yuna-frozen-until-stage-2s-core.md)).
pub const OWNER_SEAT: SeatId = SeatId(1);

/// A hook run when a frame's drawing has ended, before Yuna reads the time it ended at.
pub(crate) type DrawHook = Box<dyn FnMut(&mut Clock)>;

/// A hook run just before the renderer imports a client's dmabuf, once Yuna's checks took it.
pub(crate) type DmabufImportHook = Box<dyn FnMut()>;

/// The clients the display ended since the end of the last round, which Yuna frees then
/// (`Compositor::flush`). Each client's [`ClientState`] holds it and records its own end there.
pub(crate) type DepartedClients = Arc<Mutex<Vec<Departed>>>;

/// A client the display ended, as its [`ClientState`] recorded it then: what Yuna frees, and
/// tells as `yuna_ipc::Event::ClientLeft` (`events.rs`).
#[derive(Debug)]
pub(crate) struct Departed {
    pub client: ClientId,
    /// Its number in the rest auditor.
    pub number: u64,
    pub seat: SeatId,
    pub process: ClientProcess,
    pub reason: DisconnectReason,
}

/// Everything the compositor holds, beside its event loop and display.
pub(crate) struct State {
    pub display_handle: DisplayHandle,
    pub clock: Clock,
    pub layout: Layout,
    pub renderer: SessionRenderer,
    /// The largest side an output may have: the longest the renderer draws.
    pub max_output_side: u32,
    pub outputs: Vec<VirtualOutput>,
    next_output_id: u64,
    /// The mode `Command::AddOutput` takes each value it leaves out from: `OutputMode::default()`,
    /// or `yuna mcp --output`'s, which MCP's `seat create` takes too (`command.rs`).
    pub default_output: OutputMode,
    /// The disabled globals of removed outputs and closed seats, with when each was removed on
    /// Yuna's clock: destroyed later (`output.rs`).
    pub retired_globals: Vec<(Duration, GlobalId)>,
    /// Every `xdg_toplevel`, by its surface's id.
    pub toplevels: HashMap<ObjectId, Toplevel>,
    /// The surface of each window the layout holds.
    pub windows: FxHashMap<WindowId, ObjectId>,
    /// The ids of `windows`, in order, kept in step with it where a window opens and closes
    /// (`shell.rs`, `State::check_windows`): what the descriptions of windows walk in the order
    /// windows opened, and a page of windows from its cursor (`Compositor::windows_page`).
    /// `windows` stays a hash map, read in constant time on the paths of every frame.
    pub window_ids: BTreeSet<WindowId>,
    /// The windows no output shows, hidden or refused, that wait for frame callbacks, by when
    /// they are due (`frames.rs`).
    pub hidden_frames: crate::frames::HiddenFrames,
    /// How many windows the layout holds of each client, for its cap (`shell.rs`).
    pub window_counts: HashMap<crate::shell::WindowOwner, usize>,
    /// The next window's id: ids increase and are never reused.
    pub next_window_id: u64,
    /// Whether the layout changed since it was last arranged.
    pub layout_dirty: bool,
    /// What events tell, marked where it changes, and what they told, once someone watches
    /// (`Compositor::watch_events`); nothing is marked before (`events.rs`).
    pub events: crate::events::EventMarks,
    /// How the layout changed since it was last arranged: the changes made since, combined
    /// ([`Change::and`]), instant on the outputs where one of them must show at once
    /// (`frames.rs`).
    pub layout_change: Change,
    /// The motion of every output's arrangement: what each frame draws, and which windows are
    /// told they are visible (`frames.rs`).
    pub motion: Motion,
    /// Whether a window closed, a surface or a dmabuf's buffer was destroyed, or a dmabuf was
    /// imported for a client that left or then refused, since the last round: their textures
    /// wait to be freed.
    pub surfaces_gone: bool,
    /// Whether a commit changed a surface's buffer since the last round: the one it showed goes back
    /// to its client.
    pub buffers_changed: bool,
    pub counters: Counters,
    pub draw_hook: Option<DrawHook>,
    pub dmabuf_import_hook: Option<DmabufImportHook>,
    /// Set by the event loop's sources during a dispatch, read after it.
    pub clients_readable: bool,
    pub timer_fired: bool,
    pub stop_requested: bool,
    pub woke: bool,
    /// The sockets that paused on an `accept` error in this round, and those whose pause ended
    /// (`Compositor::pause_and_resume_sockets`).
    pub paused_sockets: Vec<ListeningId>,
    pub resumed_sockets: Vec<ListeningId>,
    /// The seats' sandboxes (`security_context.rs`).
    pub sandboxes: Sandboxes,
    pub departed_clients: DepartedClients,
    /// The clients served since they were last taken, once someone watches them
    /// (`Compositor::watch_client_arrivals`): none is kept otherwise. It holds at most the
    /// clients served between two takes.
    pub client_arrivals: Option<Vec<ClientArrival>>,
    /// Whether Yuna has warned that the kernel gives no pidfd of a client's peer: once for the
    /// compositor ([`ClientProcess::accepted`]).
    pub pidfd_refusal_warned: bool,
    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    _xdg_decoration_state: XdgDecorationState,
    pub shm_state: ShmState,
    pub seat_state: SeatState<State>,
    /// Every seat, the owner's first (`seats.rs`).
    pub seats: Vec<SeatData>,
    /// The next agent seat's id: ids increase and are never reused.
    pub next_seat_id: u64,
    _output_manager_state: OutputManagerState,
    _presentation_state: PresentationState,
    _cursor_shape_state: CursorShapeManagerState,
    pub selections: Selections,
    pub dmabuf_state: DmabufState,
    /// What the `linux-dmabuf` global offers, and how the renderer reads what it takes.
    pub dmabuf_offer: crate::dmabuf::Offer,
    _viewporter_state: ViewporterState,
    _fractional_scale_state: FractionalScaleManagerState,
    /// Every window's popups, in trees kept on their toplevels' surfaces.
    pub popups: PopupManager,
    pub xdg_activation_state: XdgActivationState,
    _xdg_dialog_state: XdgDialogState,
    /// `ext-image-copy-capture-v1` and its sessions (`screencopy.rs`).
    pub screencopy: ScreencopyState,
    /// The clients' text fields (`text_input.rs`).
    pub text_fields: crate::text_input::TextFields,
    /// The virtual keyboard and pointer of agents' seats (`virtual_input.rs`).
    pub(crate) virtual_input: crate::virtual_input::VirtualInputState,
    /// The captures waiting for their output's refresh (`capture.rs`).
    pub pending_captures: Vec<PendingCapture>,
    /// The outputs whose clients' captures fail to be read, for what is logged of them.
    pub failed_client_copies: FailedCopies,
    /// The agents' captures copied or failed, until the compositor's user takes them.
    pub captured: Vec<(CaptureTicket, Result<CapturedFrame, String>)>,
    /// The next agent's capture's ticket: tickets increase and are never reused.
    pub next_capture_ticket: u64,
    /// The surfaces whose state Smithay has applied so far in the transaction it is applying, in its
    /// order; empty between transactions ([`State::transaction_applied`]).
    pub applied: Vec<WlSurface>,
    /// Those of them in the tree being read: empty between two, kept for its allocation.
    applied_in_tree: Vec<WlSurface>,
    /// Those of them whose tree is still to be read: empty between two transactions, and in nearly
    /// all, which apply one surface; kept for its allocation.
    applied_unread: HashSet<ObjectId>,
    /// Whether the commit being handled attached or removed a buffer: something new to draw.
    pub committed_content: bool,
    /// The number of the client whose commit is being handled, while it is: a frame it arms
    /// names it (`rest.rs`).
    pub committing_client: Option<u64>,
    /// The id the next frame takes (`frame_record.rs`): ids increase and are never reused.
    pub next_frame_id: u64,
    /// The device whose input is being handled: a virtual device's while its event is, the seat's
    /// own otherwise (`frame_record.rs`).
    pub input_device: crate::frame_record::InputDevice,
    /// The MCP call being answered, while it sends input: its inputs name it.
    pub input_call: Option<u64>,
    /// What woke Yuna and what made it draw (`rest.rs`).
    pub rest: crate::rest::RestAudit,
    /// `color-management-v1`'s identities and feedback objects (`colour/`).
    pub colour: ColourState,
    /// What XWayland's sources noted in this round, for the compositor to act on after it
    /// (`xwayland/`).
    pub xwayland_notes: Vec<crate::xwayland::Note>,
    /// Every Xwayland's X11 windows, and the commands for their managers (`xwayland/windows.rs`).
    pub x11: crate::xwayland::X11Windows,
    /// The scene: what the Vulkan renderer draws; beside GLES, fed and checked against it in the
    /// tests alone ([`Config::check_scene`](crate::Config::check_scene)).
    pub scene_feed: Option<crate::scene::SceneFeed>,
    /// The frames the GPU draws, beside those their outputs hold (`flights.rs`).
    pub frames_out: crate::flights::FramesOut,
    /// The commits that wait for their buffer to be drawn.
    pub waits: crate::waits::Waits,
}

impl State {
    /// The state of a compositor whose owner's seat announces a `wl_seat` when
    /// `announce_owner_seat`, drawn by `renderer` on `device`, and whose layout's changes move as
    /// `animations` says.
    pub(crate) fn new(
        display_handle: DisplayHandle,
        clock_mode: ClockMode,
        (renderer, device): (RendererKind, &Device),
        announce_owner_seat: bool,
        animations: Settings,
    ) -> Result<State, Error> {
        let dh = &display_handle;
        let (renderer, max_output_side) = SessionRenderer::open(renderer, device)?;
        let mut layout = Layout::new(yuna_layout::Options::default())
            .map_err(|e| Error::Layout(refusal(e).to_string()))?;
        layout
            .add_seat(OWNER_SEAT)
            .map_err(|e| Error::Layout(refusal(e).to_string()))?;
        let mut seat_state = SeatState::new();
        let owner = SeatData::owner(&mut seat_state, dh, announce_owner_seat)?;
        let mut dmabuf_state = DmabufState::new();
        let dmabuf_offer = crate::dmabuf::create_global(dh, &mut dmabuf_state, &renderer, device)?;
        let clock = Clock::new(clock_mode);
        let mut rest = crate::rest::RestAudit::new(clock.now());
        rest.add_seat(OWNER_SEAT);
        Ok(State {
            display_handle: display_handle.clone(),
            rest,
            clock,
            layout,
            renderer,
            max_output_side,
            outputs: Vec::new(),
            next_output_id: 1,
            default_output: OutputMode::default(),
            retired_globals: Vec::new(),
            toplevels: HashMap::new(),
            windows: FxHashMap::default(),
            window_ids: BTreeSet::new(),
            hidden_frames: crate::frames::HiddenFrames::default(),
            window_counts: HashMap::new(),
            next_window_id: 1,
            layout_dirty: false,
            events: crate::events::EventMarks::default(),
            layout_change: Change::Animated,
            motion: Motion::new(animations),
            surfaces_gone: false,
            buffers_changed: false,
            counters: Counters::default(),
            draw_hook: None,
            dmabuf_import_hook: None,
            clients_readable: false,
            timer_fired: false,
            stop_requested: false,
            woke: false,
            paused_sockets: Vec::new(),
            resumed_sockets: Vec::new(),
            sandboxes: {
                crate::security_context::manager_global(dh);
                Sandboxes::default()
            },
            departed_clients: DepartedClients::default(),
            client_arrivals: None,
            pidfd_refusal_warned: false,
            // Version 6, so that surfaces are told their preferred buffer scale (`scale.rs`).
            compositor_state: CompositorState::new_v6::<State>(dh),
            // What Yuna does for every toplevel, which clients show controls for: not minimising,
            // until the shell shows the minimised windows (ADR-0173).
            xdg_shell_state: XdgShellState::new_with_capabilities::<State>(
                dh,
                [WmCapabilities::Fullscreen, WmCapabilities::Maximize],
            ),
            _xdg_decoration_state: XdgDecorationState::new::<State>(dh),
            shm_state: ShmState::new::<State>(dh, Vec::new()),
            seat_state,
            seats: vec![owner],
            next_seat_id: OWNER_SEAT.0 + 1,
            _output_manager_state: OutputManagerState::new_with_xdg_output::<State>(dh),
            _presentation_state: PresentationState::new::<State>(dh, Monotonic::ID as u32),
            _cursor_shape_state: CursorShapeManagerState::new::<State>(dh),
            selections: Selections::new(dh),
            dmabuf_state,
            dmabuf_offer,
            _viewporter_state: ViewporterState::new::<State>(dh),
            _fractional_scale_state: FractionalScaleManagerState::new::<State>(dh),
            popups: PopupManager::default(),
            xdg_activation_state: XdgActivationState::new::<State>(dh),
            _xdg_dialog_state: XdgDialogState::new::<State>(dh),
            screencopy: {
                crate::wlr_screencopy::manager_global(dh);
                ScreencopyState::new(dh)
            },
            text_fields: {
                crate::text_input::manager_global(dh);
                crate::text_input::TextFields::default()
            },
            virtual_input: crate::virtual_input::VirtualInputState::new(dh),
            pending_captures: Vec::new(),
            failed_client_copies: FailedCopies::default(),
            captured: Vec::new(),
            next_capture_ticket: 1,
            applied: Vec::new(),
            applied_in_tree: Vec::new(),
            applied_unread: HashSet::new(),
            committed_content: false,
            committing_client: None,
            next_frame_id: 1,
            input_device: crate::frame_record::InputDevice::Seat,
            input_call: None,
            colour: {
                crate::colour::protocol::manager_global(dh);
                ColourState::new()
            },
            xwayland_notes: Vec::new(),
            x11: {
                // Seen by each seat's Xwayland alone (`xwayland/shell.rs`).
                crate::xwayland::shell_global(dh);
                crate::xwayland::X11Windows::default()
            },
            scene_feed: None,
            frames_out: crate::flights::FramesOut::new(),
            waits: crate::waits::Waits::new().map_err(|e| Error::EventLoop(e.to_string()))?,
        })
    }

    /// The id the next output added gets: ids increase and are never reused. An output takes it
    /// ([`State::take_output_id`]) once the layout holds it, so that one refused spends none.
    pub(crate) fn next_output_id(&self) -> OutputId {
        OutputId(self.next_output_id)
    }

    /// Has the ids of this Yuna start apart from another's: its first agent seat is `seat`, its
    /// first output and window `first`. Before any is made (`Compositor::start_ids_at`).
    pub(crate) fn start_ids_at(&mut self, seat: SeatId, first: u64) {
        self.next_seat_id = seat.0;
        self.next_output_id = first;
        self.next_window_id = first;
    }

    /// Takes [`State::next_output_id`]: an output was made with it.
    pub(crate) fn take_output_id(&mut self) {
        self.next_output_id += 1;
    }

    pub(crate) fn output_index(&self, id: OutputId) -> Option<usize> {
        self.outputs.iter().position(|o| o.id == id)
    }

    /// Frees the renderer's textures of the surfaces and dmabufs that went since the last round,
    /// without drawing. A frame frees them too, but nothing draws for a hidden window that closes,
    /// and its textures would stay in memory at rest. With Vulkan, also lets go of each dmabuf a
    /// commit of this round gives back to its client, before the client is told: a frame of another
    /// output, or a capture, could else wait for what it draws there (ADR-0210).
    pub(crate) fn release_textures(&mut self) {
        let gone = std::mem::take(&mut self.surfaces_gone);
        let committed = std::mem::take(&mut self.buffers_changed);
        if !gone && !committed {
            return;
        }
        match &mut self.renderer {
            SessionRenderer::Gles(renderer) => {
                if gone && let Err(error) = renderer.cleanup_texture_cache() {
                    tracing::warn!(%error, "the textures of closed windows could not be freed");
                }
            }
            SessionRenderer::Vulkan(renderer) => {
                if let Some(feed) = &mut self.scene_feed {
                    feed.release_textures(renderer);
                }
                renderer.collect();
            }
        }
    }
}

/// A socket Yuna accepts clients on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ListeningId {
    /// A seat's own.
    Seat(SeatId),
    /// A sandbox's of this seat.
    Sandbox(SeatId, SandboxNumber),
}

impl ListeningId {
    /// The seat of the clients it accepts.
    pub(crate) fn seat(self) -> SeatId {
        match self {
            ListeningId::Seat(seat) | ListeningId::Sandbox(seat, _) => seat,
        }
    }
}

/// Which globals a client is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    /// Its own seat's, as every client that came through its seat's socket.
    OwnSeat,
    /// Every seat's and output's: only for tests of what a client holding another seat's globals
    /// would get (`Compositor::connect_client_seeing_every_seat`).
    EverySeat,
    /// Its own seat's but the sensitive ones: a program its sandbox isolates
    /// (`security_context.rs`).
    Sandboxed,
}

/// What Yuna keeps for each client.
#[derive(Debug)]
pub(crate) struct ClientState {
    pub compositor: CompositorClientState,
    /// The seat it belongs to: the one whose socket it connected through.
    pub seat: SeatId,
    /// Which globals it is shown.
    pub access: Access,
    /// The Xwayland it is, by its id, if it is its seat's Xwayland: one Wayland client for all
    /// of the seat's X11 programs
    /// ([ADR-0067](../../../docs/adr/0067-one-xwayland-per-seat-on-demand-behind-a-cookie.md)).
    pub xwayland: Option<u64>,
    /// Whether a window of this client was refused for passing a cap on windows: said once.
    pub window_cap_logged: AtomicBool,
    /// Whether commits of this client were no longer held for passing a bound (`waits.rs`): said
    /// once.
    pub waits_bound_logged: AtomicBool,
    /// How many images of this client Yuna gave the GPU to show while they were still being drawn
    /// in (`Waits::note_unfinished`).
    pub unfinished_images: AtomicU64,
    /// Who it is, read when it connected: what its departure tells.
    pub process: ClientProcess,
    /// Its number in the rest auditor, given when it is inserted (`seats.rs`).
    pub rest_number: u64,
    /// Where the client records that the display ended it: the compositor's list.
    departed: DepartedClients,
}

impl ClientState {
    pub(crate) fn new(
        seat: SeatId,
        access: Access,
        process: ClientProcess,
        departed: DepartedClients,
    ) -> ClientState {
        ClientState {
            compositor: CompositorClientState::default(),
            seat,
            access,
            xwayland: None,
            window_cap_logged: AtomicBool::new(false),
            waits_bound_logged: AtomicBool::new(false),
            unfinished_images: AtomicU64::new(0),
            process,
            rest_number: 0,
            departed,
        }
    }
}

impl ClientData for ClientState {
    fn initialized(&self, _client: ClientId) {}

    /// The display ended the client: it left, broke the protocol, or could not take its events.
    /// Its objects are freed later, by a dispatch that reads a client or at the round's end. The
    /// display calls this under its own lock, so it only records the client, who it was and why,
    /// in the compositor's list: a call back into the display would wait for ever.
    fn disconnected(&self, client: ClientId, reason: DisconnectReason) {
        tracing::debug!(?reason, xwayland = self.xwayland.is_some(), "a client left");
        let unfinished = self.unfinished_images.load(Ordering::Relaxed);
        if unfinished > 0 {
            tracing::info!(
                pid = self.process.pid,
                images = unfinished,
                "a client left whose images were shown while it still drew in them"
            );
        }
        let departed = Departed {
            client,
            number: self.rest_number,
            seat: self.seat,
            process: self.process.clone(),
            reason,
        };
        self.departed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(departed);
    }
}

/// The state Smithay asks for a client that Yuna did not insert: none exists, since every
/// client comes through `insert_client` with a `ClientState`, but a reference must be returned.
static NO_CLIENT_STATE: LazyLock<CompositorClientState> = LazyLock::new(Default::default);

impl CompositorHandler for State {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        client
            .get_data::<ClientState>()
            .map_or(&NO_CLIENT_STATE, |state| &state.compositor)
    }

    fn new_surface(&mut self, surface: &WlSurface) {
        add_pre_commit_hook::<State, _>(surface, |state, _, surface| state.commit_asked(surface));
    }

    /// A surface's state applied, one of a transaction's. A transaction is a commit and the
    /// synchronised subsurfaces under it, whose state it takes, whether they committed or not. It
    /// applies within the request that asked for it, or later if it waited (`waits.rs`), and then
    /// perhaps within another surface's request: what its surfaces need done is done once it is
    /// whole ([`CompositorHandler::transaction_applied`]).
    fn commit(&mut self, surface: &WlSurface) {
        self.applied.push(surface.clone());
    }

    /// Reads each tree that the transaction changed once, from its highest surface that waits for
    /// no parent: nearly always one tree, whose commit was asked at that surface, the last applied.
    /// Others come from subsurfaces that left the tree, or stopped or started waiting for their
    /// parent, between their commit and now.
    fn transaction_applied(&mut self) {
        let mut applied = std::mem::take(&mut self.applied);
        if let Some((last, others)) = applied.split_last() {
            // One lookup of the client, whose surfaces they all are: its seat counts their commits,
            // and the rest auditor too.
            let client = last.client();
            let data = client
                .as_ref()
                .and_then(|client| client.get_data::<ClientState>());
            let committer = data.map(|data| (data.seat, data.rest_number));
            let commits = applied.len() as u64;
            self.counters.commits += commits;
            if let Some((seat, number)) = committer {
                if let Some(seat) = self.seat_mut(seat) {
                    seat.commits += commits;
                }
                self.rest.client_committed(number, commits);
            }
            let mut unread = std::mem::take(&mut self.applied_unread);
            unread.extend(others.iter().map(Resource::id));
            self.tree_applied(last, committer, &mut unread);
            for surface in others.iter().rev() {
                if unread.remove(&surface.id()) {
                    self.tree_applied(surface, committer, &mut unread);
                }
            }
            self.applied_unread = unread;
        }
        applied.clear();
        self.applied = applied;
    }

    fn subsurface_destroyed(&mut self, surface: &WlSurface, parent: &WlSurface) {
        self.subsurface_gone(surface, parent);
    }

    fn destroyed(&mut self, surface: &WlSurface) {
        self.surfaces_gone = true;
        self.waits_surface_destroyed(surface);
        if let Some(parent) = get_parent(surface) {
            self.subsurface_gone(surface, &parent);
        }
        // The boundary: each module of Yuna's own drops its record of the surface.
        self.colour.surface_destroyed(&surface.id());
        if let Some(feed) = &mut self.scene_feed {
            feed.surface_destroyed(surface);
        }
        // A client may destroy a toplevel's surface before the toplevel: its window closes then.
        if self.toplevels.contains_key(&surface.id()) {
            self.toplevel_gone(surface);
        } else if get_role(surface) == Some(XDG_POPUP_ROLE) {
            self.popup_gone(surface);
        }
        if get_role(surface) == Some(crate::xwayland::SURFACE_ROLE) {
            self.x11.shell_surfaces.destroyed(&surface.id());
            self.x11_surface_destroyed(surface);
        }
    }
}

impl State {
    /// The subsurface `surface` leaves the tree of `parent`, at once: no commit of its parent's need
    /// follow, so its window is drawn again without it here.
    fn subsurface_gone(&mut self, surface: &WlSurface, parent: &WlSurface) {
        let root = tree_root(parent);
        let toplevel = crate::popups::popup_toplevel(&root).unwrap_or(root);
        let shown_on = self
            .toplevels
            .get(&toplevel.id())
            .and_then(|toplevel| toplevel.shown_on);
        if let Some(output) = shown_on {
            self.schedule_refresh_for_content(output, DrawCause::Commit(client_number(surface)));
        }
    }

    /// A transaction changed the tree of `committed`, the last of its surfaces there that it
    /// applied. `committer` is its client: its seat, and its number in the rest auditor.
    /// `unread` holds the other surfaces applied whose tree was not read yet: those of this tree are
    /// taken off.
    fn tree_applied(
        &mut self,
        committed: &WlSurface,
        committer: Option<(SeatId, u64)>,
        unread: &mut HashSet<ObjectId>,
    ) {
        let (top, root) = applied_top(committed);
        // Read before the buffer handler takes them: a buffer attached or removed anywhere in the
        // tree is something new to draw. Damage alone is not: Smithay keeps it until a buffer
        // comes, and draws nothing new for it.
        let mut content = false;
        let mut surfaces = std::mem::take(&mut self.applied_in_tree);
        with_surface_tree_downward(
            &top,
            (),
            |_, _, _| TraversalAction::DoChildren(()),
            |surface, states, _| {
                if surface == committed || (!unread.is_empty() && unread.remove(&surface.id())) {
                    surfaces.push(surface.clone());
                }
                let mut attributes = states.cached_state.get::<SurfaceAttributes>();
                let assigned = &attributes.current().buffer;
                content |= assigned.is_some();
                if matches!(assigned, Some(BufferAssignment::Removed))
                    && let Some(feed) = &mut self.scene_feed
                {
                    feed.surface_emptied(surface);
                    self.surfaces_gone = true;
                }
            },
            |_, _, _| true,
        );
        // It takes the buffers of the whole tree under a surface that waits for no parent, and does
        // nothing for another.
        on_commit_buffer_handler::<State>(&top);
        self.committing_client = committer.map(|(_, number)| number);
        self.committed_content = content;
        self.buffers_changed |= content;
        if let Some((seat, number)) = committer {
            // A popup's commit is its window's, as its window's trees hold it.
            let toplevel = crate::popups::popup_toplevel(&root).unwrap_or_else(|| root.clone());
            let window = self.toplevels.get(&toplevel.id()).and_then(|t| t.window);
            let now = self.clock.now();
            if let Some(seat) = self.seat_mut(seat) {
                let surface = committed.id().protocol_id();
                seat.record.commit(now, number, surface, window, content);
            }
        }
        for surface in &surfaces {
            self.tell_surface_preferred_scale(&root, surface);
            // The boundary (`waits.rs`): Smithay has applied the surface's state, so each module
            // of Yuna's own applies its state of the same commit. The X11 shell's notice of a first
            // serial pairs the surface with its X11 window here, so that its window takes this very
            // commit.
            let commit = || crate::waits::applied_commit(surface);
            self.colour.surface_applied(&surface.id(), commit);
            if get_role(surface) == Some(crate::xwayland::SURFACE_ROLE)
                && let Some(applied) = self.x11.shell_surfaces.applied(surface, commit())
            {
                self.x11_surface_serial(applied.server, surface.clone(), applied.serial);
            }
        }
        if self.toplevels.contains_key(&root.id()) {
            self.toplevel_committed(&root, &surfaces);
        } else if get_role(&root) == Some(XDG_POPUP_ROLE) {
            self.popup_committed(&root, &surfaces);
        } else if get_role(&root) == Some(crate::xwayland::SURFACE_ROLE) {
            // An override-redirect window's: a menu or a tooltip.
            self.x11_menu_committed(&root);
        }
        surfaces.clear();
        self.applied_in_tree = surfaces;
        self.committing_client = None;
    }
}

/// The highest surface of the tree of `surface`, itself or above it, whose state applied with that
/// of `surface`: the nearest that is no synchronised subsurface, which waits for no parent. And the
/// tree's root.
fn applied_top(surface: &WlSurface) -> (WlSurface, WlSurface) {
    // Nearly every commit's: a window's own surface, then a subsurface that waits for no parent.
    if get_parent(surface).is_none() {
        return (surface.clone(), surface.clone());
    }
    if !is_sync_subsurface(surface) {
        return (surface.clone(), tree_root(surface));
    }
    let mut chain = vec![surface.clone()];
    while let Some(parent) = chain.last().and_then(get_parent) {
        chain.push(parent);
    }
    // A surface under a synchronised one is synchronised: only the first ones up are.
    let top = chain.partition_point(is_sync_subsurface);
    let root = chain.len() - 1;
    (chain[top.min(root)].clone(), chain[root].clone())
}

/// The rest auditor's number of the client of `surface`: none once that client has left.
pub(crate) fn client_number(surface: &WlSurface) -> Option<u64> {
    let client = surface.client()?;
    client
        .get_data::<ClientState>()
        .map(|data| data.rest_number)
}

/// The root of the surface tree `surface` belongs to: itself, or the surface its subsurfaces
/// hang from.
pub(crate) fn tree_root(surface: &WlSurface) -> WlSurface {
    let mut root = surface.clone();
    while let Some(parent) = get_parent(&root) {
        root = parent;
    }
    root
}

impl BufferHandler for State {
    fn buffer_destroyed(&mut self, buffer: &WlBuffer) {
        // A dmabuf was imported when its buffer was created (`dmabuf.rs`): its texture goes with
        // it, even if nothing draws again.
        if get_dmabuf(buffer).is_ok() {
            self.surfaces_gone = true;
        }
        if let Some(feed) = &mut self.scene_feed {
            feed.buffer_destroyed(buffer);
        }
    }
}

impl ShmHandler for State {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

impl SeatHandler for State {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<State> {
        &mut self.seat_state
    }

    /// The cursor the client under a seat's pointer asked for, through `wl_pointer.set_cursor`
    /// or `cursor-shape`. Smithay passes on only a request whose serial is the pointer's last
    /// `enter` to that client, or, while a button or a drag holds the pointer, any of the client
    /// that holds it.
    fn cursor_image(&mut self, seat: &Seat<State>, image: CursorImageStatus) {
        if let Some(data) = seat_id(seat).and_then(|id| self.seat_mut(id)) {
            data.cursor = image;
        }
    }
}

/// Needed by `cursor-shape`, which also sets a tablet tool's cursor; Yuna has no tablet.
impl smithay::input::tablet::TabletSeatHandler for State {
    type ToolFocus = WlSurface;
}

/// Needed by Smithay's pointer on a `WlSurface`; no pointer constraint is offered yet.
impl PointerConstraintsHandler for State {}

impl OutputHandler for State {}

smithay::delegate_dispatch2!(State);
