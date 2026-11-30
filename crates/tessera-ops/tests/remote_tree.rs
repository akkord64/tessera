//! Folder transfers over a transport, with a fake server so hostile and broken behavior can be
//! scripted: names that try to escape the destination, checksums that disagree, and a failing
//! file that must not stop the rest.
use std::{
    fs,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};
use tessera_ops::{Engine, JobKind, JobSpec, RemoteItem, Transport};

/// A remote with a scripted tree. Every file's content is its path, so results are checkable.
struct Fake {
    /// (path, is_dir) entries; a folder's children are the entries whose parent is that path.
    entries: Vec<(String, bool)>,
    /// Names whose download fails.
    fail: Vec<String>,
    /// If set, `hash` answers this instead of the true hash.
    wrong_hash: Option<String>,
    /// (path, name to report): a server that lies about an entry's name.
    lies: Vec<(String, String)>,
}

fn parent(p: &str) -> String {
    match p.rsplit_once('/') {
        Some(("", _)) => "/".into(),
        Some((a, _)) => a.into(),
        None => "/".into(),
    }
}

impl Transport for Fake {
    fn list(&self, dir: &str) -> io::Result<Vec<RemoteItem>> {
        let dir = if dir == "/" { "/" } else { dir.trim_end_matches('/') };
        Ok(self
            .entries
            .iter()
            .filter(|(p, _)| parent(p) == dir)
            .map(|(p, is_dir)| RemoteItem {
                // The server decides the name it reports; a hostile one reports "..", or "a/b".
                name: self
                    .lies
                    .iter()
                    .find(|(lp, _)| lp == p)
                    .map(|(_, n)| n.clone())
                    .unwrap_or_else(|| p.rsplit_once('/').map(|(_, n)| n.to_string()).unwrap_or_else(|| p.clone())),
                path: p.clone(),
                is_dir: *is_dir,
                size: 1,
            })
            .collect())
    }
    fn label(&self) -> String {
        "fake".into()
    }
    fn is_dir(&self, remote: &str) -> io::Result<bool> {
        Ok(self.entries.iter().any(|(p, d)| p == remote.trim_end_matches('/') && *d))
    }
    fn download(&self, remote: &str, local: &Path, _: &dyn Fn(u64) -> bool) -> io::Result<u64> {
        if self.fail.iter().any(|f| remote.ends_with(f.as_str())) {
            return Err(io::Error::other("server refused"));
        }
        fs::write(local, remote.as_bytes())?;
        Ok(remote.len() as u64)
    }
    fn upload(&self, _: &Path, _: &str, _: &dyn Fn(u64) -> bool) -> io::Result<u64> {
        Ok(0)
    }
    fn hash(&self, remote: &str) -> io::Result<String> {
        Ok(self.wrong_hash.clone().unwrap_or_else(|| blake3::hash(remote.as_bytes()).to_hex().to_string()))
    }
}

fn run(t: Fake, sources: &[&str], verify: bool) -> (tempfile::TempDir, tessera_ops::JobReport) {
    let out = tempfile::tempdir().unwrap();
    let mut spec = JobSpec::remote(
        JobKind::Download,
        Arc::new(t),
        sources.iter().map(PathBuf::from).collect(),
        out.path().to_path_buf(),
    );
    spec.verify = verify;
    let report = Engine::new().submit(spec).wait();
    (out, report)
}

fn tree() -> Vec<(String, bool)> {
    vec![
        ("/proj".into(), true),
        ("/proj/a.txt".into(), false),
        ("/proj/sub".into(), true),
        ("/proj/sub/b.txt".into(), false),
        ("/proj/empty".into(), true),
    ]
}

#[test]
fn a_remote_folder_downloads_recursively_including_empty_folders() {
    let (out, rep) = run(Fake { entries: tree(), fail: vec![], wrong_hash: None, lies: vec![] }, &["/proj"], false);
    assert_eq!(rep.failures().count(), 0, "{rep:?}");
    assert_eq!(fs::read(out.path().join("proj/a.txt")).unwrap(), b"/proj/a.txt");
    assert_eq!(fs::read(out.path().join("proj/sub/b.txt")).unwrap(), b"/proj/sub/b.txt");
    assert!(out.path().join("proj/empty").is_dir(), "an empty remote folder still arrives");
}

