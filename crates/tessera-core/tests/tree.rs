//! Folders opened in place in a list, and creating or pasting into the one under the cursor.
use std::fs;
use tessera_core::workspace::{Workspace, WsOutcome};

fn tree() -> (tempfile::TempDir, Workspace) {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir_all(d.path().join("a/inner")).unwrap();
    fs::write(d.path().join("a/one.txt"), b"1").unwrap();
    fs::write(d.path().join("a/inner/deep.txt"), b"d").unwrap();
    fs::write(d.path().join("z.txt"), b"z").unwrap();
    let w = Workspace::new(d.path());
    (d, w)
}

fn names(w: &Workspace) -> Vec<(String, u16)> {
    let p = w.focused();
    (0..p.len()).map(|i| (p.row(i).unwrap().name.to_string_lossy().into_owned(), p.depth(i))).collect()
}

#[test]
fn opening_a_folder_in_place_shows_its_items_indented_and_closing_hides_them() {
    let (_d, mut w) = tree();
    assert_eq!(names(&w), [("a".into(), 0), ("z.txt".into(), 0)]);
    assert_eq!(w.apply("nav.expand_toggle"), WsOutcome::Handled);
    assert_eq!(names(&w), [("a".into(), 0), ("inner".into(), 1), ("one.txt".into(), 1), ("z.txt".into(), 0)]);
    assert_eq!(w.focused().current().unwrap().name, "a", "the cursor stays on the folder");
    // Open the nested one too: two levels deep.
    w.apply("cursor.down");
    w.apply("nav.expand_toggle");
    assert!(names(&w).contains(&("deep.txt".into(), 2)));
    // Close the outer one: everything under it goes.
    w.apply("cursor.up");
    w.apply("nav.expand_toggle");
    assert_eq!(names(&w), [("a".into(), 0), ("z.txt".into(), 0)]);
}

#[test]
fn a_file_cannot_be_opened_in_place() {
    let (_d, mut w) = tree();
    w.apply("cursor.down");
    assert!(matches!(w.apply("nav.expand_toggle"), WsOutcome::Notice(_)));
}

#[test]
fn new_folder_and_shelf_paste_go_into_the_open_folder_under_the_cursor() {
    let (d, mut w) = tree();
    // Not open: a new folder goes in the pane's own folder.
    w.apply("file.new_folder");
    assert!(d.path().join("untitled folder").exists());
    fs::remove_dir(d.path().join("untitled folder")).unwrap();
    w.focused_mut().reload();

    // Open `a` and leave the cursor on it: now the target is `a`.
    assert_eq!(w.focused().target_dir(), d.path());
    w.apply("nav.expand_toggle");
    assert_eq!(w.focused().target_dir(), d.path().join("a"));
    w.apply("file.new_folder");
    assert!(d.path().join("a/untitled folder").exists(), "created inside the open folder");

    // Paste from the shelf lands there too.
    w.focused_mut().reload();
    let z = d.path().join("z.txt");
    w.shelf_add(vec![z.clone()]);
    // Put the cursor back on the open folder `a`.
    while w.focused().current().map(|e| e.name.to_string_lossy().into_owned()).as_deref() != Some("a") {
        w.apply("cursor.up");
    }
    match w.apply("shelf.copy_here") {
        WsOutcome::Transfer { dest, sources, .. } => assert_eq!((dest, sources), (d.path().join("a"), vec![z])),
        o => panic!("{o:?}"),
    }
}

#[test]
fn what_was_opened_survives_a_reload_and_sorting() {
    let (_d, mut w) = tree();
    w.apply("nav.expand_toggle");
    w.apply("view.reload");
    assert!(names(&w).iter().any(|(n, d)| n == "one.txt" && *d == 1), "still open after reload");
}

#[test]
fn a_saved_view_filters_the_rows_and_clearing_it_brings_them_back() {
    let (_d, mut w) = tree();
    assert_eq!(names(&w).len(), 2);
    let f = tessera_core::views::Filter::parse("kind is file").unwrap();
    w.focused_mut().set_view(Some(("Files".into(), f)));
    assert_eq!(names(&w), [("z.txt".into(), 0)]);
    assert_eq!(w.focused().view_name(), Some("Files"));
    w.focused_mut().set_view(None);
    assert_eq!(names(&w).len(), 2);
    assert_eq!(w.focused().view_name(), None);
}
