//! Running the system `git` without console windows, prompts or hangs.
use super::GitResult;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_LOG_ENTRIES: usize = 250;
const MAX_LOG_OUTPUT_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug)]
pub struct GitCommandEntry {
    pub id: u64,
    pub timestamp_hms: String,
    pub repo_name: String,
    pub repo_path: PathBuf,
    pub command: String,
    pub duration_ms: u64,
    pub exit_code: i32,
    pub read_only: bool,
    pub output: String,
    pub error: Option<String>,
}

static COMMAND_LOG: OnceLock<Mutex<VecDeque<GitCommandEntry>>> = OnceLock::new();
static LOG_SEQ: AtomicU64 = AtomicU64::new(0);
static NEXT_LOG_ID: AtomicU64 = AtomicU64::new(1);

fn log_store() -> &'static Mutex<VecDeque<GitCommandEntry>> {
    COMMAND_LOG.get_or_init(|| Mutex::new(VecDeque::with_capacity(MAX_LOG_ENTRIES)))
}

pub fn command_log() -> Vec<GitCommandEntry> {
    log_store().lock().map(|g| g.iter().cloned().collect()).unwrap_or_default()
}

pub fn command_log_seq() -> u64 {
    LOG_SEQ.load(Ordering::Relaxed)
}

pub fn clear_command_log() {
    if let Ok(mut g) = log_store().lock() {
        g.clear();
        LOG_SEQ.fetch_add(1, Ordering::Relaxed);
    }
}

fn format_hms_now() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    // Convert UTC seconds to local time using Win32 GetLocalTime-style offset?
    // Keeping it simple and dependency-free: use localtime via C or simple HH:MM:SS.
    unsafe extern "C" {
        fn _localtime64_s(tm: *mut libc_tm, time: *const i64) -> i32;
        fn _gmtime64_s(tm: *mut libc_tm, time: *const i64) -> i32;
    }
    #[repr(C)]
    #[derive(Default)]
    struct libc_tm {
        tm_sec: i32,
        tm_min: i32,
        tm_hour: i32,
        tm_mday: i32,
        tm_mon: i32,
        tm_year: i32,
        tm_wday: i32,
        tm_yday: i32,
        tm_isdst: i32,
    }
    let t = secs as i64;
    let mut tm = libc_tm::default();
    if unsafe { _localtime64_s(&mut tm, &t) } == 0 {
        format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
    } else {
        let s = secs % 86400;
        format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    }
}

pub fn current_local_datetime_iso() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    unsafe extern "C" {
        fn _localtime64_s(tm: *mut libc_tm, time: *const i64) -> i32;
        fn _gmtime64_s(tm: *mut libc_tm, time: *const i64) -> i32;
    }
    #[repr(C)]
    #[derive(Default)]
    struct libc_tm {
        tm_sec: i32,
        tm_min: i32,
        tm_hour: i32,
        tm_mday: i32,
        tm_mon: i32,
        tm_year: i32,
        tm_wday: i32,
        tm_yday: i32,
        tm_isdst: i32,
    }
    let mut local = libc_tm::default();
    let mut utc = libc_tm::default();
    if unsafe { _localtime64_s(&mut local, &secs) } == 0
        && unsafe { _gmtime64_s(&mut utc, &secs) } == 0
    {
        let day_diff = if local.tm_year == utc.tm_year {
            local.tm_yday - utc.tm_yday
        } else if local.tm_year > utc.tm_year {
            1
        } else {
            -1
        };
        let offset_min =
            day_diff * 1440 + (local.tm_hour - utc.tm_hour) * 60 + (local.tm_min - utc.tm_min);
        let sign = if offset_min >= 0 { '+' } else { '-' };
        let abs = offset_min.abs();
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02} {sign}{:02}{:02}",
            local.tm_year + 1900,
            local.tm_mon + 1,
            local.tm_mday,
            local.tm_hour,
            local.tm_min,
            local.tm_sec,
            abs / 60,
            abs % 60
        )
    } else {
        "1970-01-01 00:00:00 +0000".to_string()
    }
}

