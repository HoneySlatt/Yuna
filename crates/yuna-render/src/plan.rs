//! What a frame draws, decided before any call of Vulkan's: for each entry of a render list, the
//! rectangles where it shows, less what opaque entries in front hide, and the numbers its shader
//! takes.

use std::ops::Range;

use yuna_scene::{Content, Damage, Entry, RenderList};
use yuna_types::{BufferSourceRect, PixelRect};

use crate::region::{Region, intersection};

/// What an entry's pixels show: `CONTENTS` in `shaders/entry.frag`, by value, but for a fill,
/// which has a shader of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Contents {
    /// One colour.
    Fill = 0,
    /// A buffer, a texel a pixel.
    Copy = 1,
    /// A buffer drawn larger, on one axis at least: the bilinear filter.
    Linear = 2,
    /// A buffer drawn smaller: the area filter
    /// ([ADR-0068](../../../docs/adr/0068-x11-windows-drawn-by-yuna-through-an-area-filter.md)).
    Area = 3,
}

impl Contents {
    pub(crate) const ALL: [Contents; 4] = [
        Contents::Fill,
        Contents::Copy,
        Contents::Linear,
        Contents::Area,
    ];
}

/// How an entry's pixels join what is behind them: `JOIN` in `shaders/entry.frag`, by value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Join {
    /// They replace it, at alpha 1 whatever the buffer's.
    Replace = 0,
    /// They are blended over it.
    Blend = 1,
    /// They are blended over it, inside the entry's rounded corners.
    Rounded = 2,
}

impl Join {
    pub(crate) const ALL: [Join; 3] = [Join::Replace, Join::Blend, Join::Rounded];
}

/// The bytes of a pipeline's constants: those of `shaders/entry.frag`, the larger of the two.
pub(crate) const CONSTANTS: usize = 96;

/// A shader's constants, as its `push_constant` block lays them out.
pub(crate) type Constants = [u8; CONSTANTS];

/// Lays `values` out one after the other, the rest 0.
pub(crate) fn constants(values: &[f32]) -> Constants {
    let mut bytes = [0; CONSTANTS];
    for (four, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(values) {
        *four = value.to_ne_bytes();
    }
    bytes
}

/// A rectangle as the vertex shader takes it: x, y, width and height. No canvas is wider or higher
/// than 65,535 pixels.
pub(crate) type RectInstance = [u16; 4];

fn instance(rect: &PixelRect) -> RectInstance {
    [rect.x, rect.y, rect.width, rect.height].map(|side| u16::try_from(side).unwrap_or(u16::MAX))
}

/// One entry drawn in some rectangles, one way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Draw {
    /// Its place in the list.
    pub(crate) entry: usize,
    pub(crate) join: Join,
    /// Its rectangles, in [`Plan::rects`]: they never overlap.
    pub(crate) rects: Range<u32>,
}

/// What a frame draws. Its storage is reused from frame to frame.
#[derive(Debug, Default)]
pub(crate) struct Plan {
    /// Front to back: to be drawn from the last to the first.
    pub(crate) draws: Vec<Draw>,
    /// Every rectangle, `draws`' and those asked for since ([`Plan::push_region`]).
    pub(crate) rects: Vec<RectInstance>,
    /// The rectangles no opaque entry covers: black, before anything else.
    pub(crate) black: Range<u32>,
    /// What is still to cover.
    left: Region,
    /// The region [`Plan::push_region`] works in.
    region: Region,
}

impl Plan {
    /// Decides what to draw of `list` into an image that is right but for `damage`.
    ///
    /// Front to back, each entry's opaque pieces ([`RenderList::opaque_pieces`]) replace what is
    /// behind, and are taken from what is left to draw: nothing is drawn behind them. The rest of
    /// the entry is blended. The scene leaves out of the damage what changes behind these pieces,
    /// so a pixel there must show nothing of it, even where a filter mixed in texels from outside
    /// the client's opaque region.
    pub(crate) fn make(&mut self, list: &RenderList, damage: Damage<'_>) {
        self.draws.clear();
        self.rects.clear();
        fill_region(&mut self.left, list, damage);
        for (index, entry) in list.entries().iter().enumerate().rev() {
            if self.left.is_empty() {
                break;
            }
            let start = self.next_rect();
            for piece in list.opaque_pieces(index) {
                let Some(piece) = intersection(piece, entry.visible) else {
                    continue;
                };
                push_inside(&mut self.rects, &self.left, piece);
                self.left.subtract(piece);
            }
            self.push_draw(index, Join::Replace, start);
            let start = self.next_rect();
            push_inside(&mut self.rects, &self.left, entry.visible);
            // A corner of half a pixel leaves every pixel's centre inside.
            let join = if entry.corner_radius > 0.5 {
                Join::Rounded
            } else {
                Join::Blend
            };
            self.push_draw(index, join, start);
        }
        let start = self.next_rect();
        self.rects.extend(self.left.rects().iter().map(instance));
        self.black = start..self.next_rect();
    }

    /// Adds the rectangles of `damage`, none overlapping another, and gives their places.
    pub(crate) fn push_region(&mut self, list: &RenderList, damage: Damage<'_>) -> Range<u32> {
        let start = self.next_rect();
        fill_region(&mut self.region, list, damage);
        self.rects.extend(self.region.rects().iter().map(instance));
        start..self.next_rect()
    }

    fn push_draw(&mut self, entry: usize, join: Join, start: u32) {
        let rects = start..self.next_rect();
        if !rects.is_empty() {
            self.draws.push(Draw { entry, join, rects });
        }
    }

