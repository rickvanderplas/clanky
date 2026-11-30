//! The shared terminal: tabs with a real shell in a pseudo-terminal, that the person and
//! Clanky use at the same time. The person types in the terminal window; Clanky types
//! with `terminal_run` and reads what is on screen with `terminal_read`. Both see
//! everything that happens in a tab, live.
//!
//! The app shell draws the tabs and gets their output through a [`TerminalSink`]. Tabs keep
//! running when the window closes; opening it again replays what they printed.
//!
//! Safety: running a command or typing into a tab is `External`, so Clanky asks first,
//! like `shell_run`. A tab can be closed to Clanky ("Clanky may use this tab" off); he then
//! can't read it or type in it. He never types over a line the person is typing.

use crate::common::{expand_home, home, household, number, opt_text, tail, text, FnTool};
use clanky_agent::{Effect, ToolError};
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

/// Raw output kept per tab, to redraw it when the window opens again.
const SCROLLBACK_BYTES: usize = 512 * 1024;
/// Characters of output Clanky gets back from one command.
const MAX_OUTPUT: usize = 20_000;
/// Rows of scrollback in the screen model `terminal_read` uses.
const SCREEN_SCROLLBACK: usize = 2_000;
/// Quiet time after which a command counts as finished where the OS can't tell us.
const SETTLE: Duration = Duration::from_millis(1_500);
/// Quiet time after the shell has its prompt back.
const SETTLE_AT_PROMPT: Duration = Duration::from_millis(250);

/// Receives what the tabs do. The app shell provides one that forwards to the window.
pub trait TerminalSink: Send + Sync {
    /// New output of tab `id`, as text.
    fn output(&self, id: u32, data: &str);
    /// The tabs changed: opened, closed, renamed, or Clanky started or finished a command.
    fn tabs(&self, tabs: Vec<TabView>);
    /// Clanky is about to use the terminal: show the window.
    fn show(&self);
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TabView {
    pub id: u32,
    pub title: String,
    /// `zsh`, `bash`, `PowerShell`.
    pub shell: String,
    /// Where the tab started, with `~` for the home folder.
    pub cwd: String,
    /// Clanky may read and type in this tab.
    pub clanky_allowed: bool,
    /// Clanky opened or typed in this tab.
    pub clanky_used: bool,
    /// The command Clanky is running here right now.
    pub clanky_running: Option<String>,
    /// The shell has exited.
    pub exited: bool,
}

struct Session {
    id: u32,
    title: Mutex<String>,
    shell: String,
    cwd: PathBuf,
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Box<dyn Write + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    /// Only Unix tells which process is in the foreground; see `program_running`.
    #[cfg_attr(not(unix), allow(dead_code))]
    shell_pid: Option<u32>,
    /// Raw output for replay.
    scrollback: Mutex<Vec<u8>>,
    /// What the screen shows, for `terminal_read`.
    screen: Mutex<vt100::Parser>,
    /// Output since Clanky started his command.
    capture: Mutex<Option<Vec<u8>>>,
    last_output: Mutex<Instant>,
    /// The person typed something on the current line and hasn't pressed Enter.
    line_dirty: AtomicBool,
    clanky_allowed: AtomicBool,
    clanky_used: AtomicBool,
    clanky_running: Mutex<Option<String>>,
    exited: AtomicBool,
}

impl Session {
    fn view(&self) -> TabView {
        TabView {
            id: self.id,
            title: self.title.lock().unwrap().clone(),
            shell: self.shell.clone(),
            cwd: tilde(&self.cwd),
            clanky_allowed: self.clanky_allowed.load(Ordering::Relaxed),
            clanky_used: self.clanky_used.load(Ordering::Relaxed),
            clanky_running: self.clanky_running.lock().unwrap().clone(),
            exited: self.exited.load(Ordering::Relaxed),
        }
    }

