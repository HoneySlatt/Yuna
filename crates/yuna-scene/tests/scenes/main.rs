//! The scene's tests, one binary: each module tests one part of the brief's requirements,
//! `common` holds what they share, and `rasteriser` is the property test against a reference
//! rasteriser of the lists.

mod batches;
mod bounds;
mod captures;
mod common;
mod damage;
mod groups;
mod inert;
mod interning;
mod latching;
mod lock;
mod placement;
mod previews;
mod rasteriser;
mod release;
mod snapshots;
mod views;
