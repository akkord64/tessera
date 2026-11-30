//! Custom actions through the real window with a real definitions file: asked before running,
//! cancellable, run on the selection with hostile file names, from a key or the palette, with
//! their exit status reported, and a broken definitions file reported rather than ignored.
use gpui::{Entity, TestAppContext, VisualTestContext};
use std::{fs, path::{Path, PathBuf}, time::Duration};
use tessera_ui::{SystemOps, WorkspaceView};

struct Quiet;
impl SystemOps for Quiet {
    fn open(&self, _: &Path) {}
    fn reveal(&self, _: &Path) {}
    fn quick_look(&self, _: &Path) -> std::io::Result<std::process::Child> {
        Err(std::io::Error::other("unused"))
    }
}

const DEFS: &str = r#"[
  {"id":"mark","title":"Mark files","command":"for f in {files}; do printf '%s\\n' \"$f\" >> {folder}/marks.log; done","keys":["cmd-alt-9"]},
  {"id":"quick","title":"Touch quickly","command":"touch {folder}/ran-quick","confirm":false},
  {"id":"bad","title":"Always fails","command":"echo boom; exit 4"},
  {"id":"steal","title":"Steal a key","command":"true","keys":["cmd-t"]}
]"#;

fn setup(defs: Option<&str>) -> (tempfile::TempDir, PathBuf, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let work = d.path().join("work");
    fs::create_dir_all(&work).unwrap();
    // Names that would be dangerous if they were ever pasted into a shell command.
    for n in ["plain.txt", "x; touch PWNED", "$(touch PWNED2).txt"] {
        fs::write(work.join(n), b"x").unwrap();
    }
    fs::create_dir_all(d.path().join("state")).unwrap();
    if let Some(j) = defs {
        fs::write(d.path().join("state/custom-actions.json"), j).unwrap();
    }
    let state = d.path().join("state/workspace.json");
    (d, work, state)
}

fn open<'a>(cx: &'a mut TestAppContext, dir: PathBuf, state: PathBuf) -> (Entity<WorkspaceView>, &'a mut VisualTestContext) {
    let (view, vcx) = cx.add_window_view(move |_, cx| {
        WorkspaceView::new(dir.clone(), Some(state.clone()), false, cx).with_system(Box::new(Quiet))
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

fn settle(view: &Entity<WorkspaceView>, vcx: &mut VisualTestContext) {
    for _ in 0..500 {
        redraw(vcx);
        if !view.read_with(vcx, |v, _| v.is_running_custom()) {
            redraw(vcx);
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the custom action never finished");
}

fn notice(view: &Entity<WorkspaceView>, vcx: &mut VisualTestContext) -> String {
    view.read_with(vcx, |v, _| v.notice()).unwrap_or_default()
}

fn type_text(vcx: &mut VisualTestContext, text: &str) {
    for c in text.chars() {
        vcx.simulate_input(&c.to_string());
    }
}

#[gpui::test]
fn a_custom_action_asks_first_then_runs_on_the_selection_without_executing_file_names(cx: &mut TestAppContext) {
    let (d, work, state) = setup(Some(DEFS));
    let (view, vcx) = open(cx, work.clone(), state);

    vcx.simulate_keystrokes("cmd-a cmd-alt-9"); // select everything, run "Mark files" from its key
    redraw(vcx);
    assert!(!work.join("marks.log").exists(), "it must ask before running anything");
    assert!(!view.read_with(vcx, |v, _| v.is_running_custom()));

    vcx.simulate_keystrokes("enter");
    settle(&view, vcx);
    let log = fs::read_to_string(work.join("marks.log")).expect("the action ran");
    let lines: Vec<_> = log.lines().collect();
    assert_eq!(lines.len(), 3, "one line per selected file: {lines:?}");
    for n in ["plain.txt", "x; touch PWNED", "$(touch PWNED2).txt"] {
        assert!(lines.contains(&work.join(n).to_str().unwrap()), "{n} missing from {lines:?}");
    }
    for bad in ["PWNED", "PWNED2"] {
        assert!(!work.join(bad).exists() && !d.path().join(bad).exists(), "{bad}: a file name was executed as code");
    }
    assert!(notice(&view, vcx).contains("Mark files finished"), "{}", notice(&view, vcx));
}

#[gpui::test]
fn escape_cancels_a_pending_custom_action(cx: &mut TestAppContext) {
    let (_d, work, state) = setup(Some(DEFS));
    let (view, vcx) = open(cx, work.clone(), state);
    vcx.simulate_keystrokes("cmd-alt-9 escape");
    redraw(vcx);
    std::thread::sleep(Duration::from_millis(150));
    assert!(!work.join("marks.log").exists(), "cancelled means it never ran");
    assert!(!view.read_with(vcx, |v, _| v.is_running_custom()));
}

#[gpui::test]
fn custom_actions_are_in_the_palette_and_one_that_opts_out_of_confirming_runs_at_once(cx: &mut TestAppContext) {
    let (_d, work, state) = setup(Some(DEFS));
    let (view, vcx) = open(cx, work.clone(), state);
    vcx.simulate_keystrokes("cmd-shift-p");
    type_text(vcx, "touch quickly");
    vcx.simulate_keystrokes("enter");
    settle(&view, vcx);
    assert!(work.join("ran-quick").exists(), "no confirmation was asked: the user's definition said not to");
}

#[gpui::test]
fn a_failing_action_reports_its_exit_code_and_output(cx: &mut TestAppContext) {
    let (_d, work, state) = setup(Some(DEFS));
    let (view, vcx) = open(cx, work, state);
    vcx.simulate_keystrokes("cmd-shift-p");
    type_text(vcx, "always fails");
    vcx.simulate_keystrokes("enter enter"); // pick it, then confirm
    settle(&view, vcx);
    assert!(notice(&view, vcx).contains("exited with code 4"), "{}", notice(&view, vcx));
}

#[gpui::test]
fn a_key_a_custom_action_asks_for_never_steals_a_built_in_binding(cx: &mut TestAppContext) {
    let (_d, work, state) = setup(Some(DEFS));
    let (view, vcx) = open(cx, work, state);
    assert!(notice(&view, vcx).contains("already used"), "the conflict is reported: {}", notice(&view, vcx));
    vcx.simulate_keystrokes("cmd-t"); // still New Tab
    redraw(vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.tab_strips())[0].0.len(), 2, "cmd-t still opens a tab");
    assert!(!view.read_with(vcx, |v, _| v.is_running_custom()), "and did not run the custom action");
}

#[gpui::test]
fn a_broken_definitions_file_is_reported_and_the_app_still_works(cx: &mut TestAppContext) {
    let (_d, work, state) = setup(Some("[ this is not json"));
    let (view, vcx) = open(cx, work, state);
    assert!(notice(&view, vcx).contains("Custom actions not loaded"), "{}", notice(&view, vcx));
    vcx.simulate_keystrokes("cmd-t");
    redraw(vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.tab_strips())[0].0.len(), 2, "the rest of the app is unaffected");
}

#[gpui::test]
fn with_no_definitions_file_nothing_changes(cx: &mut TestAppContext) {
    let (_d, work, state) = setup(None);
    let (view, vcx) = open(cx, work, state);
    assert_eq!(notice(&view, vcx), "", "no file is not an error");
}
