//! What the Vulkan renderer reads of the clients' shared memory: each surface's content by the name
//! the reader gave Yuna's copy of it, and its rows copied out of its client's pool.

#![expect(
    unsafe_code,
    reason = "a client's pool is memory it may write to meanwhile: it is copied from by pointer, never borrowed"
)]

use std::collections::HashMap;

use drm_fourcc::DrmFourcc;
use smithay::wayland::shm::{BufferData, with_buffer_contents};
use wayland_server::protocol::wl_buffer::WlBuffer;
use yuna_render::{BufferInfo, ClientBuffers};
use yuna_scene::Owner;
use yuna_types::{BufferId, BufferRect};

/// The bytes of a pixel in the two formats of `wl_shm` Yuna announces, ARGB and XRGB in 8 bits.
const PIXEL: usize = 4;

/// The contents Yuna keeps copies of, by their names.
#[derive(Debug, Default)]
pub(super) struct Copies {
    contents: HashMap<BufferId, SharedMemory>,
}

/// A surface's content in its client's shared memory.
#[derive(Debug)]
pub(super) struct SharedMemory {
    /// The buffer its surface held when it was last read, destroyed since or not: kept, and its
    /// pool mapped, until the surface is read with another, or goes. A surface not shown is not
    /// read.
    pub buffer: WlBuffer,
    pub format: DrmFourcc,
    /// The client whose memory the copy counts as.
    pub owner: Owner,
}

impl Copies {
    /// What `name` names from now on.
    pub(super) fn set(&mut self, name: BufferId, content: SharedMemory) {
        self.contents.insert(name, content);
    }

    /// Forgets `name`, which nothing draws any more.
    pub(super) fn forget(&mut self, name: BufferId) {
        self.contents.remove(&name);
    }
}

impl ClientBuffers for Copies {
    fn info(&mut self, buffer: BufferId) -> Option<BufferInfo> {
        let content = self.contents.get(&buffer)?;
        Some(BufferInfo {
            format: content.format,
            owner: content.owner,
        })
    }

    /// A client that shrinks its pool under the copy is ended by Smithay, which catches the fault:
    /// `false` then.
    fn copy(&mut self, buffer: BufferId, rect: BufferRect, into: &mut [u8]) -> bool {
        self.contents.get(&buffer).is_some_and(|content| {
            with_buffer_contents(&content.buffer, |pool, length, data| {
                copy_rows((pool, length), &data, rect, into)
            })
            .unwrap_or(false)
        })
    }
}

/// Copies the pixels `rect` of the buffer `data` describes, in the pool of `length` bytes at
/// `pool`, to `into`, row after row. `false`, with nothing copied, unless `rect` lies in the
/// buffer, its rows in the pool, and `into` holds exactly their bytes.
fn copy_rows(
    (pool, length): (*const u8, usize),
    data: &BufferData,
    rect: BufferRect,
    into: &mut [u8],
) -> bool {
    let Some(rows) = Rows::of(data, rect).filter(|rows| rows.fit(length, into.len())) else {
        return false;
    };
    if rows.bytes == 0 {
        return true;
    }
    for (index, row) in into.chunks_exact_mut(rows.bytes).enumerate() {
        // SAFETY: the pool's `length` bytes are mapped for the call, which holds its lock, and
        // `rows.fit` found every row within them; a file its client shrank under them faults, and
        // Smithay's handler gives zeros in their place, then ends the client; `row` holds
        // `rows.bytes` bytes, and is Yuna's own memory, apart from the pool. The client may write
        // meanwhile: the bytes are copied by pointer, borrowed by no reference, and any value is a
        // byte.
        unsafe {
            std::ptr::copy_nonoverlapping(
                pool.add(rows.start + index * rows.stride),
                row.as_mut_ptr(),
                rows.bytes,
            );
        }
    }
    true
}

/// Where the rows of a part of a buffer lie in its pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rows {
    /// The first one's first byte.
    start: usize,
    /// From one row to the next, in bytes.
    stride: usize,
    count: usize,
    /// The bytes of each.
    bytes: usize,
}

