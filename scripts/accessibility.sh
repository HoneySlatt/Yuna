#!/usr/bin/env bash
# Runs the accessibility job's stories (ADR-0192): Chromium's and egui's nodes clicked right, a
# wide Chromium page losing no reply, and the buses at rest with every toolkit on them and a
# stopped program, in Yuna through `yuna mcp` alone. They are `#[ignore]` in scripts/check.sh,
# whose shell has neither Chromium nor egui. In the shell that has them:
#
#   nix develop .#accessibility -c scripts/accessibility.sh [<folder>]
#
# CI runs it unchanged (.github/workflows/accessibility.yml). egui is uwui's hello world
# (`references/hello-world/egui`), built here with cargo from the source the flake pins
# (YUNA_UWUI_SOURCE), with its own Cargo.lock, into <folder>, `target/hello-egui` by default, and
# built again only when <folder>/hello-egui is missing: CI caches the folder. Building it fetches
# its crates, as Yuna's own build does on a machine that has not fetched them yet.
set -euo pipefail
cd "$(dirname "$0")/.."

for variable in YUNA_CHROMIUM YUNA_HELLO_EGUI_LIBS YUNA_UWUI_SOURCE; do
    if [ -z "${!variable:-}" ]; then
        echo "$variable is not set: run in \`nix develop .#accessibility\`" >&2
        exit 2
    fi
done

folder=${1:-target/hello-egui}
mkdir -p "$folder"
folder=$(cd "$folder" && pwd)
if [ ! -x "$folder/hello-egui" ]; then
    printf '\n==> egui, built from %s\n' "$YUNA_UWUI_SOURCE"
    # --locked refuses a build that would change its Cargo.lock: the versions uwui froze.
    CARGO_TARGET_DIR="$folder/target" cargo build --release --locked \
        --manifest-path "$YUNA_UWUI_SOURCE/references/hello-world/egui/Cargo.toml"
    cp "$folder/target/release/hello-egui" "$folder/hello-egui"
    # The program alone is kept: the build's folder is most of the cache's size.
    rm -rf "$folder/target"
fi

# `yuna-init`, the init of Yuna's seats, which `cargo test -p yuna` does not build.
printf '\n==> The stories\n'
cargo build --locked -p yuna-process --bin yuna-init
stories=(
    chromiums_button_is_clicked_right_on_wayland
    chromiums_button_is_clicked_right_on_x11
    chromiums_second_window_is_read_too
    egui_s_button_is_clicked_right
    a_wide_chromium_page_loses_no_reply
    yuna_and_the_buses_rest_with_chromium_egui_and_a_stopped_program
)
output=$(mktemp)
trap 'rm -f "$output"' EXIT
YUNA_HELLO_EGUI="$folder/hello-egui" cargo test --locked -p yuna --test mcp -- --ignored --exact \
    --test-threads=1 --nocapture "${stories[@]}" 2>&1 | tee "$output"
# A story renamed would leave its name matching nothing, and cargo would pass without it.
if ! grep -q "^test result: ok. ${#stories[@]} passed" "$output"; then
    echo "not every one of the ${#stories[@]} stories ran and passed" >&2
    exit 1
fi
