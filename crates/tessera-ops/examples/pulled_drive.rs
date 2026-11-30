//! ISC-8 failure check: pull a drive in the middle of a copy. Makes a small disk image, mounts
//! it, starts a copy onto it, force-detaches it after a moment (what yanking a USB drive does to
//! the process), and reports what the engine did. Passes when the job ends on its own (no hang,
//! no panic), reports failures instead of success, and a second job to a healthy folder still
//! copies. Usage: pulled_drive [work-dir]
use std::{fs, path::PathBuf, process::Command, time::{Duration, Instant}};
use tessera_ops::{Engine, JobKind, JobSpec};

fn sh(args: &[&str]) -> (bool, String) {
    let o = Command::new(args[0]).args(&args[1..]).output().unwrap();
    (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))
}

fn main() {
    let base: PathBuf = std::env::args().nth(1).map(Into::into).unwrap_or_else(std::env::temp_dir);
    let root = base.join(format!("tessera-pull-{}", std::process::id()));
    let src = root.join("src");
    fs::create_dir_all(&src).unwrap();
    // 60 files of 100 MB (6 GB) onto a 20 GB image, so the disk never fills: any failure is the pull.
    let blob = vec![0x5au8; 100_000_000];
    for i in 0..60 {
        fs::write(src.join(format!("f{i:02}.bin")), &blob).unwrap();
    }
    let img = root.join("pull.sparseimage");
    let (ok, out) = sh(&["hdiutil", "create", "-size", "20g", "-type", "SPARSE", "-fs", "APFS", "-volname", "TESSPULL", "-ov", img.to_str().unwrap()]);
    assert!(ok, "hdiutil create: {out}");
    let (ok, out) = sh(&["hdiutil", "attach", "-nobrowse", img.to_str().unwrap()]);
    assert!(ok, "hdiutil attach: {out}");
    let mount = PathBuf::from("/Volumes/TESSPULL");
    assert!(mount.exists(), "image did not mount: {out}");

    let engine = Engine::new();
    let mut spec = JobSpec::new(JobKind::Copy, vec![src.clone()], Some(mount.clone()));
    spec.allow_clone = false;
    let started = Instant::now();
    let handle = engine.submit(spec);
    std::thread::sleep(Duration::from_millis(1500));
    let (pulled, out) = sh(&["hdiutil", "detach", "-force", mount.to_str().unwrap()]);
    println!("pulled the drive at {:?}: {} {}", started.elapsed(), pulled, out.trim());
    let report = handle.wait();
    let ended = started.elapsed();
    let failed = report.failures().count();
    for f in report.failures().take(3) {
        println!("  failure: {f:?}");
    }
    println!("job ended on its own after {ended:?}; failed items: {failed}");

    // A healthy destination afterwards still works: the engine is not left broken.
    let good = root.join("good");
    fs::create_dir_all(&good).unwrap();
    let r2 = engine.submit(JobSpec::new(JobKind::Copy, vec![src.join("f00.bin")], Some(good.clone()))).wait();
    let intact = fs::read(good.join("f00.bin")).map(|b| b == blob).unwrap_or(false);
    println!("follow-up copy to a healthy folder: failures {}, intact {intact}", r2.failures().count());

    let _ = fs::remove_dir_all(&root);
    assert!(pulled, "could not detach the image");
    assert!(failed > 0, "the engine reported success for a copy whose drive was pulled");
    assert!(ended < Duration::from_secs(60), "the job hung");
    assert!(intact && r2.failures().count() == 0, "the engine was left broken after the failure");
    println!("PASS: pulled drive failed cleanly");
}
