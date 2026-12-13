//! Costs of the commit and arrangement paths that must follow the work asked, never grow faster
//! (Stage 1's audit, m1.13): one commit of a window applying its whole tree of subsurfaces, an
//! arrangement beside thousands of windows refused by the cap, new windows' first commits on a seat
//! full of windows, the build of events among a client's 1,000 windows (ADR-0153) and among 200
//! workspaces (ADR-0182), pages of windows among them, and a round of MCP's `windows` calls that
//! wait beside an agent's windows (ADR-0183). Each story checks what it can count, never a time: a
//! time depends on the machine. The stories of the commit and arrangement paths also print their
//! times, and run at the size `YUNA_COST_SIZE` gives, for the measurements made in release
//! (`docs/measurements.md`).
//!
//! A test [`Client`] makes one subsurface at a time; [`Trees`] makes thousands, on an event
//! queue of its own on the client's connection.

use std::collections::HashSet;
use std::os::fd::AsFd;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_registry, wl_shm, wl_shm_pool, wl_subcompositor,
    wl_subsurface, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, delegate_noop};
use yuna::{
    ClockMode, Compositor, Counters, HIDDEN_FRAME_INTERVAL, MAX_WINDOWS_PER_CLIENT, OWNER_SEAT,
    OutputMode,
};
use yuna_ipc::{Command, Event};
use yuna_types::{Direction, SeatId, Size, WindowId};

use crate::client::{Client, memory_file};
use crate::mcp::{Mcp, modern};
use crate::{OUTPUT, manual_compositor, owner};

const GREY: u32 = 0xFF_80_80_80;

/// The size a story runs at: `default`, or `YUNA_COST_SIZE` when it is set, for a measurement.
fn size(default: usize) -> usize {
    std::env::var("YUNA_COST_SIZE")
        .ok()
        .and_then(|size| size.parse().ok())
        .unwrap_or(default)
}

/// The globals [`Trees`] binds on its own queue, and the frame callbacks its surfaces got.
#[derive(Default)]
struct Globals {
    compositor: Option<wl_compositor::WlCompositor>,
    subcompositor: Option<wl_subcompositor::WlSubcompositor>,
    shm: Option<wl_shm::WlShm>,
    frames_done: usize,
}

