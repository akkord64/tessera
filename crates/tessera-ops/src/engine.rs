//! The job engine: a single worker thread running queued jobs one at a time. Each job can be
//! paused, resumed and cancelled, and one failing item never aborts the rest.
use crate::copy::{self, ConflictPolicy, Gate};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Sender},
        Arc, Condvar, Mutex,
    },
    thread,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    Copy,
    Move,
    /// Permanent delete. Trash needs AppKit and lives in the UI-side glue.
    Delete,
    /// Remote file to a local folder (sources are remote paths). Needs a transport.
    Download,
    /// Local file to a remote folder (`dest_dir` is a remote path). Needs a transport.
    Upload,
}

/// How remote transfers reach the engine. `tessera-remote` implements it; the engine knows
/// nothing about protocols. `keep_going` is called with the bytes moved so far: it blocks while
/// the job is paused and returns false once it is cancelled, which the transport must honor by
/// returning `ErrorKind::Interrupted` and keeping any partial file for resume.
pub trait Transport: Send + Sync {
    /// Entries of a remote folder (not including the folder itself).
    fn list(&self, dir: &str) -> io::Result<Vec<RemoteItem>>;
    /// A short name for the connection, shown in the pane's title.
    fn label(&self) -> String;
    fn download(&self, remote: &str, local: &Path, keep_going: &dyn Fn(u64) -> bool) -> io::Result<u64>;
    fn upload(&self, local: &Path, remote: &str, keep_going: &dyn Fn(u64) -> bool) -> io::Result<u64>;
    /// Creates a remote folder (and missing parents). Needed to upload folders.
    fn make_dir(&self, _dir: &str) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "this connection cannot create folders"))
    }
    /// Whether a remote path is a folder. Needed to download folders; the default says no.
    fn is_dir(&self, _remote: &str) -> io::Result<bool> {
        Ok(false)
    }
    /// BLAKE3 (hex) of a remote file's content, read back from the server. Needed to verify.
    fn hash(&self, _remote: &str) -> io::Result<String> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "this connection cannot checksum files"))
    }
}

/// One entry of a remote folder listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteItem {
    pub name: String,
    /// Full remote path, usable in further `list` and transfer calls.
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
}

/// A shared transport handle that can sit inside a (Debug, Clone) job spec.
#[derive(Clone)]
pub struct TransportRef(pub Arc<dyn Transport>);

impl std::fmt::Debug for TransportRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TransportRef")
    }
}

#[derive(Debug, Clone)]
pub struct JobSpec {
    pub kind: JobKind,
    pub sources: Vec<PathBuf>,
    pub dest_dir: Option<PathBuf>,
    pub conflict: ConflictPolicy,
    /// Re-read the destination after copying and compare BLAKE3 hashes.
    pub verify: bool,
    pub start_paused: bool,
    /// Try an instant APFS clone before copying bytes. Turn off to force the chunked path.
    pub allow_clone: bool,
    /// Required for `Download` and `Upload`, ignored otherwise.
    pub transport: Option<TransportRef>,
}

impl JobSpec {
    pub fn new(kind: JobKind, sources: Vec<PathBuf>, dest_dir: Option<PathBuf>) -> Self {
        Self {
            kind,
            sources,
            dest_dir,
            conflict: ConflictPolicy::KeepBoth,
            verify: false,
            start_paused: false,
            allow_clone: true,
            transport: None,
        }
    }

