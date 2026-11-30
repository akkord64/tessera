//! Remote storage through OpenDAL, behind a small synchronous API: list, download and upload with
//! cancel and resume. Local folders, SFTP, S3 and WebDAV all become a `Remote`; the UI and the
//! job engine never see OpenDAL types. No UI dependencies.
use opendal::{services, Operator};
use tessera_secrets::{Connection, Protocol};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

const CHUNK: u64 = 4 * 1024 * 1024;
/// Suffix on the partly transferred copy, so an interrupted transfer never looks finished.
const PART: &str = ".tessera-part";

#[derive(Debug, thiserror::Error)]
pub enum RemoteError {
    #[error("remote: {0}")]
    Remote(#[from] opendal::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("transfer cancelled")]
    Cancelled,
    #[error("size mismatch for {path}: expected {expected} bytes, got {got}")]
    SizeMismatch { path: String, expected: u64, got: u64 },
}

type Result<T> = std::result::Result<T, RemoteError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
}

/// What a transfer did, so the caller can show "resumed from 40 MB".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outcome {
    pub bytes: u64,
    pub resumed_from: u64,
}

pub struct Remote {
    op: Operator,
    rt: tokio::runtime::Runtime,
    label: String,
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime")
}

fn dir_path(p: &str) -> String {
    let t = p.trim_matches('/');
    if t.is_empty() { "/".into() } else { format!("{t}/") }
}

fn part_name(path: &str) -> String {
    format!("{path}{PART}")
}

impl Remote {
    pub fn from_operator(op: Operator) -> Self {
        let label = op.info().scheme().to_string();
        Self { op, rt: runtime(), label }
    }

    /// Names the connection for the pane title, e.g. "nas (sftp)".
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    /// A local folder through the same interface, used for tests and for remote-style panes.
    pub fn local(root: &Path) -> Result<Self> {
        let b = services::Fs::default().root(&root.to_string_lossy());
        Ok(Self::from_operator(Operator::new(b)?))
    }

    pub fn memory() -> Result<Self> {
        Ok(Self::from_operator(Operator::new(services::Memory::default())?))
    }

    /// `known_hosts` is OpenDAL's host-key strategy: "strict" (the default, host must already be
    /// in known_hosts), "accept" (accept an unknown host once) or "add" (accept and remember).
    pub fn sftp(endpoint: &str, user: &str, key_path: Option<&str>, root: &str, known_hosts: &str) -> Result<Self> {
        let mut b = services::Sftp::default().endpoint(endpoint).user(user).root(root);
        if let Some(k) = key_path {
            b = b.key(k);
        }
        if !known_hosts.is_empty() {
            b = b.known_hosts_strategy(known_hosts);
        }
        Ok(Self::from_operator(Operator::new(b)?))
    }

    /// `endpoint` is empty for AWS and set for S3-compatible stores such as MinIO.
    pub fn s3(bucket: &str, region: &str, endpoint: &str, access_key: &str, secret_key: &str) -> Result<Self> {
        let mut b = services::S3::default()
            .bucket(bucket)
            .region(region)
            .access_key_id(access_key)
            .secret_access_key(secret_key);
        if !endpoint.is_empty() {
            b = b.endpoint(endpoint);
        }
        Ok(Self::from_operator(Operator::new(b)?))
    }

    pub fn webdav(endpoint: &str, user: &str, password: &str) -> Result<Self> {
        let b = services::Webdav::default().endpoint(endpoint).username(user).password(password);
        Ok(Self::from_operator(Operator::new(b)?))
    }

    /// Builds a remote from a saved connection and its secret (read from the Keychain by the
    /// caller). SFTP signs in with the key file or ssh-agent, so its secret is not used.
    pub fn connect(conn: &Connection, secret: &str) -> Result<Self> {
        let opt = |k: &str| conn.options.get(k).map(String::as_str).unwrap_or("");
        match conn.protocol {
            Protocol::Sftp => {
                let endpoint = if conn.host.contains("://") { conn.host.clone() } else { format!("ssh://{}", conn.host) };
                let key = Some(opt("key_path")).filter(|k| !k.is_empty());
                let root = if opt("root").is_empty() { "/" } else { opt("root") };
                Self::sftp(&endpoint, &conn.user, key, root, opt("known_hosts"))
            }
            Protocol::S3 => {
                let region = if opt("region").is_empty() { "us-east-1" } else { opt("region") };
                Self::s3(opt("bucket"), region, opt("endpoint"), &conn.user, secret)
            }
            Protocol::Webdav => {
                let endpoint = if conn.host.contains("://") { conn.host.clone() } else { format!("https://{}", conn.host) };
                Self::webdav(&endpoint, &conn.user, secret)
            }
        }
    }

