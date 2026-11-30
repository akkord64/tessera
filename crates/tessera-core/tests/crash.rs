//! Crash reports from a real panic, in their own process so the global hook is ours alone.
use tessera_core::crash;

#[test]
fn a_panic_writes_a_readable_local_report_and_the_access_probe_tells_apart() {
    let d = tempfile::tempdir().unwrap();
    crash::install(d.path().join("crashes"), "9.9.9");
    assert!(crash::pending(&d.path().join("crashes")).is_empty());
    let h = std::thread::Builder::new().name("worker-x".into()).spawn(|| panic!("boom {}", 42)).unwrap();
    assert!(h.join().is_err());
    let h2 = std::thread::spawn(|| panic!("second"));
    assert!(h2.join().is_err());
    let reports = crash::pending(&d.path().join("crashes"));
    assert_eq!(reports.len(), 2, "each crash gets its own file: {reports:?}");
    let all: String = reports.iter().map(|p| std::fs::read_to_string(p).unwrap()).collect();
    for want in ["Tessera 9.9.9 crashed", "thread: worker-x", "message: boom 42", "message: second", "tests/crash.rs", "backtrace:"] {
        assert!(all.contains(want), "missing {want:?} in:\n{all}");
    }
    assert!(!crash::can_read(&d.path().join("does-not-exist")));
    assert!(crash::can_read(d.path()));
}
