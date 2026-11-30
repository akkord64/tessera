//! Password-protected zips, list-only archive browsing, and opening kitty, through the real
//! window with real key events.
use gpui::{Entity, TestAppContext, VisualTestContext};
use std::{fs, path::{Path, PathBuf}, time::Duration};
use tessera_ui::{SystemOps, WorkspaceView};

#[derive(Clone, Default)]
struct Rec(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

impl SystemOps for Rec {
    fn open(&self, _: &Path) {}
    fn reveal(&self, _: &Path) {}
    fn quick_look(&self, _: &Path) -> std::io::Result<std::process::Child> {
        Err(std::io::Error::other("unused"))
    }
    fn open_terminal(&self, dir: &Path) -> Result<(), String> {
        self.0.lock().unwrap().push(format!("terminal {}", dir.display()));
        Ok(())
    }
}

fn open<'a>(cx: &'a mut TestAppContext, dir: PathBuf, state: PathBuf, rec: Rec) -> (Entity<WorkspaceView>, &'a mut VisualTestContext) {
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
    fs::create_dir_all(work.join("secrets")).unwrap();
    fs::write(work.join("secrets/plan.txt"), b"the plan").unwrap();
    let state = d.path().join("state/workspace.json");
    (d, work, state)
}

const PW: &str = "correct horse";

fn make_locked_zip(work: &Path) {
    tessera_archive::create_with(tessera_archive::Format::Zip, &[work.join("secrets")], &work.join("locked.zip"), Some(PW)).unwrap();
}

#[gpui::test]
fn compress_with_password_asks_hidden_then_makes_a_protected_zip(cx: &mut TestAppContext) {
    let (_d, work, state) = project();
    let (view, vcx) = open(cx, work.clone(), state, Rec::default());
    cursor_on(&view, vcx, "secrets");
    vcx.simulate_keystrokes("cmd-alt-shift-a");
    assert!(!work.join("secrets.zip").exists(), "nothing is made before a password is given");
    vcx.simulate_input(PW);
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    settle(&view, vcx);
    assert_eq!(notice(&view, vcx), "Created secrets.zip (password protected)");
    assert!(!notice(&view, vcx).contains(PW));
    let zip = work.join("secrets.zip");
    assert!(tessera_archive::is_encrypted(&zip).unwrap());
    let raw = fs::read(&zip).unwrap();
    assert!(!raw.windows(8).any(|w| w == b"the plan"), "the contents are readable in the file");
    let out = work.join("opened");
    tessera_archive::extract_with(&zip, &out, Some(PW)).unwrap();
    assert_eq!(fs::read(out.join("secrets/plan.txt")).unwrap(), b"the plan");
}

#[gpui::test]
fn an_empty_password_creates_nothing(cx: &mut TestAppContext) {
    let (_d, work, state) = project();
    let (view, vcx) = open(cx, work.clone(), state, Rec::default());
    cursor_on(&view, vcx, "secrets");
    vcx.simulate_keystrokes("cmd-alt-shift-a enter");
    settle(&view, vcx);
    assert!(notice(&view, vcx).contains("No password"), "{}", notice(&view, vcx));
    assert!(!work.join("secrets.zip").exists());
}

#[gpui::test]
fn opening_a_protected_zip_asks_for_the_password_and_a_wrong_one_unpacks_nothing(cx: &mut TestAppContext) {
    let (_d, work, state) = project();
    make_locked_zip(&work);
    let cache = state.parent().unwrap().join("archive-cache");
    let (view, vcx) = open(cx, work.clone(), state, Rec::default());
    cursor_on(&view, vcx, "locked.zip");
    vcx.simulate_keystrokes("enter");
    settle(&view, vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.focused_location().0), work, "still in the folder: waiting for a password");

    vcx.simulate_input("wrong");
    vcx.simulate_keystrokes("enter");
    settle(&view, vcx);
    assert!(notice(&view, vcx).contains("wrong password"), "{}", notice(&view, vcx));
    assert_eq!(view.read_with(vcx, |v, _| v.focused_location().0), work);
    let left = fs::read_dir(&cache).map(|d| d.flatten().flat_map(|e| fs::read_dir(e.path()).into_iter().flatten()).count()).unwrap_or(0);
    assert_eq!(left, 0, "a wrong password left files in the cache");

    vcx.simulate_keystrokes("enter"); // open it again
    vcx.simulate_input(PW);
    vcx.simulate_keystrokes("enter");
    settle(&view, vcx);
    let here = view.read_with(vcx, |v, _| v.focused_location().0);
    assert!(here.starts_with(&cache), "now browsing the unpacked copy: {here:?}");
    assert!(view.read_with(vcx, |v, _| v.visible_names()).iter().any(|n| n == "secrets"));
}

#[gpui::test]
fn listing_only_mode_shows_a_protected_zip_without_a_password_or_extracting(cx: &mut TestAppContext) {
    let (_d, work, state) = project();
    make_locked_zip(&work);
    let state_dir = state.parent().unwrap().to_path_buf();
    let (view, vcx) = open(cx, work.clone(), state.clone(), Rec::default());
    assert!(!view.read_with(vcx, |v, _| v.archive_list_only()), "unpacking stays the default");
    // The setting is an action in the palette.
    vcx.simulate_keystrokes("cmd-shift-p");
    vcx.simulate_input("archive browsing");
    vcx.simulate_keystrokes("enter");
    assert!(view.read_with(vcx, |v, _| v.archive_list_only()));
    assert!(fs::read_to_string(state_dir.join("config.json")).unwrap().contains("\"archive_browsing\": \"listing\""), "saved in the config file");

    cursor_on(&view, vcx, "locked.zip");
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    let lines = view.read_with(vcx, |v, _| v.info_lines()).expect("a listing panel is showing");
    let all = lines.join("\n");
    assert!(all.contains("locked.zip") && all.contains("password protected"), "{all}");
    assert!(all.contains("secrets/plan.txt"), "{all}");
    assert_eq!(view.read_with(vcx, |v, _| v.focused_location().0), work, "the folder did not change");
    assert!(!state_dir.join("archive-cache").exists(), "nothing was extracted");

    vcx.simulate_keystrokes("escape");
    assert!(view.read_with(vcx, |v, _| v.info_lines()).is_none(), "Escape closes the listing");

    // The choice survives a restart.
    let (view2, vcx2) = open(cx, work, state, Rec::default());
    assert!(view2.read_with(vcx2, |v, _| v.archive_list_only()));
}

#[gpui::test]
fn the_terminal_key_opens_kitty_in_the_active_folder(cx: &mut TestAppContext) {
    let (_d, work, state) = project();
    let rec = Rec::default();
    let (view, vcx) = open(cx, work.clone(), state, rec.clone());
    vcx.simulate_keystrokes("cmd-`");
    assert_eq!(rec.0.lock().unwrap().as_slice(), [format!("terminal {}", work.display())]);
    assert_eq!(notice(&view, vcx), format!("Opened kitty in {}", work.display()));
    assert!(!view.read_with(vcx, |v, _| v.terminal_visible()), "the built-in panel is a separate key now");
}
