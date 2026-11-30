//! Real SFTP, no mocks: starts a private `sshd` on a free localhost port with throwaway host and
//! client keys (nothing in ~/.ssh or the system's sshd config is touched), then drives
//! `tessera-remote` against it. Skips itself where `/usr/sbin/sshd` or `ssh-keygen` is missing.
use std::{
    cell::Cell,
    fs,
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};
use tessera_ops::{Engine, JobKind, JobSpec};
use tessera_remote::Remote;

struct Server {
    child: Child,
    port: u16,
    key: PathBuf,
    /// The folder the server exposes as the SFTP root for these tests.
    srv: PathBuf,
    _dir: tempfile::TempDir,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn keygen(path: &Path) -> bool {
    Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(path)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn start() -> Option<Server> {
    if !Path::new("/usr/sbin/sshd").exists() {
        eprintln!("skipping: no /usr/sbin/sshd");
        return None;
    }
    let dir = tempfile::tempdir().ok()?;
    let d = dir.path();
    let (client, host) = (d.join("client_key"), d.join("host_key"));
    if !keygen(&client) || !keygen(&host) {
        eprintln!("skipping: ssh-keygen unavailable");
        return None;
    }
    fs::copy(d.join("client_key.pub"), d.join("authorized_keys")).ok()?;
    let srv = d.join("srv");
    fs::create_dir(&srv).ok()?;
    let port = TcpListener::bind("127.0.0.1:0").ok()?.local_addr().ok()?.port();
    let user = std::env::var("USER").ok()?;
    let conf = format!(
        "Port {port}\nListenAddress 127.0.0.1\nHostKey {host}\nPidFile {pid}\nAuthorizedKeysFile {auth}\n\
         PasswordAuthentication no\nKbdInteractiveAuthentication no\nPubkeyAuthentication yes\nUsePAM no\n\
         StrictModes no\nAllowUsers {user}\nLogLevel ERROR\nSubsystem sftp /usr/libexec/sftp-server\n",
        host = host.display(),
        pid = d.join("sshd.pid").display(),
        auth = d.join("authorized_keys").display(),
    );
    fs::write(d.join("sshd_config"), conf).ok()?;
    let child = Command::new("/usr/sbin/sshd")
        .arg("-D")
        .arg("-e")
        .arg("-f")
        .arg(d.join("sshd_config"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let server = Server { child, port, key: client, srv, _dir: dir };
    let up = Instant::now();
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        if up.elapsed() > Duration::from_secs(10) {
            eprintln!("skipping: sshd did not start");
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Some(server)
}

fn remote(s: &Server, known_hosts: &str) -> Remote {
    let user = std::env::var("USER").unwrap();
    Remote::sftp(
        &format!("ssh://127.0.0.1:{}", s.port),
        &user,
        Some(&s.key.to_string_lossy()),
        &s.srv.to_string_lossy(),
        known_hosts,
    )
    .unwrap()
}

fn big(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i.wrapping_mul(131) % 247) as u8).collect()
}

#[test]
fn sftp_lists_uploads_resumes_and_downloads_against_a_real_server() {
    let Some(s) = start() else { return };
    let r = remote(&s, "accept");

    // List.
    fs::write(s.srv.join("hello.txt"), b"hi there").unwrap();
    fs::create_dir(s.srv.join("sub")).unwrap();
    let names: Vec<_> = r.list("/").unwrap().into_iter().map(|e| (e.name, e.is_dir, e.size)).collect();
    assert_eq!(names, [("sub".to_string(), true, 0), ("hello.txt".to_string(), false, 8)]);

    // Upload through the real job engine, byte-exact progress.
    let work = tempfile::tempdir().unwrap();
    let data = big(9 * 1024 * 1024 + 11);
    let local = work.path().join("up.bin");
    fs::write(&local, &data).unwrap();
    let remote = Arc::new(remote(&s, "accept"));
    let engine = Engine::new();
    let h = engine.submit(JobSpec::remote(JobKind::Upload, remote.clone(), vec![local.clone()], PathBuf::from("/sub")));
    assert_eq!(h.wait().failures().count(), 0);
    assert_eq!(h.progress().bytes_done, data.len() as u64);
    assert_eq!(fs::read(s.srv.join("sub/up.bin")).unwrap(), data, "uploaded bytes must match exactly");

    // Cancel an upload after two chunks, then resume.
    let calls = Cell::new(0);
    let err = r
        .upload(&local, "/sub/big.bin", &|_| {
            calls.set(calls.get() + 1);
            calls.get() <= 2
        })
        .unwrap_err();
    assert!(matches!(err, tessera_remote::RemoteError::Cancelled), "{err:?}");
    assert!(!s.srv.join("sub/big.bin").exists(), "an unfinished upload must not look finished");
    assert!(!s.srv.join("sub/big.bin.tessera-part").exists(), "a non-resumable partial is cleaned up");
    let done = r.upload(&local, "/sub/big.bin", &|_| true).unwrap();
    // OpenDAL's SFTP backend can rename but not append, so the second upload restarts from zero.
    println!("SFTP upload restarted at {} of {} bytes", done.resumed_from, done.bytes);
    assert_eq!(done.resumed_from, 0);
    assert_eq!(fs::read(s.srv.join("sub/big.bin")).unwrap(), data);

    // Download through the engine, byte-exact.
    let out = tempfile::tempdir().unwrap();
    let h = engine.submit(JobSpec::remote(
        JobKind::Download,
        remote,
        vec![PathBuf::from("/sub/up.bin")],
        out.path().to_path_buf(),
    ));
    assert_eq!(h.wait().failures().count(), 0);
    assert_eq!(fs::read(out.path().join("up.bin")).unwrap(), data);

    // Cancelled download resumes byte-identically too.
    let dest = out.path().join("again.bin");
    let calls = Cell::new(0);
    assert!(r
        .download("/sub/up.bin", &dest, &|_| {
            calls.set(calls.get() + 1);
            calls.get() <= 1
        })
        .is_err());
    let o = r.download("/sub/up.bin", &dest, &|_| true).unwrap();
    assert!(o.resumed_from > 0);
    assert_eq!(fs::read(&dest).unwrap(), data);
}

#[test]
fn a_strict_host_key_policy_refuses_an_unknown_server() {
    let Some(s) = start() else { return };
    // The throwaway server's key is in nobody's known_hosts, so "strict" must fail, not connect.
    let r = remote(&s, "strict");
    assert!(r.list("/").is_err(), "strict host key checking must refuse an unknown host");
}

// ---- Whole folders, checksums, pause and resume, against the real server ----

use std::collections::BTreeMap;
use tessera_ops::{JobState, Transport};

/// Relative path -> (is folder, BLAKE3 of the content) for everything under `root`.
fn snapshot(root: &Path) -> BTreeMap<String, (bool, String)> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, (bool, String)>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
            if e.file_type().unwrap().is_dir() {
                out.insert(rel, (true, String::new()));
                walk(root, &p, out);
            } else {
                out.insert(rel, (false, blake3::hash(&fs::read(&p).unwrap()).to_hex().to_string()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// A tree with nesting, an empty folder, empty and odd-named files, and one multi-chunk file.
fn make_tree(root: &Path) -> u64 {
    let mut bytes = 0u64;
    let mut put = |rel: &str, data: Vec<u8>| {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        bytes += data.len() as u64;
        fs::write(p, data).unwrap();
    };
    put("top.txt", b"top level".to_vec());
    put("empty.bin", vec![]);
    put("a/b/c/deep.txt", big(70_000));
    put("a/b/sibling.dat", big(1_234_567));
    put("a/späce and ünïcode.txt", b"names with spaces and accents".to_vec());
    put("big/chunky.bin", big(9 * 1024 * 1024 + 3));
    fs::create_dir_all(root.join("nothing-here/at-all")).unwrap();
    bytes
}

/// Slows each chunk so a test can pause a transfer while it is in flight, and delegates
/// everything else (including folders and checksums) to the real SFTP remote.
struct Slow(Arc<Remote>);
impl Transport for Slow {
    fn list(&self, d: &str) -> std::io::Result<Vec<tessera_ops::RemoteItem>> {
        Transport::list(&*self.0, d)
    }
    fn label(&self) -> String {
        Transport::label(&*self.0)
    }
    fn make_dir(&self, d: &str) -> std::io::Result<()> {
        Transport::make_dir(&*self.0, d)
    }
    fn is_dir(&self, p: &str) -> std::io::Result<bool> {
        Transport::is_dir(&*self.0, p)
    }
    fn hash(&self, p: &str) -> std::io::Result<String> {
        Transport::hash(&*self.0, p)
    }
    fn download(&self, r: &str, l: &Path, kg: &dyn Fn(u64) -> bool) -> std::io::Result<u64> {
        Transport::download(&*self.0, r, l, &|n| {
            std::thread::sleep(Duration::from_millis(60));
            kg(n)
        })
    }
    fn upload(&self, l: &Path, r: &str, kg: &dyn Fn(u64) -> bool) -> std::io::Result<u64> {
        Transport::upload(&*self.0, l, r, &|n| {
            std::thread::sleep(Duration::from_millis(60));
            kg(n)
        })
    }
}

#[test]
fn sftp_moves_whole_folders_with_checksums_in_both_directions() {
    let Some(s) = start() else { return };
    let remote: Arc<dyn Transport> = Arc::new(remote(&s, "accept"));
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("project");
    let total = make_tree(&src);
    let engine = Engine::new();

    // Up: the whole folder, every file verified by reading it back from the server.
    let mut spec = JobSpec::remote(JobKind::Upload, remote.clone(), vec![src.clone()], PathBuf::from("/"));
    spec.verify = true;
    let h = engine.submit(spec);
    let rep = h.wait();
    assert_eq!(rep.failures().count(), 0, "{rep:?}");
    assert_eq!(h.progress().bytes_done, total, "every byte of every file was counted");
    assert_eq!(snapshot(&s.srv.join("project")), snapshot(&src), "the server holds an identical tree");
    assert!(s.srv.join("project/nothing-here/at-all").is_dir(), "empty folders are created too");

    // Down: back into a fresh place, verified again.
    let back = work.path().join("back");
    fs::create_dir(&back).unwrap();
    let mut spec = JobSpec::remote(JobKind::Download, remote, vec![PathBuf::from("/project")], back.clone());
    spec.verify = true;
    let h = engine.submit(spec);
    let rep = h.wait();
    assert_eq!(rep.failures().count(), 0, "{rep:?}");
    assert_eq!(h.progress().bytes_done, total);
    assert_eq!(snapshot(&back.join("project")), snapshot(&src), "the round trip is byte-identical");
}

#[test]
fn a_folder_transfer_can_be_paused_and_resumed_and_still_verifies() {
    let Some(s) = start() else { return };
    let real = Arc::new(remote(&s, "accept"));
    let slow: Arc<dyn Transport> = Arc::new(Slow(real));
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("project");
    let total = make_tree(&src);

    let mut spec = JobSpec::remote(JobKind::Upload, slow, vec![src.clone()], PathBuf::from("/"));
    spec.verify = true;
    let h = Engine::new().submit(spec);

    // Let it get going, then pause in the middle of the folder.
    let started = std::time::Instant::now();
    while h.progress().bytes_done == 0 {
        assert!(started.elapsed() < Duration::from_secs(20), "the transfer never started");
        std::thread::sleep(Duration::from_millis(10));
    }
    h.pause();
    std::thread::sleep(Duration::from_millis(500)); // let the chunk in flight finish and the job settle
    let frozen = h.progress();
    assert_eq!(frozen.state, JobState::Paused);
    assert!(frozen.bytes_done > 0 && frozen.bytes_done < total, "paused part-way: {} of {total}", frozen.bytes_done);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(h.progress().bytes_done, frozen.bytes_done, "no bytes move while paused");

    h.resume();
    let rep = h.wait();
    assert_eq!(rep.failures().count(), 0, "{rep:?}");
    assert_eq!(h.progress().bytes_done, total);
    assert_eq!(snapshot(&s.srv.join("project")), snapshot(&src), "the paused and resumed upload is identical and verified");
}

#[test]
fn a_symlink_in_a_folder_is_not_followed_and_does_not_stop_the_rest() {
    let Some(s) = start() else { return };
    let remote: Arc<dyn Transport> = Arc::new(remote(&s, "accept"));
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("links");
    fs::create_dir_all(src.join("real")).unwrap();
    fs::write(src.join("real/kept.txt"), b"kept").unwrap();
    fs::write(work.path().join("outside-secret.txt"), b"must never be uploaded").unwrap();
    std::os::unix::fs::symlink(work.path().join("outside-secret.txt"), src.join("link-to-secret")).unwrap();
    std::os::unix::fs::symlink(work.path(), src.join("link-to-parent")).unwrap(); // would loop if followed

    let rep = Engine::new().submit(JobSpec::remote(JobKind::Upload, remote, vec![src], PathBuf::from("/"))).wait();
    assert_eq!(rep.failures().count(), 1, "the folder reports that items inside were skipped: {rep:?}");
    assert!(rep.failures().next().unwrap().error.as_ref().unwrap().contains("2 item"), "{rep:?}");
    assert_eq!(fs::read(s.srv.join("links/real/kept.txt")).unwrap(), b"kept", "ordinary files still go up");
    assert!(!s.srv.join("links/link-to-secret").exists(), "a symlink's target is never uploaded");
    assert!(!s.srv.join("links/link-to-parent").exists());
}
