//! One pane's state: a tab, its sorted listing, a cursor and a selection. All the behaviour the
//! UI needs (move, open, go up, filter) lives here so it can be tested without a window.
use crate::{
    nav::{Tab, ViewMode},
    selection::Selection,
};

/// Tiles per row in the icon view.
pub const ICON_COLS: usize = 6;
/// How many folders deep a list can be opened in place.
pub const MAX_DEPTH: u16 = 8;
use std::path::PathBuf;
use tessera_fs::{list_dir, sort_entries, Entry};

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Handled,
    /// The caller should hand this file to the system to open.
    OpenFile(PathBuf),
    /// The caller should enter filter-typing mode.
    StartFilter,
    /// Not a pane-local action; the caller may route it elsewhere.
    Unhandled,
}

pub struct PaneModel {
    pub tab: Tab,
    entries: Vec<Entry>,
    /// How deep each entry sits below the pane's folder (0 for its own items); parallel to `entries`.
    depths: Vec<u16>,
    /// Folders opened in place in the list: their items show indented right under them.
    expanded: std::collections::BTreeSet<PathBuf>,
    /// A saved view applied to this pane: its name and its rules.
    view: Option<(String, crate::views::Filter)>,
    /// Indices into `entries` that pass the hidden-file rule and the filter.
    visible: Vec<usize>,
    pub cursor: usize,
    pub selection: Selection,
    filter: String,
    pub error: Option<String>,
    /// Set while the pane browses a remote connection instead of the local disk.
    remote: Option<std::sync::Arc<dyn tessera_ops::Transport>>,
    /// Where the pane was before connecting, so disconnecting and saving can return there.
    pub last_local: PathBuf,
    /// A remote listing running on a background thread.
    pending: Option<Pending>,
}

/// An in-flight remote listing. Replacing it drops the old receiver, so a slow answer for a
/// folder the user already left is ignored.
struct Pending {
    rx: std::sync::mpsc::Receiver<Result<Vec<Entry>, String>>,
    /// Names to put the cursor on when the listing arrives, in order of preference.
    keep: Vec<std::ffi::OsString>,
}

/// Lists a remote folder. Runs on a background thread.
fn list_remote(t: &dyn tessera_ops::Transport, dir: &str) -> Result<Vec<Entry>, String> {
    let items = t.list(dir).map_err(|e| format!("{}: {e}", t.label()))?;
    Ok(items
        .into_iter()
        .map(|i| Entry {
            hidden: i.name.starts_with('.'),
            name: i.name.clone().into(),
            path: PathBuf::from(i.path.trim_end_matches('/').to_string()),
            kind: if i.is_dir { tessera_fs::Kind::Dir } else { tessera_fs::Kind::File },
            size: i.size,
            modified: None,
        })
        .collect())
}

