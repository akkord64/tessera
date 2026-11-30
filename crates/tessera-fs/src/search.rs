//! File search by name, two ways. `walk_search` scans a folder tree directly: it needs no index,
//! so it works anywhere, and is the default for searching inside a pane. `spotlight_search` asks
//! `mdfind` for a global search when Spotlight has an index. Both return ranked hits and are
//! bounded by a hit cap and a time limit, so neither can run away.
use std::{
    collections::VecDeque,
    ffi::OsStr,
    io::{self, BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

#[derive(Debug, Clone)]
pub struct Query {
    pub text: String,
    pub scope: PathBuf,
    pub include_hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub path: PathBuf,
    /// 0 exact name, 1 prefix, 2 start of a word, 3 contains, 4 fuzzy (letters in order).
    pub rank: u8,
}

#[derive(Debug, Default)]
pub struct SearchResult {
    pub hits: Vec<Hit>,
    /// More matches existed than were returned.
    pub truncated: bool,
    /// The time limit ended the search early.
    pub timed_out: bool,
}

/// How well a file name matches the query, or None when it does not.
pub fn rank(name: &str, query: &str) -> Option<u8> {
    let (n, q) = (name.to_lowercase(), query.trim().to_lowercase());
    if q.is_empty() {
        return None;
    }
    if n == q || n.rsplit_once('.').is_some_and(|(stem, _)| stem == q) {
        return Some(0);
    }
    if n.starts_with(&q) {
        return Some(1);
    }
    let starts_word = n.match_indices(&q).any(|(i, _)| {
        i == 0 || !n[..i].chars().next_back().is_some_and(|c| c.is_alphanumeric())
    });
    if starts_word {
        return Some(2);
    }
    if n.contains(&q) {
        return Some(3);
    }
    // Fuzzy: every query letter appears in order.
    let mut it = n.chars();
    if q.chars().all(|c| it.any(|x| x == c)) {
        return Some(4);
    }
    None
}

/// Best first: rank, then shallower paths, then name.
pub fn order(hits: &mut [Hit]) {
    hits.sort_by(|a, b| {
        a.rank
            .cmp(&b.rank)
            .then_with(|| a.path.components().count().cmp(&b.path.components().count()))
            .then_with(|| a.path.cmp(&b.path))
    });
}

fn hidden(name: &OsStr) -> bool {
    name.to_string_lossy().starts_with('.')
}

fn path_is_hidden_below(path: &Path, scope: &Path) -> bool {
    path.strip_prefix(scope).map(|rel| rel.components().any(|c| hidden(c.as_os_str()))).unwrap_or(false)
}

/// Scans `q.scope` breadth first (so shallow matches are found first) for names matching the
/// query. Skips hidden entries unless asked, never follows symlinks, and skips `node_modules`
/// and a home folder's `Library`. Stops at `limit` hits worth of candidates, the deadline, or a
/// raised `cancel` flag.
pub fn walk_search(q: &Query, limit: usize, time_limit: Duration, cancel: &AtomicBool) -> SearchResult {
    let started = Instant::now();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut out = SearchResult::default();
    let mut found: Vec<Hit> = vec![];
    let mut queue: VecDeque<PathBuf> = VecDeque::from([q.scope.clone()]);
    let candidate_cap = limit.saturating_mul(5).max(50);
    'scan: while let Some(dir) = queue.pop_front() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            if cancel.load(Ordering::Relaxed) {
                break 'scan;
            }
            if started.elapsed() > time_limit {
                out.timed_out = true;
                break 'scan;
            }
            let name = entry.file_name();
            if !q.include_hidden && hidden(&name) {
                continue;
            }
            let path = entry.path();
            if let Some(r) = rank(&name.to_string_lossy(), &q.text) {
                found.push(Hit { path: path.clone(), rank: r });
                if found.len() >= candidate_cap {
                    out.truncated = true;
                    break 'scan;
                }
            }
            let Ok(ft) = entry.file_type() else { continue };
            let skip = name == "node_modules" || (name == "Library" && home.as_deref() == Some(dir.as_path()));
            if ft.is_dir() && !ft.is_symlink() && !skip {
                queue.push_back(path);
            }
        }
    }
    order(&mut found);
    if found.len() > limit {
        found.truncate(limit);
        out.truncated = true;
    }
    out.hits = found;
    out
}

