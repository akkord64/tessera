//! The workspace: a layout of panes, each with live folder state. Routes registry actions to the
//! layout (split, close, focus, presets) or to the focused pane, and turns copy and move into
//! transfer requests for the caller to hand to the job engine.
use crate::{
    layout::{Dir, Layout, PaneId, Preset, Toward},
    pane::{Outcome, PaneModel},
};
use std::{
    collections::{BTreeMap, HashSet},
    ffi::OsString,
    path::PathBuf,
};
use tessera_tools::compare::{compare, plan_sync, sync_select, Status, SyncAction, SyncMode, SyncSelect};

/// How a copy between two panes travels.
#[derive(Clone)]
pub enum Via {
    /// Both panes are on the local disk.
    Local,
    /// Local files up to the remote pane's connection.
    Upload(std::sync::Arc<dyn tessera_ops::Transport>),
    /// Remote files down to the local pane's folder.
    Download(std::sync::Arc<dyn tessera_ops::Transport>),
}

impl std::fmt::Debug for Via {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Via::Local => "Local",
            Via::Upload(_) => "Upload",
            Via::Download(_) => "Download",
        })
    }
}

impl PartialEq for Via {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Via::Local, Via::Local) => true,
            (Via::Upload(a), Via::Upload(b)) | (Via::Download(a), Via::Download(b)) => std::sync::Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}
impl Eq for Via {}

/// Whether two paths are on the same filesystem, so a move is a cheap rename. Unknown counts as
/// different, which falls back to the safe choice, copy.
fn same_volume(a: &std::path::Path, b: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (a.symlink_metadata(), b.metadata()) {
        (Ok(x), Ok(y)) => x.dev() == y.dev(),
        _ => false,
    }
}

/// Actions that are safe in a remote pane. Everything else would act on the local disk using a
/// remote path (trashing `/etc` locally because the server has an `/etc`), so it is refused.
fn allowed_in_remote(id: &str) -> bool {
    id.starts_with("cursor.")
        || id.starts_with("select.")
        || id.starts_with("pane.")
        || id.starts_with("layout.")
        || id.starts_with("tab.")
        || id.starts_with("workspace.")
        || id.starts_with("app.")
        || id.starts_with("remote.")
        || matches!(
            id,
            "nav.open"
                | "nav.up"
                | "nav.back"
                | "nav.forward"
                | "view.list"
                | "view.columns"
                | "view.icons"
                | "view.toggle_hidden"
                | "view.filter"
                | "view.reload"
                | "file.copy_to_other"
                | "file.copy_path"
        )
}

#[derive(Debug, PartialEq, Eq)]
pub enum WsOutcome {
    Handled,
    OpenFile(PathBuf),
    StartFilter,
    /// Copy or move `sources` into `dest`.
    Transfer { mv: bool, sources: Vec<PathBuf>, dest: PathBuf, via: Via },
    /// Ask which saved connection to open in this pane.
    PromptConnect,
    /// Ask for the details of a new saved connection.
    PromptAddRemote,
    /// Move these to the Trash.
    Trash(Vec<PathBuf>),
    /// Put the most recently trashed batch back.
    Undo,
    /// Ask for a new name for this item.
    Rename(PathBuf),
    /// Ask for a folder to go to.
    PromptGoTo,
    /// Ask what to search for under this folder.
    PromptSearch(PathBuf),
    /// Ask for a Finder tag name to add to, or remove from, these items.
    PromptTag { targets: Vec<PathBuf>, add: bool },
    /// Compress these into a new zip at `out` (a free name in the focused folder).
    Compress { sources: Vec<PathBuf>, out: PathBuf },
    /// Like `Compress`, but ask for a password first (zip only, AES-256).
    PromptArchivePassword { sources: Vec<PathBuf>, out: PathBuf },
    /// Unpack this archive into the new folder `dest`.
    Extract { archive: PathBuf, dest: PathBuf },
    /// Open this archive as a browsable folder (the view unpacks it to a cache first).
    BrowseArchive(PathBuf),
    /// Show this item in Finder.
    Reveal(PathBuf),
    /// Put this text on the clipboard.
    CopyPath(String),
    /// Ask for batch-rename rules for these items.
    BatchRename(Vec<PathBuf>),
    /// Compute hashes of this file.
    Hash(PathBuf),
    /// Ask for a wildcard pattern to select by.
    PromptSelectPattern,
    /// Permanently delete these, once the user confirms.
    ConfirmDelete(Vec<PathBuf>),
    /// Toggle a Quick Look preview of this item.
    QuickLook(PathBuf),
    /// Lines for a result panel.
    Info(Vec<String>),
    /// A sync plan waiting for the user's yes. `left` and `right` are the compared folders.
    ConfirmSync { summary: String, actions: Vec<tessera_tools::compare::SyncAction>, left: PathBuf, right: PathBuf },
    /// A message for the status line.
    Notice(String),
    Unhandled,
}

/// One pane's tabs, each with its own live folder state.
struct TabSet {
    tabs: Vec<PaneModel>,
    active: usize,
    closed: Vec<PathBuf>,
}

impl TabSet {
    fn from_layout_pane(lp: &crate::layout::PaneModel) -> Self {
        let tabs: Vec<_> = lp.tabs.iter().cloned().map(PaneModel::with_tab).collect();
        let active = lp.active.min(tabs.len().saturating_sub(1));
        Self { tabs, active, closed: vec![] }
    }
    fn current(&self) -> &PaneModel {
        &self.tabs[self.active]
    }
    fn current_mut(&mut self) -> &mut PaneModel {
        &mut self.tabs[self.active]
    }
}

pub struct Workspace {
    pub layout: Layout,
    panes: BTreeMap<PaneId, TabSet>,
    /// Folders visited, for jump-to-folder suggestions.
    history: crate::jump::Frecency,
    history_dirty: bool,
    /// Files collected from anywhere, to act on later.
    shelf: crate::shelf::Shelf,
    shelf_dirty: bool,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Workspace {
    pub fn new(path: impl Into<PathBuf> + Clone) -> Self {
        Self::from_layout(Layout::from_preset(Preset::Single, path))
    }

    /// Builds pane state from the folder each layout pane last showed.
    pub fn from_layout(layout: Layout) -> Self {
        let panes = layout
            .pane_ids()
            .map(|id| (id, TabSet::from_layout_pane(layout.pane(id).expect("listed id"))))
            .collect();
        Self {
            layout,
            panes,
            history: Default::default(),
            history_dirty: false,
            shelf: Default::default(),
            shelf_dirty: false,
        }
    }

    /// The active tab of a pane.
    pub fn pane(&self, id: PaneId) -> Option<&PaneModel> {
        self.panes.get(&id).map(TabSet::current)
    }
    pub fn pane_mut(&mut self, id: PaneId) -> Option<&mut PaneModel> {
        self.panes.get_mut(&id).map(TabSet::current_mut)
    }
    pub fn focused(&self) -> &PaneModel {
        self.panes[&self.layout.focus()].current()
    }
    pub fn focused_mut(&mut self) -> &mut PaneModel {
        let f = self.layout.focus();
        self.panes.get_mut(&f).expect("focus is a pane").current_mut()
    }

    /// Makes tab `i` of a pane the active one. False when there is no such tab.
    pub fn select_tab(&mut self, pane: PaneId, i: usize) -> bool {
        match self.panes.get_mut(&pane) {
            Some(ts) if i < ts.tabs.len() => {
                ts.active = i;
                self.layout.set_focus(pane);
                true
            }
            _ => false,
        }
    }

    /// Moves a tab within its pane. The active tab stays the same tab wherever it lands.
    pub fn reorder_tab(&mut self, pane: PaneId, from: usize, to: usize) -> bool {
        let Some(ts) = self.panes.get_mut(&pane) else { return false };
        let n = ts.tabs.len();
        if from >= n || to >= n || from == to {
            return false;
        }
        let tab = ts.tabs.remove(from);
        ts.tabs.insert(to, tab);
        ts.active = if ts.active == from {
            to
        } else if from < ts.active && to >= ts.active {
            ts.active - 1
        } else if from > ts.active && to <= ts.active {
            ts.active + 1
        } else {
            ts.active
        };
        true
    }

    /// Moves tab `i` of one pane into another, keeping its folder, history and listing. The
    /// destination takes focus with that tab active. A pane always keeps at least one tab.
    pub fn move_tab_to_pane(&mut self, from: PaneId, i: usize, to: PaneId) -> Result<(), String> {
        if from == to {
            return Err("That tab is already in this pane".into());
        }
        if !self.panes.contains_key(&to) {
            return Err("No such pane".into());
        }
        let src = self.panes.get_mut(&from).ok_or("No such pane")?;
        if i >= src.tabs.len() {
            return Err("No such tab".into());
        }
        if src.tabs.len() <= 1 {
            return Err("A pane keeps at least one tab".into());
        }
        let tab = src.tabs.remove(i);
        src.active = src.active.min(src.tabs.len() - 1);
        let dst = self.panes.get_mut(&to).expect("checked");
        dst.tabs.push(tab);
        dst.active = dst.tabs.len() - 1;
        self.layout.set_focus(to);
        Ok(())
    }

    /// Tab titles (folder names) and the active index for a pane, for drawing a tab strip.
    pub fn tab_strip(&self, id: PaneId) -> Option<(Vec<String>, usize)> {
        let t = self.panes.get(&id)?;
        let names = t
            .tabs
            .iter()
            .map(|m| {
                let n = m.tab.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
                if m.tab.pinned { format!("● {n}") } else { n }
            })
            .collect();
        Some((names, t.active))
    }

    /// The pane that copy and move target: the next one in layout order after the focus.
    pub fn other_pane(&self) -> Option<PaneId> {
        let order: Vec<_> = self.layout.rects().into_iter().map(|(id, _)| id).collect();
        let at = order.iter().position(|&id| id == self.layout.focus())?;
        (order.len() > 1).then(|| order[(at + 1) % order.len()])
    }

    /// Layout JSON with every pane's current folder written back, ready to save.
    pub fn save_json(&mut self) -> String {
        let ids: Vec<_> = self.panes.keys().copied().collect();
        for id in ids {
            self.sync_layout_path(id);
        }
        self.layout.to_json()
    }

    pub fn restore_json(json: &str) -> Result<Self, serde_json::Error> {
        Ok(Self::from_layout(Layout::from_json(json)?))
    }

    /// Writes the workspace atomically. Creates parent folders.
    pub fn save_to(&mut self, file: &std::path::Path) -> std::io::Result<()> {
        if let Some(d) = file.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, self.save_json())?;
        std::fs::rename(tmp, file)
    }