impl Dispatch<wl_registry::WlRegistry, ()> for Globals {
    fn event(
        globals: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        else {
            return;
        };
        match interface.as_str() {
            "wl_compositor" => {
                globals.compositor = Some(registry.bind(name, version.min(6), qh, ()))
            }
            "wl_subcompositor" => globals.subcompositor = Some(registry.bind(name, 1, qh, ())),
            "wl_shm" => globals.shm = Some(registry.bind(name, 1, qh, ())),
            _ => {}
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for Globals {
    fn event(
        globals: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            globals.frames_done += 1;
        }
    }
}

delegate_noop!(Globals: wl_compositor::WlCompositor);
delegate_noop!(Globals: wl_subcompositor::WlSubcompositor);
delegate_noop!(Globals: wl_subsurface::WlSubsurface);
delegate_noop!(Globals: wl_shm_pool::WlShmPool);
delegate_noop!(Globals: ignore wl_surface::WlSurface);
delegate_noop!(Globals: ignore wl_shm::WlShm);
delegate_noop!(Globals: ignore wl_buffer::WlBuffer);

/// One surface of a tree and its subsurface object.
struct Hung {
    surface: wl_surface::WlSurface,
    subsurface: wl_subsurface::WlSubsurface,
}

/// Trees of subsurfaces under a test client's windows, made on an event queue of its own on the
/// client's connection: the client's round trips send its requests and read its events.
struct Trees {
    queue: EventQueue<Globals>,
    globals: Globals,
}

impl Trees {
    fn bind(client: &mut Client, compositor: &mut Compositor) -> Trees {
        let queue = client.connection().new_event_queue();
        client
            .connection()
            .display()
            .get_registry(&queue.handle(), ());
        let mut trees = Trees {
            queue,
            globals: Globals::default(),
        };
        client.roundtrip(compositor);
        trees.dispatch();
        client.roundtrip(compositor);
        assert!(
            trees.globals.compositor.is_some()
                && trees.globals.subcompositor.is_some()
                && trees.globals.shm.is_some(),
            "a global is missing"
        );
        trees
    }

    /// Handles the events the client's last round trip read for this queue.
    fn dispatch(&mut self) {
        self.queue
            .dispatch_pending(&mut self.globals)
            .expect("the trees' events are handled");
    }

    fn surface(&self) -> wl_surface::WlSurface {
        let compositor = self.globals.compositor.as_ref().expect("wl_compositor");
        compositor.create_surface(&self.queue.handle(), ())
    }

    fn hang(&self, surface: &wl_surface::WlSurface, parent: &wl_surface::WlSurface) -> Hung {
        let subcompositor = self
            .globals
            .subcompositor
            .as_ref()
            .expect("wl_subcompositor");
        Hung {
            surface: surface.clone(),
            subsurface: subcompositor.get_subsurface(surface, parent, &self.queue.handle(), ()),
        }
    }

    /// A chain of `depth` synchronised subsurfaces under `parent`, each the parent of the next,
    /// top first, none committed. Made from the bottom up, so that hanging each costs the
    /// compositor one step rather than a walk of the chain above it; sent in batches, a round
    /// trip after each.
    fn chain(
        &mut self,
        client: &mut Client,
        compositor: &mut Compositor,
        parent: &wl_surface::WlSurface,
        depth: usize,
    ) -> Vec<Hung> {
        let surfaces: Vec<wl_surface::WlSurface> = (0..depth).map(|_| self.surface()).collect();
        let mut hung = Vec::with_capacity(depth);
        for (made, pair) in surfaces.windows(2).rev().enumerate() {
            hung.push(self.hang(&pair[1], &pair[0]));
            if made % 512 == 511 {
                client.roundtrip(compositor);
            }
        }
        if let Some(top) = surfaces.first() {
            hung.push(self.hang(top, parent));
        }
        client.roundtrip(compositor);
        self.dispatch();
        hung.reverse();
        hung
    }

    /// `count` synchronised subsurfaces directly under `parent`, none committed; sent in
    /// batches, a round trip after each.
    fn fan(
        &mut self,
        client: &mut Client,
        compositor: &mut Compositor,
        parent: &wl_surface::WlSurface,
        count: usize,
    ) -> Vec<Hung> {
        let mut hung = Vec::with_capacity(count);
        for made in 0..count {
            hung.push(self.hang(&self.surface(), parent));
            if made % 512 == 511 {
                client.roundtrip(compositor);
            }
        }
        client.roundtrip(compositor);
        self.dispatch();
        hung
    }

    /// A buffer of `side` × `side` grey pixels, for a surface to attach.
    fn buffer(&self, side: i32) -> wl_buffer::WlBuffer {
        let qh = self.queue.handle();
        let stride = side * 4;
        let bytes = u64::try_from(stride * side).expect("a small buffer");
        let file = memory_file(bytes);
        let shm = self.globals.shm.as_ref().expect("wl_shm");
        let pool = shm.create_pool(file.as_fd(), stride * side, &qh, ());
        let buffer = pool.create_buffer(0, side, side, stride, wl_shm::Format::Argb8888, &qh, ());
        pool.destroy();
        buffer
    }

    /// Asks a frame callback with `surface`'s next commit.
    fn frame(&self, surface: &wl_surface::WlSurface) {
        surface.frame(&self.queue.handle(), ());
    }

    /// Attaches a new buffer of `side` × `side` pixels to `surface` and commits it.
    fn show(&self, surface: &wl_surface::WlSurface, side: i32) {
        surface.attach(Some(&self.buffer(side)), 0, 0);
        surface.damage_buffer(0, 0, side, side);
        surface.commit();
    }
}

/// A client with one window of 100 × 100 pixels, mapped and drawn.
fn a_mapped_window() -> (Compositor, Client, usize) {
    let mut compositor = manual_compositor();
    let mut client = Client::connect(&mut compositor);
    let window = client.open_window(&mut compositor);
    client.ack(window);
    client.attach(window, 100, 100, GREY);
    client.commit(window);
    client.roundtrip(&mut compositor);
    settle(&mut compositor, &mut client);
    (compositor, client, window)
}

/// Lets the clock run long enough for every refresh and motion armed to end.
fn settle(compositor: &mut Compositor, client: &mut Client) {
    compositor
        .advance(Duration::from_millis(500))
        .expect("the manual clock moves");
    client.roundtrip(compositor);
}

/// The size of the only window on the output, as the layout draws it: the size its client's
/// window geometry gave.
fn drawn_size(compositor: &Compositor) -> (f64, f64) {
    let placed = compositor.layout().arrange(OUTPUT).expect("the output");
    assert_eq!(placed.len(), 1, "{placed:?}");
    (placed[0].rect.w, placed[0].rect.h)
}

/// The window commits once, applying the `added` synchronised subsurfaces hung under it: how
/// many times Yuna's commit handler ran for it, once for each surface the commit applied, and
/// the time of the commit and of the refresh after it, printed.
fn commit_the_tree(
    compositor: &mut Compositor,
    client: &mut Client,
    window: usize,
    added: usize,
    shape: &str,
) {
    let commits_before = compositor.counters().commits;
    let started = Instant::now();
    client.commit(window);
    client.roundtrip(compositor);
    let commit = started.elapsed();
    let started = Instant::now();
    compositor
        .advance(Duration::from_millis(10))
        .expect("the manual clock moves");
    let refresh = started.elapsed();
    eprintln!("{shape} of {added}: the window's commit took {commit:?}, the refresh {refresh:?}");
    assert_eq!(
        compositor.counters().commits - commits_before,
        added as u64 + 1
    );
    assert_eq!(compositor.windows().len(), 1);
}

/// One commit of a window applies the whole chain of synchronised subsurfaces hung under it:
/// Smithay calls the commit handler once for each of its surfaces, and Yuna reads the window's
/// tree once, not once a call (m1.13-audit-core-1).
#[test]
fn one_commit_of_a_window_applies_its_whole_chain() {
    let depth = size(256);
    let (mut compositor, mut client, window) = a_mapped_window();
    let mut trees = Trees::bind(&mut client, &mut compositor);
    let parent = client.window(window).surface.clone();
    let _chain = trees.chain(&mut client, &mut compositor, &parent, depth);
    commit_the_tree(&mut compositor, &mut client, window, depth, "a chain");
}

/// As [`one_commit_of_a_window_applies_its_whole_chain`], for subsurfaces hung side by side
/// under the window.
#[test]
fn one_commit_of_a_window_applies_its_whole_fan() {
    let count = size(512);
    let (mut compositor, mut client, window) = a_mapped_window();
    let mut trees = Trees::bind(&mut client, &mut compositor);
    let parent = client.window(window).surface.clone();
    let _fan = trees.fan(&mut client, &mut compositor, &parent, count);
    commit_the_tree(&mut compositor, &mut client, window, count, "a fan");
}

/// A window of 100 × 100 pixels hangs a chain of 190 synchronised subsurfaces, each 10 × 10, one
/// unit right of and below its parent: once the window commits, its geometry is the bounding box
/// of its tree, 200 × 200, though the handler ran for the deepest surface first. With a geometry
/// set from (4, 4), the window is that box from there. The deepest surface growing to 30 × 30
/// shows at the window's next commit alone.
#[test]
fn a_deep_chain_gives_its_window_the_bounding_box_of_its_tree() {
    let (mut compositor, mut client, window) = a_mapped_window();
    let mut trees = Trees::bind(&mut client, &mut compositor);
    let parent = client.window(window).surface.clone();
    let chain = trees.chain(&mut client, &mut compositor, &parent, 190);
    for hung in &chain {
        hung.subsurface.set_position(1, 1);
        trees.show(&hung.surface, 10);
    }
    client.roundtrip(&mut compositor);
    // Synchronised: nothing shows before the window commits.
    settle(&mut compositor, &mut client);
    assert_eq!(drawn_size(&compositor), (100.0, 100.0));

    client.commit(window);
    client.roundtrip(&mut compositor);
    settle(&mut compositor, &mut client);
    assert_eq!(drawn_size(&compositor), (200.0, 200.0));

    client.set_window_geometry(window, (4, 4), (300, 300));
    client.commit(window);
    client.roundtrip(&mut compositor);
    settle(&mut compositor, &mut client);
    assert_eq!(drawn_size(&compositor), (196.0, 196.0));

    let deepest = &chain.last().expect("a chain").surface;
    trees.show(deepest, 30);
    client.roundtrip(&mut compositor);
    settle(&mut compositor, &mut client);
    assert_eq!(drawn_size(&compositor), (196.0, 196.0));
    client.commit(window);
    client.roundtrip(&mut compositor);
    settle(&mut compositor, &mut client);
    assert_eq!(drawn_size(&compositor), (216.0, 216.0));
}

/// A desynchronised subsurface's own commit applies the synchronised chain under it, without
/// the window's: the window's geometry follows its tree all the same. The subsurface is 10 × 10
/// at the window's corner, and its chain of 140 goes one unit further at each step.
#[test]
fn a_desynchronised_subsurface_commits_the_chain_under_it_into_the_geometry() {
    let (mut compositor, mut client, window) = a_mapped_window();
    let mut trees = Trees::bind(&mut client, &mut compositor);
    let parent = client.window(window).surface.clone();
    let top = trees.hang(&trees.surface(), &parent);
    top.subsurface.set_desync();
    let chain = trees.chain(&mut client, &mut compositor, &top.surface, 140);
    for hung in &chain {
        hung.subsurface.set_position(1, 1);
        trees.show(&hung.surface, 10);
    }
    client.roundtrip(&mut compositor);
    settle(&mut compositor, &mut client);
    assert_eq!(drawn_size(&compositor), (100.0, 100.0));

    trees.show(&top.surface, 10);
    client.roundtrip(&mut compositor);
    settle(&mut compositor, &mut client);
    assert_eq!(drawn_size(&compositor), (150.0, 150.0));
}

/// A desynchronised subsurface that committed while its parent was still synchronised keeps its
/// place first in Smithay's next transaction of it: once the parent is desynchronised, its next
/// commit runs the commit handler for it before the synchronised child that commit applies. The
/// child asks a frame callback in that commit, on a window no output shows: it gets it at the
/// hidden windows' rate all the same, as the handler's call for the child, the commit's last,
/// arms it.
#[test]
fn a_child_applied_after_the_surface_committed_still_gets_its_frame_callback() {
    let mut compositor = manual_compositor();
    // Its id taken, the layout refuses the window: no output shows it.
    compositor
        .hold_window_id_in_layout(OWNER_SEAT, WindowId(1))
        .expect("the id is taken");
    let mut client = Client::connect(&mut compositor);
    let window = client.open_window(&mut compositor);
    client.ack(window);
    client.attach(window, 100, 100, GREY);
    client.commit(window);
    client.roundtrip(&mut compositor);
    let mut trees = Trees::bind(&mut client, &mut compositor);
    let root = client.window(window).surface.clone();
    let parent = trees.hang(&trees.surface(), &root);
    let middle = trees.hang(&trees.surface(), &parent.surface);
    middle.subsurface.set_desync();
    let child = trees.hang(&trees.surface(), &middle.surface);
    trees.show(&child.surface, 10);
    trees.show(&middle.surface, 10);
    trees.show(&parent.surface, 10);
    client.commit(window);
    client.roundtrip(&mut compositor);
    settle(&mut compositor, &mut client);
    assert_eq!(compositor.next_deadline(), None);

    // Committed while its parent is synchronised: its state waits for the parent's.
    trees.show(&middle.surface, 10);
    parent.subsurface.set_desync();
    trees.frame(&child.surface);
    child.surface.commit();
    trees.show(&middle.surface, 10);
    client.roundtrip(&mut compositor);
    compositor
        .advance(HIDDEN_FRAME_INTERVAL)
        .expect("the manual clock moves");
    client.roundtrip(&mut compositor);
    trees.dispatch();
    assert_eq!(trees.globals.frames_done, 1);
}

/// One client opens 1,000 windows, its cap, then `refused` more, which the cap refuses: they
/// get their frame callbacks at the hidden windows' rate. An arrangement then looks at the
/// windows in the layout alone, never at the refused ones, as Yuna counts them
/// (`Counters::windows_looked_at_for_hidden_frames`): its cost follows the windows the layout
/// holds, however many windows the cap refuses (m1.13-audit-core-5).
#[test]
fn an_arrangement_looks_at_the_windows_in_the_layout_alone() {
    let refused = size(200);
    let total = MAX_WINDOWS_PER_CLIENT + refused;
    let mut compositor = manual_compositor();
    let mut client = Client::connect(&mut compositor);
    let windows: Vec<usize> = (0..total)
        .map(|made| {
            let window = client.create_window();
            client.commit(window);
            if made % 500 == 499 {
                client.roundtrip(&mut compositor);
            }
            window
        })
        .collect();
    client.roundtrip(&mut compositor);
    for (made, &window) in windows.iter().enumerate() {
        client.ack(window);
        client.attach(window, 1, 1, GREY);
        client.request_frame(window);
        client.commit(window);
        if made % 500 == 499 {
            client.roundtrip(&mut compositor);
        }
    }
    client.roundtrip(&mut compositor);
    settle(&mut compositor, &mut client);
    assert_eq!(compositor.windows().len(), MAX_WINDOWS_PER_CLIENT);

    let mut times = Vec::new();
    for _ in 0..5 {
        let started = Instant::now();
        let _ = compositor.command(owner(), Command::Focus(Direction::Left));
        compositor
            .advance(Duration::from_millis(20))
            .expect("the manual clock moves");
        times.push(started.elapsed());
        client.roundtrip(&mut compositor);
    }
    eprintln!(
        "{total} windows asked, {refused} refused: an arrangement and its frame took {times:?}"
    );

    // Every window had its frame callbacks: one arrangement alone looks at windows now.
    assert_eq!(compositor.next_deadline(), None);
    let before = compositor.counters().windows_looked_at_for_hidden_frames;
    let _ = compositor.command(owner(), Command::Focus(Direction::Left));
    compositor
        .advance(Duration::from_millis(20))
        .expect("the manual clock moves");
    let looked_at = compositor.counters().windows_looked_at_for_hidden_frames - before;
    assert_eq!(looked_at, MAX_WINDOWS_PER_CLIENT as u64);
}

/// `seated` windows of 1 × 1 pixel on the owner's seat, 1,000 a client, then one more client
/// whose 200 new windows make their initial commits at once: each is foretold the size it will
/// open at, a new column's, from the layout without a copy of the seat (m1.13-audit-core-6).
#[test]
fn initial_commits_on_a_full_seat_are_each_foretold_their_size() {
    let seated = size(MAX_WINDOWS_PER_CLIENT);
    let mut compositor = manual_compositor();
    let mut seat = Vec::new();
    for _ in 0..seated.div_ceil(MAX_WINDOWS_PER_CLIENT) {
        let mut client = Client::connect(&mut compositor);
        let windows: Vec<usize> = (0..MAX_WINDOWS_PER_CLIENT)
            .map(|_| {
                let window = client.create_window();
                client.commit(window);
                window
            })
            .collect();
        client.roundtrip(&mut compositor);
        for &window in &windows {
            client.ack(window);
            client.attach(window, 1, 1, GREY);
            client.commit(window);
        }
        client.roundtrip(&mut compositor);
        seat.push(client);
    }
    settle(&mut compositor, &mut seat[0]);
    let in_layout = compositor.windows().len();

    let mut opening = Client::connect(&mut compositor);
    let opened: Vec<usize> = (0..200).map(|_| opening.create_window()).collect();
    opening.roundtrip(&mut compositor);
    for &window in &opened {
        opening.commit(window);
    }
    let started = Instant::now();
    opening.roundtrip(&mut compositor);
    let took = started.elapsed();
    eprintln!(
        "{in_layout} windows on the seat: 200 initial commits took {took:?}, {:?} each",
        took / 200
    );
    let foretold = compositor
        .layout()
        .size_on_open(OWNER_SEAT, &Default::default())
        .expect("the owner's seat");
    assert_eq!(
        foretold,
        Size {
            w: 1256.0,
            h: 1408.0
        }
    );
    for &window in &opened {
        let configures = &opening.window(window).configures;
        assert_eq!(configures.len(), 1);
        assert_eq!((configures[0].width, configures[0].height), (1256, 1408));
    }
}

/// One client's 1,000 windows, its cap, each told opened by the first build of events; then a
/// title changed among them, and an arrangement that moves none of them. The build after the
/// title reads that window alone, and the one after the arrangement none, as the compositor
/// counts the windows its builds read (`Compositor::windows_described_for_events`): a build's
/// cost follows what changed, never the windows (ADR-0153).
#[test]
fn a_build_of_events_reads_the_windows_that_changed_alone() {
    let mut compositor = manual_compositor();
    let mut client = Client::connect(&mut compositor);
    let windows: Vec<usize> = (0..MAX_WINDOWS_PER_CLIENT)
        .map(|made| {
            let window = client.create_window();
            client.commit(window);
            if made % 500 == 499 {
                client.roundtrip(&mut compositor);
            }
            window
        })
        .collect();
    client.roundtrip(&mut compositor);
    for (made, &window) in windows.iter().enumerate() {
        client.ack(window);
        client.attach(window, 1, 1, GREY);
        client.commit(window);
        if made % 500 == 499 {
            client.roundtrip(&mut compositor);
        }
    }
    client.roundtrip(&mut compositor);
    settle(&mut compositor, &mut client);
    assert_eq!(compositor.windows().len(), MAX_WINDOWS_PER_CLIENT);

    compositor.watch_events();
    let told = compositor.take_events();
    let opened = told
        .iter()
        .filter(|event| matches!(event, Event::WindowOpened { .. }))
        .count();
    assert_eq!(opened, MAX_WINDOWS_PER_CLIENT);
    let read = compositor.windows_described_for_events();
    assert_eq!(read, MAX_WINDOWS_PER_CLIENT as u64);

    client.set_app_id_and_title(windows[500], "org.example.Many", "renamed");
    client.roundtrip(&mut compositor);
    let changed = compositor.take_events();
    assert!(
        matches!(&changed[..], [Event::WindowChanged { title: Some(title), .. }] if title == "renamed"),
        "{changed:?}"
    );
    assert_eq!(compositor.windows_described_for_events(), read + 1);

    let arranged = compositor.counters().windows_looked_at_for_hidden_frames;
    compositor.rearrange();
    compositor
        .advance(Duration::from_millis(20))
        .expect("the manual clock moves");
    client.roundtrip(&mut compositor);
    assert!(
        compositor.counters().windows_looked_at_for_hidden_frames > arranged,
        "no arrangement ran"
    );
    assert_eq!(compositor.take_events(), Vec::<Event>::new());
    assert_eq!(
        compositor.windows_described_for_events(),
        read + 1,
        "an arrangement that moved nothing made a window read"
    );
}

/// The workspace events `events` tell, by kind.
fn workspace_kinds(events: &[Event]) -> Vec<&'static str> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::WorkspaceAdded { .. } => Some("added"),
            Event::WorkspaceChanged { .. } => Some("changed"),
            Event::WorkspaceRemoved { .. } => Some("removed"),
            _ => None,
        })
        .collect()
}