    /// Entries of a folder, folders first then by name. The folder itself is not listed.
    pub fn list(&self, dir: &str) -> Result<Vec<RemoteEntry>> {
        let dir = dir_path(dir);
        let raw = self.rt.block_on(self.op.list(&dir))?;
        let mut out: Vec<RemoteEntry> = raw
            .into_iter()
            .filter(|e| e.path() != dir && e.path() != "/")
            .map(|e| RemoteEntry {
                name: e.name().trim_end_matches('/').to_string(),
                path: e.path().to_string(),
                is_dir: e.metadata().is_dir(),
                size: e.metadata().content_length(),
            })
            .collect();
        out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        Ok(out)
    }

    pub fn size_of(&self, path: &str) -> Result<u64> {
        Ok(self.rt.block_on(self.op.stat(path))?.content_length())
    }

    pub fn delete(&self, path: &str) -> Result<()> {
        Ok(self.rt.block_on(self.op.delete(path))?)
    }

    pub fn make_dir(&self, dir: &str) -> Result<()> {
        Ok(self.rt.block_on(self.op.create_dir(&dir_path(dir)))?)
    }

    /// Whether a remote path is a folder (a missing path is an error).
    pub fn is_dir(&self, path: &str) -> Result<bool> {
        match self.rt.block_on(self.op.stat(path)) {
            Ok(m) if m.is_dir() => Ok(true),
            Ok(_) => {
                // Some services report a folder as a file without the trailing slash.
                Ok(self.rt.block_on(self.op.stat(&dir_path(path))).map(|m| m.is_dir()).unwrap_or(false))
            }
            Err(e) if e.kind() == opendal::ErrorKind::NotFound => {
                Ok(self.rt.block_on(self.op.stat(&dir_path(path))).map(|m| m.is_dir())?)
            }
            Err(e) => Err(e.into()),
        }
    }

    /// BLAKE3 (hex) of a remote file, streamed back from the server in chunks.
    pub fn hash(&self, path: &str) -> Result<String> {
        let total = self.size_of(path)?;
        let mut h = blake3::Hasher::new();
        let mut at = 0u64;
        while at < total {
            let end = (at + CHUNK).min(total);
            let buf = self.rt.block_on(async { self.op.read_with(path).range(at..end).await })?;
            let bytes = buf.to_vec();
            if bytes.is_empty() {
                break;
            }
            h.update(&bytes);
            at += bytes.len() as u64;
        }
        if at != total {
            return Err(RemoteError::SizeMismatch { path: path.into(), expected: total, got: at });
        }
        Ok(h.finalize().to_hex().to_string())
    }

    fn can_append(&self) -> bool {
        self.op.info().capability().write_can_append
    }

    fn can_rename(&self) -> bool {
        self.op.info().capability().rename
    }

    /// Downloads `remote` to `local`, resuming a previous partial download. `keep_going` is asked
    /// with the byte count after every chunk; returning false cancels and keeps the partial file.
    pub fn download(&self, remote: &str, local: &Path, keep_going: &dyn Fn(u64) -> bool) -> Result<Outcome> {
        let total = self.size_of(remote)?;
        let part = PathBuf::from(format!("{}{PART}", local.display()));
        if let Some(d) = local.parent() {
            fs::create_dir_all(d)?;
        }
        let mut have = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        if have > total {
            fs::remove_file(&part)?; // a longer partial cannot belong to this file
            have = 0;
        }
        let resumed_from = have;
        let mut out = OpenOptions::new().create(true).append(true).open(&part)?;
        while have < total {
            if !keep_going(have) {
                return Err(RemoteError::Cancelled);
            }
            let end = (have + CHUNK).min(total);
            let buf = self.rt.block_on(async { self.op.read_with(remote).range(have..end).await })?;
            let bytes = buf.to_vec();
            if bytes.is_empty() {
                break;
            }
            out.write_all(&bytes)?;
            have += bytes.len() as u64;
        }
        out.flush()?;
        drop(out);
        let got = fs::metadata(&part)?.len();
        if got != total {
            return Err(RemoteError::SizeMismatch { path: remote.into(), expected: total, got });
        }
        fs::rename(&part, local)?;
        Ok(Outcome { bytes: total, resumed_from })
    }

