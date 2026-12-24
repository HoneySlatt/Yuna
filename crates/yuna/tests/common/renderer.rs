//! What the tests have Yuna draw with: GLES, or what `YUNA_TEST_RENDERER` names, `gles` or
//! `vulkan`. `scripts/check.sh` runs them with each (its `tests` and `tests-vulkan` steps).

use std::process::Command;

use yuna::RendererKind;

/// What the tests draw with.
pub fn test_renderer() -> RendererKind {
    match std::env::var("YUNA_TEST_RENDERER").as_deref() {
        Err(_) | Ok("gles") => RendererKind::Gles,
        Ok("vulkan") => RendererKind::Vulkan,
        Ok(other) => panic!("YUNA_TEST_RENDERER={other}: expected gles or vulkan"),
    }
}

/// Has `yuna`, a command that starts `yuna --headless` or `yuna mcp`, draw with
/// [`test_renderer`]: its option, and for Vulkan its driver, the shell's lavapipe and no other, so
/// that no driver opens a GPU, with none of the machine's own Vulkan layers.
#[allow(
    dead_code,
    reason = "a test binary that starts no yuna only reads the renderer"
)]
pub fn draw_with_test_renderer(yuna: &mut Command) {
    if test_renderer() == RendererKind::Vulkan {
        let lavapipe = std::env::var("YUNA_LAVAPIPE_ICD")
            .unwrap_or_else(|_| panic!("YUNA_LAVAPIPE_ICD: run inside `nix develop`"));
        yuna.arg("--renderer=vulkan")
            .env("VK_DRIVER_FILES", lavapipe)
            .env("VK_LOADER_LAYERS_DISABLE", "~implicit~");
    }
}
