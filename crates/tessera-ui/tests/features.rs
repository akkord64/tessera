//! The config file, folders opened in place, New File, size of a selection, the name-collision
//! dialog, the jobs panel, the pane-count switcher and sidebar categories, through the real window.
use gpui::{point, px, Entity, ExternalPaths, FileDropEvent, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Point, TestAppContext, VisualTestContext};
use std::{fs, path::Path, time::Duration};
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

fn click(vcx: &mut VisualTestContext, p: Point<gpui::Pixels>) {
    vcx.simulate_mouse_move(p, None, Modifiers::default());
    vcx.simulate_event(MouseDownEvent { button: MouseButton::Left, position: p, modifiers: Modifiers::default(), click_count: 1, first_mouse: false });
    vcx.simulate_event(MouseUpEvent { button: MouseButton::Left, position: p, modifiers: Modifiers::default(), click_count: 1 });
    redraw(vcx);
}

fn palette(vcx: &mut VisualTestContext, text: &str) {
    vcx.simulate_keystrokes("cmd-shift-p");
    vcx.simulate_input(text);
    vcx.simulate_keystrokes("enter");
}

fn cursor_on(view: &Entity<WorkspaceView>, vcx: &mut VisualTestContext, name: &str) {
    for _ in 0..40 {
        if view.read_with(vcx, |v, _| v.focused_location().1.as_deref() == Some(name)) {
            return;
        }
        vcx.simulate_keystrokes("down");
    }
    panic!("could not put the cursor on {name}");
}

fn wait_until(vcx: &mut VisualTestContext, what: &str, mut f: impl FnMut(&mut VisualTestContext) -> bool) {
    for _ in 0..300 {
        redraw(vcx);
        if f(vcx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}");
}

fn folder() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir(d.path().join("sub")).unwrap();
    fs::write(d.path().join("sub/inside.txt"), b"1234567").unwrap();
    fs::write(d.path().join("a.txt"), b"old").unwrap();
    d
}

// ---------------------------------------------------------------- config file

#[gpui::test]
fn every_setting_lands_in_one_config_file_and_comes_back(cx: &mut TestAppContext) {
    let d = folder();
    let cfg = tempfile::tempdir().unwrap();
    let state = cfg.path().join("w.json");
    {
        let (view, vcx) = open(cx, d.path(), &state);
        assert!(cfg.path().join("config.json").exists(), "written on first run so it can be found and edited");
        vcx.simulate_keystrokes("cmd-alt-shift-t"); // theme
        vcx.simulate_keystrokes("cmd-shift-."); // hidden files
        palette(vcx, "archive browsing");
        palette(vcx, "transparency");
        palette(vcx, "corner");
        assert!(view.read_with(vcx, |v, _| v.show_hidden_setting()));
        vcx.simulate_keystrokes("cmd-alt-shift-k"); // keymap, last: it changes the other chords
    }
    let text = fs::read_to_string(cfg.path().join("config.json")).unwrap();
    for want in ["\"theme\": \"Dark\"", "\"keymap\": \"Windows\"", "\"show_hidden\": true", "\"archive_browsing\": \"listing\"", "\"window_opacity\": 1.0", "\"corner_radius\": 12.0"] {
        assert!(text.contains(want), "{want} missing from\n{text}");
    }
    assert!(!cfg.path().join("theme.txt").exists() && !cfg.path().join("keymap.txt").exists(), "no more one-file-per-setting");
    let (view, vcx) = open(cx, d.path(), &state);
    assert_eq!(view.read_with(vcx, |v, _| v.theme_label()), "Dark");
    assert_eq!(view.read_with(vcx, |v, _| v.keymap_label()), "Windows");
    assert!(view.read_with(vcx, |v, _| v.archive_list_only()));
    assert_eq!(view.read_with(vcx, |v, _| v.look()), (1.0, 12.0));
}

#[gpui::test]
fn the_older_files_are_imported_the_first_time(cx: &mut TestAppContext) {
    let d = folder();
    let cfg = tempfile::tempdir().unwrap();
    fs::write(cfg.path().join("theme.txt"), "Light").unwrap();
    fs::write(cfg.path().join("keymap.txt"), "Vim").unwrap();
    let (view, vcx) = open(cx, d.path(), &cfg.path().join("w.json"));
    assert_eq!(view.read_with(vcx, |v, _| (v.theme_label(), v.keymap_label())), ("Light".to_string(), "Vim"));
    assert!(fs::read_to_string(cfg.path().join("config.json")).unwrap().contains("\"keymap\": \"Vim\""));
}

