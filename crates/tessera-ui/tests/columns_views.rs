//! Choosing and resizing columns, and saved views, through the real window.
use gpui::{point, px, Entity, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Point, TestAppContext, VisualTestContext};
use std::{fs, path::Path};
use tessera_ui::WorkspaceView;

fn open<'a>(cx: &'a mut TestAppContext, dir: &Path, state: &Path) -> (Entity<WorkspaceView>, &'a mut VisualTestContext) {
    let (dir, state) = (dir.to_path_buf(), state.to_path_buf());
    let (view, vcx) = cx.add_window_view(move |_, cx| WorkspaceView::new(dir.clone(), Some(state.clone()), false, cx));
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

fn pt(x: f32, y: f32) -> Point<gpui::Pixels> {
    point(px(x), px(y))
}

fn mouse(vcx: &mut VisualTestContext, p: Point<gpui::Pixels>, button: MouseButton) {
    vcx.simulate_mouse_move(p, None, Modifiers::default());
    vcx.simulate_event(MouseDownEvent { button, position: p, modifiers: Modifiers::default(), click_count: 1, first_mouse: false });
    vcx.simulate_event(MouseUpEvent { button, position: p, modifiers: Modifiers::default(), click_count: 1 });
    redraw(vcx);
}

fn palette(vcx: &mut VisualTestContext, text: &str) {
    vcx.simulate_keystrokes("cmd-shift-p");
    vcx.simulate_input(text);
    vcx.simulate_keystrokes("enter");
}

fn folder() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for (n, body) in [("a.txt", "x"), ("b.txt", "yy"), ("c.pdf", "zzz"), ("d.jpg", "w")] {
        fs::write(d.path().join(n), body).unwrap();
    }
    fs::create_dir(d.path().join("sub")).unwrap();
    d
}

#[gpui::test]
fn the_header_menu_chooses_columns_and_it_is_saved(cx: &mut TestAppContext) {
    let d = folder();
    let cfg = tempfile::tempdir().unwrap();
    let state = cfg.path().join("w.json");
    {
        let (view, vcx) = open(cx, d.path(), &state);
        assert_eq!(view.read_with(vcx, |v, _| v.shown_columns()), ["modified", "kind", "size"]);
        // Right-click along the list header until the column menu opens.
        let mut labels = None;
        'scan: for y in (30..52).step_by(3) {
            for x in (300..700).step_by(40) {
                mouse(vcx, pt(x as f32, y as f32), MouseButton::Right);
                if let Some(l) = view.read_with(vcx, |v, _| v.menu_labels()) {
                    if l.iter().any(|s| s.contains("Permissions")) {
                        labels = Some((l, x as f32, y as f32));
                        break 'scan;
                    }
                    vcx.simulate_keystrokes("escape"); // the path bar's or a row's menu: keep looking
                }
            }
        }
        let (labels, mx, my) = labels.expect("right-clicking the header opens the column menu");
        for want in ["Modified", "Created", "Accessed", "Kind", "Size", "Extension", "Permissions", "Tags", "Path"] {
            assert!(labels.iter().any(|l| l.contains(want)), "{want} missing from {labels:?}");
        }
        assert!(labels.iter().any(|l| l.contains("Reset")), "{labels:?}");
        assert!(labels.iter().find(|l| l.contains("Modified")).unwrap().contains('✓'), "shown ones are ticked");
        // Choose Permissions (a column that was off).
        let n = labels.iter().position(|l| l.contains("Permissions")).unwrap();
        mouse(vcx, pt(mx + 20., my + 4. + n as f32 * 26. + 13.), MouseButton::Left);
        assert_eq!(view.read_with(vcx, |v, _| v.shown_columns()), ["modified", "kind", "size", "permissions"]);
    }
    assert!(fs::read_to_string(cfg.path().join("config.json")).unwrap().contains("\"permissions\""));
    let (view, vcx) = open(cx, d.path(), &state);
    assert_eq!(view.read_with(vcx, |v, _| v.shown_columns()).len(), 4, "still chosen after a restart");
    palette(vcx, "reset columns");
    assert_eq!(view.read_with(vcx, |v, _| v.shown_columns()), ["modified", "kind", "size"]);
}

