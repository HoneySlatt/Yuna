#!/usr/bin/env bash
# Runs every fuzz target of fuzz/, each for as many seconds as asked, 60 by default:
#
#   nix develop .#fuzz -c scripts/fuzz.sh [seconds]
#
# CI runs it weekly (.github/workflows/fuzz.yml). A target starts from its seeds (fuzz/seeds/) and
# keeps what it finds of new under fuzz/target/, so that a second run goes on from the first. One
# that crashes stops the script: libFuzzer names the input's file, under fuzz/artifacts/, and prints
# it in base64. The input then joins the seeds, which `cargo test` runs, with the fix.
set -euo pipefail
cd "$(dirname "$0")/.."

: "${YUNA_FUZZ_SHELL:?run this script inside the fuzz shell: nix develop .#fuzz -c scripts/fuzz.sh}"
seconds="${1:-60}"

# On a line of its own: a failure inside the loop's words would pass for no target.
targets="$(cargo fuzz list)"
: "${targets:?fuzz/ has no target}"
for target in $targets; do
    printf '\n==> %s, %s s\n' "$target" "$seconds"
    found="fuzz/target/corpus/$target"
    mkdir -p "$found"
    sanitizer=""
    case "$target" in
    # An input is 48 steps of 3 bytes on a whole Yuna, which starts in about a tenth of a second:
    # four at once. With `-fork`, libFuzzer only counts the inputs past the limits, unless told not
    # to ignore them. Mesa keeps memory of its own for as long as its process runs, which the leak
    # detector would take for Yuna's.
    input)
        limits=(-max_len=144 -timeout=20 -rss_limit_mb=2048 -fork=4)
        limits+=(-ignore_timeouts=0 -ignore_ooms=0)
        sanitizer="detect_leaks=0"
        ;;
    # 8 KiB: longer than any message Yuna reads of a toolkit but a long list, which says nothing
    # more. 2 s and 1 GiB: a message takes microseconds, and its size bounds its memory.
    *) limits=(-max_len=8192 -timeout=2 -rss_limit_mb=1024) ;;
    esac
    ASAN_OPTIONS="$sanitizer" cargo fuzz run "$target" "$found" "fuzz/seeds/$target" -- \
        -max_total_time="$seconds" -print_final_stats=1 "${limits[@]}"
done
