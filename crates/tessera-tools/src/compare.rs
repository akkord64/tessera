//! Folder compare, Sync Select and one- or two-way sync with a dry-run plan.
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use tessera_ops::{ConflictPolicy, Engine, JobKind, JobSpec};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Same,
    LeftOnly,
    RightOnly,
    LeftNewer,
    RightNewer,
    /// Same age but different size or content.
    Different,
}

#[derive(Debug, Clone)]
pub struct Meta {
    pub size: u64,
    pub modified: SystemTime,
    pub is_dir: bool,
}

#[derive(Debug, Clone)]
pub struct Diff {
    /// Path relative to the compared roots.
    pub rel: PathBuf,
    pub left: Option<Meta>,
    pub right: Option<Meta>,
    pub status: Status,
}

fn walk(root: &Path, rel: &Path, out: &mut BTreeMap<PathBuf, Meta>) -> io::Result<()> {
    for de in fs::read_dir(root.join(rel))?.flatten() {
        let Ok(md) = de.metadata() else { continue };
        let r = rel.join(de.file_name());
        let is_dir = md.is_dir();
        out.insert(
            r.clone(),
            Meta { size: if is_dir { 0 } else { md.len() }, modified: md.modified().unwrap_or(SystemTime::UNIX_EPOCH), is_dir },
        );
        if is_dir && !md.file_type().is_symlink() {
            let _ = walk(root, &r, out); // an unreadable subfolder shows as empty, not as an error
        }
    }
    Ok(())
}

/// Times closer than this count as equal (FAT and network shares round to 1 to 2 seconds).
const TIME_SLACK: Duration = Duration::from_secs(2);