    /// Loads a saved workspace. Panes whose folder no longer exists fall back to `fallback`.
    /// Returns None when there is no saved file or it cannot be read as a workspace.
    pub fn load_from(file: &std::path::Path, fallback: &std::path::Path) -> Option<Self> {
        let json = std::fs::read_to_string(file).ok()?;
        let mut layout = Layout::from_json(&json).ok()?;
        let ids: Vec<_> = layout.pane_ids().collect();
        for id in ids {
            if let Some(lp) = layout.pane_mut(id) {
                for t in &mut lp.tabs {
                    if !t.path.is_dir() {
                        t.path = fallback.to_path_buf();
                    }
                }
            }
        }
        Some(Self::from_layout(layout))
    }

    /// Re-syncs pane state after the layout's pane set changed.
    fn sync_panes(&mut self) {
        let ids: Vec<_> = self.layout.pane_ids().collect();
        self.panes.retain(|id, _| ids.contains(id));
        for id in ids {
            if !self.panes.contains_key(&id) {
                // A new pane opens on the folder of the pane it was split from (the layout set it).
                let ts = TabSet::from_layout_pane(self.layout.pane(id).expect("listed id"));
                self.panes.insert(id, ts);
            }
        }
    }

    /// Writes a pane's tabs (with history) and active index into the layout.
    fn sync_layout_path(&mut self, id: PaneId) {
        if let (Some(ts), Some(lp)) = (self.panes.get(&id), self.layout.pane_mut(id)) {
            // A remote tab is saved as the local folder it came from; connections are not restored.
            lp.tabs = ts
                .tabs
                .iter()
                .map(|m| {
                    let mut t = m.tab.clone();
                    if m.is_remote() {
                        t.path = m.last_local.clone();
                    }
                    t
                })
                .collect();
            lp.active = ts.active;
        }
    }

    fn apply_tab_action(&mut self, id: &str) -> bool {
        let focus = self.layout.focus();
        let ts = self.panes.get_mut(&focus).expect("focus is a pane");
        match id {
            "tab.new" => {
                let path = ts.current().tab.path.clone();
                ts.tabs.push(PaneModel::new(path));
                ts.active = ts.tabs.len() - 1;
            }
            "tab.close" => {
                if ts.tabs.len() > 1 && !ts.current().tab.pinned {
                    let gone = ts.tabs.remove(ts.active);
                    ts.closed.push(gone.tab.path);
                    ts.active = ts.active.min(ts.tabs.len() - 1);
                }
            }
            "tab.reopen" => {
                if let Some(p) = ts.closed.pop() {
                    ts.tabs.push(PaneModel::new(p));
                    ts.active = ts.tabs.len() - 1;
                }
            }
            "tab.move_left" | "tab.move_right" => {
                let (a, n) = (ts.active, ts.tabs.len());
                let to = if id == "tab.move_left" { a.checked_sub(1) } else { (a + 1 < n).then_some(a + 1) };
                if let Some(to) = to {
                    self.reorder_tab(focus, a, to);
                }
            }
            "tab.to_other_pane" => {
                if let Some(other) = self.other_pane() {
                    let a = self.panes[&focus].active;
                    let _ = self.move_tab_to_pane(focus, a, other);
                }
            }
            "tab.next" => ts.active = (ts.active + 1) % ts.tabs.len(),
            "tab.prev" => ts.active = (ts.active + ts.tabs.len() - 1) % ts.tabs.len(),
            "tab.pin" => {
                let t = &mut ts.current_mut().tab;
                t.pinned = !t.pinned;
            }
            _ => return false,
        }
        true
    }

    /// Applies finished background listings in every tab of every pane. Returns whether any rows
    /// changed (redraw) and whether any listing is still in flight (keep polling).
    pub fn poll_listings(&mut self) -> (bool, bool) {
        let (mut changed, mut loading) = (false, false);
        for ts in self.panes.values_mut() {
            for t in &mut ts.tabs {
                changed |= t.poll();
                loading |= t.loading();
            }
        }
        (changed, loading)
    }

    /// Waits for every pending listing. For tests; the UI polls instead.
    pub fn settle(&mut self) {
        for ts in self.panes.values_mut() {
            for t in &mut ts.tabs {
                t.wait_loaded();
            }
        }
    }

    /// What dragging row `row` of pane `id` offers to the system: the whole selection when the row
    /// is part of it, otherwise just that row, each paired with whether it is a folder. A remote
    /// pane offers nothing: its paths are not files on this disk.
    pub fn drag_payload(&self, id: PaneId, row: usize) -> Vec<(PathBuf, bool)> {
        let Some(p) = self.pane(id) else { return vec![] };
        if p.is_remote() || p.loading() {
            return vec![];
        }
        let rows: Vec<usize> = if p.selection.contains(row) { p.selection.indices().collect() } else { vec![row] };
        rows.into_iter().filter_map(|i| p.row(i)).map(|e| (e.path.clone(), e.is_dir())).collect()
    }

    /// Files dropped on a pane, from the other pane or from Finder. Like Finder, a drop moves the
    /// files when they are on the same volume as the target folder and copies them otherwise
    /// (and always copies to a remote pane); `force_copy` (Option held) copies regardless.
    /// Refuses a drop that would put a folder inside itself or files where they already are.
    pub fn drop_files(&mut self, target: PaneId, paths: Vec<PathBuf>, force_copy: bool) -> WsOutcome {
        let Some(tp) = self.pane(target) else { return WsOutcome::Handled };
        if paths.is_empty() {
            return WsOutcome::Handled;
        }
        let dest = tp.tab.path.clone();
        let via = match tp.transport() {
            Some(t) => Via::Upload(t),
            None => Via::Local,
        };
        let mut mv = false;
        if via == Via::Local {
            if let Some(p) = paths.iter().find(|p| p.is_dir() && dest.starts_with(p)) {
                return WsOutcome::Notice(format!("Cannot put {} inside itself", p.display()));
            }
            if paths.iter().all(|p| p.parent() == Some(dest.as_path())) {
                return WsOutcome::Notice("Already in this folder".into());
            }
            mv = !force_copy && paths.iter().all(|p| same_volume(p, &dest));
        }
        WsOutcome::Transfer { mv, sources: paths, dest, via }
    }

    /// Opens a saved connection in the focused pane.
    pub fn attach_remote(&mut self, t: std::sync::Arc<dyn tessera_ops::Transport>) {
        self.focused_mut().connect_remote(t);
    }

    pub fn shelf(&self) -> &crate::shelf::Shelf {
        &self.shelf
    }

    /// Replaces the shelf, e.g. with one loaded from disk.
    pub fn set_shelf(&mut self, s: crate::shelf::Shelf) {
        self.shelf = s;
        self.shelf_dirty = false;
    }

    /// True once if the shelf changed since the last call, so the caller knows to save it.
    pub fn take_shelf_dirty(&mut self) -> bool {
        std::mem::take(&mut self.shelf_dirty)
    }

    /// Puts files on the shelf (from a drop, or from the selection). Returns how many were new.
    pub fn shelf_add(&mut self, paths: Vec<PathBuf>) -> usize {
        let n = self.shelf.add(paths.into_iter().filter(|p| p.symlink_metadata().is_ok()));
        if n > 0 {
            self.shelf_dirty = true;
        }
        n
    }

    /// Sends the shelf's files to the focused pane's folder. A move empties the shelf, since
    /// those files are no longer where it remembered them; a copy leaves it for the next use.
    fn shelf_transfer(&mut self, mv: bool) -> WsOutcome {
        let gone = self.shelf.prune_missing();
        if !gone.is_empty() {
            self.shelf_dirty = true;
        }
        // Into the folder under the cursor when it is open in the list, else this folder.
        let dest = self.focused().target_dir();
        let sources: Vec<PathBuf> = self.shelf.items().to_vec();
        if sources.is_empty() {
            return WsOutcome::Notice("The shelf is empty".into());
        }
        // The same guards as a drop: no folder inside itself, nothing onto its own folder.
        if let Some(p) = sources.iter().find(|p| p.is_dir() && dest.starts_with(p)) {
            return WsOutcome::Notice(format!("Cannot put {} inside itself", p.display()));
        }
        if sources.iter().all(|p| p.parent() == Some(dest.as_path())) {
            return WsOutcome::Notice("Everything on the shelf is already in this folder".into());
        }
        if mv {
            self.shelf.clear();
            self.shelf_dirty = true;
        }
        WsOutcome::Transfer { mv, sources, dest, via: Via::Local }
    }

    /// Replaces the visit history, e.g. with one loaded from disk.
    pub fn set_history(&mut self, h: crate::jump::Frecency) {
        self.history = h;
        self.history_dirty = false;
    }

    pub fn history(&self) -> &crate::jump::Frecency {
        &self.history
    }

    /// True once if the history changed since the last call, so the caller knows to save it.
    pub fn take_history_dirty(&mut self) -> bool {
        std::mem::take(&mut self.history_dirty)
    }

    /// Folders from the visit history matching what was typed, best first.
    pub fn suggest_folders(&self, query: &str, limit: usize) -> Vec<PathBuf> {
        self.history.suggest(query, now_secs(), limit)
    }

    /// Counts the focused pane's folder as visited when navigation moved it somewhere new.
    fn note_visit_if_moved(&mut self, before: &std::path::Path) {
        let p = self.focused();
        if p.is_remote() || p.tab.path == before || !p.tab.path.is_dir() {
            return;
        }
        let path = p.tab.path.clone();
        self.history.record(&path, now_secs());
        self.history_dirty = true;
    }

    /// Takes the pane to the folder holding `path` and puts the cursor on it. For search results.
    pub fn reveal_path(&mut self, path: &std::path::Path) -> Result<(), String> {
        let dir = if path.is_dir() { path } else { path.parent().ok_or("That item has no folder")? };
        if !dir.is_dir() {
            return Err(format!("{} is gone", dir.display()));
        }
        let before = self.focused().tab.path.clone();
        let p = self.focused_mut();
        if p.is_remote() {
            return Err("Search results are local; disconnect this pane first".into());
        }
        p.tab.go(dir);
        p.set_filter("");
        match (path.is_dir(), path.file_name()) {
            (false, Some(name)) => p.reload_and_select(name),
            _ => p.reload(),
        }
        self.note_visit_if_moved(&before);
        Ok(())
    }