    /// Uploads `local` to `remote`. A service that can rename writes to a `.tessera-part` file
    /// first, so an unfinished upload never sits under the real name (SFTP would otherwise leave a
    /// truncated file there). If it can also append, a later upload resumes the partial; if not,
    /// the partial is deleted on cancel and the next upload starts over. Services that cannot
    /// rename (S3, memory) write atomically in one object, so they need no part file.
    pub fn upload(&self, local: &Path, remote: &str, keep_going: &dyn Fn(u64) -> bool) -> Result<Outcome> {
        let total = fs::metadata(local)?.len();
        let use_part = self.can_rename();
        let resumable = self.can_append() && use_part;
        let target = if use_part { part_name(remote) } else { remote.to_string() };
        let mut done = 0u64;
        if resumable {
            let existing = self.size_of(&target).unwrap_or(0);
            done = if existing <= total { existing } else { 0 };
        }
        let resumed_from = done;
        let mut f = File::open(local)?;
        std::io::Seek::seek(&mut f, std::io::SeekFrom::Start(done))?;

        let result: Result<()> = self.rt.block_on(async {
            let mut w = if resumable {
                self.op.writer_with(&target).append(true).await?
            } else {
                self.op.writer(&target).await?
            };
            let mut buf = vec![0u8; CHUNK as usize];
            while done < total {
                if !keep_going(done) {
                    // Close what was written so far; a resumable target keeps it for next time,
                    // anything else would leave an unusable partial, so remove it.
                    w.close().await?;
                    if use_part && !resumable {
                        let _ = self.op.delete(&target).await;
                    }
                    return Err(RemoteError::Cancelled);
                }
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                w.write(buf[..n].to_vec()).await?;
                done += n as u64;
            }
            w.close().await?;
            Ok(())
        });
        result?;

        if use_part {
            // Replace any older complete copy, then move the finished partial into place.
            if self.rt.block_on(self.op.exists(remote)).unwrap_or(false) {
                self.rt.block_on(self.op.delete(remote))?;
            }
            self.rt.block_on(self.op.rename(&target, remote))?;
        }
        let got = self.size_of(remote)?;
        if got != total {
            return Err(RemoteError::SizeMismatch { path: remote.into(), expected: total, got });
        }
        Ok(Outcome { bytes: total, resumed_from })
    }
}

impl From<RemoteError> for std::io::Error {
    fn from(e: RemoteError) -> Self {
        match e {
            // The engine reads Interrupted as "cancelled": stop the job, keep the partial file.
            RemoteError::Cancelled => std::io::Error::new(std::io::ErrorKind::Interrupted, "cancelled"),
            RemoteError::Io(e) => e,
            other => std::io::Error::other(other.to_string()),
        }
    }
}

