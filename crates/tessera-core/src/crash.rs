//! Crash reports, kept on this machine. A panic hook writes one text file per crash (message,
//! place, thread, backtrace, version); nothing is sent anywhere. The next launch can offer the
//! user those files.
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// Installs a panic hook that writes a report into `dir` and then runs the previous hook.
pub fn install(dir: PathBuf, version: &'static str) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = write_report(&dir, version, info);
        previous(info);
    }));
}

fn write_report(dir: &Path, version: &str, info: &std::panic::PanicHookInfo<'_>) -> std::io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let thread = std::thread::current();
    let msg = info
        .payload()
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| info.payload().downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "non-text panic".into());
    let place = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_else(|| "unknown".into());
    let body = format!(
        "Tessera {version} crashed\nthread: {}\nwhere: {place}\nmessage: {msg}\n\nbacktrace:\n{}\n",
        thread.name().unwrap_or("unnamed"),
        std::backtrace::Backtrace::force_capture()
    );
    // Millisecond stamp plus thread id keeps simultaneous crashes from overwriting each other.
    let path = dir.join(format!("crash-{now}-{:?}.txt", thread.id()).replace(['(', ')'], ""));
    fs::write(&path, body)?;
    Ok(path)
}

/// Crash reports waiting in `dir`, oldest first.
pub fn pending(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("crash-") && n.ends_with(".txt")))
        .collect();
    v.sort();
    v
}

/// Whether this process can read a folder macOS protects without Full Disk Access. `probe`
/// is a path that exists on every Mac but is readable only with that permission.
pub fn can_read(probe: &Path) -> bool {
    fs::read_dir(probe).is_ok() || fs::File::open(probe).is_ok()
}

/// The standard probe: Safari's data folder, which TCC protects.
pub fn full_disk_access() -> bool {
    std::env::var_os("HOME").map(|h| can_read(&Path::new(&h).join("Library/Safari"))).unwrap_or(false)
}
