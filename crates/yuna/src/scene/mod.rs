//! Yuna's scene ([`yuna_scene`]), fed at each refresh of an output what it shows
//! ([ADR-0205](../../../../docs/adr/0205-the-scene-fed-from-each-frame-and-checked-against-smithays.md),
//! [ADR-0208](../../../../docs/adr/0208-vulkan-in-yuna-behind-a-switch-one-copy-a-surface-the-loop-waiting-for-each-frame.md)):
//!
//! - with the Vulkan renderer, its render list is the frame: [`SceneFeed::draw_frame`] latches it
//!   and gives it to the GPU; what the GPU then reads is held until it is done
//!   ([`GivenFrame`], `flights.rs`);
//! - with the GLES renderer, GLES draws, and the scene is fed only to be checked against the frame
//!   GLES drew, in the tests ([`Config::check_scene`](crate::Config::check_scene)); in the program
//!   no scene is made.
//!
//! The parts:
//!
//! - `picture.rs`: what one output shows, in plain values;
//! - `read.rs`: writes that picture from Yuna's state and Smithay's, and names the buffers;
//! - `tree.rs`: changes the scene from one picture to the next, by one batch of what changed;
//! - `copies.rs`: what the Vulkan renderer reads of the clients' buffers, copied or in place;
//! - `check.rs`: compares the render list with Smithay's elements and with the pixels drawn.
//!
//! Each output has a root of its own in the one scene, and a view of it: a window that goes from
//! one output to another gets new nodes there. Only what an output shows has nodes.

mod check;
mod copies;
mod picture;
mod read;
mod tree;

use rustc_hash::FxHashMap;
use wayland_server::protocol::wl_buffer::WlBuffer;
use wayland_server::protocol::wl_surface::WlSurface;
use yuna_colour::steps::{BlendFormat, BlendTarget};
use yuna_motion::Drawn;
use yuna_render::{Frame, RenderError, Renderer};
use yuna_scene::{
    Batch, Damage, Effects, Inert, Latch, NodeState, RenderList, Scene, SceneId, ViewId,
    ViewRefusal,
};
use yuna_types::OutputId;

use crate::Error;
use crate::flights::{no_room_for_a_frame, overdue_frame};
use crate::frames::FailedDrawings;
use crate::render::gles::{self, WindowElement};
use crate::render::vulkan::VulkanTarget;
use crate::render::{self, SessionRenderer, Target};
use crate::state::State;
use crate::xwayland::ShownMenus;

use check::{Checked, FrameCheck};
use read::{HeldBuffers, Reader};
use tree::{Fed, OutputTree, Shape};

/// The scene, what feeds it, and what draws or checks its lists.
#[derive(Debug)]
pub(crate) struct SceneFeed {
    scene: Scene,
    batch: Batch,
    effects: Effects,
    trees: FxHashMap<OutputId, OutputTree>,
    reader: Reader,
    check: FrameCheck,
    /// What every output blends into.
    target: BlendTarget,
    /// The surfaces of the picture being fed, in its order: what the check finds Smithay's
    /// elements by.
    surfaces: Vec<WlSurface>,
    /// The nodes past a bound, so that a client that keeps making some logs a few lines.
    past_bounds: FailedDrawings,
    /// The batches the scene refused, so that a bug met at each frame logs a few lines.
    refused: FailedDrawings,
    /// The buffers not drawn, unread or too large, so that one met at each frame logs a few lines.
    undrawn: FailedDrawings,
    too_large: FailedDrawings,
}

/// A frame given to the GPU, with what it may still read of Yuna's and its clients'.
#[derive(Debug)]
pub(crate) struct GivenFrame {
    pub frame: Frame,
    list: RenderList,
    /// The dmabufs it shows: released to its client, one would be drawn in while the renderer still
    /// reads it. What was copied needs no such care.
    _dmabufs: HeldBuffers,
}

/// What drawing an output did.
#[derive(Debug)]
pub(crate) enum Drew {
    /// Nothing was damaged.
    Nothing,
    /// It is drawn: how many rectangles were damaged.
    Done(usize),
    /// The GPU draws it, with how many rectangles damaged.
    Given(usize, Box<GivenFrame>),
}

/// Why output `id` has no new frame: `error`, the renderer's.
pub(crate) fn not_drawn(id: OutputId, error: RenderError) -> Error {
    Error::Renderer(format!("cannot draw output {}: {error}", id.0))
}