impl Rows {
    /// The rows `rect` of the buffer `data` describes; none when it is not within it.
    fn of(data: &BufferData, rect: BufferRect) -> Option<Rows> {
        let side = |value: i32| usize::try_from(value).ok();
        let (width, height) = (side(data.width)?, side(data.height)?);
        let (offset, stride) = (side(data.offset)?, side(data.stride)?);
        // 32-bit sides: their sums and a row's bytes hold in 64 bits.
        let (x, y) = (rect.x as usize, rect.y as usize);
        let (columns, count) = (rect.width as usize, rect.height as usize);
        if x + columns > width || y + count > height {
            return None;
        }
        Some(Rows {
            start: y
                .checked_mul(stride)?
                .checked_add(offset)?
                .checked_add(x * PIXEL)?,
            stride,
            count,
            bytes: columns * PIXEL,
        })
    }

    /// Whether they lie within a pool of `pool` bytes, and fill `into` bytes exactly.
    fn fit(self, pool: usize, into: usize) -> bool {
        let filled = self.bytes.checked_mul(self.count) == Some(into);
        let Some(last) = self.count.checked_sub(1) else {
            return filled;
        };
        let end = last
            .checked_mul(self.stride)
            .and_then(|last| last.checked_add(self.start)?.checked_add(self.bytes));
        filled && end.is_some_and(|end| end <= pool)
    }
}

#[cfg(test)]
mod tests {
    use wayland_server::protocol::wl_shm;

    use super::*;

    fn buffer(offset: i32, width: i32, height: i32, stride: i32) -> BufferData {
        BufferData {
            offset,
            width,
            height,
            stride,
            format: wl_shm::Format::Argb8888,
        }
    }

    fn part(x: u32, y: u32, width: u32, height: u32) -> BufferRect {
        BufferRect {
            x,
            y,
            width,
            height,
        }
    }

    /// Copies `rect` of a buffer of `data` from a pool whose bytes count up from 0.
    fn copied(data: &BufferData, pool: usize, rect: BufferRect, into: usize) -> Option<Vec<u8>> {
        let pool: Vec<u8> = (0..pool).map(|byte| byte as u8).collect();
        let mut into = vec![0; into];
        copy_rows((pool.as_ptr(), pool.len()), data, rect, &mut into).then_some(into)
    }

    #[test]
    fn a_parts_rows_are_copied_one_after_the_other() {
        // 3 × 2 pixels, 2 pixels into the pool, a pixel of padding after each row.
        let data = buffer(8, 3, 2, 16);
        let rows = copied(&data, 40, part(1, 0, 2, 2), 16);
        let expected: Vec<u8> = (12..20).chain(28..36).collect();
        assert_eq!(rows, Some(expected));
        // A part that starts below the first row.
        let below = copied(&data, 40, part(2, 1, 1, 1), 4);
        assert_eq!(below, Some((32..36).collect()));
    }

    #[test]
    fn the_last_row_needs_no_padding_after_it() {
        let data = buffer(0, 3, 2, 16);
        assert!(copied(&data, 28, part(0, 0, 3, 2), 24).is_some());
        assert!(copied(&data, 27, part(0, 0, 3, 2), 24).is_none());
    }

    #[test]
    fn a_part_out_of_the_buffer_or_of_another_length_is_refused() {
        let data = buffer(0, 3, 2, 12);
        assert!(copied(&data, 100, part(1, 0, 3, 1), 12).is_none());
        assert!(copied(&data, 100, part(0, 1, 3, 2), 24).is_none());
        assert!(copied(&data, 100, part(0, 0, 3, 2), 20).is_none());
        assert!(copied(&data, 100, part(u32::MAX, u32::MAX, 1, 1), 4).is_none());
        assert_eq!(copied(&data, 100, part(0, 0, 0, 2), 0), Some(Vec::new()));
        assert!(copied(&buffer(-4, 3, 2, 12), 100, part(0, 0, 3, 2), 24).is_none());
        let far = buffer(i32::MAX, i32::MAX, i32::MAX, i32::MAX);
        assert!(copied(&far, 100, part(0, i32::MAX as u32 - 1, 1, 1), 4).is_none());
    }
}