fn format_command(args: &[String]) -> String {
    let mut out = String::from("git");
    for a in args {
        out.push(' ');
        if a.contains(' ') || a.is_empty() {
            out.push('"');
            out.push_str(a);
            out.push('"');
        } else {
            out.push_str(a);
        }
    }
    out
}

fn push_command_log(entry: GitCommandEntry) {
    if let Ok(mut g) = log_store().lock() {
        if g.len() >= MAX_LOG_ENTRIES {
            g.pop_front();
        }
        g.push_back(entry);
        LOG_SEQ.fetch_add(1, Ordering::Relaxed);
    }
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Network commands are killed after this long without any output. Generous so
/// that an interactive credential manager login still has time to finish.
const NETWORK_IDLE: Duration = Duration::from_secs(300);

/// How long to keep draining the pipes after git exited (a daemon spawned by
/// git may inherit them and never close them).
const DRAIN_AFTER_EXIT: Duration = Duration::from_millis(500);

pub(super) struct Output {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Output {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    /// stderr and stdout combined, with progress meters collapsed.
    pub fn message(&self) -> String {
        let mut all = String::from_utf8_lossy(&self.stderr).into_owned();
        if !all.is_empty() && !all.ends_with('\n') {
            all.push('\n');
        }
        all.push_str(&String::from_utf8_lossy(&self.stdout));
        all.split('\n')
            // A progress line is rewritten with '\r'; keep its last state.
            .filter_map(|l| l.trim_end_matches('\r').rsplit('\r').next())
            .map(str::trim_end)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn error(&self) -> String {
        let msg = self.message();
        if msg.is_empty() { format!("git failed with exit code {}", self.code) } else { msg }
    }
}

pub(super) struct Git<'a> {
    repo: &'a Path,
    args: Vec<String>,
    input: Option<Vec<u8>>,
    read_only: bool,
    idle_timeout: Option<Duration>,
    env: Vec<(&'static str, String)>,
}

/// A command that only reads: never takes optional locks (index.lock).
pub(super) fn read<'a>(repo: &'a Path, args: &[&str]) -> Git<'a> {
    Git { read_only: true, ..write(repo, args) }
}

/// A command that modifies the repository.
pub(super) fn write<'a>(repo: &'a Path, args: &[&str]) -> Git<'a> {
    Git {
        repo,
        args: args.iter().map(|s| s.to_string()).collect(),
        input: None,
        read_only: false,
        idle_timeout: None,
        env: Vec::new(),
    }
}