    fn write(&self, data: &[u8]) -> Result<(), String> {
        if self.exited.load(Ordering::Relaxed) {
            return Err("the shell in this tab has exited".into());
        }
        let mut w = self.writer.lock().unwrap();
        w.write_all(data)
            .and_then(|_| w.flush())
            .map_err(|e| format!("could not type in the tab: {e}"))
    }

    /// Takes in output from the shell.
    fn received(&self, bytes: &[u8]) {
        {
            let mut sb = self.scrollback.lock().unwrap();
            sb.extend_from_slice(bytes);
            if sb.len() > SCROLLBACK_BYTES {
                let cut = sb.len() - SCROLLBACK_BYTES * 3 / 4;
                // Start the kept part on a new line, so it doesn't begin halfway through
                // an escape sequence.
                let start = sb[cut..]
                    .iter()
                    .position(|&b| b == b'\n')
                    .map_or(cut, |p| cut + p + 1);
                sb.drain(..start);
            }
        }
        self.screen.lock().unwrap().process(bytes);
        if let Some(c) = self.capture.lock().unwrap().as_mut() {
            c.extend_from_slice(bytes);
        }
        *self.last_output.lock().unwrap() = Instant::now();
    }

    fn quiet_for(&self) -> Duration {
        self.last_output.lock().unwrap().elapsed()
    }

    /// True when a program other than the shell runs in the foreground. `None` where the
    /// OS can't tell (Windows).
    fn program_running(&self) -> Option<bool> {
        #[cfg(unix)]
        {
            let leader = self.master.lock().unwrap().process_group_leader()?;
            let shell = self.shell_pid? as i32;
            Some(leader != shell)
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    fn screen_text(&self, lines: usize) -> String {
        let parser = self.screen.lock().unwrap();
        let screen = parser.screen();
        let text = screen.contents();
        let mut rows: Vec<&str> = text.lines().collect();
        while rows.last().is_some_and(|r| r.trim().is_empty()) {
            rows.pop();
        }
        let from = rows.len().saturating_sub(lines);
        rows[from..].join("\n")
    }
}

/// `~/code/clanky` for a folder in the home folder.
fn tilde(path: &std::path::Path) -> String {
    if let Some(h) = home() {
        if let Ok(rest) = path.strip_prefix(&h) {
            return if rest.as_os_str().is_empty() {
                "~".into()
            } else {
                format!("~/{}", rest.display())
            };
        }
    }
    path.display().to_string()
}

/// Output as plain text: no colours or cursor moves, and a line overwritten with `\r`
/// (progress bars) only in its final form.
pub fn plain(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for line in bytes.split(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        // Only what was written after the last carriage return is still visible.
        let last = line.rsplit(|&b| b == b'\r').next().unwrap_or(line);
        out.push_str(&String::from_utf8_lossy(&strip_ansi_escapes::strip(last)));
        out.push('\n');
    }
    out.trim_end().to_string()
}

/// Turns raw bytes into text without breaking a character that is split across reads.
#[derive(Default)]
struct Utf8Stream {
    pending: Vec<u8>,
}

impl Utf8Stream {
    fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut out = String::new();
        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(s) => {
                    out.push_str(s);
                    self.pending.clear();
                    return out;
                }
                Err(e) => {
                    let good = e.valid_up_to();
                    out.push_str(std::str::from_utf8(&self.pending[..good]).unwrap());
                    match e.error_len() {
                        // An incomplete character at the end: wait for the rest.
                        None => {
                            self.pending.drain(..good);
                            return out;
                        }
                        Some(bad) => {
                            out.push('\u{FFFD}');
                            self.pending.drain(..good + bad);
                        }
                    }
                }
            }
        }
    }
}

