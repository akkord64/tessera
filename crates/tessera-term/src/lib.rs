//! A terminal backend for the embedded terminal pane: a real shell on a real PTY, parsed by
//! `alacritty_terminal`, readable as plain text rows. No UI dependencies.
pub mod keys;

use alacritty_terminal::{
    event::{Event, EventListener, WindowSize},
    event_loop::{EventLoop, EventLoopSender, Msg},
    grid::Dimensions,
    index::{Column, Line},
    sync::FairMutex,
    term::{Config, Term},
    tty,
};
use std::{
    borrow::Cow,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::JoinHandle,
};

/// Size in character cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        usize::from(self.rows)
    }
    fn screen_lines(&self) -> usize {
        usize::from(self.rows)
    }
    fn columns(&self) -> usize {
        usize::from(self.cols)
    }
}

fn window_size(s: Size) -> WindowSize {
    WindowSize { num_lines: s.rows, num_cols: s.cols, cell_width: 8, cell_height: 16 }
}

/// Receives the terminal's events. A terminal answers some queries (cursor position, device
/// attributes) by writing back to the shell, and tells us when the shell exits.
#[derive(Clone)]
struct Listener {
    exited: Arc<AtomicBool>,
    sender: Arc<Mutex<Option<EventLoopSender>>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        match event {
            Event::Exit | Event::ChildExit(_) => self.exited.store(true, Ordering::SeqCst),
            Event::PtyWrite(text) => {
                if let Some(s) = self.sender.lock().unwrap().as_ref() {
                    let _ = s.send(Msg::Input(Cow::Owned(text.into_bytes())));
                }
            }
            _ => {}
        }
    }
}

pub struct Terminal {
    term: Arc<FairMutex<Term<Listener>>>,
    sender: EventLoopSender,
    thread: Option<JoinHandle<()>>,
    shell_pid: u32,
    master_fd: i32,
    exited: Arc<AtomicBool>,
    size: Size,
}

/// Wraps text in single quotes for a POSIX shell, so it is always one literal word: every `'`
/// inside becomes `'\''`. Nothing else is special inside single quotes.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

impl Terminal {
    /// Starts `program` (or the user's shell when None) in `cwd`. `env` adds variables.
    pub fn spawn(cwd: &Path, program: Option<(&str, &[&str])>, env: &[(&str, &str)], size: Size) -> std::io::Result<Terminal> {
        let options = tty::Options {
            shell: program.map(|(p, a)| tty::Shell::new(p.to_string(), a.iter().map(|s| s.to_string()).collect())),
            working_directory: Some(cwd.to_path_buf()),
            drain_on_exit: true,
            env: env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        };
        let pty = tty::new(&options, window_size(size), 0)?;
        let shell_pid = pty.child().id();
        let master_fd = {
            use std::os::fd::AsRawFd;
            pty.file().as_raw_fd()
        };

        let exited = Arc::new(AtomicBool::new(false));
        let sender_slot = Arc::new(Mutex::new(None));
        let listener = Listener { exited: exited.clone(), sender: sender_slot.clone() };
        let term = Arc::new(FairMutex::new(Term::new(Config::default(), &size, listener.clone())));
        let event_loop = EventLoop::new(term.clone(), listener, pty, true, false)?;
        let sender = event_loop.channel();
        *sender_slot.lock().unwrap() = Some(sender.clone());
        let handle = event_loop.spawn();
        let thread = std::thread::spawn(move || {
            let _ = handle.join();
        });
        Ok(Terminal { term, sender, thread: Some(thread), shell_pid, master_fd, exited, size })
    }

    /// Sends bytes to the shell as if typed.
    pub fn write(&self, bytes: &[u8]) {
        let _ = self.sender.send(Msg::Input(Cow::Owned(bytes.to_vec())));
    }

    pub fn resize(&mut self, size: Size) {
        self.size = size;
        self.term.lock().resize(size);
        let _ = self.sender.send(Msg::Resize(window_size(size)));
    }

    pub fn size(&self) -> Size {
        self.size
    }

    pub fn has_exited(&self) -> bool {
        self.exited.load(Ordering::SeqCst)
    }

    /// The visible screen as text, one string per row, trailing spaces trimmed.
    pub fn rows(&self) -> Vec<String> {
        let term = self.term.lock();
        let grid = term.grid();
        (0..grid.screen_lines())
            .map(|r| {
                let line: String = (0..grid.columns()).map(|c| grid[Line(r as i32)][Column(c)].c).collect();
                line.trim_end().to_string()
            })
            .collect()
    }

    /// The cursor's (column, row) on the visible screen.
    pub fn cursor(&self) -> (usize, usize) {
        let term = self.term.lock();
        let p = term.grid().cursor.point;
        (p.column.0, p.line.0.max(0) as usize)
    }

    /// True when the shell itself owns the terminal, i.e. no program started from it (an editor,
    /// `sleep`, a build) is running in the foreground.
    pub fn is_idle(&self) -> bool {
        // SAFETY: tcgetpgrp only reads the foreground process group of an open terminal fd.
        let fg = unsafe { libc::tcgetpgrp(self.master_fd) };
        fg == self.shell_pid as i32 && !self.has_exited()
    }

    /// Takes the shell to `dir`, but only when it is idle at a prompt. A half-typed command is
    /// cancelled first (Ctrl-C), so the `cd` can never be glued onto the end of something the
    /// user was typing, and the path is single-quoted so it is always one literal word.
    /// Returns whether it was sent.
    pub fn cd_if_idle(&self, dir: &Path) -> bool {
        if !self.is_idle() {
            return false;
        }
        let quoted = shell_quote(&dir.to_string_lossy());
        self.write(b"\x03");
        self.write(format!("cd -- {quoted}\r").as_bytes());
        true
    }

    /// The shell's process id, for tests and diagnostics.
    pub fn pid(&self) -> u32 {
        self.shell_pid
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.sender.send(Msg::Shutdown);
        // SAFETY: signalling the child we spawned; a stale pid at worst fails with ESRCH.
        unsafe {
            libc::kill(self.shell_pid as i32, libc::SIGHUP);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
