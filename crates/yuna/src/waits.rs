//! The commits that wait for their buffer to be drawn
//! ([ADR-0211](../../../docs/adr/0211-a-commit-waits-in-its-queue-until-its-buffer-is-drawn.md)).
//!
//! A client that draws on a GPU commits its buffer before the GPU has drawn it. Such a commit is
//! held whole in Smithay's queue of commits by a [`Barrier`]: its buffer, its size and its frame
//! callbacks apply together, once its fence is done, and what the surface showed stays shown until
//! then. No frame of Yuna's waits. The commits of the same surface that follow wait behind it, and
//! a synchronised subsurface's wait holds its parent's commit.
//!
//! A wait has no time limit: a drawing that never ends holds its own window alone. It is let go
//! before that, its commit then applying at once and a frame perhaps waiting for the drawing as if
//! nothing held it, when:
//! - what follows needs its commit applied: its surface's buffer is removed, its window or its popup
//!   goes, its window not shown yet is asked to minimise, a popup or a dialog opens on a window or a
//!   popup not shown yet ([`State::apply_waiting`]);
//! - its image can never show: its surface goes, or is a synchronised subsurface that commits another
//!   image, or removes it, before its parent commits;
//! - too many wait: [`MOST_OF_A_SURFACE`], [`MOST_OF_A_CLIENT`].
//!
//! # The boundary with the protocol modules
//!
//! A protocol module of Yuna's own keeps its state of each surface in a record of its own, by
//! surface, never in Smithay's surface data (ADR-0159). Its double-buffered state is a
//! [`Buffered`](yuna_surfaces::Buffered): what a request writes is the state of the surface's next
//! commit, whose number [`next_commit`] gives; once Smithay applies a commit, `state.rs` tells each
//! module its number ([`applied_commit`]), and the module's state of that commit becomes current.
//! Smithay counts the commits as it takes its own state, so a module's applies exactly when
//! Smithay's does. When the surface is destroyed, each module drops its record. The modules on it:
//! colour management (`colour/`) and the X11 shell (`xwayland/shell.rs`).

use std::collections::HashMap;
use std::os::fd::{AsFd, OwnedFd};
use std::sync::atomic::Ordering;

use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::wayland::compositor::{
    Barrier, BufferAssignment, Cacheable, SurfaceAttributes, add_blocker, get_parent,
    is_sync_subsurface, with_states,
};
use smithay::wayland::dmabuf::get_dmabuf;
use wayland_server::backend::ClientId;
use wayland_server::protocol::wl_buffer::WlBuffer;
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{Client, DisplayHandle, Resource};
use yuna_surfaces::UpdateNumber;

use crate::fences::{FenceId, Fences, pending_drawing};
use crate::state::{ClientState, State};

/// The most commits of one surface that wait: at that many, its next one lets its waits go. The
/// figure of ADR-0164.
const MOST_OF_A_SURFACE: u64 = 32;

/// The most commits of one client that wait: at that many, each surface that commits lets its own
/// waits go. An Xwayland is one client: 64 of its windows may each have 4 images waiting. Each
/// commit of a client walks all those it has waiting.
const MOST_OF_A_CLIENT: usize = 256;

/// At that many, every wait of the client goes: its surfaces' own were not enough, since a commit
/// may also wait behind another surface's, through a subsurface moved from one window to another.
const FAR_TOO_MANY: usize = 2 * MOST_OF_A_CLIENT;

/// Test seam: the fence of a buffer, by its id in its client's protocol, whatever its kind.
pub(crate) type FenceOfBuffer = Box<dyn FnMut(u32) -> Option<OwnedFd>>;

/// Test seam: whether a dmabuf shown is being drawn in, by its buffer's id in its client's protocol.
pub(crate) type ShownUnfinished = Box<dyn FnMut(u32) -> bool>;

/// The commits of a surface, counted with its state in Smithay's cache: pending, the last one
/// asked; current, the last one applied. Smithay counts one more each time it takes the pending
/// state, at the surface's own commit or, for a synchronised subsurface, at its parent's. It counts
/// from the first time a number is asked: only their order matters, and most surfaces are never
/// asked.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Commits {
    number: u64,
}

impl Cacheable for Commits {
    fn commit(&mut self, _display: &DisplayHandle) -> Commits {
        self.number += 1;
        *self
    }

