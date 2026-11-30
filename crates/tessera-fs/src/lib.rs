//! Directory listing, sorting and watching. No UI dependencies.
use std::{
    cmp::Ordering,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

pub mod edit;
pub mod search;
pub mod watch;

#[derive(Debug, thiserror::Error)]
pub enum FsError {
    #[error("{0}: {1}")]
    Io(PathBuf, #[source] io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    Symlink,
    Other,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub name: OsString,
    pub path: PathBuf,
    pub kind: Kind,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub hidden: bool,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.kind == Kind::Dir
    }
}

/// Lists a directory. Entries that vanish or cannot be stat'ed mid-listing are skipped,
/// so one bad file never fails the whole listing.
pub fn list_dir(path: &Path) -> Result<Vec<Entry>, FsError> {
    let rd = fs::read_dir(path).map_err(|e| FsError::Io(path.to_path_buf(), e))?;
    let mut out = Vec::new();
    for de in rd.flatten() {
        let Ok(ft) = de.file_type() else { continue };
        let md = de.metadata().ok();
        let name = de.file_name();
        let hidden = name.to_string_lossy().starts_with('.');
        let kind = if ft.is_dir() {
            Kind::Dir
        } else if ft.is_symlink() {
            Kind::Symlink
        } else if ft.is_file() {
            Kind::File
        } else {
            Kind::Other
        };
        out.push(Entry {
            path: de.path(),
            name,
            kind,
            size: md.as_ref().map_or(0, |m| m.len()),
            modified: md.and_then(|m| m.modified().ok()),
            hidden,
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Size,
    Modified,
    Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    Asc,
    Desc,
}

/// Inputs are already lowercased. Digit runs compare as numbers ("file2" < "file10").
fn natural_cmp(a: &[u8], b: &[u8]) -> Ordering {
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let (si, sj) = (i, j);
            while i < a.len() && a[i].is_ascii_digit() {
                i += 1;
            }
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            fn strip(s: &[u8]) -> &[u8] {
                &s[s.iter().take_while(|&&c| c == b'0').count()..]
            }
            let (x, y) = (strip(&a[si..i]), strip(&b[sj..j]));
            let o = x.len().cmp(&y.len()).then_with(|| x.cmp(y));
            if o != Ordering::Equal {
                return o;
            }
        } else {
            if a[i] != b[j] {
                return a[i].cmp(&b[j]);
            }
            i += 1;
            j += 1;
        }
    }
    (a.len() - i).cmp(&(b.len() - j))
}

/// Sorts in place. Folders always group first, as in Finder. Name keys are computed once,
/// so a 100,000-entry sort stays cheap.
pub fn sort_entries(entries: &mut Vec<Entry>, key: SortKey, order: SortOrder) {
    struct K {
        dir: bool,
        name: String,
        ext: String,
        idx: usize,
    }
    let mut keys: Vec<K> = entries
        .iter()
        .enumerate()
        .map(|(idx, e)| {
            let name = e.name.to_string_lossy().to_lowercase();
            let ext = if key == SortKey::Kind {
                Path::new(&e.name)
                    .extension()
                    .map(|x| x.to_string_lossy().to_lowercase())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            K { dir: e.is_dir(), name, ext, idx }
        })
        .collect();
    keys.sort_by(|a, b| {
        let dirs = b.dir.cmp(&a.dir);
        if dirs != Ordering::Equal {
            return dirs;
        }
        let name = || natural_cmp(a.name.as_bytes(), b.name.as_bytes());
        let (ea, eb) = (&entries[a.idx], &entries[b.idx]);
        let o = match key {
            SortKey::Name => name(),
            SortKey::Size => ea.size.cmp(&eb.size).then_with(name),
            SortKey::Modified => ea.modified.cmp(&eb.modified).then_with(name),
            SortKey::Kind => a.ext.cmp(&b.ext).then_with(name),
        };
        if order == SortOrder::Desc {
            o.reverse()
        } else {
            o
        }
    });
    let mut old: Vec<Option<Entry>> = std::mem::take(entries).into_iter().map(Some).collect();
    *entries = keys.iter().map(|k| old[k.idx].take().unwrap()).collect();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;

    #[test]
    fn lists_and_sorts_naturally() {
        let d = tempfile::tempdir().unwrap();
        for n in ["file10.txt", "file2.txt", "File1.txt", ".hidden"] {
            File::create(d.path().join(n)).unwrap();
        }
        fs::create_dir(d.path().join("zdir")).unwrap();
        let mut e = list_dir(d.path()).unwrap();
        sort_entries(&mut e, SortKey::Name, SortOrder::Asc);
        let names: Vec<_> = e.iter().map(|e| e.name.to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["zdir", ".hidden", "File1.txt", "file2.txt", "file10.txt"]);
        assert!(e.iter().find(|e| e.name == ".hidden").unwrap().hidden);
    }

    #[test]
    fn descending_keeps_folders_first() {
        let d = tempfile::tempdir().unwrap();
        File::create(d.path().join("a.txt")).unwrap();
        File::create(d.path().join("b.txt")).unwrap();
        fs::create_dir(d.path().join("adir")).unwrap();
        let mut e = list_dir(d.path()).unwrap();
        sort_entries(&mut e, SortKey::Name, SortOrder::Desc);
        let names: Vec<_> = e.iter().map(|e| e.name.to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["adir", "b.txt", "a.txt"]);
    }

    #[test]
    fn missing_dir_is_an_error_not_a_panic() {
        assert!(list_dir(Path::new("/definitely/not/here")).is_err());
    }
}
