//! The renderer's tests: render lists of real scenes, drawn on lavapipe with Vulkan's validation
//! layer on, never on a GPU, and their pixels read back.

mod blending;
mod canvas;
mod common;
mod damage;
mod frames;
mod sampling;
mod steps;
