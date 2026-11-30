//! Archive actions through the real window: compress the selection, extract an archive, open an
//! archive as a folder, and failures that must leave nothing half-made behind. Real key events,
//! with the work running on its background thread exactly as in the app.
use gpui::{Entity, TestAppContext, VisualTestContext};
use std::{fs, path::{Path, PathBuf}, time::Duration};
use tessera_ui::{SystemOps, WorkspaceView};

/// Replaces the operating system: records what would have been opened and launches nothing.
#[derive(Clone, Default)]
struct Rec(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

impl SystemOps for Rec {
    fn open(&self, path: &Path) {
        self.0.lock().unwrap().push(format!("open {}", path.display()));
    }
    fn reveal(&self, path: &Path) {
        self.0.lock().unwrap().push(format!("reveal {}", path.display()));
    }
    fn quick_look(&self, _: &Path) -> std::io::Result<std::process::Child> {
        Err(std::io::Error::other("quick look is not used in these tests"))
    }
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    dir: PathBuf,
    state: PathBuf,
) -> (Entity<WorkspaceView>, &'a mut VisualTestContext) {
    open_with(cx, dir, state, Rec::default())
}

fn open_with<'a>(
    cx: &'a mut TestAppContext,
    dir: PathBuf,
    state: PathBuf,
    rec: Rec,
) -> (Entity<WorkspaceView>, &'a mut VisualTestContext) {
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

/// Draws frames (which collect the finished background job) until nothing is running.
fn settle(view: &Entity<WorkspaceView>, vcx: &mut VisualTestContext) {
    for _ in 0..500 {
        redraw(vcx);
        if !view.read_with(vcx, |v, _| v.is_archiving()) {
            redraw(vcx);
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the archive job never finished");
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

fn notice(view: &Entity<WorkspaceView>, vcx: &mut VisualTestContext) -> String {
    view.read_with(vcx, |v, _| v.notice()).unwrap_or_default()
}

fn project() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let work = d.path().join("work");
    fs::create_dir_all(work.join("photos/2026")).unwrap();
    fs::write(work.join("photos/a.jpg"), b"jpeg-a").unwrap();
    fs::write(work.join("photos/2026/b.jpg"), b"jpeg-b").unwrap();
    fs::write(work.join("notes.txt"), b"hello").unwrap();
    let state = d.path().join("state/workspace.json");
    (d, work, state)
}

#[gpui::test]
fn compress_makes_a_zip_with_the_folders_contents_and_never_overwrites(cx: &mut TestAppContext) {
    let (_d, work, state) = project();
    let (view, vcx) = open(cx, work.clone(), state);
    cursor_on(&view, vcx, "photos");

    vcx.simulate_keystrokes("cmd-alt-a");
    settle(&view, vcx);
    assert_eq!(notice(&view, vcx), "Created photos.zip");
    let names = tessera_archive::list(&work.join("photos.zip")).unwrap();
    let names: Vec<_> = names.iter().map(|n| n.trim_end_matches('/')).collect();
    for want in ["photos", "photos/a.jpg", "photos/2026", "photos/2026/b.jpg"] {
        assert!(names.contains(&want), "{want} missing from {names:?}");
    }

    // Again: the first zip is kept and a numbered one is made.
    let first = fs::read(work.join("photos.zip")).unwrap();
    vcx.simulate_keystrokes("cmd-alt-a");
    settle(&view, vcx);
    assert!(work.join("photos 2.zip").exists());
    assert_eq!(fs::read(work.join("photos.zip")).unwrap(), first, "the earlier archive is untouched");
}

#[gpui::test]
fn extract_unpacks_into_a_new_folder_and_a_second_extract_gets_its_own(cx: &mut TestAppContext) {
    let (_d, work, state) = project();
    tessera_archive::create(tessera_archive::Format::Zip, &[work.join("photos")], &work.join("shots.zip")).unwrap();
    let (view, vcx) = open(cx, work.clone(), state);
    cursor_on(&view, vcx, "shots.zip");

    vcx.simulate_keystrokes("cmd-alt-x");
    settle(&view, vcx);
    assert_eq!(fs::read(work.join("shots/photos/2026/b.jpg")).unwrap(), b"jpeg-b");
    vcx.simulate_keystrokes("cmd-alt-x");
    settle(&view, vcx);
    assert_eq!(fs::read(work.join("shots 2/photos/a.jpg")).unwrap(), b"jpeg-a", "a second extraction does not merge into the first");
    assert!(work.join("shots.zip").exists(), "the archive itself is kept");
}

#[gpui::test]
fn a_corrupt_archive_fails_cleanly_and_leaves_no_folder_behind(cx: &mut TestAppContext) {
    let (_d, work, state) = project();
    fs::write(work.join("broken.zip"), b"this is not a zip file at all").unwrap();
    let (view, vcx) = open(cx, work.clone(), state);
    cursor_on(&view, vcx, "broken.zip");
    vcx.simulate_keystrokes("cmd-alt-x");
    settle(&view, vcx);
    assert!(notice(&view, vcx).contains("failed"), "{}", notice(&view, vcx));
    assert!(!work.join("broken").exists(), "no half-made folder after a failure");
    assert!(work.join("broken.zip").exists());
}

#[gpui::test]
fn extract_on_a_plain_file_explains_instead_of_doing_anything(cx: &mut TestAppContext) {
    let (_d, work, state) = project();
    let (view, vcx) = open(cx, work.clone(), state);
    cursor_on(&view, vcx, "notes.txt");
    vcx.simulate_keystrokes("cmd-alt-x");
    redraw(vcx);
    assert!(notice(&view, vcx).contains("Not an archive"));
    assert!(!view.read_with(vcx, |v, _| v.is_archiving()));
}

#[gpui::test]
fn enter_on_an_archive_opens_it_as_a_folder_and_reuses_the_unpacking(cx: &mut TestAppContext) {
    let (d, work, state) = project();
    tessera_archive::create(tessera_archive::Format::Zip, &[work.join("photos")], &work.join("album.zip")).unwrap();
    let (view, vcx) = open(cx, work.clone(), state);
    cursor_on(&view, vcx, "album.zip");

    vcx.simulate_keystrokes("enter");
    settle(&view, vcx);
    let (dir, name) = view.read_with(vcx, |v, _| v.focused_location());
    assert!(dir.starts_with(d.path().join("state/archive-cache")) && dir.ends_with("album"), "{dir:?}");
    assert_eq!(name.as_deref(), Some("photos"), "the pane lists the archive's contents");
    assert!(notice(&view, vcx).contains("temporary copy"), "the user is told edits are not saved back");

    // Prove reuse: mark the unpacked copy, go back, open again, and the mark is still there.
    fs::write(dir.join("marker.txt"), b"still here").unwrap();
    vcx.simulate_keystrokes("cmd-["); // Back: to the folder holding the archive
    redraw(vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.focused_location().0), work);
    cursor_on(&view, vcx, "album.zip");
    vcx.simulate_keystrokes("enter");
    settle(&view, vcx);
    assert!(Path::new(&dir).join("marker.txt").exists(), "an unchanged archive is not unpacked again");
}

#[gpui::test]
fn opening_a_plain_file_still_goes_to_the_system_not_the_archive_path(cx: &mut TestAppContext) {
    let (_d, work, state) = project();
    let rec = Rec::default();
    let (view, vcx) = open_with(cx, work.clone(), state, rec.clone());
    cursor_on(&view, vcx, "notes.txt");
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    assert!(!view.read_with(vcx, |v, _| v.is_archiving()), "no archive work starts for a text file");
    assert_eq!(*rec.0.lock().unwrap(), [format!("open {}", work.join("notes.txt").display())]);
}