    pub fn apply(&mut self, id: &str) -> WsOutcome {
        let before = self.focused().tab.path.clone();
        let out = self.apply_inner(id);
        self.note_visit_if_moved(&before);
        match out {
            // A remote path like /etc/hosts also names a local file: never hand it to the system.
            WsOutcome::OpenFile(_) if self.focused().is_remote() => {
                WsOutcome::Notice("Remote files cannot be opened yet; copy it to a local pane first".into())
            }
            // Archives open as folders, like QSpace; everything else goes to its default app.
            WsOutcome::OpenFile(p) if tessera_archive::Format::detect(&p).is_some() => WsOutcome::BrowseArchive(p),
            other => other,
        }
    }

    fn apply_inner(&mut self, id: &str) -> WsOutcome {
        let focus = self.layout.focus();
        if self.focused().is_remote() && !allowed_in_remote(id) {
            return WsOutcome::Notice("Not available in a remote pane yet".into());
        }
        match id {
            "remote.connect" => return WsOutcome::PromptConnect,
            "remote.add" => return WsOutcome::PromptAddRemote,
            "remote.disconnect" => {
                self.focused_mut().disconnect_remote();
            }
            "pane.split_right" | "pane.split_down" => {
                self.sync_layout_path(focus); // the new pane opens where this one is now
                let dir = if id == "pane.split_right" { Dir::Row } else { Dir::Column };
                self.layout.split(focus, dir);
                self.sync_panes();
            }
            "pane.close" => {
                self.layout.close(focus);
                self.sync_panes();
            }
            "pane.focus_left" => {
                self.layout.move_focus(Toward::Left);
            }
            "pane.focus_right" => {
                self.layout.move_focus(Toward::Right);
            }
            "pane.focus_up" => {
                self.layout.move_focus(Toward::Up);
            }
            "pane.focus_down" => {
                self.layout.move_focus(Toward::Down);
            }
            "pane.maximize" => self.layout.toggle_maximize(),
            "file.trash" => {
                let t = self.focused().targets();
                return if t.is_empty() { WsOutcome::Handled } else { WsOutcome::Trash(t) };
            }
            "file.undo" => return WsOutcome::Undo,
            "file.rename" => {
                return match self.focused().current() {
                    Some(e) => WsOutcome::Rename(e.path.clone()),
                    None => WsOutcome::Handled,
                }
            }
            "select.pattern" => return WsOutcome::PromptSelectPattern,
            "file.delete_permanently" => {
                let t = self.focused().targets();
                return if t.is_empty() { WsOutcome::Handled } else { WsOutcome::ConfirmDelete(t) };
            }
            "view.quick_look" => {
                return match self.focused().current() {
                    Some(e) => WsOutcome::QuickLook(e.path.clone()),
                    None => WsOutcome::Handled,
                }
            }
            "sync.select_matching" => return self.sync_select(SyncSelect::Matching),
            "sync.select_unique" => return self.sync_select(SyncSelect::Unique),
            "sync.select_newer" => return self.sync_select(SyncSelect::Newer),
            "sync.select_different" => return self.sync_select(SyncSelect::Different),
            "sync.compare_folders" => return self.compare_panes(),
            "sync.run" => return self.plan_sync_panes(SyncMode::Update, "Update"),
            "sync.run_two_way" => return self.plan_sync_panes(SyncMode::TwoWay, "Two-way"),
            "file.batch_rename" => {
                let t = self.focused().targets();
                return if t.is_empty() { WsOutcome::Handled } else { WsOutcome::BatchRename(t) };
            }
            "file.hash" => {
                return match self.focused().current() {
                    Some(e) if !e.is_dir() => WsOutcome::Hash(e.path.clone()),
                    Some(_) => WsOutcome::Notice("Hashes are for files, not folders".into()),
                    None => WsOutcome::Handled,
                }
            }
            "nav.expand_toggle" => {
                let on_folder = self.focused_mut().toggle_expand();
                return if on_folder { WsOutcome::Handled } else { WsOutcome::Notice("Put the cursor on a local folder to open it in place".into()) };
            }
            "file.new_folder" => {
                // Inside the folder under the cursor when it is open in the list.
                let dir = self.focused().target_dir();
                return match tessera_fs::edit::new_folder(&dir) {
                    Ok(p) => {
                        let name = p.file_name().expect("has a name").to_os_string();
                        self.focused_mut().reload_and_select(&name);
                        WsOutcome::Rename(p) // like Finder, name it straight away
                    }
                    Err(e) => WsOutcome::Notice(format!("Could not create folder: {e}")),
                };
            }
            "file.copy_path" => {
                let t = self.focused().targets();
                return if t.is_empty() {
                    WsOutcome::Handled
                } else {
                    WsOutcome::CopyPath(t.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n"))
                };
            }
            "nav.reveal_in_finder" => {
                return match self.focused().current() {
                    Some(e) => WsOutcome::Reveal(e.path.clone()),
                    None => WsOutcome::Reveal(self.focused().tab.path.clone()),
                }
            }
            "nav.go_to_folder" => return WsOutcome::PromptGoTo,
            "nav.search" => return WsOutcome::PromptSearch(self.focused().tab.path.clone()),
            "shelf.add" => {
                let t = self.focused().targets();
                if t.is_empty() {
                    return WsOutcome::Handled;
                }
                let n = self.shelf_add(t);
                let total = self.shelf.len();
                return WsOutcome::Notice(if n == 0 {
                    format!("Already on the shelf ({total} item{})", if total == 1 { "" } else { "s" })
                } else {
                    format!("Added {n} to the shelf ({total} item{})", if total == 1 { "" } else { "s" })
                });
            }
            "file.tag_add" | "file.tag_remove" => {
                let targets = self.focused().targets();
                if targets.is_empty() {
                    return WsOutcome::Handled;
                }
                return WsOutcome::PromptTag { targets, add: id == "file.tag_add" };
            }
            "file.archive" | "file.archive_password" => {
                let sources = self.focused().targets();
                if sources.is_empty() {
                    return WsOutcome::Handled;
                }
                let dir = self.focused().tab.path.clone();
                let out = crate::archives::unique_path(&dir, &crate::archives::archive_file_name(&sources));
                return if id == "file.archive_password" {
                    WsOutcome::PromptArchivePassword { sources, out }
                } else {
                    WsOutcome::Compress { sources, out }
                };
            }
            "file.extract" => {
                let Some(e) = self.focused().current() else { return WsOutcome::Handled };
                if tessera_archive::Format::detect(&e.path).is_none() {
                    return WsOutcome::Notice("Not an archive this app can extract (zip, tar, tar.gz)".into());
                }
                let archive = e.path.clone();
                let dir = self.focused().tab.path.clone();
                let dest = crate::archives::unique_path(&dir, &crate::archives::extract_folder_name(&archive));
                return WsOutcome::Extract { archive, dest };
            }
            "shelf.copy_here" => return self.shelf_transfer(false),
            "shelf.move_here" => return self.shelf_transfer(true),
            "shelf.clear" => {
                self.shelf.clear();
                self.shelf_dirty = true;
                return WsOutcome::Notice("Shelf emptied".into());
            }
            "file.copy_to_other" | "file.move_to_other" => {
                let Some(other) = self.other_pane() else { return WsOutcome::Handled };
                let sources = self.focused().targets();
                let dest = self.pane(other).expect("other is a pane").tab.path.clone();
                if sources.is_empty() {
                    return WsOutcome::Handled;
                }
                let mv = id == "file.move_to_other";
                let via = match (self.focused().transport(), self.pane(other).expect("pane").transport()) {
                    (None, None) => Via::Local,
                    (None, Some(t)) => Via::Upload(t),
                    (Some(t), None) => Via::Download(t),
                    (Some(_), Some(_)) => {
                        return WsOutcome::Notice("Copying between two remote panes is not supported yet".into())
                    }
                };
                if mv && via != Via::Local {
                    return WsOutcome::Notice("Move to or from a remote pane is not supported yet; copy instead".into());
                }
                return WsOutcome::Transfer { mv, sources, dest, via };
            }
            _ => {
                if let Some(p) = Preset::ALL.iter().find(|p| p.action_id() == id) {
                    self.sync_layout_path(focus);
                    let path = self.focused().tab.path.clone();
                    self.layout = Layout::from_preset(*p, path);
                    self.sync_panes();
                    // from_preset reuses ids from 0, so rebuild every pane's state.
                    self.panes.clear();
                    self.sync_panes();
                    return WsOutcome::Handled;
                }
                if self.apply_tab_action(id) {
                    return WsOutcome::Handled;
                }
                return match self.focused_mut().apply(id) {
                    Outcome::Handled => WsOutcome::Handled,
                    Outcome::OpenFile(f) => WsOutcome::OpenFile(f),
                    Outcome::StartFilter => WsOutcome::StartFilter,
                    Outcome::Unhandled => WsOutcome::Unhandled,
                };
            }
        }
        WsOutcome::Handled
    }

    /// The compared pair: the focused pane's folder (left) and the other pane's (right).
    fn pair(&self) -> Result<(PathBuf, PathBuf, PaneId), String> {
        let other = self.other_pane().ok_or("Open a second pane to compare")?;
        Ok((self.focused().tab.path.clone(), self.pane(other).expect("pane").tab.path.clone(), other))
    }

    /// Selects matching, unique, newer or different files in both panes (direct children only,
    /// by size and time).
    fn sync_select(&mut self, what: SyncSelect) -> WsOutcome {
        let (l, r, other) = match self.pair() {
            Ok(p) => p,
            Err(e) => return WsOutcome::Notice(e),
        };
        let diffs = match compare(&l, &r, false) {
            Ok(d) => d,
            Err(e) => return WsOutcome::Notice(format!("Could not compare: {e}")),
        };
        let pick = |for_left: bool| -> HashSet<OsString> {
            sync_select(&diffs, what, for_left)
                .into_iter()
                .filter(|p| p.components().count() == 1)
                .map(|p| p.as_os_str().to_os_string())
                .collect()
        };
        let (pl, pr) = (pick(true), pick(false));
        let nl = self.focused_mut().select_names(&pl);
        let nr = self.pane_mut(other).expect("pane").select_names(&pr);
        WsOutcome::Notice(format!("Selected {nl} here and {nr} in the other pane"))
    }

    fn compare_panes(&mut self) -> WsOutcome {
        let (l, r, _) = match self.pair() {
            Ok(p) => p,
            Err(e) => return WsOutcome::Notice(e),
        };
        let diffs = match compare(&l, &r, false) {
            Ok(d) => d,
            Err(e) => return WsOutcome::Notice(format!("Could not compare: {e}")),
        };
        let count = |s: Status| diffs.iter().filter(|d| d.status == s).count();
        let mut lines = vec![
            format!("{}  ↔  {}   (Esc to close)", l.display(), r.display()),
            format!(
                "same {} · only left {} · only right {} · left newer {} · right newer {} · different {}",
                count(Status::Same),
                count(Status::LeftOnly),
                count(Status::RightOnly),
                count(Status::LeftNewer),
                count(Status::RightNewer),
                count(Status::Different),
            ),
        ];
        const MAX: usize = 25;
        let marks = |s| match s {
            Status::LeftOnly => "left only ",
            Status::RightOnly => "right only",
            Status::LeftNewer => "left newer",
            Status::RightNewer => "right newer",
            Status::Different => "different ",
            Status::Same => "same      ",
        };
        let differing: Vec<_> = diffs.iter().filter(|d| d.status != Status::Same).collect();
        lines.extend(differing.iter().take(MAX).map(|d| format!("{}  {}", marks(d.status), d.rel.display())));
        if differing.len() > MAX {
            lines.push(format!("… and {} more", differing.len() - MAX));
        }
        WsOutcome::Info(lines)
    }

    fn plan_sync_panes(&mut self, mode: SyncMode, label: &str) -> WsOutcome {
        let (l, r, _) = match self.pair() {
            Ok(p) => p,
            Err(e) => return WsOutcome::Notice(e),
        };
        let diffs = match compare(&l, &r, false) {
            Ok(d) => d,
            Err(e) => return WsOutcome::Notice(format!("Could not compare: {e}")),
        };
        let actions = plan_sync(&l, &r, &diffs, mode);
        if actions.is_empty() {
            return WsOutcome::Notice("Folders are already in sync".into());
        }
        let copies = actions.iter().filter(|a| matches!(a, SyncAction::Copy { .. })).count();
        let deletes = actions.len() - copies;
        WsOutcome::ConfirmSync {
            summary: format!("{label} sync {} → {}: {copies} copies, {deletes} deletes. Enter to run, Esc to cancel", l.display(), r.display()),
            actions,
            left: l,
            right: r,
        }
    }

    /// Applies a rename the user typed; the cursor lands on the renamed item.
    pub fn rename(&mut self, from: &std::path::Path, new_name: &str) -> Result<(), String> {
        let to = tessera_fs::edit::rename(from, new_name).map_err(|e| e.to_string())?;
        if let Some(parent) = from.parent() {
            self.refresh_folder(parent);
        }
        if let Some(n) = to.file_name() {
            self.focused_mut().reload_and_select(n);
        }
        Ok(())
    }

    /// Adds or removes a Finder tag on each item. Returns how many actually changed (an item that
    /// already had the tag, or never had it, does not count). The first failure stops the run and
    /// is reported with how far it got.
    pub fn apply_tag(&mut self, targets: &[PathBuf], name: &str, add: bool) -> Result<usize, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Type a tag name, e.g. Red or Taxes".into());
        }
        if name.contains('\n') {
            return Err("A tag name cannot contain a line break".into());
        }
        let tag = tessera_tools::tags::Tag::named(name);
        let mut changed = 0;
        for p in targets {
            let r = if add { tessera_tools::tags::add_tag(p, &tag) } else { tessera_tools::tags::remove_tag(p, name) };
            match r {
                Ok(true) => changed += 1,
                Ok(false) => {}
                Err(e) => {
                    return Err(format!("{}: {e} (after changing {changed})", p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()))
                }
            }
        }
        self.focused_mut().reload();
        Ok(changed)
    }

    /// Adds files matching a typed wildcard pattern to the focused pane's selection.
    pub fn select_pattern(&mut self, pattern: &str) -> Result<usize, String> {
        if pattern.trim().is_empty() {
            return Err("type a pattern such as *.jpg".into());
        }
        Ok(self.focused_mut().select_pattern(pattern.trim()))
    }

    /// Goes to a typed folder path in the focused pane.
    pub fn go_to(&mut self, input: &str, home: &std::path::Path) -> Result<(), String> {
        let base = self.focused().tab.path.clone();
        // A real path wins; otherwise the best match from the visit history.
        let target = match tessera_fs::edit::resolve_folder(input, &base, home) {
            Ok(t) => t,
            Err(e) => self.suggest_folders(input, 1).into_iter().next().ok_or(e)?,
        };
        let p = self.focused_mut();
        p.tab.go(target);
        p.set_filter("");
        p.reload();
        self.note_visit_if_moved(&base);
        Ok(())
    }

    /// Applies the hidden-files setting to every tab of every pane (the setting is global).
    pub fn set_show_hidden_all(&mut self, on: bool) {
        for ts in self.panes.values_mut() {
            for p in &mut ts.tabs {
                if p.tab.show_hidden != on {
                    p.tab.show_hidden = on;
                    p.refilter();
                }
            }
        }
    }

    /// Whether the focused tab shows hidden files.
    pub fn show_hidden(&self) -> bool {
        self.focused().tab.show_hidden
    }

    /// After a transfer finishes, refresh the panes showing a changed folder.
    pub fn refresh_folder(&mut self, dir: &std::path::Path) {
        for ts in self.panes.values_mut() {
            for p in &mut ts.tabs {
                if p.tab.path == dir {
                    p.reload();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn two() -> (tempfile::TempDir, Workspace) {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir(d.path().join("dst")).unwrap();
        fs::write(d.path().join("a.txt"), b"a").unwrap();
        let mut w = Workspace::new(d.path());
        assert_eq!(w.apply("pane.split_right"), WsOutcome::Handled);
        (d, w)
    }

    #[test]
    fn split_creates_a_pane_on_the_same_folder_and_focuses_it() {
        let (d, w) = two();
        assert_eq!(w.layout.pane_ids().count(), 2);
        assert_eq!(w.focused().tab.path, d.path());
    }

    #[test]
    fn presets_build_the_right_number_of_live_panes() {
        let d = tempfile::tempdir().unwrap();
        let mut w = Workspace::new(d.path());
        for p in Preset::ALL {
            assert_eq!(w.apply(p.action_id()), WsOutcome::Handled);
            assert_eq!(w.layout.pane_ids().count(), p.pane_count(), "{:?}", p);
            for id in w.layout.pane_ids().collect::<Vec<_>>() {
                assert!(w.pane(id).is_some(), "{:?} pane {id} has no state", p);
            }
        }
    }

    #[test]
    fn focus_moves_and_close_returns_to_one_pane() {
        let (_d, mut w) = two();
        let right = w.layout.focus();
        w.apply("pane.focus_left");
        assert_ne!(w.layout.focus(), right);
        w.apply("pane.close");
        assert_eq!(w.layout.pane_ids().count(), 1);
        assert!(w.pane(w.layout.focus()).is_some());
    }

    #[test]
    fn copy_to_other_targets_the_other_panes_folder() {
        let (d, mut w) = two();
        // Focus is on the new right pane; send the other pane into dst, then copy from here.
        w.apply("pane.focus_left");
        let dst = d.path().join("dst");
        w.focused_mut().tab.go(&dst);
        w.focused_mut().reload();
        w.apply("pane.focus_right");
        let i = (0..w.focused().len()).find(|&i| w.focused().row(i).unwrap().name == "a.txt").unwrap();
        w.focused_mut().cursor = i;
        assert_eq!(
            w.apply("file.copy_to_other"),
            WsOutcome::Transfer { mv: false, sources: vec![d.path().join("a.txt")], dest: dst, via: Via::Local }
        );
    }

    #[test]
    fn trash_targets_selection_or_cursor_and_undo_is_requested() {
        let (d, mut w) = two();
        let i = (0..w.focused().len()).find(|&i| w.focused().row(i).unwrap().name == "a.txt").unwrap();
        w.focused_mut().cursor = i;
        assert_eq!(w.apply("file.trash"), WsOutcome::Trash(vec![d.path().join("a.txt")]));
        assert_eq!(w.apply("file.undo"), WsOutcome::Undo);
    }

    #[test]
    fn single_pane_has_no_transfer_target() {
        let d = tempfile::tempdir().unwrap();
        let mut w = Workspace::new(d.path());
        assert_eq!(w.apply("file.copy_to_other"), WsOutcome::Handled);
    }

    #[test]
    fn save_and_restore_keeps_where_each_pane_was() {
        let (d, mut w) = two();
        w.apply("pane.focus_left");
        w.focused_mut().cursor = 0;
        w.focused_mut().open(); // enter "dst"
        let json = w.save_json();
        let r = Workspace::restore_json(&json).unwrap();
        let paths: Vec<_> = r.layout.pane_ids().map(|id| r.pane(id).unwrap().tab.path.clone()).collect();
        assert!(paths.contains(&d.path().join("dst")) && paths.contains(&d.path().to_path_buf()), "{paths:?}");
    }

    #[test]
    fn file_round_trip_survives_a_relaunch_and_missing_folders_fall_back() {
        let d = tempfile::tempdir().unwrap();
        let sub = d.path().join("sub");
        fs::create_dir(&sub).unwrap();
        let mut w = Workspace::new(d.path());
        w.apply("layout.grid");
        w.focused_mut().tab.go(&sub);
        let file = d.path().join("state/workspace.json");
        w.save_to(&file).unwrap();

        let r = Workspace::load_from(&file, d.path()).unwrap();
        assert_eq!(r.layout.pane_ids().count(), 4);
        assert!(r.layout.pane_ids().any(|id| r.pane(id).unwrap().tab.path == sub));

        fs::remove_dir(&sub).unwrap();
        let r = Workspace::load_from(&file, d.path()).unwrap();
        assert!(r.layout.pane_ids().all(|id| r.pane(id).unwrap().tab.path == d.path()));

        assert!(Workspace::load_from(&d.path().join("none.json"), d.path()).is_none());
        fs::write(&file, b"garbage").unwrap();
        assert!(Workspace::load_from(&file, d.path()).is_none());
    }

    #[test]
    fn tabs_open_switch_close_pin_and_reopen() {
        let d = tempfile::tempdir().unwrap();
        let sub = d.path().join("dst");
        fs::create_dir(&sub).unwrap();
        let mut w = Workspace::new(d.path());
        let f = w.layout.focus();
        w.apply("tab.new");
        w.focused_mut().tab.go(&sub);
        w.focused_mut().reload();
        let (names, active) = w.tab_strip(f).unwrap();
        assert_eq!((names.len(), active), (2, 1));
        w.apply("tab.prev");
        assert_eq!(w.focused().tab.path, d.path(), "first tab kept its own folder");
        w.apply("tab.next");
        assert_eq!(w.focused().tab.path, sub);

        w.apply("tab.pin");
        w.apply("tab.close");
        assert_eq!(w.tab_strip(f).unwrap().0.len(), 2, "a pinned tab does not close");
        assert!(w.tab_strip(f).unwrap().0[1].starts_with('●'));
        w.apply("tab.pin");
        w.apply("tab.close");
        assert_eq!(w.tab_strip(f).unwrap().0.len(), 1);
        w.apply("tab.close");
        assert_eq!(w.tab_strip(f).unwrap().0.len(), 1, "the last tab never closes");
        w.apply("tab.reopen");
        assert_eq!(w.focused().tab.path, sub);
        assert_eq!(w.tab_strip(f).unwrap().0.len(), 2);
    }

    /// A pane with three tabs on folders "t0", "t1", "t2" (t0 first, t2 active).
    fn three_tabs() -> (tempfile::TempDir, Workspace, PaneId) {
        let d = tempfile::tempdir().unwrap();
        for n in ["t0", "t1", "t2"] {
            fs::create_dir(d.path().join(n)).unwrap();
        }
        let mut w = Workspace::new(d.path().join("t0"));
        let f = w.layout.focus();
        for n in ["t1", "t2"] {
            w.apply("tab.new");
            w.focused_mut().tab.go(d.path().join(n));
            w.focused_mut().reload();
        }
        (d, w, f)
    }

    fn order(w: &Workspace, pane: PaneId) -> Vec<String> {
        w.tab_strip(pane).unwrap().0
    }

    #[test]
    fn tagging_adds_removes_counts_real_changes_and_the_tag_filter_finds_them() {
        let d = tempfile::tempdir().unwrap();
        for n in ["a.txt", "b.txt", "c.txt"] {
            fs::write(d.path().join(n), b"x").unwrap();
        }
        let mut w = Workspace::new(d.path());
        let n = w.focused().len();
        w.focused_mut().selection.select_all(n);
        match w.apply("file.tag_add") {
            WsOutcome::PromptTag { targets, add: true } => assert_eq!(targets.len(), 3),
            o => panic!("{o:?}"),
        }
        assert!(matches!(w.apply("file.tag_remove"), WsOutcome::PromptTag { add: false, .. }));

        let two = vec![d.path().join("a.txt"), d.path().join("b.txt")];
        assert_eq!(w.apply_tag(&two, "Red", true), Ok(2));
        assert_eq!(w.apply_tag(&two, "red", true), Ok(0), "already tagged (any case): nothing changes");
        assert!(w.apply_tag(&two, "  ", true).is_err() && w.apply_tag(&two, "a\nb", true).is_err());
        assert_eq!(w.apply_tag(&[d.path().join("c.txt")], "Red", false), Ok(0), "c never had it");

        // The tag: filter shows exactly the tagged items, and clearing the filter shows all again.
        w.focused_mut().set_filter("tag:red");
        let names = |w: &Workspace| (0..w.focused().len()).map(|i| w.focused().row(i).unwrap().name.to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(names(&w), ["a.txt", "b.txt"]);
        w.focused_mut().set_filter("tag:Blue");
        assert!(names(&w).is_empty());
        w.focused_mut().set_filter("tag:");
        assert!(names(&w).is_empty(), "an empty tag name matches nothing rather than everything");
        w.focused_mut().set_filter("");
        assert_eq!(names(&w).len(), 3);

        assert_eq!(w.apply_tag(&two, "RED", false), Ok(2));
        w.focused_mut().set_filter("tag:red");
        assert!(names(&w).is_empty());
    }

    #[test]
    fn tagging_reports_a_failure_with_progress_and_remote_panes_refuse() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("ok.txt"), b"x").unwrap();
        let mut w = Workspace::new(d.path());
        let err = w.apply_tag(&[d.path().join("ok.txt"), d.path().join("missing.txt")], "Green", true).unwrap_err();
        assert!(err.contains("missing.txt") && err.contains("after changing 1"), "{err}");
        let (_d2, mut rw, _t) = remote_ws();
        for id in ["file.tag_add", "file.tag_remove"] {
            assert!(matches!(rw.apply(id), WsOutcome::Notice(m) if m.contains("remote")), "{id}");
        }
    }

    #[test]
    fn compress_and_extract_pick_free_names_and_refuse_non_archives() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir(d.path().join("photos")).unwrap();
        fs::write(d.path().join("a.txt"), b"x").unwrap();
        fs::write(d.path().join("photos.zip"), b"already here").unwrap();
        let mut w = Workspace::new(d.path());
        let row = |w: &Workspace, n: &str| (0..w.focused().len()).find(|&i| w.focused().row(i).unwrap().name == n).unwrap();

        w.focused_mut().cursor = row(&w, "photos");
        assert_eq!(
            w.apply("file.archive"),
            WsOutcome::Compress { sources: vec![d.path().join("photos")], out: d.path().join("photos 2.zip") },
            "photos.zip exists, so the new archive does not overwrite it"
        );
        let n = w.focused().len();
        w.focused_mut().selection.select_all(n);
        match w.apply("file.archive") {
            WsOutcome::Compress { sources, out } => assert_eq!((sources.len(), out), (3, d.path().join("Archive.zip"))),
            o => panic!("{o:?}"),
        }
        w.focused_mut().selection.clear();

        w.focused_mut().cursor = row(&w, "a.txt");
        assert!(matches!(w.apply("file.extract"), WsOutcome::Notice(m) if m.contains("Not an archive")));
        w.focused_mut().cursor = row(&w, "photos.zip");
        assert_eq!(
            w.apply("file.extract"),
            WsOutcome::Extract { archive: d.path().join("photos.zip"), dest: d.path().join("photos 2") },
            "the folder photos exists, so the extraction goes to a free name"
        );
    }

    #[test]
    fn opening_an_archive_browses_it_and_opening_a_plain_file_does_not() {
        let d = tempfile::tempdir().unwrap();
        for n in ["b.tar.gz", "c.zip", "notes.txt"] {
            fs::write(d.path().join(n), b"x").unwrap();
        }
        let mut w = Workspace::new(d.path());
        let row = |w: &Workspace, n: &str| (0..w.focused().len()).find(|&i| w.focused().row(i).unwrap().name == n).unwrap();
        for (name, archive) in [("b.tar.gz", true), ("c.zip", true), ("notes.txt", false)] {
            w.focused_mut().cursor = row(&w, name);
            match (w.apply("nav.open"), archive) {
                (WsOutcome::BrowseArchive(p), true) | (WsOutcome::OpenFile(p), false) => assert_eq!(p, d.path().join(name)),
                (o, _) => panic!("{name}: {o:?}"),
            }
        }
    }

    #[test]
    fn a_remote_file_is_never_opened_with_the_local_file_of_the_same_path() {
        let (d, mut w, _t) = remote_ws();
        // The fake remote lists an entry whose path is a real local file (a.txt in the temp dir).
        let twin = (0..w.focused().len()).find(|&i| w.focused().row(i).unwrap().name == "twin.txt").unwrap();
        w.focused_mut().cursor = twin;
        assert!(d.path().join("a.txt").exists());
        match w.apply("nav.open") {
            WsOutcome::Notice(m) => assert!(m.contains("Remote files"), "{m}"),
            o => panic!("a remote open must never reach the system: {o:?}"),
        }
        for id in ["file.archive", "file.extract"] {
            assert!(matches!(w.apply(id), WsOutcome::Notice(m) if m.contains("remote")), "{id} is local-only");
        }
    }

    #[test]
    fn the_shelf_collects_files_from_anywhere_and_sends_them_to_the_focused_folder() {
        let d = tempfile::tempdir().unwrap();
        let (src, dest) = (d.path().join("src"), d.path().join("dest"));
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&dest).unwrap();
        for n in ["a.txt", "b.txt"] {
            fs::write(src.join(n), b"x").unwrap();
        }
        let mut w = Workspace::new(&src);
        assert!(!w.take_shelf_dirty());
        w.focused_mut().selection.select_all(2);
        assert!(matches!(w.apply("shelf.add"), WsOutcome::Notice(m) if m.contains("Added 2")));
        assert!(w.take_shelf_dirty() && !w.take_shelf_dirty());
        assert!(matches!(w.apply("shelf.add"), WsOutcome::Notice(m) if m.contains("Already")), "no duplicates");
        assert!(!w.take_shelf_dirty(), "adding nothing new is not a change");

        // Go somewhere else entirely and bring the shelf along.
        w.go_to(dest.to_str().unwrap(), d.path()).unwrap();
        match w.apply("shelf.copy_here") {
            WsOutcome::Transfer { mv: false, sources, dest: to, via: Via::Local } => {
                assert_eq!((sources.len(), to), (2, dest.clone()));
            }
            o => panic!("{o:?}"),
        }
        assert_eq!(w.shelf().len(), 2, "a copy leaves the shelf for the next use");
        match w.apply("shelf.move_here") {
            WsOutcome::Transfer { mv: true, sources, .. } => assert_eq!(sources.len(), 2),
            o => panic!("{o:?}"),
        }
        assert!(w.shelf().is_empty() && w.take_shelf_dirty(), "a move empties the shelf");
        assert!(matches!(w.apply("shelf.copy_here"), WsOutcome::Notice(m) if m.contains("empty")));
    }

    #[test]
    fn the_shelf_guards_against_nonsense_and_forgets_vanished_files() {
        let d = tempfile::tempdir().unwrap();
        let top = d.path().join("top");
        fs::create_dir_all(top.join("inner")).unwrap();
        fs::write(top.join("f.txt"), b"x").unwrap();
        let mut w = Workspace::new(d.path());
        assert_eq!(w.shelf_add(vec![top.clone(), d.path().join("does-not-exist")]), 1, "only real files go on the shelf");
        // Sending a folder into itself is refused.
        w.go_to(top.join("inner").to_str().unwrap(), d.path()).unwrap();
        assert!(matches!(w.apply("shelf.copy_here"), WsOutcome::Notice(m) if m.contains("inside itself")));
        // Everything already here is a no-op.
        w.shelf_add(vec![top.join("f.txt")]);
        w.go_to(top.to_str().unwrap(), d.path()).unwrap();
        fs::remove_dir_all(top.join("inner")).unwrap(); // vanishes from under the shelf
        w.set_shelf({
            let mut s = crate::shelf::Shelf::default();
            s.add([top.join("f.txt"), top.clone()]);
            s
        });
        assert!(matches!(w.apply("shelf.copy_here"), WsOutcome::Notice(m) if m.contains("inside itself")), "{:?}", w.shelf());
        w.apply("shelf.clear");
        assert!(w.shelf().is_empty());
    }

    #[test]
    fn shelf_actions_are_refused_in_a_remote_pane() {
        let (d, mut w, _t) = remote_ws();
        w.shelf_add(vec![d.path().join("a.txt")]);
        for id in ["shelf.add", "shelf.copy_here", "shelf.move_here", "shelf.clear"] {
            assert!(matches!(w.apply(id), WsOutcome::Notice(m) if m.contains("remote")), "{id}");
        }
        assert_eq!(w.shelf().len(), 1, "nothing changed");
    }

    #[test]
    fn visits_are_recorded_only_when_the_folder_changes_and_feed_jump_by_name() {
        let d = tempfile::tempdir().unwrap();
        for p in ["proj/alpha", "other"] {
            fs::create_dir_all(d.path().join(p)).unwrap();
        }
        fs::write(d.path().join("file.txt"), b"x").unwrap();
        let mut w = Workspace::new(d.path());
        assert!(!w.take_history_dirty());
        w.apply("cursor.down");
        w.apply("cursor.up");
        assert!(!w.take_history_dirty(), "moving the cursor is not a visit");

        w.go_to("proj/alpha", d.path()).unwrap();
        assert!(w.take_history_dirty() && !w.take_history_dirty(), "reported once");
        w.go_to(d.path().to_str().unwrap(), d.path()).unwrap(); // back to the start
        // A name that is not a path now resolves through the history.
        w.go_to("alpha", d.path()).unwrap();
        assert_eq!(w.focused().tab.path, d.path().join("proj/alpha"));
        // A real relative path beats a history match of the same word.
        w.go_to(d.path().to_str().unwrap(), d.path()).unwrap();
        w.go_to("other", d.path()).unwrap();
        assert_eq!(w.focused().tab.path, d.path().join("other"));
        // Nothing matches: the error is the path error, and the pane stays put.
        assert!(w.go_to("zzz-nowhere", d.path()).is_err());
        assert_eq!(w.focused().tab.path, d.path().join("other"));
        assert!(w.suggest_folders("alpha", 3).contains(&d.path().join("proj/alpha")));
    }

    #[test]
    fn history_can_be_swapped_in_from_disk_and_saved_again() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir(d.path().join("sub")).unwrap();
        let mut w = Workspace::new(d.path());
        w.go_to("sub", d.path()).unwrap();
        let f = d.path().join("state/jump.json");
        w.history().save(&f).unwrap();
        let mut fresh = Workspace::new(d.path());
        fresh.set_history(crate::jump::Frecency::load(&f));
        assert!(!fresh.take_history_dirty(), "loading is not a change");
        assert_eq!(fresh.suggest_folders("sub", 2), vec![d.path().join("sub")]);
    }

    #[test]
    fn revealing_a_search_hit_opens_its_folder_with_the_cursor_on_it() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("a/b")).unwrap();
        for n in ["first.txt", "target.txt", "zlast.txt"] {
            fs::write(d.path().join("a/b").join(n), b"x").unwrap();
        }
        let mut w = Workspace::new(d.path());
        assert_eq!(w.apply("nav.search"), WsOutcome::PromptSearch(d.path().to_path_buf()));
        w.reveal_path(&d.path().join("a/b/target.txt")).unwrap();
        assert_eq!(w.focused().tab.path, d.path().join("a/b"));
        assert_eq!(w.focused().current().unwrap().name, "target.txt");
        assert!(w.take_history_dirty(), "revealing counts as a visit");
        // A folder hit opens that folder.
        w.reveal_path(&d.path().join("a")).unwrap();
        assert_eq!(w.focused().tab.path, d.path().join("a"));
        assert!(w.reveal_path(&d.path().join("gone/x.txt")).is_err());
        // Not into a remote pane: its paths are not on this disk.
        let (_d2, mut rw, _t) = remote_ws();
        assert!(rw.reveal_path(d.path()).unwrap_err().contains("disconnect"));
    }

    #[test]
    fn reordering_tabs_keeps_the_active_tab_the_same_tab() {
        let (_d, mut w, f) = three_tabs();
        assert_eq!((order(&w, f), w.tab_strip(f).unwrap().1), (vec!["t0".into(), "t1".into(), "t2".into()], 2));
        // Move the active tab (t2) to the front.
        assert!(w.reorder_tab(f, 2, 0));
        assert_eq!((order(&w, f), w.tab_strip(f).unwrap().1), (vec!["t2".into(), "t0".into(), "t1".into()], 0));
        assert!(w.focused().tab.path.ends_with("t2"));
        // Move a tab that is before the active one past it: the active index shifts down.
        assert!(w.reorder_tab(f, 1, 2)); // t0 to the end
        assert_eq!(order(&w, f), ["t2", "t1", "t0"]);
        assert!(w.focused().tab.path.ends_with("t2"), "active tab is still t2");
        // Moving a tab from after the active one to before it shifts the active index up.
        assert!(w.reorder_tab(f, 2, 0)); // t0 to the front
        assert_eq!(order(&w, f), ["t0", "t2", "t1"]);
        assert!(w.focused().tab.path.ends_with("t2"));
        // Nonsense is refused.
        assert!(!w.reorder_tab(f, 1, 1) && !w.reorder_tab(f, 9, 0) && !w.reorder_tab(f, 0, 9));
    }

    #[test]
    fn move_left_and_right_actions_reorder_and_stop_at_the_ends() {
        let (_d, mut w, f) = three_tabs(); // active is the last tab
        w.apply("tab.move_right");
        assert_eq!(order(&w, f), ["t0", "t1", "t2"], "already last: nothing moves");
        w.apply("tab.move_left");
        assert_eq!(order(&w, f), ["t0", "t2", "t1"]);
        w.apply("tab.move_left");
        w.apply("tab.move_left");
        assert_eq!(order(&w, f), ["t2", "t0", "t1"], "stops at the front");
        assert!(w.focused().tab.path.ends_with("t2"));
    }

    #[test]
    fn a_tab_moves_to_another_pane_with_its_folder_and_history() {
        let (d, mut w, f) = three_tabs();
        // History on the active tab: go into a subfolder and back so it has a back stack.
        fs::create_dir(d.path().join("t2/deep")).unwrap();
        w.focused_mut().tab.go(d.path().join("t2/deep"));
        w.focused_mut().reload();
        w.apply("pane.split_right"); // a second pane (it takes focus)
        let right = w.layout.focus();
        w.apply("pane.focus_left");
        assert_eq!(w.layout.focus(), f);

        assert_eq!(w.move_tab_to_pane(f, 2, right), Ok(()));
        assert_eq!(w.layout.focus(), right, "the destination takes focus");
        assert!(w.focused().tab.path.ends_with("t2/deep"), "the tab kept its folder");
        assert!(w.focused_mut().back(), "and its history");
        assert_eq!(order(&w, f), ["t0", "t1"], "the source lost exactly that tab");
        assert_eq!(w.tab_strip(right).unwrap().0.len(), 2, "the destination gained it beside its own");
        assert_eq!(w.tab_strip(right).unwrap().1, 1, "the moved tab is active there");
    }

    #[test]
    fn moving_a_tab_is_refused_when_it_would_leave_a_pane_empty_or_go_nowhere() {
        let d = tempfile::tempdir().unwrap();
        let mut w = Workspace::new(d.path());
        w.apply("pane.split_right");
        let right = w.layout.focus();
        w.apply("pane.focus_left");
        let left = w.layout.focus();
        assert!(w.move_tab_to_pane(left, 0, right).unwrap_err().contains("at least one tab"));
        assert!(w.move_tab_to_pane(left, 0, left).unwrap_err().contains("already"));
        assert!(w.move_tab_to_pane(left, 5, right).is_err());
        assert!(w.move_tab_to_pane(left, 0, 99).is_err());
        assert!(!w.select_tab(left, 3) && w.select_tab(left, 0));
        // The action does nothing (and does not panic) when the pane has a single tab.
        w.apply("tab.to_other_pane");
        assert_eq!(w.tab_strip(left).unwrap().0.len(), 1);
        // With two tabs the action moves the active one across.
        w.apply("tab.new");
        w.apply("tab.to_other_pane");
        assert_eq!(w.tab_strip(left).unwrap().0.len(), 1);
        assert_eq!(w.tab_strip(right).unwrap().0.len(), 2);
    }

    #[test]
    fn tabs_survive_save_and_restore() {
        let d = tempfile::tempdir().unwrap();
        let sub = d.path().join("dst");
        fs::create_dir(&sub).unwrap();
        let mut w = Workspace::new(d.path());
        w.apply("tab.new");
        w.focused_mut().tab.go(&sub);
        let file = d.path().join("s.json");
        w.save_to(&file).unwrap();
        let r = Workspace::load_from(&file, d.path()).unwrap();
        let (names, active) = r.tab_strip(r.layout.focus()).unwrap();
        assert_eq!((names.len(), active), (2, 1));
        assert_eq!(r.focused().tab.path, sub);
    }

    #[test]
    fn rename_new_folder_copy_path_reveal_and_go_to() {
        let (d, mut w) = two();
        let i = (0..w.focused().len()).find(|&i| w.focused().row(i).unwrap().name == "a.txt").unwrap();
        w.focused_mut().cursor = i;
        assert_eq!(w.apply("file.rename"), WsOutcome::Rename(d.path().join("a.txt")));
        w.rename(&d.path().join("a.txt"), "z.txt").unwrap();
        assert_eq!(w.focused().current().unwrap().name, "z.txt");
        assert!(w.rename(&d.path().join("z.txt"), "dst").is_err(), "dst exists");

        assert_eq!(w.apply("file.copy_path"), WsOutcome::CopyPath(d.path().join("z.txt").display().to_string()));
        assert_eq!(w.apply("nav.reveal_in_finder"), WsOutcome::Reveal(d.path().join("z.txt")));

        let out = w.apply("file.new_folder");
        assert_eq!(out, WsOutcome::Rename(d.path().join("untitled folder")));
        assert_eq!(w.focused().current().unwrap().name, "untitled folder");

        assert_eq!(w.apply("nav.go_to_folder"), WsOutcome::PromptGoTo);
        w.go_to("dst", d.path()).unwrap();
        assert_eq!(w.focused().tab.path, d.path().join("dst"));
        assert!(w.go_to("missing", d.path()).is_err());
        assert_eq!(w.focused().tab.path, d.path().join("dst"), "failed go-to stays put");
    }

    #[test]
    fn batch_rename_and_hash_outcomes() {
        let (d, mut w) = two();
        w.focused_mut().selection.select_all(2);
        match w.apply("file.batch_rename") {
            WsOutcome::BatchRename(p) => assert_eq!(p.len(), 2),
            o => panic!("{o:?}"),
        }
        w.focused_mut().selection.clear();
        let i = (0..w.focused().len()).find(|&i| w.focused().row(i).unwrap().name == "a.txt").unwrap();
        w.focused_mut().cursor = i;
        assert_eq!(w.apply("file.hash"), WsOutcome::Hash(d.path().join("a.txt")));
        let j = (0..w.focused().len()).find(|&i| w.focused().row(i).unwrap().name == "dst").unwrap();
        w.focused_mut().cursor = j;
        assert!(matches!(w.apply("file.hash"), WsOutcome::Notice(_)), "folders are refused");
    }

    fn compare_setup() -> (tempfile::TempDir, Workspace) {
        let d = tempfile::tempdir().unwrap();
        let (l, r) = (d.path().join("L"), d.path().join("R"));
        fs::create_dir(&l).unwrap();
        fs::create_dir(&r).unwrap();
        fs::write(l.join("both.txt"), b"same").unwrap();
        fs::write(r.join("both.txt"), b"same").unwrap();
        fs::write(l.join("only_left.txt"), b"1").unwrap();
        fs::write(r.join("only_right.txt"), b"22").unwrap();
        let mut w = Workspace::new(&r);
        w.apply("pane.split_right"); // new pane (focused) also on R
        w.apply("pane.focus_left");
        w.focused_mut().tab.go(&l);
        w.focused_mut().reload();
        (d, w) // focused pane = L, other pane = R
    }

    fn selected(w: &Workspace, id: PaneId) -> Vec<String> {
        let p = w.pane(id).unwrap();
        p.selection.indices().map(|i| p.row(i).unwrap().name.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn sync_select_marks_files_in_both_panes() {
        let (_d, mut w) = compare_setup();
        let (left, right) = (w.layout.focus(), w.other_pane().unwrap());
        let out = w.apply("sync.select_unique");
        assert!(matches!(out, WsOutcome::Notice(ref m) if m.contains("1 here and 1 in the other")), "{out:?}");
        assert_eq!(selected(&w, left), ["only_left.txt"]);
        assert_eq!(selected(&w, right), ["only_right.txt"]);
        w.apply("sync.select_matching");
        assert_eq!(selected(&w, left), ["both.txt"]);
        assert_eq!(selected(&w, right), ["both.txt"]);
    }

    #[test]
    fn compare_panel_counts_and_lists_differences() {
        let (_d, mut w) = compare_setup();
        match w.apply("sync.compare_folders") {
            WsOutcome::Info(lines) => {
                let all = lines.join("\n");
                assert!(all.contains("same 1") && all.contains("only left 1") && all.contains("only right 1"), "{all}");
                assert!(all.contains("only_left.txt") && all.contains("only_right.txt") && !all.contains("both.txt"));
            }
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn sync_plan_is_confirmed_not_run_and_never_deletes() {
        let (d, mut w) = compare_setup();
        match w.apply("sync.run") {
            WsOutcome::ConfirmSync { summary, actions, left, right } => {
                assert!(summary.contains("1 copies, 0 deletes"), "{summary}");
                assert_eq!((left, right), (d.path().join("L"), d.path().join("R")));
                assert_eq!(actions.len(), 1);
            }
            o => panic!("{o:?}"),
        }
        assert!(!d.path().join("R/only_left.txt").exists(), "planning must not copy anything");
        match w.apply("sync.run_two_way") {
            WsOutcome::ConfirmSync { actions, .. } => assert_eq!(actions.len(), 2),
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn compare_needs_two_panes() {
        let d = tempfile::tempdir().unwrap();
        let mut w = Workspace::new(d.path());
        assert!(matches!(w.apply("sync.compare_folders"), WsOutcome::Notice(_)));
    }

    /// A remote with one folder ("docs") and files, plus an entry whose remote path happens to be
    /// a real local file, to prove local-only actions never touch it.
    struct Fake {
        local_twin: PathBuf,
    }
    impl tessera_ops::Transport for Fake {
        fn list(&self, dir: &str) -> std::io::Result<Vec<tessera_ops::RemoteItem>> {
            let item = |name: &str, path: &str, is_dir: bool| tessera_ops::RemoteItem {
                name: name.into(),
                path: path.into(),
                is_dir,
                size: 3,
            };
            Ok(match dir {
                "/" => vec![
                    item("docs", "/docs", true),
                    item("twin.txt", &self.local_twin.to_string_lossy(), false),
                    item("r.txt", "/r.txt", false),
                ],
                "/docs" => vec![item("deep.txt", "/docs/deep.txt", false)],
                _ => vec![],
            })
        }
        fn label(&self) -> String {
            "fake".into()
        }
        fn download(&self, _: &str, _: &std::path::Path, _: &dyn Fn(u64) -> bool) -> std::io::Result<u64> {
            Ok(0)
        }
        fn upload(&self, _: &std::path::Path, _: &str, _: &dyn Fn(u64) -> bool) -> std::io::Result<u64> {
            Ok(0)
        }
    }

    fn remote_ws() -> (tempfile::TempDir, Workspace, std::sync::Arc<dyn tessera_ops::Transport>) {
        let (d, mut w) = two();
        let t: std::sync::Arc<dyn tessera_ops::Transport> = std::sync::Arc::new(Fake { local_twin: d.path().join("a.txt") });
        w.apply("pane.focus_right"); // the new pane (focused after split is already right)
        w.attach_remote(t.clone());
        w.settle(); // remote listings arrive on a background thread
        (d, w, t)
    }

    #[test]
    fn a_remote_pane_lists_navigates_and_titles_itself() {
        let (_d, mut w, _t) = remote_ws();
        assert!(w.focused().is_remote());
        assert_eq!(w.focused().title(), "fake:/");
        let names: Vec<_> = (0..w.focused().len()).map(|i| w.focused().row(i).unwrap().name.to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["docs", "r.txt", "twin.txt"]);
        w.focused_mut().cursor = 0;
        assert_eq!(w.apply("nav.open"), WsOutcome::Handled);
        w.settle();
        assert_eq!(w.focused().title(), "fake:/docs");
        assert_eq!(w.focused().len(), 1);
        w.apply("nav.up");
        w.settle();
        assert_eq!(w.focused().title(), "fake:/");
    }

    /// A remote whose listing of "/" is slow and of "/docs" is instant, to test the threading.
    struct Slowish;
    impl tessera_ops::Transport for Slowish {
        fn list(&self, dir: &str) -> std::io::Result<Vec<tessera_ops::RemoteItem>> {
            let item = |n: &str, p: &str, d: bool| tessera_ops::RemoteItem { name: n.into(), path: p.into(), is_dir: d, size: 1 };
            if dir == "/" {
                std::thread::sleep(std::time::Duration::from_millis(400));
                Ok(vec![item("slow.txt", "/slow.txt", false)])
            } else {
                Ok(vec![item("fast.txt", "/docs/fast.txt", false)])
            }
        }
        fn label(&self) -> String {
            "slowish".into()
        }
        fn download(&self, _: &str, _: &std::path::Path, _: &dyn Fn(u64) -> bool) -> std::io::Result<u64> {
            Ok(0)
        }
        fn upload(&self, _: &std::path::Path, _: &str, _: &dyn Fn(u64) -> bool) -> std::io::Result<u64> {
            Ok(0)
        }
    }

    #[test]
    fn drag_payload_is_the_selection_or_the_row_and_never_a_remote_path() {
        let (d, mut w) = two();
        fs::write(d.path().join("b.txt"), b"b").unwrap();
        w.focused_mut().reload();
        let f = w.layout.focus();
        let row_of = |w: &Workspace, n: &str| (0..w.focused().len()).find(|&i| w.focused().row(i).unwrap().name == n).unwrap();
        let (a, b, dst) = (row_of(&w, "a.txt"), row_of(&w, "b.txt"), row_of(&w, "dst"));
        assert_eq!(w.drag_payload(f, a), vec![(d.path().join("a.txt"), false)]);
        assert_eq!(w.drag_payload(f, dst), vec![(d.path().join("dst"), true)], "folders are flagged");
        w.focused_mut().selection.click(a);
        w.focused_mut().selection.toggle(b);
        let mut got = w.drag_payload(f, b);
        got.sort();
        assert_eq!(got, vec![(d.path().join("a.txt"), false), (d.path().join("b.txt"), false)], "a selected row drags the selection");
        assert_eq!(w.drag_payload(f, dst).len(), 1, "an unselected row drags alone");
        assert!(w.drag_payload(f, 999).is_empty());
        w.attach_remote(std::sync::Arc::new(Fake { local_twin: d.path().join("a.txt") }));
        w.settle();
        assert!(w.drag_payload(f, 0).is_empty(), "a remote pane must not offer remote paths as local files");
    }

    #[test]
    fn dropping_files_copies_into_the_target_pane_and_guards_nonsense() {
        let (d, mut w) = two();
        let sub = d.path().join("dst");
        fs::write(sub.join("inner.txt"), b"x").unwrap();
        let left = w.layout.focus();
        // From Finder: some file elsewhere dropped on this pane.
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("pic.jpg"), b"p").unwrap();
        // Same volume (both temp dirs): a plain drop moves, like Finder.
        match w.drop_files(left, vec![outside.path().join("pic.jpg")], false) {
            WsOutcome::Transfer { mv: true, sources, dest, via: Via::Local } => {
                assert_eq!((sources, dest), (vec![outside.path().join("pic.jpg")], d.path().to_path_buf()));
            }
            o => panic!("{o:?}"),
        }
        // Option held: copy instead.
        assert!(matches!(
            w.drop_files(left, vec![outside.path().join("pic.jpg")], true),
            WsOutcome::Transfer { mv: false, via: Via::Local, .. }
        ));
        // A different volume always copies: /dev is its own filesystem, so a pane there is "elsewhere".
        let across = w.pane_mut(left).unwrap();
        across.tab.go("/dev");
        across.reload();
        assert!(matches!(
            w.drop_files(left, vec![outside.path().join("pic.jpg")], false),
            WsOutcome::Transfer { mv: false, via: Via::Local, .. }
        ), "files on another volume copy by default");
        let back = w.pane_mut(left).unwrap();
        back.tab.go(d.path());
        back.reload();
        // A folder cannot be dropped into itself or its own descendant.
        w.focused_mut().tab.go(&sub);
        assert!(matches!(w.drop_files(left, vec![sub.clone()], false), WsOutcome::Notice(m) if m.contains("inside itself")));
        assert!(matches!(w.drop_files(left, vec![d.path().to_path_buf()], false), WsOutcome::Notice(m) if m.contains("inside itself")));
        // Dropping something onto the folder it already lives in is a no-op notice.
        assert!(matches!(w.drop_files(left, vec![sub.join("inner.txt")], false), WsOutcome::Notice(m) if m.contains("Already")));
        assert_eq!(w.drop_files(left, vec![], false), WsOutcome::Handled);
    }

    #[test]
    fn dropping_on_a_remote_pane_uploads_files_and_folders() {
        let (d, mut w, t) = remote_ws();
        let right = w.layout.focus();
        match w.drop_files(right, vec![d.path().join("a.txt")], false) {
            WsOutcome::Transfer { via: Via::Upload(x), dest, .. } => {
                assert!(std::sync::Arc::ptr_eq(&x, &t));
                assert_eq!(dest, PathBuf::from("/"));
            }
            o => panic!("{o:?}"),
        }
        // A folder uploads too (the engine walks it); it is not refused any more.
        assert!(matches!(
            w.drop_files(right, vec![d.path().join("dst")], false),
            WsOutcome::Transfer { via: Via::Upload(_), mv: false, .. }
        ));
    }

    #[test]
    fn a_slow_remote_listing_does_not_block_and_holds_actions_until_it_arrives() {
        let d = tempfile::tempdir().unwrap();
        let mut w = Workspace::new(d.path());
        let started = std::time::Instant::now();
        w.attach_remote(std::sync::Arc::new(Slowish));
        assert!(started.elapsed() < std::time::Duration::from_millis(150), "connecting must not wait for the server");
        assert!(w.focused().loading() && w.focused().is_empty());
        // Actions that would use the rows on screen are held while the listing is pending.
        assert!(w.focused().targets().is_empty());
        assert_eq!(w.focused_mut().open(), None);

        let (mut changed, mut loading) = (false, true);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while loading && std::time::Instant::now() < deadline {
            let (c, l) = w.poll_listings();
            changed |= c;
            loading = l;
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(changed && !loading, "the listing should arrive and be reported");
        assert_eq!(w.focused().len(), 1);
        assert_eq!(w.focused().current().unwrap().name, "slow.txt");
    }

    #[test]
    fn a_stale_slow_answer_never_overwrites_a_newer_listing() {
        let d = tempfile::tempdir().unwrap();
        let mut w = Workspace::new(d.path());
        w.attach_remote(std::sync::Arc::new(Slowish)); // asks for "/" (400 ms)
        w.focused_mut().tab.go("/docs"); // the user moved on at once
        w.focused_mut().reload(); // asks for "/docs" (instant); replaces the pending "/" request
        w.settle();
        assert_eq!(w.focused().current().unwrap().name, "fast.txt");
        std::thread::sleep(std::time::Duration::from_millis(600)); // the old answer would land now
        let (changed, loading) = w.poll_listings();
        assert!(!changed && !loading);
        assert_eq!(w.focused().current().unwrap().name, "fast.txt", "the stale listing must be dropped");
    }

    #[test]
    fn local_only_actions_are_refused_in_a_remote_pane_and_touch_nothing() {
        let (d, mut w, _t) = remote_ws();
        let twin = (0..w.focused().len()).find(|&i| w.focused().row(i).unwrap().name == "twin.txt").unwrap();
        w.focused_mut().cursor = twin;
        let before = fs::read_dir(d.path()).unwrap().count();
        for id in ["file.trash", "file.delete_permanently", "file.rename", "file.hash", "view.quick_look",
                   "nav.reveal_in_finder", "file.batch_rename", "file.new_folder", "sync.run", "file.move_to_other"] {
            assert!(matches!(w.apply(id), WsOutcome::Notice(_)), "{id} must be refused in a remote pane");
        }
        assert!(d.path().join("a.txt").exists(), "the local file with the same path must be untouched");
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), before, "nothing was created or removed locally");
    }

    #[test]
    fn copies_between_local_and_remote_panes_pick_upload_or_download() {
        let (d, mut w, t) = remote_ws();
        // Focus is the remote pane: copying out of it downloads into the local pane's folder.
        w.focused_mut().cursor = 1; // r.txt
        match w.apply("file.copy_to_other") {
            WsOutcome::Transfer { via: Via::Download(x), dest, sources, mv: false } => {
                assert!(std::sync::Arc::ptr_eq(&x, &t));
                assert_eq!(dest, d.path());
                assert_eq!(sources, vec![PathBuf::from("/r.txt")]);
            }
            o => panic!("{o:?}"),
        }
        // From the local pane into the remote one uploads to the remote folder.
        w.apply("pane.focus_left");
        let i = (0..w.focused().len()).find(|&i| w.focused().row(i).unwrap().name == "a.txt").unwrap();
        w.focused_mut().cursor = i;
        match w.apply("file.copy_to_other") {
            WsOutcome::Transfer { via: Via::Upload(_), dest, .. } => assert_eq!(dest, PathBuf::from("/")),
            o => panic!("{o:?}"),
        }
        assert!(matches!(w.apply("file.move_to_other"), WsOutcome::Notice(_)), "moves to a remote are refused");
        // A remote folder downloads as a whole: the engine recurses, so the source is the folder.
        w.apply("pane.focus_right");
        w.focused_mut().cursor = 0; // docs
        match w.apply("file.copy_to_other") {
            WsOutcome::Transfer { via: Via::Download(_), sources, .. } => assert_eq!(sources, vec![PathBuf::from("/docs")]),
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn disconnect_returns_to_the_local_folder_and_saving_never_stores_a_remote_path() {
        let (d, mut w, _t) = remote_ws();
        w.focused_mut().cursor = 0;
        w.apply("nav.open"); // fake:/docs
        w.settle();
        let json = w.save_json();
        assert!(!json.contains("/docs"), "a remote path must not be saved: {json}");
        w.apply("remote.disconnect");
        assert!(!w.focused().is_remote());
        assert_eq!(w.focused().tab.path, d.path());
        assert_eq!(w.apply("remote.connect"), WsOutcome::PromptConnect);
        assert_eq!(w.apply("remote.add"), WsOutcome::PromptAddRemote);
    }

    #[test]
    fn select_pattern_and_permanent_delete_confirmation() {
        let (d, mut w) = two();
        fs::write(d.path().join("b.txt"), b"b").unwrap();
        fs::write(d.path().join("c.jpg"), b"c").unwrap();
        w.focused_mut().reload();
        assert_eq!(w.apply("select.pattern"), WsOutcome::PromptSelectPattern);
        assert_eq!(w.select_pattern("*.TXT"), Ok(2), "case-insensitive; a.txt and b.txt");
        assert!(w.select_pattern("  ").is_err());
        match w.apply("file.delete_permanently") {
            WsOutcome::ConfirmDelete(p) => assert_eq!(p.len(), 2),
            o => panic!("{o:?}"),
        }
        assert!(d.path().join("a.txt").exists(), "asking must not delete anything");
    }

    #[test]
    fn quick_look_targets_the_cursor_item() {
        let (d, mut w) = two();
        let i = (0..w.focused().len()).find(|&i| w.focused().row(i).unwrap().name == "a.txt").unwrap();
        w.focused_mut().cursor = i;
        assert_eq!(w.apply("view.quick_look"), WsOutcome::QuickLook(d.path().join("a.txt")));
        w.focused_mut().set_filter("zzz"); // nothing visible
        assert_eq!(w.apply("view.quick_look"), WsOutcome::Handled);
    }

    /// Actions the view handles itself, before the workspace sees them.
    const VIEW_LEVEL: [&str; 29] = ["view.save_view", "view.clear_view", "view.choose_columns", "view.reset_columns", "nav.category_add", "app.config_open", "app.config_reload", "app.opacity_next", "app.corners_next", "app.jobs", "file.new_file", "file.size_selection", "file.open_with", "nav.favorite_add", "nav.favorite_remove", "help.shortcuts", "help.guide", "app.palette", "app.settings", "workspace.save", "workspace.restore", "view.preview", "view.terminal", "view.terminal_kitty", "view.terminal_focus", "app.archive_browse_next", "shelf.show", "app.theme_next", "app.keymap_next"];

    #[test]
    fn every_registry_action_has_a_handler_in_the_workspace_or_the_view() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("f.txt"), b"x").unwrap();
        let mut unhandled = vec![];
        for act in crate::actions::REGISTRY {
            let mut w = Workspace::new(d.path());
            w.apply("pane.split_right"); // two panes, so pane-pair actions have a target
            if matches!(w.apply(act.id), WsOutcome::Unhandled) && !VIEW_LEVEL.contains(&act.id) {
                unhandled.push(act.id);
            }
        }
        assert!(unhandled.is_empty(), "registry actions nothing handles: {unhandled:?}");
    }

    #[test]
    fn unknown_actions_fall_through_unhandled() {
        let (_d, mut w) = two();
        assert_eq!(w.apply("app.settings"), WsOutcome::Unhandled);
    }
}