/// What the builds of events read of the workspaces since watching began: the workspaces
/// (`Compositor::workspaces_described_for_events`), and the window ids copied from them
/// (`Compositor::workspace_window_ids_copied_for_events`).
fn workspaces_read(compositor: &Compositor) -> (u64, u64) {
    (
        compositor.workspaces_described_for_events(),
        compositor.workspace_window_ids_copied_for_events(),
    )
}

/// 200 named workspaces beside the owner's unnamed one, which holds a window, each told added by
/// the first build of events. Then what changes no workspace, each step built alone: a title,
/// an arrangement that moves nothing, the window's client making it fullscreen and not, a
/// second window opened on the workspace shown, the focus moved, a window moved along its strip,
/// floated and tiled, made fullscreen and not by commands, the output given another mode, and
/// the second window closed on the workspace shown. Each build reads no workspace and copies no
/// window id, as the compositor counts them: a build reads the workspaces only once one may have
/// changed, never at every change of the layout, command or window opened or closed (ADR-0153,
/// ADR-0182). A command that adds one, and one that shows another, read every workspace once,
/// copying the window's id once, and tell what changed alone.
#[test]
fn a_build_of_events_reads_the_workspaces_once_one_may_have_changed_alone() {
    const NAMED: usize = 200;
    let (mut compositor, mut client, window) = a_mapped_window();
    for n in 0..NAMED {
        let added = Command::AddWorkspace {
            name: format!("w{n}"),
            output: None,
        };
        compositor
            .command(owner(), added)
            .expect("a workspace added");
    }
    settle(&mut compositor, &mut client);
    let listed = NAMED as u64 + 1;

    compositor.watch_events();
    let told = compositor.take_events();
    assert_eq!(workspace_kinds(&told), vec!["added"; NAMED + 1]);
    assert_eq!(workspaces_read(&compositor), (listed, 1));

    // Each step's build, with what it read of the workspaces, gathered so that a failure shows
    // them all.
    let mut read = workspaces_read(&compositor);
    let mut reads = Vec::new();
    let mut build = |compositor: &mut Compositor, step: &'static str| {
        let told = compositor.take_events();
        assert_eq!(
            workspace_kinds(&told),
            Vec::<&str>::new(),
            "{step}: {told:?}"
        );
        let now = workspaces_read(compositor);
        reads.push((step, now.0 - read.0, now.1 - read.1));
        read = now;
        told
    };
    client.set_app_id_and_title(window, "org.example.Workspaces", "renamed");
    client.roundtrip(&mut compositor);
    let changed = build(&mut compositor, "a title");
    assert!(
        matches!(&changed[..], [Event::WindowChanged { .. }]),
        "{changed:?}"
    );
    compositor.rearrange();
    settle(&mut compositor, &mut client);
    let rearranged = build(&mut compositor, "an arrangement that moves nothing");
    assert_eq!(rearranged, Vec::<Event>::new());
    for (fullscreen, step) in [
        (true, "the client's fullscreen"),
        (false, "the client's fullscreen ended"),
    ] {
        client.set_fullscreen(window, fullscreen);
        client.roundtrip(&mut compositor);
        settle(&mut compositor, &mut client);
        let told = build(&mut compositor, step);
        assert!(
            told.iter()
                .any(|event| matches!(event, Event::WindowStateChanged { .. })),
            "{told:?}"
        );
    }
    let second = client.open_window(&mut compositor);
    client.ack(second);
    client.attach(second, 100, 100, GREY);
    client.commit(second);
    client.roundtrip(&mut compositor);
    settle(&mut compositor, &mut client);
    let opened = build(&mut compositor, "a window opened on the workspace shown");
    assert!(
        opened
            .iter()
            .any(|event| matches!(event, Event::WindowOpened { .. })),
        "{opened:?}"
    );
    let commands = [
        (Command::Focus(Direction::Left), "the focus moved"),
        (
            Command::MoveFocused(Direction::Right),
            "a window moved along its strip",
        ),
        (
            Command::SetFloating {
                window: None,
                on: true,
            },
            "a window floated",
        ),
        (
            Command::SetFloating {
                window: None,
                on: false,
            },
            "a window tiled",
        ),
        (
            Command::SetFullscreen {
                window: None,
                on: true,
            },
            "a command's fullscreen",
        ),
        (
            Command::SetFullscreen {
                window: None,
                on: false,
            },
            "a command's fullscreen ended",
        ),
    ];
    for (command, step) in commands {
        compositor.command(owner(), command).expect(step);
        settle(&mut compositor, &mut client);
        build(&mut compositor, step);
    }
    let mode = OutputMode::new(1280, 720, 60.0, 1.0).expect("a mode");
    compositor
        .configure_output(OUTPUT, mode)
        .expect("the output configured");
    settle(&mut compositor, &mut client);
    build(&mut compositor, "the output given another mode");
    client.close(second);
    client.roundtrip(&mut compositor);
    settle(&mut compositor, &mut client);
    let closed = build(&mut compositor, "a window closed on the workspace shown");
    assert!(
        closed
            .iter()
            .any(|event| matches!(event, Event::WindowClosed { .. })),
        "{closed:?}"
    );
    for (step, workspaces, ids) in &reads {
        eprintln!("{step}: {workspaces} workspaces read, {ids} window ids copied");
    }
    let none: Vec<_> = reads.iter().map(|&(step, _, _)| (step, 0, 0)).collect();
    assert_eq!(
        reads, none,
        "a build read workspaces while none could have changed"
    );

    let added = Command::AddWorkspace {
        name: "one more".to_owned(),
        output: None,
    };
    compositor
        .command(owner(), added)
        .expect("a workspace added");
    assert_eq!(workspace_kinds(&compositor.take_events()), ["added"]);
    assert_eq!(workspaces_read(&compositor), (2 * listed + 1, 2));
    let shown = Command::FocusWorkspace("w100".to_owned());
    compositor.command(owner(), shown).expect("w100 shown");
    assert_eq!(
        workspace_kinds(&compositor.take_events()),
        ["changed", "changed"],
        "the unnamed one hidden, w100 shown"
    );
    assert_eq!(workspaces_read(&compositor), (3 * listed + 2, 3));
}