    fn merge_into(self, into: &mut Commits, _display: &DisplayHandle) {
        *into = self;
    }
}

/// The number of the commit that will take what `surface`'s requests write now.
pub(crate) fn next_commit(surface: &WlSurface) -> UpdateNumber {
    with_states(surface, |states| {
        UpdateNumber(states.cached_state.get::<Commits>().pending().number + 1)
    })
}

/// The number of the last commit of `surface` applied.
pub(crate) fn applied_commit(surface: &WlSurface) -> UpdateNumber {
    with_states(surface, |states| {
        UpdateNumber(states.cached_state.get::<Commits>().current().number)
    })
}

/// A commit held by one fence. A buffer has one a plane: planes of the same file are not told apart.
#[derive(Debug)]
struct Wait {
    fence: FenceId,
    barrier: Barrier,
    surface: WlSurface,
    /// For a synchronised subsurface, its parent and the commit of its parent that takes this one.
    /// Until the parent asks for that commit, a later commit of the subsurface replaces this one.
    taken_by: Option<(WlSurface, UpdateNumber)>,
}

impl Wait {
    fn is_taken(&self) -> bool {
        self.taken_by
            .as_ref()
            .is_none_or(|(parent, commit)| parent.is_alive() && next_commit(parent) > *commit)
    }
}

/// A client's waits.
struct ClientWaits {
    client: Client,
    /// In the order of its commits, at most [`FAR_TOO_MANY`].
    waits: Vec<Wait>,
}

/// The waits of every client.
pub(crate) struct Waits {
    fences: Fences,
    clients: HashMap<ClientId, ClientWaits>,
    /// Clients whose queue must be looked at again once the requests of this round are handled:
    /// a surface of theirs was destroyed, which leaves no commit to apply behind.
    to_look_at: Vec<Client>,
    /// The fences done, taken at one look: kept for its allocation.
    done: Vec<FenceId>,
    pub fence_of_buffer: Option<FenceOfBuffer>,
    pub shown_unfinished: Option<ShownUnfinished>,
}

impl Waits {
    pub(crate) fn new() -> std::io::Result<Waits> {
        Ok(Waits {
            fences: Fences::new()?,
            clients: HashMap::new(),
            to_look_at: Vec::new(),
            done: Vec::new(),
            fence_of_buffer: None,
            shown_unfinished: None,
        })
    }

    /// A descriptor readable while a fence waited for is done, for the event loop.
    pub(crate) fn readiness(&self) -> std::io::Result<OwnedFd> {
        self.fences.readiness()
    }

    /// How many fences are waited for.
    pub(crate) fn waited(&self) -> usize {
        self.fences.waited()
    }

    /// Lets go the waits of `client` that `chosen` picks. Their commits apply once the client's
    /// queue is looked at.
    fn let_go(&mut self, client: &ClientId, mut chosen: impl FnMut(&Wait) -> bool) {
        let Some(of_client) = self.clients.get_mut(client) else {
            return;
        };
        of_client.waits.retain(|wait| {
            let goes = chosen(wait);
            if goes {
                self.fences.forget(wait.fence);
                wait.barrier.signal();
            }
            !goes
        });
    }

    fn count(&self, client: &ClientId) -> usize {
        self.clients.get(client).map_or(0, |it| it.waits.len())
    }

    /// Drops the waits of a client that left: its commits never apply.
    pub(crate) fn client_left(&mut self, client: &ClientId) {
        self.let_go(client, |_| true);
        self.clients.remove(client);
    }

    /// The fences of the drawing in `buffer` that is not done.
    fn pending_fences(&mut self, buffer: &WlBuffer) -> Vec<OwnedFd> {
        if let Some(fence_of) = &mut self.fence_of_buffer {
            return fence_of(buffer.id().protocol_id()).into_iter().collect();
        }
        let Ok(dmabuf) = get_dmabuf(buffer) else {
            return Vec::new();
        };
        dmabuf
            .handles()
            .filter_map(|file| pending_drawing(file.as_fd()))
            .collect()
    }

