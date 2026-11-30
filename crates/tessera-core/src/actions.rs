//! The action registry: every user-facing command, its default key, and the palette that lists
//! them. Everything reachable by keyboard or menu goes through here so the command palette and
//! rebinding stay complete by construction (ISC-12).
use std::collections::BTreeMap;

#[derive(Debug, PartialEq, Eq)]
pub struct Action {
    pub id: &'static str,
    pub title: &'static str,
    /// Default keystrokes in `cmd-shift-k` form; empty means palette only.
    pub keys: &'static [&'static str],
}

const fn a(id: &'static str, title: &'static str, keys: &'static [&'static str]) -> Action {
    Action { id, title, keys }
}

pub const REGISTRY: &[Action] = &[
    // Panes and layout
    a("pane.split_right", "Split Pane Right", &["cmd-d"]),
    a("pane.split_down", "Split Pane Down", &["cmd-shift-d"]),
    a("pane.close", "Close Pane", &["cmd-shift-w"]),
    a("pane.focus_left", "Focus Pane Left", &["alt-left"]),
    a("pane.focus_right", "Focus Pane Right", &["alt-right"]),
    a("pane.focus_up", "Focus Pane Up", &["alt-up"]),
    a("pane.focus_down", "Focus Pane Down", &["alt-down"]),
    a("pane.maximize", "Maximize or Restore Pane", &["cmd-enter"]),
    a("layout.single", "Layout: Single Pane", &["ctrl-1"]),
    a("layout.two_columns", "Layout: Two Columns", &["ctrl-2"]),
    a("layout.two_rows", "Layout: Two Rows", &["ctrl-3"]),
    a("layout.left_and_two_right", "Layout: One Left, Two Right", &["ctrl-4"]),
    a("layout.right_and_two_left", "Layout: Two Left, One Right", &["ctrl-5"]),
    a("layout.top_and_two_bottom", "Layout: One Top, Two Bottom", &["ctrl-6"]),
    a("layout.bottom_and_two_top", "Layout: Two Top, One Bottom", &["ctrl-7"]),
    a("layout.three_columns", "Layout: Three Columns", &["ctrl-8"]),
    a("layout.three_rows", "Layout: Three Rows", &["ctrl-9"]),
    a("layout.grid", "Layout: 2 by 2 Grid", &["ctrl-0"]),
    a("layout.four_columns", "Layout: Four Columns", &[]),
    a("layout.four_rows", "Layout: Four Rows", &[]),
    a("workspace.save", "Save Workspace", &["cmd-alt-s"]),
    a("workspace.restore", "Restore Workspace", &["cmd-alt-o"]),
    // Tabs
    a("tab.new", "New Tab", &["cmd-t"]),
    a("tab.close", "Close Tab", &["cmd-w"]),
    a("tab.reopen", "Reopen Closed Tab", &["cmd-shift-t"]),
    a("tab.pin", "Pin or Unpin Tab", &[]),
    a("tab.move_left", "Move Tab Left", &["ctrl-alt-left"]),
    a("tab.move_right", "Move Tab Right", &["ctrl-alt-right"]),
    a("tab.to_other_pane", "Move Tab to Other Pane", &[]),
    a("tab.next", "Next Tab", &["ctrl-tab"]),
    a("tab.prev", "Previous Tab", &["ctrl-shift-tab"]),
    // Navigation
    a("nav.back", "Back", &["cmd-["]),
    a("nav.forward", "Forward", &["cmd-]"]),
    a("nav.up", "Enclosing Folder", &["cmd-up", "backspace"]),
    a("nav.open", "Open", &["enter", "cmd-down"]),
    a("cursor.down", "Cursor Down", &["down"]),
    a("cursor.up", "Cursor Up", &["up"]),
    a("cursor.page_down", "Cursor Page Down", &["pagedown"]),
    a("cursor.page_up", "Cursor Page Up", &["pageup"]),
    a("cursor.left", "Cursor Left (up a folder in lists)", &["left"]),
    a("cursor.right", "Cursor Right (into a folder in lists)", &["right"]),
    a("cursor.first", "Cursor to First", &["home"]),
    a("cursor.last", "Cursor to Last", &["end"]),
    a("nav.go_to_folder", "Go to Folder", &["cmd-shift-g"]),
    a("nav.search", "Search This Folder and Below", &["cmd-shift-f"]),
    a("nav.reveal_in_finder", "Reveal in Finder", &["cmd-alt-r"]),
    // View
    a("view.list", "View as List", &["cmd-1"]),
    a("view.columns", "View as Columns", &["cmd-2"]),
    a("view.icons", "View as Icons", &["cmd-3"]),
    a("view.toggle_hidden", "Show or Hide Hidden Files", &["cmd-shift-."]),
    a("view.filter", "Filter Current Folder", &["cmd-f", "/"]),
    a("view.quick_look", "Quick Look", &["space"]),
    a("view.preview", "Show or Hide Preview Pane", &["cmd-alt-p"]),
    a("view.terminal_kitty", "Open Terminal in Kitty Here", &["cmd-`"]),
    a("view.terminal", "Show or Hide Built-in Terminal Panel", &["cmd-shift-`"]),
    a("view.terminal_focus", "Switch Focus Between Terminal and Panes", &["ctrl-`"]),
    // Selection
    a("select.all", "Select All", &["cmd-a"]),
    a("select.invert", "Invert Selection", &["cmd-alt-i"]),
    a("select.pattern", "Select by Pattern", &["cmd-shift-="]),
    a("select.toggle", "Toggle Selection and Move Down", &["shift-space"]),
    a("view.reload", "Reload Folder", &["cmd-r"]),
    // File operations
    a("file.copy_to_other", "Copy to Other Pane", &["f5"]),
    a("file.move_to_other", "Move to Other Pane", &["f6"]),
    a("file.new_folder", "New Folder", &["cmd-shift-n"]),
    a("file.rename", "Rename", &["f2"]),
    a("file.batch_rename", "Batch Rename", &["cmd-alt-b"]),
    a("file.trash", "Move to Trash", &["cmd-backspace"]),
    a("file.delete_permanently", "Delete Permanently", &["cmd-alt-backspace"]),
    a("file.copy_path", "Copy Path", &["cmd-alt-c"]),
    a("file.hash", "Compute Hashes", &[]),
    a("file.tag_add", "Add Tag…", &["cmd-alt-t"]),
    a("file.tag_remove", "Remove Tag…", &[]),
    a("file.archive", "Compress to Zip", &["cmd-alt-a"]),
    a("file.archive_password", "Compress to Zip with Password…", &["cmd-alt-shift-a"]),
    a("file.extract", "Extract Archive Here", &["cmd-alt-x"]),
    a("file.undo", "Undo", &["cmd-z"]),
    // Compare and sync
    a("sync.select_matching", "Sync Select: Matching", &[]),
    a("sync.select_unique", "Sync Select: Unique", &[]),
    a("sync.select_newer", "Sync Select: Newer", &[]),
    a("sync.select_different", "Sync Select: Different", &[]),
    a("sync.compare_folders", "Compare Folders", &["cmd-alt-d"]),
    a("sync.run", "Sync Folders: Update (copy new and newer, never delete)", &[]),
    a("sync.run_two_way", "Sync Folders: Two-Way (newest wins, never delete)", &[]),
    // Shelf
    a("shelf.add", "Add to Shelf", &["cmd-e"]),
    a("shelf.show", "Show or Hide Shelf", &["cmd-alt-e"]),
    a("shelf.copy_here", "Copy Shelf Here", &["cmd-alt-v"]),
    a("shelf.move_here", "Move Shelf Here", &["cmd-alt-shift-v"]),
    a("shelf.clear", "Empty Shelf", &[]),
    // Remote
    a("remote.connect", "Connect Pane to Remote…", &[]),
    a("remote.add", "Add Remote Connection…", &[]),
    a("remote.disconnect", "Disconnect Pane from Remote", &[]),
    // App
    a("app.palette", "Command Palette", &["cmd-shift-p"]),
    a("app.settings", "Settings", &["cmd-,"]),
    a("app.theme_next", "Switch Theme (System, Dark, Light, custom)", &["cmd-alt-shift-t"]),
    a("app.keymap_next", "Switch Keymap (macOS, Windows, Vim)", &["cmd-alt-shift-k"]),
    a("app.archive_browse_next", "Archive Browsing: Listing Only or Unpack", &[]),
    a("file.open_with", "Open With…", &["cmd-shift-o"]),
    a("nav.favorite_add", "Add Folder to Favorites", &["cmd-shift-b"]),
    a("nav.favorite_remove", "Remove Folder from Favorites", &[]),
    a("help.shortcuts", "Keyboard Shortcuts and Help", &["f1", "cmd-/"]),
    a("help.guide", "Help: User Guide", &[]),
    a("nav.category_add", "Add Folder to Sidebar Category…", &[]),
    a("app.config_open", "Open Config File", &[]),
    a("app.config_reload", "Reload Config", &[]),
    a("app.opacity_next", "Window Transparency: Next Level", &[]),
    a("app.corners_next", "Corner Roundness: Next Level", &[]),
    a("app.jobs", "Show or Hide Jobs", &["cmd-alt-j"]),
    a("file.new_file", "New File…", &["cmd-n"]),
    a("file.size_selection", "Calculate Size of Selection", &["cmd-shift-s"]),
    a("nav.expand_toggle", "Expand or Collapse Folder in List", &["cmd-alt-right"]),
    a("view.save_view", "New Saved View…", &[]),
    a("view.clear_view", "Clear Saved View", &[]),
    a("view.choose_columns", "Choose Columns…", &[]),
    a("view.reset_columns", "Reset Columns to Default", &[]),
];