#[gpui::test]
fn dragging_a_column_border_resizes_it_and_the_width_is_saved(cx: &mut TestAppContext) {
    let d = folder();
    let cfg = tempfile::tempdir().unwrap();
    let state = cfg.path().join("w.json");
    let widened;
    {
        let (view, vcx) = open(cx, d.path(), &state);
        assert_eq!(view.read_with(vcx, |v, _| v.column_width("size")), 80.0);
        // The grip sits on the left edge of each column: press somewhere on the header, drag
        // left, and see which scan position grabbed Size's border.
        let mut got = None;
        'scan: for y in (30..46).step_by(4) {
            for x in (1700..1900).step_by(2) {
                let (px0, py) = (x as f32, y as f32);
                vcx.simulate_mouse_move(pt(px0, py), None, Modifiers::default());
                vcx.simulate_event(MouseDownEvent { button: MouseButton::Left, position: pt(px0, py), modifiers: Modifiers::default(), click_count: 1, first_mouse: false });
                vcx.simulate_mouse_move(pt(px0 - 60., py), Some(MouseButton::Left), Modifiers::default());
                redraw(vcx);
                vcx.simulate_event(MouseUpEvent { button: MouseButton::Left, position: pt(px0 - 60., py), modifiers: Modifiers::default(), click_count: 1 });
                redraw(vcx);
                let w = view.read_with(vcx, |v, _| (v.column_width("size"), v.column_width("kind"), v.column_width("modified")));
                if w.0 != 80.0 || w.1 != 100.0 || w.2 != 150.0 {
                    got = Some(w);
                    break 'scan;
                }
            }
        }
        let w = got.expect("some press on the header grabbed a column border");
        assert!(w.0 > 80.0 || w.1 > 100.0 || w.2 > 150.0, "dragging left widens the column: {w:?}");
        widened = w;
    }
    let (view, vcx) = open(cx, d.path(), &state);
    let w = view.read_with(vcx, |v, _| (v.column_width("size"), v.column_width("kind"), v.column_width("modified")));
    assert_eq!(w, widened, "the dragged width survives a restart");
    assert!(fs::read_to_string(cfg.path().join("config.json")).unwrap().contains("column_widths"));
}

#[gpui::test]
fn a_saved_view_filters_the_folder_is_listed_in_the_sidebar_and_survives_a_restart(cx: &mut TestAppContext) {
    let d = folder();
    let cfg = tempfile::tempdir().unwrap();
    let state = cfg.path().join("w.json");
    {
        let (view, vcx) = open(cx, d.path(), &state);
        assert_eq!(view.read_with(vcx, |v, _| v.visible_names()).len(), 5);
        palette(vcx, "new saved view");
        vcx.simulate_input("Texts: ext is txt");
        vcx.simulate_keystrokes("enter");
        assert_eq!(view.read_with(vcx, |v, _| v.visible_names()), ["a.txt", "b.txt"], "applied at once");
        assert_eq!(view.read_with(vcx, |v, _| v.focused_view()).as_deref(), Some("Texts"));
        assert_eq!(view.read_with(vcx, |v, _| v.saved_views()), ["Texts"]);
        palette(vcx, "clear saved view");
        assert_eq!(view.read_with(vcx, |v, _| v.visible_names()).len(), 5, "clearing brings everything back");
        assert!(view.read_with(vcx, |v, _| v.focused_view()).is_none());
    }
    assert!(fs::read_to_string(cfg.path().join("config.json")).unwrap().contains("ext is txt"));
    let (view, vcx) = open(cx, d.path(), &state);
    assert_eq!(view.read_with(vcx, |v, _| v.saved_views()), ["Texts"], "still saved after a restart");
}

#[gpui::test]
fn a_mistyped_view_is_refused_with_the_reason_and_nothing_is_saved(cx: &mut TestAppContext) {
    let d = folder();
    let cfg = tempfile::tempdir().unwrap();
    let (view, vcx) = open(cx, d.path(), &cfg.path().join("w.json"));
    for (typed, needle) in [("no colon here", "Name: rules"), ("Bad: colour is red", "unknown field"), (": ext is txt", "needs a name")] {
        palette(vcx, "new saved view");
        vcx.simulate_input(typed);
        vcx.simulate_keystrokes("enter");
        let n = view.read_with(vcx, |v, _| v.notice()).unwrap_or_default();
        assert!(n.contains(needle), "'{typed}' gave '{n}'");
    }
    assert!(view.read_with(vcx, |v, _| v.saved_views()).is_empty());
}

#[gpui::test]
fn a_view_with_an_age_or_size_rule_applies_to_real_files(cx: &mut TestAppContext) {
    let d = folder();
    fs::write(d.path().join("big.bin"), vec![0u8; 5000]).unwrap();
    let cfg = tempfile::tempdir().unwrap();
    let (view, vcx) = open(cx, d.path(), &cfg.path().join("w.json"));
    palette(vcx, "new saved view");
    vcx.simulate_input("Big: size > 4kb");
    vcx.simulate_keystrokes("enter");
    assert_eq!(view.read_with(vcx, |v, _| v.visible_names()), ["big.bin"]);
    palette(vcx, "clear saved view");
    palette(vcx, "new saved view");
    vcx.simulate_input("Fresh: modified within 1d AND kind is file");
    vcx.simulate_keystrokes("enter");
    assert_eq!(view.read_with(vcx, |v, _| v.visible_names()).len(), 5, "just-made files are within a day; the folder is not a file");
}
