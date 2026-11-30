#!/bin/sh
# ISC-11: no crate other than tessera-ui and tessera-app may depend on GPUI.
# Spikes (spikes/*) are throwaway and exempt.
set -eu
bad=0
for pkg in $(cargo metadata --no-deps --format-version 1 | python3 -I -c '
import json,sys
for p in json.load(sys.stdin)["packages"]:
    if "/spikes/" not in p["manifest_path"]: print(p["name"])'); do
  case "$pkg" in tessera-ui|tessera-app) continue;; esac
  if cargo tree -p "$pkg" --prefix none 2>/dev/null | grep -qi '^gpui'; then
    echo "FAIL: $pkg depends on GPUI"; bad=1
  else
    echo "ok:   $pkg"
  fi
done
exit $bad
