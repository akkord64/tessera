//! Directory watching on top of `notify` (FSEvents on macOS), with batching so a burst
//! of changes becomes one update.
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

pub struct DirWatcher {
    _watcher: RecommendedWatcher,
    rx: Receiver<notify::Result<Event>>,
}

impl DirWatcher {
    pub fn new(dir: &Path) -> notify::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let mut w = notify::recommended_watcher(move |ev| {
            let _ = tx.send(ev);
        })?;
        w.watch(dir, RecursiveMode::NonRecursive)?;
        Ok(Self { _watcher: w, rx })
    }

    /// Blocks up to `timeout` for the first change, then gathers whatever else arrives within
    /// `settle`. Returns the distinct paths touched; empty on timeout.
    pub fn next_batch(&self, timeout: Duration, settle: Duration) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        let Ok(first) = self.rx.recv_timeout(timeout) else {
            return paths;
        };
        let mut push = |ev: notify::Result<Event>| {
            if let Ok(ev) = ev {
                for p in ev.paths {
                    if !paths.contains(&p) {
                        paths.push(p);
                    }
                }
            }
        };
        push(first);
        let deadline = Instant::now() + settle;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match self.rx.recv_timeout(left) {
                Ok(ev) => push(ev),
                Err(_) => break,
            }
        }
        paths
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sees_a_created_file_quickly() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().canonicalize().unwrap();
        let w = DirWatcher::new(&dir).unwrap();
        std::thread::sleep(Duration::from_millis(300)); // let the stream start
        let t = Instant::now();
        std::fs::write(dir.join("a.txt"), b"x").unwrap();
        let got = w.next_batch(Duration::from_secs(2), Duration::from_millis(50));
        assert!(got.iter().any(|p| p.ends_with("a.txt")), "got {got:?}");
        assert!(t.elapsed() < Duration::from_millis(500), "took {:?}", t.elapsed());
    }
}
