#!/bin/sh
# What CI runs: the dependency boundary, the whole test suite, then the copy benchmark's
# correctness mode is left to scripts/bench-cold.sh (needs sudo purge, so not unattended).
set -eu
cd "$(dirname "$0")/.."
sh scripts/check-gpui-deps.sh
cargo test --workspace
cargo test --release -p tessera-fs --test perf -- --ignored
cargo build --release -p tessera-app
