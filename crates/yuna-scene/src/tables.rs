//! The scene's two counted tables: colour descriptions, interned
//! ([ADR-0186](../../../docs/adr/0186-yuna-colour-made-at-m2-7a-descriptions-and-the-final-steps-shape.md)),
//! and buffers, counted by their uses
//! ([ADR-0188](../../../docs/adr/0188-the-scenes-contract-recycled-lists-two-releases-refusal-and-its-bounds.md)).

use rustc_hash::FxHashMap;
use yuna_colour::description::Description;
use yuna_types::BufferId;

use crate::{DESCRIPTIONS, Effects};

/// One description of the table and the nodes that use it.
#[derive(Debug, Clone)]
pub(crate) struct Interned {
    pub(crate) description: Description,
    pub(crate) uses: u32,
}

/// The colour descriptions the nodes use, each once, at most [`DESCRIPTIONS`].
#[derive(Debug, Default)]
pub(crate) struct Descriptions {
    pub(crate) entries: Vec<Option<Interned>>,
    /// Each index's generation, moved on when it is freed, so that a record of an index freed and
    /// taken again never matches.
    generations: Vec<u32>,
    free: Vec<u16>,
    /// Moves on at every change of the table, so that a list knows when its copy is old.
    pub(crate) version: u64,
}

impl Descriptions {
    /// The index of `description`, used once more: the one already held if an equal one is, or a
    /// new one; `None` when the table is full.
    pub(crate) fn intern(&mut self, description: &Description) -> Option<u16> {
        // Linear, at most 256 comparisons, when a batch sets a description: the latch never
        // compares them.
        let held = self.entries.iter().position(|entry| {
            entry
                .as_ref()
                .is_some_and(|entry| entry.description == *description)
        });
        if let Some(index) = held {
            if let Some(Some(entry)) = self.entries.get_mut(index) {
                entry.uses += 1;
            }
            return u16::try_from(index).ok();
        }
        let index = match self.free.pop() {
            Some(index) => usize::from(index),
            None if self.entries.len() < DESCRIPTIONS => {
                self.entries.push(None);
                self.generations.push(0);
                self.entries.len() - 1
            }
            None => return None,
        };
        if let Some(entry) = self.entries.get_mut(index) {
            *entry = Some(Interned {
                description: description.clone(),
                uses: 1,
            });
        }
        self.version += 1;
        u16::try_from(index).ok()
    }

    /// One more use of `index`, which a node holds: what a snapshot freezes.
    pub(crate) fn use_index(&mut self, index: u16) {
        if let Some(Some(interned)) = self.entries.get_mut(usize::from(index)) {
            interned.uses += 1;
        }
    }

    /// Ends one use of `index`; the last frees it.
    pub(crate) fn release(&mut self, index: u16) {
        let Some(entry) = self.entries.get_mut(usize::from(index)) else {
            return;
        };
        let Some(interned) = entry else {
            return;
        };
        interned.uses = interned.uses.saturating_sub(1);
        if interned.uses == 0 {
            *entry = None;
            if let Some(generation) = self.generations.get_mut(usize::from(index)) {
                *generation = generation.wrapping_add(1);
            }
            self.free.push(index);
            self.version += 1;
        }
    }

    /// The generation of the description at `index`.
    pub(crate) fn generation(&self, index: u16) -> u32 {
        self.generations
            .get(usize::from(index))
            .copied()
            .unwrap_or(0)
    }

    /// The descriptions in use.
    pub(crate) fn len(&self) -> usize {
        self.entries.iter().filter(|entry| entry.is_some()).count()
    }
}

/// One buffer the scene uses: by the tree, while a surface shows it or a snapshot froze one that
/// did, and by each list out that draws it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BufferRecord {
    pub(crate) id: BufferId,
    pub(crate) uses: u32,
}

/// The buffers in use, each in a slot that lists and surfaces name, found by id when a batch
/// sets one.
///
/// A use that ends does not release its buffer at once: a later operation of the same batch may
/// take it again. The buffers whose uses fell to zero wait in `dropped` until the call ends
/// ([`Buffers::flush`]), which releases each once if it is still unused.
#[derive(Debug, Default)]
pub(crate) struct Buffers {
    pub(crate) records: Vec<BufferRecord>,
    /// The bytes of the buffer in each slot, beside `records` rather than in them: only a batch
    /// reads them, and the latch reads a record at each entry.
    bytes: Vec<u64>,
    free: Vec<u32>,
    by_id: FxHashMap<BufferId, u32>,
    dropped: Vec<BufferId>,
}

impl Buffers {
    /// One more use of `id`, of `bytes` bytes, its slot made if it had none.
    pub(crate) fn take(&mut self, id: BufferId, bytes: u64) -> u32 {
        if let Some(&slot) = self.by_id.get(&id) {
            if let Some(record) = self.records.get_mut(slot as usize) {
                record.uses = record.uses.saturating_add(1);
            }
            return slot;
        }
        let record = BufferRecord { id, uses: 1 };
        let slot = match self.free.pop() {
            Some(slot) => {
                if let Some(held) = self.records.get_mut(slot as usize) {
                    *held = record;
                }
                if let Some(held) = self.bytes.get_mut(slot as usize) {
                    *held = bytes;
                }
                slot
            }
            None => {
                self.records.push(record);
                self.bytes.push(bytes);
                // The buffers in use are at most the surfaces and the lists' entries, far below
                // 2^32.
                u32::try_from(self.records.len() - 1).unwrap_or(u32::MAX)
            }
        };
        self.by_id.insert(id, slot);
        slot
    }

    /// The bytes of the buffer in `slot`.
    pub(crate) fn bytes(&self, slot: u32) -> u64 {
        self.bytes.get(slot as usize).copied().unwrap_or(0)
    }

    /// One more use of the buffer in `slot`, which a list draws or a snapshot freezes.
    pub(crate) fn use_slot(&mut self, slot: u32) {
        if let Some(record) = self.records.get_mut(slot as usize) {
            record.uses = record.uses.saturating_add(1);
        }
    }

    /// Ends one use of the buffer in `slot`, if it is `id`'s and in use; the last frees the slot,
    /// and the buffer waits for [`Buffers::flush`].
    pub(crate) fn end_use(&mut self, slot: u32, id: BufferId) {
        let Some(record) = self.records.get_mut(slot as usize) else {
            return;
        };
        if record.id != id || record.uses == 0 {
            return;
        }
        record.uses -= 1;
        if record.uses == 0 {
            self.by_id.remove(&id);
            self.free.push(slot);
            self.dropped.push(id);
        }
    }

    /// Lists as released, each once, the buffers whose uses fell to zero during the call, or that
    /// an inert node was given, and that the scene does not use now.
    pub(crate) fn flush(&mut self, effects: &mut Effects) {
        self.dropped.sort_unstable();
        self.dropped.dedup();
        for id in self.dropped.drain(..) {
            if !self.by_id.contains_key(&id) {
                effects.released.push(id);
            }
        }
    }

    /// The uses of `id`.
    pub(crate) fn uses(&self, id: BufferId) -> u32 {
        self.by_id
            .get(&id)
            .and_then(|&slot| self.records.get(slot as usize))
            .map_or(0, |record| record.uses)
    }

    /// The buffer in `slot`.
    pub(crate) fn id(&self, slot: u32) -> Option<BufferId> {
        self.records.get(slot as usize).map(|record| record.id)
    }

    /// Releases `id` when the call ends if the scene does not use it then: a buffer an inert node
    /// was given, which the scene never takes.
    pub(crate) fn release_unused(&mut self, id: BufferId) {
        self.dropped.push(id);
    }
}