#[gpui::test]
fn a_hand_edit_is_applied_by_reload_and_a_broken_file_is_never_overwritten(cx: &mut TestAppContext) {
    let d = folder();
    let cfg = tempfile::tempdir().unwrap();
    let (view, vcx) = open(cx, d.path(), &cfg.path().join("w.json"));
    fs::write(cfg.path().join("config.json"), br#"{"theme":"Light","show_hidden":true,"window_opacity":0.7}"#).unwrap();
    palette(vcx, "reload config");
    assert_eq!(view.read_with(vcx, |v, _| v.theme_label()), "Light");
    assert!(view.read_with(vcx, |v, _| v.show_hidden_setting()));
    assert_eq!(view.read_with(vcx, |v, _| v.look().0), 0.7);

    // A typo: reload says so, keeps what is running, and later saves do not overwrite the file.
    fs::write(cfg.path().join("config.json"), b"{\"theme\": ").unwrap();
    palette(vcx, "reload config");
    assert!(view.read_with(vcx, |v, _| v.notice()).unwrap().contains("not reloaded"));
    vcx.simulate_keystrokes("cmd-alt-shift-t");
    assert_eq!(fs::read(cfg.path().join("config.json")).unwrap(), b"{\"theme\": ", "the broken file was left for the user to fix");
}

#[gpui::test]
fn a_broken_config_at_launch_is_reported_and_left_alone(cx: &mut TestAppContext) {
    let d = folder();
    let cfg = tempfile::tempdir().unwrap();
    fs::write(cfg.path().join("config.json"), b"not json").unwrap();
    let (view, vcx) = open(cx, d.path(), &cfg.path().join("w.json"));
    assert!(view.read_with(vcx, |v, _| v.notice()).unwrap().contains("Config not loaded"));
    vcx.simulate_keystrokes("cmd-shift-.");
    assert_eq!(fs::read(cfg.path().join("config.json")).unwrap(), b"not json");
}

// ------------------------------------------------- folders in place, new file

#[gpui::test]
fn a_folder_opens_in_place_and_new_file_goes_inside_it(cx: &mut TestAppContext) {
    let d = folder();
    let cfg = tempfile::tempdir().unwrap();
    let (view, vcx) = open(cx, d.path(), &cfg.path().join("w.json"));
    cursor_on(&view, vcx, "sub");
    vcx.simulate_keystrokes("cmd-alt-right");
    assert!(view.read_with(vcx, |v, _| v.visible_names()).contains(&"inside.txt".to_string()), "children show under the folder");
    assert_eq!(view.read_with(vcx, |v, _| v.focused_location().1).as_deref(), Some("sub"), "the cursor stays on the folder");

    vcx.simulate_keystrokes("cmd-n");
    assert_eq!(view.read_with(vcx, |v, _| v.prompt_text()).as_deref(), Some("untitled.txt"), "asks for a name");
    for _ in 0.."untitled.txt".len() {
        vcx.simulate_keystrokes("backspace");
    }
    vcx.simulate_input("notes.md");
    vcx.simulate_keystrokes("enter");
    assert!(d.path().join("sub/notes.md").exists(), "created in the open folder");
    assert!(!d.path().join("notes.md").exists());

    vcx.simulate_keystrokes("cmd-alt-right"); // close it again
    assert!(!view.read_with(vcx, |v, _| v.visible_names()).contains(&"inside.txt".to_string()));
    // With the folder closed, a new file goes in the pane's own folder, and a clash is refused.
    vcx.simulate_keystrokes("cmd-n");
    for _ in 0.."untitled.txt".len() {
        vcx.simulate_keystrokes("backspace");
    }
    vcx.simulate_input("a.txt");
    vcx.simulate_keystrokes("enter");
    assert_eq!(fs::read(d.path().join("a.txt")).unwrap(), b"old", "an existing file is never overwritten");
    assert!(view.read_with(vcx, |v, _| v.notice()).unwrap().contains("already exists"));
}

#[gpui::test]
fn the_disclosure_arrow_opens_a_folder_with_a_click(cx: &mut TestAppContext) {
    let d = folder();
    let cfg = tempfile::tempdir().unwrap();
    let (view, vcx) = open(cx, d.path(), &cfg.path().join("w.json"));
    let mut opened = false;
    'scan: for y in (78..130).step_by(3) {
        for x in (196..260).step_by(2) {
            click(vcx, pt(x as f32, y as f32));
            if view.read_with(vcx, |v, _| v.visible_names()).contains(&"inside.txt".to_string()) {
                opened = true;
                break 'scan;
            }
        }
    }
    assert!(opened, "clicking the arrow beside a folder shows its items");
}

