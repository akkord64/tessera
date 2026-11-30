use std::{fs, os::unix::fs::PermissionsExt, path::Path, time::Duration};
use tessera_ops::{hash_file, ConflictPolicy, Engine, JobKind, JobSpec, JobState};

fn write(p: &Path, bytes: &[u8]) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, bytes).unwrap();
}

#[test]
fn copy_tree_verified_with_xattrs() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("src");
    write(&src.join("a.txt"), b"hello");
    write(&src.join("sub/b.bin"), &vec![7u8; 9_000_000]);
    xattr::set(src.join("a.txt"), "user.tessera.test", b"tagged").unwrap();
    let dst = d.path().join("dst");
    fs::create_dir(&dst).unwrap();

    let e = Engine::new();
    let mut spec = JobSpec::new(JobKind::Copy, vec![src.clone()], Some(dst.clone()));
    spec.verify = true;
    let rep = e.submit(spec).wait();
    assert_eq!(rep.failures().count(), 0, "{rep:?}");
    for rel in ["a.txt", "sub/b.bin"] {
        assert_eq!(hash_file(&src.join(rel)).unwrap(), hash_file(&dst.join("src").join(rel)).unwrap());
    }
    let got = xattr::get(dst.join("src/a.txt"), "user.tessera.test").unwrap();
    assert_eq!(got.as_deref(), Some(&b"tagged"[..]));
}

#[test]
fn chunked_path_verifies_and_keeps_xattrs() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("big.bin");
    write(&src, &vec![42u8; 11_000_000]);
    xattr::set(&src, "user.tessera.test", b"kept").unwrap();
    let dst = d.path().join("out");
    fs::create_dir(&dst).unwrap();
    let mut spec = JobSpec::new(JobKind::Copy, vec![src.clone()], Some(dst.clone()));
    spec.verify = true;
    spec.allow_clone = false; // force the byte-copy path used across volumes
    let rep = Engine::new().submit(spec).wait();
    assert_eq!(rep.failures().count(), 0, "{rep:?}");
    assert_eq!(hash_file(&src).unwrap(), hash_file(&dst.join("big.bin")).unwrap());
    assert_eq!(xattr::get(dst.join("big.bin"), "user.tessera.test").unwrap().as_deref(), Some(&b"kept"[..]));
}

#[test]
fn small_file_fast_path_keeps_data_xattrs_and_mode_without_cloning_or_hashing() {
    // Unverified small files take a single copyfile(3) call; ISC-7's guarantees must hold there too.
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("small.txt");
    write(&src, b"small but important");
    xattr::set(&src, "user.tessera.test", b"tagged").unwrap();
    fs::set_permissions(&src, fs::Permissions::from_mode(0o640)).unwrap();
    let dst = d.path().join("out");
    fs::create_dir(&dst).unwrap();
    let mut spec = JobSpec::new(JobKind::Copy, vec![src.clone()], Some(dst.clone()));
    spec.allow_clone = false;
    spec.verify = false;
    let h = Engine::new().submit(spec);
    let rep = h.wait();
    assert_eq!(rep.failures().count(), 0, "{rep:?}");
    let out = dst.join("small.txt");
    assert_eq!(fs::read(&out).unwrap(), b"small but important");
    assert_eq!(xattr::get(&out, "user.tessera.test").unwrap().as_deref(), Some(&b"tagged"[..]));
    assert_eq!(fs::metadata(&out).unwrap().permissions().mode() & 0o777, 0o640);
    assert_eq!(h.progress().bytes_done, 19, "progress counts the bytes of a one-call copy");
}

#[test]
fn results_report_where_each_item_landed_even_after_a_conflict_rename() {
    let d = tempfile::tempdir().unwrap();
    let (src, dst) = (d.path().join("src"), d.path().join("dst"));
    write(&src.join("a.txt"), b"new a");
    write(&src.join("b.txt"), b"new b");
    write(&dst.join("a.txt"), b"existing a"); // forces a KeepBoth rename for a.txt only
    let spec = JobSpec::new(JobKind::Move, vec![src.join("a.txt"), src.join("b.txt")], Some(dst.clone()));
    let rep = Engine::new().submit(spec).wait();
    assert_eq!(rep.failures().count(), 0, "{rep:?}");
    let landed: Vec<_> = rep.results.iter().map(|r| r.dest.clone().expect("moved items report a destination")).collect();
    assert_eq!(landed[1], dst.join("b.txt"));
    assert_ne!(landed[0], dst.join("a.txt"), "the clashing name was changed");
    assert_eq!(fs::read(&landed[0]).unwrap(), b"new a", "the reported path really holds the moved file");
    assert_eq!(fs::read(dst.join("a.txt")).unwrap(), b"existing a", "the existing file was kept");

    // A skipped item and a delete report no destination.
    write(&src.join("c.txt"), b"c");
    write(&dst.join("c.txt"), b"existing c");
    let mut skip = JobSpec::new(JobKind::Copy, vec![src.join("c.txt")], Some(dst.clone()));
    skip.conflict = ConflictPolicy::Skip;
    assert_eq!(Engine::new().submit(skip).wait().results[0].dest, None);
    let del = JobSpec::new(JobKind::Delete, vec![dst.join("c.txt")], None);
    assert_eq!(Engine::new().submit(del).wait().results[0].dest, None);
}

