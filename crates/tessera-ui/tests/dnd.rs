//! ISC-4 probe, with no screen: real mouse and file-drop events go through GPUI's window event
//! path (its test platform), and the assertions are on what the view handed to GPUI as a native
//! file drag and on files that actually land on disk for drops in. This proves our wiring and
//! decisions. It does not prove Finder accepts the drag: that last hop is GPUI's macOS
//! NSDraggingSession code, which a headless test cannot exercise.
use gpui::{point, px, ExternalPaths, FileDropEvent, MouseButton, Pixels, Point, TestAppContext, VisualTestContext};
use std::{fs, path::PathBuf, time::Duration};
use tessera_core::workspace::Workspace;
use tessera_ui::{last_native_drag, WorkspaceView};

fn open<'a>(
    cx: &'a mut TestAppContext,
    start: PathBuf,
    state: Option<PathBuf>,
    restore: bool,
) -> &'a mut VisualTestContext {
    let (view, vcx) = cx.add_window_view(move |_, cx| WorkspaceView::new(start.clone(), state.clone(), restore, cx));
    vcx.update(|window, app| {
        let handle = view.read(app).focus_handle().clone();
        window.focus(&handle, app); // so key presses reach the view
        window.draw(app).clear(app);
    });
    vcx
}

fn pt(x: f32, y: f32) -> Point<Pixels> {
    point(px(x), px(y))
}

fn drag_active(vcx: &mut VisualTestContext) -> bool {
    vcx.update(|_, app| app.has_active_drag())
}

fn redraw(vcx: &mut VisualTestContext) {
    vcx.update(|window, app| {
        window.draw(app).clear(app);
    });
}

/// Presses on the first y down the list that starts a drag. Rows are found by trying positions,
/// so the test does not depend on exact layout numbers. Leaves the button held; returns the y.
fn start_drag_on_a_row(vcx: &mut VisualTestContext, x: f32) -> f32 {
    for y in (78..200).step_by(6) {
        let y = y as f32;
        vcx.simulate_mouse_down(pt(x, y), MouseButton::Left, Default::default());
        vcx.simulate_mouse_move(pt(x + 12., y + 12.), MouseButton::Left, Default::default());
        redraw(vcx);
        if drag_active(vcx) {
            return y;
        }
        vcx.simulate_mouse_up(pt(x, y), MouseButton::Left, Default::default());
    }
    panic!("no row started a drag");
}

/// A copy of a tiny file finishes in milliseconds; a second is generous and keeps misses cheap.
fn wait_for(path: &std::path::Path) -> bool {
    for _ in 0..50 {
        if path.exists() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

#[gpui::test]
fn dragging_a_row_out_of_the_window_hands_the_real_file_to_the_system(cx: &mut TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("only.txt"), b"x").unwrap();
    let vcx = open(cx, d.path().to_path_buf(), None, false);
    start_drag_on_a_row(vcx, 240.0);
    assert!(vcx.update(|_, app| last_native_drag(app)).is_empty(), "still inside the window: no native drag yet");
    // Leave the window with the button held: GPUI promotes the drag to a native file drag.
    vcx.simulate_mouse_move(pt(-1., 40.), MouseButton::Left, Default::default());
    assert_eq!(
        vcx.update(|_, app| last_native_drag(app)),
        [(d.path().join("only.txt"), false)],
        "the system must be offered the real path, flagged as a file"
    );
}

#[gpui::test]
fn a_dragged_folder_is_flagged_as_a_folder(cx: &mut TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir(d.path().join("sub")).unwrap();
    let vcx = open(cx, d.path().to_path_buf(), None, false);
    start_drag_on_a_row(vcx, 240.0);
    vcx.simulate_mouse_move(pt(-1., 40.), MouseButton::Left, Default::default());
    assert_eq!(vcx.update(|_, app| last_native_drag(app)), [(d.path().join("sub"), true)]);
}

#[gpui::test]
fn files_dropped_from_finder_are_copied_into_the_pane_folder(cx: &mut TestAppContext) {
    let target = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("from-finder.txt"), b"dropped in").unwrap();
    let vcx = open(cx, target.path().to_path_buf(), None, false);

    let here = pt(200., 200.);
    let paths = ExternalPaths([outside.path().join("from-finder.txt")].into_iter().collect());
    vcx.simulate_event(FileDropEvent::Entered { position: here, paths });
    vcx.simulate_event(FileDropEvent::Submit { position: here });

    let landed = target.path().join("from-finder.txt");
    assert!(wait_for(&landed), "the dropped file never arrived");
    assert_eq!(fs::read(&landed).unwrap(), b"dropped in");
    assert!(!outside.path().join("from-finder.txt").exists(), "same volume: a plain drop moves, like Finder");
}

