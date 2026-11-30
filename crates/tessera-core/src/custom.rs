//! Custom actions: a shell command the user defines and runs on the selection.
//!
//! Placeholders in the command are expanded to shell *positional parameters and environment
//! variables*, never to the file names themselves:
//!
//! | placeholder | becomes             | meaning                              |
//! |-------------|---------------------|--------------------------------------|
//! | `{files}`   | `"$@"`              | every target, as separate arguments  |
//! | `{file}`    | `"$1"`              | the first target                     |
//! | `{folder}`  | `"$TESSERA_FOLDER"` | the focused folder                   |
//! | `{name}`    | `"$TESSERA_NAME"`   | the first target's file name         |
//! | `{stem}`    | `"$TESSERA_STEM"`   | that name without its last extension |
//!
//! The command runs as `sh -c <command> sh <absolute paths...>`, so a name like `a; rm -rf ~` or
//! `$(touch x)` is plain data: it is never parsed as shell code. Targets are absolute paths, so
//! none can be mistaken for a command-line option.
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// Output kept from a run; the rest is dropped so a chatty command cannot fill memory.
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024;

fn default_confirm() -> bool {
    true
}
fn default_timeout() -> u64 {
    300
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomAction {
    /// Short, unique, no spaces; the action's id is `custom.<id>`.
    pub id: String,
    pub title: String,
    pub command: String,
    /// Optional key bindings in the registry's `cmd-alt-k` form.
    #[serde(default)]
    pub keys: Vec<String>,
    /// Ask before running (default). Only the user's own file can turn this off.
    #[serde(default = "default_confirm")]
    pub confirm: bool,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
}

impl CustomAction {
    pub fn action_id(&self) -> String {
        format!("custom.{}", self.id)
    }
}

/// Loads and checks a definitions file. A missing file is no custom actions; a broken one is an
/// error naming the problem, so a typo is never silently ignored.
pub fn load(file: &Path) -> Result<Vec<CustomAction>, String> {
    let bytes = match std::fs::read(file) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(format!("{}: {e}", file.display())),
    };
    let actions: Vec<CustomAction> =
        serde_json::from_slice(&bytes).map_err(|e| format!("{} is not valid: {e}", file.display()))?;
    validate(&actions)?;
    Ok(actions)
}

pub fn validate(actions: &[CustomAction]) -> Result<(), String> {
    let mut seen = std::collections::HashSet::new();
    for a in actions {
        if a.id.is_empty() || a.id.chars().any(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '-')) {
            return Err(format!("custom action id '{}' must be letters, digits, - or _", a.id));
        }
        if !seen.insert(&a.id) {
            return Err(format!("custom action id '{}' is used twice", a.id));
        }
        if a.title.trim().is_empty() {
            return Err(format!("custom action '{}' needs a title", a.id));
        }
        if a.command.trim().is_empty() {
            return Err(format!("custom action '{}' needs a command", a.id));
        }
        if a.timeout_secs == 0 {
            return Err(format!("custom action '{}' needs a timeout of at least 1 second", a.id));
        }
    }
    Ok(())
}

/// Everything needed to run one invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    /// The script: the user's command with placeholders swapped for `"$@"`, `"$1"`, ...
    pub script: String,
    /// The targets, as absolute paths, passed as `$1 $2 ...`.
    pub args: Vec<PathBuf>,
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
    pub timeout: Duration,
}

/// Expands the placeholders. Unknown `{words}` are left alone, so shell syntax like `${x}` or
/// `{a,b}` keeps working. Relative targets are made absolute against `folder`.
pub fn expand(action: &CustomAction, targets: &[PathBuf], folder: &Path) -> Invocation {
    let script = [
        ("{files}", "\"$@\""),
        ("{file}", "\"$1\""),
        ("{folder}", "\"$TESSERA_FOLDER\""),
        ("{name}", "\"$TESSERA_NAME\""),
        ("{stem}", "\"$TESSERA_STEM\""),
    ]
    .iter()
    .fold(action.command.clone(), |s, (from, to)| s.replace(from, to));

    let args: Vec<PathBuf> = targets.iter().map(|p| if p.is_absolute() { p.clone() } else { folder.join(p) }).collect();
    let name = args.first().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = match name.rsplit_once('.') {
        Some((s, _)) if !s.is_empty() => s.to_string(),
        _ => name.clone(),
    };
    Invocation {
        script,
        args,
        env: vec![
            ("TESSERA_FOLDER".into(), folder.to_string_lossy().into_owned()),
            ("TESSERA_NAME".into(), name),
            ("TESSERA_STEM".into(), stem),
        ],
        cwd: folder.to_path_buf(),
        timeout: Duration::from_secs(action.timeout_secs),
    }
}

