//! A one-line syntax for batch-rename rules, so a prompt can drive the rename engine.
//!
//! Rules are separated by `;` and run in order:
//!   `s/find/with/`      literal replace (add `i` after the last slash for case-insensitive)
//!   `r/pattern/with/`   regex replace, `$1` groups allowed
//!   `upper` `lower` `title`
//!   `num[:start[:step[:pad[:start|end]]]]`   running number joined with `_`
//!   `ins:text[:start|end]`                    insert text (default at end)
//!   `date[:dashed][:start|end]`               modified date joined with `_`
//!   `tidy`
use crate::rename::{CaseMode, Place, Rule};

fn place(s: Option<&&str>, default: Place) -> Result<Place, String> {
    match s.map(|s| s.trim()) {
        None | Some("") => Ok(default),
        Some("start") => Ok(Place::Start),
        Some("end") => Ok(Place::End),
        Some(o) => Err(format!("expected start or end, got '{o}'")),
    }
}

fn num<T: std::str::FromStr>(s: Option<&&str>, default: T, what: &str) -> Result<T, String> {
    match s.map(|s| s.trim()) {
        None | Some("") => Ok(default),
        Some(v) => v.parse().map_err(|_| format!("{what} must be a number, got '{v}'")),
    }
}

fn replace_rule(rule: &str, regex: bool) -> Result<Rule, String> {
    // rule is like "s/find/with/" or "s/find/with/i"; the delimiter is the second character.
    let delim = rule.chars().nth(1).ok_or("incomplete replace rule")?;
    let body = &rule[1 + delim.len_utf8()..];
    let parts: Vec<&str> = body.split(delim).collect();
    if parts.len() != 3 || parts[0].is_empty() {
        return Err(format!("use {}/find/with/ (find cannot be empty)", &rule[..1]));
    }
    let flags = parts[2].trim();
    if !flags.is_empty() && flags != "i" {
        return Err(format!("unknown flag '{flags}' (only i)"));
    }
    if regex {
        regex::Regex::new(parts[0]).map_err(|e| format!("bad pattern: {e}"))?;
    }
    Ok(Rule::Replace { find: parts[0].into(), with: parts[1].into(), regex, case_sensitive: flags.is_empty() })
}

pub fn parse_rules(line: &str) -> Result<Vec<Rule>, String> {
    let mut out = vec![];
    for raw in line.split(';') {
        let r = raw.trim();
        if r.is_empty() {
            continue;
        }
        let f: Vec<&str> = r.split(':').collect();
        // `s` or `r` followed by a non-alphanumeric delimiter starts a replace rule.
        let delim_follows = r.chars().nth(1).is_some_and(|c| !c.is_alphanumeric());
        let rule = match f[0] {
            _ if r.starts_with('s') && delim_follows => replace_rule(r, false)?,
            _ if r.starts_with('r') && delim_follows => replace_rule(r, true)?,
            "upper" => Rule::Case(CaseMode::Upper),
            "lower" => Rule::Case(CaseMode::Lower),
            "title" => Rule::Case(CaseMode::Title),
            "tidy" => Rule::Tidy,
            "num" => Rule::Counter {
                start: num(f.get(1), 1, "start")?,
                step: num(f.get(2), 1, "step")?,
                pad: num(f.get(3), 1, "pad")?,
                at: place(f.get(4), Place::End)?,
                sep: "_".into(),
            },
            "ins" => {
                let text = f.get(1).filter(|t| !t.is_empty()).ok_or("ins needs text: ins:text[:start|end]")?;
                Rule::Insert { text: (*text).into(), at: place(f.get(2), Place::End)? }
            }
            "date" => {
                let dashed = f.get(1).map(|s| s.trim()) == Some("dashed");
                let at_idx = if dashed { 2 } else { 1 };
                Rule::Date { dashed, at: place(f.get(at_idx), Place::End)?, sep: "_".into() }
            }
            other => return Err(format!("unknown rule '{other}'")),
        };
        out.push(rule);
    }
    if out.is_empty() {
        return Err("type at least one rule".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rename::{apply_rules, Source};
    use std::path::PathBuf;

    fn run(rules: &str, name: &str, index: usize) -> String {
        let src = Source { path: PathBuf::from(name), modified: None };
        apply_rules(name, &src, index, &parse_rules(rules).unwrap()).unwrap()
    }

    #[test]
    fn replace_literal_regex_and_case_flag() {
        assert_eq!(run("s/IMG/Photo/", "IMG_1", 0), "Photo_1");
        assert_eq!(run("s/img/Photo/", "IMG_1", 0), "IMG_1", "case-sensitive by default");
        assert_eq!(run("s/img/Photo/i", "IMG_1", 0), "Photo_1");
        assert_eq!(run(r"r/(\d+)/<$1>/", "a12b", 0), "a<12>b");
        assert_eq!(run("s|a/b|x|", "a/b", 0), "x", "any delimiter");
    }

    #[test]
    fn chained_rules_run_in_order() {
        assert_eq!(run("tidy; lower; s/ /-/", "  My  Holiday ", 0), "my-holiday");
        assert_eq!(run("upper;ins:_final", "pic", 0), "PIC_final");
    }

    #[test]
    fn counter_defaults_and_options() {
        assert_eq!(run("num", "a", 0), "a_1");
        assert_eq!(run("num:5:5:3", "a", 2), "a_015");
        assert_eq!(run("num:1:1:2:start", "a", 0), "01_a");
    }

    #[test]
    fn errors_are_specific() {
        assert!(parse_rules("").unwrap_err().contains("at least one"));
        assert!(parse_rules("wobble").unwrap_err().contains("unknown rule"));
        assert!(parse_rules("s//x/").unwrap_err().contains("cannot be empty"));
        assert!(parse_rules("s/a/b/g").unwrap_err().contains("flag"));
        assert!(parse_rules("r/(/x/").unwrap_err().contains("bad pattern"));
        assert!(parse_rules("num:x").unwrap_err().contains("start must be a number"));
        assert!(parse_rules("ins").unwrap_err().contains("needs text"));
        assert!(parse_rules("num:1:1:1:middle").unwrap_err().contains("start or end"));
    }

    #[test]
    fn date_rule_parses() {
        assert!(matches!(parse_rules("date").unwrap()[0], Rule::Date { dashed: false, .. }));
        assert!(matches!(parse_rules("date:dashed:start").unwrap()[0], Rule::Date { dashed: true, at: Place::Start, .. }));
    }
}
