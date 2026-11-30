//! Naming and caching helpers for archive actions: where a new archive or extracted folder goes
//! without overwriting anything, and where an archive opened "as a folder" is unpacked.
use std::{
    io,
    path::{Path, PathBuf},
};

/// `dir/name`, or `dir/name 2`, `dir/name 3`, ... (before the extension) until it is free.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if first.symlink_metadata().is_err() {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    for n in 2.. {
        let p = dir.join(format!("{stem} {n}{ext}"));
        if p.symlink_metadata().is_err() {
            return p;
        }
    }
    unreachable!("the range is unbounded")
}

/// A single item compresses to `<name>.zip`; several to `Archive.zip`.
pub fn archive_file_name(sources: &[PathBuf]) -> String {
    match sources {
        [one] => format!("{}.zip", one.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Archive".into())),
        _ => "Archive.zip".into(),
    }
}

/// The folder an archive extracts into: its name without the archive extension.
pub fn extract_folder_name(archive: &Path) -> String {
    let n = archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Extracted".into());
    let lower = n.to_lowercase();
    for ext in [".tar.gz", ".tgz", ".zip", ".tar"] {
        if lower.ends_with(ext) && n.len() > ext.len() {
            return n[..n.len() - ext.len()].to_string();
        }
    }
    format!("{n} contents")
}

/// A stable folder under `cache_root` for browsing `archive`: it changes when the archive's
/// path, size or modification time changes, so an edited archive is unpacked afresh and an
/// unchanged one is reused.
pub fn cache_dir_for(archive: &Path, cache_root: &Path) -> io::Result<PathBuf> {
    let md = std::fs::metadata(archive)?;
    let mtime = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut h = blake3::Hasher::new();
    h.update(archive.as_os_str().as_encoded_bytes());
    h.update(&md.len().to_le_bytes());
    h.update(&mtime.to_le_bytes());
    let key = &h.finalize().to_hex()[..16];
    Ok(cache_root.join(key).join(extract_folder_name(archive)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn unique_path_numbers_before_the_extension() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(unique_path(d.path(), "Archive.zip"), d.path().join("Archive.zip"));
        fs::write(d.path().join("Archive.zip"), b"x").unwrap();
        assert_eq!(unique_path(d.path(), "Archive.zip"), d.path().join("Archive 2.zip"));
        fs::write(d.path().join("Archive 2.zip"), b"x").unwrap();
        assert_eq!(unique_path(d.path(), "Archive.zip"), d.path().join("Archive 3.zip"));
        fs::create_dir(d.path().join("photos")).unwrap();
        assert_eq!(unique_path(d.path(), "photos"), d.path().join("photos 2"), "folders number too");
        fs::write(d.path().join(".hidden"), b"x").unwrap();
        assert_eq!(unique_path(d.path(), ".hidden"), d.path().join(".hidden 2"), "a leading dot is not an extension");
    }

    #[test]
    fn names_for_new_archives_and_extracted_folders() {
        assert_eq!(archive_file_name(&[PathBuf::from("/a/photos")]), "photos.zip");
        assert_eq!(archive_file_name(&[PathBuf::from("/a/x"), PathBuf::from("/a/y")]), "Archive.zip");
        assert_eq!(extract_folder_name(Path::new("/a/photos.zip")), "photos");
        assert_eq!(extract_folder_name(Path::new("/a/Backup.TAR.GZ")), "Backup");
        assert_eq!(extract_folder_name(Path::new("/a/x.tgz")), "x");
        assert_eq!(extract_folder_name(Path::new("/a/data.tar")), "data");
        assert_eq!(extract_folder_name(Path::new("/a/.zip")), ".zip contents", "never an empty folder name");
    }

    #[test]
    fn the_cache_folder_is_stable_until_the_archive_changes() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("cache");
        let a = d.path().join("a.zip");
        fs::write(&a, b"one").unwrap();
        let first = cache_dir_for(&a, &root).unwrap();
        assert_eq!(cache_dir_for(&a, &root).unwrap(), first, "unchanged archive reuses its folder");
        assert!(first.starts_with(&root) && first.ends_with("a"));
        fs::write(&a, b"different and longer").unwrap();
        assert_ne!(cache_dir_for(&a, &root).unwrap(), first, "a changed archive unpacks afresh");
        let b = d.path().join("sub/a.zip");
        fs::create_dir_all(b.parent().unwrap()).unwrap();
        fs::write(&b, b"one").unwrap();
        assert_ne!(cache_dir_for(&b, &root).unwrap(), first, "same name elsewhere gets its own folder");
        assert!(cache_dir_for(&d.path().join("missing.zip"), &root).is_err());
    }
}