// ------------------------------------------------------------------ sizes

#[gpui::test]
fn cmd_shift_s_sizes_the_selection_and_shows_it_in_the_size_column(cx: &mut TestAppContext) {
    let d = folder();
    fs::write(d.path().join("sub/more.bin"), vec![0u8; 1000]).unwrap();
    let cfg = tempfile::tempdir().unwrap();
    let (view, vcx) = open(cx, d.path(), &cfg.path().join("w.json"));
    cursor_on(&view, vcx, "sub");
    vcx.simulate_keystrokes("cmd-shift-s");
    wait_until(vcx, "the folder size", |vcx| view.read_with(vcx, |v, _| v.folder_size(&d.path().join("sub"))).is_some());
    assert_eq!(view.read_with(vcx, |v, _| v.folder_size(&d.path().join("sub"))), Some(1007), "7 + 1000 bytes inside");
    assert!(view.read_with(vcx, |v, _| v.notice()).unwrap().contains("in total"));
}

// ------------------------------------------------------ collision dialog

fn drop_onto_pane(vcx: &mut VisualTestContext, file: &Path) {
    let here = pt(500., 300.);
    vcx.simulate_event(FileDropEvent::Entered { position: here, paths: ExternalPaths([file.to_path_buf()].into_iter().collect()) });
    vcx.simulate_event(FileDropEvent::Submit { position: here });
    redraw(vcx);
}

fn collide(cx: &mut TestAppContext, keys: &str) -> (tempfile::TempDir, tempfile::TempDir) {
    let target = folder(); // has a.txt = "old"
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("a.txt"), b"NEW CONTENT").unwrap();
    let cfg = tempfile::tempdir().unwrap();
    let (view, vcx) = open(cx, target.path(), &cfg.path().join("w.json"));
    drop_onto_pane(vcx, &outside.path().join("a.txt"));
    assert!(view.read_with(vcx, |v, _| v.collision_active()), "the clash stops and asks");
    assert_eq!(fs::read(target.path().join("a.txt")).unwrap(), b"old", "nothing happens before the answer");
    vcx.simulate_keystrokes(keys);
    std::thread::sleep(Duration::from_millis(300));
    redraw(vcx);
    assert!(!view.read_with(vcx, |v, _| v.collision_active()), "answered");
    (target, outside)
}

#[gpui::test]
fn overwrite_replaces_the_existing_file(cx: &mut TestAppContext) {
    let (t, _o) = collide(cx, "o");
    assert_eq!(fs::read(t.path().join("a.txt")).unwrap(), b"NEW CONTENT");
}

#[gpui::test]
fn skip_leaves_everything_as_it_was(cx: &mut TestAppContext) {
    let (t, o) = collide(cx, "s");
    assert_eq!(fs::read(t.path().join("a.txt")).unwrap(), b"old");
    assert!(o.path().join("a.txt").exists(), "a skipped move leaves the source alone");
}

#[gpui::test]
fn keep_both_keeps_the_old_file_and_adds_the_new_one_under_another_name(cx: &mut TestAppContext) {
    let (t, _o) = collide(cx, "k");
    assert_eq!(fs::read(t.path().join("a.txt")).unwrap(), b"old");
    let others: Vec<_> = fs::read_dir(t.path()).unwrap().flatten().filter(|e| e.file_name() != "a.txt" && e.file_name() != "sub").collect();
    assert_eq!(others.len(), 1, "one extra file");
    assert_eq!(fs::read(others[0].path()).unwrap(), b"NEW CONTENT");
}

#[gpui::test]
fn abort_cancels_the_whole_transfer(cx: &mut TestAppContext) {
    let (t, o) = collide(cx, "escape");
    assert_eq!(fs::read(t.path().join("a.txt")).unwrap(), b"old");
    assert!(o.path().join("a.txt").exists());
}