/// Asks Spotlight (`program` is `mdfind`, or a stand-in in tests) for names matching the query
/// inside `q.scope`, reading results as they stream and stopping at `limit * 5` lines or the
/// time limit, then ranking them. The child is always killed. An empty answer is normal: with no
/// Spotlight index the result is simply empty.
pub fn spotlight_search(program: &str, q: &Query, limit: usize, time_limit: Duration) -> io::Result<SearchResult> {
    let mut child = Command::new(program)
        .arg("-onlyin")
        .arg(&q.scope)
        .arg("-name")
        .arg(&q.text)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdout = child.stdout.take().expect("piped");
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break; // the receiver gave up: stop reading
            }
        }
    });

    let mut out = SearchResult::default();
    let mut found: Vec<Hit> = vec![];
    let deadline = Instant::now() + time_limit;
    let cap = limit.saturating_mul(5).max(50);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok(line) => {
                let path = PathBuf::from(&line);
                if !q.include_hidden && path_is_hidden_below(&path, &q.scope) {
                    continue;
                }
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                // Spotlight matched the name its own way; rank what we can, else keep it last.
                found.push(Hit { path, rank: rank(&name, &q.text).unwrap_or(5) });
                if found.len() >= cap {
                    out.truncated = true;
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                out.timed_out = true;
                break;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break, // finished
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    order(&mut found);
    if found.len() > limit {
        found.truncate(limit);
        out.truncated = true;
    }
    out.hits = found;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn q(text: &str, scope: &Path) -> Query {
        Query { text: text.into(), scope: scope.to_path_buf(), include_hidden: false }
    }
    fn names(r: &SearchResult) -> Vec<String> {
        r.hits.iter().map(|h| h.path.file_name().unwrap().to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn rank_orders_exact_prefix_word_contains_fuzzy() {
        assert_eq!(rank("report", "report"), Some(0));
        assert_eq!(rank("Report.PDF", "report"), Some(0), "case-insensitive, extension ignored");
        assert_eq!(rank("report-2026.pdf", "report"), Some(1));
        assert_eq!(rank("my-report.pdf", "report"), Some(2));
        assert_eq!(rank("myreport.pdf", "report"), Some(3));
        assert_eq!(rank("r_e_p_o_r_t.txt", "report"), Some(4));
        assert_eq!(rank("holiday.jpg", "report"), None);
        assert_eq!(rank("anything", "  "), None);
    }

    #[test]
    fn walk_finds_ranks_and_prefers_shallow() {
        let d = tempfile::tempdir().unwrap();
        for p in ["a/deep/deeper/notes.txt", "notes.md", "my-notes-old.txt", "unrelated.txt", "n_o_t_e_s.bin"] {
            let full = d.path().join(p);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(full, b"x").unwrap();
        }
        let r = walk_search(&q("notes", d.path()), 10, Duration::from_secs(5), &AtomicBool::new(false));
        assert_eq!(names(&r), ["notes.md", "notes.txt", "my-notes-old.txt", "n_o_t_e_s.bin"], "{r:?}");
        assert!(!r.truncated && !r.timed_out);
    }

    #[test]
    fn walk_skips_hidden_unless_asked_and_never_follows_symlinks_or_node_modules() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join(".git")).unwrap();
        fs::write(d.path().join(".git/needle-hidden"), b"x").unwrap();
        fs::write(d.path().join(".needle-dotfile"), b"x").unwrap();
        fs::create_dir_all(d.path().join("node_modules/pkg")).unwrap();
        fs::write(d.path().join("node_modules/pkg/needle-dep"), b"x").unwrap();
        fs::create_dir(d.path().join("real")).unwrap();
        fs::write(d.path().join("real/needle-real"), b"x").unwrap();
        std::os::unix::fs::symlink(d.path(), d.path().join("real/loop")).unwrap(); // would recurse forever if followed
        let r = walk_search(&q("needle", d.path()), 10, Duration::from_secs(5), &AtomicBool::new(false));
        assert_eq!(names(&r), ["needle-real"], "{r:?}");
        let mut with_hidden = q("needle", d.path());
        with_hidden.include_hidden = true;
        let r = walk_search(&with_hidden, 10, Duration::from_secs(5), &AtomicBool::new(false));
        assert!(names(&r).contains(&".needle-dotfile".to_string()) && names(&r).contains(&"needle-hidden".to_string()));
        assert!(!names(&r).contains(&"needle-dep".to_string()), "node_modules is always skipped");
    }

    #[test]
    fn walk_honors_the_limit_cancel_and_deadline() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..40 {
            fs::write(d.path().join(format!("hit-{i:02}.txt")), b"x").unwrap();
        }
        let r = walk_search(&q("hit", d.path()), 5, Duration::from_secs(5), &AtomicBool::new(false));
        assert_eq!((r.hits.len(), r.truncated), (5, true));
        let cancelled = walk_search(&q("hit", d.path()), 5, Duration::from_secs(5), &AtomicBool::new(true));
        assert!(cancelled.hits.is_empty(), "a raised cancel flag stops the scan at once");
        let late = walk_search(&q("hit", d.path()), 5, Duration::ZERO, &AtomicBool::new(false));
        assert!(late.timed_out && late.hits.len() <= 1, "a zero deadline ends immediately: {late:?}");
    }

    /// A stand-in for mdfind: an executable script in a temp dir.
    fn fake(dir: &Path, body: &str) -> String {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("fake-mdfind");
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        p.to_string_lossy().into_owned()
    }

    #[test]
    fn spotlight_results_are_ranked_and_hidden_ones_dropped() {
        let d = tempfile::tempdir().unwrap();
        let scope = "/Users/x";
        let prog = fake(
            d.path(),
            &format!(
                "echo {scope}/deep/a/b/report.txt\necho {scope}/report-final.doc\necho {scope}/.cache/report.tmp\necho {scope}/report.pdf\necho {scope}/mine/myreport.rtf"
            ),
        );
        let r = spotlight_search(&prog, &q("report", Path::new(scope)), 10, Duration::from_secs(5)).unwrap();
        let got: Vec<_> = r.hits.iter().map(|h| h.path.strip_prefix(scope).unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(got, ["report.pdf", "deep/a/b/report.txt", "report-final.doc", "mine/myreport.rtf"]);
        assert!(!r.timed_out);
    }

    #[test]
    fn spotlight_search_stops_at_the_cap_and_kills_a_runaway_child() {
        let d = tempfile::tempdir().unwrap();
        let pidfile = d.path().join("pid");
        // Prints forever and records its pid, like a query that never ends.
        let prog = fake(d.path(), &format!("echo $$ > {}\nwhile true; do echo /a/hit-$RANDOM; done", pidfile.display()));
        let started = Instant::now();
        let r = spotlight_search(&prog, &q("hit", Path::new("/a")), 5, Duration::from_secs(10)).unwrap();
        assert!(started.elapsed() < Duration::from_secs(5), "must stop at the cap, not wait for the end");
        assert_eq!((r.hits.len(), r.truncated), (5, true));
        std::thread::sleep(Duration::from_millis(200));
        let pid = fs::read_to_string(&pidfile).unwrap().trim().to_string();
        let alive = Command::new("kill").args(["-0", &pid]).stderr(Stdio::null()).status().unwrap().success();
        assert!(!alive, "the runaway child process must be killed");
    }

    #[test]
    fn spotlight_search_times_out_a_silent_child_and_reports_it() {
        let d = tempfile::tempdir().unwrap();
        let prog = fake(d.path(), "sleep 30");
        let started = Instant::now();
        let r = spotlight_search(&prog, &q("x", Path::new("/a")), 5, Duration::from_millis(300)).unwrap();
        assert!(r.timed_out && r.hits.is_empty());
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_missing_program_is_an_error_and_the_real_mdfind_is_safe_to_call() {
        assert!(spotlight_search("/definitely/not/mdfind", &q("x", Path::new("/")), 5, Duration::from_secs(1)).is_err());
        // The real tool: with or without a Spotlight index this must return promptly without error.
        let started = Instant::now();
        let r = spotlight_search("mdfind", &q("tessera-no-such-file-zzz", Path::new("/tmp")), 5, Duration::from_secs(8));
        assert!(r.is_ok());
        assert!(started.elapsed() < Duration::from_secs(9));
    }
}