/// Lets the job engine run remote copies: same queue, pause, cancel and progress as local ones.
impl tessera_ops::Transport for Remote {
    fn list(&self, dir: &str) -> std::io::Result<Vec<tessera_ops::RemoteItem>> {
        Ok(Remote::list(self, dir)?
            .into_iter()
            .map(|e| tessera_ops::RemoteItem { name: e.name, path: e.path, is_dir: e.is_dir, size: e.size })
            .collect())
    }
    fn label(&self) -> String {
        self.label.clone()
    }
    fn make_dir(&self, dir: &str) -> std::io::Result<()> {
        Ok(Remote::make_dir(self, dir)?)
    }
    fn is_dir(&self, remote: &str) -> std::io::Result<bool> {
        Ok(Remote::is_dir(self, remote)?)
    }
    fn hash(&self, remote: &str) -> std::io::Result<String> {
        Ok(Remote::hash(self, remote)?)
    }
    fn download(&self, remote: &str, local: &Path, keep_going: &dyn Fn(u64) -> bool) -> std::io::Result<u64> {
        Ok(Remote::download(self, remote, local, keep_going)?.bytes)
    }
    fn upload(&self, local: &Path, remote: &str, keep_going: &dyn Fn(u64) -> bool) -> std::io::Result<u64> {
        Ok(Remote::upload(self, local, remote, keep_going)?.bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::sync::Arc;
    use tessera_ops::{Engine, JobKind, JobSpec, JobState, Transport};

    /// Slows every chunk so a test can cancel a transfer while it is in flight.
    struct Slow(Arc<Remote>);
    impl Transport for Slow {
        fn list(&self, d: &str) -> std::io::Result<Vec<tessera_ops::RemoteItem>> {
            Transport::list(&*self.0, d)
        }
        fn label(&self) -> String {
            Transport::label(&*self.0)
        }
        fn download(&self, r: &str, l: &Path, kg: &dyn Fn(u64) -> bool) -> std::io::Result<u64> {
            Ok(self.0.download(r, l, &|n| {
                std::thread::sleep(std::time::Duration::from_millis(60));
                kg(n)
            })?
            .bytes)
        }
        fn upload(&self, l: &Path, r: &str, kg: &dyn Fn(u64) -> bool) -> std::io::Result<u64> {
            Ok(self.0.upload(l, r, &|n| {
                std::thread::sleep(std::time::Duration::from_millis(60));
                kg(n)
            })?
            .bytes)
        }
    }

    #[test]
    fn the_engine_downloads_and_uploads_through_a_remote_with_progress() {
        let data = big(9 * 1024 * 1024 + 5);
        let (rd, remote) = remote_with(&[("d.bin", &data)]);
        let remote = Arc::new(remote);
        let engine = Engine::new();
        let out = tempfile::tempdir().unwrap();

        let h = engine.submit(JobSpec::remote(
            JobKind::Download,
            remote.clone(),
            vec![PathBuf::from("d.bin")],
            out.path().to_path_buf(),
        ));
        let report = h.wait();
        assert!(!report.cancelled && report.failures().count() == 0, "{report:?}");
        let p = h.progress();
        assert_eq!((p.state, p.bytes_done, p.items_done, p.items_failed), (JobState::Done, data.len() as u64, 1, 0));
        assert_eq!(fs::read(out.path().join("d.bin")).unwrap(), data);

        let up = out.path().join("d.bin");
        let h = engine.submit(JobSpec::remote(JobKind::Upload, remote.clone(), vec![up], PathBuf::from("/sub")));
        assert_eq!(h.wait().failures().count(), 0);
        assert_eq!(fs::read(rd.path().join("sub/d.bin")).unwrap(), data);
        assert_eq!(h.progress().bytes_done, data.len() as u64);
    }

    #[test]
    fn cancelling_a_remote_job_keeps_the_partial_and_a_second_job_resumes_it() {
        let data = big(20 * 1024 * 1024);
        let (_rd, remote) = remote_with(&[("d.bin", &data)]);
        let slow: Arc<dyn Transport> = Arc::new(Slow(Arc::new(remote)));
        let engine = Engine::new();
        let out = tempfile::tempdir().unwrap();

        let h = engine.submit(JobSpec::remote(JobKind::Download, slow.clone(), vec![PathBuf::from("d.bin")], out.path().to_path_buf()));
        while h.progress().bytes_done == 0 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        h.cancel();
        let report = h.wait();
        assert!(report.cancelled);
        assert!(!out.path().join("d.bin").exists(), "a cancelled download must not look finished");
        let partial = fs::metadata(out.path().join("d.bin.tessera-part")).unwrap().len();
        assert!(partial > 0 && partial < data.len() as u64, "partial was {partial}");

        let h2 = engine.submit(JobSpec::remote(JobKind::Download, slow, vec![PathBuf::from("d.bin")], out.path().to_path_buf()));
        assert!(!h2.wait().cancelled);
        assert_eq!(fs::read(out.path().join("d.bin")).unwrap(), data, "resumed file must be byte-identical");
    }

    #[test]
    fn a_remote_failure_is_isolated_to_its_item() {
        let (_rd, remote) = remote_with(&[("ok.txt", b"fine")]);
        let engine = Engine::new();
        let out = tempfile::tempdir().unwrap();
        let h = engine.submit(JobSpec::remote(
            JobKind::Download,
            Arc::new(remote),
            vec![PathBuf::from("missing.txt"), PathBuf::from("ok.txt")],
            out.path().to_path_buf(),
        ));
        let report = h.wait();
        assert_eq!(report.failures().count(), 1);
        assert_eq!(fs::read(out.path().join("ok.txt")).unwrap(), b"fine", "the good item still copied");
    }

    fn big(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i.wrapping_mul(31) % 251) as u8).collect()
    }

