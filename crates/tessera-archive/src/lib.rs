//! Create, list and extract zip, tar and tar.gz archives. Extraction refuses entries that would
//! land outside the destination (zip-slip), and never overwrites an existing file silently.
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("io: {0}")]
    Io(#[from] io::Error),
    #[error("zip: {0}")]
    Zip(zip::result::ZipError),
    #[error("this archive is password protected")]
    PasswordRequired,
    #[error("wrong password")]
    WrongPassword,
    #[error("unsupported archive type: {0}")]
    Unsupported(String),
    #[error("entry escapes the destination: {0}")]
    Unsafe(String),
    #[error("would overwrite existing file: {0}")]
    Exists(PathBuf),
}

impl From<zip::result::ZipError> for ArchiveError {
    fn from(e: zip::result::ZipError) -> Self {
        use zip::result::ZipError;
        match e {
            ZipError::InvalidPassword => ArchiveError::WrongPassword,
            ZipError::UnsupportedArchive(m) if m == ZipError::PASSWORD_REQUIRED => ArchiveError::PasswordRequired,
            other => ArchiveError::Zip(other),
        }
    }
}

type Result<T> = std::result::Result<T, ArchiveError>;

/// One archive entry as shown by a listing, read without extracting anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryInfo {
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
    pub encrypted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Zip,
    Tar,
    TarGz,
}

impl Format {
    pub fn detect(path: &Path) -> Option<Format> {
        let n = path.file_name()?.to_string_lossy().to_lowercase();
        if n.ends_with(".zip") {
            Some(Format::Zip)
        } else if n.ends_with(".tar.gz") || n.ends_with(".tgz") {
            Some(Format::TarGz)
        } else if n.ends_with(".tar") {
            Some(Format::Tar)
        } else {
            None
        }
    }
}

fn name_of(p: &Path) -> Result<String> {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| ArchiveError::Unsupported(format!("no file name: {}", p.display())))
}

