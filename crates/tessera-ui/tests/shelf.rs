//! The shelf through the real window: add by key, drop in from Finder and from a pane, drag out
//! to a pane, and remembered across a restart. Real mouse and key events, no screen.
use gpui::{point, px, ExternalPaths, FileDropEvent, MouseButton, Pixels, Point, TestAppContext, VisualTestContext};
use std::{fs, path::PathBuf, time::Duration};
use tessera_ui::WorkspaceView;

fn pt(x: f32, y: f32) -> Point<Pixels> {
    point(px(x), px(y))
}

fn redraw(vcx: &mut VisualTestContext) {
    vcx.update(|window, app| {
        window.draw(app).clear(app);
    });
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    start: PathBuf,
    state: Option<PathBuf>,
) -> (gpui::Entity<WorkspaceView>, &'a mut VisualTestContext) {
    let (view, vcx) = cx.add_window_view(move |_, cx| WorkspaceView::new(start.clone(), state.clone(), false, cx));
    vcx.update(|window, app| {
        let h = view.read(app).focus_handle().clone();
        window.focus(&h, app);
        window.draw(app).clear(app);
    });
    (view, vcx)
}

fn shelf(view: &gpui::Entity<WorkspaceView>, vcx: &mut VisualTestContext) -> Vec<PathBuf> {
    view.read_with(vcx, |v, _| v.shelf_items())
}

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
fn cmd_e_puts_the_item_under_the_cursor_on_the_shelf_and_the_panel_toggles(cx: &mut TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.txt"), b"x").unwrap();
    let (view, vcx) = open(cx, d.path().to_path_buf(), None);
    assert!(!view.read_with(vcx, |v, _| v.shelf_visible()));
    vcx.simulate_keystrokes("cmd-e");
    assert_eq!(shelf(&view, vcx), [d.path().join("a.txt")]);
    vcx.simulate_keystrokes("cmd-e");
    assert_eq!(shelf(&view, vcx).len(), 1, "no duplicates");
    vcx.simulate_keystrokes("cmd-alt-e");
    redraw(vcx);
    assert!(view.read_with(vcx, |v, _| v.shelf_visible()));
}

#[gpui::test]
fn files_dropped_from_finder_on_the_shelf_panel_go_on_the_shelf_not_into_the_folder(cx: &mut TestAppContext) {
    let target = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("grab-me.txt"), b"x").unwrap();
    let (view, vcx) = open(cx, target.path().to_path_buf(), None);
    vcx.simulate_keystrokes("cmd-alt-e");
    redraw(vcx);

    let on_panel = pt(40., 450.); // the panel is the left fifth of the window
    let paths = ExternalPaths([outside.path().join("grab-me.txt")].into_iter().collect());
    vcx.simulate_event(FileDropEvent::Entered { position: on_panel, paths });
    vcx.simulate_event(FileDropEvent::Submit { position: on_panel });
    redraw(vcx);

    std::thread::sleep(Duration::from_millis(150));
    let landed: Vec<_> = fs::read_dir(target.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(
        shelf(&view, vcx),
        [outside.path().join("grab-me.txt")],
        "the pane folder now holds {landed:?}; outside still has it: {}",
        outside.path().join("grab-me.txt").exists()
    );
    assert!(!target.path().join("grab-me.txt").exists(), "the pane must not also receive the drop");
    assert!(outside.path().join("grab-me.txt").exists(), "shelving does not move anything");
}

#[gpui::test]
fn dragging_a_pane_row_onto_the_shelf_shelves_it_without_moving_it(cx: &mut TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("keep.txt"), b"x").unwrap();
    let (view, vcx) = open(cx, d.path().to_path_buf(), None);
    vcx.simulate_keystrokes("cmd-alt-e");
    redraw(vcx);
    let size = vcx.update(|window, _| window.bounds().size);
    let pane_x = f32::from(size.width) * 0.2 + 40.; // just inside the pane, right of the panel

    let mut shelved = false;
    for y in (78..200).step_by(6) {
        let y = y as f32;
        vcx.simulate_mouse_down(pt(pane_x, y), MouseButton::Left, Default::default());
        vcx.simulate_mouse_move(pt(pane_x + 12., y + 12.), MouseButton::Left, Default::default());
        redraw(vcx);
        if !vcx.update(|_, app| app.has_active_drag()) {
            vcx.simulate_mouse_up(pt(pane_x, y), MouseButton::Left, Default::default());
            continue;
        }
        vcx.simulate_mouse_move(pt(40., 450.), MouseButton::Left, Default::default());
        vcx.simulate_mouse_up(pt(40., 450.), MouseButton::Left, Default::default());
        redraw(vcx);
        shelved = true;
        break;
    }
    assert!(shelved, "no row started a drag");
    assert_eq!(shelf(&view, vcx), [d.path().join("keep.txt")]);
    assert!(d.path().join("keep.txt").exists(), "dragging onto the shelf must not move the file");
}

#[gpui::test]
fn dragging_a_shelf_item_out_to_a_pane_sends_it_there(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    fs::write(elsewhere.path().join("shelved.txt"), b"from afar").unwrap();
    let state = home.path().join("state/workspace.json");
    // Seed the shelf file the view loads on start.
    fs::create_dir_all(home.path().join("state")).unwrap();
    let mut s = tessera_core::shelf::Shelf::default();
    s.add([elsewhere.path().join("shelved.txt")]);
    s.save(&home.path().join("state/shelf.json")).unwrap();

    let (view, vcx) = open(cx, home.path().to_path_buf(), Some(state));
    assert_eq!(shelf(&view, vcx).len(), 1, "the shelf was restored from disk");
    vcx.simulate_keystrokes("cmd-alt-e");
    redraw(vcx);

    // The shelf row sits at the top of the left panel: drag it into the pane on the right.
    let size = vcx.update(|window, _| window.bounds().size);
    let (pane_x, pane_y) = (f32::from(size.width) * 0.6, f32::from(size.height) * 0.5);
    let mut dragged = false;
    for y in (300..440).step_by(6) {
        let y = y as f32;
        vcx.simulate_mouse_down(pt(30., y), MouseButton::Left, Default::default());
        vcx.simulate_mouse_move(pt(42., y + 12.), MouseButton::Left, Default::default());
        redraw(vcx);
        if !vcx.update(|_, app| app.has_active_drag()) {
            vcx.simulate_mouse_up(pt(30., y), MouseButton::Left, Default::default());
            continue;
        }
        vcx.simulate_mouse_move(pt(pane_x, pane_y), MouseButton::Left, Default::default());
        vcx.simulate_mouse_up(pt(pane_x, pane_y), MouseButton::Left, Default::default());
        dragged = true;
        break;
    }
    assert!(dragged, "no shelf row started a drag");
    assert!(wait_for(&home.path().join("shelved.txt")), "the shelved file never arrived in the pane's folder");
    assert_eq!(fs::read(home.path().join("shelved.txt")).unwrap(), b"from afar");
}

#[gpui::test]
fn the_shelf_survives_a_restart(cx: &mut TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("remember.txt"), b"x").unwrap();
    let state = d.path().join("state/workspace.json");
    {
        let (view, vcx) = open(cx, d.path().to_path_buf(), Some(state.clone()));
        vcx.simulate_keystrokes("cmd-e");
        assert_eq!(shelf(&view, vcx).len(), 1);
        assert!(d.path().join("state/shelf.json").exists(), "saved as soon as it changed");
    }
    let (view, vcx) = open(cx, d.path().to_path_buf(), Some(state));
    assert_eq!(shelf(&view, vcx), [d.path().join("remember.txt")]);
}
