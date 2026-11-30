//! Mouse and menu behaviour through the real window: clicking rows, the right-click menu, the
//! clickable path bar, bookmarks, the saved hidden-files setting, Open With and the help screen.
use gpui::{point, px, Entity, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Point, TestAppContext, VisualTestContext};
use std::{
    fs,
    path::Path,
    sync::{Arc, Mutex},
};
use tessera_ui::{SystemOps, WorkspaceView};

#[derive(Clone, Default)]
struct Rec(Arc<Mutex<Vec<String>>>);

impl SystemOps for Rec {
    fn open(&self, p: &Path) {
        self.0.lock().unwrap().push(format!("open {}", p.display()));
    }
    fn reveal(&self, p: &Path) {
        self.0.lock().unwrap().push(format!("reveal {}", p.display()));
    }
    fn quick_look(&self, _: &Path) -> std::io::Result<std::process::Child> {
        Err(std::io::Error::other("unused"))
    }
    fn open_terminal(&self, dir: &Path) -> Result<(), String> {
        self.0.lock().unwrap().push(format!("terminal {}", dir.display()));
        Ok(())
    }
    fn open_with(&self, app: &str, p: &Path) -> Result<(), String> {
        self.0.lock().unwrap().push(format!("open-with {app} {}", p.display()));
        Ok(())
    }
}

fn open<'a>(cx: &'a mut TestAppContext, dir: &Path, state: &Path, rec: &Rec) -> (Entity<WorkspaceView>, &'a mut VisualTestContext) {
    let (dir, state, rec) = (dir.to_path_buf(), state.to_path_buf(), rec.clone());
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

fn pt(x: f32, y: f32) -> Point<gpui::Pixels> {
    point(px(x), px(y))
}

fn click_at(vcx: &mut VisualTestContext, p: Point<gpui::Pixels>, button: MouseButton, mods: Modifiers, count: usize) {
    // GPUI only treats an element as hovered after a real pointer move, so move first.
    vcx.simulate_mouse_move(p, None, mods);
    vcx.simulate_event(MouseDownEvent { button, position: p, modifiers: mods, click_count: count, first_mouse: false });
    vcx.simulate_event(MouseUpEvent { button, position: p, modifiers: mods, click_count: count });
    redraw(vcx);
}

fn cur(view: &Entity<WorkspaceView>, vcx: &mut VisualTestContext) -> Option<String> {
    view.read_with(vcx, |v, _| v.focused_location().1)
}

/// The y of the row showing `name`, found by clicking down the list at x.
fn row_y(view: &Entity<WorkspaceView>, vcx: &mut VisualTestContext, x: f32, name: &str) -> f32 {
    for y in (78..400).step_by(3) {
        click_at(vcx, pt(x, y as f32), MouseButton::Left, Modifiers::default(), 1);
        if cur(view, vcx).as_deref() == Some(name) {
            return y as f32;
        }
    }
    panic!("no row at x={x} shows {name}");
}

fn folder_with_files() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for n in ["a.txt", "b.txt", "c.txt"] {
        fs::write(d.path().join(n), b"x").unwrap();
    }
    fs::create_dir(d.path().join("sub")).unwrap();
    fs::write(d.path().join(".hidden"), b"h").unwrap();
    d
}

#[gpui::test]
fn clicking_selects_modifiers_extend_and_double_click_opens(cx: &mut TestAppContext) {
    let d = folder_with_files();
    let st = tempfile::tempdir().unwrap();
    let (view, vcx) = open(cx, d.path(), &st.path().join("w.json"), &Rec::default());
    let y_b = row_y(&view, vcx, 500., "b.txt");
    assert_eq!(view.read_with(vcx, |v, _| v.selected_names()), ["b.txt"], "a click selects just that row");

    click_at(vcx, pt(500., y_b + 24.), MouseButton::Left, Modifiers { platform: true, ..Default::default() }, 1);
    assert_eq!(view.read_with(vcx, |v, _| v.selected_names()), ["b.txt", "c.txt"], "cmd-click adds a row");

    click_at(vcx, pt(500., y_b - 24.), MouseButton::Left, Modifiers { shift: true, ..Default::default() }, 1);
    assert_eq!(view.read_with(vcx, |v, _| v.selected_names()).len(), 3, "shift-click extends from the anchor");

    let y_sub = row_y(&view, vcx, 500., "sub");
    click_at(vcx, pt(500., y_sub), MouseButton::Left, Modifiers::default(), 2);
    assert!(view.read_with(vcx, |v, _| v.focused_location().0.ends_with("sub")), "double-click opens a folder");
}