impl PaneModel {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self::with_tab(Tab::new(path))
    }

    /// Opens a pane on an existing tab, keeping its history, sort and view settings.
    pub fn with_tab(tab: Tab) -> Self {
        let last_local = tab.path.clone();
        let mut p = Self {
            tab,
            entries: vec![],
            depths: vec![],
            expanded: Default::default(),
            view: None,
            visible: vec![],
            cursor: 0,
            selection: Selection::default(),
            filter: String::new(),
            error: None,
            remote: None,
            last_local,
            pending: None,
        };
        p.reload();
        p
    }

    pub fn is_remote(&self) -> bool {
        self.remote.is_some()
    }

    pub fn transport(&self) -> Option<std::sync::Arc<dyn tessera_ops::Transport>> {
        self.remote.clone()
    }

    /// Switches the pane to browse a remote connection, starting at its root.
    pub fn connect_remote(&mut self, t: std::sync::Arc<dyn tessera_ops::Transport>) {
        if self.remote.is_none() {
            self.last_local = self.tab.path.clone();
        }
        self.remote = Some(t);
        self.tab.go("/");
        self.filter.clear();
        self.cursor = 0;
        self.reload();
    }

    /// Returns to the local folder the pane was showing before it connected.
    pub fn disconnect_remote(&mut self) {
        if self.remote.take().is_some() {
            let back = self.last_local.clone();
            self.tab.go(back);
            self.filter.clear();
            self.cursor = 0;
            self.reload();
        }
    }

    /// The text for the pane's title: the folder, prefixed by the connection when remote.
    pub fn title(&self) -> String {
        match &self.remote {
            Some(t) => format!("{}:{}", t.label(), self.tab.path.display()),
            None => self.tab.path.display().to_string(),
        }
    }

    /// Re-reads the folder, keeping the cursor on the same name when it still exists. A remote
    /// pane lists on a background thread: it keeps showing its old rows until the answer arrives
    /// (see `poll`), so a slow server never freezes the window.
    pub fn reload(&mut self) {
        self.reload_preferring(None);
    }

    fn reload_preferring(&mut self, prefer: Option<std::ffi::OsString>) {
        let mut keep: Vec<std::ffi::OsString> = prefer.into_iter().collect();
        keep.extend(self.current().map(|e| e.name.clone()));
        match self.remote.clone() {
            Some(t) => {
                let dir = self.tab.path.to_string_lossy().into_owned();
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(list_remote(&*t, &dir));
                });
                self.pending = Some(Pending { rx, keep });
            }
            None => {
                self.pending = None;
                let res = list_dir(&self.tab.path).map_err(|e| e.to_string());
                self.apply_listing(res, &keep);
            }
        }
    }

    fn apply_listing(&mut self, res: Result<Vec<Entry>, String>, keep: &[std::ffi::OsString]) {
        match res {
            Ok(mut es) => {
                sort_entries(&mut es, self.tab.sort.0, self.tab.sort.1);
                self.entries.clear();
                self.depths.clear();
                let local = self.remote.is_none();
                self.flatten(es, 0, local);
                self.error = None;
            }
            Err(e) => {
                self.entries.clear();
                self.depths.clear();
                self.error = Some(e);
            }
        }
        self.refilter();
        self.selection.clear();
        self.cursor = keep
            .iter()
            .find_map(|n| self.visible.iter().position(|&i| &self.entries[i].name == n))
            .unwrap_or(0);
    }

    /// Appends `items` (already sorted) to the row list, and under each folder that is open in
    /// place, that folder's own sorted items one level deeper. Unreadable folders just show no
    /// children; nesting stops at a sane depth.
    fn flatten(&mut self, items: Vec<Entry>, depth: u16, local: bool) {
        for e in items {
            let open = local && depth < MAX_DEPTH && e.is_dir() && self.expanded.contains(&e.path);
            let path = e.path.clone();
            self.entries.push(e);
            self.depths.push(depth);
            if open {
                if let Ok(mut kids) = list_dir(&path) {
                    sort_entries(&mut kids, self.tab.sort.0, self.tab.sort.1);
                    self.flatten(kids, depth + 1, local);
                }
            }
        }
    }

    /// How far below the pane's folder row `i` sits (0 at the top level).
    pub fn depth(&self, i: usize) -> u16 {
        self.visible.get(i).map_or(0, |&j| self.depths[j])
    }

    /// Whether this folder is open in place.
    pub fn is_expanded(&self, path: &std::path::Path) -> bool {
        self.expanded.contains(path)
    }

    /// Opens or closes the folder under the cursor in place (local lists only). The cursor stays
    /// on that folder. Returns false when the row is not a folder.
    pub fn toggle_expand(&mut self) -> bool {
        self.toggle_expand_at(self.cursor)
    }

    pub fn toggle_expand_at(&mut self, i: usize) -> bool {
        let Some(e) = self.row(i).filter(|e| e.is_dir()).cloned() else { return false };
        if self.remote.is_some() {
            return false;
        }
        if !self.expanded.remove(&e.path) {
            self.expanded.insert(e.path.clone());
        }
        self.reload();
        // Land back on the same folder (its name may exist at several depths).
        if let Some(n) = self.visible.iter().position(|&j| self.entries[j].path == e.path) {
            self.cursor = n;
        }
        self.selection.clear();
        true
    }

    /// The folder new files, new folders and pastes should go into: the folder under the cursor
    /// when it is open in place, else the pane's own folder.
    pub fn target_dir(&self) -> PathBuf {
        match self.current() {
            Some(e) if e.is_dir() && self.remote.is_none() && self.expanded.contains(&e.path) => e.path.clone(),
            _ => self.tab.path.clone(),
        }
    }

    /// True while a remote listing is in flight.
    pub fn loading(&self) -> bool {
        self.pending.is_some()
    }

    /// Applies a finished background listing. Returns true when the rows changed, so the caller
    /// knows to redraw. Call it every frame while `loading()`.
    pub fn poll(&mut self) -> bool {
        use std::sync::mpsc::TryRecvError;
        let Some(p) = &self.pending else { return false };
        match p.rx.try_recv() {
            Ok(res) => {
                let keep = self.pending.take().map(|p| p.keep).unwrap_or_default();
                self.apply_listing(res, &keep);
                true
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => {
                self.pending = None;
                self.entries.clear();
                self.refilter();
                self.error = Some("listing stopped unexpectedly".into());
                true
            }
        }
    }

    /// Blocks until a pending listing arrives. For tests and shutdown, not the UI thread.
    pub fn wait_loaded(&mut self) {
        if let Some(p) = self.pending.take() {
            let res = p.rx.recv().unwrap_or_else(|_| Err("listing stopped unexpectedly".into()));
            self.apply_listing(res, &p.keep);
        }
    }

    pub(crate) fn refilter(&mut self) {
        let f = self.filter.to_lowercase();
        // `tag:red` shows only items carrying that Finder tag (local panes; reads each item's
        // attribute, so it is only done while such a filter is active).
        let tag = f.strip_prefix("tag:").map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
        let local = self.remote.is_none();
        let now = std::time::SystemTime::now();
        self.visible = (0..self.entries.len())
            .filter(|&i| {
                let e = &self.entries[i];
                if !(self.tab.show_hidden || !e.hidden) {
                    return false;
                }
                if let Some((_, v)) = &self.view {
                    if !v.matches(e, now) {
                        return false;
                    }
                }
                match &tag {
                    Some(t) => local && tessera_tools::tags::has_tag(&e.path, t),
                    None => f.is_empty() || e.name.to_string_lossy().to_lowercase().contains(&f),
                }
            })
            .collect();
        self.cursor = self.cursor.min(self.visible.len().saturating_sub(1));
    }

    /// How far Up and Down move: one row in lists, one grid row in the icon view.
    fn row_step(&self) -> isize {
        if self.tab.view == ViewMode::Icons { ICON_COLS as isize } else { 1 }
    }

    pub fn len(&self) -> usize {
        self.visible.len()
    }
    pub fn is_empty(&self) -> bool {
        self.visible.is_empty()
    }
    pub fn row(&self, i: usize) -> Option<&Entry> {
        self.visible.get(i).map(|&j| &self.entries[j])
    }
    pub fn current(&self) -> Option<&Entry> {
        self.row(self.cursor)
    }

    pub fn move_cursor(&mut self, delta: isize) {
        if self.is_empty() {
            return;
        }
        let max = self.len() as isize - 1;
        self.cursor = (self.cursor as isize + delta).clamp(0, max) as usize;
    }

    pub fn set_filter(&mut self, f: &str) {
        self.filter = f.to_string();
        self.cursor = 0;
        self.refilter();
        self.selection.clear();
    }

    /// Applies a saved view (or clears it with None). The cursor and selection start over.
    pub fn set_view(&mut self, v: Option<(String, crate::views::Filter)>) {
        self.view = v;
        self.cursor = 0;
        self.refilter();
        self.selection.clear();
    }

    /// The name of the saved view applied here, if any.
    pub fn view_name(&self) -> Option<&str> {
        self.view.as_ref().map(|(n, _)| n.as_str())
    }

    pub fn toggle_hidden(&mut self) {
        self.tab.show_hidden = !self.tab.show_hidden;
        self.refilter();
        self.selection.clear();
    }

    /// Opens the row under the cursor if it is a folder (symlinks to folders included).
    /// Returns the path when it is a file, so the caller can hand it to the system.
    pub fn open(&mut self) -> Option<PathBuf> {
        if self.loading() {
            return None; // the rows on screen belong to the folder we are leaving
        }
        let e = self.current()?;
        let path = e.path.clone();
        // A local symlink to a folder opens as a folder; remote paths are not on the local disk.
        if e.is_dir() || (self.remote.is_none() && path.is_dir()) {
            self.enter(path);
            None
        } else {
            Some(path)
        }
    }

    fn enter(&mut self, path: PathBuf) {
        self.tab.go(path);
        self.filter.clear();
        self.cursor = 0;
        self.reload_keeping(None);
    }

    fn reload_keeping(&mut self, name: Option<std::ffi::OsString>) {
        self.reload_preferring(name);
    }

    /// Adds visible rows whose names match a `*`/`?` pattern to the selection; returns how many.
    pub fn select_pattern(&mut self, pattern: &str) -> usize {
        let names: Vec<String> = (0..self.len()).map(|i| self.row(i).expect("in range").name.to_string_lossy().into_owned()).collect();
        self.selection.select_matching(&names, pattern)
    }

    /// Selects the visible rows whose names are in `names`, replacing the selection.
    pub fn select_names(&mut self, names: &std::collections::HashSet<std::ffi::OsString>) -> usize {
        self.selection.clear();
        let rows: Vec<usize> = (0..self.len()).filter(|&i| names.contains(&self.row(i).expect("in range").name)).collect();
        for &i in &rows {
            self.selection.toggle(i);
        }
        rows.len()
    }

    /// Reloads, then puts the cursor on `name` if it is visible.
    pub fn reload_and_select(&mut self, name: &std::ffi::OsStr) {
        self.reload_keeping(Some(name.to_os_string()));
    }

    /// Goes to the enclosing folder and puts the cursor back on the folder we came from.
    pub fn up(&mut self) -> bool {
        let from = self.tab.path.file_name().map(|n| n.to_os_string());
        let moved = self.tab.up();
        if moved {
            self.filter.clear();
            self.reload_keeping(from);
        }
        moved
    }

    pub fn back(&mut self) -> bool {
        let from = self.tab.path.file_name().map(|n| n.to_os_string());
        let moved = self.tab.back();
        if moved {
            self.filter.clear();
            self.reload_keeping(from);
        }
        moved
    }

    pub fn forward(&mut self) -> bool {
        let moved = self.tab.forward();
        if moved {
            self.filter.clear();
            self.reload_keeping(None);
        }
        moved
    }

    /// Runs a pane-local action by registry id.
    pub fn apply(&mut self, id: &str) -> Outcome {
        match id {
            "cursor.down" => self.move_cursor(self.row_step()),
            "cursor.up" => self.move_cursor(-self.row_step()),
            "cursor.left" => {
                if self.tab.view == ViewMode::Icons {
                    self.move_cursor(-1);
                } else {
                    self.up();
                }
            }
            "cursor.right" => {
                if self.tab.view == ViewMode::Icons {
                    self.move_cursor(1);
                } else if self.current().is_some_and(|e| e.is_dir()) {
                    self.open();
                }
            }
            "view.list" => self.tab.view = ViewMode::List,
            "view.columns" => self.tab.view = ViewMode::Columns,
            "view.icons" => self.tab.view = ViewMode::Icons,
            "cursor.page_down" => self.move_cursor(20),
            "cursor.page_up" => self.move_cursor(-20),
            "cursor.first" => self.move_cursor(-(self.len() as isize)),
            "cursor.last" => self.move_cursor(self.len() as isize),
            "nav.open" => {
                return match self.open() {
                    Some(f) => Outcome::OpenFile(f),
                    None => Outcome::Handled,
                }
            }
            "nav.up" => {
                self.up();
            }
            "nav.back" => {
                self.back();
            }
            "nav.forward" => {
                self.forward();
            }
            "view.toggle_hidden" => self.toggle_hidden(),
            "view.reload" => self.reload(),
            "view.filter" => return Outcome::StartFilter,
            "select.all" => {
                let n = self.len();
                self.selection.select_all(n);
            }
            "select.invert" => {
                let n = self.len();
                self.selection.invert(n);
            }
            "select.toggle" => {
                self.selection.toggle(self.cursor);
                self.move_cursor(1);
            }
            _ => return Outcome::Unhandled,
        }
        Outcome::Handled
    }

    /// Paths to act on: the selection, or the cursor row when nothing is selected.
    pub fn targets(&self) -> Vec<PathBuf> {
        if self.loading() {
            return vec![]; // never act on rows from the previous folder
        }
        if self.selection.is_empty() {
            self.current().map(|e| vec![e.path.clone()]).unwrap_or_default()
        } else {
            self.selection.indices().filter_map(|i| self.row(i)).map(|e| e.path.clone()).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tree() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for dir in ["beta", "alpha"] {
            fs::create_dir(d.path().join(dir)).unwrap();
        }
        fs::write(d.path().join("alpha/inner.txt"), b"x").unwrap();
        fs::write(d.path().join("file2.txt"), b"x").unwrap();
        fs::write(d.path().join("file10.txt"), b"x").unwrap();
        fs::write(d.path().join(".hidden"), b"x").unwrap();
        d
    }

    fn names(p: &PaneModel) -> Vec<String> {
        (0..p.len()).map(|i| p.row(i).unwrap().name.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn lists_folders_first_natural_and_hides_dotfiles() {
        let d = tree();
        let mut p = PaneModel::new(d.path());
        assert_eq!(names(&p), ["alpha", "beta", "file2.txt", "file10.txt"]);
        p.toggle_hidden();
        assert!(names(&p).contains(&".hidden".to_string()));
    }

    #[test]
    fn cursor_clamps_and_open_up_restores_position() {
        let d = tree();
        let mut p = PaneModel::new(d.path());
        p.move_cursor(-5);
        assert_eq!(p.cursor, 0);
        p.move_cursor(99);
        assert_eq!(p.cursor, 3);
        p.cursor = 0; // alpha
        assert_eq!(p.open(), None);
        assert_eq!(names(&p), ["inner.txt"]);
        assert!(p.up());
        assert_eq!(p.current().unwrap().name, "alpha", "cursor returns to the folder we left");
        assert!(p.back());
        assert_eq!(p.tab.path, d.path().join("alpha"));
        assert!(p.forward());
        assert_eq!(p.tab.path, d.path());
    }

    #[test]
    fn open_on_a_file_returns_its_path() {
        let d = tree();
        let mut p = PaneModel::new(d.path());
        p.cursor = 2;
        assert_eq!(p.open(), Some(d.path().join("file2.txt")));
    }

    #[test]
    fn filter_narrows_and_clears_on_navigation() {
        let d = tree();
        let mut p = PaneModel::new(d.path());
        p.set_filter("FILE");
        assert_eq!(names(&p), ["file2.txt", "file10.txt"]);
        p.set_filter("zzz");
        assert!(p.is_empty() && p.current().is_none() && p.targets().is_empty());
        p.set_filter("");
        p.cursor = 0;
        p.open();
        assert_eq!(names(&p), ["inner.txt"]);
    }

    #[test]
    fn targets_prefer_selection_over_cursor() {
        let d = tree();
        let mut p = PaneModel::new(d.path());
        p.cursor = 1;
        assert_eq!(p.targets(), vec![d.path().join("beta")]);
        p.selection.click(2);
        p.selection.toggle(3);
        assert_eq!(p.targets().len(), 2);
    }

    #[test]
    fn apply_runs_registry_actions() {
        let d = tree();
        let mut p = PaneModel::new(d.path());
        assert_eq!(p.apply("cursor.last"), Outcome::Handled);
        assert_eq!(p.cursor, 3);
        assert_eq!(p.apply("cursor.first"), Outcome::Handled);
        assert_eq!(p.cursor, 0);
        assert_eq!(p.apply("select.toggle"), Outcome::Handled);
        assert_eq!((p.selection.len(), p.cursor), (1, 1));
        assert_eq!(p.apply("select.all"), Outcome::Handled);
        assert_eq!(p.selection.len(), 4);
        p.cursor = 2;
        assert_eq!(p.apply("nav.open"), Outcome::OpenFile(d.path().join("file2.txt")));
        assert_eq!(p.apply("view.filter"), Outcome::StartFilter);
        assert_eq!(p.apply("pane.split_right"), Outcome::Unhandled);
        p.cursor = 0;
        p.apply("nav.open");
        assert_eq!(p.apply("nav.up"), Outcome::Handled);
        assert_eq!(p.tab.path, d.path());
    }

    #[test]
    fn view_modes_change_how_arrows_move() {
        let d = tree(); // alpha, beta, file2.txt, file10.txt
        let mut p = PaneModel::new(d.path());
        p.apply("view.icons");
        assert_eq!(p.tab.view, ViewMode::Icons);
        p.apply("cursor.right");
        assert_eq!(p.cursor, 1, "right moves one tile");
        p.apply("cursor.down");
        assert_eq!(p.cursor, 3, "down moves to the last tile (clamped past the grid row)");
        p.apply("cursor.left");
        assert_eq!(p.cursor, 2);

        p.apply("view.list");
        assert_eq!(p.tab.view, ViewMode::List);
        p.cursor = 0; // alpha, a folder
        p.apply("cursor.right");
        assert_eq!(names(&p), ["inner.txt"], "right enters a folder in lists");
        p.apply("cursor.left");
        assert_eq!(p.current().unwrap().name, "alpha", "left goes up and lands on the folder we left");
        p.apply("view.columns");
        assert_eq!(p.tab.view, ViewMode::Columns);
    }

    #[test]
    fn every_cursor_and_selection_registry_action_is_handled_by_the_pane() {
        let d = tree();
        let mut p = PaneModel::new(d.path());
        for act in crate::actions::REGISTRY.iter().filter(|a| a.id.starts_with("cursor.")) {
            assert_ne!(p.apply(act.id), Outcome::Unhandled, "{}", act.id);
        }
    }

    #[test]
    fn unreadable_folder_shows_an_error_not_a_panic() {
        let p = PaneModel::new("/definitely/not/here");
        assert!(p.error.is_some() && p.is_empty());
    }
}