/// The program and arguments of the person's shell.
fn shell_command() -> (String, CommandBuilder) {
    if cfg!(windows) {
        let mut c = CommandBuilder::new("powershell.exe");
        c.arg("-NoLogo");
        ("PowerShell".into(), c)
    } else {
        let shell = std::env::var("SHELL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/bin/sh".into());
        let name = std::path::Path::new(&shell)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| shell.clone());
        let mut c = CommandBuilder::new(&shell);
        // A login shell, so a GUI-started Clanky still gets the person's PATH.
        c.arg("-l");
        (name, c)
    }
}

/// All tabs of the shared terminal. Provided by the `tools` module.
pub struct Terminals {
    tabs: Mutex<BTreeMap<u32, Arc<Session>>>,
    next: AtomicU32,
    sink: RwLock<Option<Arc<dyn TerminalSink>>>,
}

impl Default for Terminals {
    fn default() -> Self {
        Self {
            tabs: Mutex::default(),
            next: AtomicU32::new(1),
            sink: RwLock::default(),
        }
    }
}

impl Terminals {
    pub fn set_sink(&self, sink: Option<Arc<dyn TerminalSink>>) {
        *self.sink.write().unwrap() = sink;
    }

    fn sink(&self) -> Option<Arc<dyn TerminalSink>> {
        self.sink.read().unwrap().clone()
    }

    fn changed(&self) {
        if let Some(s) = self.sink() {
            s.tabs(self.list());
        }
    }

    pub fn list(&self) -> Vec<TabView> {
        self.tabs
            .lock()
            .unwrap()
            .values()
            .map(|s| s.view())
            .collect()
    }

    fn get(&self, id: u32) -> Result<Arc<Session>, String> {
        self.tabs
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .ok_or_else(|| format!("there is no terminal tab {id}"))
    }

