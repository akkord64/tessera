//! Keymap schemes: macOS (the default), Windows-style, and a Vim-style modal layer on top of the
//! macOS keys. A scheme only decides which key runs which registry action; the actions
//! themselves are the same everywhere.
use crate::actions::Keymap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    Mac,
    Windows,
    Vim,
}

impl Scheme {
    pub fn label(self) -> &'static str {
        match self {
            Scheme::Mac => "macOS",
            Scheme::Windows => "Windows",
            Scheme::Vim => "Vim",
        }
    }

    pub fn next(self) -> Scheme {
        match self {
            Scheme::Mac => Scheme::Windows,
            Scheme::Windows => Scheme::Vim,
            Scheme::Vim => Scheme::Mac,
        }
    }

    /// Parses a saved label; anything unknown is the default.
    pub fn parse(s: &str) -> Scheme {
        match s.trim() {
            "Windows" => Scheme::Windows,
            "Vim" => Scheme::Vim,
            _ => Scheme::Mac,
        }
    }

    /// The scheme's ordinary key bindings. Vim mode keeps the macOS ones underneath its modal keys.
    pub fn keymap(self) -> Keymap {
        match self {
            Scheme::Windows => Keymap::windows(),
            Scheme::Mac | Scheme::Vim => Keymap::default(),
        }
    }

    pub fn is_modal(self) -> bool {
        self == Scheme::Vim
    }
}

/// What a key did to the modal layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModalOutcome {
    /// Run this registry action.
    Action(&'static str),
    /// The first key of a two-key sequence; the next key completes or cancels it.
    Pending,
    /// Not a modal key: fall through to the scheme's ordinary bindings.
    Pass,
}

