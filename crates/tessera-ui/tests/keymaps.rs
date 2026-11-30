//! Alternative keymaps through the real window: the macOS default, a Windows-style keymap and a
//! Vim-style modal layer, switched by key, remembered across a restart, with prompts staying
//! ordinary text input in every mode.
use gpui::{Entity, TestAppContext, VisualTestContext};
use std::{fs, path::{Path, PathBuf}, sync::{Arc, Mutex}};
use tessera_ui::{SystemOps, WorkspaceView};

#[derive(Clone, Default)]
struct Rec(Arc<Mutex<Vec<String>>>);
impl SystemOps for Rec {
    fn open(&self, p: &Path) {
        self.0.lock().unwrap().push(format!("open {}", p.display()));
    }
    fn reveal(&self, _: &Path) {}
    fn quick_look(&self, _: &Path) -> std::io::Result<std::process::Child> {
        Err(std::io::Error::other("unused"))
    }
}

fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let work = d.path().join("work");
    fs::create_dir_all(&work).unwrap();
    for n in ["a.txt", "b.txt", "c.txt", "d.txt", "jam.txt"] {
        fs::write(work.join(n), b"x").unwrap();
    }
    fs::create_dir_all(d.path().join("state")).unwrap();
    let state = d.path().join("state/workspace.json");
    (d, work, state)
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    dir: PathBuf,
    state: PathBuf,
    rec: Rec,
) -> (Entity<WorkspaceView>, &'a mut VisualTestContext) {
    let (view, vcx) = cx.add_window_view(move |_, cx| {
        WorkspaceView::new(dir.clone(), Some(state.clone()), false, cx).with_system(Box::new(rec.clone()))
    });
    vcx.update(|window, app| {
        let h = view.read(app).focus_handle().clone();
        window.focus(&h, app);
        window.draw(app).clear(app);
    });
    (view, vcx)
}

fn redraw(vcx: &mut VisualTestContext) {
    vcx.update(|window, app| {
        window.draw(app).clear(app);
    });
}

fn tabs(view: &Entity<WorkspaceView>, vcx: &mut VisualTestContext) -> usize {
    view.read_with(vcx, |v, _| v.tab_strips())[0].0.len()
}

fn under_cursor(view: &Entity<WorkspaceView>, vcx: &mut VisualTestContext) -> String {
    view.read_with(vcx, |v, _| v.focused_location().1).unwrap_or_default()
}

fn label(view: &Entity<WorkspaceView>, vcx: &mut VisualTestContext) -> &'static str {
    view.read_with(vcx, |v, _| v.keymap_label())
}

#[gpui::test]
fn the_windows_keymap_replaces_command_with_control(cx: &mut TestAppContext) {
    let (_d, work, state) = setup();
    let (view, vcx) = open(cx, work, state, Rec::default());
    assert_eq!(label(&view, vcx), "macOS");
    vcx.simulate_keystrokes("cmd-t");
    assert_eq!(tabs(&view, vcx), 2, "Command-T opens a tab on macOS");

    vcx.simulate_keystrokes("cmd-alt-shift-k");
    assert_eq!(label(&view, vcx), "Windows");
    vcx.simulate_keystrokes("cmd-t");
    assert_eq!(tabs(&view, vcx), 2, "Command-T no longer does anything");
    vcx.simulate_keystrokes("ctrl-t");
    assert_eq!(tabs(&view, vcx), 3, "Control-T opens a tab");
    // The layout presets moved to Ctrl-Option so Ctrl-1..3 can be view modes.
    vcx.simulate_keystrokes("ctrl-alt-2");
    redraw(vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.tab_strips()).len(), 2, "Ctrl-Option-2 is the two-column layout");
    // The switch key itself follows the scheme, and cycles on to Vim.
    vcx.simulate_keystrokes("ctrl-alt-shift-k");
    assert_eq!(label(&view, vcx), "Vim");
}