    /// Whether one of the dmabufs `shown`, each on the surface beside it, is being drawn in as a
    /// frame that shows it is given to the GPU, which makes that frame wait. Nothing holds a commit
    /// for it: its client draws again in the image it shows, or its wait was let go. Each client's
    /// are counted, and the client named in the log once
    /// ([debt](../../../docs/debt.md#the-vulkan-renderer)).
    pub(crate) fn note_unfinished<'a>(
        &mut self,
        shown: impl Iterator<Item = (&'a WlSurface, &'a WlBuffer, &'a Dmabuf)>,
    ) -> bool {
        let mut any = false;
        for (surface, buffer, dmabuf) in shown {
            let unfinished = match &mut self.shown_unfinished {
                Some(unfinished) => unfinished(buffer.id().protocol_id()),
                None => dmabuf
                    .handles()
                    .any(|file| crate::fences::is_done(file) == Ok(false)),
            };
            if !unfinished {
                continue;
            }
            any = true;
            let client = surface.client();
            let Some(data) = client.as_ref().and_then(|it| it.get_data::<ClientState>()) else {
                continue;
            };
            if data.unfinished_images.fetch_add(1, Ordering::Relaxed) == 0 {
                tracing::warn!(
                    pid = data.process.pid,
                    program = data.process.name(),
                    "a client still draws in an image it shows, and a frame of Yuna's waits for \
                     it; said once per client"
                );
            }
        }
        any
    }
}

/// Whether `surface` is `top` or hangs from it, by its subsurfaces.
fn is_within(surface: &WlSurface, top: &WlSurface) -> bool {
    let mut at = Some(surface.clone());
    while let Some(surface) = at {
        if surface == *top {
            return true;
        }
        at = get_parent(&surface);
    }
    false
}

/// Names in the log, once, a client past a bound of its waits.
fn log_waits_let_go(client: &Client, waiting: usize) {
    if let Some(data) = client.get_data::<ClientState>()
        && !data.waits_bound_logged.swap(true, Ordering::Relaxed)
    {
        tracing::warn!(
            waiting,
            pid = data.process.pid,
            program = data.process.name(),
            "a client commits faster than it draws; some of its images are no longer waited for; \
             said once per client"
        );
    }
}

impl State {
    /// The client of `surface` asks for a commit, which Smithay has not taken yet: it is held until
    /// its buffer is drawn. The waits that must not last once it is asked are let go first: Smithay
    /// applies what they held just before it, or once this round's requests are handled if it is a
    /// synchronised subsurface's, which applies nothing by itself.
    pub(crate) fn commit_asked(&mut self, surface: &WlSurface) {
        let (buffer, removed) = with_states(surface, |states| {
            let mut attributes = states.cached_state.get::<SurfaceAttributes>();
            match &attributes.pending().buffer {
                Some(BufferAssignment::NewBuffer(buffer)) => (Some(buffer.clone()), false),
                Some(BufferAssignment::Removed) => (None, true),
                None => (None, false),
            }
        });
        let drawing = buffer
            .as_ref()
            .map_or_else(Vec::new, |buffer| self.waits.pending_fences(buffer));
        // Nearly every commit's end: nothing waits, and this one need not.
        if drawing.is_empty() && self.waits.waited() == 0 {
            return;
        }
        let Some(client) = surface.client() else {
            return;
        };
        let waiting = with_states(surface, |states| {
            let mut commits = states.cached_state.get::<Commits>();
            commits.pending().number - commits.current().number
        });
        let id = client.id();
        let synchronised = is_sync_subsurface(surface);
        let waited = self.waits.count(&id);
        if waited > 0 {
            if buffer.is_some() || removed {
                // Its image before, that its parent has not taken, can never show.
                self.waits
                    .let_go(&id, |wait| wait.surface == *surface && !wait.is_taken());
            }
            if removed && !synchronised {
                // Smithay resets the role of a window or a popup unmapped at once, not when the
                // commit applies: nothing asked after it may meet the window still shown.
                self.waits.let_go(&id, |wait| {
                    is_within(&wait.surface, surface)
                        || wait
                            .taken_by
                            .as_ref()
                            .is_some_and(|(parent, _)| is_within(parent, surface))
                });
            } else if let Some(parent) = self.unmapped_parent_of_unmapped(surface) {
                // A dialog opens beside its parent, if its parent is there.
                self.waits
                    .let_go(&id, |wait| is_within(&wait.surface, &parent));
            }
            // A synchronised subsurface's commit applies nothing by itself.
            if synchronised
                && self.waits.count(&id) < waited
                && !self.waits.to_look_at.contains(&client)
            {
                self.waits.to_look_at.push(client.clone());
            }
        }
        // A synchronised subsurface's commits wait in its parent's, whatever its fences do.
        if !synchronised && !self.make_room(surface, &client, waiting) {
            return;
        }
        if drawing.is_empty() {
            return;
        }
        let waited = self.waits.count(&id);
        if waited >= FAR_TOO_MANY {
            log_waits_let_go(&client, waited);
            return;
        }
        let taken_by = synchronised
            .then(|| get_parent(surface))
            .flatten()
            .map(|parent| {
                let commit = next_commit(&parent);
                (parent, commit)
            });
        for fence in drawing {
            let Some(fence) = self.waits.fences.wait(fence) else {
                continue;
            };
            let barrier = Barrier::new(false);
            add_blocker(surface, barrier.clone());
            self.waits
                .clients
                .entry(id.clone())
                .or_insert_with(|| ClientWaits {
                    client: client.clone(),
                    waits: Vec::new(),
                })
                .waits
                .push(Wait {
                    fence,
                    barrier,
                    surface: surface.clone(),
                    taken_by: taken_by.clone(),
                });
        }
    }

