//! Batch rename: stacked rules, live preview, collision checks, apply and undo.
use regex::{Regex, RegexBuilder};
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseMode {
    Upper,
    Lower,
    /// First letter of each word upper, the rest lower.
    Title,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Start,
    End,
}

#[derive(Debug, Clone)]
pub enum Rule {
    /// Literal or regex replace. In regex mode `with` may use `$1` groups.
    Replace { find: String, with: String, regex: bool, case_sensitive: bool },
    Case(CaseMode),
    /// Adds a running number: start, step, zero padding width.
    Counter { start: i64, step: i64, pad: usize, at: Place, sep: String },
    Insert { text: String, at: Place },
    /// Adds the file's modified date (UTC, `YYYYMMDD` or `YYYY-MM-DD`).
    Date { dashed: bool, at: Place, sep: String },
    /// Removes leading and trailing spaces and collapses runs of spaces.
    Tidy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Rules see only the name before the extension (the usual choice).
    StemOnly,
    /// Rules see the whole file name, extension included.
    FullName,
}

#[derive(Debug, Clone)]
pub struct Source {
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub from: PathBuf,
    pub to: PathBuf,
    /// Why this rename cannot be applied; `None` means fine.
    pub problem: Option<String>,
}

impl Plan {
    pub fn changed(&self) -> bool {
        self.from != self.to
    }
}

pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    // Howard Hinnant's days-to-civil algorithm.
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn date_string(t: Option<SystemTime>, dashed: bool) -> String {
    let secs = t
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    if dashed { format!("{y:04}-{m:02}-{d:02}") } else { format!("{y:04}{m:02}{d:02}") }
}

fn title_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut start = true;
    for c in s.chars() {
        if c.is_alphanumeric() {
            if start {
                out.extend(c.to_uppercase());
            } else {
                out.extend(c.to_lowercase());
            }
            start = false;
        } else {
            out.push(c);
            start = true;
        }
    }
    out
}

fn put(base: String, add: &str, at: Place, sep: &str) -> String {
    match at {
        Place::Start => format!("{add}{sep}{base}"),
        Place::End => format!("{base}{sep}{add}"),
    }
}

/// Applies every rule in order to one name. `index` is the file's position in the batch.
pub fn apply_rules(name: &str, src: &Source, index: usize, rules: &[Rule]) -> Result<String, String> {
    let mut s = name.to_string();
    for r in rules {
        s = match r {
            Rule::Replace { find, with, regex, case_sensitive } => {
                if find.is_empty() {
                    s
                } else if *regex {
                    let re: Regex = RegexBuilder::new(find)
                        .case_insensitive(!case_sensitive)
                        .build()
                        .map_err(|e| format!("bad pattern: {e}"))?;
                    re.replace_all(&s, with.as_str()).into_owned()
                } else {
                    let re = RegexBuilder::new(&regex::escape(find))
                        .case_insensitive(!case_sensitive)
                        .build()
                        .map_err(|e| e.to_string())?;
                    re.replace_all(&s, regex::NoExpand(with)).into_owned()
                }
            }
            Rule::Case(CaseMode::Upper) => s.to_uppercase(),
            Rule::Case(CaseMode::Lower) => s.to_lowercase(),
            Rule::Case(CaseMode::Title) => title_case(&s),
            Rule::Counter { start, step, pad, at, sep } => {
                let n = start + step * index as i64;
                put(s, &format!("{n:0>pad$}", pad = *pad), *at, sep)
            }
            Rule::Insert { text, at } => put(s, text, *at, ""),
            Rule::Date { dashed, at, sep } => put(s, &date_string(src.modified, *dashed), *at, sep),
            Rule::Tidy => s.split_whitespace().collect::<Vec<_>>().join(" "),
        };
    }
    Ok(s)
}

