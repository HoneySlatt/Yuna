//! Yuna's scene ([`yuna_scene`]) fed beside the GLES renderer, and checked against it
//! ([ADR-0205](../../../../docs/adr/0205-the-scene-fed-from-each-frame-and-checked-against-smithays.md)).
//!
//! The GLES path draws every frame; the scene draws nothing yet. With
//! [`Config::check_scene`](crate::Config::check_scene), which the tests turn on, each output's
//! refresh also feeds the scene what the output shows, latches it, and checks the render list
//! against the frame GLES drew. Off, as in the program, no scene is made.
//!
//! - `picture.rs`: what one output shows, in plain values;
//! - `read.rs`: writes that picture from Yuna's state and Smithay's;
//! - `tree.rs`: changes the scene from one picture to the next, by one batch of what changed;
//! - `check.rs`: compares the render list with Smithay's elements and with the pixels drawn.
//!
//! Each output has a root of its own in the one scene, and a view of it: a window that goes from
//! one output to another gets new nodes there. Only what an output shows has nodes.

mod check;
mod picture;
mod read;
mod tree;

use std::collections::HashMap;

use wayland_server::protocol::wl_buffer::WlBuffer;
use wayland_server::protocol::wl_surface::WlSurface;
use yuna_colour::description::NamedPrimaries;
use yuna_colour::steps::{BlendFormat, BlendTarget};
use yuna_motion::Drawn;
use yuna_scene::{Batch, Effects, Inert, Latch, NodeState, Scene, SceneId};
use yuna_types::OutputId;

use crate::Error;
use crate::frames::FailedDrawings;
use crate::render::{self, WindowElement};
use crate::state::State;
use crate::xwayland::ShownMenus;

use check::{Checked, FrameCheck};
use read::Reader;
use tree::{Fed, OutputTree, Shape};

/// The scene, what feeds it and what checks it.
#[derive(Debug)]
pub(crate) struct SceneFeed {
    scene: Scene,
    batch: Batch,
    effects: Effects,
    trees: HashMap<OutputId, OutputTree>,
    reader: Reader,
    check: FrameCheck,
    /// What every output blends into.
    target: BlendTarget,
    /// The surfaces of the picture being fed, in its order: what the check finds Smithay's
    /// elements by.
    surfaces: Vec<WlSurface>,
    /// The nodes past a bound, so that a client that keeps making some logs a few lines.
    past_bounds: FailedDrawings,
}

impl SceneFeed {
    pub(crate) fn new() -> Result<SceneFeed, Error> {
        let srgb = NamedPrimaries::Srgb.chromaticities();
        let target = BlendTarget::new(srgb, BlendFormat::Unorm8, 8)
            .ok_or_else(|| Error::Renderer("no 8-bit sRGB target to blend into".to_owned()))?;
        Ok(SceneFeed {
            // A Yuna has one scene, whose lists never leave its feed.
            scene: Scene::new(SceneId(0)),
            batch: Batch::new(),
            effects: Effects::new(),
            trees: HashMap::new(),
            reader: Reader::default(),
            check: FrameCheck::default(),
            target,
            surfaces: Vec::new(),
            past_bounds: FailedDrawings::default(),
        })
    }

    /// Forgets `surface`, which its client destroyed.
    pub(crate) fn surface_destroyed(&mut self, surface: &WlSurface) {
        self.reader.surface_destroyed(surface);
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

    /// Feeds the scene what output `index` of `state` shows at this refresh, latches its view, and
    /// checks the list against `elements`, Smithay's, front to back, and what drawing them gave.
    fn check_frame(
        &mut self,
        state: &mut State,
        index: usize,
        (shown, menus): (&[Drawn], &ShownMenus),
        elements: &[WindowElement],
        drawing: &Result<Option<usize>, Error>,
    ) {
        let output = &state.outputs[index];
        let (id, frame) = (output.id, output.frame);
        let shape = Shape {
            width: output.mode.width(),
            height: output.mode.height(),
            scale: output.mode.scale(),
        };
        let tree = self
            .trees
            .entry(id)
            .or_insert_with(|| OutputTree::new(shape, render::background(), self.target));
        self.surfaces.clear();
        let picture = tree.next_picture();
        self.reader
            .read(state, output, (shown, menus), picture, &mut self.surfaces);
        let fed = tree.feed(shape, &mut self.scene, &mut self.batch, &mut self.effects);
        // What the scene refuses is a bug of this feed, and every other end of a feed is checked
        // below: in the tests, the one place it runs, it fails the test.
        assert!(
            matches!(fed, Ok(Fed::Applied)),
            "the scene refused output {}'s frame: {fed:?}",
            id.0
        );
        self.log_past_bounds(state);
        assert!(
            self.reader
                .names_only_live(|object| state.display_handle.object_info(object.clone()).is_ok()),
            "a surface or a buffer kept its name past its life"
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
    }

    /// Logs the nodes the last batch made inert, past a bound: they are not drawn.
    fn log_past_bounds(&mut self, state: &State) {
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
    /// Feeds the scene and checks it, if Yuna was started to
    /// ([`Config::check_scene`](crate::Config::check_scene)): after output `index`'s frame,
    /// which shows `shown` and `menus`, was drawn from `elements` with `drawing` as its end.
    pub(crate) fn check_scene(
        &mut self,
        index: usize,
        shown: (&[Drawn], &ShownMenus),
        elements: &[WindowElement],
        drawing: &Result<Option<usize>, Error>,
    ) {
        // Taken out while it reads the state.
        let Some(mut feed) = self.scene_feed.take() else {
            return;
        };
        feed.check_frame(self, index, shown, elements, drawing);
        self.scene_feed = Some(feed);
    }
}
