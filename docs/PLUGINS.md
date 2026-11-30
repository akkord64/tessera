# Plugin layer: decision

**Decision (2026-11-29): WASM for plugins, hosted in-process, with a fuel budget and a wall-clock
deadline. Lua is not adopted.** Small user scripts are already covered by custom actions (shell
commands with safe placeholders, shipped in M7), so the plugin layer only has to serve real
extensions, where containment matters more than ease of writing.

The decision rests on two runnable spikes, `spikes/plugin-lua` (mlua, Lua 5.4) and
`spikes/plugin-wasm` (wasmi, a pure-Rust WebAssembly interpreter). Run them yourself:

```
cargo test -p plugin-lua && cargo run --release -p plugin-lua
cargo test -p plugin-wasm && cargo run --release -p plugin-wasm
```

## What was measured (M4 Mac, release builds, this session)

| | Lua 5.4 (mlua, vendored) | WASM (wasmi 2.0) |
|---|---|---|
| Startup: runtime + load + first call | 70 to 250 µs | 175 µs to 1.6 ms (includes parsing WAT text) |
| Trivial call, 1,000,000 times | 30 ns each | 47 to 50 ns each |
| `fib(22)` (compute) | 1.27 ms | 0.40 ms (about 3x faster) |
| Release binary of the spike | 0.98 MB | 4.20 MB |
| Release build time (warm cache) | about 5 s | about 9 s |
| Hostile-plugin tests | 10 (after fixes) | 7 |

Speed does not separate them: both start in well under 2 ms and call in tens of nanoseconds. Lua
is a little cheaper per trivial call and much smaller; WASM is faster on real computation.

## What decided it: containment

A file manager plugin runs next to the user's files. The questions are what it can touch, and
whether a stuck or malicious one can be stopped.

**WASM: nothing is ambient.** A module can only call functions the host imports for it. A module
that asks for a file read, a socket, or WASI `path_open` fails to instantiate, before any of its
code runs (tested for five requests). A trap, such as running out of fuel, cannot be caught by the
guest: there is no `pcall` to wrap, so the stop always reaches the host. Memory is capped by the
host (16 MiB in the spike; growth past it fails and the runaway loop is then stopped by fuel).

**Lua: containment had to be built, and two escapes appeared while building it.**

1. The base library ships `dofile`, `loadfile` and `load`, which had to be removed by hand (along
   with `io`, `os`, `package`, `debug`).
2. **`pcall` swallowed the stop.** The instruction-budget hook stops a plugin by raising an error,
   and `pcall` catches errors, so `while true do pcall(function() while true do end end) end` loops
   forever. The first version of this spike hung a test run for seven minutes on exactly this.
   Fix: remove `pcall` and `xpcall` and give plugins a host `try` that never catches a stop.
3. **`local x <close> = ...` (Lua 5.4) outlived the stop.** A looping `__close` handler ran during
   unwinding and also hung. There is no standard switch to disable the syntax; the fix was to
   refuse plugin source containing the word `close`, a blunt rule that fails closed.

Both are fixed and tested, but the pattern is the point: in-process Lua is contained by removing
features and scanning source, an arms race against every feature of the language and every future
Lua version. WASM is contained by construction.

## What still needs care with WASM (found by testing)

- **Fuel is not time.** Fuel counts instructions. A loop of host-heavy operations (failing
  `memory.grow`, about 200 ns each) used only a few fuel per iteration, so a 50 M-fuel budget took
  **10 seconds** of wall time to run out (memory was correctly capped at exactly 16 MiB the whole
  time). The host must use a small fuel budget per slice (2 M ran out in about 0.4 s) and check a
  wall-clock deadline between slices, refuelling honest plugins. wasmi supports resuming a call
  after fuel runs out; slicing is designed but not built or tested in the spike.
- **Authoring costs a compile step.** A plugin is a `.wasm` built from Rust, AssemblyScript, Zig
  or C, not a text file. That is the real price compared to Lua, and it is why one-off scripts stay
  as custom actions.
- **Size.** About 3 MB more binary than Lua.

## Not decided here (and not verified)

- The host API: which functions plugins may import (list a folder, read selection, show a result)
  and the permission model for granting them. The spike has a single `log` import.
- Component Model and WIT interfaces versus raw imports; packaging and signing of plugins.
- wasmtime (a JIT, faster, much larger, with built-in epoch interruption for wall-clock limits)
  was not measured. If wasmi's speed or slicing proves limiting, it is the next candidate.
- Running a plugin in a separate process, which would add a kill switch for anything in-process
  can miss, at the cost of IPC. Worth revisiting if plugins ever handle untrusted third-party code.
- How plugin authors will find this ergonomic. Nobody has written a real plugin yet.