/// Why output `id` has no new frame: `why`, on the scene's side.
fn no_frame(id: OutputId, why: impl std::fmt::Debug) -> Error {
    Error::Renderer(format!(
        "the scene has no frame of output {}: {why:?}",
        id.0
    ))
}

impl SceneFeed {
    pub(crate) fn new() -> Result<SceneFeed, Error> {
        Ok(SceneFeed {
            // A Yuna has one scene, whose lists never leave its feed.
            scene: Scene::new(SceneId(0)),
            batch: Batch::new(),
            effects: Effects::new(),
            trees: FxHashMap::default(),
            reader: Reader::default(),
            check: FrameCheck::default(),
            target: BlendTarget::sdr(BlendFormat::Unorm8),
            surfaces: Vec::new(),
            past_bounds: FailedDrawings::default(),
            refused: FailedDrawings::default(),
            undrawn: FailedDrawings::default(),
            too_large: FailedDrawings::default(),
        })
    }

    /// Forgets `surface`, which its client destroyed.
    pub(crate) fn surface_destroyed(&mut self, surface: &WlSurface) {
        self.reader.surface_destroyed(surface);
    }

    /// Forgets the content of `surface`, whose client took its buffer away.
    pub(crate) fn surface_emptied(&mut self, surface: &WlSurface) {
        self.reader.surface_emptied(surface);
    }

    /// Forgets the name of `buffer`, which its client destroyed.
    pub(crate) fn buffer_destroyed(&mut self, buffer: &WlBuffer) {
        self.reader.buffer_destroyed(buffer);
    }

    /// Takes `output`, removed, out of the scene.
    pub(crate) fn output_removed(&mut self, output: OutputId) {
        self.check.output_removed(output);
        if let Some(tree) = self.trees.remove(&output) {
            tree.remove(&mut self.scene, &mut self.batch, &mut self.effects);
        }
    }

    /// Takes back `given`, which the GPU is done with: its buffers may go back to their clients.
    pub(crate) fn take_back(&mut self, given: GivenFrame) {
        self.scene.return_list(given.list, &mut self.effects);
    }

    /// Lets go the renderer's copies of the contents nothing shows any more, and the dmabufs it
    /// imported that nothing shows or that their clients got back.
    pub(crate) fn release_textures(&mut self, renderer: &mut Renderer) {
        let scene = &self.scene;
        self.reader.forget_ended(
            |name| scene.buffer_uses(name) > 0,
            |name| renderer.forget(name),
        );
    }

    /// Feeds the scene what output `index` of `state` shows at this refresh, `shown` and `menus`.
    fn feed(
        &mut self,
        state: &State,
        index: usize,
        shown: (&[Drawn], &ShownMenus),
    ) -> Result<Fed, ViewRefusal> {
        let output = &state.outputs[index];
        let shape = Shape {
            width: output.mode.width(),
            height: output.mode.height(),
            scale: output.mode.scale(),
        };
        let tree = self
            .trees
            .entry(output.id)
            .or_insert_with(|| OutputTree::new(shape, render::background(), self.target));
        self.surfaces.clear();
        let picture = tree.next_picture();
        self.reader
            .read(state, output, shown, picture, &mut self.surfaces);
        let fed = tree.feed(shape, &mut self.scene, &mut self.batch, &mut self.effects);
        self.log_past_bounds(state);
        fed
    }