/// Live preview: what each file would be called, and which renames would clash.
pub fn plan(sources: &[Source], rules: &[Rule], scope: Scope) -> Vec<Plan> {
    let mut plans: Vec<Plan> = sources
        .iter()
        .enumerate()
        .map(|(i, src)| {
            let file = src.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let (stem, ext) = match scope {
                Scope::FullName => (file.clone(), String::new()),
                Scope::StemOnly => match src.path.extension() {
                    Some(e) if !file.starts_with('.') || file.matches('.').count() > 1 => {
                        let e = e.to_string_lossy().into_owned();
                        (file[..file.len() - e.len() - 1].to_string(), format!(".{e}"))
                    }
                    _ => (file.clone(), String::new()),
                },
            };
            let parent = src.path.parent().unwrap_or(Path::new("")).to_path_buf();
            match apply_rules(&stem, src, i, rules) {
                Ok(new_stem) => {
                    let new_name = format!("{new_stem}{ext}");
                    let problem = if new_name.is_empty() || new_stem.is_empty() {
                        Some("name would be empty".to_string())
                    } else if new_name.contains('/') || new_name.contains(':') {
                        Some("name contains / or :".to_string())
                    } else if new_name.len() > 255 {
                        Some("name too long".to_string())
                    } else {
                        None
                    };
                    Plan { from: src.path.clone(), to: parent.join(new_name), problem }
                }
                Err(e) => Plan { from: src.path.clone(), to: src.path.clone(), problem: Some(e) },
            }
        })
        .collect();

    // Collisions: two files to one name, or a name already taken by a file outside the batch.
    let moving: HashSet<PathBuf> = plans.iter().map(|p| p.from.clone()).collect();
    let mut seen: HashSet<String> = HashSet::new();
    for p in plans.iter_mut().filter(|p| p.problem.is_none()) {
        let key = p.to.to_string_lossy().to_lowercase(); // APFS is case-insensitive by default
        if !seen.insert(key) {
            p.problem = Some("another file in the batch gets the same name".into());
        } else if p.changed()
            && !moving.contains(&p.to)
            && fs::symlink_metadata(&p.to).is_ok()
            && p.to.to_string_lossy().to_lowercase() != p.from.to_string_lossy().to_lowercase()
        {
            p.problem = Some("a file with that name already exists".into());
        }
    }
    plans
}

/// Applies a plan. Refuses if any entry has a problem. Goes through temporary names so
/// swaps (a to b, b to a) and case-only changes work. Returns the undo list.
pub fn apply(plans: &[Plan]) -> io::Result<Vec<(PathBuf, PathBuf)>> {
    if let Some(p) = plans.iter().find(|p| p.problem.is_some()) {
        return Err(io::Error::other(format!("{}: {}", p.from.display(), p.problem.as_deref().unwrap())));
    }
    let todo: Vec<&Plan> = plans.iter().filter(|p| p.changed()).collect();
    let mut staged: Vec<(PathBuf, PathBuf, PathBuf)> = vec![]; // from, tmp, to
    let rollback = |staged: &[(PathBuf, PathBuf, PathBuf)]| {
        for (from, tmp, _) in staged.iter().rev() {
            let _ = fs::rename(tmp, from);
        }
    };
    for (i, p) in todo.iter().enumerate() {
        let tmp = p.from.with_file_name(format!(".tessera-rename-{}-{i}", std::process::id()));
        if let Err(e) = fs::rename(&p.from, &tmp) {
            rollback(&staged);
            return Err(e);
        }
        staged.push((p.from.clone(), tmp, p.to.clone()));
    }
    let mut done: Vec<(PathBuf, PathBuf)> = vec![];
    for (from, tmp, to) in &staged {
        if let Err(e) = fs::rename(tmp, to) {
            // Undo what landed, then put the rest back.
            for (f, t) in done.iter().rev() {
                let _ = fs::rename(t, f);
            }
            let rest: Vec<_> = staged.iter().skip(done.len()).cloned().collect();
            rollback(&rest);
            return Err(e);
        }
        done.push((from.clone(), to.clone()));
    }
    Ok(done)
}

