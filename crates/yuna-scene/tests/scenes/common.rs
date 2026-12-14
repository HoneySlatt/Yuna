//! What the scene's tests share: a view's configuration, latching a list, a plain reference
//! rasteriser of lists, and the property tests' count of cases.

use std::collections::HashMap;

use yuna_colour::description::{Description, NamedPrimaries, sdr_description};
use yuna_colour::steps::{BlendFormat, BlendTarget, FinalSteps};
use yuna_scene::{
    Batch, BufferSize, Colour, Content, Damage, Effects, Latch, NewBuffer, NodeId, Owner, Refusal,
    RenderList, Scene, SceneId, ViewConfig, ViewId, ZOrder,
};
use yuna_types::{BufferId, ClientId, FrameId, PixelRect, Point, Rect, Scale, Size, Transform};

/// A scene with a root group of 10,000 by 10,000 units at the origin, a batch and effects.
pub struct Stage {
    pub scene: Scene,
    pub batch: Batch,
    pub effects: Effects,
    pub root: NodeId,
    made: u64,
}

impl Stage {
    pub fn new() -> Stage {
        Stage::of_scene(SceneId(1))
    }

    /// A stage of another scene than [`Stage::new`]'s, for the tests that hand one scene's list to
    /// another.
    pub fn elsewhere() -> Stage {
        Stage::of_scene(SceneId(2))
    }

    fn of_scene(id: SceneId) -> Stage {
        let mut scene = Scene::new(id);
        let root = scene.new_node_id(Owner::Yuna);
        let mut stage = Stage {
            scene,
            batch: Batch::new(),
            effects: Effects::new(),
            root,
            made: 0,
        };
        stage.batch.create_group(root, None, ZOrder::Top);
        stage.batch.set_size(
            root,
            Size {
                w: 10_000.0,
                h: 10_000.0,
            },
        );
        stage.apply();
        stage
    }

    /// A new id, of a client among several so that none reaches its bound.
    pub fn id(&mut self) -> NodeId {
        self.made += 1;
        self.scene
            .new_node_id(Owner::Client(ClientId(self.made / 4_000 + 1)))
    }

    /// Applies the batch, which must be valid, and clears it.
    pub fn apply(&mut self) {
        let applied = self.scene.apply(&self.batch, &mut self.effects);
        assert_eq!(applied, Ok(()), "a valid batch");
        self.batch.clear();
    }

    /// Applies the batch, clears it, and gives the outcome.
    pub fn try_apply(&mut self) -> Result<(), Refusal> {
        let applied = self.scene.apply(&self.batch, &mut self.effects);
        self.batch.clear();
        applied
    }

    /// Writes a group at `place` under `parent`.
    pub fn group(&mut self, parent: NodeId, place: Rect) -> NodeId {
        let node = self.id();
        self.batch.create_group(node, Some(parent), ZOrder::Top);
        self.place(node, place);
        node
    }

    /// Writes an opaque white fill at `place` under `parent`, its opaque region whole.
    pub fn fill(&mut self, parent: NodeId, place: Rect) -> NodeId {
        let node = self.id();
        self.batch.create_fill(node, Some(parent), ZOrder::Top);
        self.place(node, place);
        self.batch.set_colour(node, WHITE);
        self.batch
            .set_opaque_region(node, &[Rect::new(0.0, 0.0, place.w, place.h)]);
        node
    }