/// Regression: GPUI treats everything as un-hovered after a key press until a real mouse event,
/// and a Finder drop is not one, so a drop right after typing used to be silently ignored.
#[gpui::test]
fn a_finder_drop_still_lands_after_typing(cx: &mut TestAppContext) {
    let target = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("after-typing.txt"), b"x").unwrap();
    let vcx = open(cx, target.path().to_path_buf(), None, false);

    vcx.simulate_keystrokes("down down up"); // any key presses at all
    let here = pt(500., 300.);
    let paths = ExternalPaths([outside.path().join("after-typing.txt")].into_iter().collect());
    vcx.simulate_event(FileDropEvent::Entered { position: here, paths });
    vcx.simulate_event(FileDropEvent::Submit { position: here });
    assert!(wait_for(&target.path().join("after-typing.txt")), "a drop after typing must not be ignored");
}

#[gpui::test]
fn holding_option_while_dropping_from_finder_copies_instead(cx: &mut TestAppContext) {
    let target = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("keep.txt"), b"stay").unwrap();
    let vcx = open(cx, target.path().to_path_buf(), None, false);

    vcx.simulate_modifiers_change(gpui::Modifiers::alt());
    let here = pt(200., 200.);
    let paths = ExternalPaths([outside.path().join("keep.txt")].into_iter().collect());
    vcx.simulate_event(FileDropEvent::Entered { position: here, paths });
    vcx.simulate_event(FileDropEvent::Submit { position: here });

    assert!(wait_for(&target.path().join("keep.txt")), "the dropped file never arrived");
    assert!(outside.path().join("keep.txt").exists(), "Option forces a copy: the original must stay");
}

#[gpui::test]
fn a_plain_drag_to_the_other_pane_moves_the_file(cx: &mut TestAppContext) {
    between_panes(cx, false);
}

#[gpui::test]
fn an_option_drag_to_the_other_pane_copies_the_file(cx: &mut TestAppContext) {
    between_panes(cx, true);
}

