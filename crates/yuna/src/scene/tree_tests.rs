//! The tree's tests: pictures fed one after another, and what the scene then draws.

use proptest::prelude::*;
use yuna_colour::description::NamedPrimaries;
use yuna_colour::steps::BlendFormat;
use yuna_scene::{BufferSize, Content, Damage, Latch, NewBuffer, Placement, RenderList, SceneId};
use yuna_types::{
    BufferId, BufferRect, BufferSourceRect, ClientId, DeviceRect, FrameId, PixelRect, WindowId,
};

use super::*;
use crate::scene::picture::ShownGroup;

const SHAPE: Shape = Shape {
    width: 300,
    height: 200,
    scale: Scale::ONE,
};
const CLIENT: Owner = Owner::Client(ClientId(1));

/// A scene, one output's tree in it, and what the feed reuses.
struct Fixture {
    scene: Scene,
    batch: Batch,
    effects: Effects,
    tree: OutputTree,
    frame: u64,
}

/// A window of a picture: its number, its corner and its surfaces, each of 10 × 10 pixels.
#[derive(Debug, Clone, PartialEq)]
struct Window {
    number: u64,
    at: (u32, u32),
    opacity: f32,
    surfaces: Vec<Surface>,
}

/// A surface: its number, its offset in its window and the generation of its content.
#[derive(Debug, Clone, PartialEq)]
struct Surface {
    number: u64,
    at: (u32, u32),
    generation: u64,
    /// Which of [`LOOKS`] it has.
    look: usize,
}

/// How a surface is shown: its buffer's turn, the side of the square of it shown, and whether it is
/// opaque.
const LOOKS: [(Transform, Option<f64>, bool); 4] = [
    (Transform::Normal, None, false),
    (Transform::Normal, Some(5.0), true),
    (Transform::Flipped90, None, true),
    (Transform::Rotate90, Some(5.0), false),
];

fn window(number: u64, at: (u32, u32)) -> Window {
    let surface = Surface {
        number: number * 10,
        at: (0, 0),
        generation: 1,
        look: 0,
    };
    Window {
        number,
        at,
        opacity: 1.0,
        surfaces: vec![surface],
    }
}

fn place(at: (u32, u32), side: f64) -> Place {
    Place {
        corner: Point {
            x: f64::from(at.0),
            y: f64::from(at.1),
        },
        size: Size { w: side, h: side },
    }
}

fn write(picture: &mut Picture, windows: &[Window]) {
    for window in windows {
        let start = picture.surfaces.len();
        for surface in &window.surfaces {
            let damage = picture.damage.len();
            let opaque = picture.opaque.len();
            let (transform, part, is_opaque) = LOOKS[surface.look];
            if is_opaque {
                picture.opaque.push(Rect::new(0.0, 0.0, 10.0, 10.0));
            }
            // The pixel changed says which generation changed it.
            picture.damage.push(BufferRect {
                x: u32::try_from(surface.generation % 10).expect("a digit"),
                y: 0,
                width: 1,
                height: 1,
            });
            picture.surfaces.push(ShownSurface {
                id: SurfaceId(surface.number),
                place: place(surface.at, 10.0),
                placement: Placement::Edges,
                source: part.map(|side| BufferSourceRect {
                    x: 0.0,
                    y: 0.0,
                    w: side,
                    h: side,
                }),
                transform,
                opaque: opaque..picture.opaque.len(),
                buffer: NewBuffer {
                    // Two contents in a row lie in the same buffer, then in another.
                    id: BufferId(surface.number * 1000 + surface.generation / 2),
                    size: BufferSize {
                        width: 10,
                        height: 10,
                    },
                    bytes: 400,
                },
                generation: surface.generation,
                damaged_since: surface.generation - 1,
                damage: damage..damage + 1,
            });
        }
        picture.groups.push(ShownGroup {
            key: GroupKey::Window(WindowId(window.number)),
            owner: CLIENT,
            place: place(window.at, 40.0),
            opacity: window.opacity,
            surfaces: start..picture.surfaces.len(),
        });
    }
}

impl Fixture {
    fn new() -> Fixture {
        let srgb = NamedPrimaries::Srgb.chromaticities();
        let target = BlendTarget::new(srgb, BlendFormat::Unorm8, 8).expect("a target");
        Fixture {
            scene: Scene::new(SceneId(1)),
            batch: Batch::new(),
            effects: Effects::new(),
            tree: OutputTree::new(SHAPE, Colour::default(), target),
            frame: 0,
        }
    }

    fn feed(&mut self, windows: &[Window]) -> Fed {
        write(self.tree.next_picture(), windows);
        self.tree
            .feed(SHAPE, &mut self.scene, &mut self.batch, &mut self.effects)
            .expect("the view is taken")
    }

    fn latch(&mut self) -> Option<RenderList> {
        self.frame += 1;
        let view = self.tree.view().expect("a view");
        match self
            .scene
            .latch(view, FrameId(self.frame), &mut self.effects)
            .expect("the view is there")
        {
            Latch::List(list) => Some(list),
            Latch::Unchanged => None,
            Latch::Busy => panic!("each list was returned"),
        }
    }

