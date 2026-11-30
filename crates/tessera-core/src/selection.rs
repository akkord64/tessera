//! Selection over a sorted list of rows, by index. Click, toggle, range, pattern.
use std::collections::BTreeSet;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    set: BTreeSet<usize>,
    anchor: Option<usize>,
}

impl Selection {
    pub fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.set.iter().copied()
    }
    pub fn len(&self) -> usize {
        self.set.len()
    }
    pub fn is_empty(&self) -> bool {
        self.set.is_empty()
    }
    pub fn contains(&self, i: usize) -> bool {
        self.set.contains(&i)
    }
    pub fn clear(&mut self) {
        self.set.clear();
        self.anchor = None;
    }

    /// Plain click: select only this row.
    pub fn click(&mut self, i: usize) {
        self.set.clear();
        self.set.insert(i);
        self.anchor = Some(i);
    }

    /// Cmd-click: toggle one row.
    pub fn toggle(&mut self, i: usize) {
        if !self.set.remove(&i) {
            self.set.insert(i);
        }
        self.anchor = Some(i);
    }

    /// Shift-click: select from the anchor to `i`, replacing the selection.
    pub fn range_to(&mut self, i: usize) {
        let a = self.anchor.unwrap_or(i);
        let (lo, hi) = (a.min(i), a.max(i));
        self.set = (lo..=hi).collect();
        self.anchor = Some(a);
    }

    pub fn select_all(&mut self, len: usize) {
        self.set = (0..len).collect();
    }

    pub fn invert(&mut self, len: usize) {
        self.set = (0..len).filter(|i| !self.set.contains(i)).collect();
    }

    /// Adds every row whose name matches a pattern with `*` and `?` wildcards (case-insensitive).
    pub fn select_matching<S: AsRef<str>>(&mut self, names: &[S], pattern: &str) -> usize {
        let before = self.set.len();
        for (i, n) in names.iter().enumerate() {
            if glob(pattern, n.as_ref()) {
                self.set.insert(i);
            }
        }
        self.set.len() - before
    }
}

fn glob(pat: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (
        pat.to_lowercase().chars().collect(),
        text.to_lowercase().chars().collect(),
    );
    let (mut pi, mut ti, mut star, mut mark) = (0, 0, None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_toggle_range() {
        let mut s = Selection::default();
        s.click(2);
        s.range_to(5);
        assert_eq!(s.indices().collect::<Vec<_>>(), [2, 3, 4, 5]);
        s.toggle(3);
        assert!(!s.contains(3) && s.len() == 3);
        s.click(0);
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn pattern_selects_case_insensitively() {
        let names = ["Report.PDF", "notes.txt", "report-final.pdf", "a.pdf"];
        let mut s = Selection::default();
        assert_eq!(s.select_matching(&names, "report*.pdf"), 2);
        assert_eq!(s.select_matching(&names, "?.pdf"), 1);
        s.invert(4);
        assert_eq!(s.indices().collect::<Vec<_>>(), [1]);
    }
}