#[test]
fn a_folder_cannot_be_copied_or_moved_into_itself() {
    let d = tempfile::tempdir().unwrap();
    let top = d.path().join("top");
    write(&top.join("a.txt"), b"a");
    write(&top.join("inner/b.txt"), b"b");
    for kind in [JobKind::Copy, JobKind::Move] {
        for dest in [top.clone(), top.join("inner")] {
            let rep = Engine::new().submit(JobSpec::new(kind, vec![top.clone()], Some(dest.clone()))).wait();
            assert_eq!(rep.failures().count(), 1, "{kind:?} into {} must fail", dest.display());
            assert!(rep.failures().next().unwrap().error.as_ref().unwrap().contains("into itself"));
        }
    }
    // Nothing was created or lost.
    assert_eq!(fs::read(top.join("a.txt")).unwrap(), b"a");
    assert_eq!(fs::read(top.join("inner/b.txt")).unwrap(), b"b");
    assert_eq!(fs::read_dir(&top).unwrap().count(), 2);
    assert_eq!(fs::read_dir(top.join("inner")).unwrap().count(), 1);
    // A sibling destination still works.
    let other = d.path().join("other");
    fs::create_dir(&other).unwrap();
    let rep = Engine::new().submit(JobSpec::new(JobKind::Copy, vec![top.clone()], Some(other.clone()))).wait();
    assert_eq!(rep.failures().count(), 0);
    assert_eq!(fs::read(other.join("top/inner/b.txt")).unwrap(), b"b");
}

#[test]
fn small_file_fast_path_never_deletes_an_existing_destination() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("f.txt");
    write(&src, b"new");
    let dst = d.path().join("out");
    fs::create_dir(&dst).unwrap();
    write(&dst.join("f.txt"), b"precious original");
    let mut spec = JobSpec::new(JobKind::Copy, vec![src.clone()], Some(dst.clone()));
    spec.allow_clone = false;
    spec.conflict = ConflictPolicy::Skip;
    let rep = Engine::new().submit(spec).wait();
    assert_eq!(rep.failures().count(), 0, "{rep:?}");
    assert_eq!(fs::read(dst.join("f.txt")).unwrap(), b"precious original", "Skip must leave the original alone");
}

#[test]
fn one_bad_file_does_not_abort_the_job() {
    let d = tempfile::tempdir().unwrap();
    let (good1, bad, good2) = (d.path().join("g1"), d.path().join("bad"), d.path().join("g2"));
    write(&good1, b"1");
    write(&bad, b"secret");
    write(&good2, b"2");
    fs::set_permissions(&bad, fs::Permissions::from_mode(0o000)).unwrap();
    let dst = d.path().join("out");
    fs::create_dir(&dst).unwrap();

    let e = Engine::new();
    let rep = e
        .submit(JobSpec::new(JobKind::Copy, vec![good1.clone(), bad.clone(), good2.clone()], Some(dst.clone())))
        .wait();
    fs::set_permissions(&bad, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(rep.results.len(), 3);
    assert_eq!(rep.failures().count(), 1, "{rep:?}");
    assert!(rep.failures().next().unwrap().path.ends_with("bad"));
    assert!(dst.join("g1").exists() && dst.join("g2").exists());
    assert!(!dst.join("bad").exists(), "no partial file left behind");
}

#[test]
fn pause_resume_cancel() {
    let d = tempfile::tempdir().unwrap();
    let dst = d.path().join("out");
    fs::create_dir(&dst).unwrap();
    let files: Vec<_> = (0..50)
        .map(|i| {
            let p = d.path().join(format!("f{i}"));
            write(&p, b"x");
            p
        })
        .collect();

    let e = Engine::new();
    let mut spec = JobSpec::new(JobKind::Copy, files.clone(), Some(dst.clone()));
    spec.start_paused = true;
    let h = e.submit(spec);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(h.progress().items_done, 0, "paused job must not progress");
    assert!(matches!(h.progress().state, JobState::Paused));
    h.resume();
    let rep = h.wait();
    assert_eq!(rep.results.len(), 50);
    assert_eq!(fs::read_dir(&dst).unwrap().count(), 50);

    // Cancel before it starts: nothing copies.
    let dst2 = d.path().join("out2");
    fs::create_dir(&dst2).unwrap();
    let mut spec = JobSpec::new(JobKind::Copy, files, Some(dst2.clone()));
    spec.start_paused = true;
    let h = e.submit(spec);
    h.cancel();
    let rep = h.wait();
    assert!(rep.cancelled);
    assert_eq!(fs::read_dir(&dst2).unwrap().count(), 0);
}

#[test]
fn conflict_policies() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("a.txt");
    write(&src, b"new");
    let dst = d.path().join("out");
    write(&dst.join("a.txt"), b"old");
    let e = Engine::new();
    let run = |p| {
        let mut s = JobSpec::new(JobKind::Copy, vec![src.clone()], Some(dst.clone()));
        s.conflict = p;
        e.submit(s).wait()
    };
    run(ConflictPolicy::Skip);
    assert_eq!(fs::read(dst.join("a.txt")).unwrap(), b"old");
    run(ConflictPolicy::KeepBoth);
    assert_eq!(fs::read(dst.join("a copy.txt")).unwrap(), b"new");
    run(ConflictPolicy::Replace);
    assert_eq!(fs::read(dst.join("a.txt")).unwrap(), b"new");
}

#[test]
fn move_and_delete() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("m.txt");
    write(&src, b"m");
    let dst = d.path().join("out");
    fs::create_dir(&dst).unwrap();
    let e = Engine::new();
    assert_eq!(e.submit(JobSpec::new(JobKind::Move, vec![src.clone()], Some(dst.clone()))).wait().failures().count(), 0);
    assert!(!src.exists() && dst.join("m.txt").exists());
    assert_eq!(e.submit(JobSpec::new(JobKind::Delete, vec![dst.join("m.txt")], None)).wait().failures().count(), 0);
    assert!(!dst.join("m.txt").exists());
}