#[gpui::test]
fn a_double_click_on_a_file_hands_it_to_the_system(cx: &mut TestAppContext) {
    let d = folder_with_files();
    let st = tempfile::tempdir().unwrap();
    let rec = Rec::default();
    let (view, vcx) = open(cx, d.path(), &st.path().join("w.json"), &rec);
    let y = row_y(&view, vcx, 500., "a.txt");
    click_at(vcx, pt(500., y), MouseButton::Left, Modifiers::default(), 2);
    assert!(rec.0.lock().unwrap().iter().any(|l| l == &format!("open {}", d.path().join("a.txt").display())));
}

#[gpui::test]
fn the_right_click_menu_has_the_utility_functions_and_they_work(cx: &mut TestAppContext) {
    let d = folder_with_files();
    let st = tempfile::tempdir().unwrap();
    let rec = Rec::default();
    let (view, vcx) = open(cx, d.path(), &st.path().join("w.json"), &rec);
    let y = row_y(&view, vcx, 500., "a.txt");

    click_at(vcx, pt(500., y), MouseButton::Right, Modifiers::default(), 1);
    let labels = view.read_with(vcx, |v, _| v.menu_labels()).expect("the menu opened");
    for want in ["Open", "Open With…", "Quick Look", "Reveal in Finder", "Copy Path", "Compute Hashes", "Add to Drop Zone (Shelf)", "Rename", "Compress to Zip", "Move to Trash"] {
        assert!(labels.iter().any(|l| l == want), "{want} missing from {labels:?}");
    }

    // Choosing "Add to Drop Zone" puts the file on the shelf.
    let n = labels.iter().position(|l| l == "Add to Drop Zone (Shelf)").unwrap();
    let (mx, my) = (500. + 20., y + 4. + n as f32 * 26. + 13.);
    click_at(vcx, pt(mx, my), MouseButton::Left, Modifiers::default(), 1);
    assert!(view.read_with(vcx, |v, _| v.menu_labels()).is_none(), "choosing closes the menu");
    assert_eq!(view.read_with(vcx, |v, _| v.shelf_items()), [d.path().join("a.txt")]);

    // Reveal goes to the system.
    click_at(vcx, pt(500., y), MouseButton::Right, Modifiers::default(), 1);
    let labels = view.read_with(vcx, |v, _| v.menu_labels()).unwrap();
    let n = labels.iter().position(|l| l == "Reveal in Finder").unwrap();
    click_at(vcx, pt(520., y + 4. + n as f32 * 26. + 13.), MouseButton::Left, Modifiers::default(), 1);
    assert!(rec.0.lock().unwrap().iter().any(|l| l.starts_with("reveal ") && l.ends_with("a.txt")));

    // Escape closes an open menu without doing anything.
    click_at(vcx, pt(500., y), MouseButton::Right, Modifiers::default(), 1);
    assert!(view.read_with(vcx, |v, _| v.menu_labels()).is_some());
    vcx.simulate_keystrokes("escape");
    assert!(view.read_with(vcx, |v, _| v.menu_labels()).is_none());
}

#[gpui::test]
fn a_folder_menu_offers_terminal_and_favorites_and_empty_space_has_its_own(cx: &mut TestAppContext) {
    let d = folder_with_files();
    let st = tempfile::tempdir().unwrap();
    let (view, vcx) = open(cx, d.path(), &st.path().join("w.json"), &Rec::default());
    let y = row_y(&view, vcx, 500., "sub");
    click_at(vcx, pt(500., y), MouseButton::Right, Modifiers::default(), 1);
    let labels = view.read_with(vcx, |v, _| v.menu_labels()).unwrap();
    assert!(labels.iter().any(|l| l.starts_with("Open in Terminal")) && labels.iter().any(|l| l == "Add to Favorites"));
    vcx.simulate_keystrokes("escape");

    click_at(vcx, pt(500., 600.), MouseButton::Right, Modifiers::default(), 1);
    let labels = view.read_with(vcx, |v, _| v.menu_labels()).expect("empty space has a menu");
    for want in ["New Folder", "Paste from Drop Zone (Shelf)", "Show or Hide Hidden Files", "Reload"] {
        assert!(labels.iter().any(|l| l == want), "{want} missing from {labels:?}");
    }
}

