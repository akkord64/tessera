//! Move to Trash via NSFileManager, so Finder's own Put Back keeps working, and remember where
//! each item went so Tessera can put it back itself (undo).
use objc2_foundation::{NSFileManager, NSString, NSURL};
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trashed {
    pub original: PathBuf,
    /// Where the item now lives inside a Trash folder.
    pub in_trash: PathBuf,
}

fn url(p: &Path) -> objc2::rc::Retained<NSURL> {
    let s = NSString::from_str(&p.to_string_lossy());
    NSURL::fileURLWithPath(&s)
}

/// Moves one item to the Trash. Directories move whole; nothing is deleted permanently.
pub fn trash(path: &Path) -> io::Result<Trashed> {
    if path.symlink_metadata().is_err() {
        return Err(io::Error::new(io::ErrorKind::NotFound, path.display().to_string()));
    }
    let fm = NSFileManager::defaultManager();
    let src = url(path);
    let mut out: Option<objc2::rc::Retained<NSURL>> = None;
    fm.trashItemAtURL_resultingItemURL_error(&src, Some(&mut out))
        .map_err(|e| io::Error::other(e.localizedDescription().to_string()))?;
    let in_trash = out
        .and_then(|u| u.path())
        .map(|p| PathBuf::from(p.to_string()))
        .ok_or_else(|| io::Error::other("Trash gave no resulting path"))?;
    Ok(Trashed { original: path.to_path_buf(), in_trash })
}

/// Puts a trashed item back where it was. Refuses to overwrite something that now sits there.
pub fn put_back(t: &Trashed) -> io::Result<()> {
    if t.original.symlink_metadata().is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} already exists", t.original.display()),
        ));
    }
    if let Some(parent) = t.original.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(&t.in_trash, &t.original)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trash_then_put_back_round_trips_a_file_and_a_folder() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("trash-me.txt");
        std::fs::write(&f, b"hello").unwrap();
        let dir = d.path().join("folder");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("inner"), b"x").unwrap();

        let tf = trash(&f).unwrap();
        let td = trash(&dir).unwrap();
        assert!(!f.exists() && !dir.exists());
        assert!(tf.in_trash.exists() && td.in_trash.exists());
        assert!(tf.in_trash.to_string_lossy().contains(".Trash"), "{:?}", tf.in_trash);

        put_back(&tf).unwrap();
        put_back(&td).unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"hello");
        assert_eq!(std::fs::read(dir.join("inner")).unwrap(), b"x");
    }

    #[test]
    fn put_back_refuses_to_overwrite_and_missing_source_errors() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a.txt");
        std::fs::write(&f, b"1").unwrap();
        let t = trash(&f).unwrap();
        std::fs::write(&f, b"new").unwrap();
        assert_eq!(put_back(&t).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&f).unwrap(), b"new", "existing file untouched");
        std::fs::remove_file(&t.in_trash).unwrap(); // tidy the real Trash
        assert!(trash(&d.path().join("missing")).is_err());
    }
}
