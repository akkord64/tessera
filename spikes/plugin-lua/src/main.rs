//! Plugin-layer spike, Lua side: can an embedded Lua run user plugins safely and cheaply?
//!
//! Safety needs for a file manager plugin: no filesystem or process access except through
//! functions the host hands over, a plugin stuck in a loop must be stoppable, and a plugin that
//! allocates without end must hit a ceiling. Speed needs: negligible startup and per-call cost.
//!
//!   cargo run --release -p plugin-lua        (prints the measurements)
//!   cargo test -p plugin-lua                 (the safety checks)
use mlua::{HookTriggers, Lua, LuaOptions, StdLib, VmState};
use std::{
    cell::Cell,
    rc::Rc,
    time::Instant,
};

/// Instructions a call may run before it is stopped.
pub const INSTRUCTION_BUDGET: u32 = 5_000_000;
/// Memory a plugin may hold.
pub const MEMORY_LIMIT: usize = 16 * 1024 * 1024;

/// A Lua state with only pure libraries (string, table, math, utf8), the dangerous base
/// functions removed, a memory ceiling, and an instruction budget per call.
pub fn sandbox() -> mlua::Result<(Lua, Rc<Cell<u32>>)> {
    let lua = Lua::new_with(StdLib::STRING | StdLib::TABLE | StdLib::MATH | StdLib::UTF8, LuaOptions::new())?;
    // The base library is always present and includes file loaders; take them away.
    let g = lua.globals();
    // `pcall` and `xpcall` are removed too: they would let a plugin catch the error that stops
    // it and carry on, so a loop wrapped in pcall could never be stopped. Plugins get `try`
    // instead, which catches ordinary errors but always lets a stop signal through.
    for name in ["dofile", "loadfile", "load", "require", "package", "io", "os", "debug", "collectgarbage", "pcall", "xpcall"] {
        g.set(name, mlua::Value::Nil)?;
    }
    let try_fn = lua.create_function(|_, (f, args): (mlua::Function, mlua::MultiValue)| {
        match f.call::<mlua::MultiValue>(args) {
            Ok(v) => {
                let mut out = mlua::MultiValue::new();
                out.push_back(mlua::Value::Boolean(true));
                out.extend(v);
                Ok(out)
            }
            // A budget or memory stop is never swallowed.
            Err(e) if is_stop(&e) => Err(e),
            Err(e) => {
                let mut out = mlua::MultiValue::new();
                out.push_back(mlua::Value::Boolean(false));
                out.push_back(mlua::Value::Nil);
                let _ = e; // the message is not needed by the spike
                Ok(out)
            }
        }
    })?;
    g.set("try", try_fn)?;
    lua.set_memory_limit(MEMORY_LIMIT)?;

    // Count instructions in blocks of 1000 and stop the call when the budget is spent.
    let used = Rc::new(Cell::new(0u32));
    let u = used.clone();
    lua.set_hook(HookTriggers::new().every_nth_instruction(1000), move |_lua, _dbg| {
        let n = u.get().saturating_add(1000);
        u.set(n);
        if n > INSTRUCTION_BUDGET {
            Err(mlua::Error::runtime("plugin exceeded its instruction budget"))
        } else {
            Ok(VmState::Continue)
        }
    })?;
    Ok((lua, used))
}

/// Lua 5.4's `local x <close> = v` runs a handler while the plugin is being unwound after a stop,
/// and a loop in that handler is another way to outlive it. There is no standard-library switch
/// to turn the syntax off, so plugin source is refused if the word `close` appears at all: a
/// blunt rule that fails closed (a plugin using an identifier called close must rename it), and
/// it sees through comments and spacing tricks because it does not try to parse.
pub fn check_source(src: &str) -> Result<(), String> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let bytes: Vec<char> = src.chars().collect();
    let pat: Vec<char> = "close".chars().collect();
    for i in 0..bytes.len().saturating_sub(pat.len() - 1) {
        if bytes[i..i + pat.len()] == pat[..]
            && (i == 0 || !is_word(bytes[i - 1]))
            && bytes.get(i + pat.len()).is_none_or(|c| !is_word(*c))
        {
            return Err("plugin source may not use the word `close` (to-be-closed variables can outlive a stop)".into());
        }
    }
    Ok(())
}

/// Loads plugin source into a sandbox after checking it.
pub fn load_plugin(lua: &Lua, src: &str) -> Result<(), String> {
    check_source(src)?;
    lua.load(src).exec().map_err(|e| e.to_string())
}

/// Whether an error is the host stopping a plugin (budget or memory), as opposed to the
/// plugin's own mistake.
fn is_stop(e: &mlua::Error) -> bool {
    matches!(e, mlua::Error::MemoryError(_)) || format!("{e}").contains("instruction budget")
}