    /// Draws what changed of output `index` of `state`, which shows `shown` and `menus`, through
    /// the Vulkan `renderer`, which gives it to the GPU without waiting. The output has no frame in
    /// flight.
    fn draw_frame(
        &mut self,
        state: &mut State,
        index: usize,
        shown: (&[Drawn], &ShownMenus),
    ) -> Result<Drew, Error> {
        let id = state.outputs[index].id;
        self.feed_to_draw(state, index, shown)?;
        let view = self
            .view_of(id)
            .ok_or_else(|| no_frame(id, "it has no view"))?;
        let output = &mut state.outputs[index];
        let (SessionRenderer::Vulkan(renderer), Target::Vulkan(target)) =
            (&mut state.renderer, &mut output.target)
        else {
            return Err(render::foreign_target(id.0));
        };
        if target.whole_next {
            self.scene.draw_whole(view).map_err(|e| no_frame(id, e))?;
        }
        let latch = self.scene.latch(view, output.frame, &mut self.effects);
        // Before the frame is given to the GPU, which would have it wait for whoever draws in a
        // dmabuf still imported (ADR-0210).
        self.release_textures(renderer);
        if matches!(latch, Ok(Latch::List(_)))
            && state.waits.note_unfinished(self.reader.copies().shown())
        {
            state.counters.frames_with_unfinished_images += 1;
        }
        let drawn = match latch {
            Ok(Latch::List(list)) => self.draw_list(renderer, target, id, list),
            Ok(Latch::Unchanged) => Ok(Drew::Nothing),
            Ok(Latch::Busy) => Err(no_frame(id, "its last list is still out")),
            Err(e) => Err(no_frame(id, e)),
        }?;
        if let Drew::Given(_, given) = &drawn
            && let Frame {
                missing, layered, ..
            } = given.frame
            && (missing > 0 || layered)
            && let Some(not_logged) = self.undrawn.failed(state.clock.now())
        {
            tracing::warn!(
                output = id.0,
                missing,
                layered,
                since_last_line = not_logged,
                "a frame lacks buffers that could not be read or had no memory, or, layered, the \
                 memory to fade or round a window as one picture"
            );
        }
        Ok(drawn)
    }

    /// Feeds the scene the frame of output `index` of `state`. A batch the scene refused, then took
    /// whole, is logged: the frame is right all the same.
    fn feed_to_draw(
        &mut self,
        state: &State,
        index: usize,
        shown: (&[Drawn], &ShownMenus),
    ) -> Result<(), Error> {
        let id = state.outputs[index].id;
        match self.feed(state, index, shown) {
            Ok(Fed::Applied) => Ok(()),
            Ok(Fed::Rebuilt {
                refusal,
                again: None,
            }) => {
                if let Some(not_logged) = self.refused.failed(state.clock.now()) {
                    tracing::error!(
                        ?refusal,
                        output = id.0,
                        since_last_line = not_logged,
                        "the scene refused a frame's changes, and was fed it whole"
                    );
                }
                Ok(())
            }
            Ok(Fed::Rebuilt {
                again: Some(refusal),
                ..
            }) => Err(no_frame(id, refusal)),
            Err(refusal) => Err(no_frame(id, refusal)),
        }
    }

    /// Has the GPU draw `list`, output `id`'s, into `target`, which holds no frame from here until
    /// that one is done.
    fn draw_list(
        &mut self,
        renderer: &mut Renderer,
        target: &mut VulkanTarget,
        id: OutputId,
        list: RenderList,
    ) -> Result<Drew, Error> {
        let damaged = match list.damage(1) {
            Damage::Whole => 1,
            Damage::Rects(rects) => rects.len(),
        };
        if damaged == 0 {
            self.scene.return_list(list, &mut self.effects);
            return Ok(Drew::Nothing);
        }
        target.draw_whole();
        match renderer.draw(&list, &mut target.canvas, self.reader.copies()) {
            Ok(frame) => {
                // No client's request was read since the frame was fed: its surfaces still hold
                // what it shows.
                let _dmabufs = HeldBuffers::dmabufs_of(&self.surfaces);
                let given = GivenFrame {
                    frame,
                    list,
                    _dmabufs,
                };
                Ok(Drew::Given(damaged, Box::new(given)))
            }
            Err(error) => {
                self.scene.return_list(list, &mut self.effects);
                Err(not_drawn(id, error))
            }
        }
    }

    fn view_of(&self, output: OutputId) -> Option<ViewId> {
        self.trees.get(&output).and_then(OutputTree::view)
    }