    /// Whether the commit of `surface` may wait, `waiting` of the surface's waiting already. If too
    /// many of its own or of its client's do, those of the surface are let go, and this one is not
    /// held.
    fn make_room(&mut self, surface: &WlSurface, client: &Client, waiting: u64) -> bool {
        let of_client = client
            .get_data::<ClientState>()
            .map_or(0, |data| data.compositor.waiting_transactions());
        if waiting < MOST_OF_A_SURFACE && of_client < MOST_OF_A_CLIENT {
            return true;
        }
        let far_too_many = of_client >= FAR_TOO_MANY;
        self.waits.let_go(&client.id(), |wait| {
            far_too_many || is_within(&wait.surface, surface)
        });
        log_waits_let_go(client, of_client);
        false
    }

    /// Fences are done: applies the commits they held.
    pub(crate) fn fences_done(&mut self) {
        let mut done = std::mem::take(&mut self.waits.done);
        if let Err(error) = self.waits.fences.take_done(&mut done) {
            tracing::warn!(%error, "the clients' fences could not be read");
        }
        let mut clients: Vec<Client> = Vec::new();
        for fence in done.drain(..) {
            for ClientWaits { client, waits } in self.waits.clients.values_mut() {
                if let Some(at) = waits.iter().position(|wait| wait.fence == fence) {
                    waits.remove(at).barrier.signal();
                    if !clients.contains(client) {
                        clients.push(client.clone());
                    }
                    break;
                }
            }
        }
        self.waits.done = done;
        for client in clients {
            self.look_at_queue(&client);
        }
    }

    /// Applies at once every commit of `surface` and its subsurfaces that waits: something asked
    /// now needs it. Never within a commit, whose own request applies what waits.
    pub(crate) fn apply_waiting(&mut self, surface: &WlSurface) {
        // None for a client that left: nothing of it applies any more.
        let Some(client) = surface.client() else {
            return;
        };
        if self.waits.count(&client.id()) == 0 {
            return;
        }
        self.waits
            .let_go(&client.id(), |wait| is_within(&wait.surface, surface));
        self.look_at_queue(&client);
    }

    /// `surface` is destroyed: its images never show. A commit of its parent's that took one goes
    /// on without it, once the round's requests are handled.
    pub(crate) fn waits_surface_destroyed(&mut self, surface: &WlSurface) {
        let Some(client) = surface.client() else {
            return;
        };
        if self.waits.count(&client.id()) == 0 {
            return;
        }
        self.waits
            .let_go(&client.id(), |wait| wait.surface == *surface);
        if !self.waits.to_look_at.contains(&client) {
            self.waits.to_look_at.push(client);
        }
    }

    /// Looks again at the queues that a surface destroyed in this round's requests may have freed.
    pub(crate) fn look_at_queues_again(&mut self) {
        for client in std::mem::take(&mut self.waits.to_look_at) {
            self.look_at_queue(&client);
        }
    }

    /// Applies the commits of `client` that nothing holds any more; none if it left, though its
    /// surfaces may still be there.
    fn look_at_queue(&mut self, client: &Client) {
        let display = self.display_handle.clone();
        if display
            .backend_handle()
            .get_client_data(client.id())
            .is_err()
        {
            return;
        }
        if let Some(data) = client.get_data::<ClientState>() {
            data.compositor.blocker_cleared(self, &display);
        }
    }
}
