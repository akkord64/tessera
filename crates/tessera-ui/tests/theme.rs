//! Themes through the real window: switching by key, custom themes from a file, the choice
//! remembered across a restart, an unreadable theme refused, and every panel drawing in every theme.
use gpui::{Entity, TestAppContext, VisualTestContext};
use std::{fs, path::PathBuf};
use tessera_core::theme::Theme;
use tessera_ui::{SystemOps, WorkspaceView};

struct Quiet;
impl SystemOps for Quiet {
    fn open(&self, _: &std::path::Path) {}
    fn reveal(&self, _: &std::path::Path) {}
    fn quick_look(&self, _: &std::path::Path) -> std::io::Result<std::process::Child> {
        Err(std::io::Error::other("unused"))
    }
}

fn setup(themes: Option<&str>) -> (tempfile::TempDir, PathBuf, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let work = d.path().join("work");
    fs::create_dir_all(&work).unwrap();
    fs::write(work.join("a.rs"), "fn main() { let x = 1; } // hi\n").unwrap();
    fs::write(work.join("b.txt"), b"plain").unwrap();
    fs::create_dir_all(d.path().join("state")).unwrap();
    if let Some(j) = themes {
        fs::write(d.path().join("state/themes.json"), j).unwrap();
    }
    let state = d.path().join("state/workspace.json");
    (d, work, state)
}

fn open<'a>(cx: &'a mut TestAppContext, dir: PathBuf, state: PathBuf) -> (Entity<WorkspaceView>, &'a mut VisualTestContext) {
    let (view, vcx) = cx.add_window_view(move |_, cx| {
        WorkspaceView::new(dir.clone(), Some(state.clone()), false, cx).with_system(Box::new(Quiet))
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

fn label(view: &Entity<WorkspaceView>, vcx: &mut VisualTestContext) -> String {
    view.read_with(vcx, |v, _| v.theme_label())
}

fn colors(view: &Entity<WorkspaceView>, vcx: &mut VisualTestContext) -> Theme {
    view.read_with(vcx, |v, _| v.current_theme())
}

const SOLAR: &str = r##"[{"name":"Solar","base":"dark","colors":{"bg":"#002b36","bar":"#073642","text":"#eee8d5","accent":"#b58900"}}]"##;

#[gpui::test]
fn the_theme_key_cycles_system_dark_light_and_custom_and_the_colors_follow(cx: &mut TestAppContext) {
    let (_d, work, state) = setup(Some(SOLAR));
    let (view, vcx) = open(cx, work, state);

    assert_eq!(label(&view, vcx), "System");
    let system = colors(&view, vcx);
    assert!(system == Theme::dark() || system == Theme::light(), "System resolves to the OS appearance");

    vcx.simulate_keystrokes("cmd-alt-shift-t");
    redraw(vcx);
    assert_eq!((label(&view, vcx), colors(&view, vcx)), ("Dark".to_string(), Theme::dark()));
    vcx.simulate_keystrokes("cmd-alt-shift-t");
    redraw(vcx);
    assert_eq!((label(&view, vcx), colors(&view, vcx)), ("Light".to_string(), Theme::light()));
    vcx.simulate_keystrokes("cmd-alt-shift-t");
    redraw(vcx);
    let solar = colors(&view, vcx);
    assert_eq!(label(&view, vcx), "Solar");
    assert_eq!((solar.bg, solar.bar, solar.text, solar.accent), (0x002b36, 0x073642, 0xeee8d5, 0xb58900));
    assert_eq!(solar.border, Theme::dark().border, "slots the file does not mention keep the base's colors");
    vcx.simulate_keystrokes("cmd-alt-shift-t");
    redraw(vcx);
    assert_eq!(label(&view, vcx), "System", "a full lap returns to System");
}

#[gpui::test]
fn the_chosen_theme_is_remembered_across_a_restart(cx: &mut TestAppContext) {
    let (d, work, state) = setup(Some(SOLAR));
    {
        let (view, vcx) = open(cx, work.clone(), state.clone());
        vcx.simulate_keystrokes("cmd-alt-shift-t cmd-alt-shift-t cmd-alt-shift-t"); // System -> Solar
        redraw(vcx);
        assert_eq!(label(&view, vcx), "Solar");
        assert!(fs::read_to_string(d.path().join("state/config.json")).unwrap().contains("\"theme\": \"Solar\""));
    }
    let (view, vcx) = open(cx, work, state);
    redraw(vcx);
    assert_eq!(label(&view, vcx), "Solar", "the choice came back");
    assert_eq!(colors(&view, vcx).bg, 0x002b36);
}

#[gpui::test]
fn an_unreadable_or_broken_themes_file_is_reported_and_built_ins_still_work(cx: &mut TestAppContext) {
    for (json, why) in [
        (r##"[{"name":"Murky","colors":{"text":"#101010"}}]"##, "contrast"),
        ("[ nope", "not valid"),
        (r#"[{"name":"A","colors":{"bg":"navy"}}]"#, "#rrggbb"),
    ] {
        let (_d, work, state) = setup(Some(json));
        let (view, vcx) = open(cx, work, state);
        let n = view.read_with(vcx, |v, _| v.notice()).unwrap_or_default();
        assert!(n.contains("Themes not loaded") && n.contains(why), "{json}: {n}");
        vcx.simulate_keystrokes("cmd-alt-shift-t");
        redraw(vcx);
        assert_eq!(label(&view, vcx), "Dark", "the built-in themes still switch");
    }
}

#[gpui::test]
fn every_panel_draws_in_every_theme(cx: &mut TestAppContext) {
    let (_d, work, state) = setup(Some(SOLAR));
    let (view, vcx) = open(cx, work, state);
    // Open everything that has its own colors: preview, shelf, palette, a prompt, a results list.
    vcx.simulate_keystrokes("cmd-alt-p cmd-alt-e cmd-e");
    for _ in 0..4 {
        redraw(vcx);
        vcx.simulate_keystrokes("cmd-shift-p");
        redraw(vcx);
        vcx.simulate_keystrokes("escape cmd-shift-g");
        redraw(vcx);
        vcx.simulate_keystrokes("escape cmd-alt-shift-t");
        redraw(vcx);
    }
    assert!(view.read_with(vcx, |v, _| v.preview_visible() && v.shelf_visible()));
    assert_eq!(label(&view, vcx), "System", "four switches made a full lap through every theme");
}