    /// A remote transfer job; `kind` must be `Download` or `Upload`.
    pub fn remote(kind: JobKind, transport: Arc<dyn Transport>, sources: Vec<PathBuf>, dest_dir: PathBuf) -> Self {
        let mut s = Self::new(kind, sources, Some(dest_dir));
        s.transport = Some(TransportRef(transport));
        s
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    Queued,
    Running,
    Paused,
    Done,
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct Progress {
    pub state: JobState,
    pub bytes_done: u64,
    pub items_done: usize,
    pub items_failed: usize,
}

#[derive(Debug, Clone)]
pub struct ItemResult {
    pub path: PathBuf,
    /// None means success (or an intentional skip).
    pub error: Option<String>,
    /// Where a copied or moved item ended up, which can differ from the requested name when a
    /// conflict policy renames it. None for deletes, skips, remote transfers and failures.
    pub dest: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct JobReport {
    pub results: Vec<ItemResult>,
    pub cancelled: bool,
}

impl JobReport {
    pub fn failures(&self) -> impl Iterator<Item = &ItemResult> {
        self.results.iter().filter(|r| r.error.is_some())
    }
}

struct Ctl {
    paused: bool,
    cancelled: bool,
    started: bool,
    report: Option<JobReport>,
}

struct Inner {
    spec: JobSpec,
    ctl: Mutex<Ctl>,
    cv: Condvar,
    bytes: AtomicU64,
    items_done: AtomicUsize,
    items_failed: AtomicUsize,
}

impl Inner {
    /// Blocks while paused. Returns false once cancelled.
    fn proceed(&self) -> bool {
        let mut c = self.ctl.lock().unwrap();
        loop {
            if c.cancelled {
                return false;
            }
            if !c.paused {
                return true;
            }
            c = self.cv.wait(c).unwrap();
        }
    }
}

#[derive(Clone)]
pub struct JobHandle(Arc<Inner>);

impl JobHandle {
    pub fn pause(&self) {
        self.0.ctl.lock().unwrap().paused = true;
    }
    pub fn resume(&self) {
        self.0.ctl.lock().unwrap().paused = false;
        self.0.cv.notify_all();
    }
    pub fn cancel(&self) {
        self.0.ctl.lock().unwrap().cancelled = true;
        self.0.cv.notify_all();
    }
    pub fn progress(&self) -> Progress {
        let c = self.0.ctl.lock().unwrap();
        let state = if c.report.is_some() {
            if c.cancelled { JobState::Cancelled } else { JobState::Done }
        } else if !c.started {
            JobState::Queued
        } else if c.paused {
            JobState::Paused
        } else {
            JobState::Running
        };
        Progress {
            state,
            bytes_done: self.0.bytes.load(Ordering::Relaxed),
            items_done: self.0.items_done.load(Ordering::Relaxed),
            items_failed: self.0.items_failed.load(Ordering::Relaxed),
        }
    }
    /// Blocks until the job finishes or is cancelled.
    pub fn wait(&self) -> JobReport {
        let mut c = self.0.ctl.lock().unwrap();
        loop {
            if let Some(r) = &c.report {
                return r.clone();
            }
            c = self.0.cv.wait(c).unwrap();
        }
    }
}

pub struct Engine {
    tx: Sender<Arc<Inner>>,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel::<Arc<Inner>>();
        thread::spawn(move || {
            for job in rx {
                run_job(&job);
            }
        });
        Self { tx }
    }

    pub fn submit(&self, spec: JobSpec) -> JobHandle {
        let inner = Arc::new(Inner {
            ctl: Mutex::new(Ctl { paused: spec.start_paused, cancelled: false, started: false, report: None }),
            spec,
            cv: Condvar::new(),
            bytes: AtomicU64::new(0),
            items_done: AtomicUsize::new(0),
            items_failed: AtomicUsize::new(0),
        });
        self.tx.send(inner.clone()).expect("worker alive");
        JobHandle(inner)
    }
}

fn run_job(job: &Arc<Inner>) {
    job.ctl.lock().unwrap().started = true;
    let mut results = Vec::new();
    for src in &job.spec.sources {
        if !job.proceed() {
            break;
        }
        let res = run_item(job, src);
        let (err, dest) = match res {
            Ok(d) => (None, d),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => break,
            Err(e) => {
                job.items_failed.fetch_add(1, Ordering::Relaxed);
                (Some(e.to_string()), None)
            }
        };
        job.items_done.fetch_add(1, Ordering::Relaxed);
        results.push(ItemResult { path: src.clone(), error: err, dest });
    }
    let mut c = job.ctl.lock().unwrap();
    let cancelled = c.cancelled;
    c.report = Some(JobReport { results, cancelled });
    drop(c);
    job.cv.notify_all();
}

/// Runs one item. For a copy or move, returns where it ended up.
fn run_item(job: &Inner, src: &Path) -> io::Result<Option<PathBuf>> {
    match job.spec.kind {
        JobKind::Delete => {
            let md = fs::symlink_metadata(src)?;
            if md.is_dir() { fs::remove_dir_all(src) } else { fs::remove_file(src) }?;
            Ok(None)
        }
        JobKind::Download | JobKind::Upload => run_remote_item(job, src).map(|()| None),
        JobKind::Copy | JobKind::Move => {
            let dir = job.spec.dest_dir.as_deref().ok_or_else(|| io::Error::other("no destination"))?;
            let name = src.file_name().ok_or_else(|| io::Error::other("no file name"))?;
            // Copying or moving a folder into itself would recurse without end (or lose it).
            if fs::symlink_metadata(src)?.is_dir() {
                if let (Ok(s), Ok(d)) = (fs::canonicalize(src), fs::canonicalize(dir)) {
                    if d.starts_with(&s) {
                        return Err(io::Error::other("cannot copy or move a folder into itself"));
                    }
                }
            }
            let Some(dst) = resolve_conflict(src, &dir.join(name), job.spec.conflict)? else {
                return Ok(None); // skipped on purpose
            };
            if job.spec.kind == JobKind::Move {
                match fs::rename(src, &dst) {
                    Ok(()) => return Ok(Some(dst)),
                    Err(e) if e.raw_os_error() == Some(18) => {} // EXDEV: fall through to copy+delete
                    Err(e) => return Err(e),
                }
            }
            let failures = copy_tree(job, src, &dst)?;
            if failures > 0 {
                return Err(io::Error::other(format!("{failures} item(s) inside failed to copy")));
            }
            if job.spec.kind == JobKind::Move {
                let md = fs::symlink_metadata(src)?;
                if md.is_dir() { fs::remove_dir_all(src)? } else { fs::remove_file(src)? }
            }
            Ok(Some(dst))
        }
    }
}

/// One file over a transport. Folders are not supported yet and fail with a clear message.
/// A name a remote server returned is only ever used as a single path component. A hostile or
/// buggy server could send `..` or `a/b` to make a download write outside its destination.
fn safe_remote_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains('/') && !name.contains('\0')
}

/// One file over a transport, with byte accounting and, when the job asks, a checksum compare of
/// the local copy against what the server holds.
fn transfer_file(job: &Inner, t: &Arc<dyn Transport>, kind: JobKind, local: &Path, remote: &str) -> io::Result<()> {
    // Byte accounting across chunks: add only what is new since the last report.
    let last = std::sync::atomic::AtomicU64::new(0);
    let keep_going = |n: u64| -> bool {
        let prev = last.swap(n, Ordering::Relaxed);
        job.bytes.fetch_add(n.saturating_sub(prev), Ordering::Relaxed);
        job.proceed()
    };
    let total = match kind {
        JobKind::Download => t.download(remote, local, &keep_going)?,
        _ => t.upload(local, remote, &keep_going)?,
    };
    let prev = last.load(Ordering::Relaxed);
    job.bytes.fetch_add(total.saturating_sub(prev), Ordering::Relaxed);
    if job.spec.verify {
        let want = t.hash(remote)?;
        let got = copy::hash_file(local)?.to_hex().to_string();
        if want != got {
            if kind == JobKind::Download {
                let _ = fs::remove_file(local); // never leave a corrupt copy that looks fine
            }
            return Err(io::Error::other(format!("checksum mismatch for {remote}")));
        }
    }
    Ok(())
}

/// Downloads a remote folder into `local_dir`. Returns how many items inside failed; a pause or
/// cancel (`Interrupted`) stops everything at once.
fn download_tree(job: &Inner, t: &Arc<dyn Transport>, remote_dir: &str, local_dir: &Path) -> io::Result<usize> {
    fs::create_dir_all(local_dir)?;
    let mut failures = 0;
    for item in t.list(remote_dir)? {
        if !job.proceed() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        if !safe_remote_name(&item.name) {
            failures += 1;
            continue;
        }
        let dst = local_dir.join(&item.name);
        let r = if item.is_dir {
            download_tree(job, t, &item.path, &dst).map(|f| failures += f)
        } else {
            transfer_file(job, t, JobKind::Download, &dst, &item.path)
        };
        match r {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => return Err(e),
            Err(_) => failures += 1,
        }
    }
    Ok(failures)
}

/// Uploads a local folder to `remote_dir`. Symlinks are not followed and count as failures, so a
/// link is never silently dropped or followed out of the tree.
fn upload_tree(job: &Inner, t: &Arc<dyn Transport>, local_dir: &Path, remote_dir: &str) -> io::Result<usize> {
    t.make_dir(remote_dir)?;
    let mut failures = 0;
    let mut entries: Vec<_> = fs::read_dir(local_dir)?.collect::<io::Result<_>>()?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        if !job.proceed() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let name = e.file_name().to_string_lossy().into_owned();
        let remote = format!("{}/{}", remote_dir.trim_end_matches('/'), name);
        let ft = match e.file_type() {
            Ok(ft) => ft,
            Err(_) => {
                failures += 1;
                continue;
            }
        };
        let r = if ft.is_symlink() {
            Err(io::Error::other("symlinks are not uploaded"))
        } else if ft.is_dir() {
            upload_tree(job, t, &e.path(), &remote).map(|f| failures += f)
        } else {
            transfer_file(job, t, JobKind::Upload, &e.path(), &remote)
        };
        match r {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => return Err(e),
            Err(_) => failures += 1,
        }
    }
    Ok(failures)
}

