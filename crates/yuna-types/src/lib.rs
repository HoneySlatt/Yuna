//! Yuna's shared vocabulary: the ids of what the compositor names, the directions and tilings a
//! caller asks for, the logical geometry (`Point`, `Size`, `Rect` and `EPSILON`), an output's
//! scale in 120ths, the other coordinate spaces and their transforms, a frame's and a buffer's
//! identity, the shell behind a window, and a region of an output's pixels.
//!
//! This crate is level 0 of the crate map
//! ([ADR-0082](../../../docs/adr/0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md)'s
//! table of crates, as restated by
//! [ADR-0151](../../../docs/adr/0151-the-crate-map-checked-by-rustc-and-a-script-yuna-transitional.md)):
//! it depends on nothing, and every crate of the map may depend on it.
//!
//! # What it promises
//!
//! - Plain data: every type is `Copy`. The ids, the choices, `Scale` and the integer rectangles
//!   (`PixelRect`, `BufferRect`, `DeviceRect`) compare and hash by value. The geometry in `f64`
//!   (`Point`, `Size`, `Rect`, `BufferSourceRect`) compares as `f64` does, by `PartialEq` alone,
//!   without `Eq` or `Hash`.
//! - No dependency, no state: a type here is a name, a choice or a value, never a function of other
//!   state. The models that hand out ids keep that logic (the layout gives workspace and column
//!   ids). The methods of the geometry are pure functions of their values, marked `#[inline]` so
//!   that a call from another crate costs what it costs inside one.
//! - No `unsafe` code.
//!
//! # What comes here
//!
//! A type comes when more than one crate needs it, not before
//! ([ADR-0157](../../../docs/adr/0157-yuna-types-takes-the-logical-geometry-and-a-windows-shell.md)
//! brought the geometry and `WindowShell`;
//! [ADR-0187](../../../docs/adr/0187-coordinate-spaces-a-windows-corner-snapped-once-the-scale-in-120ths.md)
//! the scale in 120ths, the coordinate spaces, `Transform`, `FrameId` and `BufferId`). The rest of
//! level 0 (time values, dma-buf descriptors) comes with the code that needs it. No crate
//! re-exports these types: each names `yuna_types` itself.

#![forbid(unsafe_code)]

mod geometry;
mod scale;
mod spaces;

use std::num::NonZeroU64;

pub use geometry::{EPSILON, Point, Rect, Size};
pub use scale::Scale;
pub use spaces::{BufferRect, BufferSourceRect, DeviceRect, Transform};

/// A window, named by the caller. The caller keeps ids unique among the windows it opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WindowId(pub u64);

/// An output, named by the caller. The caller gives the same id to the same monitor each time it
/// is plugged in, so that its workspaces come back to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OutputId(pub u64);

/// A seat: a pointer and a keyboard with their own focus, the owner's or an agent's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SeatId(pub u64);

/// A surface: a client's `wl_surface`, named by the caller. Never reused within a Yuna, so that a
/// stale id names nothing rather than another surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SurfaceId(pub u64);

/// A client: one connection to Yuna's Wayland socket, named by the caller. Never reused within a
/// Yuna, so that what is counted for a client that left never reaches another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ClientId(pub u64);

/// A workspace's id, which the layout model gives every workspace it creates: named, unnamed or
/// special. Ids start at 1 and are never reused for the life of a layout, across seats. A
/// workspace keeps its id when it moves to another output and back, and when it loses its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WorkspaceId(pub u64);

/// A column's id, which the layout model gives every column of scrolling columns it creates. Ids
/// start at 1 and are never reused for the life of a layout, across seats and workspaces. A column
/// keeps its id while it exists: when it moves along its strip, a window joins or leaves it, it
/// changes width, or it goes fullscreen and back. A window that leaves it for a column of its own
/// gets a new column, with a new id; a column whose last window leaves is gone. A workspace whose
/// tiling changes to dwindle and back gets new columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ColumnId(pub NonZeroU64);

/// A frame's identity: an opaque number it takes when its output's refresh is first armed, and
/// keeps when that refresh is aimed again. No two frames of one compositor share one; it tells
/// neither their order nor their count. The core's record of frames, the scene's render lists and
/// the renderer name it; at Stage 2b it goes into the KMS commit's user data
/// ([ADR-0155](../../../docs/adr/0155-a-frames-identity-an-opaque-id-numbered-rings-and-a-frames-tool.md)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FrameId(pub u64);

/// What a surface shows, named by the core: a dmabuf, for as long as its client keeps it; or one
/// surface's content in shared memory, whichever of its buffers holds it, while their size and
/// format stay
/// ([ADR-0208](../../../docs/adr/0208-vulkan-in-yuna-behind-a-switch-one-copy-a-surface-the-loop-waiting-for-each-frame.md)).
/// Never given to anything else within a Yuna, so that a stale id names nothing; a dmabuf shown
/// again has its own back
/// ([ADR-0210](../../../docs/adr/0210-clients-dmabufs-with-vulkan-imported-while-shown-and-let-go-before-the-frame-that-no-longer-shows-them.md)).
/// The scene holds buffers by this id, never a GPU object; the renderer and the KMS crate name them
/// the same way
/// ([ADR-0133](../../../docs/adr/0133-yunas-scene-retained-its-damage-found-at-each-latch.md)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BufferId(pub u64);

/// The device a buffer is for, or that an output is drawn on: every buffer and every output names
/// its own, and none stands for "the" device
/// ([ADR-0082](../../../docs/adr/0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md),
/// item 20).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeviceId {
    /// The processor, which draws through Mesa's software drivers.
    Processor,
    /// A GPU, by the device number of its render node.
    Gpu {
        /// The number's major part, 226 for every DRM node.
        major: u32,
        /// Its minor part: 128 for `renderD128`.
        minor: u32,
    },
}

/// A direction on screen. Workspaces of an output are stacked vertically: up is the previous one,
/// down the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    /// Towards the left.
    Left,
    /// Towards the right.
    Right,
    /// Upwards.
    Up,
    /// Downwards.
    Down,
}

/// How a workspace tiles its windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tiling {
    /// Columns on a strip that scrolls horizontally (niri).
    Scrolling,
    /// Each new window splits the focused one's space (Hyprland).
    Dwindle,
}

/// A region of an output's buffer, in physical pixels from its top-left corner: unsigned, so
/// that a region starts on the buffer or past it, never before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PixelRect {
    /// The left edge.
    pub x: u32,
    /// The top edge.
    pub y: u32,
    /// The width.
    pub width: u32,
    /// The height.
    pub height: u32,
}

impl PixelRect {
    /// The one pixel at (`x`, `y`).
    pub fn pixel(x: u32, y: u32) -> PixelRect {
        PixelRect {
            x,
            y,
            width: 1,
            height: 1,
        }
    }
}

/// The shell behind a window: what its client speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WindowShell {
    /// A Wayland client's `xdg_toplevel`.
    Xdg,
    /// An X11 program's window, through its seat's Xwayland.
    X11,
}

impl WindowShell {
    /// Its name, as MCP gives it: `xdg` or `x11`.
    pub fn name(self) -> &'static str {
        match self {
            WindowShell::Xdg => "xdg",
            WindowShell::X11 => "x11",
        }
    }
}
