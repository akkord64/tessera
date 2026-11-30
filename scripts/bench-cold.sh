#!/bin/sh
# ISC-2 probe: does a 100,000-entry folder list (and sort) in under 300 ms from a COLD cache?
#
#   scripts/bench-cold.sh [entry-count]
#
# Creates the folder, drops the disk cache with `sudo purge` (asks for your password; nothing else
# uses sudo), then times the listing. The result is only a cold measurement if purge ran.
# SKIP_PURGE=1 skips the purge to test the script itself; the number is then WARM and not ISC-2
# evidence, and the script says so.
set -eu
cd "$(dirname "$0")/.."
N="${1:-100000}"

cargo build --release -q -p tessera-fs --example bench_list
BIN=target/release/examples/bench_list

echo "creating $N empty files..."
KEEP=1 "$BIN" "$N" >/dev/null   # builds the folder and leaves it in place

if [ "${SKIP_PURGE:-}" = "1" ]; then
  echo "SKIP_PURGE=1: NOT purging. The next number is WARM, not cold."
else
  echo "dropping the disk cache (sudo purge)..."
  sudo purge
fi

echo "measuring (the folder is removed afterwards):"
"$BIN" "$N"
echo "ISC-2 target: total under 300ms. Write the cold number into ISA.md only if purge ran."
