//! The embedded terminal through the real window: a real /bin/sh on a real PTY, keys typed into
//! the window reach it, Cmd shortcuts and the focus switch stay the app's, and the shell follows
//! the active folder without ever typing into a running program.
use gpui::{TestAppContext, VisualTestContext};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};
use tessera_ui::WorkspaceView;

fn open<'a>(cx: &'a mut TestAppContext, dir: PathBuf) -> (gpui::Entity<WorkspaceView>, &'a mut VisualTestContext) {
    let (view, vcx) = cx.add_window_view(move |_, cx| {
        let mut v = WorkspaceView::new(dir.clone(), None, false, cx);
        v.set_terminal_shell("/bin/sh", &[]);
        v
    });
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

/// Draws and polls until the terminal's screen satisfies `pred`, or fails showing the screen.
fn wait_rows(
    view: &gpui::Entity<WorkspaceView>,
    vcx: &mut VisualTestContext,
    what: &str,
    pred: impl Fn(&[String]) -> bool,
) -> Vec<String> {
    let started = Instant::now();
    loop {
        redraw(vcx);
        let rows = view.read_with(vcx, |v, _| v.terminal_rows());
        if pred(&rows) {
            return rows;
        }
        if started.elapsed() > Duration::from_secs(8) {
            panic!("timed out waiting for {what}; screen was:\n{}", rows.join("\n"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn has_prompt(rows: &[String]) -> bool {
    rows.iter().any(|l| l.ends_with('$') || l.ends_with("$ "))
}

fn type_line(vcx: &mut VisualTestContext, text: &str) {
    vcx.simulate_input(text);
    vcx.simulate_keystrokes("enter");
}

#[gpui::test]
fn the_terminal_key_opens_it_with_a_live_shell_and_typing_reaches_it(cx: &mut TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    let (view, vcx) = open(cx, d.path().to_path_buf());
    assert!(!view.read_with(vcx, |v, _| v.terminal_visible()), "hidden by default");

    vcx.simulate_keystrokes("cmd-shift-`");
    redraw(vcx);
    assert!(view.read_with(vcx, |v, _| v.terminal_visible()));
    assert!(view.read_with(vcx, |v, _| v.terminal_has_keys()), "opening it gives it the keys");
    wait_rows(&view, vcx, "the prompt", has_prompt);

    type_line(vcx, "echo hello-$((20+22))");
    wait_rows(&view, vcx, "the command's output", |r| r.iter().any(|l| l == "hello-42"));

    vcx.simulate_keystrokes("cmd-shift-`");
    assert!(!view.read_with(vcx, |v, _| v.terminal_visible()), "the same key closes it");
}

#[gpui::test]
fn while_it_has_the_keys_the_panes_do_not_move_and_the_switch_key_hands_them_back(cx: &mut TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    for n in ["a", "b", "c"] {
        fs::write(d.path().join(n), b"x").unwrap();
    }
    let (view, vcx) = open(cx, d.path().to_path_buf());
    let before = view.read_with(vcx, |v, _| v.focused_location().1);

    vcx.simulate_keystrokes("cmd-shift-`");
    wait_rows(&view, vcx, "the prompt", has_prompt);
    vcx.simulate_keystrokes("down down");
    assert_eq!(view.read_with(vcx, |v, _| v.focused_location().1), before, "arrow keys went to the shell, not the pane");

    vcx.simulate_keystrokes("ctrl-`");
    assert!(!view.read_with(vcx, |v, _| v.terminal_has_keys()));
    assert!(view.read_with(vcx, |v, _| v.terminal_visible()), "still showing");
    vcx.simulate_keystrokes("down");
    assert_ne!(view.read_with(vcx, |v, _| v.focused_location().1), before, "now the pane moves");

    vcx.simulate_keystrokes("ctrl-`");
    assert!(view.read_with(vcx, |v, _| v.terminal_has_keys()), "the switch key works both ways");
}

#[gpui::test]
fn cmd_shortcuts_still_work_while_the_terminal_has_the_keys(cx: &mut TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.txt"), b"x").unwrap();
    let (view, vcx) = open(cx, d.path().to_path_buf());
    vcx.simulate_keystrokes("cmd-shift-`");
    wait_rows(&view, vcx, "the prompt", has_prompt);
    vcx.simulate_keystrokes("cmd-alt-p");
    assert!(view.read_with(vcx, |v, _| v.preview_visible()), "the preview shortcut reached the app");
    assert!(view.read_with(vcx, |v, _| v.terminal_has_keys()), "and the terminal kept the keys");
}

#[gpui::test]
fn the_shell_follows_the_active_folder_and_a_hostile_name_stays_one_word(cx: &mut TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    let nasty = "o'ne $(touch PWNED) `touch PWNED2`; x";
    fs::create_dir(d.path().join(nasty)).unwrap();
    let (view, vcx) = open(cx, d.path().to_path_buf());
    vcx.simulate_keystrokes("cmd-shift-`");
    wait_rows(&view, vcx, "the prompt", has_prompt);
    vcx.simulate_keystrokes("ctrl-`"); // panes have the keys, so the shell may follow
    vcx.simulate_keystrokes("enter"); // open the folder under the cursor
    assert!(view.read_with(vcx, |v, _| v.focused_location().0.ends_with(nasty)));
    redraw(vcx); // follow happens on the frame after the folder changes

    vcx.simulate_keystrokes("ctrl-`");
    type_line(vcx, "echo \"HERE:$(pwd)\"");
    let want = format!("HERE:{}", d.path().join(nasty).display());
    wait_rows(&view, vcx, "pwd in the followed folder", |r| r.iter().any(|l| *l == want));
    for stray in ["PWNED", "PWNED2"] {
        assert!(!d.path().join(stray).exists());
        assert!(!d.path().join(nasty).join(stray).exists(), "{stray} was created: the name was executed");
    }
}

#[gpui::test]
fn a_running_program_is_never_typed_into_and_the_shell_catches_up_afterwards(cx: &mut TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir(d.path().join("sub")).unwrap();
    let (view, vcx) = open(cx, d.path().to_path_buf());
    vcx.simulate_keystrokes("cmd-shift-`");
    wait_rows(&view, vcx, "the prompt", has_prompt);
    // A foreground program that echoes whatever it is typed.
    type_line(vcx, "sh -c 'echo ready; read x; echo got:[$x]; echo done'");
    wait_rows(&view, vcx, "the program", |r| r.iter().any(|l| l == "ready"));

    vcx.simulate_keystrokes("ctrl-`");
    vcx.simulate_keystrokes("enter"); // the pane enters "sub"
    for _ in 0..10 {
        redraw(vcx);
        std::thread::sleep(Duration::from_millis(30));
    }
    // Back to the program, answer it: it must have received only what the user typed.
    vcx.simulate_keystrokes("ctrl-`");
    type_line(vcx, "mine");
    let rows = wait_rows(&view, vcx, "the program to finish", |r| r.iter().any(|l| l == "done"));
    assert!(rows.iter().any(|l| l == "got:[mine]"), "nothing was injected into the program: {rows:?}");

    // Now idle again. With the panes holding the keys the shell catches up to "sub".
    vcx.simulate_keystrokes("ctrl-`");
    for _ in 0..5 {
        redraw(vcx);
        std::thread::sleep(Duration::from_millis(30));
    }
    vcx.simulate_keystrokes("ctrl-`");
    type_line(vcx, "echo \"HERE:$(pwd)\"");
    let want = format!("HERE:{}", d.path().join("sub").display());
    wait_rows(&view, vcx, "the deferred cd", |r| r.iter().any(|l| *l == want));
}
