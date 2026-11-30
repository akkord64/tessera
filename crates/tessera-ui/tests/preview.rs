//! The preview panel through the real window: toggled by its key, follows the cursor, and every
//! kind of item (text, code, image, binary, folder, empty file, unreadable) lays out and draws
//! through GPUI without panicking. This checks behavior and the render path, not how it looks.
use gpui::{TestAppContext, VisualTestContext};
use std::{fs, path::PathBuf};
use tessera_ui::WorkspaceView;

fn open<'a>(
    cx: &'a mut TestAppContext,
    dir: PathBuf,
) -> (gpui::Entity<WorkspaceView>, &'a mut VisualTestContext) {
    let (view, vcx) = cx.add_window_view(move |_, cx| WorkspaceView::new(dir.clone(), None, false, cx));
    vcx.update(|window, app| {
        let handle = view.read(app).focus_handle().clone();
        window.focus(&handle, app);
        window.draw(app).clear(app);
    });
    (view, vcx)
}

fn redraw(vcx: &mut VisualTestContext) {
    vcx.update(|window, app| {
        window.draw(app).clear(app);
    });
}

#[gpui::test]
fn the_preview_key_toggles_the_panel_and_it_follows_the_cursor(cx: &mut TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.txt"), b"first").unwrap();
    fs::write(d.path().join("b.txt"), b"second").unwrap();
    let (view, vcx) = open(cx, d.path().to_path_buf());

    assert!(!view.read_with(vcx, |v, _| v.preview_visible()), "hidden by default");
    vcx.simulate_keystrokes("cmd-alt-p");
    redraw(vcx);
    assert!(view.read_with(vcx, |v, _| v.preview_visible()));
    assert_eq!(view.read_with(vcx, |v, _| v.previewed_path()), Some(d.path().join("a.txt")));

    vcx.simulate_keystrokes("down");
    redraw(vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.previewed_path()), Some(d.path().join("b.txt")), "the panel follows the cursor");

    vcx.simulate_keystrokes("cmd-alt-p");
    redraw(vcx);
    assert!(!view.read_with(vcx, |v, _| v.preview_visible()));
    assert_eq!(view.read_with(vcx, |v, _| v.previewed_path()), None, "hidden panels report nothing");
}

#[gpui::test]
fn every_kind_of_item_draws_without_panicking(cx: &mut TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir(d.path().join("0-folder")).unwrap();
    fs::write(d.path().join("0-folder/x"), b"x").unwrap();
    fs::write(d.path().join("1-code.rs"), "fn main() { let s = \"hi\"; } // done\n".repeat(30)).unwrap();
    fs::write(d.path().join("2-notes.md"), "# Title\nsome *text*\n").unwrap();
    fs::write(d.path().join("3-pic.png"), b"definitely not a real png").unwrap();
    fs::write(d.path().join("4-blob.bin"), [0u8, 159, 146, 150, 0, 1]).unwrap();
    fs::write(d.path().join("5-empty.txt"), b"").unwrap();
    fs::write(d.path().join("6-big.txt"), "x".repeat(300_000)).unwrap();
    let (view, vcx) = open(cx, d.path().to_path_buf());

    vcx.simulate_keystrokes("cmd-alt-p");
    let mut seen = vec![];
    for _ in 0..7 {
        redraw(vcx);
        seen.push(view.read_with(vcx, |v, _| v.previewed_path()).expect("a preview is loaded"));
        vcx.simulate_keystrokes("down");
    }
    let names: Vec<_> = seen.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["0-folder", "1-code.rs", "2-notes.md", "3-pic.png", "4-blob.bin", "5-empty.txt", "6-big.txt"]);
}

#[gpui::test]
fn an_empty_folder_shows_nothing_to_preview_without_crashing(cx: &mut TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    let (view, vcx) = open(cx, d.path().to_path_buf());
    vcx.simulate_keystrokes("cmd-alt-p");
    redraw(vcx);
    assert!(view.read_with(vcx, |v, _| v.preview_visible()));
    assert_eq!(view.read_with(vcx, |v, _| v.previewed_path()), None);
}
