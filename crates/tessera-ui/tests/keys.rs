//! Key presses through the real window event path, with the operating system replaced by a
//! recorder: Quick Look (ISC-5), open and reveal are checked without opening a single window on
//! the machine running the tests.
//!
//! What this proves for ISC-5: Space reaches the Quick Look action through the keymap, asks the
//! system to preview the item under the cursor, and a second Space closes that preview. What it
//! cannot prove: that the preview window then appears and becomes key; that needs a screen.
use gpui::{TestAppContext, VisualTestContext};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
};
use tessera_ui::{SystemOps, WorkspaceView};

#[derive(Clone, Default)]
struct Recorder {
    log: Arc<Mutex<Vec<String>>>,
    pids: Arc<Mutex<Vec<u32>>>,
}

impl SystemOps for Recorder {
    fn open(&self, path: &Path) {
        self.log.lock().unwrap().push(format!("open {}", path.display()));
    }
    fn reveal(&self, path: &Path) {
        self.log.lock().unwrap().push(format!("reveal {}", path.display()));
    }
    fn quick_look(&self, path: &Path) -> std::io::Result<Child> {
        self.log.lock().unwrap().push(format!("quicklook {}", path.display()));
        // A harmless long-lived process stands in for the preview window's owner.
        let child = Command::new("sleep").arg("30").stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        self.pids.lock().unwrap().push(child.id());
        Ok(child)
    }
}

impl Recorder {
    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
    fn alive(pid: u32) -> bool {
        Command::new("kill").args(["-0", &pid.to_string()]).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
    }
    /// Stops any stand-in process a failing test left running.
    fn cleanup(&self) {
        for pid in self.pids.lock().unwrap().iter() {
            let _ = Command::new("kill").arg(pid.to_string()).stderr(Stdio::null()).status();
        }
    }
}

fn open<'a>(cx: &'a mut TestAppContext, dir: PathBuf, rec: &Recorder) -> &'a mut VisualTestContext {
    let rec = rec.clone();
    let (view, vcx) = cx.add_window_view(move |_, cx| WorkspaceView::new(dir.clone(), None, false, cx).with_system(Box::new(rec.clone())));
    vcx.update(|window, app| {
        let handle = view.read(app).focus_handle().clone();
        window.focus(&handle, app);
        window.draw(app).clear(app);
    });
    vcx
}

#[gpui::test]
fn space_previews_the_item_under_the_cursor_and_space_again_closes_it(cx: &mut TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("q.txt"), b"preview me").unwrap();
    let rec = Recorder::default();
    let vcx = open(cx, d.path().to_path_buf(), &rec);

    vcx.simulate_keystrokes("space");
    assert_eq!(rec.log(), [format!("quicklook {}", d.path().join("q.txt").display())]);
    let pid = rec.pids.lock().unwrap()[0];
    assert!(Recorder::alive(pid), "the preview process should be running");

    vcx.simulate_keystrokes("space");
    assert_eq!(rec.log().len(), 1, "the second Space closes the preview, it does not open another");
    assert!(!Recorder::alive(pid), "the preview process should be gone after the second Space");

    vcx.simulate_keystrokes("space");
    assert_eq!(rec.log().len(), 2, "a third Space opens a fresh preview");
    rec.cleanup();
}

#[gpui::test]
fn quick_look_follows_the_cursor(cx: &mut TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.txt"), b"a").unwrap();
    fs::write(d.path().join("b.txt"), b"b").unwrap();
    let rec = Recorder::default();
    let vcx = open(cx, d.path().to_path_buf(), &rec);

    vcx.simulate_keystrokes("down space");
    assert_eq!(rec.log(), [format!("quicklook {}", d.path().join("b.txt").display())], "Down moved the cursor to b.txt first");
    rec.cleanup();
}

#[gpui::test]
fn space_in_an_empty_folder_asks_for_nothing(cx: &mut TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    let rec = Recorder::default();
    let vcx = open(cx, d.path().to_path_buf(), &rec);
    vcx.simulate_keystrokes("space");
    assert!(rec.log().is_empty());
}

#[gpui::test]
fn enter_opens_files_and_enters_folders_and_reveal_has_its_key(cx: &mut TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir(d.path().join("sub")).unwrap();
    fs::write(d.path().join("sub/inside.txt"), b"x").unwrap();
    fs::write(d.path().join("top.txt"), b"y").unwrap();
    let rec = Recorder::default();
    let vcx = open(cx, d.path().to_path_buf(), &rec);

    // Folders sort first: Enter on "sub" goes in without opening anything.
    vcx.simulate_keystrokes("enter");
    assert!(rec.log().is_empty(), "entering a folder must not open it in another app: {:?}", rec.log());
    // Now on inside.txt: Enter opens it with the system.
    vcx.simulate_keystrokes("enter");
    assert_eq!(rec.log(), [format!("open {}", d.path().join("sub/inside.txt").display())]);
    // Reveal in Finder has its documented key.
    vcx.simulate_keystrokes("cmd-alt-r");
    assert_eq!(rec.log()[1], format!("reveal {}", d.path().join("sub/inside.txt").display()));
}