impl Git<'_> {
    pub fn args<S: AsRef<str>>(mut self, args: &[S]) -> Self {
        self.args.extend(args.iter().map(|s| s.as_ref().to_string()));
        self
    }

    pub fn input(mut self, data: Vec<u8>) -> Self {
        self.input = Some(data);
        self
    }

    pub fn env(mut self, key: &'static str, value: impl Into<String>) -> Self {
        self.env.push((key, value.into()));
        self
    }

    pub fn network(mut self) -> Self {
        self.idle_timeout = Some(NETWORK_IDLE);
        self
    }

    #[cfg(test)]
    pub fn idle_timeout(mut self, d: Duration) -> Self {
        self.idle_timeout = Some(d);
        self
    }

    fn command(&self) -> Command {
        let mut c = Command::new("git");
        c.current_dir(self.repo)
            .args(["-c", "core.quotepath=false", "-c", "color.ui=false"])
            .args(&self.args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_MERGE_AUTOEDIT", "no")
            .env("GIT_EDITOR", "true")
            // Never inherit a repository location from whoever started us.
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(if self.input.is_some() { Stdio::piped() } else { Stdio::null() })
            .creation_flags(CREATE_NO_WINDOW);
        for (k, v) in &self.env {
            c.env(k, v);
        }
        if self.read_only {
            c.env("GIT_OPTIONAL_LOCKS", "0");
        }
        c
    }

    /// Run and return the raw result whatever the exit code is.
    pub fn output(&self) -> GitResult<Output> {
        let started = Instant::now();
        let repo_name = self
            .repo
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.repo.display().to_string());
        let cmd_str = format_command(&self.args);
        let record = |code: i32, output: String, error: Option<String>| {
            let truncated = if output.len() > MAX_LOG_OUTPUT_BYTES {
                let mut end = MAX_LOG_OUTPUT_BYTES;
                while !output.is_char_boundary(end) && end > 0 {
                    end -= 1;
                }
                format!("{}\n… (truncated)", &output[..end])
            } else {
                output
            };
            push_command_log(GitCommandEntry {
                id: NEXT_LOG_ID.fetch_add(1, Ordering::Relaxed),
                timestamp_hms: format_hms_now(),
                repo_name: repo_name.clone(),
                repo_path: self.repo.to_path_buf(),
                command: cmd_str.clone(),
                duration_ms: started.elapsed().as_millis() as u64,
                exit_code: code,
                read_only: self.read_only,
                output: truncated,
                error,
            });
        };

        if !self.repo.is_dir() {
            let msg = format!("Folder not found: {}", self.repo.display());
            record(-1, String::new(), Some(msg.clone()));
            return Err(msg);
        }
        let mut child = match self.command().spawn() {
            Ok(c) => c,
            Err(e) => {
                let msg = format!("Cannot run git: {e}");
                record(-1, String::new(), Some(msg.clone()));
                return Err(msg);
            }
        };

        if let (Some(mut pipe), Some(data)) = (child.stdin.take(), self.input.clone()) {
            // Own thread so a full stdout pipe cannot deadlock us; dropping closes stdin.
            thread::spawn(move || {
                let _ = pipe.write_all(&data);
            });
        }

        let (tx, rx) = mpsc::channel::<(bool, Vec<u8>)>();
        pump(child.stdout.take().expect("piped stdout"), false, tx.clone());
        pump(child.stderr.take().expect("piped stderr"), true, tx);

        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let mut last_output = Instant::now();
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok((is_err, chunk)) => {
                    last_output = Instant::now();
                    if is_err { &mut stderr } else { &mut stdout }.extend_from_slice(&chunk);
                }
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {
                    let exited = matches!(child.try_wait(), Ok(Some(_)));
                    if exited && last_output.elapsed() >= DRAIN_AFTER_EXIT {
                        break;
                    }
                    if !exited && self.idle_timeout.is_some_and(|t| last_output.elapsed() >= t) {
                        kill_tree(&mut child);
                        let msg = format!(
                            "git timed out (no output for {} s) and was stopped.\n{}",
                            last_output.elapsed().as_secs(),
                            String::from_utf8_lossy(&stderr).trim()
                        );
                        record(-1, String::from_utf8_lossy(&stderr).into_owned(), Some(msg.clone()));
                        return Err(msg);
                    }
                }
            }
        }
        let status = match child.wait() {
            Ok(s) => s,
            Err(e) => {
                let msg = format!("git did not finish: {e}");
                record(-1, String::new(), Some(msg.clone()));
                return Err(msg);
            }
        };
        let out = Output { code: status.code().unwrap_or(-1), stdout, stderr };
        // `git config --get` answers "not set" with a silent exit 1: not a failure.
        let unset_key = out.code == 1
            && out.stderr.is_empty()
            && self.args.first().is_some_and(|a| a == "config")
            && self.args.iter().any(|a| a == "--get");
        let err = (out.code != 0 && !unset_key).then(|| out.error());
        record(out.code, out.message(), err);
        Ok(out)
    }

    /// Run, failing on a non-zero exit code.
    pub fn run(&self) -> GitResult<Output> {
        let mut attempt = 0;
        loop {
            let out = self.output()?;
            if out.code == 0 {
                return Ok(out);
            }
            // Somebody else (an agent) holds the index for a moment: try again.
            let locked = !self.read_only
                && String::from_utf8_lossy(&out.stderr).contains("index.lock': File exists");
            if !locked || attempt >= 5 {
                return Err(out.error());
            }
            attempt += 1;
            thread::sleep(Duration::from_millis(100 * attempt));
        }
    }
}

fn pump(mut pipe: impl Read + Send + 'static, is_err: bool, tx: mpsc::Sender<(bool, Vec<u8>)>) {
    thread::spawn(move || {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match pipe.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx.send((is_err, buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
            }
        }
    });
}

/// git starts helpers (ssh, git-remote-https); stop all of them.
fn kill_tree(child: &mut Child) {
    let _ = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &child.id().to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    let _ = child.kill();
    let _ = child.wait();
}