    /// Feeds `windows` and returns the damage of the list that shows them, none if it is
    /// unchanged.
    fn show(&mut self, windows: &[Window]) -> Option<Option<Vec<PixelRect>>> {
        assert_eq!(self.feed(windows), Fed::Applied);
        let list = self.latch()?;
        let damage = match list.damage(1) {
            Damage::Whole => None,
            Damage::Rects(rects) => Some(rects.to_vec()),
        };
        self.scene.return_list(list, &mut self.effects);
        Some(damage)
    }

    /// What a list shows of `windows` once fed: each entry's place, content, turn, opacity and
    /// whether it is opaque, back to front.
    /// The view is moved and back, so that it gives a list even where nothing changed.
    fn drawn(&mut self) -> Vec<(DeviceRect, Content, Transform, f32, bool)> {
        let view = self.tree.view().expect("a view");
        let config = *self.scene.view_config(view).expect("its configuration");
        for width in [SHAPE.width + 1, SHAPE.width] {
            self.scene
                .configure_view(view, ViewConfig { width, ..config })
                .expect("a view of another width");
        }
        let list = self.latch().expect("a list drawn whole");
        let drawn = list
            .entries()
            .iter()
            .map(|entry| {
                (
                    entry.destination,
                    entry.content,
                    entry.transform,
                    entry.opacity,
                    entry.opaque,
                )
            })
            .collect();
        self.scene.return_list(list, &mut self.effects);
        drawn
    }
}

fn pixels(x: u32, y: u32, width: u32, height: u32) -> PixelRect {
    PixelRect {
        x,
        y,
        width,
        height,
    }
}

#[test]
fn the_same_picture_again_writes_nothing_and_draws_nothing() {
    let mut fixture = Fixture::new();
    let windows = [window(1, (0, 0)), window(2, (50, 0))];
    assert_eq!(fixture.show(&windows), Some(None));
    assert_eq!(fixture.show(&windows), None);
    assert_eq!(fixture.batch.len(), 0);
}

/// Raising the window at the back among many moves its node alone, and damages its place alone.
#[test]
fn raising_one_window_moves_one_node() {
    let mut fixture = Fixture::new();
    let mut windows: Vec<Window> = (1..=7)
        .map(|n| window(n, (40 * (n as u32 - 1), 0)))
        .collect();
    fixture.show(&windows);
    let raised = windows.remove(0);
    windows.push(raised);
    let damage = fixture.show(&windows).expect("a list");
    assert_eq!(fixture.batch.len(), 1);
    assert_eq!(damage, Some(vec![pixels(0, 0, 10, 10)]));
    // And back under all the others.
    let lowered = windows.pop().expect("seven windows");
    windows.insert(0, lowered);
    fixture.show(&windows);
    assert_eq!(fixture.batch.len(), 1);
}

#[test]
fn a_content_change_damages_what_it_says_unless_one_was_missed() {
    let mut fixture = Fixture::new();
    let mut windows = [window(1, (20, 30))];
    fixture.show(&windows);
    windows[0].surfaces[0].generation = 2;
    let damage = fixture.show(&windows).expect("a list");
    assert_eq!(damage, Some(vec![pixels(22, 30, 1, 1)]));
    // Its generation 3 was shown on another output, which read its damage.
    windows[0].surfaces[0].generation = 4;
    let damage = fixture.show(&windows).expect("a list");
    assert_eq!(damage, Some(vec![pixels(20, 30, 10, 10)]));
}

/// A surface that goes under another window, a subsurface given to another parent, gets a new
/// node there.
#[test]
fn a_surface_in_another_group_gets_a_new_node() {
    let mut fixture = Fixture::new();
    let mut windows = [window(1, (0, 0)), window(2, (50, 0))];
    let moved = Surface {
        number: 99,
        at: (20, 20),
        generation: 1,
        look: 0,
    };
    windows[0].surfaces.push(moved);
    fixture.show(&windows);
    let moved = windows[0].surfaces.pop().expect("two surfaces");
    windows[1].surfaces.push(moved);
    let damage = fixture.show(&windows).expect("a list");
    assert_eq!(
        damage,
        Some(vec![pixels(70, 20, 10, 10), pixels(20, 20, 10, 10)])
    );
}

