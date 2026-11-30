//! Command palette state: a query, ranked results from the action registry, and a selection.
use crate::actions::{palette_in, Action, Keymap};

#[derive(Debug, Default)]
pub struct Palette {
    query: String,
    selected: usize,
    /// The user's custom actions, searched alongside the built-in ones.
    extra: Vec<&'static Action>,
}

impl Palette {
    /// A palette that also lists these extra actions.
    pub fn with_extra(extra: Vec<&'static Action>) -> Palette {
        Palette { extra, ..Default::default() }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn results(&self) -> Vec<&'static Action> {
        palette_in(&self.query, &self.extra)
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn type_str(&mut self, s: &str) {
        self.query.push_str(s);
        self.selected = 0;
    }

    pub fn backspace(&mut self) {
        self.query.pop();
        self.selected = 0;
    }

    pub fn move_selection(&mut self, delta: isize) {
        let n = self.results().len();
        if n > 0 {
            self.selected = (self.selected as isize + delta).clamp(0, n as isize - 1) as usize;
        }
    }

    /// The action id under the selection, if any result matches.
    pub fn accept(&self) -> Option<&'static str> {
        self.results().get(self.selected).map(|a| a.id)
    }

    /// "Title    cmd-d" display line for a result, using the live (possibly rebound) keymap.
    pub fn label(action: &Action, keymap: &Keymap) -> String {
        match keymap.keys_for(action.id).first() {
            Some(k) => format!("{}    {}", action.title, k),
            None => action.title.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_narrows_and_accept_returns_the_top_action() {
        let mut p = Palette::default();
        assert!(p.results().len() > 40);
        p.type_str("splr");
        assert_eq!(p.accept(), Some("pane.split_right"));
        p.backspace();
        p.backspace();
        assert!(p.results().len() > 1);
    }

    #[test]
    fn selection_clamps_and_resets_on_typing() {
        let mut p = Palette::default();
        p.move_selection(-3);
        assert_eq!(p.selected(), 0);
        p.move_selection(2);
        assert_eq!(p.selected(), 2);
        p.move_selection(10_000);
        assert_eq!(p.selected(), p.results().len() - 1);
        p.type_str("a");
        assert_eq!(p.selected(), 0);
    }

    #[test]
    fn extra_actions_are_searchable_alongside_the_built_in_ones() {
        let custom: &'static Action = Box::leak(Box::new(Action {
            id: Box::leak("custom.opt".to_string().into_boxed_str()),
            title: Box::leak("Optimize Images".to_string().into_boxed_str()),
            keys: &[],
        }));
        let mut p = Palette::with_extra(vec![custom]);
        assert_eq!(p.results().len(), crate::actions::REGISTRY.len() + 1, "listed with everything else");
        p.type_str("optim");
        assert_eq!(p.accept(), Some("custom.opt"));
        let plain = Palette::default();
        assert_eq!(plain.results().len(), crate::actions::REGISTRY.len(), "no extras unless given");
    }

    #[test]
    fn no_match_accepts_nothing() {
        let mut p = Palette::default();
        p.type_str("zzzzqq");
        assert_eq!(p.accept(), None);
        p.move_selection(1); // no panic on empty results
    }

    #[test]
    fn label_shows_the_current_binding_after_a_rebind() {
        let mut km = Keymap::default();
        let act = crate::actions::find("tab.new").unwrap();
        assert!(Palette::label(act, &km).ends_with("cmd-t"));
        km.unbind("tab.new");
        km.rebind("tab.new", "ctrl-alt-n").unwrap();
        assert!(Palette::label(act, &km).ends_with("ctrl-alt-n"));
        km.unbind("tab.new");
        assert_eq!(Palette::label(act, &km), "New Tab");
    }
}