/// Reverses a previous `apply`.
pub fn undo(done: &[(PathBuf, PathBuf)]) -> io::Result<()> {
    let plans: Vec<Plan> =
        done.iter().map(|(f, t)| Plan { from: t.clone(), to: f.clone(), problem: None }).collect();
    apply(&plans).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(p: &Path) -> Source {
        Source { path: p.to_path_buf(), modified: fs::metadata(p).ok().and_then(|m| m.modified().ok()) }
    }

    fn names(plans: &[Plan]) -> Vec<String> {
        plans.iter().map(|p| p.to.file_name().unwrap().to_string_lossy().into_owned()).collect()
    }

    fn touch(d: &Path, n: &str) -> PathBuf {
        let p = d.join(n);
        fs::write(&p, b"x").unwrap();
        p
    }

    #[test]
    fn stacked_rules_keep_the_extension() {
        let d = tempfile::tempdir().unwrap();
        let a = touch(d.path(), "IMG  holiday.JPG");
        let b = touch(d.path(), "img beach.jpg");
        let rules = [
            Rule::Tidy,
            Rule::Replace { find: "img".into(), with: "photo".into(), regex: false, case_sensitive: false },
            Rule::Case(CaseMode::Title),
            Rule::Counter { start: 1, step: 1, pad: 3, at: Place::End, sep: "-".into() },
        ];
        let p = plan(&[src(&a), src(&b)], &rules, Scope::StemOnly);
        assert_eq!(names(&p), ["Photo Holiday-001.JPG", "Photo Beach-002.jpg"]);
    }

    #[test]
    fn regex_groups_and_bad_pattern() {
        let d = tempfile::tempdir().unwrap();
        let a = touch(d.path(), "2024-05-07 report.txt");
        let r = [Rule::Replace { find: r"(\d+)-(\d+)-(\d+)".into(), with: "$3.$2.$1".into(), regex: true, case_sensitive: true }];
        assert_eq!(names(&plan(&[src(&a)], &r, Scope::StemOnly)), ["07.05.2024 report.txt"]);
        let bad = [Rule::Replace { find: "(".into(), with: "".into(), regex: true, case_sensitive: true }];
        assert!(plan(&[src(&a)], &bad, Scope::StemOnly)[0].problem.as_deref().unwrap().contains("bad pattern"));
    }

    #[test]
    fn date_rule_uses_utc_modified_time() {
        // 2024-02-29 12:00:00 UTC
        let t = UNIX_EPOCH + std::time::Duration::from_secs(1_709_208_000);
        let s = Source { path: PathBuf::from("/x/a.txt"), modified: Some(t) };
        let r = [Rule::Date { dashed: true, at: Place::Start, sep: "_".into() }];
        assert_eq!(apply_rules("a", &s, 0, &r).unwrap(), "2024-02-29_a");
    }

    #[test]
    fn collisions_are_flagged_and_apply_refuses() {
        let d = tempfile::tempdir().unwrap();
        let a = touch(d.path(), "a1.txt");
        let b = touch(d.path(), "a2.txt");
        let keep = touch(d.path(), "x.txt");
        let r = [Rule::Replace { find: "a1".into(), with: "x".into(), regex: false, case_sensitive: true },
                 Rule::Replace { find: "a2".into(), with: "x".into(), regex: false, case_sensitive: true }];
        let p = plan(&[src(&a), src(&b)], &r, Scope::StemOnly);
        assert!(p[0].problem.as_deref().unwrap().contains("already exists"));
        assert!(apply(&p).is_err());
        assert!(a.exists() && b.exists() && keep.exists(), "nothing changed on refusal");

        let same = [Rule::Replace { find: "a".into(), with: "z".into(), regex: false, case_sensitive: true },
                    Rule::Replace { find: "1".into(), with: "".into(), regex: false, case_sensitive: true },
                    Rule::Replace { find: "2".into(), with: "".into(), regex: false, case_sensitive: true }];
        let p = plan(&[src(&a), src(&b)], &same, Scope::StemOnly);
        assert!(p[1].problem.as_deref().unwrap().contains("same name"));
    }

    #[test]
    fn swap_apply_and_undo() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a.txt");
        let b = d.path().join("b.txt");
        fs::write(&a, b"A").unwrap();
        fs::write(&b, b"B").unwrap();
        let plans = vec![
            Plan { from: a.clone(), to: b.clone(), problem: None },
            Plan { from: b.clone(), to: a.clone(), problem: None },
        ];
        let done = apply(&plans).unwrap();
        assert_eq!(fs::read(&a).unwrap(), b"B");
        assert_eq!(fs::read(&b).unwrap(), b"A");
        undo(&done).unwrap();
        assert_eq!(fs::read(&a).unwrap(), b"A");
        assert_eq!(fs::read(&b).unwrap(), b"B");
    }

    #[test]
    fn case_only_change_works() {
        let d = tempfile::tempdir().unwrap();
        let a = touch(d.path(), "readme.md");
        let p = plan(&[src(&a)], &[Rule::Case(CaseMode::Upper)], Scope::StemOnly);
        assert!(p[0].problem.is_none(), "{:?}", p[0]);
        apply(&p).unwrap();
        let listed: Vec<_> = fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(listed, ["README.md"]);
    }
}
