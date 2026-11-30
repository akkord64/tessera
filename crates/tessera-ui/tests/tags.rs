//! Finder tags through the real window: tag a selection, filter by tag, remove a tag through the
//! command palette, and a bad name being refused. The tags are checked on disk, where Finder
//! reads them.
use gpui::{Entity, TestAppContext, VisualTestContext};
use std::{fs, path::PathBuf};
use tessera_tools::tags::{read_tags, Color};
use tessera_ui::{SystemOps, WorkspaceView};

struct Quiet;
impl SystemOps for Quiet {
    fn open(&self, _: &std::path::Path) {}
    fn reveal(&self, _: &std::path::Path) {}
    fn quick_look(&self, _: &std::path::Path) -> std::io::Result<std::process::Child> {
        Err(std::io::Error::other("unused"))
    }
}

fn open<'a>(cx: &'a mut TestAppContext, dir: PathBuf) -> (Entity<WorkspaceView>, &'a mut VisualTestContext) {
    let (view, vcx) =
        cx.add_window_view(move |_, cx| WorkspaceView::new(dir.clone(), None, false, cx).with_system(Box::new(Quiet)));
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

fn type_text(vcx: &mut VisualTestContext, text: &str) {
    for c in text.chars() {
        vcx.simulate_input(&c.to_string());
    }
}

fn notice(view: &Entity<WorkspaceView>, vcx: &mut VisualTestContext) -> String {
    view.read_with(vcx, |v, _| v.notice()).unwrap_or_default()
}

fn three_files() -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    for n in ["a.txt", "b.txt", "c.txt"] {
        fs::write(d.path().join(n), b"x").unwrap();
    }
    let p = d.path().to_path_buf();
    (d, p)
}

#[gpui::test]
fn tagging_the_selection_writes_finder_tags_and_the_filter_finds_them(cx: &mut TestAppContext) {
    let (_d, dir) = three_files();
    let (view, vcx) = open(cx, dir.clone());

    // Tag only a.txt and b.txt: select the first two rows with Space (toggle and move down).
    vcx.simulate_keystrokes("shift-space shift-space");
    vcx.simulate_keystrokes("cmd-alt-t");
    type_text(vcx, "Red");
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    assert!(notice(&view, vcx).contains("Tagged 2 items"), "{}", notice(&view, vcx));
    assert_eq!(read_tags(&dir.join("a.txt")).unwrap()[0].color, Color::Red, "Red carries Finder's red");
    assert_eq!(read_tags(&dir.join("b.txt")).unwrap().len(), 1);
    assert!(read_tags(&dir.join("c.txt")).unwrap().is_empty(), "the unselected file is untouched");

    // The tag: filter narrows the pane to the tagged files, and clearing it brings the rest back.
    vcx.simulate_keystrokes("cmd-f");
    type_text(vcx, "tag:red");
    redraw(vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.visible_names()), ["a.txt", "b.txt"]);
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.visible_names()).len(), 3);
}

#[gpui::test]
fn a_tag_can_be_removed_through_the_command_palette(cx: &mut TestAppContext) {
    let (_d, dir) = three_files();
    let (view, vcx) = open(cx, dir.clone());
    vcx.simulate_keystrokes("cmd-alt-t");
    type_text(vcx, "Project");
    vcx.simulate_keystrokes("enter");
    assert_eq!(read_tags(&dir.join("a.txt")).unwrap()[0].name, "Project");

    vcx.simulate_keystrokes("cmd-shift-p");
    type_text(vcx, "remove tag");
    vcx.simulate_keystrokes("enter");
    type_text(vcx, "project"); // any case
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    assert!(read_tags(&dir.join("a.txt")).unwrap().is_empty());
    assert!(notice(&view, vcx).contains("Removed"), "{}", notice(&view, vcx));
}

#[gpui::test]
fn an_empty_tag_name_is_refused_and_tagged_rows_draw_fine(cx: &mut TestAppContext) {
    let (_d, dir) = three_files();
    let (view, vcx) = open(cx, dir.clone());
    vcx.simulate_keystrokes("cmd-alt-t enter");
    assert!(notice(&view, vcx).contains("Type a tag name"), "{}", notice(&view, vcx));
    assert!(read_tags(&dir.join("a.txt")).unwrap().is_empty());

    // Rows with tags of every color draw through the real layout without trouble.
    for (n, name) in [("a.txt", "Red"), ("b.txt", "Blue"), ("c.txt", "plain-no-color")] {
        tessera_tools::tags::add_tag(&dir.join(n), &tessera_tools::tags::Tag::named(name)).unwrap();
    }
    vcx.simulate_keystrokes("cmd-r"); // reload so the pane re-reads
    redraw(vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.visible_names()).len(), 3);
}