/// One top-level item of a remote job: a file or a whole folder.
fn run_remote_item(job: &Inner, src: &Path) -> io::Result<()> {
    let t = &job.spec.transport.as_ref().ok_or_else(|| io::Error::other("no transport for a remote job"))?.0;
    let dir = job.spec.dest_dir.as_deref().ok_or_else(|| io::Error::other("no destination"))?;
    let name = src.file_name().ok_or_else(|| io::Error::other("no file name"))?;

    let failures = match job.spec.kind {
        JobKind::Download => {
            let remote = src.to_string_lossy().into_owned();
            // The remote item's own name picks the local name; the conflict policy then applies
            // as for any local copy (a remote file has no local time to compare, so
            // "replace if newer" keeps both instead).
            let policy = match job.spec.conflict {
                ConflictPolicy::ReplaceIfNewer => ConflictPolicy::KeepBoth,
                p => p,
            };
            let want = dir.join(name);
            let dst = match fs::symlink_metadata(&want) {
                Err(_) => want,
                Ok(_) => match resolve_conflict(Path::new("/dev/null"), &want, policy)? {
                    Some(d) => d,
                    None => return Ok(()),
                },
            };
            if t.is_dir(&remote)? {
                download_tree(job, t, &remote, &dst)?
            } else {
                return transfer_file(job, t, JobKind::Download, &dst, &remote);
            }
        }
        _ => {
            let remote = format!("{}/{}", dir.to_string_lossy().trim_end_matches('/'), name.to_string_lossy());
            if fs::symlink_metadata(src)?.is_dir() {
                upload_tree(job, t, src, &remote)?
            } else {
                return transfer_file(job, t, JobKind::Upload, src, &remote);
            }
        }
    };
    if failures > 0 {
        return Err(io::Error::other(format!("{failures} item(s) inside failed to transfer")));
    }
    Ok(())
}

