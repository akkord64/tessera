//! Plugin-layer spike, WASM side (wasmi, a pure-Rust interpreter): the same questions as the Lua
//! spike. Can a plugin touch the machine? Can it be stopped? What does it cost?
//!
//!   cargo run --release -p plugin-wasm       (prints the measurements)
//!   cargo test -p plugin-wasm                (the safety checks)
//!
//! Plugins here are WAT text so the spike needs no compiler toolchain for the guest language; a
//! real plugin author would compile Rust, Zig, C or AssemblyScript to the same `.wasm`.
use std::time::Instant;
use wasmi::{Config, Engine, Instance, Linker, Module, Store, StoreLimits, StoreLimitsBuilder};

/// Fuel a call may spend; roughly one unit per simple instruction.
pub const FUEL: u64 = 50_000_000;
/// Memory a plugin may hold.
pub const MEMORY_LIMIT: usize = 16 * 1024 * 1024;

pub struct Host {
    limits: StoreLimits,
    pub logged: Vec<i32>,
}

pub const PLUGIN: &str = r#"
(module
  (import "env" "log" (func $log (param i32)))
  (memory (export "memory") 1)
  (func (export "add") (param i32 i32) (result i32)
    local.get 0 local.get 1 i32.add)
  (func $fib (export "fib") (param i32) (result i32)
    local.get 0 i32.const 2 i32.lt_s
    if (result i32) local.get 0
    else
      local.get 0 i32.const 1 i32.sub call $fib
      local.get 0 i32.const 2 i32.sub call $fib
      i32.add
    end)
  (func (export "say") (param i32) local.get 0 call $log)
  (func (export "spin") (loop $l (br $l)))
  (func (export "grow") (loop $l (drop (memory.grow (i32.const 1))) (br $l)))
  (func $deep (export "deep") (result i32) call $deep i32.const 1 i32.add))
"#;

pub fn engine() -> Engine {
    let mut cfg = Config::default();
    cfg.consume_fuel(true);
    Engine::new(&cfg)
}