/// Compares two folder trees. With `by_content`, files of equal size and age are hashed.
pub fn compare(left: &Path, right: &Path, by_content: bool) -> io::Result<Vec<Diff>> {
    let (mut l, mut r) = (BTreeMap::new(), BTreeMap::new());
    walk(left, Path::new(""), &mut l)?;
    walk(right, Path::new(""), &mut r)?;
    let mut keys: Vec<&PathBuf> = l.keys().chain(r.keys()).collect();
    keys.sort();
    keys.dedup();
    let mut out = Vec::with_capacity(keys.len());
    for k in keys {
        let (lm, rm) = (l.get(k).cloned(), r.get(k).cloned());
        let status = match (&lm, &rm) {
            (Some(_), None) => Status::LeftOnly,
            (None, Some(_)) => Status::RightOnly,
            (Some(a), Some(b)) if a.is_dir && b.is_dir => Status::Same,
            (Some(a), Some(b)) if a.is_dir != b.is_dir => Status::Different,
            (Some(a), Some(b)) => {
                let diff = a.modified.duration_since(b.modified).or_else(|e| Ok::<_, ()>(e.duration())).unwrap();
                let a_newer = a.modified > b.modified;
                if a.size == b.size && diff <= TIME_SLACK {
                    if by_content
                        && tessera_ops::hash_file(&left.join(k))? != tessera_ops::hash_file(&right.join(k))?
                    {
                        Status::Different
                    } else {
                        Status::Same
                    }
                } else if a.size != b.size && diff <= TIME_SLACK {
                    Status::Different
                } else if a_newer {
                    Status::LeftNewer
                } else {
                    Status::RightNewer
                }
            }
            (None, None) => unreachable!(),
        };
        out.push(Diff { rel: k.clone(), left: lm, right: rm, status });
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncSelect {
    /// Present on both sides.
    Matching,
    /// Present only on this side.
    Unique,
    /// Newer than the other side's copy.
    Newer,
    /// Same name, different content, size or age either way.
    Different,
}

/// Sync Select for the left pane (`for_left = true`) or the right pane: the relative paths to
/// highlight. Folders are skipped, since selection acts on files.
pub fn sync_select(diffs: &[Diff], what: SyncSelect, for_left: bool) -> Vec<&Path> {
    diffs
        .iter()
        .filter(|d| !d.left.as_ref().or(d.right.as_ref()).is_some_and(|m| m.is_dir))
        .filter(|d| {
            use Status::*;
            match (what, for_left) {
                (SyncSelect::Matching, _) => d.left.is_some() && d.right.is_some(),
                (SyncSelect::Unique, true) => d.status == LeftOnly,
                (SyncSelect::Unique, false) => d.status == RightOnly,
                (SyncSelect::Newer, true) => d.status == LeftNewer,
                (SyncSelect::Newer, false) => d.status == RightNewer,
                (SyncSelect::Different, _) => matches!(d.status, Different | LeftNewer | RightNewer),
            }
        })
        .map(|d| d.rel.as_path())
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncMode {
    /// Make the right match the left: copy new and newer, delete extras on the right.
    Mirror,
    /// Copy new and newer files left to right; never delete.
    Update,
    /// Newest wins in both directions; never delete.
    TwoWay,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncAction {
    Copy { from: PathBuf, to: PathBuf },
    Delete { path: PathBuf },
}

/// The dry run: exactly what `execute` would do, with no side effects.
pub fn plan_sync(left: &Path, right: &Path, diffs: &[Diff], mode: SyncMode) -> Vec<SyncAction> {
    use Status::*;
    let mut acts = vec![];
    for d in diffs {
        let is_dir = d.left.as_ref().or(d.right.as_ref()).is_some_and(|m| m.is_dir);
        let (l, r) = (left.join(&d.rel), right.join(&d.rel));
        match d.status {
            Same => {}
            LeftOnly if !is_dir => acts.push(SyncAction::Copy { from: l, to: r }),
            LeftOnly => {} // folders appear with their files
            RightOnly => match mode {
                SyncMode::Mirror => acts.push(SyncAction::Delete { path: r }),
                SyncMode::TwoWay if !is_dir => acts.push(SyncAction::Copy { from: r, to: l }),
                _ => {}
            },
            LeftNewer | Different if !is_dir => acts.push(SyncAction::Copy { from: l, to: r }),
            RightNewer if !is_dir => match mode {
                SyncMode::TwoWay => acts.push(SyncAction::Copy { from: r, to: l }),
                SyncMode::Mirror => acts.push(SyncAction::Copy { from: l, to: r }),
                SyncMode::Update => {}
            },
            _ => {}
        }
    }
    // Deleting a folder removes its contents; drop actions the parent delete already covers.
    let deleted: Vec<PathBuf> = acts
        .iter()
        .filter_map(|a| if let SyncAction::Delete { path } = a { Some(path.clone()) } else { None })
        .collect();
    acts.retain(|a| match a {
        SyncAction::Delete { path } => !deleted.iter().any(|d| d != path && path.starts_with(d)),
        _ => true,
    });
    acts
}

/// Runs a plan through the job engine. Returns the number of failed actions.
pub fn execute(engine: &Engine, actions: &[SyncAction]) -> usize {
    let mut failed = 0;
    for a in actions {
        match a {
            SyncAction::Copy { from, to } => {
                let Some(dir) = to.parent() else { continue };
                if fs::create_dir_all(dir).is_err() {
                    failed += 1;
                    continue;
                }
                // Same name in the destination folder, replaced.
                let mut spec = JobSpec::new(JobKind::Copy, vec![from.clone()], Some(dir.to_path_buf()));
                spec.conflict = ConflictPolicy::Replace;
                if engine.submit(spec).wait().failures().count() > 0 {
                    failed += 1;
                }
            }
            SyncAction::Delete { path } => {
                if engine.submit(JobSpec::new(JobKind::Delete, vec![path.clone()], None)).wait().failures().count() > 0 {
                    failed += 1;
                }
            }
        }
    }
    failed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::FileTimes;

    fn put(root: &Path, rel: &str, body: &[u8], age_secs: u64) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, body).unwrap();
        let t = SystemTime::now() - Duration::from_secs(age_secs);
        fs::File::options().write(true).open(&p).unwrap().set_times(FileTimes::new().set_modified(t)).unwrap();
    }

    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let (l, r) = (d.path().join("L"), d.path().join("R"));
        fs::create_dir_all(&l).unwrap();
        fs::create_dir_all(&r).unwrap();
        put(&l, "same.txt", b"same", 1000);
        put(&r, "same.txt", b"same", 1000);
        put(&l, "left-only.txt", b"l", 500);
        put(&r, "right-only.txt", b"r", 500);
        put(&l, "newer-left.txt", b"new!", 100);
        put(&r, "newer-left.txt", b"old", 5000);
        put(&l, "newer-right.txt", b"old", 5000);
        put(&r, "newer-right.txt", b"new!", 100);
        put(&l, "sub/deep.txt", b"deep", 800);
        put(&r, "sub/deep.txt", b"DEEP", 800); // same age and size, different bytes
        (d, l, r)
    }

    fn status_of(diffs: &[Diff], rel: &str) -> Status {
        diffs.iter().find(|d| d.rel == Path::new(rel)).unwrap().status
    }

    #[test]
    fn compare_classifies_every_case() {
        let (_d, l, r) = fixture();
        let diffs = compare(&l, &r, true).unwrap();
        assert_eq!(status_of(&diffs, "same.txt"), Status::Same);
        assert_eq!(status_of(&diffs, "left-only.txt"), Status::LeftOnly);
        assert_eq!(status_of(&diffs, "right-only.txt"), Status::RightOnly);
        assert_eq!(status_of(&diffs, "newer-left.txt"), Status::LeftNewer);
        assert_eq!(status_of(&diffs, "newer-right.txt"), Status::RightNewer);
        assert_eq!(status_of(&diffs, "sub/deep.txt"), Status::Different);
        // Without content hashing the equal-size, equal-age pair looks the same.
        assert_eq!(status_of(&compare(&l, &r, false).unwrap(), "sub/deep.txt"), Status::Same);
    }

    #[test]
    fn sync_select_matches_each_mode() {
        let (_d, l, r) = fixture();
        let diffs = compare(&l, &r, true).unwrap();
        let rels = |v: Vec<&Path>| -> Vec<String> { v.iter().map(|p| p.to_string_lossy().into_owned()).collect() };
        assert_eq!(rels(sync_select(&diffs, SyncSelect::Unique, true)), ["left-only.txt"]);
        assert_eq!(rels(sync_select(&diffs, SyncSelect::Unique, false)), ["right-only.txt"]);
        assert_eq!(rels(sync_select(&diffs, SyncSelect::Newer, true)), ["newer-left.txt"]);
        assert_eq!(rels(sync_select(&diffs, SyncSelect::Newer, false)), ["newer-right.txt"]);
        assert_eq!(sync_select(&diffs, SyncSelect::Matching, true).len(), 4);
        assert_eq!(sync_select(&diffs, SyncSelect::Different, true).len(), 3);
    }

    #[test]
    fn dry_run_touches_nothing_and_mirror_makes_the_sides_equal() {
        let (_d, l, r) = fixture();
        let diffs = compare(&l, &r, true).unwrap();
        let plan = plan_sync(&l, &r, &diffs, SyncMode::Mirror);
        assert!(plan.contains(&SyncAction::Delete { path: r.join("right-only.txt") }));
        assert!(r.join("right-only.txt").exists(), "planning must not change anything");
        assert_eq!(execute(&Engine::new(), &plan), 0);
        let after = compare(&l, &r, true).unwrap();
        assert!(after.iter().all(|d| d.status == Status::Same), "{after:#?}");
    }

    #[test]
    fn update_never_deletes_and_two_way_newest_wins() {
        let (_d, l, r) = fixture();
        let diffs = compare(&l, &r, true).unwrap();
        let up = plan_sync(&l, &r, &diffs, SyncMode::Update);
        assert!(!up.iter().any(|a| matches!(a, SyncAction::Delete { .. })));
        assert!(!up.contains(&SyncAction::Copy { from: r.join("newer-right.txt"), to: l.join("newer-right.txt") }));

        let tw = plan_sync(&l, &r, &diffs, SyncMode::TwoWay);
        assert_eq!(execute(&Engine::new(), &tw), 0);
        assert_eq!(fs::read(l.join("newer-right.txt")).unwrap(), b"new!");
        assert_eq!(fs::read(r.join("newer-left.txt")).unwrap(), b"new!");
        assert!(l.join("right-only.txt").exists() && r.join("left-only.txt").exists());
    }
}