/// A batch the scene refuses is a bug of Yuna's: the output's nodes are built again from the
/// picture, at once, and it is drawn whole (ADR-0188).
#[test]
fn a_refused_batch_rebuilds_the_output() {
    let mut fixture = Fixture::new();
    let mut windows = vec![window(1, (0, 0)), window(2, (50, 0)), window(3, (100, 0))];
    fixture.show(&windows);
    let nodes = fixture.scene.nodes_of(CLIENT);
    // The record names a node the scene does not know: the next change of it is refused.
    let stale = fixture.scene.new_node_id(CLIENT);
    fixture.batch.clear();
    fixture.batch.destroy(stale);
    fixture
        .scene
        .apply(&fixture.batch, &mut fixture.effects)
        .expect("an id is given back");
    let built = fixture.tree.built.as_mut().expect("built");
    built.surfaces[1] = stale;
    // With a window gone and another come, so that the refused batch holds ids of both.
    windows.remove(0);
    windows.push(window(4, (150, 0)));
    windows[0].surfaces[0].generation = 2;
    let fed = fixture.feed(&windows);
    assert!(
        matches!(fed, Fed::Rebuilt { again: None, .. }),
        "{fed:?}: a refused batch, then the picture whole"
    );
    // No node of the refused batch or of the output before is left.
    assert_eq!(fixture.scene.nodes_of(CLIENT), nodes);
    assert_eq!(fixture.scene.nodes_of(Owner::Yuna), 2);
    let list = fixture.latch().expect("a list");
    assert!(
        list.entries()
            .iter()
            .all(|entry| entry.damage == Some(entry.visible)),
        "{:?}",
        list.entries()
    );
    fixture.scene.return_list(list, &mut fixture.effects);
    let mut fresh = Fixture::new();
    fresh.feed(&windows);
    assert_eq!(fixture.drawn(), fresh.drawn());
    // The record is right again.
    assert_eq!(fixture.show(&windows), None);
}

/// A picture the scene refuses whole too costs its frame: the next one is built from nothing.
#[test]
fn a_rebuild_refused_too_leaves_the_next_frame_to_build() {
    let mut fixture = Fixture::new();
    let windows = [window(1, (0, 0)), window(2, (50, 0))];
    fixture.show(&windows);
    let mut broken = windows.clone();
    broken[0].surfaces[0].generation = 2;
    write(fixture.tree.next_picture(), &broken);
    fixture.tree.next.groups[0].opacity = f32::NAN;
    let fed = fixture
        .tree
        .feed(
            SHAPE,
            &mut fixture.scene,
            &mut fixture.batch,
            &mut fixture.effects,
        )
        .expect("no view is configured");
    assert!(
        matches!(fed, Fed::Rebuilt { again: Some(_), .. }),
        "{fed:?}"
    );
    assert_eq!(fixture.scene.nodes_of(CLIENT), 0);
    assert_eq!(fixture.scene.nodes_of(Owner::Yuna), 0);
    assert_eq!(fixture.feed(&windows), Fed::Applied);
    let mut fresh = Fixture::new();
    fresh.feed(&windows);
    assert_eq!(fixture.drawn(), fresh.drawn());
    assert_eq!(fixture.scene.nodes_of(CLIENT), 4);
    assert_eq!(fixture.scene.nodes_of(Owner::Yuna), 2);
}

#[test]
fn an_output_removed_leaves_nothing_in_the_scene() {
    let mut fixture = Fixture::new();
    fixture.show(&[window(1, (0, 0))]);
    let Fixture {
        mut scene,
        mut batch,
        mut effects,
        tree,
        ..
    } = fixture;
    tree.remove(&mut scene, &mut batch, &mut effects);
    assert_eq!(scene.nodes_of(CLIENT), 0);
    assert_eq!(scene.nodes_of(Owner::Yuna), 0);
    assert_eq!(scene.view_count(), 0);
}

/// Windows in any order, each at any opacity with any of its three surfaces in any order, each
/// with any look.
fn any_windows() -> impl Strategy<Value = Vec<Window>> {
    let surfaces = Just(vec![0_u64, 1, 2]).prop_shuffle();
    let window = (surfaces, 1..=3_usize, (0..200_u32, 0..100_u32), 0..20_u32);
    let looks = (proptest::array::uniform3(0..LOOKS.len()), 1..=2_u8);
    let window = (window, looks);
    let order = Just((1..=6_u64).collect::<Vec<_>>()).prop_shuffle();
    (order, proptest::collection::vec(window, 0..=6)).prop_map(|(order, windows)| {
        order
            .into_iter()
            .zip(windows)
            .map(
                |(number, ((surfaces, count, at, offset), (looks, opacity)))| Window {
                    number,
                    at,
                    opacity: f32::from(opacity) / 2.0,
                    surfaces: surfaces[..count]
                        .iter()
                        .map(|&surface| Surface {
                            number: number * 10 + surface,
                            at: (offset, 5 * u32::try_from(surface).expect("a digit")),
                            generation: 1,
                            look: looks[usize::try_from(surface).expect("a digit")],
                        })
                        .collect(),
                },
            )
            .collect()
    })
}

proptest! {
    /// Whatever pictures follow each other, the scene shows the last as a scene that never saw
    /// another does, and holds no node besides.
    #[test]
    fn a_picture_after_others_is_as_a_picture_alone(
        pictures in proptest::collection::vec(any_windows(), 1..6)
    ) {
        let mut fixture = Fixture::new();
        for (generation, mut windows) in (1..).zip(pictures) {
            for surface in windows.iter_mut().flat_map(|window| &mut window.surfaces) {
                surface.generation = generation;
            }
            prop_assert_eq!(fixture.feed(&windows), Fed::Applied);
            let mut fresh = Fixture::new();
            fresh.feed(&windows);
            prop_assert_eq!(fixture.drawn(), fresh.drawn());
            let nodes = fresh.scene.nodes_of(CLIENT);
            prop_assert_eq!(fixture.scene.nodes_of(CLIENT), nodes);
        }
    }
}
