//! Small filesystem edits that need validation: rename, new folder, path expansion.
use std::{
    io,
    path::{Path, PathBuf},
};

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg.to_string())
}

/// Renames within the same folder. The new name must be a single, non-empty path component and
/// must not already exist (case-only changes of the same file are allowed on a case-insensitive
/// volume).
pub fn rename(from: &Path, new_name: &str) -> io::Result<PathBuf> {
    let name = new_name.trim();
    if name.is_empty() || name == "." || name == ".." {
        return Err(bad("name cannot be empty"));
    }
    if name.contains('/') || name.contains('\0') {
        return Err(bad("name cannot contain /"));
    }
    let parent = from.parent().ok_or_else(|| bad("cannot rename the root"))?;
    let to = parent.join(name);
    if to == from {
        return Ok(to);
    }
    if to.symlink_metadata().is_ok() {
        let same_file = to.to_string_lossy().to_lowercase() == from.to_string_lossy().to_lowercase();
        if !same_file {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{name} already exists")));
        }
    }
    std::fs::rename(from, &to)?;
    Ok(to)
}

/// Creates "untitled folder", "untitled folder 2", ... in `dir` and returns its path.
pub fn new_folder(dir: &Path) -> io::Result<PathBuf> {
    for n in 1..10_000 {
        let name = if n == 1 { "untitled folder".to_string() } else { format!("untitled folder {n}") };
        let p = dir.join(name);
        match std::fs::create_dir(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(bad("too many untitled folders"))
}

/// Turns what a user typed into a folder path: expands a leading `~`, resolves relative paths
/// against `base`, and requires the result to be an existing folder.
pub fn resolve_folder(input: &str, base: &Path, home: &Path) -> Result<PathBuf, String> {
    let s = input.trim();
    if s.is_empty() {
        return Err("type a folder path".into());
    }
    let p = if s == "~" {
        home.to_path_buf()
    } else if let Some(rest) = s.strip_prefix("~/") {
        home.join(rest)
    } else if s.starts_with('/') {
        PathBuf::from(s)
    } else {
        base.join(s)
    };
    // Normalize `.` and `..` lexically; symlinks stay as typed.
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other),
        }
    }
    if out.is_dir() {
        Ok(out)
    } else {
        Err(format!("{} is not a folder", out.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_validates_and_refuses_collisions() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a.txt");
        std::fs::write(&a, b"1").unwrap();
        std::fs::write(d.path().join("b.txt"), b"2").unwrap();
        assert!(rename(&a, "").is_err());
        assert!(rename(&a, "x/y").is_err());
        assert!(rename(&a, "..").is_err());
        assert_eq!(rename(&a, "b.txt").unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(d.path().join("b.txt")).unwrap(), b"2", "target untouched");
        let to = rename(&a, "  c.txt ").unwrap();
        assert_eq!(to, d.path().join("c.txt"));
        assert!(!a.exists() && to.exists());
        assert_eq!(rename(&to, "c.txt").unwrap(), to, "same name is a no-op");
    }

    #[test]
    fn case_only_rename_works() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("readme.md");
        std::fs::write(&a, b"x").unwrap();
        let to = rename(&a, "README.md").unwrap();
        let names: Vec<_> = std::fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, vec![to.file_name().unwrap().to_owned()]);
    }

    #[test]
    fn new_folder_numbers_itself() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(new_folder(d.path()).unwrap(), d.path().join("untitled folder"));
        assert_eq!(new_folder(d.path()).unwrap(), d.path().join("untitled folder 2"));
        assert_eq!(new_folder(d.path()).unwrap(), d.path().join("untitled folder 3"));
    }

    #[test]
    fn resolve_folder_handles_tilde_relative_dotdot_and_errors() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().join("home");
        std::fs::create_dir_all(home.join("docs/sub")).unwrap();
        assert_eq!(resolve_folder("~", d.path(), &home).unwrap(), home);
        assert_eq!(resolve_folder("~/docs", d.path(), &home).unwrap(), home.join("docs"));
        assert_eq!(resolve_folder("sub", &home.join("docs"), &home).unwrap(), home.join("docs/sub"));
        assert_eq!(resolve_folder("../..", &home.join("docs/sub"), &home).unwrap(), home);
        assert!(resolve_folder("nope", &home, &home).is_err());
        assert!(resolve_folder("  ", &home, &home).is_err());
        let f = home.join("file");
        std::fs::write(&f, b"x").unwrap();
        assert!(resolve_folder(f.to_str().unwrap(), &home, &home).is_err(), "a file is not a folder");
    }
}

/// "2026-11-29 14:05" in the machine's local time zone, or "" when the time is unknown.
pub fn format_modified(t: Option<std::time::SystemTime>) -> String {
    let Some(t) = t else { return String::new() };
    let secs = match t.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_secs() as libc::time_t,
        Err(e) => -(e.duration().as_secs() as libc::time_t),
    };
    // SAFETY: localtime_r writes only into the tm we pass and reads `secs`.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&secs, &mut tm).is_null() {
            return String::new();
        }
        tm
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min
    )
}

#[cfg(test)]
mod time_tests {
    use super::format_modified;

    extern "C" {
        fn tzset();
    }
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn formats_in_the_local_zone_and_handles_unknown() {
        // One test owns the TZ variable; nothing else in this crate reads it.
        unsafe { std::env::set_var("TZ", "UTC") };
        unsafe { tzset() };
        assert_eq!(format_modified(Some(UNIX_EPOCH + Duration::from_secs(1_800_000_000))), "2027-01-15 08:00");
        unsafe { std::env::set_var("TZ", "America/New_York") };
        unsafe { tzset() };
        assert_eq!(format_modified(Some(UNIX_EPOCH + Duration::from_secs(1_800_000_000))), "2027-01-15 03:00");
        assert_eq!(format_modified(None), "");
    }
}
