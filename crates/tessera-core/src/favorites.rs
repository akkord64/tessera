//! Favorites: folders the user bookmarked, shown in the sidebar and saved between launches.
//! Plain paths in order; nothing is copied or moved.
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Favorites {
    items: Vec<PathBuf>,
}

/// Why a bookmark was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    NotAFolder,
    Already,
}

impl Favorites {
    pub fn items(&self) -> &[PathBuf] {
        &self.items
    }

    pub fn contains(&self, p: &Path) -> bool {
        self.items.iter().any(|i| i == p)
    }

    /// Bookmarks an existing folder. Files, missing paths and duplicates are refused.
    pub fn add(&mut self, p: &Path) -> Result<(), Refused> {
        if !p.is_dir() {
            return Err(Refused::NotAFolder);
        }
        if self.contains(p) {
            return Err(Refused::Already);
        }
        self.items.push(p.to_path_buf());
        Ok(())
    }

    /// Removes a bookmark; true when it was there.
    pub fn remove(&mut self, p: &Path) -> bool {
        let before = self.items.len();
        self.items.retain(|i| i != p);
        self.items.len() != before
    }

    /// The name shown in the sidebar: the folder's own name, or the whole path for `/`.
    pub fn label(p: &Path) -> String {
        p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
    }

    /// Loads the saved list. A missing file is an empty list; a damaged one is an error the
    /// caller can report, never silently dropped.
    pub fn load(file: &Path) -> io::Result<Self> {
        match std::fs::read(file) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    pub fn save(&self, file: &Path) -> io::Result<()> {
        if let Some(d) = file.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(io::Error::other)?)?;
        std::fs::rename(tmp, file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_existing_folders_are_bookmarked_once() {
        let d = tempfile::tempdir().unwrap();
        let sub = d.path().join("proj");
        std::fs::create_dir(&sub).unwrap();
        let f = d.path().join("a.txt");
        std::fs::write(&f, b"x").unwrap();
        let mut fav = Favorites::default();
        assert_eq!(fav.add(&f), Err(Refused::NotAFolder));
        assert_eq!(fav.add(&d.path().join("missing")), Err(Refused::NotAFolder));
        assert_eq!(fav.add(&sub), Ok(()));
        assert_eq!(fav.add(&sub), Err(Refused::Already));
        assert_eq!(fav.items(), [sub.clone()]);
        assert!(fav.remove(&sub));
        assert!(!fav.remove(&sub), "removing twice says so");
        assert!(fav.items().is_empty());
    }

    #[test]
    fn they_survive_a_restart_and_a_damaged_file_is_an_error() {
        let d = tempfile::tempdir().unwrap();
        let sub = d.path().join("keep");
        std::fs::create_dir(&sub).unwrap();
        let file = d.path().join("cfg/favorites.json");
        assert_eq!(Favorites::load(&file).unwrap(), Favorites::default(), "no file means none yet");
        let mut fav = Favorites::default();
        fav.add(&sub).unwrap();
        fav.save(&file).unwrap();
        assert_eq!(Favorites::load(&file).unwrap(), fav);
        std::fs::write(&file, b"{not json").unwrap();
        assert!(Favorites::load(&file).is_err(), "damage is reported, not hidden");
    }

    #[test]
    fn labels_are_folder_names() {
        assert_eq!(Favorites::label(Path::new("/Users/x/Projects")), "Projects");
        assert_eq!(Favorites::label(Path::new("/")), "/");
    }
}