/// What the pages of windows read, between two counts (`Counters`' fields `…_for_pages`): the
/// windows walked, the window states read from the layout, the windows whose application id or
/// process a filter read, and the windows described.
fn page_cost(before: Counters, after: Counters) -> [u64; 4] {
    [
        after.windows_walked_for_pages - before.windows_walked_for_pages,
        after.window_states_read_for_pages - before.window_states_read_for_pages,
        after.window_facts_read_for_pages - before.window_facts_read_for_pages,
        after.windows_described_for_pages - before.windows_described_for_pages,
    ]
}

/// Pages among one client's 1,000 windows, its cap, all in one workspace: each reads the
/// layout's window states once, in one walk of 1,000, never a search of the workspace for each
/// window it gives, which would read the 1,000 again for each; walks the windows from its cursor
/// up to the one past a full page, or to the last; and describes its own windows alone (ADR-0183).
/// So for a page of 10 in the middle, one near the end that the last window ends, and one of 128,
/// MCP's most, near the end; a page filtered by application id reads that fact of each window it
/// walks, once, and describes its own; the seat's every window, unpaged, is one walk too. As the
/// compositor counts them (`Compositor::windows_page`).
#[test]
fn a_page_of_windows_reads_the_layout_once_and_describes_its_windows_alone() {
    let count = MAX_WINDOWS_PER_CLIENT;
    let mut compositor = manual_compositor();
    let mut client = Client::connect(&mut compositor);
    let windows: Vec<usize> = (0..count)
        .map(|made| {
            let window = client.create_window();
            let app_id = if made % 100 == 99 {
                "org.example.Marked"
            } else {
                "org.example.Plain"
            };
            client.set_app_id_and_title(window, app_id, &made.to_string());
            client.commit(window);
            if made % 500 == 499 {
                client.roundtrip(&mut compositor);
            }
            window
        })
        .collect();
    client.roundtrip(&mut compositor);
    for (made, &window) in windows.iter().enumerate() {
        client.ack(window);
        client.attach(window, 1, 1, GREY);
        client.commit(window);
        if made % 500 == 499 {
            client.roundtrip(&mut compositor);
        }
    }
    client.roundtrip(&mut compositor);
    settle(&mut compositor, &mut client);
    let all = compositor.windows();
    assert_eq!(all.len(), count);
    let workspaces: HashSet<_> = all.iter().map(|window| &window.workspace).collect();
    assert_eq!(workspaces.len(), 1, "the windows are in one workspace");
    let layout_states = count as u64;

    // The cursor, the page's size, and the windows `all` gives from to, with whether more follow.
    let pages = [
        (count / 2, 10, count / 2..count / 2 + 10, true),
        (count - 5, 10, count - 5..count, false),
        (count - 129, 128, count - 129..count - 1, true),
    ];
    for (from, limit, given, more) in pages {
        let after = Some(all[from - 1].id);
        let before = compositor.counters();
        let page = compositor.windows_page(OWNER_SEAT, after, limit, None, None);
        let cost = page_cost(before, compositor.counters());
        eprintln!("a page of {limit} from window {from} among {count}: {cost:?} read");
        assert_eq!(page, (all[given.clone()].to_vec(), more), "from {from}");
        let walked = (given.len() + usize::from(more)) as u64;
        assert_eq!(
            cost,
            [walked, layout_states, 0, given.len() as u64],
            "a page of {limit} from window {from}: walked, states, facts, described"
        );
    }

    let marked: Vec<_> = all
        .iter()
        .filter(|window| window.app_id.as_deref() == Some("org.example.Marked"))
        .cloned()
        .collect();
    let fourth = all
        .iter()
        .position(|window| window.id == marked[3].id)
        .expect("the fourth window marked");
    let before = compositor.counters();
    let page = compositor.windows_page(OWNER_SEAT, None, 3, Some("org.example.Marked"), None);
    let cost = page_cost(before, compositor.counters());
    eprintln!("a page of 3 windows of one application among {count}: {cost:?} read");
    assert_eq!(page, (marked[..3].to_vec(), true));
    let walked = fourth as u64 + 1;
    assert_eq!(
        cost,
        [walked, layout_states, walked, 3],
        "a filtered page reads the application id of each window it walks, up to the fourth \
         that matches, and describes its own"
    );

    let before = compositor.counters();
    let every = compositor.windows_page(OWNER_SEAT, None, usize::MAX, None, None);
    let cost = page_cost(before, compositor.counters());
    assert_eq!(every, (all, false));
    assert_eq!(cost, [layout_states, layout_states, 0, layout_states]);
}