#[gpui::test]
fn apply_to_all_answers_every_clash_at_once(cx: &mut TestAppContext) {
    let target = folder();
    fs::write(target.path().join("b.txt"), b"old-b").unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("a.txt"), b"NEW-A").unwrap();
    fs::write(outside.path().join("b.txt"), b"NEW-B").unwrap();
    let cfg = tempfile::tempdir().unwrap();
    let (view, vcx) = open(cx, target.path(), &cfg.path().join("w.json"));
    let here = pt(500., 300.);
    let paths = ExternalPaths([outside.path().join("a.txt"), outside.path().join("b.txt")].into_iter().collect());
    vcx.simulate_event(FileDropEvent::Entered { position: here, paths });
    vcx.simulate_event(FileDropEvent::Submit { position: here });
    redraw(vcx);
    assert!(view.read_with(vcx, |v, _| v.collision_active()));
    vcx.simulate_keystrokes("a o"); // apply to all, overwrite
    std::thread::sleep(Duration::from_millis(300));
    redraw(vcx);
    assert!(!view.read_with(vcx, |v, _| v.collision_active()), "one answer settled both");
    assert_eq!(fs::read(target.path().join("a.txt")).unwrap(), b"NEW-A");
    assert_eq!(fs::read(target.path().join("b.txt")).unwrap(), b"NEW-B");
}

#[gpui::test]
fn no_clash_means_no_dialog(cx: &mut TestAppContext) {
    let target = folder();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("fresh.txt"), b"x").unwrap();
    let cfg = tempfile::tempdir().unwrap();
    let (view, vcx) = open(cx, target.path(), &cfg.path().join("w.json"));
    drop_onto_pane(vcx, &outside.path().join("fresh.txt"));
    assert!(!view.read_with(vcx, |v, _| v.collision_active()));
    for _ in 0..100 {
        if target.path().join("fresh.txt").exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the file never arrived");
}

// -------------------------------------------------- jobs, switcher, categories

#[gpui::test]
fn the_pane_count_switcher_and_the_jobs_button_work(cx: &mut TestAppContext) {
    let d = folder();
    let cfg = tempfile::tempdir().unwrap();
    let (view, vcx) = open(cx, d.path(), &cfg.path().join("w.json"));
    assert_eq!(view.read_with(vcx, |v, _| v.pane_count()), 1);
    // Click along the footer (the bottom 26 px) until the pane count reaches three.
    let mut three = false;
    'scan: for y in [1067., 1063., 1071.] {
        for x in (1500..1920).step_by(3) {
            click(vcx, pt(x as f32, y));
            if view.read_with(vcx, |v, _| v.pane_count()) == 3 {
                three = true;
                break 'scan;
            }
        }
    }
    assert!(three, "the footer's 3 button gives three panes");
    // The keyboard shortcut toggles the jobs panel.
    let was = view.read_with(vcx, |v, _| v.jobs_visible());
    vcx.simulate_keystrokes("cmd-alt-j");
    assert_ne!(view.read_with(vcx, |v, _| v.jobs_visible()), was);
    vcx.simulate_keystrokes("cmd-alt-j");
    assert_eq!(view.read_with(vcx, |v, _| v.jobs_visible()), was);
}

#[gpui::test]
fn folders_can_be_filed_under_named_sidebar_categories_and_it_is_saved(cx: &mut TestAppContext) {
    let d = folder();
    let cfg = tempfile::tempdir().unwrap();
    {
        let (view, vcx) = open(cx, d.path(), &cfg.path().join("w.json"));
        cursor_on(&view, vcx, "sub");
        palette(vcx, "sidebar category");
        assert!(view.read_with(vcx, |v, _| v.prompt_text()).is_some(), "asks for a category name");
        vcx.simulate_input("Clients");
        vcx.simulate_keystrokes("enter");
        assert_eq!(view.read_with(vcx, |v, _| v.category_list()), [("Clients".to_string(), vec![d.path().join("sub")])]);
    }
    let (view, vcx) = open(cx, d.path(), &cfg.path().join("w.json"));
    assert_eq!(view.read_with(vcx, |v, _| v.category_list()).len(), 1, "still there after a restart");
}