/// Single-key commands, in the keystroke form `keystroke_string` produces.
const SINGLE: &[(&str, &'static str)] = &[
    ("j", "cursor.down"),
    ("k", "cursor.up"),
    ("h", "cursor.left"),
    ("l", "cursor.right"),
    ("shift-g", "cursor.last"),
    ("ctrl-d", "cursor.page_down"),
    ("ctrl-u", "cursor.page_up"),
    ("o", "nav.open"),
    ("u", "file.undo"),
    ("x", "file.trash"),
    ("n", "file.new_folder"),
    ("r", "file.rename"),
    ("v", "select.toggle"),
    ("shift-v", "select.all"),
    ("p", "shelf.copy_here"),
    ("/", "view.filter"),
    ("shift-;", "app.palette"), // ":" opens the command line
    ("shift-h", "tab.prev"),
    ("shift-l", "tab.next"),
    ("t", "tab.new"),
    ("z", "pane.maximize"),
];

/// Two-key sequences: the first key arms them, the second completes.
const SEQUENCES: &[(&str, &str, &'static str)] = &[
    ("g", "g", "cursor.first"),
    ("d", "d", "file.trash"),
    ("y", "y", "shelf.add"),
    ("g", "t", "tab.next"),
    ("g", "shift-t", "tab.prev"),
    ("z", "z", "pane.maximize"),
];

/// The modal layer's pending-key state.
#[derive(Debug, Default)]
pub struct Modal {
    pending: Option<String>,
}

impl Modal {
    pub fn pending(&self) -> Option<&str> {
        self.pending.as_deref()
    }

    pub fn reset(&mut self) {
        self.pending = None;
    }

    /// Feeds one keystroke. Escape always clears a pending key. A second key that does not
    /// complete a sequence cancels it and is then treated as a fresh key, like Vim.
    pub fn feed(&mut self, stroke: &str) -> ModalOutcome {
        if stroke == "escape" {
            return if self.pending.take().is_some() { ModalOutcome::Pending } else { ModalOutcome::Pass };
        }
        if let Some(first) = self.pending.take() {
            if let Some((_, _, id)) = SEQUENCES.iter().find(|(a, b, _)| *a == first && *b == stroke) {
                return ModalOutcome::Action(id);
            }
            // Not a continuation: fall through and read this key on its own.
        }
        if SEQUENCES.iter().any(|(a, _, _)| *a == stroke) && !SINGLE.iter().any(|(k, _)| *k == stroke) {
            self.pending = Some(stroke.to_string());
            return ModalOutcome::Pending;
        }
        // "z" is both a single key and a sequence starter; a lone press waits for a second.
        if SEQUENCES.iter().any(|(a, _, _)| *a == stroke) {
            self.pending = Some(stroke.to_string());
            return ModalOutcome::Pending;
        }
        match SINGLE.iter().find(|(k, _)| *k == stroke) {
            Some((_, id)) => ModalOutcome::Action(id),
            None => ModalOutcome::Pass,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::{find, REGISTRY};
    use std::collections::HashSet;

    #[test]
    fn schemes_cycle_and_round_trip_and_unknown_means_default() {
        assert_eq!(Scheme::Mac.next().next().next(), Scheme::Mac);
        for s in [Scheme::Mac, Scheme::Windows, Scheme::Vim] {
            assert_eq!(Scheme::parse(s.label()), s);
        }
        assert_eq!(Scheme::parse("nonsense"), Scheme::Mac);
        assert_eq!(Scheme::parse(""), Scheme::Mac);
        assert!(Scheme::Vim.is_modal() && !Scheme::Windows.is_modal() && !Scheme::Mac.is_modal());
    }

    #[test]
    fn the_windows_keymap_swaps_command_for_control_without_losing_or_colliding() {
        let km = Keymap::windows();
        assert_eq!(km.action_for("ctrl-t"), Some("tab.new"));
        assert_eq!(km.action_for("cmd-t"), None, "the macOS key is gone");
        assert_eq!(km.action_for("ctrl-shift-p"), Some("app.palette"));
        assert_eq!(km.action_for("ctrl-alt-r"), Some("nav.reveal_in_finder"));
        assert_eq!(km.action_for("delete"), Some("file.trash"));
        // The keymap switch is the one key that must not change with the scheme.
        assert_eq!(km.action_for("cmd-alt-shift-k"), Some("app.keymap_next"));
        assert_eq!(km.action_for("ctrl-alt-shift-k"), Some("app.keymap_next"));
        assert_eq!(Keymap::default().action_for("cmd-alt-shift-k"), Some("app.keymap_next"));
        // The layout presets used Ctrl already; they moved to Ctrl-Option so view modes could have Ctrl-1..3.
        assert_eq!(km.action_for("ctrl-1"), Some("view.list"));
        assert_eq!(km.action_for("ctrl-alt-1"), Some("layout.single"));
        assert_eq!(km.action_for("ctrl-alt-0"), Some("layout.grid"));
        // No default key was dropped: every action that had a key still has at least one.
        for act in REGISTRY.iter().filter(|a| !a.keys.is_empty()) {
            assert!(!km.keys_for(act.id).is_empty(), "{} lost all its keys on Windows", act.id);
        }
        // And nothing is bound twice (keys_for lists by action, so count distinct keys vs entries).
        let all: Vec<_> = REGISTRY.iter().flat_map(|a| km.keys_for(a.id)).collect();
        let distinct: HashSet<_> = all.iter().collect();
        assert_eq!(all.len(), distinct.len(), "a key maps to two actions");
    }

    #[test]
    fn every_action_a_modal_key_runs_exists_in_the_registry() {
        for (k, id) in SINGLE {
            assert!(find(id).is_some(), "{k} -> {id} is not a registry action");
        }
        for (a, b, id) in SEQUENCES {
            assert!(find(id).is_some(), "{a} {b} -> {id} is not a registry action");
        }
    }

    #[test]
    fn modal_keys_run_single_commands_and_pass_everything_else_through() {
        let mut m = Modal::default();
        assert_eq!(m.feed("j"), ModalOutcome::Action("cursor.down"));
        assert_eq!(m.feed("shift-g"), ModalOutcome::Action("cursor.last"));
        assert_eq!(m.feed("shift-;"), ModalOutcome::Action("app.palette"));
        assert_eq!(m.feed("cmd-t"), ModalOutcome::Pass, "a Command key is not a modal key");
        assert_eq!(m.feed("enter"), ModalOutcome::Pass);
        assert_eq!(m.feed("q"), ModalOutcome::Pass, "unmapped letters do nothing special");
    }

    #[test]
    fn two_key_sequences_complete_cancel_and_restart() {
        let mut m = Modal::default();
        assert_eq!(m.feed("g"), ModalOutcome::Pending);
        assert_eq!(m.pending(), Some("g"));
        assert_eq!(m.feed("g"), ModalOutcome::Action("cursor.first"));
        assert_eq!(m.pending(), None);

        assert_eq!(m.feed("d"), ModalOutcome::Pending);
        assert_eq!(m.feed("d"), ModalOutcome::Action("file.trash"), "dd trashes");
        assert_eq!(m.feed("y"), ModalOutcome::Pending);
        assert_eq!(m.feed("y"), ModalOutcome::Action("shelf.add"), "yy shelves");

        // A wrong second key cancels the sequence and is read as a fresh key.
        assert_eq!(m.feed("d"), ModalOutcome::Pending);
        assert_eq!(m.feed("j"), ModalOutcome::Action("cursor.down"), "d then j: the d is dropped, j moves");
        assert_eq!(m.pending(), None);

        // Escape clears a pending key and is then not treated as a command.
        assert_eq!(m.feed("g"), ModalOutcome::Pending);
        assert_eq!(m.feed("escape"), ModalOutcome::Pending);
        assert_eq!(m.pending(), None);
        assert_eq!(m.feed("escape"), ModalOutcome::Pass, "a bare Escape passes through");

        // g t / g T switch tabs.
        assert_eq!(m.feed("g"), ModalOutcome::Pending);
        assert_eq!(m.feed("t"), ModalOutcome::Action("tab.next"));
        assert_eq!(m.feed("g"), ModalOutcome::Pending);
        assert_eq!(m.feed("shift-t"), ModalOutcome::Action("tab.prev"));
    }

    #[test]
    fn a_key_that_is_both_a_single_command_and_a_sequence_start_waits_for_its_partner() {
        let mut m = Modal::default();
        assert_eq!(m.feed("z"), ModalOutcome::Pending);
        assert_eq!(m.feed("z"), ModalOutcome::Action("pane.maximize"));
        // z then something else: the z is dropped and the other key stands alone.
        assert_eq!(m.feed("z"), ModalOutcome::Pending);
        assert_eq!(m.feed("k"), ModalOutcome::Action("cursor.up"));
    }
}
