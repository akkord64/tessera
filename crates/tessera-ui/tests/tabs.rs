//! Tab chips through the real window: clicking selects, dragging one onto another tab reorders,
//! dragging one onto another pane moves it. Real mouse events, no screen. Chip positions are
//! found by probing, so the test does not depend on exact layout numbers.
use gpui::{point, px, MouseButton, Pixels, Point, TestAppContext, VisualTestContext};
use std::fs;
use tessera_core::workspace::Workspace;
use tessera_ui::WorkspaceView;

fn pt(x: f32, y: f32) -> Point<Pixels> {
    point(px(x), px(y))
}

fn redraw(vcx: &mut VisualTestContext) {
    vcx.update(|window, app| {
        window.draw(app).clear(app);
    });
}

fn strips(view: &gpui::Entity<WorkspaceView>, vcx: &mut VisualTestContext) -> Vec<(Vec<String>, usize)> {
    view.read_with(vcx, |v, _| v.tab_strips())
}

/// Three tabs t0, t1, t2 in the left pane; with `two_panes`, a second pane on the right.
fn setup(
    cx: &mut TestAppContext,
    two_panes: bool,
) -> (tempfile::TempDir, gpui::Entity<WorkspaceView>, &mut VisualTestContext) {
    let d = tempfile::tempdir().unwrap();
    for n in ["t0", "t1", "t2"] {
        fs::create_dir(d.path().join(n)).unwrap();
    }
    let mut ws = Workspace::new(d.path().join("t0"));
    for n in ["t1", "t2"] {
        ws.apply("tab.new");
        ws.focused_mut().tab.go(d.path().join(n));
        ws.focused_mut().reload();
    }
    ws.apply("tab.prev");
    ws.apply("tab.prev"); // t0 active again
    if two_panes {
        ws.apply("pane.split_right");
        ws.apply("pane.focus_left");
    }
    let state = d.path().join("state/workspace.json");
    ws.save_to(&state).unwrap();
    let start = d.path().to_path_buf();
    let (view, vcx) = cx.add_window_view(move |_, cx| WorkspaceView::new(start.clone(), Some(state.clone()), true, cx));
    vcx.update(|window, app| {
        let h = view.read(app).focus_handle().clone();
        window.focus(&h, app);
        window.draw(app).clear(app);
    });
    (d, view, vcx)
}

/// Finds an x for each tab chip of the first pane by clicking along the strip.
fn chip_xs(view: &gpui::Entity<WorkspaceView>, vcx: &mut VisualTestContext, n: usize) -> Vec<f32> {
    let mut xs: Vec<Option<f32>> = vec![None; n];
    for x in (194..520).step_by(4) {
        vcx.simulate_click(pt(x as f32, 12.), Default::default());
        redraw(vcx);
        let active = strips(view, vcx)[0].1;
        xs[active].get_or_insert(x as f32);
    }
    xs.into_iter().map(|x| x.expect("every chip should be clickable")).collect()
}

#[gpui::test]
fn clicking_a_tab_chip_selects_that_tab(cx: &mut TestAppContext) {
    let (_d, view, vcx) = setup(cx, false);
    assert_eq!(strips(&view, vcx)[0], (vec!["t0".into(), "t1".into(), "t2".into()], 0));
    let xs = chip_xs(&view, vcx, 3);
    assert!(xs[0] < xs[1] && xs[1] < xs[2], "chips run left to right: {xs:?}");
    vcx.simulate_click(pt(xs[2], 12.), Default::default());
    redraw(vcx);
    assert_eq!(strips(&view, vcx)[0].1, 2);
}

#[gpui::test]
fn dragging_a_chip_onto_another_chip_reorders_the_tabs(cx: &mut TestAppContext) {
    let (_d, view, vcx) = setup(cx, false);
    let xs = chip_xs(&view, vcx, 3);
    // Drag t0 onto t2's chip.
    vcx.simulate_mouse_down(pt(xs[0], 12.), MouseButton::Left, Default::default());
    vcx.simulate_mouse_move(pt(xs[0] + 14., 14.), MouseButton::Left, Default::default());
    redraw(vcx);
    vcx.simulate_mouse_move(pt(xs[2], 12.), MouseButton::Left, Default::default());
    vcx.simulate_mouse_up(pt(xs[2], 12.), MouseButton::Left, Default::default());
    redraw(vcx);
    assert_eq!(strips(&view, vcx)[0].0, ["t1", "t2", "t0"], "t0 took t2's slot");
}

#[gpui::test]
fn dragging_a_chip_onto_another_pane_moves_the_tab_there(cx: &mut TestAppContext) {
    let (_d, view, vcx) = setup(cx, true);
    let size = vcx.update(|window, _| window.bounds().size);
    let xs = chip_xs(&view, vcx, 3);
    assert_eq!(strips(&view, vcx).len(), 2);
    // Drag the first chip into the middle of the right pane.
    vcx.simulate_mouse_down(pt(xs[0], 12.), MouseButton::Left, Default::default());
    vcx.simulate_mouse_move(pt(xs[0] + 14., 14.), MouseButton::Left, Default::default());
    redraw(vcx);
    let (rx, ry) = (f32::from(size.width) * 0.75, f32::from(size.height) * 0.5);
    vcx.simulate_mouse_move(pt(rx, ry), MouseButton::Left, Default::default());
    vcx.simulate_mouse_up(pt(rx, ry), MouseButton::Left, Default::default());
    redraw(vcx);
    let s = strips(&view, vcx);
    assert_eq!(s[0].0.len(), 2, "the left pane lost a tab: {s:?}");
    assert_eq!(s[1].0.len(), 2, "the right pane gained it beside its own: {s:?}");
    assert!(s[1].0.contains(&"t0".to_string()), "the dragged tab arrived: {s:?}");
}