/// Formats a key event as the registry's keystroke form: modifiers in the order cmd, ctrl, alt,
/// shift, then the key (the unshifted key name the platform reports), joined by `-`.
pub fn keystroke_string(key: &str, cmd: bool, ctrl: bool, alt: bool, shift: bool) -> String {
    let mut s = String::new();
    for (on, name) in [(cmd, "cmd"), (ctrl, "ctrl"), (alt, "alt"), (shift, "shift")] {
        if on {
            s.push_str(name);
            s.push('-');
        }
    }
    s.push_str(key);
    s
}

pub fn find(id: &str) -> Option<&'static Action> {
    REGISTRY.iter().find(|x| x.id == id)
}

/// Fuzzy palette search: the query's characters must appear in order in the title. Ranked by
/// earliest and tightest match; an empty query lists everything.
pub fn palette(query: &str) -> Vec<&'static Action> {
    palette_in(query, &[])
}

/// The same search over the built-in actions plus extra ones (the user's custom actions).
pub fn palette_in(query: &str, extra: &[&'static Action]) -> Vec<&'static Action> {
    let q: Vec<char> = query.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    let mut scored: Vec<(usize, &'static Action)> = REGISTRY
        .iter()
        .chain(extra.iter().copied())
        .filter_map(|act| {
            if q.is_empty() {
                return Some((0, act));
            }
            let t: Vec<char> = act.title.to_lowercase().chars().collect();
            let (mut qi, mut first, mut last) = (0, None, 0);
            for (i, c) in t.iter().enumerate() {
                if qi < q.len() && *c == q[qi] {
                    first.get_or_insert(i);
                    last = i;
                    qi += 1;
                }
            }
            (qi == q.len()).then(|| (first.unwrap_or(0) * 4 + (last - first.unwrap_or(0)), act))
        })
        .collect();
    scored.sort_by_key(|(s, _)| *s);
    scored.into_iter().map(|(_, a)| a).collect()
}

/// Keystroke to action id. Starts from the defaults and can be rebound per action.
#[derive(Debug, Clone)]
pub struct Keymap {
    by_key: BTreeMap<String, &'static str>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum BindError {
    UnknownAction,
    /// The keystroke already runs another action.
    Taken(&'static str),
}

impl Default for Keymap {
    fn default() -> Self {
        let mut by_key = BTreeMap::new();
        for act in REGISTRY {
            for k in act.keys {
                by_key.insert((*k).to_string(), act.id);
            }
        }
        Self { by_key }
    }
}

impl Keymap {
    /// The Windows-style keymap: the same actions, with Ctrl where macOS uses Command. Keys that
    /// already used Ctrl (the layout presets, which would now collide) move to Ctrl-Option, and
    /// Delete moves to Trash.
    pub fn windows() -> Keymap {
        let mut by_key: BTreeMap<String, &'static str> = BTreeMap::new();
        for act in REGISTRY {
            for k in act.keys {
                if let Some(rest) = k.strip_prefix("cmd-") {
                    by_key.insert(format!("ctrl-{rest}"), act.id);
                }
            }
        }
        for act in REGISTRY {
            for k in act.keys.iter().filter(|k| !k.starts_with("cmd-")) {
                let mut key = (*k).to_string();
                // The layout presets move together (not just the ones that happen to collide),
                // so the whole family of Ctrl-1..0 keys stays consistent.
                if act.id.starts_with("layout.") || by_key.contains_key(&key) {
                    key = key.replacen("ctrl-", "ctrl-alt-", 1);
                }
                by_key.entry(key).or_insert(act.id);
            }
        }
        by_key.entry("delete".to_string()).or_insert("file.trash");
        // The key that switches keymaps works the same in every scheme (alongside its Ctrl form),
        // so a user is never stranded in a scheme whose keys they cannot get out of.
        by_key.insert("cmd-alt-shift-k".to_string(), "app.keymap_next");
        Keymap { by_key }
    }

    pub fn action_for(&self, keystroke: &str) -> Option<&'static str> {
        self.by_key.get(keystroke).copied()
    }

    pub fn keys_for(&self, id: &str) -> Vec<&str> {
        self.by_key.iter().filter(|(_, a)| **a == id).map(|(k, _)| k.as_str()).collect()
    }

    /// Replaces all keys of `id` with `key`. Fails if `key` already runs a different action.
    pub fn rebind(&mut self, id: &str, key: &str) -> Result<(), BindError> {
        let act = find(id).ok_or(BindError::UnknownAction)?;
        if let Some(other) = self.by_key.get(key) {
            if *other != act.id {
                return Err(BindError::Taken(other));
            }
        }
        self.by_key.retain(|_, a| *a != act.id);
        self.by_key.insert(key.to_string(), act.id);
        Ok(())
    }

    /// Binds a key to an action that is not in the built-in registry (a custom action). Refuses a
    /// key that already runs something, so a custom binding never steals a built-in one.
    pub fn bind_extra(&mut self, id: &'static str, key: &str) -> Result<(), BindError> {
        if let Some(other) = self.by_key.get(key) {
            if *other != id {
                return Err(BindError::Taken(other));
            }
        }
        self.by_key.insert(key.to_string(), id);
        Ok(())
    }

    pub fn unbind(&mut self, id: &str) {
        self.by_key.retain(|_, a| *a != id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Preset;
    use std::collections::HashSet;

    #[test]
    fn ids_unique_and_every_action_is_in_the_palette() {
        let ids: HashSet<_> = REGISTRY.iter().map(|a| a.id).collect();
        assert_eq!(ids.len(), REGISTRY.len(), "duplicate action id");
        let listed: HashSet<_> = palette("").into_iter().map(|a| a.id).collect();
        assert_eq!(ids, listed);
    }

    #[test]
    fn default_keys_do_not_collide() {
        let mut seen = HashSet::new();
        for act in REGISTRY {
            for k in act.keys {
                assert!(seen.insert(*k), "key {k} bound twice");
            }
        }
    }

    #[test]
    fn every_action_is_rebindable() {
        for act in REGISTRY {
            let mut km = Keymap::default();
            km.unbind(act.id);
            km.rebind(act.id, "ctrl-alt-shift-f12").unwrap();
            assert_eq!(km.action_for("ctrl-alt-shift-f12"), Some(act.id));
        }
    }

    #[test]
    fn custom_actions_can_take_free_keys_but_never_steal_built_in_ones() {
        let mut km = Keymap::default();
        assert_eq!(km.bind_extra("custom.opt", "cmd-alt-9"), Ok(()));
        assert_eq!(km.action_for("cmd-alt-9"), Some("custom.opt"));
        assert_eq!(km.bind_extra("custom.other", "cmd-t"), Err(BindError::Taken("tab.new")));
        assert_eq!(km.action_for("cmd-t"), Some("tab.new"), "the built-in binding is untouched");
        assert_eq!(km.bind_extra("custom.opt", "cmd-alt-9"), Ok(()), "rebinding its own key is fine");
    }

    #[test]
    fn rebind_refuses_a_taken_key() {
        let mut km = Keymap::default();
        assert_eq!(km.rebind("tab.new", "cmd-w"), Err(BindError::Taken("tab.close")));
        assert_eq!(km.rebind("nope", "x"), Err(BindError::UnknownAction));
    }

    #[test]
    fn every_layout_preset_has_an_action() {
        assert_eq!(REGISTRY.iter().filter(|a| a.id.starts_with("layout.")).count(), Preset::ALL.len());
    }

    #[test]
    fn keystroke_strings_match_the_registry_form() {
        assert_eq!(keystroke_string("d", true, false, false, true), "cmd-shift-d");
        assert_eq!(keystroke_string("s", true, false, true, false), "cmd-alt-s");
        assert_eq!(keystroke_string("tab", false, true, false, true), "ctrl-shift-tab");
        assert_eq!(keystroke_string("down", false, false, false, false), "down");
        let km = Keymap::default();
        assert_eq!(km.action_for(&keystroke_string("r", true, false, true, false)), Some("nav.reveal_in_finder"));
        assert_eq!(km.action_for("enter"), Some("nav.open"));
    }

    #[test]
    fn palette_is_fuzzy_and_ranked() {
        let r = palette("splr");
        assert_eq!(r.first().map(|a| a.id), Some("pane.split_right"));
        assert!(palette("zzzzqq").is_empty());
    }
}
