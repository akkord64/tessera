//! The Shelf: a persistent, ordered holding area for paths you want to act on later, across
//! panes and sessions. Items are plain paths; nothing is copied until you drop them somewhere.
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shelf {
    items: Vec<PathBuf>,
}

impl Shelf {
    pub fn items(&self) -> &[PathBuf] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Adds paths in order, skipping ones already on the shelf. Returns how many were new.
    pub fn add<I: IntoIterator<Item = PathBuf>>(&mut self, paths: I) -> usize {
        let mut added = 0;
        for p in paths {
            if !self.items.contains(&p) {
                self.items.push(p);
                added += 1;
            }
        }
        added
    }

    pub fn remove(&mut self, path: &Path) -> bool {
        let before = self.items.len();
        self.items.retain(|p| p != path);
        self.items.len() != before
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// Drops items that no longer exist on disk (moved or deleted since they were shelved).
    /// Returns the dropped paths.
    pub fn prune_missing(&mut self) -> Vec<PathBuf> {
        let (keep, gone): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.items).into_iter().partition(|p| p.symlink_metadata().is_ok());
        self.items = keep;
        gone
    }

    /// Takes everything off the shelf, e.g. after a drop has queued the copy.
    pub fn take_all(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.items)
    }

    pub fn save(&self, file: &Path) -> io::Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(io::Error::other)?)?;
        std::fs::rename(tmp, file)
    }

    /// A missing file is an empty shelf; a corrupt one is an error the caller can surface.
    pub fn load(file: &Path) -> io::Result<Shelf> {
        match std::fs::read(file) {
            Ok(b) => serde_json::from_slice(&b).map_err(io::Error::other),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Shelf::default()),
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_dedupes_keeps_order_and_remove_works() {
        let mut s = Shelf::default();
        assert_eq!(s.add(["/a", "/b", "/a", "/c"].map(PathBuf::from)), 3);
        assert_eq!(s.items(), ["/a", "/b", "/c"].map(PathBuf::from));
        assert!(s.remove(Path::new("/b")));
        assert!(!s.remove(Path::new("/b")));
        assert_eq!(s.len(), 2);
    }

    #[test]
    fn survives_save_and_load_and_missing_file_is_empty() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("state/shelf.json");
        assert!(Shelf::load(&f).unwrap().is_empty());
        let mut s = Shelf::default();
        s.add(["/x", "/y"].map(PathBuf::from));
        s.save(&f).unwrap();
        assert_eq!(Shelf::load(&f).unwrap(), s);
    }

    #[test]
    fn corrupt_file_is_an_error_not_silent_loss() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("shelf.json");
        std::fs::write(&f, b"{not json").unwrap();
        assert!(Shelf::load(&f).is_err());
    }

    #[test]
    fn prune_drops_only_missing_and_take_all_empties() {
        let d = tempfile::tempdir().unwrap();
        let real = d.path().join("real");
        std::fs::write(&real, b"x").unwrap();
        let mut s = Shelf::default();
        s.add([real.clone(), d.path().join("gone")]);
        let dropped = s.prune_missing();
        assert_eq!(dropped, vec![d.path().join("gone")]);
        assert_eq!(s.take_all(), vec![real]);
        assert!(s.is_empty());
    }
}
