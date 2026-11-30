//! Per-tab navigation: current folder plus back/forward history.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tessera_fs::{SortKey, SortOrder};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ViewMode {
    #[default]
    List,
    Columns,
    Icons,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tab {
    pub path: PathBuf,
    pub pinned: bool,
    pub view: ViewMode,
    #[serde(with = "sort_serde")]
    pub sort: (SortKey, SortOrder),
    pub show_hidden: bool,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
}

impl Tab {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            pinned: false,
            view: ViewMode::List,
            sort: (SortKey::Name, SortOrder::Asc),
            show_hidden: false,
            back: vec![],
            forward: vec![],
        }
    }

    /// Navigates to a new folder, recording history and clearing the forward stack.
    pub fn go(&mut self, to: impl Into<PathBuf>) {
        let to = to.into();
        if to == self.path {
            return;
        }
        self.back.push(std::mem::replace(&mut self.path, to));
        self.forward.clear();
    }

    pub fn can_back(&self) -> bool {
        !self.back.is_empty()
    }
    pub fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub fn back(&mut self) -> bool {
        match self.back.pop() {
            Some(p) => {
                self.forward.push(std::mem::replace(&mut self.path, p));
                true
            }
            None => false,
        }
    }

    pub fn forward(&mut self) -> bool {
        match self.forward.pop() {
            Some(p) => {
                self.back.push(std::mem::replace(&mut self.path, p));
                true
            }
            None => false,
        }
    }

    pub fn up(&mut self) -> bool {
        match self.path.parent().map(Path::to_path_buf) {
            Some(p) if p != self.path => {
                self.go(p);
                true
            }
            _ => false,
        }
    }
}

mod sort_serde {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use tessera_fs::{SortKey, SortOrder};

    pub fn serialize<S: Serializer>(v: &(SortKey, SortOrder), s: S) -> Result<S::Ok, S::Error> {
        let k = match v.0 {
            SortKey::Name => "name",
            SortKey::Size => "size",
            SortKey::Modified => "modified",
            SortKey::Kind => "kind",
        };
        let o = if v.1 == SortOrder::Asc { "asc" } else { "desc" };
        (k, o).serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<(SortKey, SortOrder), D::Error> {
        let (k, o) = <(String, String)>::deserialize(d)?;
        let key = match k.as_str() {
            "size" => SortKey::Size,
            "modified" => SortKey::Modified,
            "kind" => SortKey::Kind,
            _ => SortKey::Name,
        };
        Ok((key, if o == "desc" { SortOrder::Desc } else { SortOrder::Asc }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_back_forward_up() {
        let mut t = Tab::new("/a");
        t.go("/a/b");
        t.go("/a/b/c");
        assert!(t.back());
        assert_eq!(t.path, Path::new("/a/b"));
        assert!(t.forward());
        assert_eq!(t.path, Path::new("/a/b/c"));
        t.back();
        t.go("/z"); // new navigation clears forward
        assert!(!t.can_forward());
        assert!(t.up());
        assert_eq!(t.path, Path::new("/"));
        assert!(!t.up());
    }
}