    /// Writes a surface at `place` under `parent` showing buffer `buffer` of `width` by `height`,
    /// its content of generation 1.
    pub fn surface(
        &mut self,
        parent: NodeId,
        place: Rect,
        buffer: u64,
        (width, height): (u32, u32),
    ) -> NodeId {
        let node = self.id();
        self.batch.create_surface(node, Some(parent), ZOrder::Top);
        self.place(node, place);
        self.batch.set_buffer(
            node,
            Some(NewBuffer {
                id: BufferId(buffer),
                size: BufferSize { width, height },
            }),
            1,
            &[],
        );
        node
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

    /// Adds a view of the root from the origin.
    pub fn view(&mut self, width: u32, height: u32, count: u16) -> ViewId {
        self.scene
            .add_view(config(self.root, width, height, count))
            .expect("a view")
    }
}

pub const WHITE: Colour = Colour {
    red: 1.0,
    green: 1.0,
    blue: 1.0,
    alpha: 1.0,
};

/// A colour of its own for `index`, opaque.
pub fn colour(index: u32) -> Colour {
    Colour {
        red: (index % 7) as f32 / 7.0,
        green: (index % 11) as f32 / 11.0,
        blue: (index % 13) as f32 / 13.0,
        alpha: 1.0,
    }
}

/// A description of its own for `index`: sRGB's, its peak luminance moved.
pub fn description(index: u32) -> Description {
    let mut description = sdr_description();
    description.luminances.max = 100 + index;
    description
}

/// A pixel rectangle.
pub fn pixels(x: u32, y: u32, width: u32, height: u32) -> PixelRect {
    PixelRect {
        x,
        y,
        width,
        height,
    }
}

/// The cases a property test runs: `PROPTEST_CASES` if set, or `default`.
pub fn cases(default: u32) -> u32 {
    std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|cases| cases.parse().ok())
        .unwrap_or(default)
}

/// An sRGB target of 8 bits.
pub fn target() -> BlendTarget {
    BlendTarget::new(
        NamedPrimaries::Srgb.chromaticities(),
        BlendFormat::Unorm8,
        8,
    )
    .expect("8 alpha bits suit 8-bit unorm")
}

/// The scale of `count` 120ths.
pub fn scale(count: u16) -> Scale {
    Scale::from_120ths(count).expect("a scale within bounds")
}

/// A view of `root` from the origin, `width` by `height` pixels at `count` 120ths, untransformed,
/// one frame in flight.
pub fn config(root: NodeId, width: u32, height: u32, count: u16) -> ViewConfig {
    ViewConfig {
        root,
        origin: Point { x: 0.0, y: 0.0 },
        scale: scale(count),
        transform: Transform::Normal,
        width,
        height,
        frames_in_flight: 1,
        steps: FinalSteps::NONE,
        target: target(),
        filter: yuna_scene::Filter::OUTPUT,
        copies: None,
    }
}

/// Latches `view`, expecting a list.
pub fn latch(scene: &mut Scene, view: ViewId, frame: u64) -> RenderList {
    let mut effects = Effects::new();
    match scene.latch(view, FrameId(frame), &mut effects) {
        Ok(Latch::List(list)) => list,
        other => panic!("expected a list, got {other:?}"),
    }
}

/// Latches `view`, expecting no list.
pub fn latch_unchanged(scene: &mut Scene, view: ViewId) {
    let mut effects = Effects::new();
    match scene.latch(view, FrameId(0), &mut effects) {
        Ok(Latch::Unchanged) => {}
        other => panic!("expected nothing changed, got {other:?}"),
    }
}

/// Latches `view`, expecting a list, and returns it at once: a frame drawn.
pub fn latch_and_return(scene: &mut Scene, view: ViewId, frame: u64) {
    let list = latch(scene, view, frame);
    give_back(scene, list);
}

/// Returns `list`, giving the buffers it released.
pub fn give_back(scene: &mut Scene, list: RenderList) -> Vec<yuna_types::BufferId> {
    let mut effects = Effects::new();
    scene.return_list(list, &mut effects);
    effects.released().to_vec()
}

/// The entry of `node` in `list`, if drawn.
pub fn entry_of(list: &RenderList, node: NodeId) -> Option<&yuna_scene::Entry> {
    list.entries().iter().find(|entry| entry.node == node)
}

/// Every rectangle of age 1's damage.
pub fn damage_rects(list: &RenderList) -> Vec<PixelRect> {
    match list.damage(1) {
        Damage::Rects(rects) => rects.to_vec(),
        Damage::Whole => vec![PixelRect {
            x: 0,
            y: 0,
            width: list.size().0,
            height: list.size().1,
        }],
    }
}