#[gpui::test]
fn undo_puts_a_dragged_file_back_where_it_came_from(cx: &mut TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    let sub = d.path().join("dst");
    fs::create_dir(&sub).unwrap();
    fs::write(d.path().join("undo-me.txt"), b"keep me").unwrap();
    let state_keep = tempfile::tempdir().unwrap(); // outside the listed folder, so it is not a row
    let state = state_keep.path().join("workspace.json");
    let mut ws = Workspace::new(d.path());
    ws.apply("pane.split_right");
    ws.focused_mut().tab.go(&sub);
    ws.focused_mut().reload();
    ws.save_to(&state).unwrap();
    let vcx = open(cx, d.path().to_path_buf(), Some(state), true);
    let size = vcx.update(|window, _| window.bounds().size);
    let (right_x, mid_y) = (f32::from(size.width) * 0.75, f32::from(size.height) * 0.5);

    // Drag the file (found by trying rows) into the right pane: a same-volume move.
    let moved_to = sub.join("undo-me.txt");
    let mut moved = false;
    for y in (78..200).step_by(6) {
        let y = y as f32;
        vcx.simulate_mouse_down(pt(240., y), MouseButton::Left, Default::default());
        vcx.simulate_mouse_move(pt(252., y + 12.), MouseButton::Left, Default::default());
        redraw(vcx);
        if !drag_active(vcx) {
            vcx.simulate_mouse_up(pt(240., y), MouseButton::Left, Default::default());
            continue;
        }
        vcx.simulate_mouse_move(pt(right_x, mid_y), MouseButton::Left, Default::default());
        vcx.simulate_mouse_up(pt(right_x, mid_y), MouseButton::Left, Default::default());
        if wait_for(&moved_to) {
            moved = true;
            break;
        }
    }
    assert!(moved && !d.path().join("undo-me.txt").exists(), "the drag should have moved the file");

    // Frames run the view's job bookkeeping, which turns the finished move into an undo step.
    for _ in 0..5 {
        redraw(vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    vcx.simulate_keystrokes("cmd-z");
    assert!(wait_for(&d.path().join("undo-me.txt")), "Cmd-Z should move the file back");
    assert!(!moved_to.exists(), "and it must leave the other pane's folder");
    assert_eq!(fs::read(d.path().join("undo-me.txt")).unwrap(), b"keep me");
}

/// Drags `move-me.txt` from the left pane (the parent folder) to the right pane (inside `dst`).
/// Same volume, so a plain drag moves it and Option copies it.
fn between_panes(cx: &mut TestAppContext, option: bool) {
    let d = tempfile::tempdir().unwrap();
    let sub = d.path().join("dst");
    fs::create_dir(&sub).unwrap();
    fs::write(d.path().join("move-me.txt"), b"payload").unwrap();
    // Two panes: the left on the parent folder, the right already inside `dst`.
    let state_keep = tempfile::tempdir().unwrap();
    let state = state_keep.path().join("workspace.json");
    let mut ws = Workspace::new(d.path());
    ws.apply("pane.split_right");
    ws.focused_mut().tab.go(&sub);
    ws.focused_mut().reload();
    ws.save_to(&state).unwrap();

    let vcx = open(cx, d.path().to_path_buf(), Some(state), true);
    let size = vcx.update(|window, _| window.bounds().size);
    let (right_x, mid_y) = (f32::from(size.width) * 0.75, f32::from(size.height) * 0.5);

    // The left pane lists folders first ("dst"), then "move-me.txt": try rows until the file drops.
    let mut copied = false;
    for y in (78..200).step_by(6) {
        let y = y as f32;
        vcx.simulate_mouse_down(pt(240., y), MouseButton::Left, Default::default());
        vcx.simulate_mouse_move(pt(252., y + 12.), MouseButton::Left, Default::default());
        redraw(vcx);
        if !drag_active(vcx) {
            vcx.simulate_mouse_up(pt(240., y), MouseButton::Left, Default::default());
            continue;
        }
        let mods = if option { gpui::Modifiers::alt() } else { Default::default() };
        vcx.simulate_mouse_move(pt(right_x, mid_y), MouseButton::Left, mods);
        vcx.simulate_mouse_up(pt(right_x, mid_y), MouseButton::Left, mods);
        if wait_for(&sub.join("move-me.txt")) {
            copied = true;
            break;
        }
        // If that row was the folder "dst", dropping it on the pane already inside it must not recurse.
        assert!(!sub.join("dst").exists(), "a folder must never be copied into itself");
    }
    assert!(copied, "the file never reached the other pane");
    assert_eq!(fs::read(sub.join("move-me.txt")).unwrap(), b"payload");
    // The job already finished writing the destination; give the rename/copy bookkeeping a moment.
    std::thread::sleep(Duration::from_millis(100));
    let original = d.path().join("move-me.txt").exists();
    if option {
        assert!(original, "Option copies: the original must stay");
    } else {
        assert!(!original, "a plain drag within a volume moves: the original must be gone");
    }
}