/// Compiles and instantiates a plugin with the host's one allowed import (`env.log`). Anything
/// else the module asks for is refused at instantiation: there is no ambient access to refuse.
pub fn load(engine: &Engine, wat: &str) -> Result<(Store<Host>, Instance), String> {
    let wasm = wat::parse_str(wat).map_err(|e| e.to_string())?;
    let module = Module::new(engine, &wasm[..]).map_err(|e| e.to_string())?;
    let mut store = Store::new(
        engine,
        Host { limits: StoreLimitsBuilder::new().memory_size(MEMORY_LIMIT).build(), logged: vec![] },
    );
    store.limiter(|h| &mut h.limits);
    let mut linker = <Linker<Host>>::new(engine);
    linker.func_wrap("env", "log", |mut caller: wasmi::Caller<'_, Host>, v: i32| caller.data_mut().logged.push(v)).map_err(|e| e.to_string())?;
    let instance = linker.instantiate_and_start(&mut store, &module).map_err(|e| e.to_string())?;
    store.set_fuel(FUEL).map_err(|e| e.to_string())?;
    Ok((store, instance))
}

fn main() {
    let t = Instant::now();
    let engine = engine();
    let (mut store, inst) = load(&engine, PLUGIN).unwrap();
    let add = inst.get_typed_func::<(i32, i32), i32>(&store, "add").unwrap();
    let first = add.call(&mut store, (2, 3)).unwrap();
    println!("wasm: startup (engine + parse WAT + compile + instantiate + first call): {:?} -> {first}", t.elapsed());

    let t = Instant::now();
    let mut sum = 0i64;
    for i in 0..1_000_000i32 {
        store.set_fuel(FUEL).unwrap();
        sum += i64::from(add.call(&mut store, (i, 1)).unwrap());
    }
    println!("wasm: 1,000,000 trivial calls: {:?} total, {:?} per call (checksum {sum})", t.elapsed(), t.elapsed() / 1_000_000);

    let fib = inst.get_typed_func::<i32, i32>(&store, "fib").unwrap();
    store.set_fuel(FUEL).unwrap();
    let t = Instant::now();
    let r = fib.call(&mut store, 22);
    let used = FUEL - store.get_fuel().unwrap();
    println!("wasm: fib(22) in {:?} -> {r:?} (fuel used: {used} of {FUEL})", t.elapsed());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn plugin() -> (Store<Host>, Instance) {
        load(&engine(), PLUGIN).unwrap()
    }

    #[test]
    fn honest_plugins_work_and_may_call_the_one_import_they_were_given() {
        let (mut store, inst) = plugin();
        let add = inst.get_typed_func::<(i32, i32), i32>(&store, "add").unwrap();
        assert_eq!(add.call(&mut store, (2, 3)).unwrap(), 5);
        let fib = inst.get_typed_func::<i32, i32>(&store, "fib").unwrap();
        assert_eq!(fib.call(&mut store, 20).unwrap(), 6765, "real computation fits in the fuel");
        let say = inst.get_typed_func::<i32, ()>(&store, "say").unwrap();
        say.call(&mut store, 42).unwrap();
        assert_eq!(store.data().logged, [42], "the host function ran and saw the value");
    }

    #[test]
    fn a_plugin_that_asks_for_anything_the_host_did_not_grant_is_refused_before_it_runs() {
        for (what, wat) in [
            ("a file read", r#"(module (import "env" "read_file" (func (param i32) (result i32))))"#),
            ("WASI file open", r#"(module (import "wasi_snapshot_preview1" "path_open" (func (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32))))"#),
            ("WASI process exit", r#"(module (import "wasi_snapshot_preview1" "proc_exit" (func (param i32))))"#),
            ("a socket", r#"(module (import "env" "connect" (func (param i32 i32) (result i32))))"#),
            ("a different log signature", r#"(module (import "env" "log" (func (param i64))))"#),
        ] {
            let r = load(&engine(), wat);
            assert!(r.is_err(), "{what} must be refused at instantiation, but loaded");
        }
    }

    /// Runs `export` on its own thread with a wall-clock limit, so a failure to stop fails the
    /// test in seconds instead of hanging the run.
    fn must_stop(export: &'static str) -> String {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut store, inst) = plugin();
            // A hostile budget: fuel counts instructions, not time. A loop of host calls (such as
            // failing `memory.grow`) costs ~200 ns per few fuel, so 50 M fuel took 10 s of wall
            // time in the first run of this test. A tight fuel budget keeps the stop prompt; a
            // real host should also slice execution and check a wall-clock deadline between slices.
            store.set_fuel(2_000_000).unwrap();
            let f = inst.get_typed_func::<(), ()>(&store, export);
            let r = match f {
                Ok(f) => f.call(&mut store, ()).map_err(|e| e.to_string()),
                // `deep` returns a value; call it through the untyped path.
                Err(_) => inst.get_typed_func::<(), i32>(&store, export).unwrap().call(&mut store, ()).map(|_| ()).map_err(|e| e.to_string()),
            };
            let mem = inst.get_memory(&store, "memory").map(|m| m.data_size(&store)).unwrap_or(0);
            let _ = tx.send((r, mem));
        });
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok((Err(msg), mem)) => {
                assert!(mem <= MEMORY_LIMIT, "memory grew to {mem} bytes");
                msg
            }
            Ok((Ok(()), _)) => panic!("{export} returned normally; it should have been stopped"),
            Err(_) => panic!("HUNG: {export} was not stopped within 10 seconds"),
        }
    }

    #[test]
    fn a_runaway_loop_runs_out_of_fuel_and_the_guest_cannot_catch_that() {
        let msg = must_stop("spin");
        assert!(msg.to_lowercase().contains("fuel"), "{msg}");
    }

    #[test]
    fn a_memory_bomb_is_capped_and_then_stopped() {
        // `grow` calls memory.grow forever; the host's limit makes growth fail past 16 MiB, and the
        // loop it is stuck in is stopped by fuel. Memory never exceeds the ceiling.
        let msg = must_stop("grow");
        assert!(msg.to_lowercase().contains("fuel"), "{msg}");
    }

    #[test]
    fn unbounded_recursion_is_a_trap_not_a_host_crash() {
        let msg = must_stop("deep");
        let m = msg.to_lowercase();
        assert!(m.contains("stack") || m.contains("fuel") || m.contains("recursion") || m.contains("call"), "{msg}");
    }

    #[test]
    fn plugins_are_isolated_by_separate_stores() {
        let engine = engine();
        let (mut a, ia) = load(&engine, PLUGIN).unwrap();
        let (mut b, ib) = load(&engine, PLUGIN).unwrap();
        let say_a = ia.get_typed_func::<i32, ()>(&a, "say").unwrap();
        say_a.call(&mut a, 1).unwrap();
        let say_b = ib.get_typed_func::<i32, ()>(&b, "say").unwrap();
        say_b.call(&mut b, 2).unwrap();
        assert_eq!((a.data().logged.clone(), b.data().logged.clone()), (vec![1], vec![2]));
    }

    #[test]
    fn fuel_is_per_call_and_restorable_so_honest_plugins_keep_working_after_a_stop() {
        let (mut store, inst) = plugin();
        let spin = inst.get_typed_func::<(), ()>(&store, "spin").unwrap();
        assert!(spin.call(&mut store, ()).is_err());
        store.set_fuel(FUEL).unwrap();
        let add = inst.get_typed_func::<(i32, i32), i32>(&store, "add").unwrap();
        assert_eq!(add.call(&mut store, (1, 1)).unwrap(), 2, "the plugin is usable again after being stopped");
    }
}
