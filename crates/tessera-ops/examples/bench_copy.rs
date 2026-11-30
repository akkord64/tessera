//! ISC-8 benchmark: copy a mixed set (one large file, some medium, many small) with the job
//! engine's byte-copy path (APFS clone turned off, so it measures real data movement) and with
//! `cp -R`, alternating so neither benefits from running second. Prints MB/s and the ratio.
//!
//!   cargo run --release -p tessera-ops --example bench_copy [GiB-for-the-big-file] [rounds]
//!
//! Source and destinations live under $BENCH_DIR (default: the system temp dir), so they share a
//! volume. Both tools read a warm page cache after the first pass, so this compares write-side
//! throughput; it is not a cold-read test and not a measurement of Finder itself.
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};
use tessera_ops::{Engine, JobKind, JobSpec};

/// Cheap deterministic noise so files are not sparse or trivially compressible.
fn fill(buf: &mut [u8], seed: &mut u64) {
    for b in buf.iter_mut() {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *b = *seed as u8;
    }
}

fn write_file(path: &Path, len: usize, seed: &mut u64) {
    use std::io::Write;
    let mut f = fs::File::create(path).unwrap();
    let mut chunk = vec![0u8; 1 << 20];
    let mut left = len;
    while left > 0 {
        let n = left.min(chunk.len());
        fill(&mut chunk[..n], seed);
        f.write_all(&chunk[..n]).unwrap();
        left -= n;
    }
}

fn dir_size(p: &Path) -> u64 {
    let mut total = 0;
    for e in fs::read_dir(p).unwrap().flatten() {
        let md = e.metadata().unwrap();
        total += if md.is_dir() { dir_size(&e.path()) } else { md.len() };
    }
    total
}

fn main() {
    let big_gib: f64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(1.0);
    let rounds: usize = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(2);
    let base: PathBuf = std::env::var_os("BENCH_DIR").map(Into::into).unwrap_or_else(std::env::temp_dir);
    let root = base.join(format!("tessera-bench-copy-{}", std::process::id()));
    let src = root.join("set");
    fs::create_dir_all(src.join("medium")).unwrap();
    fs::create_dir_all(src.join("small")).unwrap();

    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    println!("building the source set under {} ...", root.display());
    write_file(&src.join("big.bin"), (big_gib * 1024.0 * 1024.0 * 1024.0) as usize, &mut seed);
    for i in 0..20 {
        write_file(&src.join(format!("medium/m{i:02}.bin")), 32 << 20, &mut seed);
    }
    for i in 0..2000 {
        write_file(&src.join(format!("small/s{i:04}.dat")), 64 << 10, &mut seed);
    }
    let bytes = dir_size(&src);
    let mb = bytes as f64 / 1e6;
    println!("source: {:.2} GB in 2021 files\n", mb / 1000.0);

    // An optional third argument copies only one part of the set, to find where time goes.
    let part = std::env::args().nth(3);
    let (src, bytes, mb) = match part.as_deref() {
        Some("big") => {
            let only = root.join("only");
            fs::create_dir_all(&only).unwrap();
            fs::rename(src.join("big.bin"), only.join("big.bin")).unwrap();
            let b = dir_size(&only);
            (only, b, b as f64 / 1e6)
        }
        Some(p @ ("medium" | "small")) => {
            let s = src.join(p);
            let b = dir_size(&s);
            (s, b, b as f64 / 1e6)
        }
        _ => (src, bytes, mb),
    };
    let leaf = src.file_name().unwrap().to_owned();
    println!("copying: {} ({:.2} GB)\n", src.display(), mb / 1000.0);

    let engine = Engine::new();
    let (mut cp_best, mut eng_best) = (f64::MAX, f64::MAX);
    for round in 1..=rounds {
        // cp -R
        let dest = root.join("out-cp");
        fs::create_dir_all(&dest).unwrap();
        let t = Instant::now();
        let ok = Command::new("/bin/cp").arg("-R").arg(&src).arg(&dest).status().unwrap().success();
        let cp = t.elapsed().as_secs_f64();
        assert!(ok, "cp failed");
        assert_eq!(dir_size(&dest.join(&leaf)), bytes, "cp copy is incomplete");
        fs::remove_dir_all(&dest).unwrap();

        // engine, byte copy
        let dest = root.join("out-engine");
        fs::create_dir_all(&dest).unwrap();
        let mut spec = JobSpec::new(JobKind::Copy, vec![src.clone()], Some(dest.clone()));
        spec.allow_clone = false;
        // VERIFY=1 turns on the engine's BLAKE3 re-read and then also compares every byte with
        // an independent `diff -rq`, so the time below includes both and is not a speed figure.
        let verify = std::env::var_os("VERIFY").is_some();
        spec.verify = verify;
        let t = Instant::now();
        let report = engine.submit(spec).wait();
        let eng = t.elapsed().as_secs_f64();
        assert_eq!(report.failures().count(), 0, "engine copy had failures");
        assert_eq!(dir_size(&dest.join(&leaf)), bytes, "engine copy is incomplete");
        if verify {
            let same = Command::new("/usr/bin/diff").arg("-rq").arg(&src).arg(dest.join(&leaf)).status().unwrap().success();
            assert!(same, "diff -rq found a difference between the source and the engine's copy");
            println!("verified: engine BLAKE3 pass clean and diff -rq found the copy byte-identical");
        }
        fs::remove_dir_all(&dest).unwrap();

        println!(
            "round {round}: cp {:.2}s ({:.0} MB/s)   engine {:.2}s ({:.0} MB/s)",
            cp,
            mb / cp,
            eng,
            mb / eng
        );
        cp_best = cp_best.min(cp);
        eng_best = eng_best.min(eng);
    }
    fs::remove_dir_all(&root).unwrap();
    let ratio = cp_best / eng_best;
    println!(
        "\nbest of {rounds}: cp {:.0} MB/s, engine {:.0} MB/s, engine is {:.0}% of cp's speed",
        mb / cp_best,
        mb / eng_best,
        ratio * 100.0
    );
    println!("ISC-8 asks for within 10% of Finder: engine >= 90% of the reference. Reference here is cp -R, not Finder.");
}
