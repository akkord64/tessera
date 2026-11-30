//! Single-file copy primitives. Data is copied in chunks so a job can pause or cancel mid-file;
//! metadata (xattrs, ACLs, mode, times) is carried over with copyfile(3).
use std::{
    ffi::{c_char, c_int, c_void, CString},
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::ffi::OsStrExt,
    path::Path,
};

extern "C" {
    fn clonefile(src: *const c_char, dst: *const c_char, flags: u32) -> c_int;
    fn copyfile(from: *const c_char, to: *const c_char, state: *mut c_void, flags: u32) -> c_int;
}

// copyfile flags: ACL | STAT | XATTR
const COPYFILE_METADATA: u32 = (1 << 0) | (1 << 1) | (1 << 2);
const COPYFILE_DATA: u32 = 1 << 3;
const COPYFILE_ALL: u32 = COPYFILE_METADATA | COPYFILE_DATA;
/// Fail instead of replacing an existing destination.
const COPYFILE_EXCL: u32 = 1 << 17;
/// Files up to this size copy in one copyfile(3) call.
const SMALL_FILE: u64 = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictPolicy {
    Skip,
    Replace,
    KeepBoth,
    ReplaceIfNewer,
}

fn cstr(p: &Path) -> io::Result<CString> {
    CString::new(p.as_os_str().as_bytes()).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))
}

/// Copies metadata (xattrs, ACLs, mode, timestamps) from `src` to `dst`.
pub fn copy_metadata(src: &Path, dst: &Path) -> io::Result<()> {
    let (s, d) = (cstr(src)?, cstr(dst)?);
    let r = unsafe { copyfile(s.as_ptr(), d.as_ptr(), std::ptr::null_mut(), COPYFILE_METADATA) };
    if r == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// Instant copy-on-write clone (same APFS volume). Preserves everything.
pub fn try_clone(src: &Path, dst: &Path) -> io::Result<()> {
    let (s, d) = (cstr(src)?, cstr(dst)?);
    let r = unsafe { clonefile(s.as_ptr(), d.as_ptr(), 0) };
    if r == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

pub struct Gate<'a> {
    /// Called between chunks: blocks while paused, returns false if cancelled.
    pub proceed: &'a dyn Fn() -> bool,
    pub on_bytes: &'a dyn Fn(u64),
}

const CHUNK: usize = 4 * 1024 * 1024;

/// Copies `src` to `dst` (which must not exist). Returns the BLAKE3 hash of the bytes read
/// when `hash` is set. Removes a partial `dst` on error or cancel.
pub fn copy_file(src: &Path, dst: &Path, hash: bool, allow_clone: bool, gate: &Gate) -> io::Result<Option<blake3::Hash>> {
    if !(gate.proceed)() {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
    }
    // Fast path: instant clone. A cloned file is byte-identical by construction, so hash the
    // source only if the caller wants verification.
    if allow_clone && try_clone(src, dst).is_ok() {
        let len = fs::metadata(dst).map(|m| m.len()).unwrap_or(0);
        (gate.on_bytes)(len);
        return Ok(if hash { Some(hash_file(src)?) } else { None });
    }
    // Small files without verification: one copyfile(3) call moves data and metadata together,
    // like cp does, which avoids the extra opens and lookups of the chunked path. A small file is
    // too short to need pausing mid-file.
    if !hash {
        if let Some(len) = fs::metadata(src).ok().filter(|m| m.is_file() && m.len() <= SMALL_FILE).map(|m| m.len()) {
            let (s, d) = (cstr(src)?, cstr(dst)?);
            let r = unsafe { copyfile(s.as_ptr(), d.as_ptr(), std::ptr::null_mut(), COPYFILE_ALL | COPYFILE_EXCL) };
            if r == 0 {
                (gate.on_bytes)(len);
                return Ok(None);
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::AlreadyExists {
                let _ = fs::remove_file(dst); // never delete a file that was already there
            }
            return Err(e);
        }
    }
    let result = (|| {
        let mut r = File::open(src)?;
        let mut w = fs::OpenOptions::new().write(true).create_new(true).open(dst)?;
        let mut h = hash.then(blake3::Hasher::new);
        // Size the buffer to the file: one more byte than its length lets a small file finish in a
        // single read, and a big file still moves in 4 MiB chunks.
        let want = r.metadata().map(|m| m.len()).unwrap_or(CHUNK as u64).saturating_add(1);
        let mut buf = vec![0u8; (want as usize).clamp(4096, CHUNK)];
        loop {
            if !(gate.proceed)() {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
            }
            let n = r.read(&mut buf)?;
            if n == 0 {
                break;
            }
            w.write_all(&buf[..n])?;
            if let Some(h) = h.as_mut() {
                h.update(&buf[..n]);
            }
            (gate.on_bytes)(n as u64);
        }
        w.flush()?;
        drop(w);
        copy_metadata(src, dst)?;
        Ok(h.map(|h| h.finalize()))
    })();
    if result.is_err() {
        let _ = fs::remove_file(dst);
    }
    result
}

pub fn hash_file(p: &Path) -> io::Result<blake3::Hash> {
    let mut f = File::open(p)?;
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize())
}