/// Whether the pixel (`x`, `y`) lies in any of `rects`.
pub fn in_rects(rects: &[PixelRect], x: u32, y: u32) -> bool {
    rects.iter().any(|rect| contains(rect, x, y))
}

pub fn contains(rect: &PixelRect, x: u32, y: u32) -> bool {
    x >= rect.x
        && y >= rect.y
        && u64::from(x) < u64::from(rect.x) + u64::from(rect.width)
        && u64::from(y) < u64::from(rect.y) + u64::from(rect.height)
}

/// The pixels a list of damage rectangles covers, as a set.
pub fn covered(rects: &[PixelRect], width: u32, height: u32) -> Vec<bool> {
    let mut pixels = vec![false; (width * height) as usize];
    for y in 0..height {
        for x in 0..width {
            pixels[(y * width + x) as usize] = in_rects(rects, x, y);
        }
    }
    pixels
}

// ----- The reference rasteriser -----

/// A surface's content as its client drew it: for each pixel of its buffer, the generation that
/// last changed it. Its colour there is derived from that generation and the surface's key.
#[derive(Debug, Clone)]
pub struct Content2d {
    pub key: u64,
    pub width: u32,
    pub height: u32,
    pub versions: Vec<u64>,
}

impl Content2d {
    pub fn new(key: u64, width: u32, height: u32, version: u64) -> Content2d {
        Content2d {
            key,
            width,
            height,
            versions: vec![version; (width * height) as usize],
        }
    }

    /// Marks `rect`, cut to the buffer, changed to `version`.
    pub fn damage(&mut self, rect: yuna_types::BufferRect, version: u64) {
        let x1 = (u64::from(rect.x) + u64::from(rect.width)).min(u64::from(self.width)) as u32;
        let y1 = (u64::from(rect.y) + u64::from(rect.height)).min(u64::from(self.height)) as u32;
        for y in rect.y.min(self.height)..y1 {
            for x in rect.x.min(self.width)..x1 {
                self.versions[(y * self.width + x) as usize] = version;
            }
        }
    }

    pub fn colour_at(&self, x: u32, y: u32) -> [f64; 3] {
        let version = self.versions[(y * self.width + x) as usize];
        colour_of(self.key, version)
    }
}

/// A colour derived from two numbers, each channel from 0 to 1.
pub fn colour_of(key: u64, version: u64) -> [f64; 3] {
    let mut hash = key
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(version.wrapping_mul(0xC2B2_AE3D_27D4_EB4F));
    hash ^= hash >> 29;
    hash = hash.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    hash ^= hash >> 32;
    [
        (hash & 0xFF) as f64 / 255.0,
        ((hash >> 8) & 0xFF) as f64 / 255.0,
        ((hash >> 16) & 0xFF) as f64 / 255.0,
    ]
}

/// Where a transform takes normalised coordinates, as the crate's documentation states it.
pub fn turn(transform: Transform, a: f64, b: f64) -> (f64, f64) {
    match transform {
        Transform::Normal => (a, b),
        Transform::Rotate90 => (b, 1.0 - a),
        Transform::Rotate180 => (1.0 - a, 1.0 - b),
        Transform::Rotate270 => (1.0 - b, a),
        Transform::Flipped => (1.0 - a, b),
        Transform::Flipped90 => (b, a),
        Transform::Flipped180 => (a, 1.0 - b),
        Transform::Flipped270 => (1.0 - b, 1.0 - a),
    }
}

/// The transform that undoes `transform`, found by trying each.
pub fn undo(transform: Transform) -> Transform {
    let points = [(0.25, 0.125), (0.5, 0.875), (0.75, 0.375)];
    Transform::ALL
        .into_iter()
        .find(|candidate| {
            points.iter().all(|&(a, b)| {
                let (p, q) = turn(transform, a, b);
                turn(*candidate, p, q) == (a, b)
            })
        })
        .expect("each transform has an inverse")
}

/// An image of a view: a colour per pixel.
pub type Image = Vec<[f64; 3]>;