/// The `windows` calls that wait on an agent's seat beside its 100 windows, filtered by an
/// application id or a process none has, cost each round one walk of the layout's states, and
/// one read of each window's application id and process, however many calls wait: never a read
/// of every window for each call (ADR-0183). A window that matches answers the calls it matches
/// at once, the others still waiting.
#[test]
fn windows_calls_that_wait_read_each_window_once_a_round() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    let mut client = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    let count = 100;
    let windows: Vec<usize> = (0..count)
        .map(|made| {
            let window = client.create_window();
            client.set_app_id_and_title(window, "org.example.Plain", &made.to_string());
            client.commit(window);
            window
        })
        .collect();
    client.roundtrip(mcp.server.compositor());
    for &window in &windows {
        client.ack(window);
        client.attach(window, 1, 1, GREY);
        client.commit(window);
    }
    client.roundtrip(mcp.server.compositor());
    settle(mcp.server.compositor(), &mut client);
    assert_eq!(mcp.server.compositor().windows().len(), count);

    // Six calls wait for an application, two of them past a cursor; two for a process.
    let late = |after: Option<u64>| {
        json!({"seat": seat, "app_id": "org.example.Late",
                                           "after": after, "wait_ms": 10_000})
    };
    let waits = [
        late(None),
        late(None),
        late(None),
        late(None),
        late(Some(10)),
        late(Some(50)),
        json!({"seat": seat, "pid": 1, "wait_ms": 10_000}),
        json!({"seat": seat, "pid": 1, "app_id": "org.example.Plain", "wait_ms": 10_000}),
    ];
    for (id, mut arguments) in (300..).zip(waits) {
        if arguments["after"].is_null() {
            arguments
                .as_object_mut()
                .expect("arguments")
                .remove("after");
        }
        mcp.send(&json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
                         "params": modern(json!({"name": "windows", "arguments": arguments}))}));
    }
    // Two rounds: the calls read and each answered by a walk of its own, then a round of them
    // waiting.
    for _ in 0..2 {
        assert_eq!(mcp.replies(), Vec::<Value>::new());
    }

    for _ in 0..3 {
        let before = mcp.server.compositor().counters();
        mcp.server
            .dispatch(Some(Duration::ZERO))
            .expect("the server dispatches");
        let cost = page_cost(before, mcp.server.compositor().counters());
        eprintln!("a round with 8 calls waiting among {count} windows: {cost:?} read");
        assert_eq!(
            cost,
            [count as u64, count as u64, count as u64, 0],
            "a round's walk, states, facts, descriptions"
        );
    }

    let opened = client.create_window();
    client.set_app_id_and_title(opened, "org.example.Late", "late");
    client.commit(opened);
    client.roundtrip(mcp.server.compositor());
    client.ack(opened);
    client.attach(opened, 1, 1, GREY);
    client.commit(opened);
    client.roundtrip(mcp.server.compositor());
    settle(mcp.server.compositor(), &mut client);
    let mut answered: Vec<u64> = Vec::new();
    for _ in 0..10 {
        for reply in mcp.replies() {
            let windows = &crate::tool_result::result_json(&reply["result"])["windows"].clone();
            assert_eq!(windows.as_array().map(Vec::len), Some(1), "{reply}");
            assert_eq!(windows[0]["app_id"], json!("org.example.Late"), "{reply}");
            answered.push(reply["id"].as_u64().expect("an id"));
        }
        if answered.len() == 6 {
            break;
        }
        mcp.server
            .dispatch(Some(Duration::ZERO))
            .expect("the server dispatches");
    }
    answered.sort_unstable();
    assert_eq!(answered, [300, 301, 302, 303, 304, 305]);
}