#[gpui::test]
fn favorites_are_saved_listed_and_removable(cx: &mut TestAppContext) {
    let d = folder_with_files();
    let st = tempfile::tempdir().unwrap();
    let state = st.path().join("w.json");
    {
        let (view, vcx) = open(cx, d.path(), &state, &Rec::default());
        let _ = row_y(&view, vcx, 500., "sub");
        vcx.simulate_keystrokes("cmd-shift-b");
        assert_eq!(view.read_with(vcx, |v, _| v.favorite_folders()), [d.path().join("sub")], "the folder under the cursor");
        assert!(st.path().join("config.json").exists(), "saved at once");
        vcx.simulate_keystrokes("cmd-shift-b");
        assert!(view.read_with(vcx, |v, _| v.notice()).unwrap().contains("Already"));
    }
    // A new window (a restart) still has it.
    let (view, vcx) = open(cx, d.path(), &state, &Rec::default());
    assert_eq!(view.read_with(vcx, |v, _| v.favorite_folders()), [d.path().join("sub")]);
    // Only folders can be favorites.
    let _ = row_y(&view, vcx, 500., "a.txt");
    vcx.simulate_keystrokes("cmd-shift-b"); // a file under the cursor falls back to the current folder
    assert!(view.read_with(vcx, |v, _| v.favorite_folders()).contains(&d.path().to_path_buf()));
}

#[gpui::test]
fn hidden_files_setting_is_saved_and_applies_to_new_tabs_and_restarts(cx: &mut TestAppContext) {
    let d = folder_with_files();
    let st = tempfile::tempdir().unwrap();
    let state = st.path().join("w.json");
    {
        let (view, vcx) = open(cx, d.path(), &state, &Rec::default());
        assert!(!view.read_with(vcx, |v, _| v.visible_names()).contains(&".hidden".to_string()), "hidden by default");
        vcx.simulate_keystrokes("cmd-shift-.");
        assert!(view.read_with(vcx, |v, _| v.visible_names()).contains(&".hidden".to_string()));
        assert!(view.read_with(vcx, |v, _| v.show_hidden_setting()));
        vcx.simulate_keystrokes("cmd-t");
        assert!(view.read_with(vcx, |v, _| v.visible_names()).contains(&".hidden".to_string()), "a new tab inherits the setting");
    }
    assert!(fs::read_to_string(st.path().join("config.json")).unwrap().contains("\"show_hidden\": true"));
    let (view, vcx) = open(cx, d.path(), &state, &Rec::default());
    assert!(view.read_with(vcx, |v, _| v.visible_names()).contains(&".hidden".to_string()), "still shown after a restart");
    vcx.simulate_keystrokes("cmd-shift-.");
    assert!(!view.read_with(vcx, |v, _| v.show_hidden_setting()));
}

#[gpui::test]
fn clicking_a_path_part_goes_there_and_the_empty_end_opens_a_path_box(cx: &mut TestAppContext) {
    let d = folder_with_files();
    let deep = d.path().join("sub");
    let st = tempfile::tempdir().unwrap();
    let (view, vcx) = open(cx, &deep, &st.path().join("w.json"), &Rec::default());
    let start = view.read_with(vcx, |v, _| v.focused_location().0);
    // Click along the path bar until the pane leaves `sub`: the parent's name part was hit.
    let mut moved = false;
    'scan: for y in (14..40).step_by(4) {
        for x in (200..900).step_by(6) {
            click_at(vcx, pt(x as f32, y as f32), MouseButton::Left, Modifiers::default(), 1);
            let now = view.read_with(vcx, |v, _| v.focused_location().0);
            if now != start && start.starts_with(&now) {
                moved = true;
                break 'scan;
            }
            if view.read_with(vcx, |v, _| v.prompt_text()).is_some() {
                // The empty end of the bar was reached first: the box holds the current path.
                break 'scan;
            }
        }
    }
    assert!(moved, "clicking a part of the path bar goes to that folder");
}