    /// Opens a tab with the person's shell in `cwd` (default: the home folder).
    pub fn open(
        self: &Arc<Self>,
        title: Option<&str>,
        cwd: Option<&str>,
        cols: u16,
        rows: u16,
    ) -> Result<TabView, String> {
        let cwd = match cwd.map(|c| c.trim()).filter(|c| !c.is_empty()) {
            Some(c) => expand_home(c),
            None => home().unwrap_or_else(|| PathBuf::from(".")),
        };
        if !cwd.is_dir() {
            return Err(format!("{} is not a folder", cwd.display()));
        }
        let size = PtySize {
            rows: rows.max(2),
            cols: cols.max(10),
            pixel_width: 0,
            pixel_height: 0,
        };
        let pair = native_pty_system()
            .openpty(size)
            .map_err(|e| format!("could not open a terminal: {e}"))?;
        let (shell, mut cmd) = shell_command();
        cmd.cwd(&cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("CLANKY_TERMINAL", "1");
        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("could not start {shell}: {e}"))?;
        drop(pair.slave);
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("could not read the terminal: {e}"))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| format!("could not type in the terminal: {e}"))?;
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let title = title
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| {
                cwd.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| format!("Tab {id}"))
            });
        let session = Arc::new(Session {
            id,
            title: Mutex::new(title),
            shell,
            cwd,
            shell_pid: child.process_id(),
            killer: Mutex::new(child.clone_killer()),
            master: Mutex::new(pair.master),
            writer: Mutex::new(writer),
            scrollback: Mutex::default(),
            screen: Mutex::new(vt100::Parser::new(size.rows, size.cols, SCREEN_SCROLLBACK)),
            capture: Mutex::default(),
            last_output: Mutex::new(Instant::now()),
            line_dirty: AtomicBool::new(false),
            clanky_allowed: AtomicBool::new(true),
            clanky_used: AtomicBool::new(false),
            clanky_running: Mutex::default(),
            exited: AtomicBool::new(false),
        });
        self.tabs.lock().unwrap().insert(id, session.clone());

        let me = Arc::downgrade(self);
        let s = session.clone();
        std::thread::Builder::new()
            .name(format!("clanky-terminal-{id}"))
            .spawn(move || {
                let mut buf = [0u8; 16 * 1024];
                let mut text = Utf8Stream::default();
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            s.received(&buf[..n]);
                            let chunk = text.push(&buf[..n]);
                            if let Some(sink) = me.upgrade().and_then(|t| t.sink()) {
                                if !chunk.is_empty() {
                                    sink.output(s.id, &chunk);
                                }
                            }
                        }
                    }
                }
                let _ = child.wait();
                s.exited.store(true, Ordering::Relaxed);
                if let Some(t) = me.upgrade() {
                    t.changed();
                }
            })
            .map_err(|e| e.to_string())?;
        self.changed();
        Ok(session.view())
    }

    /// Keys the person typed in tab `id`.
    pub fn input(&self, id: u32, data: &str) -> Result<(), String> {
        let s = self.get(id)?;
        if let Some(last) = data.as_bytes().last() {
            // Enter, Ctrl+C and Ctrl+D leave an empty line; anything else may leave text.
            let clean = matches!(last, b'\r' | b'\n' | 0x03 | 0x04);
            s.line_dirty.store(!clean, Ordering::Relaxed);
        }
        s.write(data.as_bytes())
    }

    pub fn resize(&self, id: u32, cols: u16, rows: u16) -> Result<(), String> {
        let s = self.get(id)?;
        let (cols, rows) = (cols.max(10), rows.max(2));
        s.screen.lock().unwrap().screen_mut().set_size(rows, cols);
        let resized = s.master.lock().unwrap().resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
        resized.map_err(|e| format!("could not resize the terminal: {e}"))
    }

    /// Everything tab `id` printed that is still kept, to redraw it.
    pub fn snapshot(&self, id: u32) -> Result<String, String> {
        let s = self.get(id)?;
        let sb = s.scrollback.lock().unwrap();
        Ok(String::from_utf8_lossy(&sb).into_owned())
    }

    pub fn rename(&self, id: u32, title: &str) -> Result<(), String> {
        let title = title.trim();
        if title.is_empty() {
            return Err("a tab needs a name".into());
        }
        *self.get(id)?.title.lock().unwrap() = title.to_string();
        self.changed();
        Ok(())
    }

    pub fn set_clanky_allowed(&self, id: u32, allowed: bool) -> Result<(), String> {
        self.get(id)?
            .clanky_allowed
            .store(allowed, Ordering::Relaxed);
        self.changed();
        Ok(())
    }

    /// Ctrl+C in tab `id`.
    pub fn interrupt(&self, id: u32) -> Result<(), String> {
        let s = self.get(id)?;
        s.line_dirty.store(false, Ordering::Relaxed);
        s.write(b"\x03")
    }

    /// Closes tab `id` and stops its shell.
    pub fn close(&self, id: u32) -> Result<(), String> {
        let s = self
            .tabs
            .lock()
            .unwrap()
            .remove(&id)
            .ok_or_else(|| format!("there is no terminal tab {id}"))?;
        let _ = s.killer.lock().unwrap().kill();
        self.changed();
        Ok(())
    }

    /// Stops every shell, when Clanky quits.
    pub fn close_all(&self) {
        let tabs = std::mem::take(&mut *self.tabs.lock().unwrap());
        for s in tabs.values() {
            let _ = s.killer.lock().unwrap().kill();
        }
    }

    // --- Clanky's side ---

    fn for_clanky(&self, id: u32) -> Result<Arc<Session>, ToolError> {
        let s = self.get(id).map_err(ToolError)?;
        if !s.clanky_allowed.load(Ordering::Relaxed) {
            return Err(format!(
                "tab {id} is closed to you; the person switched \"Clanky may use this tab\" off"
            )
            .into());
        }
        Ok(s)
    }

    /// A tab for a command without a tab: the last idle one Clanky used, or a new one.
    fn pick_or_open(self: &Arc<Self>) -> Result<Arc<Session>, ToolError> {
        let found = self
            .tabs
            .lock()
            .unwrap()
            .values()
            .rev()
            .find(|s| {
                s.clanky_used.load(Ordering::Relaxed)
                    && s.clanky_allowed.load(Ordering::Relaxed)
                    && !s.exited.load(Ordering::Relaxed)
                    && s.clanky_running.lock().unwrap().is_none()
                    && !s.line_dirty.load(Ordering::Relaxed)
                    && s.program_running() != Some(true)
            })
            .cloned();
        match found {
            Some(s) => Ok(s),
            None => {
                let tab = self
                    .open(Some("Clanky"), None, 120, 32)
                    .map_err(ToolError)?;
                let s = self.get(tab.id).map_err(ToolError)?;
                s.clanky_used.store(true, Ordering::Relaxed);
                Ok(s)
            }
        }
    }

    /// Types `command` and Enter in a tab, waits until it finishes or `timeout` passes, and
    /// returns its output.
    pub fn run(
        self: &Arc<Self>,
        tab: Option<u32>,
        command: &str,
        cwd: Option<&str>,
        timeout: Duration,
    ) -> Result<String, ToolError> {
        if command.contains(['\n', '\r']) {
            return Err("give one line; join commands with && or ;".into());
        }
        if let Some(sink) = self.sink() {
            sink.show();
        }
        let s = match tab {
            Some(id) => self.for_clanky(id)?,
            None => self.pick_or_open()?,
        };
        if s.exited.load(Ordering::Relaxed) {
            return Err(format!("the shell in tab {} has exited", s.id).into());
        }
        if s.clanky_running.lock().unwrap().is_some() {
            return Err(format!("you are already running a command in tab {}", s.id).into());
        }
        if s.line_dirty.load(Ordering::Relaxed) {
            return Err(format!(
                "the person is typing in tab {}; use another tab or wait",
                s.id
            )
            .into());
        }
        if s.program_running() == Some(true) {
            return Err(format!(
                "a program is still running in tab {}; read it with terminal_read, or stop it \
                 with terminal_interrupt",
                s.id
            )
            .into());
        }
        // Give a brand-new shell a moment to show its prompt.
        let started = Instant::now();
        while s.quiet_for() < Duration::from_millis(300)
            && started.elapsed() < Duration::from_secs(3)
        {
            std::thread::sleep(Duration::from_millis(50));
        }
        let line = match cwd {
            Some(dir) => format!(
                "cd {} && {command}",
                quote(&expand_home(dir).display().to_string())
            ),
            None => command.to_string(),
        };

        s.clanky_used.store(true, Ordering::Relaxed);
        *s.clanky_running.lock().unwrap() = Some(line.clone());
        *s.capture.lock().unwrap() = Some(Vec::new());
        self.changed();
        let typed = s.write(format!("{line}\r").as_bytes());
        let outcome = typed.and_then(|_| wait_for(&s, timeout));
        let captured = s.capture.lock().unwrap().take().unwrap_or_default();
        *s.clanky_running.lock().unwrap() = None;
        self.changed();
        let finished = outcome.map_err(ToolError)?;

        let mut out = plain(&captured);
        // The shell echoes the command first; Clanky knows what he typed.
        if let Some(rest) = out
            .split_once('\n')
            .filter(|(first, _)| first.contains(&line))
        {
            out = rest.1.to_string();
        }
        let head = if finished {
            format!("tab {}: finished", s.id)
        } else if s.exited.load(Ordering::Relaxed) {
            format!("tab {}: the shell exited", s.id)
        } else {
            format!(
                "tab {}: still running after {} seconds; read more with terminal_read or stop it \
                 with terminal_interrupt",
                s.id,
                timeout.as_secs()
            )
        };
        let out = out.trim();
        Ok(if out.is_empty() {
            format!("{head}, no output")
        } else {
            format!("{head}\n{}", tail(out, MAX_OUTPUT))
        })
    }

    /// Types `text` in a tab, for a program that asks something. No Enter unless `enter`.
    pub fn type_text(&self, id: u32, text: &str, enter: bool) -> Result<String, ToolError> {
        let s = self.for_clanky(id)?;
        if s.line_dirty.load(Ordering::Relaxed) {
            return Err(
                format!("the person is typing in tab {id}; wait or use another tab").into(),
            );
        }
        if let Some(sink) = self.sink() {
            sink.show();
        }
        s.clanky_used.store(true, Ordering::Relaxed);
        let mut data = text.to_string();
        if enter {
            data.push('\r');
        }
        s.write(data.as_bytes()).map_err(ToolError)?;
        std::thread::sleep(Duration::from_millis(400));
        let started = Instant::now();
        while s.quiet_for() < SETTLE_AT_PROMPT && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(format!(
            "typed in tab {id}. The screen now:\n{}",
            s.screen_text(30)
        ))
    }

    /// The last `lines` lines on the screen of a tab.
    pub fn read(&self, id: u32, lines: usize) -> Result<String, ToolError> {
        let s = self.for_clanky(id)?;
        let screen = s.screen_text(lines);
        let state = if s.exited.load(Ordering::Relaxed) {
            "the shell has exited"
        } else {
            match s.program_running() {
                Some(true) => "a program is running",
                Some(false) => "at the prompt",
                None => "running",
            }
        };
        Ok(format!("tab {id} ({state}):\n{screen}"))
    }

    /// Tabs as Clanky sees them.
    pub fn describe(&self) -> String {
        let tabs = self.list();
        if tabs.is_empty() {
            return "No terminal tabs are open. terminal_run opens one.".into();
        }
        tabs.iter()
            .map(|t| {
                let mut line = format!(
                    "tab {}: \"{}\", {}, started in {}",
                    t.id, t.title, t.shell, t.cwd
                );
                if !t.clanky_allowed {
                    line.push_str(", closed to you");
                }
                if t.exited {
                    line.push_str(", exited");
                }
                if let Some(c) = &t.clanky_running {
                    line.push_str(&format!(", you are running `{c}`"));
                }
                line
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Waits until the command in `s` is done. True when it finished, false at the timeout.
fn wait_for(s: &Session, timeout: Duration) -> Result<bool, String> {
    let start = Instant::now();
    let mut saw_program = false;
    loop {
        std::thread::sleep(Duration::from_millis(50));
        if s.exited.load(Ordering::Relaxed) {
            return Ok(true);
        }
        let quiet = s.quiet_for();
        match s.program_running() {
            Some(true) => saw_program = true,
            // Back at the prompt. Builtins like `cd` never start a program, so without
            // having seen one wait for the longer quiet time.
            Some(false) if saw_program && quiet >= SETTLE_AT_PROMPT => return Ok(true),
            _ => {}
        }
        if quiet >= SETTLE && start.elapsed() >= SETTLE {
            return Ok(true);
        }
        if start.elapsed() >= timeout {
            return Ok(false);
        }
    }
}

/// Quotes a path for the shell.
fn quote(path: &str) -> String {
    if cfg!(windows) {
        format!("'{}'", path.replace('\'', "''"))
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

fn tab_id(input: &Value) -> Result<u32, ToolError> {
    input
        .get("tab")
        .and_then(Value::as_u64)
        .map(|n| n as u32)
        .ok_or_else(|| ToolError("\"tab\" is required".into()))
}

pub fn tools(terminals: Arc<Terminals>) -> Vec<FnTool> {
    let t = terminals.clone();
    let list = FnTool::new(
        "terminal_tabs",
        "List the tabs of the shared terminal, where you and the person work side by side.",
        json!({"type": "object", "properties": {}}),
        Effect::Read,
        move |ctx, _| {
            household(ctx)?;
            Ok(t.describe())
        },
    );
    let t = terminals.clone();
    let open = FnTool::new(
        "terminal_open",
        "Open a new tab in the shared terminal and show the terminal window.",
        json!({
            "type": "object",
            "properties": {
                "title": {"type": "string"},
                "cwd": {"type": "string", "description": "Folder to start in; ~ is the home folder"}
            }
        }),
        Effect::Write,
        move |ctx, input: Value| {
            household(ctx)?;
            if let Some(sink) = t.sink() {
                sink.show();
            }
            let tab = t
                .open(opt_text(&input, "title"), opt_text(&input, "cwd"), 120, 32)
                .map_err(ToolError)?;
            t.get(tab.id)
                .map_err(ToolError)?
                .clanky_used
                .store(true, Ordering::Relaxed);
            t.changed();
            Ok(format!("opened tab {} in {}", tab.id, tab.cwd))
        },
    );
    let t = terminals.clone();
    let run = FnTool::new(
        "terminal_run",
        "Type a command in a tab of the shared terminal, where the person sees it, and wait \
         for its output. Asks first. Without tab, uses your last idle tab or opens one. Use \
         this rather than shell_run when the person should see the work or a later command \
         needs the same shell.",
        json!({
            "type": "object",
            "properties": {
                "command": {"type": "string", "description": "One line"},
                "tab": {"type": "integer"},
                "cwd": {"type": "string", "description": "Folder to cd to first"},
                "timeout_secs": {"type": "integer", "description": "How long to wait; default 60, at most 600. The command keeps running after."}
            },
            "required": ["command"]
        }),
        Effect::External,
        move |ctx, input: Value| {
            household(ctx)?;
            let command = text(&input, "command")?;
            let tab = input.get("tab").and_then(Value::as_u64).map(|n| n as u32);
            let timeout = Duration::from_secs(number(&input, "timeout_secs", 60, 1, 600));
            t.run(tab, command, opt_text(&input, "cwd"), timeout)
        },
    );
    let t = terminals.clone();
    let read = FnTool::new(
        "terminal_read",
        "Read what a tab of the shared terminal shows now.",
        json!({
            "type": "object",
            "properties": {
                "tab": {"type": "integer"},
                "lines": {"type": "integer", "description": "Default 60, at most 2000"}
            },
            "required": ["tab"]
        }),
        Effect::Read,
        move |ctx, input: Value| {
            household(ctx)?;
            let lines = number(&input, "lines", 60, 1, SCREEN_SCROLLBACK as u64) as usize;
            t.read(tab_id(&input)?, lines)
        },
    );
    let t = terminals.clone();
    let typ = FnTool::new(
        "terminal_type",
        "Type text in a tab of the shared terminal, to answer a program that asks something. \
         Asks first.",
        json!({
            "type": "object",
            "properties": {
                "tab": {"type": "integer"},
                "text": {"type": "string"},
                "enter": {"type": "boolean", "description": "Press Enter after; default true"}
            },
            "required": ["tab", "text"]
        }),
        Effect::External,
        move |ctx, input: Value| {
            household(ctx)?;
            let enter = input.get("enter").and_then(Value::as_bool).unwrap_or(true);
            let typed = input
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError("\"text\" is required".into()))?;
            t.type_text(tab_id(&input)?, typed, enter)
        },
    );
    let t = terminals;
    let interrupt = FnTool::new(
        "terminal_interrupt",
        "Press Ctrl+C in a tab of the shared terminal, to stop what runs there.",
        json!({
            "type": "object",
            "properties": {"tab": {"type": "integer"}},
            "required": ["tab"]
        }),
        Effect::Write,
        move |ctx, input: Value| {
            household(ctx)?;
            let id = tab_id(&input)?;
            t.for_clanky(id)?;
            t.interrupt(id).map_err(ToolError)?;
            Ok(format!("pressed Ctrl+C in tab {id}"))
        },
    );
    vec![list, open, run, read, typ, interrupt]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_drops_colours_and_overwritten_lines() {
        let raw = b"\x1b[32mok\x1b[0m\r\n10%\r50%\r100%\r\ndone\r\n";
        assert_eq!(plain(raw), "ok\n100%\ndone");
    }

    #[test]
    fn utf8_split_across_reads_stays_whole() {
        let mut s = Utf8Stream::default();
        let bytes = "café".as_bytes();
        let a = s.push(&bytes[..4]);
        let b = s.push(&bytes[4..]);
        assert_eq!(format!("{a}{b}"), "café");
        assert_eq!(s.push(b"\xffx"), "\u{FFFD}x");
    }

    #[cfg(unix)]
    mod pty {
        use super::super::*;

        #[derive(Default)]
        struct Collect {
            out: Mutex<String>,
            tabs: Mutex<Vec<Vec<TabView>>>,
        }

        impl TerminalSink for Collect {
            fn output(&self, _: u32, data: &str) {
                self.out.lock().unwrap().push_str(data);
            }
            fn tabs(&self, tabs: Vec<TabView>) {
                self.tabs.lock().unwrap().push(tabs);
            }
            fn show(&self) {}
        }

        fn terminals() -> (Arc<Terminals>, Arc<Collect>) {
            // A plain shell without the person's profile keeps the test predictable.
            std::env::set_var("SHELL", "/bin/sh");
            let t = Arc::new(Terminals::default());
            let sink = Arc::new(Collect::default());
            t.set_sink(Some(sink.clone()));
            (t, sink)
        }

        #[test]
        fn clanky_runs_a_command_everyone_sees() {
            let (t, sink) = terminals();
            let out = t
                .run(None, "echo shared-$((40+2))", None, Duration::from_secs(20))
                .unwrap();
            assert!(out.contains("finished"), "{out}");
            assert!(out.contains("shared-42"), "{out}");
            assert!(sink.out.lock().unwrap().contains("shared-42"));
            let tabs = t.list();
            assert_eq!(tabs.len(), 1);
            assert!(tabs[0].clanky_used && tabs[0].clanky_running.is_none());
            // While it ran, the window was told.
            assert!(sink
                .tabs
                .lock()
                .unwrap()
                .iter()
                .any(|v| v.iter().any(|t| t.clanky_running.is_some())));
            // The same shell is reused, so state carries over.
            t.run(Some(tabs[0].id), "X=kept", None, Duration::from_secs(20))
                .unwrap();
            let out = t
                .run(None, "echo $X", None, Duration::from_secs(20))
                .unwrap();
            assert!(out.contains("kept"), "{out}");
            assert!(t.read(tabs[0].id, 10).unwrap().contains("kept"));
            t.close_all();
        }

        #[test]
        fn respects_the_person() {
            let (t, _) = terminals();
            let tab = t.open(Some("mine"), None, 80, 24).unwrap();
            t.input(tab.id, "ls -").unwrap();
            let err = t
                .run(Some(tab.id), "echo hi", None, Duration::from_secs(5))
                .unwrap_err();
            assert!(err.0.contains("typing"), "{}", err.0);
            t.input(tab.id, "\x03").unwrap();
            t.set_clanky_allowed(tab.id, false).unwrap();
            assert!(t.read(tab.id, 5).unwrap_err().0.contains("closed to you"));
            t.close(tab.id).unwrap();
            assert!(t.list().is_empty());
        }

        #[test]
        fn long_commands_keep_running_after_the_timeout() {
            let (t, _) = terminals();
            let out = t
                .run(None, "sleep 3; echo late", None, Duration::from_secs(1))
                .unwrap();
            assert!(out.contains("still running"), "{out}");
            let id = t.list()[0].id;
            assert!(t
                .run(Some(id), "echo again", None, Duration::from_secs(5))
                .unwrap_err()
                .0
                .contains("still running"));
            t.interrupt(id).unwrap();
            t.close_all();
        }
    }
}
