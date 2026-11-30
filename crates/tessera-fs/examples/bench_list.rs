//! ISC-2 probe: list a 100,000-entry folder and time it. Usage: bench_list [count]
use std::time::Instant;
use tessera_fs::{list_dir, sort_entries, SortKey, SortOrder};

fn main() {
    let n: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(100_000);
    let dir = std::env::temp_dir().join(format!("tessera-bench-{n}"));
    if !dir.exists() {
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..n {
            std::fs::write(dir.join(format!("file-{i:07}.txt")), b"").unwrap();
        }
    }
    let t = Instant::now();
    let mut e = list_dir(&dir).unwrap();
    let list = t.elapsed();
    let t = Instant::now();
    sort_entries(&mut e, SortKey::Name, SortOrder::Asc);
    let sort = t.elapsed();
    println!("{} entries: list {:?}, sort {:?}, total {:?}", e.len(), list, sort, list + sort);
    if std::env::var_os("KEEP").is_none() {
        std::fs::remove_dir_all(&dir).ok();
    }
}
