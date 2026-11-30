//! Search and jump-to-folder through the real window: typing into the prompts, a background
//! search that fills a results list, Enter revealing a hit, and the visit history that makes
//! "go to folder" work by name, including across a restart. Real key events, no screen.
use gpui::{Entity, TestAppContext, VisualTestContext};
use std::{fs, path::PathBuf, time::Duration};
use tessera_ui::WorkspaceView;

fn open<'a>(
    cx: &'a mut TestAppContext,
    start: PathBuf,
    state: Option<PathBuf>,
) -> (Entity<WorkspaceView>, &'a mut VisualTestContext) {
    let (view, vcx) = cx.add_window_view(move |_, cx| WorkspaceView::new(start.clone(), state.clone(), false, cx));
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

/// Draws frames (which collect the background search) until results show or time runs out.
fn wait_for_results(view: &Entity<WorkspaceView>, vcx: &mut VisualTestContext) -> Option<Vec<String>> {
    for _ in 0..200 {
        redraw(vcx);
        if let Some(r) = view.read_with(vcx, |v, _| v.result_labels()) {
            return Some(r);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

#[gpui::test]
fn searching_lists_ranked_hits_and_enter_reveals_the_chosen_one(cx: &mut TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    for p in ["deep/er/needle.txt", "needle-notes.md", "my-needle-old.txt", "haystack.txt", "zzz/needle-last.txt"] {
        let full = d.path().join(p);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, b"x").unwrap();
    }
    let (view, vcx) = open(cx, d.path().to_path_buf(), None);

    vcx.simulate_keystrokes("cmd-shift-f");
    vcx.simulate_keystrokes("n e e d l e enter");
    let hits = wait_for_results(&view, vcx).expect("the search should produce a results list");
    assert_eq!(hits[0], "deep/er/needle.txt", "an exact name match ranks first even though it is deep: {hits:?}");
    assert!(hits.iter().all(|h| h.contains("needle")) && !hits.contains(&"haystack.txt".to_string()), "{hits:?}");
    assert_eq!(hits.len(), 4);

    // Walk to "needle-notes.md" (second) and open it: the pane goes to its folder, cursor on it.
    vcx.simulate_keystrokes("down enter");
    redraw(vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.result_labels()), None, "Enter closes the list");
    let (dir, name) = view.read_with(vcx, |v, _| v.focused_location());
    assert_eq!((dir, name), (d.path().to_path_buf(), Some("needle-notes.md".into())));
}

#[gpui::test]
fn escape_closes_the_results_list_without_moving_anywhere(cx: &mut TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir(d.path().join("sub")).unwrap();
    fs::write(d.path().join("sub/hit.txt"), b"x").unwrap();
    let (view, vcx) = open(cx, d.path().to_path_buf(), None);
    vcx.simulate_keystrokes("cmd-shift-f h i t enter");
    assert!(wait_for_results(&view, vcx).is_some());
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.result_labels()), None);
    assert_eq!(view.read_with(vcx, |v, _| v.focused_location().0), d.path().to_path_buf());
}

#[gpui::test]
fn an_empty_search_asks_for_text_and_a_miss_reports_none(cx: &mut TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.txt"), b"x").unwrap();
    let (view, vcx) = open(cx, d.path().to_path_buf(), None);
    vcx.simulate_keystrokes("cmd-shift-f enter");
    redraw(vcx);
    assert!(!view.read_with(vcx, |v, _| v.is_searching()), "no search starts without text");
    vcx.simulate_keystrokes("cmd-shift-f z z z q q enter");
    for _ in 0..100 {
        redraw(vcx);
        if !view.read_with(vcx, |v, _| v.is_searching()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!view.read_with(vcx, |v, _| v.is_searching()));
    assert_eq!(view.read_with(vcx, |v, _| v.result_labels()), None, "a miss shows no list");
}

#[gpui::test]
fn go_to_folder_by_name_uses_visit_history_that_survives_a_restart(cx: &mut TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    let alpha = d.path().join("projects/alpha");
    fs::create_dir_all(&alpha).unwrap();
    fs::create_dir_all(d.path().join("elsewhere")).unwrap();
    let state = d.path().join("state/workspace.json");

    {
        let (view, vcx) = open(cx, d.path().to_path_buf(), Some(state.clone()));
        // Visit projects/alpha by typing its real path, then come back.
        vcx.simulate_keystrokes("cmd-shift-g");
        for c in alpha.to_string_lossy().chars() {
            vcx.simulate_input(&c.to_string());
        }
        vcx.simulate_keystrokes("enter");
        redraw(vcx);
        assert_eq!(view.read_with(vcx, |v, _| v.focused_location().0), alpha);
        assert!(d.path().join("state/jump.json").exists(), "the history was saved");
    }

    // A fresh window on the same state: "alpha" is not a path from here, but history knows it.
    let (view, vcx) = open(cx, d.path().join("elsewhere"), Some(state));
    vcx.simulate_keystrokes("cmd-shift-g a l p h a enter");
    redraw(vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.focused_location().0), alpha, "jumped by name from history");
}
