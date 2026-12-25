//! The renderer's tests: render lists of real scenes, drawn on lavapipe with Vulkan's validation
//! layer on, and their pixels read back. `scripts/check.sh` never draws them on a GPU; an agent does
//! by hand, with `scripts/compare-devices.py`.
#![allow(
    clippy::disallowed_methods,
    reason = "a test's thread is not Yuna's (ADR-0152)"
)]

mod blending;
mod canvas;
mod common;
mod damage;
mod frames;
mod groups;
mod in_place;
mod sampling;
mod steps;
