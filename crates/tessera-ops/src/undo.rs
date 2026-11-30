//! Undoing a move: put each item back where it came from, never over something that is there now.
use std::{fs, path::PathBuf};

/// What an undo managed to do.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct MoveUndo {
    pub restored: usize,
    /// Pairs (original, where it is now) that could not be put back, kept so the user can retry
    /// after freeing the name.
    pub left: Vec<(PathBuf, PathBuf)>,
}

/// `moved` is a list of (original path, path it was moved to). Items go back last-moved first.
/// An item is left alone when its original path is taken or the moved item has vanished, and a
/// rename across volumes is refused (a plain rename cannot do it), so nothing is ever overwritten.
pub fn undo_moves(moved: &[(PathBuf, PathBuf)]) -> MoveUndo {
    let mut out = MoveUndo::default();
    for (original, now) in moved.iter().rev() {
        let free = original.symlink_metadata().is_err();
        let there = now.symlink_metadata().is_ok();
        let restored = free
            && there
            && original.parent().map(|p| fs::create_dir_all(p).is_ok()).unwrap_or(false)
            && fs::rename(now, original).is_ok();
        if restored {
            out.restored += 1;
        } else {
            out.left.push((original.clone(), now.clone()));
        }
    }
    out.left.reverse(); // keep the original order for a retry
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(p: &std::path::Path, b: &[u8]) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b).unwrap();
    }

    #[test]
    fn puts_items_back_including_a_recreated_parent() {
        let d = tempfile::tempdir().unwrap();
        let (orig, now) = (d.path().join("gone/dir/a.txt"), d.path().join("dest/a.txt"));
        write(&now, b"a");
        let r = undo_moves(&[(orig.clone(), now.clone())]);
        assert_eq!((r.restored, r.left.len()), (1, 0));
        assert_eq!(fs::read(&orig).unwrap(), b"a");
        assert!(!now.exists());
    }

    #[test]
    fn never_overwrites_and_keeps_what_it_could_not_restore() {
        let d = tempfile::tempdir().unwrap();
        let (o1, n1) = (d.path().join("o/one.txt"), d.path().join("n/one.txt"));
        let (o2, n2) = (d.path().join("o/two.txt"), d.path().join("n/two.txt"));
        let (o3, n3) = (d.path().join("o/three.txt"), d.path().join("n/three.txt")); // n3 never exists
        write(&n1, b"1");
        write(&n2, b"2");
        write(&o2, b"someone put a new file here");
        let r = undo_moves(&[(o1.clone(), n1.clone()), (o2.clone(), n2.clone()), (o3.clone(), n3.clone())]);
        assert_eq!(r.restored, 1);
        assert_eq!(r.left, vec![(o2.clone(), n2.clone()), (o3, n3)], "failures keep their original order");
        assert_eq!(fs::read(&o1).unwrap(), b"1");
        assert_eq!(fs::read(&o2).unwrap(), b"someone put a new file here", "an occupied original is never overwritten");
        assert_eq!(fs::read(&n2).unwrap(), b"2", "the moved item stays where it is");
    }
}