    fn remote_with(files: &[(&str, &[u8])]) -> (tempfile::TempDir, Remote) {
        let d = tempfile::tempdir().unwrap();
        for (p, b) in files {
            let full = d.path().join(p);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(full, b).unwrap();
        }
        let r = Remote::local(d.path()).unwrap();
        (d, r)
    }

    #[test]
    fn lists_folders_first_and_not_itself() {
        let (_d, r) = remote_with(&[("b.txt", b"1"), ("a/inner", b"22"), ("Z.txt", b"333")]);
        let es = r.list("/").unwrap();
        let names: Vec<_> = es.iter().map(|e| (e.name.as_str(), e.is_dir, e.size)).collect();
        assert_eq!(names, [("a", true, 0), ("b.txt", false, 1), ("Z.txt", false, 3)], "{es:?}");
        let inner = r.list("a").unwrap();
        assert_eq!(inner.len(), 1);
        assert_eq!(inner[0].name, "inner");
    }

    #[test]
    fn download_round_trips_and_leaves_no_partial_file() {
        let data = big(9 * 1024 * 1024 + 123); // spans three chunks
        let (_d, r) = remote_with(&[("f.bin", &data)]);
        let out = tempfile::tempdir().unwrap();
        let dest = out.path().join("sub/f.bin");
        let o = r.download("f.bin", &dest, &|_| true).unwrap();
        assert_eq!((o.bytes, o.resumed_from), (data.len() as u64, 0));
        assert_eq!(fs::read(&dest).unwrap(), data);
        assert!(!out.path().join("sub/f.bin.tessera-part").exists());
    }

    #[test]
    fn cancelled_download_keeps_the_partial_and_the_next_call_resumes_it() {
        let data = big(9 * 1024 * 1024 + 123);
        let (_d, r) = remote_with(&[("f.bin", &data)]);
        let out = tempfile::tempdir().unwrap();
        let dest = out.path().join("f.bin");

        let calls = Cell::new(0);
        let err = r
            .download("f.bin", &dest, &|_| {
                calls.set(calls.get() + 1);
                calls.get() <= 2 // let two chunks through, then cancel
            })
            .unwrap_err();
        assert!(matches!(err, RemoteError::Cancelled));
        assert!(!dest.exists(), "an unfinished download must not look finished");
        let partial = fs::metadata(out.path().join("f.bin.tessera-part")).unwrap().len();
        assert_eq!(partial, 2 * CHUNK);

        let o = r.download("f.bin", &dest, &|_| true).unwrap();
        assert_eq!(o.resumed_from, 2 * CHUNK);
        assert_eq!(fs::read(&dest).unwrap(), data, "resumed file must be byte-identical");
    }

    #[test]
    fn a_partial_longer_than_the_source_is_discarded() {
        let (_d, r) = remote_with(&[("f.bin", b"short")]);
        let out = tempfile::tempdir().unwrap();
        fs::write(out.path().join("f.bin.tessera-part"), b"much longer than the source").unwrap();
        let o = r.download("f.bin", &out.path().join("f.bin"), &|_| true).unwrap();
        assert_eq!(o.resumed_from, 0);
        assert_eq!(fs::read(out.path().join("f.bin")).unwrap(), b"short");
    }

