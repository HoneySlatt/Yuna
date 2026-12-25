//! What the scene's tests share: a view's configuration, latching a list, a plain reference
//! rasteriser of lists, and the property tests' count of cases.

use std::collections::HashMap;
use std::ops::Range;

use yuna_colour::description::{Description, sdr_description};
use yuna_colour::steps::{BlendFormat, BlendTarget, FinalSteps};
use yuna_scene::{
    Axis, Batch, BufferSize, Colour, Content, Damage, DescriptionIndex, Effects, Entry, Filter,
    JoinedGroup, Latch, NewBuffer, NodeId, Owner, Placement, Refusal, RenderList, Scene, SceneId,
    Through, ViewConfig, ViewId, ZOrder,
};
use yuna_types::{
    BufferId, ClientId, DeviceRect, FrameId, PixelRect, Point, Rect, Scale, Size, Transform,
};

/// A window that meets what a scale rounds: a group that snaps its corner, at a fraction, holding,
/// back to front, a border with round corners, its surface, whose margins pass the group's box, a
/// subsurface, and one more fill in an ordered group.
pub struct Window {
    pub group: NodeId,
    /// The group's place under the stage's root.
    pub place: Rect,
    pub fill: NodeId,
    pub surface: NodeId,
    pub subsurface: NodeId,
}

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
                bytes: 4 * u64::from(width) * u64::from(height),
            }),
            1,
            &[],
        );
        node
    }

    /// Writes a [`Window`] under the root, its surface placed as an X11 window's if `x11`, or as a
    /// Wayland window's root surface. Its buffers are 1 and 2.
    pub fn window(&mut self, x11: bool) -> Window {
        let place = Rect::new(37.3, 21.7, 90.5, 61.3);
        let group = self.group(self.root, place);
        self.batch.set_snaps_corner(group, true);
        let inside = Rect::new(0.0, 0.0, place.w, place.h);
        self.batch.set_clip(group, Some(inside));
        let fill = self.fill(group, inside);
        self.batch.set_corner_radius(fill, 3.5);
        self.batch.set_description(fill, Some(&description(3)));
        let surface = self.surface(group, Rect::new(-10.4, -8.2, 110.0, 80.0), 1, (110, 80));
        let placement = if x11 { Placement::X11 } else { Placement::Root };
        self.batch.set_placement(surface, placement);
        self.batch
            .set_opaque_region(surface, &[Rect::new(10.4, 8.2, 90.5, 61.3)]);
        let subsurface = self.surface(group, Rect::new(12.3, 7.7, 37.0, 20.5), 2, (41, 74));
        self.batch
            .set_buffer_transform(subsurface, Transform::Rotate90);
        let row = self.group(group, Rect::new(5.1, 40.3, 60.0, 15.0));
        self.batch.set_axis(row, Some(Axis::Horizontal));
        let last = self.fill(row, Rect::new(7.7, 0.9, 11.0, 8.0));
        self.batch.set_opacity(last, 0.75);
        Window {
            group,
            place,
            fill,
            surface,
            subsurface,
        }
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

/// What a capture draws in place of a node never captured.
pub const BLACK: Colour = Colour {
    red: 0.0,
    green: 0.0,
    blue: 0.0,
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
    BlendTarget::sdr(BlendFormat::Unorm8)
}

/// The scale of `count` 120ths.
pub fn scale(count: u16) -> Scale {
    Scale::from_120ths(count).expect("a scale within bounds")
}

/// A capture's filter: windows never captured blanked, cursors as given.
pub fn capture_filter(cursors: bool) -> Filter {
    Filter {
        blank_never_captured: true,
        cursors,
    }
}

/// A view of the stage's root, 1,000 by 1,000 pixels at scale 1, with `filter`, copying `copies`.
pub fn view_with(stage: &mut Stage, filter: Filter, copies: Option<ViewId>) -> ViewId {
    let mut config = config(stage.root, 1_000, 1_000, 120);
    config.filter = filter;
    config.copies = copies;
    stage.scene.add_view(config).expect("a view")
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
pub fn entry_of(list: &RenderList, node: NodeId) -> Option<&Entry> {
    list.entries().iter().find(|entry| entry.node == node)
}

/// The entries of `list` drawn through `node`, a snapshot or a preview.
pub fn entries_through(list: &RenderList, node: NodeId) -> &[Entry] {
    list.throughs()
        .iter()
        .find(|run| run.through.node() == node)
        .map_or(&[], |run| &list.entries()[run.entries.clone()])
}

/// The entries of `list` drawn from where their own nodes lie, through no snapshot nor preview.
pub fn entries_direct(list: &RenderList) -> Vec<&Entry> {
    let through = |index: usize| {
        let mut runs = list.throughs().iter();
        runs.any(|run| run.entries.contains(&index))
    };
    (list.entries().iter().enumerate())
        .filter(|(index, _)| !through(*index))
        .map(|(_, entry)| entry)
        .collect()
}

/// How an entry looks, whatever changed of it since its view's last list.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    node: NodeId,
    content: Content,
    destination: DeviceRect,
    transform: Transform,
    opacity: f32,
    corner_radius: f32,
    description: Option<DescriptionIndex>,
    opaque: bool,
    visible: PixelRect,
}

/// How `entry` looks.
pub fn look(entry: &Entry) -> Look {
    Look {
        node: entry.node,
        content: entry.content,
        destination: entry.destination,
        transform: entry.transform,
        opacity: entry.opacity,
        corner_radius: entry.corner_radius,
        description: entry.description,
        opaque: entry.opaque,
        visible: entry.visible,
    }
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

/// What the surfaces hold: the live ones, and each as a snapshot froze it, by the snapshot and the
/// surface.
#[derive(Debug, Clone, Default)]
pub struct Contents {
    pub live: HashMap<NodeId, Content2d>,
    pub frozen: HashMap<(NodeId, NodeId), Content2d>,
}

impl Contents {
    /// What the entry at `index` of `list` shows.
    fn of(&self, list: &RenderList, index: usize) -> &Content2d {
        let node = list.entries()[index].node;
        let run = list
            .throughs()
            .iter()
            .find(|run| run.entries.contains(&index));
        let content = match run.map(|run| run.through) {
            Some(Through::Snapshot(snapshot)) => self.frozen.get(&(snapshot, node)),
            Some(Through::Preview(_)) | None => self.live.get(&node),
        };
        content.expect("every drawn surface has a content")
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
fn tint(list: &RenderList, entry: &Entry) -> f64 {
    entry.description.map_or(1.0, |index| {
        let description = list
            .description(index)
            .expect("an entry's description is in its list's table");
        f64::from(description.luminances.max) / 1_000.0
    })
}

/// The picture the entries `range` make in `area`, premultiplied: `groups`, those that hold some of
/// them, front to back, each before those it holds, as a list names them. Front to back too, each
/// pixel up to the first entry that hides the rest; and entry by entry, each over its own pixels
/// alone, since a list may hold hundreds.
fn layers(
    list: &RenderList,
    contents: &Contents,
    range: Range<usize>,
    groups: &[JoinedGroup],
    area: PixelRect,
) -> Vec<[f64; 4]> {
    let mut held = vec![[0.0; 4]; (area.width * area.height) as usize];
    let place = |x: u32, y: u32| ((y - area.y) * area.width + (x - area.x)) as usize;
    let mut end = range.end;
    let mut next = JoinedGroup::split_first(groups);
    while end > range.start {
        let here = next.filter(|(group, _, _)| group.entries.end == end);
        if let Some((group, below, rest)) = here {
            end = group.entries.start;
            next = JoinedGroup::split_first(rest);
            let shown = common_part(group.visible, area);
            let picture = layers(list, contents, group.entries.clone(), below, shown);
            let opacity = f64::from(group.opacity);
            let mut laid = picture.into_iter();
            for y in shown.y..shown.y + shown.height {
                for x in shown.x..shown.x + shown.width {
                    let [red, green, blue, alpha] = laid.next().expect("a pixel of the picture");
                    if shows_within(group.destination, group.rounding(), x, y) {
                        let faded = [
                            red * opacity,
                            green * opacity,
                            blue * opacity,
                            alpha * opacity,
                        ];
                        lay(&mut held[place(x, y)], faded);
                    }
                }
            }
        } else {
            end -= 1;
            let shown = common_part(list.entries()[end].visible, area);
            for y in shown.y..shown.y + shown.height {
                for x in shown.x..shown.x + shown.width {
                    let held = &mut held[place(x, y)];
                    if held[3] < 1.0 {
                        lay(held, entry_at(list, contents, end, x, y));
                    }
                }
            }
        }
    }
    held
}

/// Lays `laid` behind what a pixel holds.
fn lay(held: &mut [f64; 4], laid: [f64; 4]) {
    let left = 1.0 - held[3];
    if left <= 0.0 {
        return;
    }
    held[0] += laid[0] * left;
    held[1] += laid[1] * left;
    held[2] += laid[2] * left;
    // Exactly 1 behind what hides the rest, whatever the sum rounds to.
    held[3] = if laid[3] >= 1.0 {
        1.0
    } else {
        held[3] + laid[3] * left
    };
}

/// What `a` and `b` share, which may be empty.
fn common_part(a: PixelRect, b: PixelRect) -> PixelRect {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let end = |at: u32, side: u32| u64::from(at) + u64::from(side);
    let right = end(a.x, a.width).min(end(b.x, b.width));
    let bottom = end(a.y, a.height).min(end(b.y, b.height));
    let side = |from: u32, to: u64| to.saturating_sub(u64::from(from)) as u32;
    let (width, height) = (side(x, right), side(y, bottom));
    pixels(x, y, width, height)
}

fn shows_within(place: DeviceRect, radius: f32, x: u32, y: u32) -> bool {
    let (px, py) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
    let (left, top) = (f64::from(place.x), f64::from(place.y));
    let (width, height) = (f64::from(place.width), f64::from(place.height));
    inside_rounded(px, py, left, top, width, height, f64::from(radius))
}

/// What the entry at `index` lays at a pixel of its visible region, premultiplied.
fn entry_at(list: &RenderList, contents: &Contents, index: usize, x: u32, y: u32) -> [f64; 4] {
    let entry = &list.entries()[index];
    let place = entry.destination;
    if !shows_within(place, entry.corner_radius, x, y) {
        return [0.0; 4];
    }
    let (source, alpha) = match entry.content {
        Content::Fill(fill) => (
            [fill.red, fill.green, fill.blue].map(f64::from),
            f64::from(fill.alpha),
        ),
        Content::Buffer { source, .. } => {
            let content = contents.of(list, index);
            let p = (f64::from(x) + 0.5 - f64::from(place.x)) / f64::from(place.width);
            let q = (f64::from(y) + 0.5 - f64::from(place.y)) / f64::from(place.height);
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
    let [red, green, blue] = source;
    [
        red * tint * weight,
        green * tint * weight,
        blue * tint * weight,
        weight,
    ]
}

/// The first pixel where a group said not to be drawn apart shows two of its entries though it
/// weighs there: drawn one by one, the one behind would show.
pub fn layered_though_flat(list: &RenderList) -> Option<(NodeId, u32, u32)> {
    let split =
        (0..list.groups().len()).filter_map(|at| JoinedGroup::split_first(&list.groups()[at..]));
    for (group, below, _) in split.filter(|(group, _, _)| !group.apart && group.entries.len() > 1) {
        // Front to back, where each shows, where it hides, and where a group below weighs on it.
        let entries: Vec<_> = (group.entries.clone().rev())
            .map(|entry| {
                let weighed = below.iter().filter(|group| group.entries.contains(&entry));
                (
                    list.entries()[entry].visible,
                    list.opaque_pieces(entry).collect::<Vec<_>>(),
                    weighed.flat_map(JoinedGroup::weighs).collect::<Vec<_>>(),
                )
            })
            .collect();
        for zone in group.weighs() {
            for y in zone.y..zone.y + zone.height {
                for x in zone.x..zone.x + zone.width {
                    let mut shown = 0;
                    for (visible, pieces, weighed) in &entries {
                        if !contains(visible, x, y) {
                            continue;
                        }
                        shown += 1;
                        if in_rects(pieces, x, y) && !in_rects(weighed, x, y) {
                            break;
                        }
                    }
                    if shown > 1 {
                        return Some((group.node, x, y));
                    }
                }
            }
        }
    }
    None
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

/// `list` drawn whole, a row of pixels after the other: the background, black, with every entry laid
/// over it, each inside its visible region and its rounded corners, blended by its opacity, its
/// colours scaled by its description ([`tint`]). A buffer is sampled at the pixel's centre, nearest
/// pixel, through the entry's destination, transform and source. The entries of a group the list
/// names are laid over one another alone, then their picture over the rest, inside the group's
/// rounded corners, blended by its opacity.
pub fn draw_whole(list: &RenderList, contents: &Contents) -> Image {
    let (width, height) = list.size();
    let all = 0..list.entries().len();
    let whole = pixels(0, 0, width, height);
    layers(list, contents, all, list.groups(), whole)
        .into_iter()
        .map(|[red, green, blue, _]| [red, green, blue])
        .collect()
}

/// The first pixel, as (`x`, `y`), where `list` drawn over `previous` only inside `rects` differs
/// from `whole`, `list` drawn whole; `None` if it equals it.
///
/// Inside `rects`, the redraw gives each pixel the colour `whole` holds, since both come from
/// the same list; outside, it keeps `previous`'s. So the two images differ exactly where `previous`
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