/// Calls a global function by name, resetting the instruction budget first.
pub fn call(lua: &Lua, used: &Cell<u32>, name: &str, arg: &str) -> mlua::Result<String> {
    used.set(0);
    let f: mlua::Function = lua.globals().get(name)?;
    f.call::<String>(arg)
}

pub const PLUGIN: &str = r#"
function suggest(name) return (name:gsub("%s+", "_"):lower()) end
function add(a, b) return a + b end
function fib(n) if n < 2 then return n end return fib(n-1) + fib(n-2) end
"#;

fn main() {
    // Startup: build a sandbox, load a plugin, make the first call.
    let t = Instant::now();
    let (lua, used) = sandbox().unwrap();
    lua.load(PLUGIN).exec().unwrap();
    let first = call(&lua, &used, "suggest", "My Holiday Photos").unwrap();
    let startup = t.elapsed();
    println!("lua: startup (new state + sandbox + load + first call): {startup:?}  -> {first}");

    // Per-call cost: a trivial call, a million times.
    let add: mlua::Function = lua.globals().get("add").unwrap();
    let t = Instant::now();
    let mut sum = 0i64;
    for i in 0..1_000_000i64 {
        used.set(0);
        sum += add.call::<i64>((i, 1)).unwrap();
    }
    let per = t.elapsed() / 1_000_000;
    println!("lua: 1,000,000 trivial calls: {:?} total, {per:?} per call (checksum {sum})", t.elapsed());

    // Compute-heavy: fib(27) is ~400k calls; the instruction budget must allow honest work.
    let fib: mlua::Function = lua.globals().get("fib").unwrap();
    let t = Instant::now();
    used.set(0);
    let r = fib.call::<i64>(22);
    println!("lua: fib(22) in {:?} -> {r:?} (budget used: {} of {INSTRUCTION_BUDGET})", t.elapsed(), used.get());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn run(src: &str) -> mlua::Result<mlua::Value> {
        let (lua, _used) = sandbox().unwrap();
        lua.load(src).eval()
    }

    #[test]
    fn honest_plugins_work() {
        let (lua, used) = sandbox().unwrap();
        lua.load(PLUGIN).exec().unwrap();
        assert_eq!(call(&lua, &used, "suggest", "My  Holiday Photos").unwrap(), "my_holiday_photos");
        let add: mlua::Function = lua.globals().get("add").unwrap();
        assert_eq!(add.call::<i64>((2, 3)).unwrap(), 5);
        used.set(0);
        let fib: mlua::Function = lua.globals().get("fib").unwrap();
        assert_eq!(fib.call::<i64>(20).unwrap(), 6765, "real computation fits in the budget");
    }

    #[test]
    fn a_plugin_cannot_reach_the_filesystem_the_shell_or_other_code() {
        for (what, src) in [
            ("io.open", "return io.open('/etc/passwd')"),
            ("os.execute", "return os.execute('touch /tmp/plugin-lua-pwned')"),
            ("os.getenv", "return os.getenv('HOME')"),
            ("dofile", "return dofile('/etc/passwd')"),
            ("loadfile", "return loadfile('/etc/passwd')"),
            ("load", "return load('return 1')()"),
            ("require", "return require('os')"),
            ("package", "return package.loadlib('x','y')"),
            ("debug", "return debug.getinfo(1)"),
        ] {
            let r = run(src);
            assert!(r.is_err(), "{what} must not be reachable, but returned {r:?}");
        }
        assert!(!std::path::Path::new("/tmp/plugin-lua-pwned").exists());
    }

    #[test]
    fn the_standard_string_table_math_libraries_still_work() {
        let v: String = {
            let (lua, _) = sandbox().unwrap();
            lua.load("return string.rep('ab', 3) .. table.concat({1,2,3}, '-') .. math.floor(2.7) .. utf8.char(233)").eval().unwrap()
        };
        assert_eq!(v, "abababab1-2-32é".replace("abababab", "ababab"));
    }

    #[test]
    fn a_runaway_loop_is_stopped_by_the_instruction_budget() {
        let (lua, used) = sandbox().unwrap();
        lua.load("function spin() while true do end end").exec().unwrap();
        let started = Instant::now();
        used.set(0);
        let f: mlua::Function = lua.globals().get("spin").unwrap();
        let r = f.call::<()>(());
        assert!(r.is_err() && format!("{r:?}").contains("instruction budget"), "{r:?}");
        assert!(started.elapsed() < Duration::from_secs(5), "must stop promptly, took {:?}", started.elapsed());
    }

    /// Runs a hostile script on its own thread with a wall-clock limit, so a failure to stop it
    /// fails the test in seconds instead of hanging the whole run. (The first version of this spike
    /// did hang here for seven minutes: a `pcall` loop swallowed the stop signal forever.)
    fn must_stop(src: &'static str) -> Result<(), String> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (lua, used) = sandbox().unwrap();
            if let Err(e) = load_plugin(&lua, src) {
                let _ = tx.send(Err(e)); // refused at load: the plugin never runs
                return;
            }
            used.set(0);
            let f: mlua::Function = lua.globals().get("spin").unwrap();
            let r = f.call::<()>(());
            let _ = tx.send(r.map_err(|e| e.to_string()));
        });
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Err(msg)) => Err(msg),
            Ok(Ok(())) => Ok(()),
            Err(_) => panic!("HUNG: the plugin was not stopped within 10 seconds: {src}"),
        }
    }

    #[test]
    fn pcall_and_xpcall_do_not_exist_so_a_plugin_cannot_swallow_its_own_stop() {
        for src in ["return pcall(function() end)", "return xpcall(function() end, print)"] {
            assert!(run(src).is_err(), "{src} must not be callable");
        }
    }

    #[test]
    fn a_loop_wrapped_in_the_hosts_try_is_still_stopped() {
        // The very attack that hung the first version: catch the error and loop again.
        let r = must_stop("function spin() while true do try(function() while true do end end) end end");
        assert!(r.is_err() && r.unwrap_err().contains("instruction budget"), "the stop must reach the host");
    }

    #[test]
    fn try_still_catches_a_plugins_ordinary_errors() {
        let (lua, used) = sandbox().unwrap();
        lua.load("function safe() local ok = try(function() error('boom') end) return tostring(ok) end").exec().unwrap();
        assert_eq!(call(&lua, &used, "safe", "").unwrap(), "false", "a normal error is catchable");
        lua.load("function good() local ok, v = try(function() return 7 end) return tostring(ok) .. v end").exec().unwrap();
        assert_eq!(call(&lua, &used, "good", "").unwrap(), "true7", "and a success passes its values through");
    }

    #[test]
    fn other_ways_a_plugin_might_catch_or_outlive_the_stop_do_not_work() {
        // A to-be-closed variable runs a handler during unwinding; a loop there outlived the
        // budget in the first version (it hung), so such source is now refused before it runs.
        let r = must_stop(
            "function spin() local x <close> = setmetatable({}, {__close = function() while true do end end}) while true do end end",
        );
        assert!(r.unwrap_err().contains("close"), "refused at load, never run");
        // Obfuscation does not help: the check does not parse, it looks for the word.
        for src in [
            "local x < close > = nil",
            "local x <--[[hide]]close> = nil",
            "local x <\n--[==[ multi\nline ]==] close\n> = nil",
            "local s = '--'; local x <close> = nil",
        ] {
            assert!(check_source(src).is_err(), "{src:?} slipped through");
        }
        // And honest code that merely contains similar words is fine.
        for src in ["local closest = 1", "local enclosed = 2", "local x = 'x'", "function f() end"] {
            assert!(check_source(src).is_ok(), "{src:?} was refused");
        }
        // A metamethod loop.
        let r = must_stop("function spin() local t = setmetatable({}, {__index = function(t, k) while true do end end}) return t.x end");
        assert!(r.is_err(), "a loop in a metamethod is stopped too");
        // Deep recursion hits Lua's own limits instead of crashing the host.
        let r = must_stop("function spin() local function f() return 1 + f() end return f() end");
        assert!(r.is_err(), "unbounded recursion is an error, not a host crash");
        // A coroutine library is not loaded, so there is no resume to catch errors with.
        assert!(run("return coroutine.create(function() end)").is_err());
    }

    #[test]
    fn a_memory_bomb_hits_the_ceiling() {
        let (lua, _used) = sandbox().unwrap();
        let r: mlua::Result<()> = lua.load("local t = {} for i = 1, 1e6 do t[#t+1] = string.rep('x', 1000000) end").exec();
        assert!(r.is_err(), "unbounded allocation must fail: {r:?}");
        assert!(format!("{r:?}").to_lowercase().contains("memory"), "{r:?}");
        assert!(lua.used_memory() <= MEMORY_LIMIT + 1024 * 1024, "used {} bytes", lua.used_memory());
    }

    #[test]
    fn plugins_are_isolated_from_each_other_by_separate_states() {
        let (a, _) = sandbox().unwrap();
        let (b, _) = sandbox().unwrap();
        a.load("secret = 42").exec().unwrap();
        let seen: mlua::Value = b.load("return secret").eval().unwrap();
        assert!(matches!(seen, mlua::Value::Nil), "one plugin's globals must not appear in another");
    }
}