/// Every file and directory under `sources`, as (disk path, archive path), parents first.
fn walk(sources: &[PathBuf]) -> Result<Vec<(PathBuf, String)>> {
    fn rec(disk: &Path, arc: String, out: &mut Vec<(PathBuf, String)>) -> io::Result<()> {
        out.push((disk.to_path_buf(), arc.clone()));
        if disk.symlink_metadata()?.is_dir() {
            let mut kids: Vec<_> = fs::read_dir(disk)?.collect::<io::Result<_>>()?;
            kids.sort_by_key(|e| e.file_name());
            for k in kids {
                rec(&k.path(), format!("{}/{}", arc, k.file_name().to_string_lossy()), out)?;
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    for s in sources {
        rec(s, name_of(s)?, &mut out)?;
    }
    Ok(out)
}

pub fn create(format: Format, sources: &[PathBuf], out: &Path) -> Result<()> {
    create_with(format, sources, out, None)
}

/// Like `create`, optionally protecting the contents with a password. Only zip can carry one
/// (AES-256); asking for a password on a tar archive is refused instead of silently ignored.
/// Zip keeps file NAMES readable so the archive can be browsed without the password.
pub fn create_with(format: Format, sources: &[PathBuf], out: &Path, password: Option<&str>) -> Result<()> {
    if password.is_some() && format != Format::Zip {
        return Err(ArchiveError::Unsupported("only zip archives can have a password".into()));
    }
    if password == Some("") {
        return Err(ArchiveError::Unsupported("the password is empty".into()));
    }
    let entries = walk(sources)?;
    match format {
        Format::Zip => {
            let mut z = zip::ZipWriter::new(File::create(out)?);
            for (disk, arc) in entries {
                let md = disk.symlink_metadata()?;
                use std::os::unix::fs::PermissionsExt;
                let mut opts = zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated)
                    .unix_permissions(md.permissions().mode());
                if let Some(p) = password {
                    opts = opts.with_aes_encryption(zip::AesMode::Aes256, p);
                }
                if md.is_dir() {
                    z.add_directory(format!("{arc}/"), opts)?;
                } else if md.is_file() {
                    z.start_file(arc, opts)?;
                    io::copy(&mut File::open(&disk)?, &mut z)?;
                }
            }
            z.finish()?;
        }
        Format::Tar | Format::TarGz => {
            let f = File::create(out)?;
            let w: Box<dyn Write> = if format == Format::TarGz {
                Box::new(flate2::write::GzEncoder::new(f, flate2::Compression::default()))
            } else {
                Box::new(f)
            };
            let mut t = tar::Builder::new(w);
            t.follow_symlinks(false);
            for (disk, arc) in entries {
                let md = disk.symlink_metadata()?;
                if md.is_dir() {
                    t.append_dir(&arc, &disk)?;
                } else {
                    t.append_path_with_name(&disk, &arc)?;
                }
            }
            t.into_inner()?.flush()?;
        }
    }
    Ok(())
}

fn open_tar(format: Format, p: &Path) -> io::Result<tar::Archive<Box<dyn Read>>> {
    let f = File::open(p)?;
    let r: Box<dyn Read> =
        if format == Format::TarGz { Box::new(flate2::read::GzDecoder::new(f)) } else { Box::new(f) };
    Ok(tar::Archive::new(r))
}

/// Entry names in archive order.
pub fn list(archive: &Path) -> Result<Vec<String>> {
    let fmt = Format::detect(archive).ok_or_else(|| ArchiveError::Unsupported(archive.display().to_string()))?;
    match fmt {
        Format::Zip => {
            let mut z = zip::ZipArchive::new(File::open(archive)?)?;
            Ok((0..z.len()).map(|i| z.by_index(i).and_then(|f| f.name().map(|n| n.into_owned()))).collect::<std::result::Result<_, _>>()?)
        }
        _ => {
            let mut out = Vec::new();
            for e in open_tar(fmt, archive)?.entries()? {
                out.push(e?.path()?.to_string_lossy().into_owned());
            }
            Ok(out)
        }
    }
}

/// Entries with sizes, read from the archive's index without extracting or needing a password.
pub fn list_info(archive: &Path) -> Result<Vec<EntryInfo>> {
    let fmt = Format::detect(archive).ok_or_else(|| ArchiveError::Unsupported(archive.display().to_string()))?;
    match fmt {
        Format::Zip => {
            let mut z = zip::ZipArchive::new(File::open(archive)?)?;
            let mut out = Vec::with_capacity(z.len());
            for i in 0..z.len() {
                // by_index_raw reads the entry's record only, so an encrypted entry lists fine.
                let f = z.by_index_raw(i)?;
                out.push(EntryInfo { name: f.name()?.into_owned(), size: f.size(), is_dir: f.is_dir(), encrypted: f.encrypted() });
            }
            Ok(out)
        }
        _ => {
            let mut out = Vec::new();
            for e in open_tar(fmt, archive)?.entries()? {
                let e = e?;
                out.push(EntryInfo {
                    name: e.path()?.to_string_lossy().into_owned(),
                    size: e.header().size()?,
                    is_dir: e.header().entry_type().is_dir(),
                    encrypted: false,
                });
            }
            Ok(out)
        }
    }
}

/// Whether any entry needs a password to read.
pub fn is_encrypted(archive: &Path) -> Result<bool> {
    Ok(list_info(archive)?.iter().any(|e| e.encrypted))
}

fn check_safe(name: &Path) -> Result<()> {
    let ok = name.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    if ok {
        Ok(())
    } else {
        Err(ArchiveError::Unsafe(name.display().to_string()))
    }
}

/// Extracts into `dest`, returning the paths written. Fails before writing anything that would
/// escape `dest`, and refuses to replace an existing file.
pub fn extract(archive: &Path, dest: &Path) -> Result<Vec<PathBuf>> {
    extract_with(archive, dest, None)
}

/// Like `extract`, with the password for a protected zip. A missing or wrong password is
/// reported before anything is written.
pub fn extract_with(archive: &Path, dest: &Path, password: Option<&str>) -> Result<Vec<PathBuf>> {
    let fmt = Format::detect(archive).ok_or_else(|| ArchiveError::Unsupported(archive.display().to_string()))?;
    fs::create_dir_all(dest)?;
    let mut written = Vec::new();
    match fmt {
        Format::Zip => {
            let mut z = zip::ZipArchive::new(File::open(archive)?)?;
            // Validate every name first so a hostile archive writes nothing.
            for i in 0..z.len() {
                let n = z.by_index_raw(i)?.name()?.into_owned();
                check_safe(Path::new(&n))?;
            }
            // The password is checked against every protected entry now, so a wrong one writes
            // nothing at all.
            for i in 0..z.len() {
                let protected = z.by_index_raw(i)?.encrypted();
                if protected {
                    match password {
                        None => return Err(ArchiveError::PasswordRequired),
                        Some(p) => drop(z.by_index_decrypt(i, p.as_bytes())?),
                    }
                }
            }
            for i in 0..z.len() {
                let protected = z.by_index_raw(i)?.encrypted();
                let mut f = if protected { z.by_index_decrypt(i, password.unwrap_or("").as_bytes())? } else { z.by_index(i)? };
                let target = dest.join(f.name()?.as_ref());
                if f.is_dir() {
                    fs::create_dir_all(&target)?;
                    continue;
                }
                if let Some(p) = target.parent() {
                    fs::create_dir_all(p)?;
                }
                let mut out = fs::OpenOptions::new().write(true).create_new(true).open(&target).map_err(|e| {
                    if e.kind() == io::ErrorKind::AlreadyExists {
                        ArchiveError::Exists(target.clone())
                    } else {
                        e.into()
                    }
                })?;
                io::copy(&mut f, &mut out)?;
                if let Some(mode) = f.unix_mode() {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(&target, fs::Permissions::from_mode(mode & 0o7777))?;
                }
                written.push(target);
            }
        }
        _ => {
            // Pre-pass over names, then a second pass to write.
            for e in open_tar(fmt, archive)?.entries()? {
                check_safe(&e?.path()?)?;
            }
            for e in open_tar(fmt, archive)?.entries()? {
                let mut e = e?;
                let target = dest.join(e.path()?);
                if !e.header().entry_type().is_dir() && target.symlink_metadata().is_ok() {
                    return Err(ArchiveError::Exists(target));
                }
                e.unpack_in(dest)?;
                written.push(target);
            }
        }
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(root: &Path) -> PathBuf {
        let top = root.join("proj");
        fs::create_dir_all(top.join("sub")).unwrap();
        fs::write(top.join("a.txt"), b"alpha").unwrap();
        fs::write(top.join("sub/b.bin"), vec![7u8; 100_000]).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(top.join("a.txt"), fs::Permissions::from_mode(0o755)).unwrap();
        top
    }

    fn roundtrip(name: &str) {
        let d = tempfile::tempdir().unwrap();
        let src = sample(d.path());
        let arc = d.path().join(name);
        create(Format::detect(&arc).unwrap(), &[src], &arc).unwrap();
        let listed = list(&arc).unwrap();
        assert!(listed.iter().any(|n| n.trim_end_matches('/') == "proj/sub/b.bin"), "{listed:?}");
        let out = d.path().join("out");
        extract(&arc, &out).unwrap();
        assert_eq!(fs::read(out.join("proj/a.txt")).unwrap(), b"alpha");
        assert_eq!(fs::read(out.join("proj/sub/b.bin")).unwrap().len(), 100_000);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(out.join("proj/a.txt")).unwrap().permissions().mode() & 0o777, 0o755);
    }

    #[test]
    fn zip_round_trips() {
        roundtrip("x.zip");
    }
    #[test]
    fn tar_round_trips() {
        roundtrip("x.tar");
    }
    #[test]
    fn tar_gz_round_trips() {
        roundtrip("x.tar.gz");
    }

    #[test]
    fn zip_slip_is_refused_and_writes_nothing() {
        let d = tempfile::tempdir().unwrap();
        let arc = d.path().join("evil.zip");
        let mut z = zip::ZipWriter::new(File::create(&arc).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        z.start_file("ok.txt", o).unwrap();
        z.write_all(b"fine").unwrap();
        z.start_file("../escape.txt", o).unwrap();
        z.write_all(b"bad").unwrap();
        z.finish().unwrap();
        let out = d.path().join("out");
        assert!(matches!(extract(&arc, &out), Err(ArchiveError::Unsafe(_))));
        assert!(!out.join("ok.txt").exists());
        assert!(!d.path().join("escape.txt").exists());
    }

    #[test]
    fn extract_refuses_to_overwrite() {
        let d = tempfile::tempdir().unwrap();
        let src = sample(d.path());
        let arc = d.path().join("x.zip");
        create(Format::Zip, &[src], &arc).unwrap();
        let out = d.path().join("out");
        extract(&arc, &out).unwrap();
        assert!(matches!(extract(&arc, &out), Err(ArchiveError::Exists(_))));
    }

    #[test]
    fn unknown_extension_is_unsupported() {
        assert!(matches!(list(Path::new("x.rar")), Err(ArchiveError::Unsupported(_))));
    }

    fn secret_tree(d: &Path) -> PathBuf {
        let top = d.join("vault");
        fs::create_dir_all(top.join("sub")).unwrap();
        fs::write(top.join("a.txt"), b"PLAINTEXT-MARKER-alpha").unwrap();
        fs::write(top.join("sub/b.txt"), b"PLAINTEXT-MARKER-beta").unwrap();
        top
    }

    #[test]
    fn a_password_protected_zip_hides_contents_but_lists_names_and_sizes() {
        let d = tempfile::tempdir().unwrap();
        let out = d.path().join("vault.zip");
        create_with(Format::Zip, &[secret_tree(d.path())], &out, Some("correct horse")).unwrap();
        let raw = fs::read(&out).unwrap();
        assert!(!raw.windows(16).any(|w| w == b"PLAINTEXT-MARKER"), "the contents are readable in the archive file");
        assert!(is_encrypted(&out).unwrap());
        // Browsing needs no password and extracts nothing.
        let info = list_info(&out).unwrap();
        let a = info.iter().find(|e| e.name == "vault/a.txt").expect("a.txt is listed");
        assert_eq!((a.size, a.encrypted, a.is_dir), (22, true, false));
        assert!(info.iter().any(|e| e.name == "vault/sub/" && e.is_dir));
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 2, "listing wrote nothing (vault, vault.zip)");
    }

    #[test]
    fn extracting_needs_the_right_password_and_a_wrong_one_writes_nothing() {
        let d = tempfile::tempdir().unwrap();
        let out = d.path().join("vault.zip");
        create_with(Format::Zip, &[secret_tree(d.path())], &out, Some("correct horse")).unwrap();
        for (pw, want_missing) in [(None, true), (Some("wrong"), false)] {
            let dest = d.path().join("out-bad");
            let err = extract_with(&out, &dest, pw).unwrap_err();
            if want_missing {
                assert!(matches!(err, ArchiveError::PasswordRequired), "{err:?}");
            } else {
                assert!(matches!(err, ArchiveError::WrongPassword), "{err:?}");
            }
            let wrote = fs::read_dir(&dest).map(|mut r| r.next().is_some()).unwrap_or(false);
            assert!(!wrote, "a failed password attempt wrote files");
        }
        let dest = d.path().join("out-good");
        extract_with(&out, &dest, Some("correct horse")).unwrap();
        assert_eq!(fs::read(dest.join("vault/a.txt")).unwrap(), b"PLAINTEXT-MARKER-alpha");
        assert_eq!(fs::read(dest.join("vault/sub/b.txt")).unwrap(), b"PLAINTEXT-MARKER-beta");
    }

    #[test]
    fn plain_archives_are_unchanged_and_passwords_are_refused_where_they_cannot_work() {
        let d = tempfile::tempdir().unwrap();
        let tree = secret_tree(d.path());
        let plain = d.path().join("plain.zip");
        create(Format::Zip, &[tree.clone()], &plain).unwrap();
        assert!(!is_encrypted(&plain).unwrap());
        assert!(extract_with(&plain, &d.path().join("p"), Some("ignored")).is_ok(), "a password on an unprotected zip is harmless");
        let tar = d.path().join("x.tar.gz");
        assert!(matches!(create_with(Format::TarGz, &[tree.clone()], &tar, Some("pw")), Err(ArchiveError::Unsupported(_))));
        assert!(!tar.exists(), "no half-made file left for a refused request");
        assert!(matches!(create_with(Format::Zip, &[tree.clone()], &d.path().join("e.zip"), Some("")), Err(ArchiveError::Unsupported(_))));
        let t = d.path().join("ok.tar");
        create(Format::Tar, &[tree], &t).unwrap();
        let tar_info = list_info(&t).unwrap();
        assert!(tar_info.iter().any(|e| e.name.ends_with("a.txt") && e.size == 22 && !e.encrypted));
    }
}