#[gpui::test]
fn vim_motions_and_two_key_sequences_move_the_cursor(cx: &mut TestAppContext) {
    let (_d, work, state) = setup();
    let (view, vcx) = open(cx, work, state, Rec::default());
    vcx.simulate_keystrokes("cmd-alt-shift-k cmd-alt-shift-k");
    assert_eq!(label(&view, vcx), "Vim");
    assert_eq!(under_cursor(&view, vcx), "a.txt");

    vcx.simulate_keystrokes("j j");
    assert_eq!(under_cursor(&view, vcx), "c.txt");
    vcx.simulate_keystrokes("k");
    assert_eq!(under_cursor(&view, vcx), "b.txt");
    vcx.simulate_keystrokes("shift-g");
    assert_eq!(under_cursor(&view, vcx), "jam.txt", "G goes to the last item");

    vcx.simulate_keystrokes("g");
    assert_eq!(view.read_with(vcx, |v, _| v.modal_pending()), Some("g".into()), "the half-typed sequence is visible");
    assert_eq!(under_cursor(&view, vcx), "jam.txt", "nothing moves until it completes");
    vcx.simulate_keystrokes("g");
    assert_eq!(under_cursor(&view, vcx), "a.txt", "gg goes to the first item");
    assert_eq!(view.read_with(vcx, |v, _| v.modal_pending()), None);

    // A wrong second key cancels the sequence and acts as a fresh key.
    vcx.simulate_keystrokes("g j");
    assert_eq!(under_cursor(&view, vcx), "b.txt");
    // Escape abandons a pending key.
    vcx.simulate_keystrokes("d escape");
    assert_eq!(view.read_with(vcx, |v, _| v.modal_pending()), None);
}

#[gpui::test]
fn vim_commands_run_real_actions_and_command_keys_still_work(cx: &mut TestAppContext) {
    let (_d, work, state) = setup();
    let rec = Rec::default();
    let (view, vcx) = open(cx, work.clone(), state, rec.clone());
    vcx.simulate_keystrokes("cmd-alt-shift-k cmd-alt-shift-k");

    vcx.simulate_keystrokes("o");
    assert_eq!(*rec.0.lock().unwrap(), [format!("open {}", work.join("a.txt").display())], "o opens the item");
    vcx.simulate_keystrokes("y y");
    assert_eq!(view.read_with(vcx, |v, _| v.shelf_items()), [work.join("a.txt")], "yy puts it on the shelf");
    vcx.simulate_keystrokes("v v");
    redraw(vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.visible_names()).len(), 5, "v toggles selection and moves down; nothing hidden");
    vcx.simulate_keystrokes("cmd-t");
    assert_eq!(tabs(&view, vcx), 2, "Command keys still work underneath Vim mode");
    vcx.simulate_keystrokes("shift-;");
    redraw(vcx);
    vcx.simulate_keystrokes("escape");
}

#[gpui::test]
fn typing_in_a_prompt_is_text_not_vim_commands(cx: &mut TestAppContext) {
    let (_d, work, state) = setup();
    let (view, vcx) = open(cx, work, state, Rec::default());
    vcx.simulate_keystrokes("cmd-alt-shift-k cmd-alt-shift-k");
    vcx.simulate_keystrokes("/"); // start the filter
    for c in "jam".chars() {
        vcx.simulate_input(&c.to_string()); // j, a, m are Vim motions elsewhere
    }
    redraw(vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.visible_names()), ["jam.txt"], "letters typed into the filter filter");
    assert_eq!(view.read_with(vcx, |v, _| v.modal_pending()), None);
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.visible_names()).len(), 5, "Escape clears the filter");
    vcx.simulate_keystrokes("j");
    assert_eq!(under_cursor(&view, vcx), "b.txt", "and then j is a motion again");
}

#[gpui::test]
fn the_chosen_keymap_is_remembered_across_a_restart(cx: &mut TestAppContext) {
    let (d, work, state) = setup();
    {
        let (view, vcx) = open(cx, work.clone(), state.clone(), Rec::default());
        vcx.simulate_keystrokes("cmd-alt-shift-k");
        assert_eq!(label(&view, vcx), "Windows");
        assert!(fs::read_to_string(d.path().join("state/config.json")).unwrap().contains("\"keymap\": \"Windows\""));
    }
    let (view, vcx) = open(cx, work, state, Rec::default());
    assert_eq!(label(&view, vcx), "Windows", "the choice came back");
    vcx.simulate_keystrokes("ctrl-t");
    assert_eq!(tabs(&view, vcx), 2, "and its keys are live straight away");
}
