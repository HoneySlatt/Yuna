//! Steps of an agent's pointer and keyboard, of virtual devices and of two programs' windows,
//! menus and drags, on a whole headless Yuna. The steps, and what must hold after each, are the
//! tests' (`crates/yuna/tests/headless/input_fuzzing.rs`), with the tests' own clients.
#![no_main]

/// The tests' files, where they are.
#[path = "../../crates/yuna/tests/headless"]
#[allow(
    dead_code,
    unused_imports,
    reason = "the tests use the rest of their clients"
)]
mod headless {
    pub mod client;
    pub mod input_client;
    pub mod input_fuzzing;
    pub mod virtual_input_client;
}

// As the tests name them.
use headless::{client, input_client, virtual_input_client};

libfuzzer_sys::fuzz_target!(|bytes: &[u8]| {
    headless::input_fuzzing::run(bytes);
});