    #[test]
    fn upload_round_trips_with_a_resumable_service() {
        let data = big(9 * 1024 * 1024 + 7);
        let (d, r) = remote_with(&[]);
        let src = tempfile::tempdir().unwrap();
        let f = src.path().join("up.bin");
        fs::write(&f, &data).unwrap();
        let o = r.upload(&f, "up.bin", &|_| true).unwrap();
        assert_eq!(o.bytes, data.len() as u64);
        assert_eq!(fs::read(d.path().join("up.bin")).unwrap(), data);
        assert!(!d.path().join("up.bin.tessera-part").exists());
    }

    #[test]
    fn cancelled_upload_resumes_and_ends_byte_identical() {
        let data = big(9 * 1024 * 1024 + 7);
        let (d, r) = remote_with(&[]);
        let src = tempfile::tempdir().unwrap();
        let f = src.path().join("up.bin");
        fs::write(&f, &data).unwrap();

        let calls = Cell::new(0);
        let err = r
            .upload(&f, "up.bin", &|_| {
                calls.set(calls.get() + 1);
                calls.get() <= 2
            })
            .unwrap_err();
        assert!(matches!(err, RemoteError::Cancelled));
        assert!(!d.path().join("up.bin").exists(), "unfinished upload must not look finished");
        assert_eq!(fs::metadata(d.path().join("up.bin.tessera-part")).unwrap().len(), 2 * CHUNK);

        let o = r.upload(&f, "up.bin", &|_| true).unwrap();
        assert_eq!(o.resumed_from, 2 * CHUNK);
        assert_eq!(fs::read(d.path().join("up.bin")).unwrap(), data);
    }

    #[test]
    fn upload_replaces_an_existing_file() {
        let (d, r) = remote_with(&[("up.bin", b"old contents that are longer")]);
        let src = tempfile::tempdir().unwrap();
        let f = src.path().join("up.bin");
        fs::write(&f, b"new").unwrap();
        r.upload(&f, "up.bin", &|_| true).unwrap();
        assert_eq!(fs::read(d.path().join("up.bin")).unwrap(), b"new");
    }

    fn conn(protocol: Protocol, host: &str, options: &[(&str, &str)]) -> Connection {
        Connection {
            name: "t".into(),
            protocol,
            host: host.into(),
            user: "user".into(),
            options: options.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        }
    }

    #[test]
    fn connections_build_a_remote_for_each_protocol_without_touching_the_network() {
        let s3 = conn(Protocol::S3, "", &[("bucket", "b"), ("endpoint", "http://127.0.0.1:9"), ("region", "us-east-1")]);
        assert!(Remote::connect(&s3, "secret").is_ok());
        assert!(Remote::connect(&conn(Protocol::Webdav, "dav.example.test", &[]), "pw").is_ok());
        assert!(Remote::connect(&conn(Protocol::Sftp, "nas.example.test", &[("root", "/srv")]), "").is_ok());
        // S3 without a bucket is a configuration error, reported rather than panicking.
        assert!(Remote::connect(&conn(Protocol::S3, "", &[]), "secret").is_err());
    }

    #[test]
    fn an_unreachable_s3_endpoint_fails_cleanly_instead_of_hanging() {
        let s3 = conn(Protocol::S3, "", &[("bucket", "b"), ("endpoint", "http://127.0.0.1:9"), ("region", "us-east-1")]);
        let r = Remote::connect(&s3, "secret").unwrap();
        let started = std::time::Instant::now();
        assert!(r.list("/").is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(60), "listing an unreachable endpoint took too long");
    }

    #[test]
    fn memory_service_works_without_resume() {
        let r = Remote::memory().unwrap();
        let src = tempfile::tempdir().unwrap();
        let f = src.path().join("m.bin");
        let data = big(5 * 1024 * 1024);
        fs::write(&f, &data).unwrap();
        r.upload(&f, "m.bin", &|_| true).unwrap();
        assert_eq!(r.size_of("m.bin").unwrap(), data.len() as u64);
        let out = src.path().join("back.bin");
        r.download("m.bin", &out, &|_| true).unwrap();
        assert_eq!(fs::read(out).unwrap(), data);
        r.delete("m.bin").unwrap();
        assert!(r.size_of("m.bin").is_err());
    }
}
