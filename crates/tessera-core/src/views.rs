//! Saved views: a named filter on the rows of a folder, written as plain text so it can be typed
//! into a prompt or edited in `config.json`:
//!
//! ```text
//! kind is folder
//! name contains invoice AND ext is pdf AND modified within 14d
//! size > 10mb OR tag has Red
//! ```
//!
//! Rules are joined by all `AND` or all `OR` (mixing them is an error, so the meaning is never
//! a guess). Fields: `name` (contains, excludes, starts, ends, is), `kind` (is folder, file,
//! link), `ext` (is), `size` (>, <, >=, <= with b, kb, mb, gb, tb), `modified` (within or older,
//! with h, d, w), `tag` (has). A view filters the rows of the folder being shown; it does not
//! search below it.
use std::time::{Duration, SystemTime};
use tessera_fs::{Entry, Kind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextOp {
    Contains,
    Excludes,
    Starts,
    Ends,
    Is,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cmp {
    Gt,
    Lt,
    Ge,
    Le,
}

#[derive(Debug, Clone, PartialEq)]
enum Rule {
    Name(TextOp, String),
    Kind(Kind),
    Ext(String),
    Size(Cmp, u64),
    /// `true` is "within", `false` is "older than".
    Modified(bool, Duration),
    Tag(String),
}

/// A parsed set of rules and how they combine.
#[derive(Debug, Clone, PartialEq)]
pub struct Filter {
    all: bool,
    rules: Vec<Rule>,
}

fn parse_size(v: &str) -> Result<u64, String> {
    let v = v.trim().to_lowercase();
    let split = v.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(v.len());
    let (num, unit) = v.split_at(split);
    let n: f64 = num.parse().map_err(|_| format!("'{v}' is not a size (try 10mb)"))?;
    let mult: f64 = match unit.trim() {
        "" | "b" => 1.,
        "kb" | "k" => 1024.,
        "mb" | "m" => 1024. * 1024.,
        "gb" | "g" => 1024. * 1024. * 1024.,
        "tb" | "t" => 1024f64.powi(4),
        u => return Err(format!("unknown size unit '{u}' (use b, kb, mb, gb, tb)")),
    };
    Ok((n * mult) as u64)
}

fn parse_age(v: &str) -> Result<Duration, String> {
    let v = v.trim().to_lowercase();
    let split = v.find(|c: char| !c.is_ascii_digit()).unwrap_or(v.len());
    let (num, unit) = v.split_at(split);
    let n: u64 = num.parse().map_err(|_| format!("'{v}' is not an age (try 14d)"))?;
    let secs = match unit {
        "h" => 3600,
        "d" | "" => 86_400,
        "w" => 7 * 86_400,
        u => return Err(format!("unknown age unit '{u}' (use h, d, w)")),
    };
    Ok(Duration::from_secs(n * secs))
}

fn parse_rule(text: &str) -> Result<Rule, String> {
    let text = text.trim();
    let mut it = text.splitn(3, char::is_whitespace);
    let (field, op, value) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or("").trim());
    let (field, op) = (field.to_lowercase(), op.to_lowercase());
    if field.is_empty() || op.is_empty() || value.is_empty() {
        return Err(format!("'{text}' needs a field, an operator and a value (for example: name contains invoice)"));
    }
    match field.as_str() {
        "name" => {
            let t = match op.as_str() {
                "contains" => TextOp::Contains,
                "excludes" => TextOp::Excludes,
                "starts" => TextOp::Starts,
                "ends" => TextOp::Ends,
                "is" => TextOp::Is,
                o => return Err(format!("name {o}: use contains, excludes, starts, ends or is")),
            };
            Ok(Rule::Name(t, value.to_lowercase()))
        }
        "kind" => match (op.as_str(), value.to_lowercase().as_str()) {
            ("is", "folder" | "dir" | "directory") => Ok(Rule::Kind(Kind::Dir)),
            ("is", "file") => Ok(Rule::Kind(Kind::File)),
            ("is", "link" | "symlink") => Ok(Rule::Kind(Kind::Symlink)),
            _ => Err("kind: use 'kind is folder', 'kind is file' or 'kind is link'".into()),
        },
        "ext" | "extension" => {
            if op != "is" {
                return Err("ext: use 'ext is pdf'".into());
            }
            Ok(Rule::Ext(value.trim_start_matches('.').to_lowercase()))
        }
        "size" => {
            let c = match op.as_str() {
                ">" => Cmp::Gt,
                "<" => Cmp::Lt,
                ">=" => Cmp::Ge,
                "<=" => Cmp::Le,
                o => return Err(format!("size {o}: use >, <, >= or <=")),
            };
            Ok(Rule::Size(c, parse_size(value)?))
        }
        "modified" => match op.as_str() {
            "within" => Ok(Rule::Modified(true, parse_age(value)?)),
            "older" => Ok(Rule::Modified(false, parse_age(value)?)),
            o => Err(format!("modified {o}: use 'within 14d' or 'older 1w'")),
        },
        "tag" => {
            if op != "has" {
                return Err("tag: use 'tag has Red'".into());
            }
            Ok(Rule::Tag(value.to_string()))
        }
        f => Err(format!("unknown field '{f}': use name, kind, ext, size, modified or tag")),
    }
}

impl Filter {
    /// Parses the text form. Errors say what to fix.
    pub fn parse(text: &str) -> Result<Filter, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("A view needs at least one rule".into());
        }
        // Split on AND / OR as whole words, in any case.
        let mut parts: Vec<String> = vec![];
        let mut conn: Option<bool> = None;
        let mut cur: Vec<&str> = vec![];
        for w in text.split_whitespace() {
            let is = match w.to_uppercase().as_str() {
                "AND" => Some(true),
                "OR" => Some(false),
                _ => None,
            };
            match is {
                Some(a) => {
                    if conn.is_some_and(|c| c != a) {
                        return Err("Use AND or OR, not both in one view".into());
                    }
                    conn = Some(a);
                    parts.push(cur.join(" "));
                    cur.clear();
                }
                None => cur.push(w),
            }
        }
        parts.push(cur.join(" "));
        let rules = parts.iter().map(|p| parse_rule(p)).collect::<Result<Vec<_>, _>>()?;
        Ok(Filter { all: conn.unwrap_or(true), rules })
    }

    /// Whether a row passes. `now` is passed in so age rules are testable.
    pub fn matches(&self, e: &Entry, now: SystemTime) -> bool {
        let one = |r: &Rule| match r {
            Rule::Name(op, v) => {
                let n = e.name.to_string_lossy().to_lowercase();
                match op {
                    TextOp::Contains => n.contains(v.as_str()),
                    TextOp::Excludes => !n.contains(v.as_str()),
                    TextOp::Starts => n.starts_with(v.as_str()),
                    TextOp::Ends => n.ends_with(v.as_str()),
                    TextOp::Is => n == *v,
                }
            }
            Rule::Kind(k) => e.kind == *k,
            Rule::Ext(x) => e.path.extension().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case(x)),
            // Folders have no size of their own, so a size rule never matches one.
            Rule::Size(c, n) => !e.is_dir()
                && match c {
                    Cmp::Gt => e.size > *n,
                    Cmp::Lt => e.size < *n,
                    Cmp::Ge => e.size >= *n,
                    Cmp::Le => e.size <= *n,
                },
            Rule::Modified(within, age) => match e.modified {
                None => false,
                Some(m) => {
                    let cutoff = now.checked_sub(*age).unwrap_or(SystemTime::UNIX_EPOCH);
                    if *within { m >= cutoff } else { m < cutoff }
                }
            },
            Rule::Tag(t) => tessera_tools::tags::has_tag(&e.path, t),
        };
        if self.all { self.rules.iter().all(one) } else { self.rules.iter().any(one) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn file(name: &str, size: u64, age_days: u64, now: SystemTime) -> Entry {
        Entry {
            name: OsString::from(name),
            path: std::path::PathBuf::from("/nonexistent").join(name),
            kind: Kind::File,
            size,
            modified: Some(now - Duration::from_secs(age_days * 86_400)),
            hidden: false,
        }
    }

    #[test]
    fn rules_combine_with_all_and_or_any_and_mixing_is_refused() {
        let now = SystemTime::now();
        let invoice = file("Invoice-March.PDF", 2_000_000, 3, now);
        let old = file("invoice-2019.pdf", 500, 400, now);
        let photo = file("beach.jpg", 5_000_000, 1, now);
        let f = Filter::parse("name contains invoice AND ext is pdf AND modified within 14d").unwrap();
        assert!(f.matches(&invoice, now), "case never matters");
        assert!(!f.matches(&old, now), "too old");
        assert!(!f.matches(&photo, now));
        let any = Filter::parse("ext is jpg or size < 1kb").unwrap();
        assert!(any.matches(&photo, now) && any.matches(&old, now) && !any.matches(&invoice, now));
        assert!(Filter::parse("ext is jpg AND size < 1kb OR name is x").unwrap_err().contains("not both"));
    }

    #[test]
    fn sizes_ages_and_text_operators_mean_what_they_say() {
        let now = SystemTime::now();
        let e = file("report.txt", 10 * 1024 * 1024, 10, now);
        for (rule, want) in [
            ("size > 9mb", true),
            ("size >= 10mb", true),
            ("size < 10mb", false),
            ("size <= 10MB", true),
            ("modified older 1w", true),
            ("modified within 1w", false),
            ("modified within 240h", true),
            ("name starts rep", true),
            ("name ends .TXT", true),
            ("name excludes draft", true),
            ("name is report.txt", true),
            ("name is report", false),
        ] {
            assert_eq!(Filter::parse(rule).unwrap().matches(&e, now), want, "{rule}");
        }
    }

    #[test]
    fn folders_never_match_a_size_rule_and_kind_rules_tell_them_apart() {
        let now = SystemTime::now();
        let mut d = file("stuff", 0, 1, now);
        d.kind = Kind::Dir;
        assert!(!Filter::parse("size < 1gb").unwrap().matches(&d, now));
        assert!(Filter::parse("kind is folder").unwrap().matches(&d, now));
        assert!(!Filter::parse("kind is file").unwrap().matches(&d, now));
    }

    #[test]
    fn mistakes_say_what_to_fix() {
        for (text, needle) in [
            ("", "at least one"),
            ("colour is red", "unknown field"),
            ("size ~ 3", "use >"),
            ("size > lots", "not a size"),
            ("size > 3zb", "unknown size unit"),
            ("modified within soon", "not an age"),
            ("modified within 3y", "unknown age unit"),
            ("name contains", "needs a field"),
            ("kind is banana", "kind:"),
            ("tag is Red", "tag has"),
        ] {
            let e = Filter::parse(text).unwrap_err();
            assert!(e.contains(needle), "'{text}' gave '{e}'");
        }
    }
}