#[test]
fn a_hostile_server_cannot_make_a_download_write_outside_the_destination() {
    let mut entries = tree();
    for p in ["/proj/dotdot", "/proj/escape", "/proj/slash", "/proj/nul", "/proj/ok2.txt"] {
        entries.push((p.into(), false));
    }
    // Names the server REPORTS for those entries: each one tries a different trick.
    let lies = vec![
        ("/proj/dotdot".to_string(), "..".to_string()),
        ("/proj/escape".to_string(), "../escape.txt".to_string()),
        ("/proj/slash".to_string(), "sub/deep.txt".to_string()),
        ("/proj/nul".to_string(), "bad\0name".to_string()),
    ];
    let outer = tempfile::tempdir().unwrap();
    let dest = outer.path().join("dest");
    fs::create_dir(&dest).unwrap();
    let mut spec = JobSpec::remote(
        JobKind::Download,
        Arc::new(Fake { entries, fail: vec![], wrong_hash: None, lies }),
        vec![PathBuf::from("/proj")],
        dest.clone(),
    );
    spec.verify = false;
    let rep = Engine::new().submit(spec).wait();

    assert_eq!(rep.failures().count(), 1, "the folder reports that items inside failed: {rep:?}");
    assert!(
        rep.failures().next().unwrap().error.as_ref().unwrap().contains("4 item"),
        "all four lying entries are refused: {rep:?}"
    );
    assert!(
        !dest.join("proj/sub/deep.txt").exists(),
        "a name containing a slash must not be used to reach into another folder"
    );
    assert!(dest.join("proj/a.txt").exists() && dest.join("proj/ok2.txt").exists(), "honest entries still copy");
    assert!(!outer.path().join("escape.txt").exists(), "nothing may be written outside the destination");
    let outside: Vec<_> = fs::read_dir(outer.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(outside, ["dest"], "the parent of the destination holds nothing new: {outside:?}");
}

#[test]
fn one_failing_file_does_not_stop_the_rest_of_the_folder() {
    let (out, rep) = run(Fake { entries: tree(), fail: vec!["a.txt".into()], wrong_hash: None, lies: vec![] }, &["/proj"], false);
    assert_eq!(rep.failures().count(), 1);
    assert!(rep.failures().next().unwrap().error.as_ref().unwrap().contains("1 item"), "{rep:?}");
    assert!(out.path().join("proj/sub/b.txt").exists(), "the other files arrived");
    assert!(!out.path().join("proj/a.txt").exists(), "the failed one left no half-file");
}

#[test]
fn a_checksum_mismatch_fails_the_item_and_removes_the_bad_local_copy() {
    let (out, rep) = run(
        Fake { entries: tree(), fail: vec![], wrong_hash: Some("00".repeat(32)), lies: vec![] },
        &["/proj/a.txt"],
        true,
    );
    assert_eq!(rep.failures().count(), 1);
    assert!(rep.failures().next().unwrap().error.as_ref().unwrap().contains("checksum mismatch"));
    assert!(!out.path().join("a.txt").exists(), "a copy that failed verification must not be left behind");
}

#[test]
fn a_matching_checksum_passes_and_an_unsupported_one_is_an_error_not_a_pass() {
    let (out, rep) = run(Fake { entries: tree(), fail: vec![], wrong_hash: None, lies: vec![] }, &["/proj/a.txt"], true);
    assert_eq!(rep.failures().count(), 0, "{rep:?}");
    assert!(out.path().join("a.txt").exists());

    // A transport that cannot checksum must make a verified job fail, never silently skip.
    struct NoHash;
    impl Transport for NoHash {
        fn list(&self, _: &str) -> io::Result<Vec<RemoteItem>> {
            Ok(vec![])
        }
        fn label(&self) -> String {
            "nohash".into()
        }
        fn download(&self, r: &str, l: &Path, _: &dyn Fn(u64) -> bool) -> io::Result<u64> {
            fs::write(l, r)?;
            Ok(1)
        }
        fn upload(&self, _: &Path, _: &str, _: &dyn Fn(u64) -> bool) -> io::Result<u64> {
            Ok(0)
        }
    }
    let out = tempfile::tempdir().unwrap();
    let mut spec = JobSpec::remote(JobKind::Download, Arc::new(NoHash), vec![PathBuf::from("/f.txt")], out.path().to_path_buf());
    spec.verify = true;
    let rep = Engine::new().submit(spec).wait();
    assert_eq!(rep.failures().count(), 1, "verification was requested but is impossible: {rep:?}");
}