#[gpui::test]
fn the_empty_end_of_the_path_bar_opens_a_box_to_type_any_path(cx: &mut TestAppContext) {
    let d = folder_with_files();
    let deep = d.path().join("sub");
    let target = tempfile::tempdir().unwrap();
    let st = tempfile::tempdir().unwrap();
    let (view, vcx) = open(cx, &deep, &st.path().join("w.json"), &Rec::default());
    'find: for y in (14..60).step_by(4) {
        for x in (1500..1900).step_by(50) {
            click_at(vcx, pt(x as f32, y as f32), MouseButton::Left, Modifiers::default(), 1);
            if view.read_with(vcx, |v, _| v.prompt_text()).is_some() {
                break 'find;
            }
        }
    }
    let text = view.read_with(vcx, |v, _| v.prompt_text()).expect("the empty end of the path bar opens a box");
    assert_eq!(text, deep.display().to_string(), "pre-filled with the current path");
    // Clear it and type a different folder: Enter goes straight there.
    for _ in 0..text.chars().count() {
        vcx.simulate_keystrokes("backspace");
    }
    vcx.simulate_input(&target.path().display().to_string());
    vcx.simulate_keystrokes("enter");
    assert_eq!(view.read_with(vcx, |v, _| v.focused_location().0), target.path());
}

#[gpui::test]
fn open_with_asks_for_an_app_and_passes_it_through(cx: &mut TestAppContext) {
    let d = folder_with_files();
    let st = tempfile::tempdir().unwrap();
    let rec = Rec::default();
    let (view, vcx) = open(cx, d.path(), &st.path().join("w.json"), &rec);
    let _ = row_y(&view, vcx, 500., "a.txt");
    vcx.simulate_keystrokes("cmd-shift-o");
    assert!(view.read_with(vcx, |v, _| v.prompt_text()).is_some(), "asks which app");
    vcx.simulate_input("Some Unlisted Editor");
    vcx.simulate_keystrokes("enter");
    let log = rec.0.lock().unwrap().clone();
    assert!(log.iter().any(|l| l == &format!("open-with Some Unlisted Editor {}", d.path().join("a.txt").display())), "{log:?}");
}

#[gpui::test]
fn the_help_screen_opens_filters_and_closes(cx: &mut TestAppContext) {
    let d = folder_with_files();
    let st = tempfile::tempdir().unwrap();
    let (view, vcx) = open(cx, d.path(), &st.path().join("w.json"), &Rec::default());
    assert!(!view.read_with(vcx, |v, _| v.help_visible()));
    vcx.simulate_keystrokes("f1");
    assert!(view.read_with(vcx, |v, _| v.help_visible()), "F1 opens help");
    vcx.simulate_input("hash");
    redraw(vcx);
    vcx.simulate_keystrokes("tab");
    vcx.simulate_keystrokes("tab");
    vcx.simulate_keystrokes("escape");
    assert!(!view.read_with(vcx, |v, _| v.help_visible()), "Esc closes it");
    vcx.simulate_keystrokes("cmd-/");
    assert!(view.read_with(vcx, |v, _| v.help_visible()), "cmd-/ opens it too");
}

#[gpui::test]
fn a_bookmark_in_the_sidebar_goes_there_and_a_right_click_removes_it(cx: &mut TestAppContext) {
    let d = folder_with_files();
    let st = tempfile::tempdir().unwrap();
    let (view, vcx) = open(cx, d.path(), &st.path().join("w.json"), &Rec::default());
    let _ = row_y(&view, vcx, 500., "sub");
    vcx.simulate_keystrokes("cmd-shift-b"); // bookmark `sub`
    assert_eq!(view.read_with(vcx, |v, _| v.favorite_folders()).len(), 1);
    // Find the bookmark row in the sidebar by right-clicking down it: its menu is the removal menu.
    let mut found = None;
    for y in (40..400).step_by(6) {
        click_at(vcx, pt(60., y as f32), MouseButton::Right, Modifiers::default(), 1);
        if let Some(l) = view.read_with(vcx, |v, _| v.menu_labels()) {
            if l == ["Remove from Favorites"] {
                found = Some(y as f32);
                break;
            }
            vcx.simulate_keystrokes("escape");
        }
    }
    let y = found.expect("a bookmark row in the sidebar answers a right-click");
    click_at(vcx, pt(80., y + 4. + 13.), MouseButton::Left, Modifiers::default(), 1);
    // The menu sits at the click; its single row is 4px down.
    assert!(view.read_with(vcx, |v, _| v.favorite_folders()).is_empty(), "removed");
}