/// Decides the real destination. `None` means skip this item.
fn resolve_conflict(src: &Path, dst: &Path, policy: ConflictPolicy) -> io::Result<Option<PathBuf>> {
    if fs::symlink_metadata(dst).is_err() {
        return Ok(Some(dst.to_path_buf()));
    }
    match policy {
        ConflictPolicy::Skip => Ok(None),
        ConflictPolicy::Replace => {
            remove_any(dst)?;
            Ok(Some(dst.to_path_buf()))
        }
        ConflictPolicy::ReplaceIfNewer => {
            let newer = fs::metadata(src)?.modified()? > fs::metadata(dst)?.modified()?;
            if newer {
                remove_any(dst)?;
                Ok(Some(dst.to_path_buf()))
            } else {
                Ok(None)
            }
        }
        ConflictPolicy::KeepBoth => {
            let stem = dst.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let ext = dst.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
            let parent = dst.parent().unwrap_or(Path::new("."));
            for n in 1.. {
                let tag = if n == 1 { " copy".to_string() } else { format!(" copy {n}") };
                let cand = parent.join(format!("{stem}{tag}{ext}"));
                if fs::symlink_metadata(&cand).is_err() {
                    return Ok(Some(cand));
                }
            }
            unreachable!()
        }
    }
}

fn remove_any(p: &Path) -> io::Result<()> {
    if fs::symlink_metadata(p)?.is_dir() { fs::remove_dir_all(p) } else { fs::remove_file(p) }
}

/// Copies a file or folder tree. Returns how many nested items failed; the rest still copy.
/// `Err(Interrupted)` means the job was cancelled.
fn copy_tree(job: &Inner, src: &Path, dst: &Path) -> io::Result<usize> {
    let md = fs::symlink_metadata(src)?;
    if md.file_type().is_symlink() {
        let target = fs::read_link(src)?;
        std::os::unix::fs::symlink(target, dst)?;
        return Ok(0);
    }
    if md.is_dir() {
        fs::create_dir(dst)?;
        let mut failures = 0;
        for de in fs::read_dir(src)? {
            let de = match de {
                Ok(d) => d,
                Err(_) => {
                    failures += 1;
                    continue;
                }
            };
            match copy_tree(job, &de.path(), &dst.join(de.file_name())) {
                Ok(f) => failures += f,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => return Err(e),
                Err(_) => failures += 1,
            }
        }
        // Folder metadata last, so a read-only source folder doesn't block writing into the copy.
        let _ = copy::copy_metadata(src, dst);
        return Ok(failures);
    }
    let gate = Gate { proceed: &|| job.proceed(), on_bytes: &|n| {
        job.bytes.fetch_add(n, Ordering::Relaxed);
    } };
    let src_hash = copy::copy_file(src, dst, job.spec.verify, job.spec.allow_clone, &gate)?;
    if let Some(expected) = src_hash {
        if copy::hash_file(dst)? != expected {
            let _ = fs::remove_file(dst);
            return Err(io::Error::other(format!("checksum mismatch: {}", src.display())));
        }
    }
    Ok(0)
}
