//! A list of search hits the user can walk through and open.
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Clone)]
pub struct ResultList {
    pub query: String,
    pub scope: PathBuf,
    pub hits: Vec<PathBuf>,
    pub selected: usize,
    /// More matches existed than are listed.
    pub truncated: bool,
    /// The search hit its time limit.
    pub timed_out: bool,
}

impl ResultList {
    pub fn move_selection(&mut self, delta: isize) {
        if self.hits.is_empty() {
            return;
        }
        self.selected = (self.selected as isize + delta).clamp(0, self.hits.len() as isize - 1) as usize;
    }

    pub fn current(&self) -> Option<&Path> {
        self.hits.get(self.selected).map(PathBuf::as_path)
    }

    /// A hit shown relative to the search scope, so deep results stay readable.
    pub fn label(&self, i: usize) -> String {
        match self.hits.get(i) {
            Some(p) => p.strip_prefix(&self.scope).unwrap_or(p).display().to_string(),
            None => String::new(),
        }
    }

    /// One line for the panel header.
    pub fn summary(&self) -> String {
        let mut s = format!("{} result{} for \"{}\"", self.hits.len(), if self.hits.len() == 1 { "" } else { "s" }, self.query);
        if self.truncated {
            s.push_str(" (more exist)");
        }
        if self.timed_out {
            s.push_str(" (stopped at the time limit)");
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> ResultList {
        ResultList {
            query: "x".into(),
            scope: PathBuf::from("/root"),
            hits: vec!["/root/a/x1".into(), "/root/x2".into(), "/elsewhere/x3".into()],
            ..Default::default()
        }
    }

    #[test]
    fn selection_clamps_and_current_follows() {
        let mut r = list();
        r.move_selection(-5);
        assert_eq!(r.current(), Some(Path::new("/root/a/x1")));
        r.move_selection(1);
        assert_eq!(r.current(), Some(Path::new("/root/x2")));
        r.move_selection(99);
        assert_eq!(r.current(), Some(Path::new("/elsewhere/x3")));
        let mut empty = ResultList::default();
        empty.move_selection(1);
        assert_eq!(empty.current(), None);
    }

    #[test]
    fn labels_are_relative_to_the_scope_when_they_can_be() {
        let r = list();
        assert_eq!((r.label(0), r.label(1)), ("a/x1".to_string(), "x2".to_string()));
        assert_eq!(r.label(2), "/elsewhere/x3", "a hit outside the scope keeps its full path");
        assert_eq!(r.label(9), "");
    }

    #[test]
    fn the_summary_mentions_truncation_and_timeouts() {
        let mut r = list();
        assert_eq!(r.summary(), "3 results for \"x\"");
        r.truncated = true;
        r.timed_out = true;
        assert!(r.summary().contains("more exist") && r.summary().contains("time limit"));
        r.hits.truncate(1);
        assert!(r.summary().starts_with("1 result for"));
    }
}
