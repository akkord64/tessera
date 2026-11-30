//! A real shell on a real PTY. Nothing is mocked: these start /bin/sh, type into it, and read
//! what a terminal would show.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use tessera_term::{shell_quote, Size, Terminal};

const SIZE: Size = Size { cols: 100, rows: 30 };

fn start(cwd: &Path) -> Terminal {
    // A plain prompt so tests can recognise it; /bin/sh does not read the user's startup files.
    Terminal::spawn(cwd, Some(("/bin/sh", &[])), &[("PS1", "$ "), ("TERM", "xterm-256color")], SIZE).unwrap()
}

/// Polls the screen until `pred` holds, or fails with what was on screen.
fn wait_for(t: &Terminal, what: &str, pred: impl Fn(&[String]) -> bool) -> Vec<String> {
    let started = Instant::now();
    loop {
        let rows = t.rows();
        if pred(&rows) {
            return rows;
        }
        if started.elapsed() > Duration::from_secs(8) {
            panic!("timed out waiting for {what}; screen was:\n{}", rows.join("\n"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn type_line(t: &Terminal, line: &str) {
    t.write(format!("{line}\r").as_bytes());
}

fn alive(pid: u32) -> bool {
    Command::new("kill").args(["-0", &pid.to_string()]).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

fn canon(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap()
}

#[test]
fn a_real_shell_runs_commands_and_the_output_appears_as_text() {
    let d = tempfile::tempdir().unwrap();
    let t = start(d.path());
    wait_for(&t, "the first prompt", |r| r.iter().any(|l| l.starts_with("$")));
    type_line(&t, "echo hello-$((1+2))");
    let rows = wait_for(&t, "the command's output", |r| r.iter().any(|l| l == "hello-3"));
    assert!(rows.iter().any(|l| l.starts_with("$ echo hello-$((1+2))")), "the typed command is echoed: {rows:?}");
}

#[test]
fn the_shell_starts_in_the_requested_folder() {
    let d = tempfile::tempdir().unwrap();
    let t = start(d.path());
    wait_for(&t, "prompt", |r| r.iter().any(|l| l.starts_with("$")));
    type_line(&t, "pwd");
    let want = canon(d.path()).to_string_lossy().into_owned();
    wait_for(&t, "pwd output", |r| r.iter().any(|l| *l == want));
}

#[test]
fn color_codes_are_interpreted_not_shown_as_junk() {
    let d = tempfile::tempdir().unwrap();
    let t = start(d.path());
    wait_for(&t, "prompt", |r| r.iter().any(|l| l.starts_with("$")));
    type_line(&t, r"printf '\033[31mred\033[0m and \033[1mbold\033[0m\n'");
    let rows = wait_for(&t, "colored output", |r| r.iter().any(|l| l.contains("red and bold")));
    assert!(rows.iter().all(|l| !l.contains('\u{1b}') || l.contains("printf")), "no raw escape characters in output rows");
}

#[test]
fn resizing_reaches_the_shell() {
    let d = tempfile::tempdir().unwrap();
    let mut t = start(d.path());
    wait_for(&t, "prompt", |r| r.iter().any(|l| l.starts_with("$")));
    type_line(&t, "stty size");
    wait_for(&t, "initial size", |r| r.iter().any(|l| l == "30 100"));
    t.resize(Size { cols: 60, rows: 20 });
    assert_eq!(t.size(), Size { cols: 60, rows: 20 });
    type_line(&t, "stty size");
    wait_for(&t, "new size", |r| r.iter().any(|l| l == "20 60"));
}

#[test]
fn a_finished_shell_is_noticed_and_dropping_the_terminal_kills_it() {
    let d = tempfile::tempdir().unwrap();
    let t = start(d.path());
    wait_for(&t, "prompt", |r| r.iter().any(|l| l.starts_with("$")));
    type_line(&t, "exit");
    let started = Instant::now();
    while !t.has_exited() {
        assert!(started.elapsed() < Duration::from_secs(8), "the shell exit was never noticed");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!t.is_idle(), "an exited shell is never idle");

    let t2 = start(d.path());
    let pid = t2.pid();
    wait_for(&t2, "prompt", |r| r.iter().any(|l| l.starts_with("$")));
    assert!(alive(pid));
    drop(t2);
    let started = Instant::now();
    while alive(pid) {
        assert!(started.elapsed() < Duration::from_secs(5), "the shell outlived its terminal");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn cd_if_idle_takes_an_idle_shell_to_the_folder() {
    let d = tempfile::tempdir().unwrap();
    let elsewhere = d.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let t = start(d.path());
    wait_for(&t, "prompt", |r| r.iter().any(|l| l.starts_with("$")));
    assert!(t.is_idle());
    assert!(t.cd_if_idle(&elsewhere));
    type_line(&t, "pwd");
    // The shell prints the logical path it was given, not the canonical one.
    let want = elsewhere.to_string_lossy().into_owned();
    wait_for(&t, "pwd in the new folder", |r| r.iter().any(|l| *l == want));
}

#[test]
fn cd_is_refused_while_a_program_is_running_and_nothing_is_typed_into_it() {
    let d = tempfile::tempdir().unwrap();
    let elsewhere = d.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let t = start(d.path());
    wait_for(&t, "prompt", |r| r.iter().any(|l| l.starts_with("$")));
    // `read` stands in for an editor: the foreground program would receive anything we typed.
    type_line(&t, "sh -c 'echo started; read x; echo got:[$x]'");
    wait_for(&t, "the program to start", |r| r.iter().any(|l| l == "started"));
    let started = Instant::now();
    while t.is_idle() {
        assert!(started.elapsed() < Duration::from_secs(5), "never saw the program take the terminal");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!t.cd_if_idle(&elsewhere), "must refuse while a program owns the terminal");
    type_line(&t, "typed by the user");
    let rows = wait_for(&t, "the program's reply", |r| r.iter().any(|l| l.starts_with("got:")));
    assert!(
        rows.iter().any(|l| l == "got:[typed by the user]"),
        "the program received only what the user typed, no injected cd: {rows:?}"
    );
}

#[test]
fn a_half_typed_command_is_cancelled_not_glued_to_the_cd() {
    let d = tempfile::tempdir().unwrap();
    let elsewhere = d.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let t = start(d.path());
    wait_for(&t, "prompt", |r| r.iter().any(|l| l.starts_with("$")));
    // The user has typed the start of a dangerous command and not pressed Enter.
    t.write(b"touch SHOULD-NOT-EXIST-");
    wait_for(&t, "the typed text to show", |r| r.iter().any(|l| l.contains("touch SHOULD-NOT-EXIST-")));
    assert!(t.cd_if_idle(&elsewhere));
    type_line(&t, "pwd; ls");
    let want = elsewhere.to_string_lossy().into_owned();
    wait_for(&t, "pwd after cancel", |r| r.iter().any(|l| *l == want));
    // Neither the half-typed command nor a glued-together version of it ever ran.
    for dir in [d.path(), elsewhere.as_path()] {
        let names: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(!names.iter().any(|n| n.starts_with("SHOULD-NOT-EXIST")), "a half-typed command ran: {names:?}");
    }
}

#[test]
fn hostile_folder_names_are_one_literal_word_and_never_executed() {
    let d = tempfile::tempdir().unwrap();
    let nasty = [
        "a b",
        "it's",
        "$(touch PWNED1)",
        "`touch PWNED2`",
        "x; touch PWNED3",
        "q\"uote",
        "back\\slash",
        "-rf",
        "star*",
        "~tilde",
        "new\nline",
    ];
    let t = start(d.path());
    wait_for(&t, "prompt", |r| r.iter().any(|l| l.starts_with("$")));
    for (i, name) in nasty.iter().enumerate() {
        let dir = d.path().join(name);
        fs::create_dir(&dir).unwrap();
        assert!(t.cd_if_idle(&dir), "{name}");
        let marker = format!("MARK{i}");
        // Quoted, so the shell prints the path exactly (an unquoted $(pwd) would turn a newline
        // in the name into a space).
        type_line(&t, &format!("echo \"{marker}:$(pwd)\""));
        let want = format!("{marker}:{}", dir.to_string_lossy());
        // A name with a newline wraps over two rows; compare the whole screen text instead.
        wait_for(&t, &format!("cd into {name:?}"), |r| r.join("\n").contains(&want) || (name.contains('\n') && r.join("").contains(&want.replace('\n', ""))));
    }
    for i in 1..=3 {
        assert!(!d.path().join(format!("PWNED{i}")).exists(), "PWNED{i}: a folder name was executed");
        for name in nasty {
            assert!(!d.path().join(name).join(format!("PWNED{i}")).exists(), "PWNED{i} created inside {name:?}");
        }
    }
}

#[test]
fn shell_quote_always_yields_one_literal_word() {
    assert_eq!(shell_quote("plain"), "'plain'");
    assert_eq!(shell_quote("it's"), r"'it'\''s'");
    assert_eq!(shell_quote(""), "''");
    // Round trip through a real shell: printf with the quoted word prints it back exactly.
    for s in ["a b", "it's", "$HOME", "`x`", "a\"b", "back\\slash", "*", "; rm -rf ~", "multi\nline", "-n", "é日本"] {
        let out = Command::new("/bin/sh").arg("-c").arg(format!("printf %s {}", shell_quote(s))).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), s, "{s:?} did not round trip");
    }
}