impl Invocation {
    /// A one-line summary for the confirmation prompt: the script and how many targets.
    pub fn describe(&self) -> String {
        let n = self.args.len();
        format!("{}   ({n} item{})", self.script, if n == 1 { "" } else { "s" })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunResult {
    /// The exit code, or None if it was killed (timeout or signal).
    pub code: Option<i32>,
    /// Combined stdout and stderr, cut at `MAX_OUTPUT_BYTES`.
    pub output: String,
    pub truncated: bool,
    pub timed_out: bool,
}

/// Runs the invocation and waits for it, killing it at the timeout. Blocking: call from a
/// worker thread.
pub fn run(inv: &Invocation) -> std::io::Result<RunResult> {
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c").arg(&inv.script).arg("tessera-action").args(&inv.args);
    cmd.current_dir(&inv.cwd).envs(inv.env.iter().map(|(k, v)| (k, v)));
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn()?;

    // Read both streams on their own threads so a full pipe can never block the child.
    let drain = |mut r: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 8192];
            let mut total = 0usize;
            while let Ok(n) = r.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                total += n;
                if buf.len() < MAX_OUTPUT_BYTES {
                    let room = MAX_OUTPUT_BYTES - buf.len();
                    buf.extend_from_slice(&chunk[..n.min(room)]);
                }
            }
            (buf, total)
        })
    };
    let out_h = drain(Box::new(child.stdout.take().expect("piped")));
    let err_h = drain(Box::new(child.stderr.take().expect("piped")));

    let started = Instant::now();
    let (code, timed_out) = loop {
        match child.try_wait()? {
            Some(status) => break (status.code(), false),
            None if started.elapsed() >= inv.timeout => {
                let _ = child.kill();
                let _ = child.wait();
                break (None, true);
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    };
    let (mut out, out_total) = out_h.join().unwrap_or_default();
    let (err, err_total) = err_h.join().unwrap_or_default();
    out.extend_from_slice(&err);
    let truncated = out_total + err_total > out.len();
    out.truncate(MAX_OUTPUT_BYTES);
    Ok(RunResult { code, output: String::from_utf8_lossy(&out).into_owned(), truncated, timed_out })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn act(command: &str) -> CustomAction {
        CustomAction { id: "t".into(), title: "T".into(), command: command.into(), keys: vec![], confirm: true, timeout_secs: 10 }
    }

    fn go(command: &str, targets: &[PathBuf], folder: &Path) -> RunResult {
        run(&expand(&act(command), targets, folder)).unwrap()
    }

    #[test]
    fn placeholders_become_positional_parameters_not_pasted_text() {
        let inv = expand(&act("cp {files} {folder}/out; echo {file} {name} {stem}"), &[PathBuf::from("/a/b/c.tar.gz")], Path::new("/a/b"));
        assert_eq!(inv.script, r#"cp "$@" "$TESSERA_FOLDER"/out; echo "$1" "$TESSERA_NAME" "$TESSERA_STEM""#);
        assert_eq!(inv.args, [PathBuf::from("/a/b/c.tar.gz")]);
        assert!(inv.env.contains(&("TESSERA_NAME".into(), "c.tar.gz".into())));
        assert!(inv.env.contains(&("TESSERA_STEM".into(), "c.tar".into())), "stem drops only the last extension");
        let unknown = expand(&act("echo ${HOME} {a,b} {nope}"), &[], Path::new("/x"));
        assert_eq!(unknown.script, "echo ${HOME} {a,b} {nope}", "shell syntax and unknown words are untouched");
        let rel = expand(&act("true"), &[PathBuf::from("rel.txt")], Path::new("/f"));
        assert_eq!(rel.args, [PathBuf::from("/f/rel.txt")], "relative targets become absolute");
    }

    #[test]
    fn hostile_file_names_are_data_never_code() {
        let d = tempfile::tempdir().unwrap();
        let evil = [
            "a; touch PWNED1",
            "$(touch PWNED2)",
            "`touch PWNED3`",
            "x' ; touch PWNED4 ; '",
            "quote\"d && touch PWNED5",
            "new\nline; touch PWNED6",
            "-rf",
            "--help",
            "*",
            "~",
            "a b  c",
            "$HOME",
            "| touch PWNED7",
            "> PWNED8",
        ];
        let targets: Vec<PathBuf> = evil
            .iter()
            .map(|n| {
                let p = d.path().join(n);
                fs::write(&p, b"x").unwrap();
                p
            })
            .collect();
        // Count the arguments and print each on its own line, using only {files}.
        let r = go(r#"printf '%s\0' {files}"#, &targets, d.path());
        assert_eq!(r.code, Some(0), "{r:?}");
        let got: Vec<_> = r.output.split('\0').filter(|s| !s.is_empty()).collect();
        assert_eq!(got.len(), evil.len(), "every name arrived as exactly one argument: {got:?}");
        for (g, p) in got.iter().zip(&targets) {
            assert_eq!(Path::new(g), p.as_path(), "unchanged, byte for byte");
        }
        for i in 1..=8 {
            assert!(!d.path().join(format!("PWNED{i}")).exists(), "PWNED{i} exists: a file name was executed");
        }
        assert!(got.iter().all(|g| g.starts_with('/')), "every argument is absolute, so none can look like an option");
    }

    #[test]
    fn folder_name_and_stem_reach_the_command_as_variables() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("my report.final.pdf");
        fs::write(&f, b"x").unwrap();
        let r = go(r#"echo "$PWD|{folder}|{name}|{stem}|{file}""#, &[f.clone()], d.path());
        let canon = fs::canonicalize(d.path()).unwrap();
        let line = r.output.trim();
        let parts: Vec<_> = line.split('|').collect();
        assert_eq!(parts.len(), 5, "{line}");
        assert_eq!(fs::canonicalize(parts[0]).unwrap(), canon, "the command runs in the focused folder");
        assert_eq!(Path::new(parts[1]), d.path());
        assert_eq!(parts[2], "my report.final.pdf");
        assert_eq!(parts[3], "my report.final");
        assert_eq!(Path::new(parts[4]), f);
    }

    #[test]
    fn a_real_command_acts_on_the_selection() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a.txt"), d.path().join("b c.txt"));
        fs::write(&a, b"A").unwrap();
        fs::write(&b, b"B").unwrap();
        fs::create_dir(d.path().join("out")).unwrap();
        let r = go("cp {files} {folder}/out/", &[a, b], d.path());
        assert_eq!(r.code, Some(0), "{r:?}");
        assert_eq!(fs::read(d.path().join("out/a.txt")).unwrap(), b"A");
        assert_eq!(fs::read(d.path().join("out/b c.txt")).unwrap(), b"B");
    }

    #[test]
    fn exit_codes_output_and_stderr_are_reported() {
        let d = tempfile::tempdir().unwrap();
        let r = go("echo out; echo err >&2; exit 3", &[], d.path());
        assert_eq!(r.code, Some(3));
        assert!(r.output.contains("out") && r.output.contains("err"));
        assert!(!r.timed_out && !r.truncated);
    }

    #[test]
    fn a_runaway_command_is_killed_at_the_timeout() {
        let d = tempfile::tempdir().unwrap();
        let mut a = act("sleep 30");
        a.timeout_secs = 1;
        let started = Instant::now();
        let r = run(&expand(&a, &[], d.path())).unwrap();
        assert!(r.timed_out && r.code.is_none(), "{r:?}");
        assert!(started.elapsed() < Duration::from_secs(8), "must not wait for the command to finish on its own");
    }

    #[test]
    fn huge_output_is_capped_and_never_blocks_the_child() {
        let d = tempfile::tempdir().unwrap();
        // About 3 MB on stdout and 3 MB on stderr: more than any pipe buffer.
        let r = go("yes x | head -c 3000000; yes y | head -c 3000000 >&2", &[], d.path());
        assert_eq!(r.code, Some(0), "the child must not deadlock on a full pipe: {:?}", r.code);
        assert!(r.truncated && r.output.len() <= MAX_OUTPUT_BYTES);
    }

    #[test]
    fn definitions_load_validate_and_reject_mistakes() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("custom-actions.json");
        assert_eq!(load(&f).unwrap(), vec![], "no file means no custom actions");
        fs::write(&f, r#"[{"id":"opt","title":"Optimize","command":"echo {files}","keys":["cmd-alt-o"]}]"#).unwrap();
        let a = load(&f).unwrap();
        assert_eq!(a[0].action_id(), "custom.opt");
        assert!(a[0].confirm && a[0].timeout_secs == 300, "safe defaults: ask first, 5 minute limit");
        for (json, why) in [
            ("not json", "not valid"),
            (r#"[{"id":"a b","title":"t","command":"x"}]"#, "letters, digits"),
            (r#"[{"id":"","title":"t","command":"x"}]"#, "letters, digits"),
            (r#"[{"id":"a","title":"t","command":"x"},{"id":"a","title":"u","command":"y"}]"#, "twice"),
            (r#"[{"id":"a","title":" ","command":"x"}]"#, "title"),
            (r#"[{"id":"a","title":"t","command":"  "}]"#, "command"),
            (r#"[{"id":"a","title":"t","command":"x","timeout_secs":0}]"#, "timeout"),
        ] {
            fs::write(&f, json).unwrap();
            let e = load(&f).unwrap_err();
            assert!(e.contains(why), "{json} gave {e}");
        }
    }
}
