//! The tests' record of a surface, standing for the core's: a buffer, a damage list and a count
//! of the commits it carries.

use yuna_surfaces::SurfaceState;

/// A record: pending, a waiting update, or current.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Record {
    /// The buffer attached: pending's until a commit, an update's, or the one current shows.
    pub buffer: Option<u64>,
    /// Damage, as rectangles' ids; past 16, one: their bounding box, `u32::MAX`.
    pub damage: Vec<u32>,
    /// How many commits it carries: 1 for an update, the sum for a merge, every commit applied
    /// for the current record.
    pub commits: u64,
}

/// What a record gives back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Released {
    /// A lay-over displaced this buffer, or none.
    Displaced(Option<u64>),
    /// A whole record dropped.
    Dropped {
        /// Its buffer.
        buffer: Option<u64>,
        /// The commits it carried.
        commits: u64,
    },
}

impl From<Record> for Released {
    fn from(record: Record) -> Self {
        Released::Dropped {
            buffer: record.buffer,
            commits: record.commits,
        }
    }
}

/// The damage a record keeps, as ADR-0164's merge keeps it.
const DAMAGE_KEPT: usize = 16;

impl SurfaceState for Record {
    type Displaced = Released;

    fn commit(pending: &mut Self) -> Self {
        let mut update = std::mem::take(pending);
        update.commits = 1;
        update
    }

    fn lay_over(&mut self, newer: Self) -> Released {
        let displaced = match newer.buffer {
            Some(buffer) => self.buffer.replace(buffer),
            None => None,
        };
        self.damage.extend(newer.damage);
        if self.damage.len() > DAMAGE_KEPT {
            self.damage.clear();
            self.damage.push(u32::MAX);
        }
        self.commits += newer.commits;
        Released::Displaced(displaced)
    }

    fn has_new_content(&self) -> bool {
        self.buffer.is_some()
    }
}
