//! Timing gate for the M1 exit check: a 100,000-entry folder lists and sorts in under 300 ms.
//! Ignored by default because debug builds are slower and the run creates 100k files; CI runs it
//! with `cargo test --release -p tessera-fs --test perf -- --ignored`. Warm cache only: the
//! cold-cache number needs `scripts/bench-cold.sh`.
use std::time::Instant;
use tessera_fs::{list_dir, sort_entries, SortKey, SortOrder};

#[test]
#[ignore = "release-mode timing gate; run by scripts/ci.sh"]
fn a_100k_folder_lists_and_sorts_in_under_300_ms_warm() {
    let d = tempfile::tempdir().unwrap();
    for i in 0..100_000 {
        std::fs::write(d.path().join(format!("file-{i:07}.txt")), b"").unwrap();
    }
    let _warm = list_dir(d.path()).unwrap();
    let t = Instant::now();
    let mut e = list_dir(d.path()).unwrap();
    sort_entries(&mut e, SortKey::Name, SortOrder::Asc);
    let took = t.elapsed();
    assert_eq!(e.len(), 100_000);
    assert!(took.as_millis() < 300, "took {took:?}");
}

/// The model-side half of the 1M-entry check: sorting a million synthetic entries by each key.
/// It does not measure drawing (that needs a GPU window), only that the data layer is not what
/// would break 60 fps scrolling. Budget is generous (2 s per sort) to keep CI stable.
#[test]
#[ignore = "release-mode timing gate; run by scripts/ci.sh"]
fn a_million_synthetic_entries_sort_by_every_key_within_budget() {
    use std::{ffi::OsString, path::PathBuf, time::Duration};
    use tessera_fs::{Entry, Kind};
    let make = || -> Vec<Entry> {
        (0..1_000_000u64)
            .map(|i| {
                let n = (i.wrapping_mul(2654435761) % 1_000_000) as u32;
                Entry {
                    name: OsString::from(format!("file-{n:07}.txt")),
                    path: PathBuf::from(format!("/synthetic/file-{n:07}.txt")),
                    kind: if i % 50 == 0 { Kind::Dir } else { Kind::File },
                    size: n as u64 * 7,
                    modified: Some(std::time::UNIX_EPOCH + Duration::from_secs(n as u64)),
                    hidden: i % 97 == 0,
                }
            })
            .collect()
    };
    for key in [SortKey::Name, SortKey::Size, SortKey::Modified] {
        let mut e = make();
        let t = Instant::now();
        sort_entries(&mut e, key, SortOrder::Asc);
        let took = t.elapsed();
        assert_eq!(e.len(), 1_000_000);
        assert!(took.as_secs_f64() < 2.0, "{key:?} sort took {took:?}");
        eprintln!("{key:?}: {took:?}");
    }
}