/// What an entry's colour description does to its colours here: scales them by its peak luminance
/// over 1,000, so that a description changed shows, and one read at another index shows wrong. An
/// entry with none keeps its colours.
fn tint(list: &RenderList, entry: &yuna_scene::Entry) -> f64 {
    entry.description.map_or(1.0, |index| {
        let description = list
            .description(index)
            .expect("an entry's description is in its list's table");
        f64::from(description.luminances.max) / 1_000.0
    })
}

/// The colour of pixel (`x`, `y`) of `list`: the background, black, with every entry laid over it
/// back to front, each inside its visible region and its rounded corners, blended by its opacity,
/// its colours scaled by its description ([`tint`]). A buffer is sampled at the pixel's centre,
/// nearest pixel, through the entry's destination, transform and source.
pub fn pixel(list: &RenderList, contents: &HashMap<NodeId, Content2d>, x: u32, y: u32) -> [f64; 3] {
    let mut colour = [0.0; 3];
    let (cx, cy) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
    for entry in list.entries() {
        if !contains(&entry.visible, x, y) {
            continue;
        }
        let destination = entry.destination;
        let (dx, dy) = (f64::from(destination.x), f64::from(destination.y));
        let (dw, dh) = (f64::from(destination.width), f64::from(destination.height));
        if !inside_rounded(cx, cy, dx, dy, dw, dh, f64::from(entry.corner_radius)) {
            continue;
        }
        let (source, alpha) = match entry.content {
            Content::Fill(fill) => (
                [
                    f64::from(fill.red),
                    f64::from(fill.green),
                    f64::from(fill.blue),
                ],
                f64::from(fill.alpha),
            ),
            Content::Buffer { source, .. } => {
                let content = contents
                    .get(&entry.node)
                    .expect("every drawn surface has a content");
                let (p, q) = ((cx - dx) / dw, (cy - dy) / dh);
                let (a, b) = turn(undo(entry.transform), p, q);
                let u = source.x + a * source.w;
                let v = source.y + b * source.h;
                let bx = (u.floor().max(0.0) as u32).min(content.width - 1);
                let by = (v.floor().max(0.0) as u32).min(content.height - 1);
                (content.colour_at(bx, by), 1.0)
            }
        };
        let weight = f64::from(entry.opacity) * alpha;
        let tint = tint(list, entry);
        for channel in 0..3 {
            colour[channel] = source[channel] * tint * weight + colour[channel] * (1.0 - weight);
        }
    }
    colour
}

/// Whether the point lies inside the rectangle with corners rounded by `radius`.
fn inside_rounded(x: f64, y: f64, rx: f64, ry: f64, width: f64, height: f64, radius: f64) -> bool {
    if radius <= 0.0 {
        return true;
    }
    let corner_x = if x < rx + radius {
        rx + radius
    } else if x > rx + width - radius {
        rx + width - radius
    } else {
        return true;
    };
    let corner_y = if y < ry + radius {
        ry + radius
    } else if y > ry + height - radius {
        ry + height - radius
    } else {
        return true;
    };
    (x - corner_x).powi(2) + (y - corner_y).powi(2) <= radius * radius
}

/// `list` drawn whole.
pub fn draw_whole(list: &RenderList, contents: &HashMap<NodeId, Content2d>) -> Image {
    let (width, height) = list.size();
    let mut image = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        for x in 0..width {
            image.push(pixel(list, contents, x, y));
        }
    }
    image
}

/// The first pixel, as (`x`, `y`), where `list` drawn over `previous` only inside `rects` differs
/// from `whole`, `list` drawn whole; `None` if it equals it.
///
/// Inside `rects`, the redraw gives each pixel the colour `whole` holds, since both come from
/// [`pixel`]; outside, it keeps `previous`'s. So the two images differ exactly where `previous`
/// and `whole` differ outside `rects`: this finds it without redrawing.
pub fn redrawn_differs(
    whole: &Image,
    previous: &Image,
    rects: &[PixelRect],
    width: u32,
) -> Option<(u32, u32)> {
    (0..whole.len()).find_map(|at| {
        let (x, y) = (at as u32 % width, at as u32 / width);
        (whole[at] != previous[at] && !in_rects(rects, x, y)).then_some((x, y))
    })
}