    /// Feeds the scene what output `index` of `state` shows at this refresh, latches its view, and
    /// checks the list against `elements`, Smithay's, front to back, and what drawing them gave.
    fn check_frame(
        &mut self,
        state: &mut State,
        index: usize,
        shown: (&[Drawn], &ShownMenus),
        elements: &[WindowElement],
        drawing: &Result<Option<usize>, Error>,
    ) {
        let (id, frame) = (state.outputs[index].id, state.outputs[index].frame);
        let fed = self.feed(state, index, shown);
        // What the scene refuses is a bug of this feed, and every other end of a feed is checked
        // below: in the tests, the one place it runs, it fails the test.
        assert!(
            matches!(fed, Ok(Fed::Applied)),
            "the scene refused output {}'s frame: {fed:?}",
            id.0
        );
        assert!(
            self.reader
                .names_only_live(|object| state.display_handle.object_info(object.clone()).is_ok()),
            "a surface or a dmabuf kept its name past its life"
        );
        let Some(tree) = self.trees.get(&id) else {
            panic!(
                "output {} was just fed, and has no place in the scene",
                id.0
            );
        };
        assert!(
            self.trees
                .keys()
                .all(|id| state.outputs.iter().any(|output| output.id == *id))
                && self.scene.view_count() == self.trees.len(),
            "an output that went kept its place in the scene"
        );
        let latch = tree
            .view()
            .and_then(|view| self.scene.latch(view, frame, &mut self.effects).ok());
        let Some(latch) = latch else {
            panic!("output {} has no view in the scene", id.0);
        };
        let checked = Checked {
            tree,
            surfaces: &self.surfaces,
            past_bounds: tree
                .nodes()
                .any(|node| self.scene.node_state(node) == NodeState::Inert),
        };
        self.check.check(
            &mut state.renderer,
            &mut state.outputs[index],
            &checked,
            &latch,
            elements,
            drawing,
        );
        if let Latch::List(list) = latch {
            self.scene.return_list(list, &mut self.effects);
        }
        let scene = &self.scene;
        self.reader
            .forget_ended(|name| scene.buffer_uses(name) > 0, |_| {});
    }

    /// Logs what the last frame fed shows without: a buffer larger than the renderer draws, and the
    /// nodes the batch made inert, past a bound.
    fn log_past_bounds(&mut self, state: &State) {
        if let Some(size) = self.reader.too_large()
            && let Some(not_logged) = self.too_large.failed(state.clock.now())
        {
            tracing::warn!(
                width = size.width,
                height = size.height,
                since_last_line = not_logged,
                "a buffer larger than the renderer draws is not drawn"
            );
        }
        let Some(Inert { bound, .. }) = self.effects.inert().first() else {
            return;
        };
        if let Some(not_logged) = self.past_bounds.failed(state.clock.now()) {
            tracing::warn!(
                ?bound,
                nodes = self.effects.inert().len(),
                since_last_line = not_logged,
                "surfaces past a bound of the scene are not drawn"
            );
        }
    }
}

impl State {
    /// Draws what changed of output `index`, which shows `shown` and the X11 menus `menus`: GLES
    /// until the drawing is done, Vulkan by giving it to the GPU.
    pub(crate) fn draw_output(
        &mut self,
        index: usize,
        shown: (&[Drawn], &ShownMenus),
    ) -> Result<Drew, Error> {
        let with_vulkan = matches!(self.renderer, SessionRenderer::Vulkan(_));
        let crowded = with_vulkan && self.too_many_frames_out();
        // Taken out while it reads the state.
        let mut feed = self.scene_feed.take();
        let drawing = match (&mut self.renderer, &mut feed) {
            // Its last frame is overdue: the GPU may still draw in its image.
            (SessionRenderer::Vulkan(_), _) if self.outputs[index].flight.is_some() => {
                Err(overdue_frame(self.outputs[index].id))
            }
            (SessionRenderer::Vulkan(_), _) if crowded => {
                Err(no_room_for_a_frame(self.outputs[index].id))
            }
            (SessionRenderer::Vulkan(_), Some(feed)) => feed.draw_frame(self, index, shown),
            (SessionRenderer::Vulkan(_), None) => Err(Error::Renderer(
                "the Vulkan renderer has no scene".to_owned(),
            )),
            (SessionRenderer::Gles(renderer), feed) => {
                let windows = gles::Windows {
                    windows: &self.windows,
                    toplevels: &self.toplevels,
                    x11: &self.x11,
                };
                let output = &mut self.outputs[index];
                let elements = gles::frame_elements(renderer, windows, output, shown);
                let drawing = match &mut output.target {
                    Target::Gles(target) => gles::draw(renderer, output.id.0, target, &elements),
                    Target::Vulkan(_) => Err(render::foreign_target(output.id.0)),
                };
                if let Some(feed) = feed {
                    feed.check_frame(self, index, shown, &elements, &drawing);
                }
                drawing.map(|damaged| damaged.map_or(Drew::Nothing, Drew::Done))
            }
        };
        self.scene_feed = feed;
        drawing
    }
}
