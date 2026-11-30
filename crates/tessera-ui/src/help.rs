//! The help screen: the user guide and the keyboard shortcut map. The map is built from the
//! action registry and the keymap in use, so it can never list a key that does nothing or miss
//! one that does (a test compares it with `docs/SHORTCUTS.md`).
use tessera_core::actions::{Keymap, REGISTRY};

/// The user guide, shown on the help screen and kept in the repo as `docs/HELP.md`.
pub const GUIDE: &str = include_str!("../../../docs/HELP.md");

/// "cmd-shift-p" as "⌘⇧P"; the plain keys keep their names ("f1" as "F1", "space" as "Space").
pub fn pretty_keys(k: &str) -> String {
    let mut out = String::new();
    let parts: Vec<&str> = k.split('-').collect();
    // A key that is itself "-" arrives as an empty last part.
    for (i, p) in parts.iter().enumerate() {
        let last = i + 1 == parts.len();
        match *p {
            "cmd" => out.push('⌘'),
            "ctrl" => out.push('⌃'),
            "alt" => out.push('⌥'),
            "shift" => out.push('⇧'),
            "" if last => out.push('-'),
            "enter" => out.push('⏎'),
            "escape" => out.push_str("Esc"),
            "backspace" => out.push('⌫'),
            "delete" => out.push('⌦'),
            "tab" => out.push('⇥'),
            "up" => out.push('↑'),
            "down" => out.push('↓'),
            "left" => out.push('←'),
            "right" => out.push('→'),
            "space" => out.push_str("Space"),
            "pagedown" => out.push_str("Page Down"),
            "pageup" => out.push_str("Page Up"),
            other if other.len() == 1 => out.push_str(&other.to_uppercase()),
            other => {
                let mut c = other.chars();
                if let Some(f) = c.next() {
                    out.extend(f.to_uppercase());
                    out.push_str(c.as_str());
                }
            }
        }
    }
    out
}

/// The heading an action's id belongs under.
pub fn category(id: &str) -> &'static str {
    match id.split('.').next().unwrap_or("") {
        "cursor" => "Moving",
        "nav" => "Navigation",
        "file" => "Files",
        "view" => "View",
        "pane" => "Panes",
        "layout" => "Layouts",
        "tab" => "Tabs",
        "select" => "Selection",
        "shelf" => "Shelf",
        "sync" => "Compare and Sync",
        "remote" => "Servers",
        "workspace" => "Workspace",
        "help" => "Help",
        "custom" => "Custom Actions",
        _ => "App",
    }
}

/// Every action grouped by heading: `(heading, [(title, keys)])`, in a stable order. Keys come
/// from the keymap in use, so a Vim or Windows scheme shows its own.
pub fn shortcut_map(km: &Keymap) -> Vec<(&'static str, Vec<(String, String)>)> {
    const ORDER: [&str; 15] = [
        "Moving", "Navigation", "Files", "Selection", "View", "Panes", "Layouts", "Tabs", "Shelf", "Compare and Sync",
        "Servers", "Workspace", "Help", "App", "Custom Actions",
    ];
    let mut groups: Vec<(&'static str, Vec<(String, String)>)> = ORDER.iter().map(|h| (*h, vec![])).collect();
    for a in REGISTRY {
        let keys: Vec<String> = km.keys_for(a.id).iter().map(|k| pretty_keys(k)).collect();
        let keys = if keys.is_empty() { "palette only".to_string() } else { keys.join("  ") };
        if let Some(g) = groups.iter_mut().find(|g| g.0 == category(a.id)) {
            g.1.push((a.title.to_string(), keys));
        }
    }
    groups.retain(|g| !g.1.is_empty());
    groups
}

/// The shortcut map as Markdown: the text of `docs/SHORTCUTS.md`.
#[cfg(test)]
pub fn shortcuts_markdown(km: &Keymap) -> String {
    let mut s = String::from(
        "# Tessera keyboard shortcuts\n\nGenerated from the action registry (`cargo test -p tessera-ui help` rewrites it when\n`UPDATE_DOCS=1`). Every action is also in the command palette, ⌘⇧P.\n",
    );
    for (head, rows) in shortcut_map(km) {
        s.push_str(&format!("\n## {head}\n\n| Action | Keys |\n|---|---|\n"));
        for (title, keys) in rows {
            s.push_str(&format!("| {title} | {keys} |\n"));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_core::scheme::Scheme;

    #[test]
    fn keys_read_the_way_macos_prints_them() {
        assert_eq!(pretty_keys("cmd-shift-p"), "⌘⇧P");
        assert_eq!(pretty_keys("cmd-alt-shift-t"), "⌘⌥⇧T");
        assert_eq!(pretty_keys("f1"), "F1");
        assert_eq!(pretty_keys("space"), "Space");
        assert_eq!(pretty_keys("ctrl-`"), "⌃`");
        assert_eq!(pretty_keys("cmd-up"), "⌘↑");
        assert_eq!(pretty_keys("cmd--"), "⌘-");
    }

    #[test]
    fn every_registry_action_is_on_the_map_once() {
        let km = Scheme::Mac.keymap();
        let listed: usize = shortcut_map(&km).iter().map(|g| g.1.len()).sum();
        assert_eq!(listed, REGISTRY.len(), "an action fell outside every heading");
    }

    #[test]
    fn the_help_reaches_the_features_people_ask_for() {
        let md = shortcuts_markdown(&Scheme::Mac.keymap());
        for must in ["Open With", "Compute Hashes", "Copy Path", "Add to Shelf", "Add Folder to Favorites", "Show or Hide Hidden Files"] {
            assert!(md.contains(must), "{must} missing from the shortcut map");
        }
        assert!(GUIDE.contains("Right-click"), "the guide explains the context menu");
        assert!(GUIDE.contains("breadcrumb") || GUIDE.contains("path bar"), "the guide explains the path bar");
    }

    /// `docs/SHORTCUTS.md` is generated; this fails when it has drifted from the registry.
    #[test]
    fn the_shortcuts_document_matches_the_registry() {
        let want = shortcuts_markdown(&Scheme::Mac.keymap());
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/SHORTCUTS.md");
        if std::env::var_os("UPDATE_DOCS").is_some() {
            std::fs::write(&file, &want).unwrap();
        }
        let have = std::fs::read_to_string(&file).unwrap_or_default();
        assert_eq!(have, want, "docs/SHORTCUTS.md is stale: run with UPDATE_DOCS=1");
    }
}