    /// The place of the next rectangle: a list's entries times a region's rectangles stay far
    /// below 32 bits.
    fn next_rect(&self) -> u32 {
        u32::try_from(self.rects.len()).unwrap_or(u32::MAX)
    }
}

/// Makes `region` what `damage` says of `list`'s view, cut to it.
fn fill_region(region: &mut Region, list: &RenderList, damage: Damage<'_>) {
    let (width, height) = list.size();
    let whole = PixelRect {
        x: 0,
        y: 0,
        width,
        height,
    };
    region.clear();
    match damage {
        Damage::Whole => region.add(whole),
        Damage::Rects(rects) => {
            for &rect in rects {
                if let Some(rect) = intersection(rect, whole) {
                    region.add(rect);
                }
            }
        }
    }
}

/// Pushes to `rects` what of `rect` lies in `region`.
fn push_inside(rects: &mut Vec<RectInstance>, region: &Region, rect: PixelRect) {
    rects.extend(
        region
            .rects()
            .iter()
            .filter_map(|&held| intersection(held, rect))
            .map(|part| instance(&part)),
    );
}

/// What `entry` shows, and its shader's constants, drawn into a target of `size` pixels; none when
/// the part of its buffer it names is empty or outside the buffer.
pub(crate) fn shown(entry: &Entry, size: (u32, u32)) -> Option<(Contents, Constants)> {
    let to_clip = to_clip(size);
    let destination = entry.destination;
    let (width, height) = (f64::from(destination.width), f64::from(destination.height));
    let radius = f64::from(entry.corner_radius)
        .min(width / 2.0)
        .min(height / 2.0);
    let edges = [
        f64::from(destination.x),
        f64::from(destination.y),
        destination.right() as f64,
        destination.bottom() as f64,
    ];
    let pixel = [entry.visible.x, entry.visible.y].map(f64::from);
    let mut colour = [0.0; 4];
    let mut stride = [0.0; 4];
    let mut bounds = [0.0; 4];
    let mut texel = [0.0; 2];
    let contents = match entry.content {
        Content::Fill(fill) => {
            colour = [
                fill.red * fill.alpha,
                fill.green * fill.alpha,
                fill.blue * fill.alpha,
                fill.alpha,
            ];
            Contents::Fill
        }
        Content::Buffer {
            size: buffer,
            source,
            ..
        } => {
            let (left, top) = (edges[0], edges[1]);
            let (u, v) = entry.buffer_point(left, top)?;
            let (u_right, v_right) = entry.buffer_point(edges[2], top)?;
            let (u_below, v_below) = entry.buffer_point(left, edges[3])?;
            stride = [
                (u_right - u) / width,
                (v_right - v) / width,
                (u_below - u) / height,
                (v_below - v) / height,
            ];
            let at = entry.buffer_point(pixel[0], pixel[1])?;
            texel = [at.0, at.1];
            // Never a texel outside the source, nor outside the buffer.
            let far = |start: f64, length: f64, side: u32| (start + length).min(f64::from(side));
            let near = [source.x.max(0.0), source.y.max(0.0)];
            let far = [
                far(source.x, source.w, buffer.width),
                far(source.y, source.h, buffer.height),
            ];
            if near[0] >= far[0] || near[1] >= far[1] {
                return None;
            }
            bounds = [near[0], near[1], far[0], far[1]];
            let inside =
                near == [source.x, source.y] && far == [source.x + source.w, source.y + source.h];
            let turned = if entry.transform.swaps_axes() {
                (height, width)
            } else {
                (width, height)
            };
            let contents = contents(source, turned, inside);
            if contents == Contents::Linear {
                // The centres of the outermost texels the source touches, where the filter reads
                // each of them alone: past them it would mix in one outside the source.
                for axis in 0..2 {
                    bounds[axis] = bounds[axis].floor() + 0.5;
                    bounds[axis + 2] = bounds[axis + 2].ceil() - 0.5;
                }
            }
            contents
        }
    };
    let single = |values: [f64; 4]| values.map(|value| value as f32);
    let [near_u, near_v, far_u, far_v] = single(bounds);
    let [left, top, right, bottom] = single(edges);
    let [u_x, v_x, u_y, v_y] = single(stride);
    let [red, green, blue, alpha] = colour;
    // In the order of `shaders/entry.frag`'s block.
    let values = [
        to_clip[0],
        to_clip[1],
        pixel[0] as f32,
        pixel[1] as f32,
        left,
        top,
        right,
        bottom,
        red,
        green,
        blue,
        alpha,
        u_x,
        v_x,
        u_y,
        v_y,
        near_u,
        near_v,
        far_u,
        far_v,
        texel[0] as f32,
        texel[1] as f32,
        entry.opacity,
        radius as f32,
    ];
    Some((contents, constants(&values)))
}

/// 2 over each side of `size`: what takes a pixel to Vulkan's clip space, from -1 to 1.
pub(crate) fn to_clip(size: (u32, u32)) -> [f32; 2] {
    [2.0 / size.0 as f32, 2.0 / size.1 as f32]
}

/// How `source`, wholly inside its buffer or not, is drawn on `pixels`, its size as the buffer
/// lies: copied where each texel falls on a pixel; averaged where it shrinks; else the bilinear
/// filter, a buffer stretched to another aspect included.
fn contents(source: BufferSourceRect, pixels: (f64, f64), inside: bool) -> Contents {
    let whole = |value: f64| value.fract() == 0.0;
    if source.w == pixels.0 && source.h == pixels.1 && whole(source.x) && whole(source.y) && inside
    {
        Contents::Copy
    } else if source.w >= pixels.0 && source.h >= pixels.1 && (source.w, source.h) != pixels {
        Contents::Area
    } else {
        Contents::Linear
    }
}
